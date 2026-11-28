//! Per-pixel ray generation, parallel over rows, plus the adaptive-quality governor.

pub mod lut;
pub mod march;
pub mod trace;

use glam::Vec3A;
use rayon::prelude::*;

use crate::scene::{Camera, Scene};
pub use trace::TraceSettings;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderSettings {
    pub spp: u32,
    pub trace: TraceSettings,
    /// Terminal cell width / height (≈0.5). Row spacing = column spacing / char_aspect.
    pub char_aspect: f32,
    /// Frame the camera for this picture ratio (width / height). The
    /// viewport shows the centre of a picture of this ratio that covers it:
    /// identical for a letterboxed viewport, cropped for a full-terminal one.
    pub fit_aspect: Option<f32>,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self { spp: 2, trace: TraceSettings::default(), char_aspect: 0.5, fit_aspect: None }
    }
}

/// Pixel ↔ ray mapping for one frame (pixel coordinates are continuous:
/// pixel `(x, y)` covers `x..x+1`, `y..y+1`).
#[derive(Debug, Clone, Copy)]
pub struct Projection {
    pub cam: Camera,
    k: f32,
    half_w: f32,
    half_h: f32,
    aspect: f32,
}

impl Projection {
    pub fn new(cam: Camera, w: usize, h: usize, rs: &RenderSettings) -> Self {
        let aspect = rs.char_aspect.max(0.05);
        let mut img_w = w.max(1) as f32;
        let mut img_h = h.max(1) as f32 / aspect;
        if let Some(r) = rs.fit_aspect.filter(|r| r.is_finite() && *r > 0.0) {
            if img_w / img_h > r {
                img_h = img_w / r;
            } else {
                img_w = img_h * r;
            }
        }
        // Fit both minimum FOVs: whichever needs the wider view wins.
        let k = (2.0 * (cam.hfov * 0.5).tan() / img_w).max(2.0 * (cam.vfov * 0.5).tan() / img_h);
        Self { cam, k, half_w: w as f32 * 0.5, half_h: h as f32 * 0.5, aspect }
    }

    /// (k, half width, half height, cell aspect): [`Projection::ray`]'s
    /// terms, for the GPU renderer.
    pub fn shader_params(&self) -> [f32; 4] {
        [self.k, self.half_w, self.half_h, self.aspect]
    }

    /// The angle a pixel spans, radians (its taller side: cells are taller
    /// than wide), for [`TraceSettings::pixel_angle`].
    pub fn pixel_angle(&self) -> f32 {
        self.k * (1.0 / self.aspect).max(1.0)
    }

    /// Unit ray direction through continuous pixel position `(x, y)`.
    #[inline(always)]
    pub fn ray(&self, x: f32, y: f32) -> Vec3A {
        let u = (x - self.half_w) * self.k;
        let v = (self.half_h - y) / self.aspect * self.k;
        (self.cam.forward + self.cam.right * u + self.cam.up * v).normalize()
    }

    /// Continuous pixel position of world point `p`; `None` behind the camera.
    #[inline]
    pub fn project(&self, p: Vec3A) -> Option<(f32, f32)> {
        let d = p - self.cam.pos;
        let z = d.dot(self.cam.forward);
        if z < 1e-3 {
            return None;
        }
        let u = d.dot(self.cam.right) / z;
        let v = d.dot(self.cam.up) / z;
        Some((u / self.k + self.half_w, self.half_h - v * self.aspect / self.k))
    }
}

/// No primary hit (escaped or saw the light).
pub const NO_HIT: u8 = u8::MAX - 1;

/// What the last frame produced: radiance plus, per pixel, the distance to and
/// id of the first surface the centre ray hit (`INFINITY` / [`NO_HIT`] if none).
pub struct FrameView<'a> {
    pub radiance: &'a [f32],
    /// Display luminance 0..=1 per cell, when the renderer tone-mapped it
    /// already (the GPU's text stream; `radiance` is then empty).
    pub lum: Option<&'a [f32]>,
    /// The ramp level of each cell's glyph, from the same renderer as `lum`.
    pub glyphs: Option<&'a [u8]>,
    pub depth: &'a [f32],
    pub ids: &'a [u8],
    /// Per cell, how the dynamic lights tint it ([`crate::color::pack_tint`]);
    /// empty without dynamic lights.
    pub tint: &'a [u32],
    pub proj: Projection,
}

