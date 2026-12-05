//! The Fractal floor: a Julia set, the Mandelbrot set, the Burning Ship,
//! Newton's fractal or the Sierpiński triangle, and its infinite zoom.
//!
//! The zoom dives toward a point that keeps its detail at every depth: for
//! the escape-time fractals a Misiurewicz point (one whose orbit lands on a
//! cycle, where the set is self-similar ever deeper) or, for a Julia set, its
//! repelling fixed point; for Newton's fractal 0, a pole's preimage; for the
//! Sierpiński triangle a point its own maps fix. The view doubles in
//! magnification at the set rate and the iterations grow with the depth, so
//! the edge stays detailed. Single precision runs out after about 20
//! doublings, so the escape-time fractals are iterated as a small difference
//! from a reference orbit of the target, computed in double precision
//! (perturbation, with rebasing): their dive goes [`ZOOM_DEPTH`] doublings
//! (a trillion times) before it fades through grey and starts again at the
//! next target. The Sierpiński triangle repeats exactly, every
//! [`SIERPINSKI_PERIOD`] doublings, so its dive never ends.

use super::ground::cos_turns;
use glam::Vec2;
use serde::{Deserialize, Serialize};
use std::f32::consts::{LN_2, TAU};
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FractalKind {
    /// z² + c from each point, its constant drifting round a circle.
    #[default]
    Julia,
    /// z² + c from 0, c each point.
    Mandelbrot,
    /// The Mandelbrot iteration on |Re z| + i|Im z|.
    #[serde(alias = "burning_ship", alias = "ship")]
    BurningShip,
    /// Newton's method on z³ − 1: which root each point runs to.
    Newton,
    /// The Sierpiński triangle (gasket).
    Sierpinski,
}

impl FractalKind {
    pub const ALL: [FractalKind; 5] =
        [FractalKind::Julia, FractalKind::Mandelbrot, FractalKind::BurningShip, FractalKind::Newton, FractalKind::Sierpinski];

    pub fn id(self) -> &'static str {
        match self {
            FractalKind::Julia => "julia",
            FractalKind::Mandelbrot => "mandelbrot",
            FractalKind::BurningShip => "burningship",
            FractalKind::Newton => "newton",
            FractalKind::Sierpinski => "sierpinski",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FractalKind::Julia => "Julia set",
            FractalKind::Mandelbrot => "Mandelbrot set",
            FractalKind::BurningShip => "Burning Ship",
            FractalKind::Newton => "Newton (z^3 - 1)",
            FractalKind::Sierpinski => "Sierpinski triangle",
        }
    }

    /// The shader's number for it (`src/gpu/frame.wgsl`: F_*).
    pub fn code(self) -> u32 {
        self as u32
    }

    /// Escape-time: iterated until the point runs off (all but the triangle).
    pub fn iterated(self) -> bool {
        self != FractalKind::Sierpinski
    }
}

impl FromStr for FractalKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let s: String = s.trim().to_ascii_lowercase().chars().filter(|c| !matches!(c, ' ' | '-' | '_')).collect();
        let s = match s.as_str() {
            "ship" => "burningship",
            "gasket" | "triangle" | "sierpinskitriangle" => "sierpinski",
            other => other,
        };
        FractalKind::ALL
            .into_iter()
            .find(|k| k.id() == s)
            .ok_or_else(|| format!("unknown fractal '{s}' (julia|mandelbrot|burningship|newton|sierpinski)"))
    }
}

/// Tiles per unit of the complex plane.
pub const SCALE: f32 = 4.0;
/// The Julia constant's turns per second at the natural pace.
pub const JULIA_TURN: f32 = 0.006;
/// Zoom: doublings a dive goes before it starts again, how many of them the
/// fade through grey takes at each end, and iterations added per doubling.
pub const ZOOM_DEPTH: f32 = 40.0;
pub const ZOOM_FADE: f32 = 1.0;
pub const ZOOM_ITER: f32 = 5.0;
/// Most iterations, however deep.
pub const ITER_MAX: u32 = 1000;
/// Zoom rate range, doublings a minute, and its default.
pub const ZOOM_RATE_MIN: f32 = 0.5;
pub const ZOOM_RATE_MAX: f32 = 60.0;
pub const ZOOM_RATE_DEFAULT: f32 = 6.0;
/// The Sierpiński triangle: doublings before its dive repeats exactly; its
/// finest triangles' size below a tile, as a power of two; the largest
/// triangle's, above it, still and diving.
pub const SIERPINSKI_PERIOD: f32 = 3.0;
const SIERPINSKI_FINE: u32 = 3;
const SIERPINSKI_TOP: u32 = 4;
const SIERPINSKI_TOP_ZOOM: u32 = 10;
/// The point the triangle's dive closes in on, as a share of its largest
/// triangle (skewed coordinates): fixed by the maps to the right, top and
/// left-hand smaller triangles in turn, so every 3 doublings the view is
/// the same again.
const SIERPINSKI_TARGET: [f32; 2] = [4.0 / 7.0, 2.0 / 7.0];
/// The view's centre with the zoom off: the Mandelbrot set's and the
/// Burning Ship's middle.
const MANDELBROT_CENTRE: (f64, f64) = (-0.5, 0.0);
const SHIP_CENTRE: (f64, f64) = (-0.4, -0.5);