/// Renders radiance into a reused buffer of `w * h` floats.
#[derive(Default)]
pub struct Renderer {
    buf: Vec<f32>,
    depth: Vec<f32>,
    ids: Vec<u8>,
    tint: Vec<u32>,
    proj: Option<Projection>,
    frame: u64,
    /// Per-frame lookup tables ([`lut`]): solids per screen tile, and solids
    /// that can shadow each part of the ground.
    tiles: Vec<u64>,
    shadows: lut::ShadowGrid,
}

pub use lut::TILE;

#[inline]
fn seed(frame: u64, row: usize) -> u64 {
    (frame.wrapping_add(1)).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (row as u64 + 1).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
}

impl Renderer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn render(&mut self, scene: &Scene, w: usize, h: usize, rs: &RenderSettings) -> &[f32] {
        self.frame = self.frame.wrapping_add(1);
        self.buf.resize(w * h, 0.0);
        self.depth.resize(w * h, f32::INFINITY);
        self.ids.resize(w * h, NO_HIT);
        let proj = Projection::new(scene.camera, w, h, rs);
        self.proj = Some(proj);
        if w == 0 || h == 0 {
            return &self.buf;
        }
        let origin = scene.camera.pos;
        let spp = rs.spp.max(1);
        let inv_spp = 1.0 / spp as f32;
        let frame = self.frame;
        let ts = TraceSettings { pixel_angle: proj.pixel_angle(), ..rs.trace };
        let tx = lut::tile_masks(scene, &proj, w, h, &mut self.tiles);
        let tiles = &self.tiles;
        self.shadows.build(scene);
        let shadows = &self.shadows;
        let tinted = !scene.dyn_lights.is_empty();
        self.tint.clear();
        if tinted {
            self.tint.resize(w * h, 0);
        }
        // (an empty tint buffer gives every row an empty chunk)
        let tint_rows: Vec<&mut [u32]> = if tinted { self.tint.chunks_mut(w).collect() } else { (0..h).map(|_| &mut [][..]).collect() };

        self.buf
            .par_chunks_mut(w)
            .zip(self.depth.par_chunks_mut(w))
            .zip(self.ids.par_chunks_mut(w))
            .zip(tint_rows)
            .enumerate()
            .for_each(|(y, (((row, drow), irow), trow))| {
                let mut rng = fastrand::Rng::with_seed(seed(frame, y));
                let tile_row = &tiles[(y / TILE) * tx..(y / TILE + 1) * tx];
                for (x, out) in row.iter_mut().enumerate() {
                    let allowed = tile_row[x / TILE];
                    let mut sum = 0.0;
                    let mut tsum = [0.0f32; 4];
                    for s in 0..spp {
                        // First sample through the pixel centre, which also fills the G-buffer.
                        let (jx, jy) = if s == 0 { (0.5, 0.5) } else { (rng.f32(), rng.f32()) };
                        let rd = proj.ray(x as f32 + jx, y as f32 + jy);
                        let (l, hit, t) = trace::radiance_primary(scene, origin, rd, &mut rng, &ts, allowed, Some(shadows));
                        if s == 0 {
                            (drow[x], irow[x]) = hit.map_or((f32::INFINITY, NO_HIT), |h| (h.t, h.id));
                        }
                        sum += l;
                        for k in 0..4 {
                            tsum[k] += t[k];
                        }
                    }
                    *out = sum * inv_spp;
                    if let Some(slot) = trow.get_mut(x) {
                        *slot = crate::color::pack_tint(tsum, sum);
                    }
                }
            });
        &self.buf
    }

    /// The last rendered frame with its G-buffer.
    pub fn view(&self) -> Option<FrameView<'_>> {
        Some(FrameView { radiance: &self.buf, lum: None, glyphs: None, depth: &self.depth, ids: &self.ids, tint: &self.tint, proj: self.proj? })
    }
}