/// A dive's target: a guess and its preperiod and period, refined to the
/// Misiurewicz point ([`misiurewicz`]).
type Target = (f64, f64, u32, u32);
/// The Mandelbrot set's: a branch tip (i), where three branches meet, the
/// antenna, and two more on the main bulb's edge (chosen for cycles that
/// repel strongly, so their detail escapes in few iterations).
const MANDELBROT_TARGETS: [Target; 5] = [
    (0.0, 1.0, 2, 2),
    (-0.101_096_363_845_622, 0.956_286_510_809_142, 4, 1),
    (-1.543_689_012_692_076, 0.0, 3, 1),
    (-0.636_754_346_582_390, 0.685_031_297_083_677, 5, 1),
    (0.381_837_595_670_864, 0.686_136_037_702_280, 3, 3),
];
/// The Burning Ship's: its antenna, the armada of small ships beside it,
/// and the bow (where its detail is clear: much of it is chaotic dust).
const SHIP_TARGETS: [Target; 3] = [
    (-1.543_689_012_692_076, 0.0, 3, 1),
    (-1.780_425_137_323_273, -0.065_003_779_333_258, 5, 1),
    (-0.723_085_753_379_435, -1.191_810_617_833_791, 3, 1),
];

/// The Misiurewicz point of the Mandelbrot set nearest `guess` whose orbit
/// from 0 lands after `k` steps on a cycle of `p`: Newton's method on
/// f^(k+p)(0) − f^k(0).
pub fn misiurewicz((re, im, k, p): Target) -> (f64, f64) {
    let (mut cr, mut ci) = (re, im);
    for _ in 0..60 {
        let (mut zr, mut zi, mut dr, mut di) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let (mut kr, mut ki, mut kdr, mut kdi) = (0.0, 0.0, 0.0, 0.0);
        for n in 1..=k + p {
            // dz' = 2 z dz + 1, z' = z² + c
            (dr, di) = (2.0 * (zr * dr - zi * di) + 1.0, 2.0 * (zr * di + zi * dr));
            (zr, zi) = (zr * zr - zi * zi + cr, 2.0 * zr * zi + ci);
            if n == k {
                (kr, ki, kdr, kdi) = (zr, zi, dr, di);
            }
        }
        let (gr, gi, hr, hi) = (zr - kr, zi - ki, dr - kdr, di - kdi);
        let h2 = hr * hr + hi * hi;
        if h2 == 0.0 || !h2.is_finite() {
            break;
        }
        let (sr, si) = ((gr * hr + gi * hi) / h2, (gi * hr - gr * hi) / h2);
        (cr, ci) = (cr - sr, ci - si);
        if sr.abs() + si.abs() < 1e-17 {
            break;
        }
    }
    (cr, ci)
}

/// The Burning Ship's like [`misiurewicz`]: Newton's method with the
/// derivative taken numerically (the map is not complex-differentiable).
pub fn ship_misiurewicz((re, im, k, p): Target) -> (f64, f64) {
    let g = |cr: f64, ci: f64| {
        let (mut zr, mut zi, mut kr, mut ki) = (0.0f64, 0.0f64, 0.0, 0.0);
        for n in 1..=k + p {
            (zr, zi) = (zr * zr - zi * zi + cr, 2.0 * (zr * zi).abs() + ci);
            if n == k {
                (kr, ki) = (zr, zi);
            }
        }
        (zr - kr, zi - ki)
    };
    let (mut cr, mut ci) = (re, im);
    for _ in 0..60 {
        let (gr, gi) = g(cr, ci);
        let h = 1e-8 * (1.0 + cr.abs() + ci.abs());
        let (ar, ai) = g(cr + h, ci);
        let (br, bi) = g(cr, ci + h);
        let (j11, j21, j12, j22) = ((ar - gr) / h, (ai - gi) / h, (br - gr) / h, (bi - gi) / h);
        let det = j11 * j22 - j12 * j21;
        if det == 0.0 || !det.is_finite() {
            break;
        }
        let (sr, si) = ((j22 * gr - j12 * gi) / det, (j11 * gi - j21 * gr) / det);
        (cr, ci) = (cr - sr, ci - si);
        if sr.abs() + si.abs() < 1e-16 {
            break;
        }
    }
    (cr, ci)
}

/// The orbit of 0 under the Mandelbrot (or `ship`: Burning Ship) iteration
/// at `c`, in double precision, as far as `len` points or until it runs off.
pub fn reference_orbit((cr, ci): (f64, f64), len: usize, ship: bool) -> Vec<Vec2> {
    let mut out = Vec::with_capacity(len);
    let (mut zr, mut zi) = (0.0f64, 0.0f64);
    for _ in 0..len.max(2) {
        out.push(Vec2::new(zr as f32, zi as f32));
        if zr * zr + zi * zi > 16.0 {
            break;
        }
        let y = if ship { 2.0 * (zr * zi).abs() } else { 2.0 * zr * zi };
        (zr, zi) = (zr * zr - zi * zi + cr, y + ci);
    }
    out
}

#[inline(always)]
fn cmul(a: Vec2, b: Vec2) -> Vec2 {
    Vec2::new(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x)
}

/// The tone of a point that ran off at step `n` with |z|² = `r2`: bands
/// by the smoothed escape count, moved on by `phase` turns (colour
/// cycling: the bands flow outward).
#[inline(always)]
fn escaped(n: u32, r2: f32, phase: f32) -> f32 {
    let nu = n as f32 + 1.0 - (r2.ln() * 0.5).ln() / LN_2;
    cos_turns(nu / 6.0 - phase)
}

/// The Julia set of `c` from `z` in −1..=1: inside dark, outside in bands
/// by how fast points escape.
#[inline]
pub fn julia(mut z: Vec2, c: Vec2, iterations: u32, phase: f32) -> f32 {
    for n in 0..iterations {
        let r2 = z.length_squared();
        if r2 > 16.0 {
            return escaped(n, r2, phase);
        }
        z = Vec2::new(z.x * z.x - z.y * z.y + c.x, 2.0 * z.x * z.y + c.y);
    }
    -1.0
}

/// The Julia set near its fixed point `zs` (zs² + c = zs), from `zs + d`:
/// the difference iterated, d' = (2·zs + d)·d, so a tiny `d` keeps its
/// precision.
#[inline]
pub fn julia_near(mut d: Vec2, zs: Vec2, iterations: u32, phase: f32) -> f32 {
    for n in 0..iterations {
        let r2 = (zs + d).length_squared();
        if r2 > 16.0 {
            return escaped(n, r2, phase);
        }
        d = cmul(2.0 * zs + d, d);
    }
    -1.0
}

/// |c + e| − |c|, without the cancellation.
#[inline(always)]
fn diffabs(c: f32, e: f32) -> f32 {
    if c >= 0.0 {
        if c + e >= 0.0 { e } else { -e - 2.0 * c }
    } else if c + e > 0.0 {
        e + 2.0 * c
    } else {
        -e
    }
}

/// The Mandelbrot set (or `ship`: the Burning Ship) at `orbit`'s point plus
/// `dc`: the difference from the reference orbit iterated, and when the
/// point comes nearer 0 than the difference is, or the orbit runs out,
/// started again from the orbit's beginning (rebasing).
#[inline]
pub fn mandelbrot(dc: Vec2, orbit: &[Vec2], iterations: u32, ship: bool, phase: f32) -> f32 {
    let last = orbit.len().saturating_sub(1);
    if last == 0 {
        return -1.0;
    }
    let (mut d, mut m) = (Vec2::ZERO, 0usize);
    for n in 0..iterations {
        let z0 = orbit[m];
        d = if ship {
            let (x, y, a, b) = (z0.x, z0.y, d.x, d.y);
            Vec2::new(2.0 * x * a + a * a - 2.0 * y * b - b * b, 2.0 * diffabs(x * y, x * b + a * y + a * b))
        } else {
            cmul(2.0 * z0 + d, d)
        } + dc;
        m += 1;
        // (this is z after step n + 1)
        let z = orbit[m] + d;
        let r2 = z.length_squared();
        if r2 > 16.0 {
            return escaped(n + 1, r2, phase);
        }
        if r2 < d.length_squared() || m == last {
            (d, m) = (z, 0);
        }
    }
    -1.0
}

/// Newton's fractal of z³ − 1 from `z`: the root it runs to sets the tone
/// (−0.75, 0, 0.75), banded a little by how many steps it took; −1 if it
/// hasn't settled.
#[inline]
pub fn newton(mut z: Vec2, iterations: u32) -> f32 {
    const ROOTS: [Vec2; 3] = [Vec2::new(1.0, 0.0), Vec2::new(-0.5, 0.866_025_4), Vec2::new(-0.5, -0.866_025_4)];
    for n in 0..iterations {
        for (k, r) in ROOTS.iter().enumerate() {
            if (z - *r).length_squared() < 1e-6 {
                return 0.75 * (k as f32 - 1.0) + 0.2 * cos_turns(n as f32 / 7.0);
            }
        }
        // z' = (2z + 1/z²) / 3, 1/z² as (1/z)² and 1/z scaled by the larger
        // part, so neither a tiny z (deep in the dive) nor its huge image
        // under- or overflows
        let m = z.x.abs().max(z.y.abs());
        if !(m > 0.0 && m.is_finite()) {
            return -1.0;
        }
        let w = z / m;
        let inv = Vec2::new(w.x, -w.y) / (w.length_squared() * m);
        z = (2.0 * z + cmul(inv, inv)) / 3.0;
    }
    -1.0
}

/// The Sierpiński triangle at `uv` (tile units) scaled by `scale` about
/// `at` (skewed coordinates, tiles): light in it, dark in its holes; its
/// finest triangles 2^−`fine` tiles, its largest 2^`top` (repeating).
#[inline]
pub fn sierpinski(uv: Vec2, at: Vec2, scale: f32, fine: u32, top: u32) -> f32 {
    // skewed: the triangle's sides along s, t and s + t = constant
    let t = uv.y * (2.0 / 3f32.sqrt());
    let s = uv.x - 0.5 * t;
    let p = Vec2::new(s, t) * scale + at;
    let k = (1u32 << fine) as f32;
    let (x, y) = ((p.x * k).floor() as i64, (p.y * k).floor() as i64);
    // in it where no bit is in both (Pascal's triangle, odd entries)
    let mask = (1i64 << (fine + top)) - 1;
    if x & y & mask == 0 { 1.0 } else { -1.0 }
}

/// A Fractal floor's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FractalParams {
    pub kind: FractalKind,
    /// Iterations at the top (more = finer detail at the edge).
    pub iterations: u32,
    /// Julia: radius of the circle its constant drifts round.
    pub julia_shape: f32,
    pub zoom: bool,
    /// Doublings of magnification a minute.
    pub zoom_rate: f32,
    /// How far round the floor's centre the camera sees it well, tiles:
    /// the view keeps the fractal's edge within it.
    pub view: f32,
    /// Seeds the steering's choices.
    pub seed: u64,
}