/// The renderer a frame loop uses: the GPU (Space heater, with the `gpu`
/// feature) when it is wanted, present and covers the scene; the CPU
/// otherwise, frame by frame. A GPU that fails a frame is dropped for good.
pub struct AnyRenderer {
    cpu: Renderer,
    #[cfg(feature = "gpu")]
    gpu: Option<crate::gpu::GpuRenderer>,
    /// Why the GPU isn't in use (wanted, but none, or failed).
    gpu_problem: Option<String>,
    /// Why discrete pixels last couldn't be presented straight to the window.
    present_problem: Option<String>,
    on_gpu: bool,
    /// Render on the GPU (Space heater on). The GPU itself can stay open
    /// with it off, still presenting to a window it took.
    use_gpu: bool,
}

impl AnyRenderer {
    /// `want_gpu`: try the GPU (Space heater).
    pub fn new(want_gpu: bool) -> Self {
        let mut r = Self {
            cpu: Renderer::new(),
            #[cfg(feature = "gpu")]
            gpu: None,
            gpu_problem: None,
            present_problem: None,
            on_gpu: false,
            use_gpu: false,
        };
        r.set_want_gpu(want_gpu);
        r
    }

    /// Turn the GPU renderer on or off (a preview's settings changed). On
    /// opens the GPU if it isn't yet; off keeps it open, so a window it
    /// presents to stays its own (Windows wouldn't show GDI's drawing in it
    /// again), but renders on the CPU.
    pub fn set_want_gpu(&mut self, want_gpu: bool) {
        self.use_gpu = want_gpu;
        #[cfg(feature = "gpu")]
        let open = self.gpu.is_some();
        #[cfg(not(feature = "gpu"))]
        let open = false;
        let r = self;
        if want_gpu && !open {
            #[cfg(feature = "gpu")]
            match crate::gpu::GpuRenderer::new() {
                Ok(g) => r.gpu = Some(g),
                Err(e) => r.gpu_problem = Some(e),
            }
            #[cfg(not(feature = "gpu"))]
            {
                r.gpu_problem = Some("this build has no GPU renderer (build with --features gpu)".into());
            }
        }
    }

    /// The GPU in use, if any.
    pub fn gpu_name(&self) -> Option<&str> {
        #[cfg(feature = "gpu")]
        return self.gpu.as_ref().filter(|_| self.use_gpu).map(|g| g.name.as_str());
        #[cfg(not(feature = "gpu"))]
        None
    }

    /// Why a wanted GPU isn't in use.
    pub fn gpu_problem(&self) -> Option<&str> {
        self.gpu_problem.as_deref()
    }

    /// Whether the GPU is in use and covers `scene` (the next frame would
    /// come from it).
    pub fn can_gpu(&self, scene: &Scene) -> bool {
        #[cfg(feature = "gpu")]
        return self.use_gpu && self.gpu.is_some() && crate::gpu::supports(scene);
        #[cfg(not(feature = "gpu"))]
        {
            let _ = scene;
            false
        }
    }

    /// Discrete pixels straight to the window (attached first with
    /// [`AnyRenderer::attach_window`]): what `shown` says (the scene traced
    /// on the GPU, coloured by `palette` there and shifted by `shift`
    /// pixels; the last traced picture again with the halo redrawn; or a
    /// frame the CPU drew), with `halo` over the pixels and `overlays`
    /// (what the CPU drew: at most two rectangles of screen pixels) on top.
    /// `false` (nothing shown) when the GPU can't.
    #[cfg(feature = "gpu")]
    #[allow(clippy::too_many_arguments)]
    pub fn present_window(
        &mut self,
        shown: crate::gpu::Shown<'_>,
        rs: &RenderSettings,
        exposure: f32,
        palette: &crate::overlay::PixelPalette,
        shift: (i32, i32),
        overlays: &[crate::gpu::Overlay<'_>],
        halo: Option<&crate::overlay::HaloLines>,
    ) -> bool {
        let traced = matches!(shown, crate::gpu::Shown::Traced(_));
        if traced {
            self.on_gpu = false;
        }
        let use_gpu = self.use_gpu;
        let ok = |s: &crate::gpu::Shown<'_>| match s {
            crate::gpu::Shown::Traced(scene) => use_gpu && crate::gpu::supports(scene),
            _ => true,
        };
        let Some(g) = self.gpu.as_mut().filter(|g| g.presenting_to().is_some() && ok(&shown)) else {
            return false;
        };
        match g.present(shown, rs, exposure, palette, shift, overlays, halo) {
            Ok(()) => {
                if traced {
                    self.on_gpu = true;
                }
                self.present_problem = None;
                true
            }
            Err(e) => {
                self.present_problem = Some(e);
                g.detach();
                false
            }
        }
    }