impl Default for FractalParams {
    fn default() -> Self {
        Self { kind: FractalKind::Julia, iterations: 28, julia_shape: 0.7885, zoom: false, zoom_rate: ZOOM_RATE_DEFAULT, view: 6.0, seed: 0 }
    }
}

/// This frame's view of the fractal: what the shader and [`Fractal::tone`]
/// need.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FractalFrame {
    /// Julia: its fixed point; Sierpiński: the point it closes in on.
    pub at: Vec2,
    /// Complex-plane units per tile (Sierpiński: the scale).
    pub scale: f32,
    pub iterations: u32,
    /// The fade through grey between dives, 0..=1.
    pub fade: f32,
    /// Sierpiński: the finest and largest triangles' sizes (powers of two).
    pub fine: u32,
    pub top: u32,
    /// Colour cycling: how far the bands have moved on, turns.
    pub phase: f32,
}

/// Steering (Mandelbrot, Burning Ship): how often it looks for the
/// liveliest place in view, seconds (and at most every this many
/// doublings); candidates a side; samples a side round each; how long the
/// glide to it takes at a standstill, seconds.
const STEER_SECS: f32 = 1.0;
const STEER_DOUBLINGS: f32 = 0.5;
const STEER_GRID: usize = 7;
const STEER_SAMPLES: usize = 4;
const STEER_GLIDE: f32 = 1.5;
/// The still view's search: candidates a side, and how far from the set's
/// middle, complex units.
const PLACE_GRID: usize = 17;
const PLACE_SPAN: f64 = 1.6;

/// The steering's idea of nothing lively: a best score below this looks
/// further afield, up to this many times, 4 times as far each time.
const STEER_DULL: f32 = 0.02;
const STEER_WIDEN: u32 = 4;

/// A Mandelbrot (or `ship`: Burning Ship) tone at `c`, in double precision,
/// and how near the set it is (iterations to escape, of `iterations`; 1
/// inside).
fn tone64((cr, ci): (f64, f64), iterations: u32, ship: bool) -> (f32, f32) {
    let (mut zr, mut zi) = (0.0f64, 0.0f64);
    for n in 0..iterations {
        let r2 = zr * zr + zi * zi;
        if r2 > 16.0 {
            return (escaped(n, r2 as f32, 0.0), n as f32 / iterations as f32);
        }
        let y = if ship { 2.0 * (zr * zi).abs() } else { 2.0 * zr * zi };
        (zr, zi) = (zr * zr - zi * zi + cr, y + ci);
    }
    (-1.0, 1.0)
}

/// How lively the fractal is round `at`: its tones' variance over a square
/// `radius` across each way (0: all one tone, the set's inside or far out),
/// the more the nearer the set it reaches: there the detail goes on all the
/// way down, where the smooth bands further out only grow coarser. Speckle
/// (tones that jump from one point to the next, the Burning Ship's dust)
/// counts against it: on screen it is only noise.
fn contrast(at: (f64, f64), radius: f64, iterations: u32, ship: bool) -> f32 {
    let n = STEER_SAMPLES;
    let mut v = [0f32; STEER_SAMPLES * STEER_SAMPLES];
    let (mut near, mut rough) = (0f32, 0f32);
    let step = radius / 48.0;
    for (i, t) in v.iter_mut().enumerate() {
        let (x, y) = ((i % n) as f64 / (n - 1) as f64 * 2.0 - 1.0, (i / n) as f64 / (n - 1) as f64 * 2.0 - 1.0);
        let p = (at.0 + x * radius, at.1 + y * radius);
        let close;
        (*t, close) = tone64(p, iterations, ship);
        near = near.max(close);
        rough += (tone64((p.0 + step, p.1 + step * 0.6), iterations, ship).0 - *t).abs() / 2.0;
    }
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    let var = v.iter().map(|t| (t - mean) * (t - mean)).sum::<f32>() / v.len() as f32;
    let smooth = 1.0 - rough / v.len() as f32;
    var * (0.25 + near) * smooth * smooth * smooth
}

/// The liveliest of a `grid` × `grid` of places within `span` of `around`
/// (each judged over `radius`), the nearer ones a little favoured and ties
/// broken by `rng`. When nothing there is lively it looks further afield
/// (the view then glides over to it); `around` itself if nothing is.
fn liveliest(around: (f64, f64), span: f64, radius: f64, grid: usize, iterations: u32, ship: bool, rng: &mut fastrand::Rng) -> (f64, f64) {
    let mut best = (0.0f32, around);
    for widen in 0..=STEER_WIDEN {
        let span = span * 4f64.powi(widen as i32);
        for i in 0..grid * grid {
            let (x, y) = ((i % grid) as f64 / (grid - 1) as f64 * 2.0 - 1.0, (i / grid) as f64 / (grid - 1) as f64 * 2.0 - 1.0);
            let at = (around.0 + x * span, around.1 + y * span);
            let near = 1.0 - 0.3 * (x.hypot(y) / std::f64::consts::SQRT_2) as f32;
            let score = contrast(at, radius, iterations, ship) * near * (1.0 + 0.05 * rng.f32());
            if score > best.0 {
                best = (score, at);
            }
        }
        if best.0 >= STEER_DULL {
            break;
        }
    }
    best.1
}

#[derive(Debug, Clone)]
pub struct Fractal {
    params: FractalParams,
    /// Doublings dived so far.
    depth: f32,
    /// The dive (Mandelbrot, Burning Ship): which one (`None`: still), the
    /// view's centre, where it is gliding to, and when it last looked.
    dive: Option<usize>,
    centre: (f64, f64),
    goal: (f64, f64),
    since_steer: f32,
    rng: fastrand::Rng,
    /// The reference orbit of the centre.
    orbit: Vec<Vec2>,
    orbit_centre: (f64, f64),
    pub frame: FractalFrame,
}

impl Fractal {
    pub fn new(p: FractalParams) -> Self {
        let params = FractalParams {
            iterations: p.iterations.clamp(4, 128),
            zoom_rate: if p.zoom_rate.is_finite() { p.zoom_rate.clamp(0.0, ZOOM_RATE_MAX) } else { ZOOM_RATE_DEFAULT },
            julia_shape: if p.julia_shape.is_finite() { p.julia_shape.clamp(0.3, 1.2) } else { 0.7885 },
            view: if p.view.is_finite() { p.view.clamp(0.05, 1000.0) } else { 6.0 },
            ..p
        };
        let mut f = Self {
            params,
            depth: 0.0,
            dive: Some(usize::MAX),
            centre: (0.0, 0.0),
            goal: (0.0, 0.0),
            since_steer: 0.0,
            rng: fastrand::Rng::with_seed(p.seed ^ 0x00F2_AC7A),
            orbit: Vec::new(),
            orbit_centre: (f64::NAN, f64::NAN),
            frame: FractalFrame::default(),
        };
        f.refresh(0.0, 0.0);
        f
    }

    pub fn params(&self) -> &FractalParams {
        &self.params
    }

    /// The view's centre in the complex plane (Mandelbrot, Burning Ship).
    pub fn centre(&self) -> (f64, f64) {
        self.centre
    }

    /// Carry on from `old`'s dive.
    pub fn carry(&mut self, old: &Fractal, flow_time: f32, phase: f32) {
        if old.params.kind == self.params.kind && old.params.zoom == self.params.zoom {
            self.depth = old.depth;
            (self.dive, self.centre, self.goal, self.since_steer) = (old.dive, old.centre, old.goal, old.since_steer);
        }
        self.refresh(flow_time, phase);
    }

    /// Dive on by wall-clock `dt`; `flow_time` is the animated patterns'
    /// own time (the Julia constant's drift), `phase` the colour cycle's.
    pub fn advance(&mut self, dt: f32, flow_time: f32, phase: f32) {
        if self.params.zoom {
            self.depth += dt * self.params.zoom_rate / 60.0;
            self.since_steer += dt;
        }
        // glide toward the goal, faster than the zoom closes in on it
        let per_sec = self.params.zoom_rate / 60.0;
        let tau = STEER_GLIDE / (1.0 + 2.0 * per_sec);
        let k = (1.0 - (-dt / tau).exp()) as f64;
        self.centre = (self.centre.0 + (self.goal.0 - self.centre.0) * k, self.centre.1 + (self.goal.1 - self.centre.1) * k);
        self.refresh(flow_time, phase);
    }