    /// Take over window `hwnd` for [`AnyRenderer::present_window`] ahead of
    /// the frame (making the swapchain takes a while the first time, which
    /// shouldn't count as rendering). `false` if the GPU can't present.
    pub fn attach_window(&mut self, scene: &Scene, hwnd: isize, hinstance: isize, (w, h): (u32, u32)) -> bool {
        #[cfg(all(feature = "gpu", windows))]
        if let Some(g) = self.gpu.as_mut().filter(|g| self.use_gpu && g.can_present() && crate::gpu::supports(scene)) {
            return match g.attach(hwnd, hinstance, w, h) {
                Ok(()) => true,
                Err(e) => {
                    self.present_problem = Some(e);
                    false
                }
            };
        }
        let _ = (scene, hwnd, hinstance, w, h);
        false
    }

    /// Hand the window back from the GPU (no-op if it doesn't have it).
    /// `true` if it did: the window's picture must be drawn again.
    pub fn release_window(&mut self) -> bool {
        #[cfg(feature = "gpu")]
        if let Some(g) = self.gpu.as_mut()
            && g.presenting_to().is_some()
        {
            g.detach();
            return true;
        }
        false
    }

    /// Whether the GPU presents to a window right now.
    pub fn presenting(&self) -> bool {
        #[cfg(feature = "gpu")]
        return self.gpu.as_ref().is_some_and(|g| g.presenting_to().is_some());
        #[cfg(not(feature = "gpu"))]
        false
    }

    /// Why discrete pixels last couldn't go straight to the window.
    pub fn present_problem(&self) -> Option<&str> {
        self.present_problem.as_deref()
    }

    /// Seconds the last frame waited for the GPU (0 for a CPU frame): idle
    /// CPU time, for pacing by a CPU budget.
    pub fn gpu_wait(&self) -> f32 {
        #[cfg(feature = "gpu")]
        if self.on_gpu {
            return self.gpu.as_ref().map_or(0.0, |g| g.last_wait());
        }
        0.0
    }

    /// Whether the last frame came from the GPU.
    pub fn on_gpu(&self) -> bool {
        self.on_gpu
    }

    /// Render one frame. `exposure` and `ramp_len` set the GPU's text
    /// stream (the same tone map and ramp the overlays use).
    pub fn render(&mut self, scene: &Scene, w: usize, h: usize, rs: &RenderSettings, exposure: f32, ramp_len: usize) {
        self.on_gpu = false;
        #[cfg(feature = "gpu")]
        if let Some(g) = self.gpu.as_mut().filter(|_| self.use_gpu && crate::gpu::supports(scene)) {
            match g.render(scene, w, h, rs, exposure, ramp_len) {
                Ok(()) => {
                    self.on_gpu = true;
                    return;
                }
                Err(e) => {
                    self.gpu_problem = Some(e);
                    self.gpu = None;
                }
            }
        }
        let _ = (exposure, ramp_len);
        self.cpu.render(scene, w, h, rs);
    }

    /// The last frame, from whichever renderer drew it.
    pub fn view(&self) -> Option<FrameView<'_>> {
        #[cfg(feature = "gpu")]
        if self.on_gpu {
            return self.gpu.as_ref().and_then(|g| g.view());
        }
        self.cpu.view()
    }
}

/// Steps quality down (spp → 1, then bounces → 1) when frames miss their
/// budget, and back up when there is clear headroom.
#[derive(Debug, Clone)]
pub struct QualityGovernor {
    level: u8,
    load: f32,
    over_for: f32,
    under_for: f32,
}