    /// The dive's targets (Mandelbrot, Burning Ship).
    fn targets(&self) -> &'static [Target] {
        match self.params.kind {
            FractalKind::BurningShip => &SHIP_TARGETS,
            _ => &MANDELBROT_TARGETS,
        }
    }

    fn refresh(&mut self, flow_time: f32, phase: f32) {
        let p = self.params;
        let kind = p.kind;
        let (cycle, d) = if !p.zoom {
            (0usize, 0.0)
        } else if kind == FractalKind::Sierpinski {
            (0, self.depth.rem_euclid(SIERPINSKI_PERIOD))
        } else {
            ((self.depth / ZOOM_DEPTH).floor() as usize, self.depth.rem_euclid(ZOOM_DEPTH))
        };
        let fade = if p.zoom && kind.iterated() {
            let out = ((ZOOM_DEPTH - d) / ZOOM_FADE).clamp(0.0, 1.0);
            let inn = if cycle > 0 { (d / ZOOM_FADE).clamp(0.0, 1.0) } else { 1.0 };
            let f = out.min(inn);
            f * f * (3.0 - 2.0 * f)
        } else {
            1.0
        };
        let iterations = ((p.iterations as f32 + ZOOM_ITER * d) as u32).min(ITER_MAX);
        let scale = 2f32.powf(-d) / SCALE;
        let mut frame = FractalFrame { at: Vec2::ZERO, scale, iterations, fade, fine: 0, top: 0, phase };
        match kind {
            FractalKind::Julia => {
                // centred on its repelling fixed point (1 + √(1 − 4c)) / 2,
                // always on the set's edge, which moves with the constant
                let a = TAU * JULIA_TURN * flow_time;
                let c = Vec2::new(a.cos(), a.sin()) * p.julia_shape;
                let (wr, wi) = (1.0 - 4.0 * c.x as f64, -4.0 * c.y as f64);
                let r = (wr * wr + wi * wi).sqrt();
                let (sr, si) = (((r + wr) / 2.0).sqrt(), ((r - wr) / 2.0).sqrt().copysign(wi));
                frame.at = Vec2::new(((1.0 + sr) / 2.0) as f32, (si / 2.0) as f32);
            }
            FractalKind::Mandelbrot | FractalKind::BurningShip => {
                let ship = kind == FractalKind::BurningShip;
                let dive = p.zoom.then(|| cycle % self.targets().len());
                // the view as the camera sees it, complex units
                let view = p.view as f64 * scale as f64;
                if dive != self.dive {
                    self.dive = dive;
                    self.centre = match dive {
                        Some(i) if ship => ship_misiurewicz(self.targets()[i]),
                        Some(i) => misiurewicz(self.targets()[i]),
                        // still: the liveliest edge near the middle, so it
                        // runs past the floor's centre where the camera looks
                        None => {
                            let middle = if ship { SHIP_CENTRE } else { MANDELBROT_CENTRE };
                            liveliest(middle, PLACE_SPAN, view.min(0.5), PLACE_GRID, p.iterations, ship, &mut self.rng)
                        }
                    };
                    self.goal = self.centre;
                    self.since_steer = 0.0;
                }
                // diving: now and then, the liveliest place in view becomes
                // the goal, so the dive keeps to the edge's busiest parts
                let every = STEER_SECS.min(STEER_DOUBLINGS * 60.0 / p.zoom_rate.max(1e-3));
                if p.zoom && self.since_steer >= every {
                    self.since_steer = 0.0;
                    self.goal = liveliest(self.centre, view, view * 0.5, STEER_GRID, iterations, ship, &mut self.rng);
                }
                if self.centre != self.orbit_centre {
                    self.orbit = reference_orbit(self.centre, ITER_MAX as usize + 1, ship);
                    self.orbit_centre = self.centre;
                }
            }
            FractalKind::Newton => {}
            FractalKind::Sierpinski => {
                let top = if p.zoom { SIERPINSKI_TOP_ZOOM } else { SIERPINSKI_TOP };
                let size = (1u32 << top) as f32;
                frame.at = if p.zoom { Vec2::from(SIERPINSKI_TARGET) * size } else { Vec2::ZERO };
                frame.scale = 2f32.powf(-d);
                frame.fine = SIERPINSKI_FINE + d.ceil() as u32;
                frame.top = top;
            }
        }
        self.frame = frame;
    }

    /// The tone at `uv` (tile units) this frame, −1..=1.
    #[inline]
    pub fn tone(&self, uv: Vec2) -> f32 {
        let f = &self.frame;
        let z = uv * f.scale;
        let k = match self.params.kind {
            FractalKind::Julia => julia_near(z, f.at, f.iterations, f.phase),
            FractalKind::Mandelbrot => mandelbrot(z, &self.orbit, f.iterations, false, f.phase),
            FractalKind::BurningShip => mandelbrot(z, &self.orbit, f.iterations, true, f.phase),
            FractalKind::Newton => cycle_tone(newton(z, f.iterations), f.phase),
            FractalKind::Sierpinski => cycle_tone(sierpinski(uv, f.at, f.scale, f.fine, f.top), f.phase),
        };
        k * f.fade
    }

    /// For the GPU (`src/gpu/frame.wgsl`: fractal): the reference orbit;
    /// at x, y, iterations, scale; fade, orbit length, finest triangles;
    /// kind | zoom << 4 | largest triangles << 8.
    pub fn shader(&self) -> (Vec<[f32; 4]>, [f32; 4], [f32; 3], u32) {
        let f = &self.frame;
        let items: Vec<[f32; 4]> = match self.params.kind {
            FractalKind::Mandelbrot | FractalKind::BurningShip => self.orbit.iter().map(|z| [z.x, z.y, 0.0, 0.0]).collect(),
            _ => Vec::new(),
        };
        let n = items.len() as f32;
        (
            items,
            [f.at.x, f.at.y, f.iterations as f32, f.scale],
            [f.fade, n, f.fine as f32],
            self.params.kind.code() | (self.params.zoom as u32) << 4 | f.top << 8,
        )
    }
}

/// A tone moved on by `phase` turns round the colour cycle: each tone
/// travels the cosine it sits on, so tiles' tones swap smoothly through
/// grey and back (0 = as it was).
#[inline]
pub fn cycle_tone(k: f32, phase: f32) -> f32 {
    if phase == 0.0 {
        return k;
    }
    (k.clamp(-1.0, 1.0).acos() + TAU * phase).cos()
}
#[cfg(test)]
mod tests {
    use super::*;

    fn orbit_of(c: (f64, f64), n: usize) -> Vec<(f64, f64)> {
        let mut z = (0.0f64, 0.0f64);
        let mut v = vec![z];
        for _ in 0..n {
            z = (z.0 * z.0 - z.1 * z.1 + c.0, 2.0 * z.0 * z.1 + c.1);
            v.push(z);
        }
        v
    }

    #[test]
    fn dive_targets_are_misiurewicz_points() {
        let ship_orbit = |c: (f64, f64), n: usize| {
            let mut z = (0.0f64, 0.0f64);
            let mut v = vec![z];
            for _ in 0..n {
                z = (z.0 * z.0 - z.1 * z.1 + c.0, 2.0 * (z.0 * z.1).abs() + c.1);
                v.push(z);
            }
            v
        };
        for (ship, targets) in [(false, &MANDELBROT_TARGETS[..]), (true, &SHIP_TARGETS[..])] {
            for &t in targets {
                let c = if ship { ship_misiurewicz(t) } else { misiurewicz(t) };
                assert!((c.0 - t.0).abs() + (c.1 - t.1).abs() < 1e-6, "{t:?} → {c:?}");
                let (k, p) = (t.2 as usize, t.3 as usize);
                let o = if ship { ship_orbit(c, k + p) } else { orbit_of(c, k + p) };
                let gap = (o[k + p].0 - o[k].0).hypot(o[k + p].1 - o[k].1);
                assert!(gap < 1e-9, "{t:?}: lands on its cycle ({gap})");
                // and not sooner: a true preperiod k
                let early = (o[k - 1 + p].0 - o[k - 1].0).hypot(o[k - 1 + p].1 - o[k - 1].1);
                assert!(early > 1e-3, "{t:?}: preperiod {k} ({early})");
                // its reference orbit stays on the cycle a good way (rounding
                // carries it off in the end, where the rebasing takes over)
                assert!(reference_orbit(c, 500, ship).len() > 30, "{t:?}");
            }
        }
        // on the real axis the Burning Ship is the Mandelbrot set
        let c = ship_misiurewicz(SHIP_TARGETS[0]);
        assert_eq!(reference_orbit(c, 200, true), reference_orbit(c, 200, false));
    }
    /// The perturbed iteration gives what plain iteration does where plain
    /// iteration is still precise.
    #[test]
    fn perturbation_matches_plain_iteration() {
        let c0 = misiurewicz(MANDELBROT_TARGETS[1]);
        let orbit = reference_orbit(c0, 400, false);
        let ship_orbit = reference_orbit(c0, 400, true);
        let mut checked = 0;
        for i in 0..400 {
            let dc = Vec2::new((i % 20) as f32 - 9.5, (i / 20) as f32 - 9.5) * 0.013;
            let c = Vec2::new(c0.0 as f32, c0.1 as f32) + dc;
            let plain = |ship: bool| {
                let mut z = Vec2::ZERO;
                for n in 0..200 {
                    let r2 = z.length_squared();
                    if r2 > 16.0 {
                        return escaped(n, r2, 0.0);
                    }
                    let y = if ship { 2.0 * (z.x * z.y).abs() } else { 2.0 * z.x * z.y };
                    z = Vec2::new(z.x * z.x - z.y * z.y + c.x, y + c.y);
                }
                -1.0
            };
            for (ship, o) in [(false, &orbit), (true, &ship_orbit)] {
                let (a, b) = (mandelbrot(dc, o, 200, ship, 0.0), plain(ship));
                // (points right at the edge can go either way)
                if (a - b).abs() > 0.05 {
                    assert!(a > -1.0 && b > -1.0, "ship {ship} at {dc:?}: {a} vs {b}");
                } else {
                    checked += 1;
                }
            }
        }
        assert!(checked > 760, "{checked}");
        // Julia near its fixed point: the same as from the point itself
        let f = Fractal::new(FractalParams { kind: FractalKind::Julia, iterations: 64, julia_shape: 0.7885, zoom: true, zoom_rate: 6.0, ..FractalParams::default() });
        let zs = f.frame.at;
        // (the constant at the start: 0.7885 on the real axis)
        let c = Vec2::new(0.7885, 0.0);
        assert!((cmul(zs, zs) + c - zs).length() < 1e-5, "a fixed point");
        for i in 0..100 {
            let d = Vec2::new((i % 10) as f32 - 4.5, (i / 10) as f32 - 4.5) * 0.07;
            let (a, b) = (julia_near(d, zs, 64, 0.0), julia(zs + d, c, 64, 0.0));
            assert!((a - b).abs() < 0.05 || (a > -1.0 && b > -1.0), "{d:?}: {a} vs {b}");
        }
    }

    fn tones(f: &Fractal) -> Vec<f32> {
        (0..900).map(|i| f.tone(Vec2::new((i % 30) as f32 * 0.4 - 6.0, (i / 30) as f32 * 0.4 - 6.0))).collect()
    }

    #[test]
    fn every_kind_has_both_tones_flat_and_deep() {
        for kind in FractalKind::ALL {
            for zoom in [false, true] {
                let mut f = Fractal::new(FractalParams { kind, iterations: 28, julia_shape: 0.7885, zoom, zoom_rate: 60.0, ..FractalParams::default() });
                // dive 30 doublings
                for _ in 0..60 {
                    f.advance(0.5, 0.0, 0.0);
                }
                let v = tones(&f);
                assert!(v.iter().all(|t| (-1.0..=1.0).contains(t)), "{kind:?} {zoom}");
                let (lo, hi) = (v.iter().copied().fold(f32::MAX, f32::min), v.iter().copied().fold(f32::MIN, f32::max));
                assert!(hi - lo > 0.8, "{kind:?} zoom {zoom}: detail at depth {} ({lo}..{hi})", f.depth);
            }
        }
    }