impl Default for QualityGovernor {
    fn default() -> Self {
        Self { level: 0, load: 0.0, over_for: 0.0, under_for: 0.0 }
    }
}

impl QualityGovernor {
    pub const MAX_LEVEL: u8 = 2;

    pub fn level(&self) -> u8 {
        self.level
    }

    /// The smoothed render time as a share of the frame budget.
    pub fn load(&self) -> f32 {
        self.load
    }

    /// Pin a quality level (clamped), e.g. for benchmarks.
    pub fn force_level(&mut self, level: u8) {
        self.level = level.min(Self::MAX_LEVEL);
    }

    /// `render_secs`: time spent rendering this frame; `dt`: frame wall time.
    pub fn update(&mut self, render_secs: f32, target_fps: f32, dt: f32) {
        let budget = 1.0 / target_fps.max(1.0);
        let a = 1.0 - (-dt / 0.3f32).exp();
        self.load += (render_secs / budget - self.load) * a;
        if self.load > 0.9 {
            self.over_for += dt;
            self.under_for = 0.0;
        } else if self.load < 0.35 {
            self.under_for += dt;
            self.over_for = 0.0;
        } else {
            self.over_for = 0.0;
            self.under_for = 0.0;
        }
        if self.over_for > 0.5 && self.level < Self::MAX_LEVEL {
            self.level += 1;
            self.over_for = 0.0;
        } else if self.under_for > 2.0 && self.level > 0 {
            self.level -= 1;
            self.under_for = 0.0;
        }
    }

    pub fn apply(&self, base: RenderSettings) -> RenderSettings {
        let mut s = base;
        if self.level >= 1 {
            s.spp = 1;
        }
        if self.level >= 2 {
            s.trace.bounces = s.trace.bounces.min(1);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{AnimParams, Scene};

    #[test]
    fn renders_requested_size_with_finite_values() {
        let scene = Scene::demo(&AnimParams::default());
        let mut r = Renderer::new();
        let buf = r.render(&scene, 40, 12, &RenderSettings::default());
        assert_eq!(buf.len(), 480);
        assert!(buf.iter().all(|v| v.is_finite() && *v >= 0.0));
        assert!(buf.iter().any(|v| *v > 0.05), "something is lit");
        assert_eq!(r.render(&scene, 0, 0, &RenderSettings::default()).len(), 0);
    }

    #[test]
    fn projection_inverts_rays_and_gbuffer_matches() {
        let scene = Scene::demo(&AnimParams::default());
        let rs = RenderSettings { fit_aspect: Some(16.0 / 9.0), ..RenderSettings::default() };
        let p = Projection::new(scene.camera, 80, 30, &rs);
        for (x, y) in [(0.5, 0.5), (40.0, 15.0), (79.5, 29.5), (12.3, 7.7)] {
            let q = scene.camera.pos + p.ray(x, y) * 7.0;
            let (px, py) = p.project(q).unwrap();
            assert!((px - x).abs() < 1e-3 && (py - y).abs() < 1e-3, "({x},{y}) -> ({px},{py})");
        }
        assert!(p.project(scene.camera.pos - scene.camera.forward).is_none(), "behind the camera");

        let mut r = Renderer::new();
        r.render(&scene, 40, 12, &RenderSettings::default());
        let v = r.view().unwrap();
        assert_eq!((v.depth.len(), v.ids.len()), (480, 480));
        assert!(v.ids.iter().any(|&i| (i as usize) < scene.solids.len()), "solids in the G-buffer");
        assert!(v.ids.iter().zip(v.depth).all(|(&i, d)| (i == NO_HIT) == d.is_infinite()));
    }

    #[test]
    fn governor_degrades_and_recovers() {
        let mut g = QualityGovernor::default();
        for _ in 0..100 {
            g.update(0.05, 60.0, 1.0 / 20.0); // 3x over budget
        }
        assert_eq!(g.level(), 2);
        let s = g.apply(RenderSettings::default());
        assert_eq!((s.spp, s.trace.bounces), (1, 1));
        for _ in 0..1000 {
            g.update(0.001, 60.0, 1.0 / 60.0);
        }
        assert_eq!(g.level(), 0);
    }
}