    #[test]
    fn the_zoom_deepens_adds_iterations_fades_and_starts_again() {
        let p = FractalParams { kind: FractalKind::Mandelbrot, iterations: 28, julia_shape: 0.7885, zoom: true, zoom_rate: 60.0, ..FractalParams::default() };
        let mut f = Fractal::new(p);
        let start = f.frame;
        assert_eq!((start.scale, start.iterations, start.fade), (1.0 / SCALE, 28, 1.0));
        f.advance(10.0, 0.0, 0.0);
        assert!((f.frame.scale - start.scale / 1024.0).abs() < 1e-9, "10 doublings in 10 s at 60 a minute");
        assert_eq!(f.frame.iterations, 28 + 50);
        // the end of a dive fades out, the next fades in at another target
        f.advance(ZOOM_DEPTH - 10.0 - 0.5, 0.0, 0.0);
        assert!(f.frame.fade < 0.6);
        f.advance(0.5, 0.0, 0.0);
        assert!(f.frame.fade < 0.01 && f.dive == Some(1));
        f.advance(ZOOM_FADE, 0.0, 0.0);
        assert_eq!(f.frame.fade, 1.0);
        // no zoom: still
        let mut still = Fractal::new(FractalParams { zoom: false, ..p });
        let before = tones(&still);
        still.advance(30.0, 3.0, 0.0);
        assert_eq!(tones(&still), before);
        // the triangle: a period down it looks as it did at the top, so the
        // dive repeats seamlessly, with no fade
        let mut s = Fractal::new(FractalParams { kind: FractalKind::Sierpinski, ..p });
        let a = tones(&s);
        s.depth = SIERPINSKI_PERIOD - 1e-4;
        s.refresh(0.0, 0.0);
        assert_eq!(s.frame.fade, 1.0);
        let b = tones(&s);
        let same = a.iter().zip(&b).filter(|(x, y)| x == y).count();
        assert!(same > 880, "{same} of 900 the same a period down");
        s.depth = 1.5;
        s.refresh(0.0, 0.0);
        let mid = tones(&s);
        assert!(mid.iter().zip(&a).filter(|(x, y)| x != y).count() > 50, "and different on the way");
    }

    /// The tones' spread within `view` tiles of the floor's centre.
    fn spread_in_view(f: &Fractal, view: f32) -> f32 {
        let v: Vec<f32> = (0..400).map(|i| f.tone(Vec2::new((i % 20) as f32 / 9.5 - 1.0, (i / 20) as f32 / 9.5 - 1.0) * view)).collect();
        v.iter().copied().fold(f32::MIN, f32::max) - v.iter().copied().fold(f32::MAX, f32::min)
    }

    #[test]
    fn the_edge_stays_where_the_camera_looks() {
        // big tiles: the camera sees a small part of the plane, which must
        // still hold some of the set's edge, flat and all the way down a dive
        for kind in [FractalKind::Mandelbrot, FractalKind::BurningShip] {
            for view in [0.3f32, 2.0] {
                let p = FractalParams { kind, view, zoom: false, ..FractalParams::default() };
                let still = Fractal::new(p);
                assert!(spread_in_view(&still, view) > 0.5, "{kind:?} still, view {view}");
                let mut f = Fractal::new(FractalParams { zoom: true, zoom_rate: 60.0, seed: 3, ..p });
                let start = f.centre();
                let mut dull = 0;
                for step in 0..340 {
                    f.advance(0.1, 0.0, 0.0);
                    if step % 20 == 19 && spread_in_view(&f, view) < 0.3 {
                        dull += 1;
                    }
                }
                assert!(dull <= 2, "{kind:?} view {view}: {dull} of 17 looks at depth dull");
                assert_ne!(f.centre(), start, "{kind:?}: the dive steered");
            }
        }
    }

    #[test]
    fn colour_cycling_moves_tones_round() {
        assert_eq!(cycle_tone(0.3, 0.0), 0.3);
        assert!((cycle_tone(0.3, 1.0) - 0.3).abs() < 1e-5, "a whole turn: as it was");
        assert!((cycle_tone(1.0, 0.5) + 1.0).abs() < 1e-5, "half a turn: light to dark");
        // the escape bands move with the phase, the inside stays
        let a = mandelbrot(Vec2::new(0.0, 0.0), &reference_orbit((-0.75, 0.1), 200, false), 64, false, 0.0);
        let b = mandelbrot(Vec2::new(0.0, 0.0), &reference_orbit((-0.75, 0.1), 200, false), 64, false, 0.25);
        assert!(a > -1.0 && (a - b).abs() > 0.05, "{a} {b}");
        assert_eq!(julia(Vec2::ZERO, Vec2::new(-0.1, 0.1), 28, 0.4), -1.0);
    }

    #[test]
    fn sierpinski_is_the_gasket() {
        let skew = |s: f32, t: f32| Vec2::new(s + 0.5 * t, t * 3f32.sqrt() / 2.0);
        // corners in, the middle triangle's centre out, the down half out
        assert_eq!(sierpinski(skew(0.01, 0.01), Vec2::ZERO, 1.0, 3, 4), 1.0);
        assert_eq!(sierpinski(skew(5.0, 5.0), Vec2::ZERO, 1.0, 3, 4), -1.0);
        assert_eq!(sierpinski(skew(2.5, 2.5), Vec2::ZERO, 1.0, 3, 4), -1.0, "a quarter-size hole");
        assert_eq!(sierpinski(skew(1.2, 0.3), Vec2::ZERO, 1.0, 3, 4), 1.0, "between the holes");
        assert_eq!(sierpinski(skew(12.0, 12.0), Vec2::ZERO, 1.0, 3, 4), -1.0);
        assert_eq!(sierpinski(skew(15.9, 0.05), Vec2::ZERO, 1.0, 3, 4), 1.0);
        // it repeats every 16 tiles
        assert_eq!(sierpinski(skew(16.01, 16.01), Vec2::ZERO, 1.0, 3, 4), 1.0);
        assert_eq!("Burning Ship".parse::<FractalKind>().unwrap(), FractalKind::BurningShip);
        assert_eq!("sierpinski-triangle".parse::<FractalKind>().unwrap(), FractalKind::Sierpinski);
        assert!("cantor".parse::<FractalKind>().is_err());
    }
}
