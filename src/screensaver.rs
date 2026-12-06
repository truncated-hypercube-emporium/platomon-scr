//! Screensaver planning: a random but cheap configuration (with the user's
//! fixed choices from the configuration dialog on top), a text size chosen so
//! rendering at the display's refresh rate stays within a CPU budget on this
//! machine, and the OLED burn-in pixel shift.

use std::time::Instant;

use crate::config::{Config, SlotSpec};
pub use crate::drive::{Binding, DELTA_PERIOD_DEFAULT, DELTA_PERIOD_RANGE, Drive, Input, MAX_SOLIDS};
use crate::metrics::{Channel, MetricKind, MetricSpec};
use crate::render::{RenderSettings, Renderer, TraceSettings};
use crate::scene::camera::{CameraMode, CameraParams, OrbitDir};
use crate::scene::ground::{Pattern, Spin};
use crate::scene::lights::{INTENSITY_RANGE, LightMotion, LightStyle, MAX_DYN_LIGHTS};
use crate::scene::sdf::SolidKind;
use crate::scene::{AnimParams, BounceMode, FloorSound, FractalKind, Layout, OrbitCenter, Ordering, Scene, SlotLayout};
use crate::audio::{MAX_CHANNELS, SoundChannel, SoundSource, SoundTuning};
use crate::color::{self, ColorBy};

/// The primary display as Windows reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Display {
    pub width: u32,
    pub height: u32,
    /// Hz; 0 or 1 = unknown ("hardware default").
    pub refresh: u32,
}

/// Share of wall time spent rendering at the full frame rate (all cores).
pub const RENDER_BUDGET: f32 = 0.15;
/// Font height range for the budget sizing, pixels (before the density
/// factor).
pub const FONT_MIN: i16 = 8;
pub const FONT_MAX: i16 = 40;
/// Smallest font after the density factor, pixels (low enough that every
/// rendering resolution up to Boiler mode, 6x, still differs).
pub const FONT_FLOOR: i16 = 2;
/// Width / height of a Consolas cell (only used to plan; the real value is
/// measured once the font is set).
pub const EST_CHAR_ASPECT: f32 = 0.55;
/// Frame-rate cap range when following the refresh rate.
pub const FPS_CAP: (f32, f32) = (30.0, 240.0);

fn range(rng: &mut fastrand::Rng, lo: f32, hi: f32) -> f32 {
    lo + (hi - lo) * rng.f32()
}

fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

/// Frame-rate ceiling for a display: its refresh rate, clamped.
pub fn fps_for(d: &Display) -> f32 {
    if d.refresh <= 1 { 60.0 } else { (d.refresh as f32).clamp(FPS_CAP.0, FPS_CAP.1) }
}

/// A random configuration. Only cheap rendering settings are used: 1 sample
/// per pixel, 1 bounce, adaptive quality on.
pub fn randomize(rng: &mut fastrand::Rng, d: &Display) -> Config {
    let mut c = Config {
        spp: SCR_SPP,
        bounces: SCR_BOUNCES,
        adaptive_quality: true,
        fps_max: fps_for(d),
        seed: Some(rng.u64(..)),
        ..Config::default()
    };

    // metrics and solids
    let mut show: Vec<String> = ["cpu", "ram", "disk", "net", "gpu"].map(String::from).to_vec();
    for extra in ["nic", "disk-dev"] {
        if rng.bool() {
            show.push(extra.to_string());
        }
    }
    let mut kinds = SolidKind::ALL.to_vec();
    rng.shuffle(&mut kinds);
    for (m, k) in show.iter().zip(&kinds) {
        c.solids.insert(m.clone(), k.id().to_string());
    }
    c.show = show;
    c.layout = match rng.u8(0..23) {
        0..=5 => Layout::Rings,
        6..=11 => Layout::Sphere,
        12..=14 => Layout::Line,
        15..=16 => Layout::Stack,
        17..=18 => Layout::Orbit,
        19..=20 => Layout::Solar,
        _ => Layout::Bounce,
    };
    // orbits of their own each run (the Layout dialog's sliders override)
    c.orbit_velocity = round2(range(rng, 0.2, 0.6));
    c.orbit_inclination = range(rng, 0.0, 45.0).round();
    c.orbit_eccentricity = round2(range(rng, 0.0, 0.4));
    c.orbit_variation = round2(range(rng, 0.1, 0.7));
    // and hops of their own (the path is the Layout dialog's)
    c.bounce_height = range(rng, 2.0, 7.0).round();
    c.bounce_period = (range(rng, 1.5, 4.0) * 4.0).round() / 4.0;
    c.bounce_offset = round2(range(rng, 0.3, 0.7));

    // camera
    c.camera = match rng.u8(0..28) {
        0..=2 => CameraMode::Static,
        3..=8 => CameraMode::Orbit,
        9..=13 => CameraMode::Focus,
        14..=16 => CameraMode::Tilt,
        17..=19 => CameraMode::Resonance,
        20..=21 => CameraMode::Pendulum,
        22..=23 => CameraMode::Figure8,
        24..=25 => CameraMode::Swoop,
        _ => CameraMode::Ellipse,
    };
    c.orbit_period = range(rng, 40.0, 120.0).round();
    c.orbit_dir = OrbitDir::Random;
    c.orbit_bob = round2(range(rng, 0.0, 0.6));
    c.focus_zoom = round2(range(rng, 0.3, 0.85));
    c.focus_tau = round2(range(rng, 1.0, 3.0));

    // background
    c.bg_lum = [0.0, 1.0, 1.0, 2.0, 2.0, 3.0, 4.0, 5.0, 6.0][rng.usize(0..9)];
    c.bg_pattern = Pattern::ALL[rng.usize(0..Pattern::ALL.len())];
    c.bg_contrast = round2(range(rng, 0.3, 0.9));
    c.bg_scale = round2(range(rng, 0.7, 2.5));
    if rng.bool() {
        c.bg_scroll = [round2(range(rng, -0.4, 0.4)), round2(range(rng, -0.4, 0.4))];
    }
    if rng.u8(0..10) < 4 {
        c.bg_sway = round2(range(rng, 0.2, 1.0));
        c.bg_sway_period = range(rng, 6.0, 20.0).round();
    }
    c.bg_rotate = [Spin::Off, Spin::Cw, Spin::Ccw][rng.usize(0..3)];
    c.bg_rotate_period = range(rng, 25.0, 90.0).round();
    c.bg_waves = rng.u32(5..=12);
    c.bg_wave_speed = (range(rng, 0.2, 1.2) * 10.0).round() / 10.0;
    c.bg_drops = rng.u32(6..=24);
    c.bg_wind = (range(rng, 0.0, 360.0) / 5.0).floor() * 5.0;
    c.bg_julia_shape = (range(rng, 0.72, 0.82) * 200.0).round() / 200.0;
    c.bg_fractal = FractalKind::ALL[rng.usize(0..FractalKind::ALL.len())];
    c.bg_zoom = rng.u8(0..3) == 0;
    c.bg_zoom_rate = range(rng, 3.0, 12.0).round();
    // now and then a random look's floor cycles its colours, slowly
    c.bg_cycle = if rng.u8(0..5) == 0 { range(rng, 1.0, 6.0).round() } else { 0.0 };
    c.bg_dot_spacing = round2(range(rng, 0.8, 1.6));
    c.bg_dot_size = round2(c.bg_dot_spacing * range(rng, 0.3, 0.8));
    c.bg_dot_variability = if rng.bool() { 0.0 } else { round2(range(rng, 0.2, 0.8)) };
    c.bg_invert_half = rng.u8(0..4) == 0;

    // colour
    if rng.u8(0..10) >= 3 {
        let presets: Vec<&str> = color::PRESETS.iter().map(|p| p.0).filter(|id| *id != "grey").collect();
        c.color = presets[rng.usize(0..presets.len())].to_string();
        c.color_by = match rng.u8(0..20) {
            0..=7 => ColorBy::Lum,
            8..=12 => ColorBy::Load,
            13..=15 => ColorBy::Spin,
            _ => ColorBy::Sound,
        };
        c.bg_color = match rng.u8(0..20) {
            0..=11 => color::BG_COLOR_DEFAULT.to_string(),
            12..=14 => "match".to_string(),
            15..=16 => "off".to_string(),
            _ => presets[rng.usize(0..presets.len())].to_string(),
        };
        c.color_reverse = rng.u8(0..20) < 3;
    }

    // overlays and the rest
    c.wireframe = rng.u8(0..20) < 7;
    // No corner legend in the screensaver.
    c.legend = false;
    c.fps_invert = rng.u8(0..4) == 0;
    c.show_stats = rng.u8(0..5) == 0;
    c.sanitize();
    c
}

pub fn anim_params(cfg: &Config) -> AnimParams {
    AnimParams { min_scale: cfg.min_scale, max_scale: cfg.max_scale, idle_spin: cfg.idle_spin, max_spin: cfg.max_spin }
}

pub fn camera_params(cfg: &Config) -> CameraParams {
    CameraParams {
        mode: cfg.camera,
        period: cfg.orbit_period,
        dir: cfg.orbit_dir,
        radius: cfg.orbit_radius,
        height: cfg.orbit_height,
        bob: cfg.orbit_bob,
        seed: cfg.seed,
        focus_zoom: cfg.focus_zoom,
        focus_tau: cfg.focus_tau,
        auto_distance: cfg.auto_distance,
        fov: cfg.camera_fov,
    }
}

/// The scene for `cfg`'s resolved slots, with its layout and background.
pub fn build_scene(cfg: &Config, slots: &[SlotSpec]) -> Scene {
    let layouts: Vec<SlotLayout> = slots.iter().map(|s| SlotLayout { solid: s.solid, ring: s.ring }).collect();
    let mut scene =
        Scene::arranged(&layouts, &anim_params(cfg), &camera_params(cfg), &cfg.arrangement(slots)).with_ground(&cfg.ground_params());
    scene.set_dynamic_lights(cfg.dyn_lights as usize, cfg.dyn_motion, &cfg.dyn_light_colors(), cfg.seed.unwrap_or(0));
    scene.dyn_lights.set_look(cfg.dyn_style, cfg.dyn_intensity);
    scene.set_expansion_radius(cfg.explode_radius);
    scene
}

/// Render settings for `cfg` (no picture-ratio framing: the screen is filled).
pub fn render_settings(cfg: &Config, char_aspect: f32) -> RenderSettings {
    RenderSettings {
        spp: cfg.spp,
        trace: TraceSettings { bounces: cfg.bounces, max_steps: cfg.max_steps, max_dist: cfg.max_dist, ..TraceSettings::default() }
            .with_far_ground(cfg.far_ground),
        char_aspect,
        fit_aspect: None,
    }
}

/// Render time per cell for `cfg`'s scene at full load, seconds (all cores,
/// median of several frames).
pub fn seconds_per_cell(cfg: &Config) -> Result<f32, String> {
    let slots = cfg.resolve_slots()?;
    let anim = anim_params(cfg);
    let mut scene = build_scene(cfg, &slots);
    // Worst case: every solid at full size.
    let ch = vec![Channel { available: true, level: 1.0, spin_y: 1.0, spin_x: 0.3, activity: 1.0 }; slots.len()];
    // ...each at the costliest curvature it can reach
    for (i, s) in slots.iter().enumerate() {
        scene.set_curvature(i, s.worst_curvature());
        scene.set_truncation(i, s.worst_truncation());
    }
    for _ in 0..5 {
        scene.update(&ch, &anim, 0.1);
    }
    let rs = render_settings(cfg, EST_CHAR_ASPECT);
    let (w, h) = (160, 50);
    let mut r = Renderer::new();
    for _ in 0..2 {
        r.render(&scene, w, h, &rs);
    }
    let mut times: Vec<f32> = (0..7)
        .map(|_| {
            let t = Instant::now();
            r.render(&scene, w, h, &rs);
            t.elapsed().as_secs_f32()
        })
        .collect();
    times.sort_by(f32::total_cmp);
    Ok((times[times.len() / 2] / (w * h) as f32).max(1e-9))
}

/// Font height (pixels) so a full-screen grid rendered at `fps` keeps
/// rendering within `budget` (share of wall time on all cores, e.g.
/// [`RENDER_BUDGET`]). Returns (height, est. cols, est. rows).
pub fn font_height(d: &Display, fps: f32, sec_per_cell: f32, budget: f32) -> (i16, u32, u32) {
    let (w, h) = (d.width.max(320) as f32, d.height.max(200) as f32);
    let cells = budget.clamp(0.01, 1.0) / (fps.max(1.0) * sec_per_cell.max(1e-9));
    // cols = rows · (w/h) / aspect  ⇒  rows = √(cells · aspect · h / w)
    let rows = (cells * EST_CHAR_ASPECT * h / w).sqrt().max(1.0);
    let px = (h / rows).ceil().clamp(FONT_MIN as f32, FONT_MAX as f32) as i16;
    let rows = (h / px as f32).floor() as u32;
    let cols = (w / (px as f32 * EST_CHAR_ASPECT)).floor() as u32;
    (px, cols, rows)
}

/// Divide the budget-sized font height by `density` (glyphs per axis per
/// budget glyph; never below [`FONT_FLOOR`]). Returns (height, est. cols,
/// est. rows).
pub fn apply_density(d: &Display, px: i16, density: u8) -> (i16, u32, u32) {
    let px = ((px as f32 / density.max(1) as f32).round() as i16).max(FONT_FLOOR);
    let (w, h) = (d.width.max(320) as f32, d.height.max(200) as f32);
    (px, (w / (px as f32 * EST_CHAR_ASPECT)).floor() as u32, (h / px as f32).floor() as u32)
}

/// Everything the launcher needs for one run.
#[derive(Debug, Clone)]
pub struct Plan {
    pub config: Config,
    pub font_px: i16,
    pub est_grid: (u32, u32),
    pub sec_per_cell: f32,
    pub budget: f32,
    pub settings: ScrSettings,
}

/// Random look, then the user's fixed choices from `s` on top; frame-rate
/// cap and CPU budget from `s`; text size from a speed test.
pub fn plan(d: &Display, seed: u64, s: &ScrSettings) -> Result<Plan, String> {
    let config = plan_config(d, seed, s);
    let spc = seconds_per_cell(&config)?;
    let (font_px, cols, rows) = text_size(d, &config, s, spc);
    Ok(Plan { config, font_px, est_grid: (cols, rows), sec_per_cell: spc, budget: s.budget(), settings: s.clone() })
}

/// The text size for `s` on `d` (font height, est. cols, est. rows): the
/// manual resolution, or what keeps `config`'s frame rate within the CPU
/// budget at the speed test's `sec_per_cell`.
pub fn text_size(d: &Display, config: &Config, s: &ScrSettings, sec_per_cell: f32) -> (i16, u32, u32) {
    if s.density_manual {
        manual_font(d, s.density)
    } else {
        let (px, ..) = font_height(d, config.fps_max, sec_per_cell, s.budget());
        apply_density(d, px, s.density)
    }
}

/// Manual rendering resolution: rows of text on the screen at Standard
/// (each step adds as many again: Double = 120, Boiler mode = 360).
pub const MANUAL_ROWS: u32 = 60;

/// The font for a manual rendering resolution: the display's height over
/// [`MANUAL_ROWS`] × `density` rows (never below [`FONT_FLOOR`] or above
/// [`FONT_MAX`]). Returns (height, est. cols, est. rows).
pub fn manual_font(d: &Display, density: u8) -> (i16, u32, u32) {
    let h = d.height.max(200) as f32;
    let rows = (MANUAL_ROWS * density.max(1) as u32) as f32;
    let px = (h / rows).round().clamp(FONT_FLOOR as f32, FONT_MAX as f32) as i16;
    apply_density(d, px, 1)
}

/// The settings that set the text size (CPU budget, density, and the
/// frame-rate cap the budget is spread over). A running preview applies
/// every setting live, these by re-sizing its text.
pub const TEXT_SIZE_KEYS: [&str; 5] = ["budget", "overdrive", "density", "density_manual", "fps_cap"];

/// Whether `edited` changes a setting that sets the text size (see
/// [`TEXT_SIZE_KEYS`]).
pub fn text_size_changed(running: &ScrSettings, edited: &ScrSettings) -> bool {
    (running.budget_pct, running.overdrive, running.density, running.density_manual, running.fps_cap)
        != (edited.budget_pct, edited.overdrive, edited.density, edited.density_manual, edited.fps_cap)
}

/// Settings as a running preview is sent them: one `key=value` per line
/// (what isn't there is at its default).
pub fn preview_text(s: &ScrSettings) -> String {
    s.to_pairs().into_iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={v}\n")).collect()
}

/// Settings from [`preview_text`] (defaults for anything missing).
pub fn preview_settings(text: &str) -> ScrSettings {
    let pairs: Vec<(&str, &str)> = text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect();
    ScrSettings::from_lookup(|k| pairs.iter().find(|(pk, _)| *pk == k).map(|(_, v)| v.to_string()))
}

/// Settings as a preview's arguments: `--set KEY=VALUE` for each one that
/// isn't at its default.
pub fn launch_args(s: &ScrSettings) -> Vec<String> {
    let plain = ScrSettings::default();
    let pairs = plain.to_pairs();
    // (the solids together: one left out would move the others up)
    let solids = s.solids != plain.solids;
    let pairs = s
        .to_pairs()
        .into_iter()
        .filter(|p| !p.1.is_empty() && (!pairs.contains(p) || (solids && SOLID_KEYS.contains(&p.0))))
        .collect::<Vec<_>>()
        .into_iter();
    pairs.flat_map(|(k, v)| ["--set".to_string(), format!("{k}={v}")]).collect()
}

/// What a preview was started with: `[full] [--live] [--set KEY=VALUE]...`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Launch {
    /// Full screen instead of in a window.
    pub full: bool,
    /// Further settings come over standard input ([`read_edits`]), and the
    /// preview closes when it does.
    pub live: bool,
    /// The settings given (the rest at their defaults); `None`: none were,
    /// so the saved ones apply.
    pub settings: Option<ScrSettings>,
}

/// A preview's arguments (after `/w`).
pub fn parse_launch(args: &[String]) -> Result<Launch, String> {
    let known: Vec<&str> = ScrSettings::default().to_pairs().into_iter().map(|p| p.0).collect();
    let (mut l, mut pairs) = (Launch::default(), Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.trim_start_matches(['/', '-']).to_ascii_lowercase().as_str() {
            "full" => l.full = true,
            "live" => l.live = true,
            "set" => {
                let (k, v) = it.next().and_then(|v| v.split_once('=')).ok_or("--set needs KEY=VALUE")?;
                if !known.contains(&k) {
                    return Err(format!("there is no setting called '{k}'"));
                }
                pairs.push((k, v));
            }
            _ => return Err(format!("unknown argument '{a}' (full, --live, --set KEY=VALUE)")),
        }
    }
    if !pairs.is_empty() {
        // (the last one given wins)
        l.settings = Some(ScrSettings::from_lookup(|k| pairs.iter().rev().find(|p| p.0 == k).map(|p| p.1.to_string())));
    }
    Ok(l)
}

/// The most one edit may be, bytes.
const EDIT_MAX: u64 = 64 * 1024;

/// Read edits until the other side closes: [`preview_text`] after
/// [`preview_text`], each ended by an empty line. One cut short is dropped.
pub fn read_edits(mut from: impl std::io::BufRead, mut edit: impl FnMut(ScrSettings)) {
    use std::io::{BufRead, Read};
    let (mut text, mut line) = (String::new(), Vec::new());
    loop {
        line.clear();
        match from.by_ref().take(EDIT_MAX).read_until(b'\n', &mut line) {
            Ok(n) if n > 0 && line.last() == Some(&b'\n') => {}
            _ => return,
        }
        let l = String::from_utf8_lossy(&line);
        if !l.trim().is_empty() {
            text += &l;
            if text.len() as u64 > EDIT_MAX {
                return;
            }
        } else if !text.is_empty() {
            edit(preview_settings(&text));
            text.clear();
        }
    }
}

/// The run's config for `s`: [`plan`] without the speed test and text size
/// (a running preview re-plans with this when the settings change; the
/// same seed keeps the same random look).
pub fn plan_config(d: &Display, seed: u64, s: &ScrSettings) -> Config {
    let mut rng = fastrand::Rng::with_seed(seed);
    let mut config = randomize(&mut rng, d);
    s.apply(&mut config);
    // A random look colours by sound only when the sound halo (and so the
    // output-device meter) is on.
    // Neither does any look when the Inputs dialog's sound is off.
    let deaf = s.sound_source == SoundSource::Off;
    if (deaf || s.random && !s.sound) && config.color_by == ColorBy::Sound {
        config.color_by = ColorBy::Load;
    }
    config.colors = s.colors;
    config.auto_distance = s.auto_distance;
    config.far_ground = s.far_ground;
    config.floor_clearance = s.floor_clearance;
    config.dyn_lights = s.dyn_lights as u32;
    config.bg_sound = if deaf { FloorSound::Off } else { s.bg_sound };
    config.solar_sun = s.solar_sun;
    config.dyn_motion = s.dyn_motion;
    config.dyn_palette = s.dyn_palette.clone();
    config.dyn_style = s.dyn_style;
    config.dyn_intensity = s.dyn_intensity as f32;
    config.dyn_react = s.dyn_react && !deaf;
    config.tag_fixed_len = s.tag_fixed;
    config.tag_place = s.tag_place;
    config.halo_color = s.halo_color;
    config.ordering = s.ordering;
    config.orbit_center = s.orbit_center;
    config.bounce_mode = s.bounce_mode;
    config.adaptive_quality = s.adaptive;
    config.gpu = s.space_heater;
    config.gpu_pixels = s.space_heater && s.space_heater_pixels;
    if !s.random {
        // a chosen look keeps its floor as the dialog shows it: Background
        // sliders on auto at their defaults (not the random roll's scroll,
        // sway or pattern shape); it turns as Floor turn says (in apply)
        for t in TUNABLES.iter().filter(|t| t.panel == Panel::Background) {
            set_tunable(&mut config, t.key, tunable_auto(t.key));
        }
    }
    for &(k, v) in &s.tuning {
        set_tunable(&mut config, k, v);
    }
    config.fps_max = match s.fps_cap {
        Some(f) => (f as f32).clamp(FPS_CAP.0, FPS_CAP.1),
        None => fps_for(d),
    };
    config.sanitize();
    match s.levels {
        Levels::L8 => config.ramp = crate::ascii::RAMP_8.to_string(),
        Levels::L16 => config.ramp = crate::ascii::DEFAULT_RAMP.to_string(),
        Levels::L32 => config.ramp = crate::ascii::RAMP_32.to_string(),
    }
    if s.custom_ramp && ramp_problem(&s.ramp).is_none() {
        config.ramp = s.ramp.clone();
    }
    config
}

impl Plan {
    /// The config as TOML, with a header recording how it was chosen.
    pub fn to_toml(&self, d: &Display, seed: u64) -> String {
        format!(
            "# platomon screensaver run (seed {seed})\n\
             # display {}x{} @ {} Hz -> fps_max {}\n\
             # render {:.3} us/cell -> Consolas {} px, about {}x{} cells, budget {:.0}% of wall time\n\n{}",
            d.width,
            d.height,
            d.refresh,
            self.config.fps_max,
            self.sec_per_cell * 1e6,
            self.font_px,
            self.est_grid.0,
            self.est_grid.1,
            self.budget * 100.0,
            self.config.to_toml()
        )
    }
}

// ------------------------------------------------------------------ settings

/// How tag text is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagText {
    /// Sized to the text: one line from [`TAG_BLOCK_PX`] up, then block
    /// letters, larger the finer the text ([`TAG_AUTO_SCALES`]).
    Auto,
    Line,
    /// Three-row block letters drawn 1 to [`TAG_SCALE_MAX`] times as large.
    Blocks(u8),
}

/// Below this text height (pixels) [`TagText::Auto`] uses block letters.
pub const TAG_BLOCK_PX: i16 = 10;
/// [`TagText::Auto`]'s block letter size by text height: (from this many
/// pixels up, scale). Finer text gets larger letters, so tags stay about
/// 15 to 30 px tall.
pub const TAG_AUTO_SCALES: [(i16, u8); 3] = [(5, 1), (3, 2), (0, 3)];
/// Largest block letter size offered.
pub const TAG_SCALE_MAX: u8 = 4;

impl TagText {
    pub const ALL: [TagText; 6] =
        [TagText::Auto, TagText::Line, TagText::Blocks(1), TagText::Blocks(2), TagText::Blocks(3), TagText::Blocks(4)];

    pub fn id(self) -> &'static str {
        match self {
            TagText::Auto => "auto",
            TagText::Line => "line",
            TagText::Blocks(2) => "blocks2",
            TagText::Blocks(3) => "blocks3",
            TagText::Blocks(4) => "blocks4",
            TagText::Blocks(_) => "blocks",
        }
    }

    fn parse(v: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == v)
    }

    /// The tag text size for text `font_px` tall: 0 = one line, k = block
    /// letters k times as large.
    pub fn scale(self, font_px: i16) -> u8 {
        match self {
            TagText::Auto if font_px >= TAG_BLOCK_PX => 0,
            TagText::Auto => TAG_AUTO_SCALES.iter().find(|&&(px, _)| font_px >= px).map_or(3, |&(_, k)| k),
            TagText::Line => 0,
            TagText::Blocks(k) => k.clamp(1, TAG_SCALE_MAX),
        }
    }
}

/// Number of luminosity levels (glyphs in the ramp).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Levels {
    L8,
    L16,
    L32,
}

fn levels_id(l: Levels) -> &'static str {
    match l {
        Levels::L8 => "8",
        Levels::L16 => "16",
        Levels::L32 => "32",
    }
}

/// Most glyphs a custom character ramp may have.
pub const RAMP_MAX: usize = 96;

/// A custom ramp as stored: one pair of surrounding quotes is dropped (the
/// INI reader drops them itself), and it must be 2..=[`RAMP_MAX`]
/// printable characters.
pub fn parse_ramp(v: &str) -> Option<String> {
    let v = v.trim_end_matches(['\r', '\n']);
    let t = v.trim();
    let inner = if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') { &t[1..t.len() - 1] } else { v };
    ramp_problem(inner).is_none().then(|| inner.to_string())
}

/// Why `r` can't be a character ramp, if it can't.
pub fn ramp_problem(r: &str) -> Option<String> {
    let n = r.chars().count();
    if n < 2 {
        Some("A ramp needs at least 2 characters, darkest first.".into())
    } else if n > RAMP_MAX {
        Some(format!("A ramp can have at most {RAMP_MAX} characters."))
    } else if r.chars().any(char::is_control) {
        Some("A ramp can't contain tabs or other control characters.".into())
    } else {
        None
    }
}

fn parse_levels(v: &str) -> Option<Levels> {
    match v {
        // the former 10-level setting maps to the nearest, 8 (`auto`, the
        // former random choice, falls back to the default)
        "10" => Some(Levels::L8),
        _ => [Levels::L8, Levels::L16, Levels::L32].into_iter().find(|l| levels_id(*l) == v),
    }
}

/// The user's choices from the configuration dialog, stored in the
/// `[screensaver]` table of `config.toml` ([`crate::settings`]).
///
/// With `random` on (the default) every run picks its own look and the look
/// fields are ignored; with it off, the look fields are used as they are.
/// The frame-rate cap, CPU budget and burn-in shift always apply.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrSettings {
    /// Master switch: a random look each run.
    pub random: bool,
    // --- the look (used when `random` is off)
    pub layout: Layout,
    pub camera: CameraMode,
    /// `"off"` or a gradient preset id.
    pub color: String,
    pub color_by: ColorBy,
    /// Background colouring, independent of the solids: `auto`, `off`,
    /// `match` or a gradient preset id.
    pub bg_color: String,
    /// The Custom colour dialog's gradient: 2..=[`CUSTOM_STOPS_MAX`] colours
    /// (0xRRGGBB), used where the colour or background colour is `custom`.
    pub custom_gradient: Vec<u32>,
    pub bg_pattern: Pattern,
    pub bg_lum: u8,
    /// Quasicrystal background: plane waves (its rotational symmetry).
    pub bg_waves: u32,
    /// Quasicrystal background: wave phase speed, radians/s (0 = still).
    pub bg_wave_speed: f32,
    /// Polka floor: inverted on one side of a line through the centre.
    pub bg_invert_half: bool,
    /// Fractal floor: which, and whether it zooms in forever.
    pub bg_fractal: FractalKind,
    pub bg_zoom: bool,
    /// Background options: how the floor's colours follow the sound (every
    /// run, random look or not).
    pub bg_sound: FloorSound,
    /// The floor pattern's turn (off, clockwise, anticlockwise).
    pub bg_rotate: Spin,
    pub wireframe: bool,
    pub stats: bool,
    pub fps_invert: bool,
    // --- always applied
    /// Dynamic mode: the running screensaver changes one setting of its look
    /// every few seconds ([`Dynamic`]).
    pub dynamic: bool,
    /// The Metrics dialog: up to [`MAX_SOLIDS`] solids, each with its
    /// shape and the inputs driving its size, spin, colour and complexity.
    pub solids: Vec<Binding>,
    /// Delta inputs measure the change over this many seconds.
    pub delta_period: u32,
    /// The Metrics dialog's Split CPU: each solid the whole CPU drives
    /// becomes one per logical core.
    pub split_cpu: bool,
    /// Frame-rate cap; `None` = the display's refresh rate.
    pub fps_cap: Option<u32>,
    /// Rendering CPU budget, percent of wall time at full frame rate, for the
    /// font size before the density factor.
    pub budget_pct: u8,
    /// Overdrive: ignore `budget_pct` and let rendering take all the CPU
    /// time it wants (text sized for the whole CPU, frames back to back).
    pub overdrive: bool,
    /// Glyphs per axis relative to the budget-sized font (1 or 2); 2 costs
    /// about 4x the budget.
    pub density: u8,
    /// Manual rendering resolution: the text size comes from `density`
    /// alone ([`MANUAL_ROWS`] rows of text per step), not from the speed
    /// test and CPU budget.
    pub density_manual: bool,
    pub levels: Levels,
    /// Draw with [`ScrSettings::ramp`] instead of the luminosity levels' ramp.
    pub custom_ramp: bool,
    /// The custom character ramp, darkest glyph first (kept when off).
    pub ramp: String,
    /// Palette size: 16, 32, 64 or 128 colours per gradient.
    pub colors: usize,
    /// The Inputs dialog: the metrics switched off ([`METRIC_SWITCHES`]),
    /// never all of them.
    pub metrics_off: Vec<MetricKind>,
    /// What the sound features listen to.
    pub sound_source: SoundSource,
    /// The sound's level is multiplied by this: 1, 2, 4 or 8.
    pub sound_gain: u8,
    /// The channel the sound features hear (a sound input can pick its own).
    pub sound_channel: SoundChannel,
    /// How quickly sound inputs follow the sound, ms ([`SOUND_RESPONSES`]).
    pub sound_response: u16,
    /// Sound quieter than this many dB below full scale is silence; 0: no
    /// gate ([`SOUND_GATES`]).
    pub sound_gate: u8,
    /// The bass, mid and treble parts of the spectrum, percent
    /// ([`SOUND_PERCENTS`]).
    pub sound_bass: u16,
    pub sound_mid: u16,
    pub sound_treble: u16,
    /// The left and right channels and the rest (centre, LFE, rear, side),
    /// percent ([`SOUND_PERCENTS`]).
    pub sound_left: u16,
    pub sound_right: u16,
    pub sound_other: u16,
    /// Sound halo: a wireframe 1.2x the size of each solid that grows and
    /// shrinks by ±5% of its radius with the default output device's level.
    pub sound: bool,
    /// Halo size swing, percent of the radius either way: 10 (1.1x..1.3x),
    /// 30 (0.9x..1.5x) or 60 (0.6x..1.8x).
    pub halo_swing: u8,
    /// Frequency gradient: each solid's halo bounces to its own part of the
    /// spectrum, the simplest solid to the bass and the most complex to the
    /// treble; off = every halo follows the overall level.
    pub halo_bands: bool,
    /// What the halo's colour comes from (with a colour gradient on).
    pub halo_color: color::HaloColor,
    /// Which solid takes which place in the layout.
    pub ordering: Ordering,
    /// Orbit layout: the solid the others orbit.
    pub orbit_center: OrbitCenter,
    /// Bounce layout: where the paths run.
    pub bounce_mode: BounceMode,
    /// Adaptive quality: drop samples, then bounces, when frames run late.
    pub adaptive: bool,
    /// Space heater: render on the GPU when there is one (Vulkan 1.1).
    pub space_heater: bool,
    /// Space heater: draw discrete pixels at the display's resolution.
    pub space_heater_pixels: bool,
    /// Dynamic camera distance: move in and out to keep every solid in frame.
    pub auto_distance: bool,
    /// Extended floor: the ground plane drawn 8x further out.
    pub far_ground: bool,
    /// Minimum floor distance: solids float so their largest halo clears the floor.
    pub floor_clearance: bool,
    /// Dynamic lights: how many (0..=10), how they move, their colours.
    pub dyn_lights: u8,
    pub dyn_motion: LightMotion,
    /// Solar layout: a dynamic sun light replaces the central solid.
    pub solar_sun: bool,
    pub dyn_palette: String,
    /// Light style, light intensity (1..=15) and light reactivity.
    pub dyn_style: LightStyle,
    pub dyn_intensity: u8,
    pub dyn_react: bool,
    /// Fixed tag length: leader lines keep one length.
    pub tag_fixed: bool,
    /// Solid tags: each solid's metric floats at a fixed place on screen,
    /// with a line to the solid that stops at its halo or wireframe.
    pub tags: bool,
    /// Tag colour with a colour gradient on (always lifted to stay readable).
    pub tag_color: crate::color::TagColor,
    /// Tag size: one line, or block letters on small text.
    pub tag_text: TagText,
    /// Where the tags go.
    pub tag_place: crate::overlay::TagPlace,
    /// Random font: a random block-letter font each run.
    pub tag_font_random: bool,
    /// Tuning overrides from the Tuning dialog: (key, value) for each
    /// [`TUNABLES`] entry the user has set, applied every run.
    pub tuning: Vec<(&'static str, f32)>,
    /// OLED burn-in protection: move the picture 1 px at random intervals.
    pub shift: bool,
    pub shift_min_frames: u32,
    pub shift_max_frames: u32,
    /// Largest drift from the centred position, pixels per axis.
    pub shift_radius: u8,
}

impl Default for ScrSettings {
    fn default() -> Self {
        Self {
            random: true,
            layout: Layout::Rings,
            camera: CameraMode::Orbit,
            color: "inferno".into(),
            custom_gradient: CUSTOM_GRADIENT_DEFAULT.to_vec(),
            color_by: ColorBy::Lum,
            bg_color: color::BG_COLOR_DEFAULT.into(),
            bg_pattern: Pattern::Checker,
            bg_lum: 2,
            bg_waves: crate::scene::ground::WAVES_DEFAULT,
            bg_wave_speed: crate::scene::ground::WAVE_SPEED_DEFAULT,
            bg_invert_half: false,
            bg_fractal: FractalKind::Julia,
            bg_zoom: false,
            bg_sound: FloorSound::Off,
            bg_rotate: Spin::Off,
            wireframe: false,
            stats: false,
            fps_invert: false,
            dynamic: false,
            solids: default_solids(),
            delta_period: DELTA_PERIOD_DEFAULT as u32,
            split_cpu: false,
            fps_cap: None,
            budget_pct: (RENDER_BUDGET * 100.0).round() as u8,
            overdrive: false,
            density: 2,
            density_manual: false,
            levels: Levels::L16,
            custom_ramp: false,
            ramp: crate::ascii::DEFAULT_RAMP.into(),
            colors: color::DEFAULT_COLORS,
            metrics_off: Vec::new(),
            sound_source: SoundSource::Output,
            sound_gain: 1,
            sound_channel: SoundChannel::Mix,
            sound_response: 120,
            sound_gate: 0,
            sound_bass: 100,
            sound_mid: 100,
            sound_treble: 100,
            sound_left: 100,
            sound_right: 100,
            sound_other: 100,
            sound: true,
            halo_swing: 10,
            halo_bands: true,
            halo_color: color::HaloColor::Under,
            ordering: Ordering::Listed,
            orbit_center: OrbitCenter::Cpu,
            bounce_mode: BounceMode::Centre,
            adaptive: true,
            space_heater: false,
            space_heater_pixels: false,
            auto_distance: false,
            far_ground: false,
            floor_clearance: true,
            dyn_lights: 0,
            dyn_motion: LightMotion::Random,
            solar_sun: false,
            dyn_palette: "rainbow".into(),
            dyn_style: LightStyle::Circle,
            dyn_intensity: 1,
            dyn_react: false,
            tag_fixed: false,
            tags: true,
            tag_color: crate::color::TagColor::Complement,
            tag_text: TagText::Auto,
            tag_place: crate::overlay::TagPlace::Circle,
            tag_font_random: false,
            tuning: Vec::new(),
            shift: true,
            shift_min_frames: 600,
            shift_max_frames: 3600,
            shift_radius: 2,
        }
    }
}

/// INI section name (`szAppName` in the Win32 screensaver sample).
pub const INI_SECTION: &str = "platomon";
pub const SHIFT_FRAMES_MAX: u32 = 1_000_000;
/// Halo size swings offered, percent of the radius either way.
pub const HALO_SWING_PCT: [u8; 3] = [10, 30, 60];

/// The secondary dialogs of the settings dialog: which one shows a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Tuning,
    Layout,
    Rendering,
    /// Background options: the floor's colour, brightness, tiles and motion.
    Background,
    /// The dynamic lights (and the solar layout's sun).
    Lights,
    /// The metrics and the sound device the screensaver uses.
    Inputs,
    /// The sound halo's look (the Sound halo switch itself stays in Appearance).
    Halo,
}

/// A numeric setting a secondary dialog edits with a slider.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tunable {
    /// The dialog it is in.
    pub panel: Panel,
    /// Config field.
    pub key: &'static str,
    /// INI key (`tune_<field>`).
    pub ini: &'static str,
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    /// Tooltip text.
    pub help: &'static str,
}

impl Tunable {
    /// Number of steps from `min` to `max` (slider positions 0..=steps).
    pub fn steps(&self) -> u32 {
        ((self.max - self.min) / self.step).round() as u32
    }

    pub fn value_at(&self, pos: u32) -> f32 {
        let v = self.min + self.step * pos.min(self.steps()) as f32;
        // tidy float noise (0.30000001 → 0.3)
        (v * 1000.0).round() / 1000.0
    }

    pub fn pos_of(&self, v: f32) -> u32 {
        (((v - self.min) / self.step).round().max(0.0) as u32).min(self.steps())
    }

    /// `v` clamped to the range and rounded to a step.
    pub fn snap(&self, v: f32) -> f32 {
        self.value_at(self.pos_of(v))
    }

    /// `v` as shown beside the slider.
    pub fn show(&self, v: f32) -> String {
        if self.step >= 1.0 {
            format!("{v:.0}")
        } else if self.step >= 0.1 {
            format!("{v:.1}")
        } else {
            format!("{v:.2}")
        }
    }
}

macro_rules! tunable {
    ($panel:ident, $key:literal, $label:literal, $min:expr, $max:expr, $step:expr, $help:literal) => {
        Tunable {
            panel: Panel::$panel,
            key: $key,
            ini: concat!("tune_", $key),
            label: $label,
            min: $min,
            max: $max,
            step: $step,
            help: $help,
        }
    };
}

/// Every numeric setting set with a slider, in the Tuning, Layout and
/// Rendering dialogs ([`Tunable::panel`]). A set value applies every run
/// (random look or not); unset ones keep the random or default value.
pub const TUNABLES: [Tunable; 54] = [
    tunable!(Tuning, "orbit_period", "Orbit period (s)", 15.0, 180.0, 5.0, "Seconds per camera orbit or loop (every moving camera: orbit, tilt, resonance, pendulum, figure 8, swoop and ellipse). Tilt also takes one period per rise or fall."),
    tunable!(Tuning, "camera_fov", "Field of view", 10.0, 120.0, 1.0, "The camera's vertical field of view, in degrees (30 = standard); the horizontal one widens with it. Wider sees more from closer in, with stronger perspective."),
    tunable!(Tuning, "orbit_bob", "Orbit bob", 0.0, 1.0, 0.05, "How far the orbiting camera rises and falls twice per turn, in world units."),
    tunable!(Tuning, "focus_zoom", "Focus zoom", 0.0, 1.0, 0.05, "Focus camera: 0 only turns toward the busiest solid, 1 comes in to a close-up."),
    tunable!(Tuning, "focus_tau", "Focus glide (s)", 0.25, 5.0, 0.25, "Focus camera: how long its glides take (smoothing time constant)."),
    tunable!(Background, "bg_contrast", "Floor contrast", 0.0, 1.0, 0.05, "How far the floor pattern's tones spread around its brightness."),
    tunable!(Background, "bg_scale", "Floor tile size", 0.3, 25.0, 0.1, "Size of the floor pattern's tiles (the quasicrystal's wavelength), in world units."),
    tunable!(Background, "bg_sway", "Floor sway", 0.0, 2.0, 0.05, "How far the floor pattern sways in a slow circle; 0 holds it still."),
    tunable!(Background, "bg_sway_period", "Sway period (s)", 3.0, 30.0, 1.0, "Seconds per floor sway cycle."),
    tunable!(Background, "bg_rotate_period", "Floor turn period (s)", 10.0, 180.0, 5.0, "Seconds per turn when the floor pattern rotates."),
    tunable!(Background, "bg_scroll_x", "Floor scroll X", -1.0, 1.0, 0.05, "How fast the floor pattern slides sideways (x), world units per second; 0 holds it."),
    tunable!(Background, "bg_scroll_y", "Floor scroll Y", -1.0, 1.0, 0.05, "How fast the floor pattern slides forward or back (y, away from the camera's starting view), world units per second; 0 holds it."),
    tunable!(Background, "bg_cycle", "Colour cycling", 0.0, 60.0, 0.5, "Floor patterns (all but solid): how fast their colours cycle through the palette, in cycles a minute; 0 holds them. The fractals' bands flow outward; the other patterns' tones slide round the palette."),
    tunable!(Background, "bg_sectors", "Radial sectors", 4.0, 32.0, 2.0, "Radial floor: how many sectors the rings are cut into round the focal point."),
    tunable!(Background, "bg_ripple", "Ripple spacing", 0.3, 2.0, 0.05, "Rain floor: the distance between a drop's ripples, in tiles."),
    tunable!(Background, "bg_drop_life", "Drop life (s)", 1.0, 12.0, 0.5, "Rain floor: how long a drop's rings spread before they fade and a new drop lands (each drop varies by up to 30%)."),
    tunable!(Background, "bg_drops", "Raindrops", 1.0, 48.0, 1.0, "Rain floor: how many raindrops ripple at once. Each lands at a random place, sends out a ring of ripples that spreads and fades, and is followed by a new one."),
    tunable!(Background, "bg_wind", "Wind direction", 0.0, 355.0, 5.0, "Ocean floor: the direction the wind drives the waves, in degrees."),
    tunable!(Background, "bg_chop", "Wave choppiness", 0.0, 1.5, 0.05, "Ocean floor: 0 = smooth rolling waves, higher = sharper crests and flatter troughs."),
    tunable!(Background, "bg_zoom_rate", "Zoom speed", 0.5, 60.0, 0.5, "Fractal floor, infinite zoom: how fast it dives, in doublings of magnification a minute (6 = twice as close every 10 seconds; 60 = every second)."),
    tunable!(Background, "bg_julia_shape", "Julia shape", 0.6, 0.9, 0.005, "Fractal floor, Julia set: the radius of the circle its constant drifts round, which sets the family of shapes it passes through (0.79 = the classic dendrites and spirals)."),
    tunable!(Background, "bg_julia_iter", "Fractal detail", 8.0, 64.0, 4.0, "Fractal floor: iterations per point at the start; more shows finer detail at the set's edge and costs more. The infinite zoom adds 5 for every doubling it dives, so the detail keeps up with the depth."),
    tunable!(Background, "bg_tri_colors", "Triangle colours", 2.0, 8.0, 1.0, "Triangles floor: how many colours of the palette the triangles take, 2 to 8 (2: the two alternate). Triangles sharing an edge never match."),
    tunable!(Background, "bg_cell_edge", "Cell edges", 0.0, 0.3, 0.01, "Voronoi floor: how wide the dark edges between the cells are, in tiles (0: none, the cells meet)."),
    tunable!(Background, "bg_cell_cycle", "Cell colour speed", 0.0, 4.0, 0.1, "Voronoi floor: how fast each cell's colour drifts through the palette, each at its own pace (0: every cell keeps its colour). The cells wander at the Pattern flow speed."),
    tunable!(Background, "bg_carpet_levels", "Carpet levels", 1.0, 6.0, 1.0, "Carpet floor: how many sizes of square are cut out, each 3 times the last."),
    tunable!(Background, "bg_octaves", "Cloud octaves", 1.0, 8.0, 1.0, "Clouds floor: layers of noise, each twice as fine; more is more detailed."),
    tunable!(Background, "bg_roughness", "Cloud roughness", 0.3, 0.8, 0.05, "Clouds floor: how strong each finer layer is; higher is rougher and grainier, lower is softer."),
    tunable!(Background, "bg_dot_size", "Dot size", 0.05, 3.0, 0.05, "Polka floor: how wide each dot is, in tiles (as wide as the spacing or more and they run together)."),
    tunable!(Background, "bg_dot_spacing", "Dot spacing", 0.25, 4.0, 0.05, "Polka floor: the distance between neighbouring dots, in tiles."),
    tunable!(Background, "bg_dot_variability", "Dot variability", 0.0, 1.0, 0.05, "Polka floor: how much the dots differ. 0 = every dot the same size on an even triangular lattice (each dot with six neighbours); higher spreads both: sizes from none to twice the dot size, and each dot moved off its place by up to half the spacing."),
    tunable!(Tuning, "min_scale", "Smallest solid size", 0.2, 1.0, 0.05, "Size of a solid whose metric is idle, as a share of full size."),
    tunable!(Tuning, "max_scale", "Largest solid size", 0.5, 1.5, 0.05, "Size of a solid whose metric is at full load."),
    tunable!(Tuning, "idle_spin", "Idle spin (rad/s)", 0.0, 1.0, 0.05, "How fast a solid spins when its metric is idle."),
    tunable!(Tuning, "max_spin", "Fastest spin (rad/s)", 0.5, 8.0, 0.25, "How fast a solid spins at full load."),
    tunable!(Tuning, "explode_radius", "Expansion radius", 0.0, 2.0, 0.05, "Solids with an Expansion input (Metrics dialog): how far their faces fly at its full load, as a share of the solid's diameter (0.75 = standard)."),
    tunable!(Tuning, "exposure", "Exposure", 0.3, 3.0, 0.1, "Overall picture brightness before it is turned into glyphs."),
    tunable!(Tuning, "bounce_period", "Bounce period (s)", 0.5, 8.0, 0.25, "Bounce layout: seconds per hop, from one end of a solid's path to the other. Every solid keeps the same rhythm, so they never meet where their paths cross."),
    tunable!(Tuning, "bounce_response", "Bounce response", 0.0, 1.0, 0.05, "Bounce layout: how much a solid's load sets how high it hops. 0 = every hop the full height; 1 = an idle solid's hops stay low (a fifth of the height) and a busy one's rise to the full height. Each hop takes its height as it leaves the floor."),
    tunable!(Layout, "spacing_exp", "Spacing", -2.0, 2.0, 0.1, "Distance between neighbouring solids (and between rings and shells) on a doubling scale: 0 = standard, +1 = twice as far, -1 = half, -2..+2 = a quarter to four times. Orbits are 10% of their radius apart at 0, stretched the same way (2.5% to 40%)."),
    tunable!(Layout, "distance_scale", "Distance scaling", -2.0, 2.0, 0.1, "Scales each solid's size by how far away its nearest neighbour is: size x (1 + this x (distance / standard spacing - 1)). Positive grows solids with room around them and shrinks crowded ones; negative does the reverse; 0 is off. Moving solids (Orbit layout) resize smoothly as they pass each other."),
    tunable!(Layout, "orbit_velocity", "Orbit velocity", 0.05, 2.0, 0.05, "Orbit and Solar layouts: how fast the innermost orbit goes round, in radians per second (0.35 is about 18 s per turn). Outer orbits take longer."),
    tunable!(Layout, "orbit_inclination", "Orbital inclination", 0.0, 90.0, 5.0, "Orbit and Solar layouts: how far the orbits tilt from the floor, in degrees (0 = flat, 90 = upright)."),
    tunable!(Layout, "orbit_eccentricity", "Orbital eccentricity", 0.0, 0.8, 0.05, "Orbit layout: 0 = circular orbits, higher = longer ellipses, the solids speeding up as they swing close to the centre."),
    tunable!(Layout, "orbit_variation", "Orbital variation", 0.0, 1.0, 0.05, "Orbit and Solar layouts: 0 = every orbit alike, higher = each orbit gets its own spacing, speed, tilt, shape and direction."),
    tunable!(Layout, "solar_planet_inner", "Inner planet size", 0.1, 1.0, 0.05, "Solar layout: the innermost planet's size, as a share of the sun's. The planets' sizes go evenly from this to the outer planet size, and the rings are spaced for them."),
    tunable!(Layout, "solar_planet_outer", "Outer planet size", 0.1, 1.0, 0.05, "Solar layout: the outermost planet's size, as a share of the sun's (set it above the inner size and the planets grow outward)."),
    tunable!(Layout, "solar_moon", "Moon size", 0.1, 1.0, 0.05, "Solar layout: a moon's size, as a share of its planet's; each moon ring further out is 15% smaller again (never under 15% of the sun)."),
    tunable!(Layout, "bounce_height", "Bounce height", 0.5, 12.0, 0.5, "Bounce layout: how high a hop rises above where the solid lands, in world units (a solid is about 2 across)."),
    tunable!(Layout, "bounce_offset", "Bounce offset", 0.1, 0.9, 0.05, "Bounce layout, offset paths: how far to the side of the centre each path runs, as a share of the circle the paths end on. The path stays at right angles to the line from the centre, so every arc faces the middle."),
    tunable!(Rendering, "spp", "Samples per cell", 1.0, 4.0, 1.0, "Light paths traced per character cell: more is smoother and less noisy, and costs that many times the work."),
    tunable!(Rendering, "bounces", "Light bounces", 0.0, 4.0, 1.0, "Indirect bounces after the first hit: 0 gives hard direct light only, more fills shadows with reflected light at more cost."),
    tunable!(Rendering, "max_steps", "March steps", 16.0, 256.0, 8.0, "Most sphere-tracing steps per ray: fewer is faster but can miss thin edges and grazing surfaces."),
    tunable!(Rendering, "max_dist", "Render distance", 20.0, 200.0, 10.0, "How far the floor reaches round the solids, in world units (measured across the floor, so a high camera sees the same floor); the extended floor multiplies it."),
];

/// Whether Background options setting `key` does anything with floor
/// pattern `p` (the dialog shows only those; `None` = a random look, any
/// pattern: all of them).
pub fn bg_applies(key: &str, p: Option<Pattern>) -> bool {
    let Some(p) = p else { return true };
    match key {
        "bg_color" | "bg_lum" => true,
        "bg_wave_speed" => p.animated(),
        "bg_waves" => p == Pattern::Quasicrystal,
        "bg_drops" | "bg_ripple" | "bg_drop_life" => p == Pattern::Rain,
        "bg_wind" | "bg_chop" => p == Pattern::Ocean,
        "bg_fractal" | "bg_zoom" | "bg_zoom_rate" | "bg_julia_shape" | "bg_julia_iter" => p == Pattern::Fractal,
        "bg_cycle" | "bg_sound" => p != Pattern::Solid,
        "bg_carpet_levels" => p == Pattern::Carpet,
        "bg_tri_colors" => p == Pattern::Triangles,
        "bg_cell_edge" | "bg_cell_cycle" => p == Pattern::Voronoi,
        "bg_octaves" | "bg_roughness" => p == Pattern::Clouds,
        "bg_sectors" => p == Pattern::Radial,
        "bg_dot_size" | "bg_dot_spacing" | "bg_dot_variability" | "bg_invert_half" => p == Pattern::Polka,
        // contrast, tile size, scroll, sway, turning: any pattern but plain
        _ => p != Pattern::Solid,
    }
}

/// The main dialog's modes a secondary dialog's settings depend on (`None`:
/// a random look, so any).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Modes {
    pub pattern: Option<Pattern>,
    pub layout: Option<Layout>,
    pub camera: Option<CameraMode>,
}

/// Whether a secondary dialog's setting `key` does anything with the main
/// dialog's modes `m` (the dialog shows only those): Background options by
/// the floor pattern ([`bg_applies`]), the layout's and camera's own
/// settings by the layout and camera.
pub fn applies(key: &str, m: &Modes) -> bool {
    use CameraMode as C;
    let layout = |ls: &[Layout]| m.layout.is_none_or(|l| ls.contains(&l));
    let camera = |cs: &[CameraMode]| m.camera.is_none_or(|c| cs.contains(&c));
    match key {
        k if k.starts_with("bg_") => bg_applies(k, m.pattern),
        "orbit_center" | "orbit_eccentricity" => layout(&[Layout::Orbit]),
        "orbit_velocity" | "orbit_inclination" | "orbit_variation" => layout(&[Layout::Orbit, Layout::Solar]),
        // (the solar system and the bouncing solids keep their sizes)
        "distance_scale" => m.layout.is_none_or(|l| !matches!(l, Layout::Solar | Layout::Bounce)),
        // (not "bounces", the light bounces)
        k if k.starts_with("bounce_") => layout(&[Layout::Bounce]),
        k if k.starts_with("solar_") => layout(&[Layout::Solar]),
        "orbit_period" => m.camera.is_none_or(|c| c.moving()),
        "orbit_bob" => camera(&[C::Orbit]),
        "focus_zoom" | "focus_tau" => camera(&[C::Focus]),
        _ => true,
    }
}

/// Whether setting `key` does nothing with the rest of its own dialog as
/// set (`value` of each of its keys): it is greyed out. Bounce offset with
/// the paths through the centre, the dynamic lights' look with none, the
/// sound settings with nothing listened to.
pub fn idle_in_dialog(key: &str, value: impl Fn(&str) -> String) -> bool {
    match key {
        "bounce_offset" => value("bounce_mode").parse::<BounceMode>().is_ok_and(|m| m == BounceMode::Centre || m.vertical()),
        // the fractal's: the Julia set's shape, the zoom's speed, the
        // iterations (none in the triangle), the flow (only the Julia set's)
        "bg_julia_shape" => !matches!(value("bg_fractal").as_str(), "" | "julia"),
        "bg_julia_iter" => value("bg_fractal") == FractalKind::Sierpinski.id(),
        "bg_zoom_rate" => value("bg_zoom") == "off",
        "bg_sound" => value(SOUND_SOURCE_KEY) == "off",
        "bg_wave_speed" => value("bg_pattern") == Pattern::Fractal.id() && !matches!(value("bg_fractal").as_str(), "" | "julia"),
        "dyn_palette" | "dyn_motion" | "dyn_style" => value("dyn_lights") == "0",
        "sound_channel" | "sound_gain" | "sound_response" | "sound_gate" => value(SOUND_SOURCE_KEY) == "off",
        k if SOUND_PERCENT_KEYS.iter().any(|(p, _)| *p == k) => value(SOUND_SOURCE_KEY) == "off",
        _ => false,
    }
}

/// INI key of the Floor scroll Z slider, from before the floor was the x, y
/// plane (read as Floor scroll Y, negated; cleared on save).
const LEGACY_SCROLL_Z: &str = "tune_bg_scroll_z";

/// Set config field `key` (a [`TUNABLES`] key) to `v`.
pub fn set_tunable(c: &mut Config, key: &str, v: f32) {
    match key {
        "orbit_period" => c.orbit_period = v,
        "orbit_bob" => c.orbit_bob = v,
        "focus_zoom" => c.focus_zoom = v,
        "focus_tau" => c.focus_tau = v,
        "camera_fov" => c.camera_fov = v,
        "explode_radius" => c.explode_radius = v,
        "bg_contrast" => c.bg_contrast = v,
        "bg_scale" => c.bg_scale = v,
        "bg_sway" => c.bg_sway = v,
        "bg_sway_period" => c.bg_sway_period = v,
        "bg_rotate_period" => c.bg_rotate_period = v,
        "bg_drops" => c.bg_drops = v.round().max(1.0) as u32,
        "bg_scroll_x" => c.bg_scroll[0] = v,
        "bg_scroll_y" => c.bg_scroll[1] = v,
        "bg_sectors" => c.bg_sectors = v.round().max(2.0) as u32,
        "bg_ripple" => c.bg_ripple = v,
        "bg_drop_life" => c.bg_drop_life = v,
        "bg_wind" => c.bg_wind = v,
        "bg_chop" => c.bg_chop = v,
        "bg_julia_shape" => c.bg_julia_shape = v,
        "bg_zoom_rate" => c.bg_zoom_rate = v,
        "bg_cycle" => c.bg_cycle = v,
        "bg_julia_iter" => c.bg_julia_iter = v.round().max(1.0) as u32,
        "bg_carpet_levels" => c.bg_carpet_levels = v.round().max(1.0) as u32,
        "bg_tri_colors" => c.bg_tri_colors = v.round().clamp(2.0, 8.0) as u32,
        "bg_cell_edge" => c.bg_cell_edge = v,
        "bg_cell_cycle" => c.bg_cell_cycle = v,
        "bg_octaves" => c.bg_octaves = v.round().max(1.0) as u32,
        "bg_roughness" => c.bg_roughness = v,
        "bg_dot_size" => c.bg_dot_size = v,
        "bg_dot_spacing" => c.bg_dot_spacing = v,
        "bg_dot_variability" => c.bg_dot_variability = v,
        "min_scale" => c.min_scale = v,
        "max_scale" => c.max_scale = v,
        "idle_spin" => c.idle_spin = v,
        "max_spin" => c.max_spin = v,
        "exposure" => c.exposure = v,
        // the slider is the spacing's power of two
        "spacing_exp" => c.spacing = 2f32.powf(v),
        "distance_scale" => c.distance_scale = v,
        "orbit_velocity" => c.orbit_velocity = v,
        "orbit_inclination" => c.orbit_inclination = v,
        "orbit_eccentricity" => c.orbit_eccentricity = v,
        "orbit_variation" => c.orbit_variation = v,
        "bounce_height" => c.bounce_height = v,
        "solar_planet_inner" => c.solar_planet_inner = v,
        "solar_planet_outer" => c.solar_planet_outer = v,
        "solar_moon" => c.solar_moon = v,
        "bounce_offset" => c.bounce_offset = v,
        "bounce_period" => c.bounce_period = v,
        "bounce_response" => c.bounce_response = v,
        "spp" => c.spp = v.round().max(1.0) as u32,
        "bounces" => c.bounces = v.round().max(0.0) as u32,
        "max_steps" => c.max_steps = v.round().max(1.0) as u32,
        "max_dist" => c.max_dist = v,
        _ => {}
    }
}

/// The screensaver's own cheap rendering (every run, unless the Rendering
/// dialog sets otherwise): samples per cell and bounces.
pub const SCR_SPP: u32 = 1;
pub const SCR_BOUNCES: u32 = 1;

/// Tunable `key`'s value while it is on auto: the default, with the
/// screensaver's own rendering settings.
pub fn tunable_auto(key: &str) -> f32 {
    get_tunable(&Config { spp: SCR_SPP, bounces: SCR_BOUNCES, ..Config::default() }, key)
}

/// Config field `key`'s value (a [`TUNABLES`] key).
pub fn get_tunable(c: &Config, key: &str) -> f32 {
    match key {
        "orbit_period" => c.orbit_period,
        "orbit_bob" => c.orbit_bob,
        "focus_zoom" => c.focus_zoom,
        "focus_tau" => c.focus_tau,
        "camera_fov" => c.camera_fov,
        "explode_radius" => c.explode_radius,
        "bg_contrast" => c.bg_contrast,
        "bg_scale" => c.bg_scale,
        "bg_sway" => c.bg_sway,
        "bg_sway_period" => c.bg_sway_period,
        "bg_rotate_period" => c.bg_rotate_period,
        "bg_drops" => c.bg_drops as f32,
        "bg_scroll_x" => c.bg_scroll[0],
        "bg_scroll_y" => c.bg_scroll[1],
        "bg_sectors" => c.bg_sectors as f32,
        "bg_ripple" => c.bg_ripple,
        "bg_drop_life" => c.bg_drop_life,
        "bg_wind" => c.bg_wind,
        "bg_chop" => c.bg_chop,
        "bg_julia_shape" => c.bg_julia_shape,
        "bg_zoom_rate" => c.bg_zoom_rate,
        "bg_cycle" => c.bg_cycle,
        "bg_julia_iter" => c.bg_julia_iter as f32,
        "bg_carpet_levels" => c.bg_carpet_levels as f32,
        "bg_tri_colors" => c.bg_tri_colors as f32,
        "bg_cell_edge" => c.bg_cell_edge,
        "bg_cell_cycle" => c.bg_cell_cycle,
        "bg_octaves" => c.bg_octaves as f32,
        "bg_roughness" => c.bg_roughness,
        "bg_dot_size" => c.bg_dot_size,
        "bg_dot_spacing" => c.bg_dot_spacing,
        "bg_dot_variability" => c.bg_dot_variability,
        "min_scale" => c.min_scale,
        "max_scale" => c.max_scale,
        "idle_spin" => c.idle_spin,
        "max_spin" => c.max_spin,
        "exposure" => c.exposure,
        "spacing_exp" => c.spacing.max(1e-6).log2(),
        "distance_scale" => c.distance_scale,
        "orbit_velocity" => c.orbit_velocity,
        "orbit_inclination" => c.orbit_inclination,
        "orbit_eccentricity" => c.orbit_eccentricity,
        "orbit_variation" => c.orbit_variation,
        "bounce_height" => c.bounce_height,
        "solar_planet_inner" => c.solar_planet_inner,
        "solar_planet_outer" => c.solar_planet_outer,
        "solar_moon" => c.solar_moon,
        "bounce_offset" => c.bounce_offset,
        "bounce_period" => c.bounce_period,
        "bounce_response" => c.bounce_response,
        "spp" => c.spp as f32,
        "bounces" => c.bounces as f32,
        "max_steps" => c.max_steps as f32,
        "max_dist" => c.max_dist,
        _ => f32::NAN,
    }
}

/// Tooltip text for a dialog setting (`key` as in [`choices`], plus the
/// dialog's own controls); empty when there is none.
pub fn help(key: &str) -> &'static str {
    match key {
        "random" => "Random start. On: every run starts with a new random look (layout, camera, colours, background...). Off: the look chosen in this group (and its Background options) is used every time.",
        "reroll" => "Roll random values into every setting of this group, the light colours and the Background options and Tuning dialogs now (and turn Random start off so they are kept). Nothing is saved until OK or Apply.",
        "layout" => "Rings: the solids stand in rings on the floor. Sphere: they float on concentric spherical shells. Line: one evenly spaced row. Stack: one above another in the centre. Orbit: one solid in the centre and the others orbiting it. Solar: a solar system, the largest solid in the centre as the sun, the larger half of the rest orbiting it as planets and the smaller half circling the planets as moons, each body smaller the further out it is (roles follow the solids' sizes). Bounce: every solid hops back and forth across the floor on an arc, through the centre or offset to the side. Ordering, spacing, the orbits and the bounce are in the Layout dialog, the dynamic sun in Dynamic lights.",
        "solar_sun" => "Solar layout: a glowing sun shines from inside the busiest solid, gliding to another when that becomes the busiest, and every solid orbits the empty centre as a planet or a moon. It shines through its own solid, lights the others with soft shadows and tints them its warm colour, and it swells and brightens as the system gets busier; the scene's own light dims to let it lead.",
        "bounce_mode" => "Bounce layout: where each solid's path runs, seen from above. Through the centre: every arc tops out above the middle of the floor. Offset to the side: every path runs beside the centre (Bounce offset sets how far), at right angles to the line from it, so every arc still faces the middle. Both: alternately one and the other. The paths are spread evenly round the centre, and their timing keeps the solids from ever meeting. Vert. wave (vertical, as a wave): every solid bounces straight up and down in its own place round the circle, one after another so a wave runs round it. Vert. sync (vertical, together): the same, all hopping at once.",
        "orbit_center" => "Orbit layout: the solid the others orbit. CPU, RAM, Network or Disk: that metric's solid. Size: whichever solid is largest at the moment. Spin: whichever spins fastest. A new centre glides in smoothly.",
        "ordering" => "Which solid takes which place: in metric order, from the simplest solid (fewest edges) to the most complex, the reverse, or shuffled. The first place is the inner ring's front, the inner shell, the line's left end or the stack's bottom.",
        "adaptive" => "When frames run late, render with fewer samples, then fewer bounces, and step back up when there is time again.",
        "renderer" => "What draws the picture. CPU: characters, path traced on the processor. Space heater: the graphics card traces it (Vulkan 1.1; a Radeon HD 7850 or newer will do), as characters (the text sent back to be drawn), or as discrete pixels: one ray per pixel of the screen, coloured and shown by the card itself, in the same colours (3.7 million rays a frame at 2560 x 1440, so expect it to work hard; the sound halo is drawn on them too; tags and the wireframe are not yet). The card covers the solids and every floor; PCs without Vulkan render on the CPU as characters. Discrete pixels are at the screen's own resolution whatever the rendering resolution, which sizes only the text. The text size still comes from the CPU speed test unless Manual is ticked.",
        "camera" => "Static: a fixed overview. Orbit: circles the solids. Focus: glides toward the busiest solid. Tilt: orbits while rising from 20 to 80 degrees and back, pausing half an orbit at each end. Resonance: orbits with three 20-degree rises and falls per turn. The looping tracks repeat seamlessly once per orbit period: Pendulum swings 70 degrees to either side of the front and back; Figure 8 traces a figure eight in front of the solids; Swoop orbits low and close on one side, high and far on the other; Ellipse orbits on an ellipse, passing close by two sides and far from the other two.",
        "color" => "The colour gradient, or Off for plain monochrome text. Custom: the gradient made in the Custom colour dialog.",
        "custom_color" => "Make a colour gradient of your own: 2 to 8 colours, picked or typed, or generated (random, harmonies, a single hue's shades) or started from a preset, and use it for the solids and/or the background.",
        "color_by" => "What picks each solid's colour. Brightness: how lit the cell is. Load: the solid's metric. Spin: its spin speed and direction seen from the camera. Sound: the loudness of its own frequency band (bass on simple solids, treble on complex ones).",
        "bg_color" => "Colouring of the floor and sky, separate from the solids. Auto: by brightness when the solids are. Off: uncoloured. Match: the solids' gradient by brightness. Or a gradient of its own.",
        "bg_pattern" => "The floor's pattern. Quasicrystal: a flowing, never-repeating wave pattern. Rain: raindrops landing at random, each sending out spreading rings of ripples. Ocean: wind-driven waves, the long ones faster and taller. Fractal: a fractal (a Julia set slowly changing shape, the Mandelbrot set, the Burning Ship, Newton's fractal or the Sierpinski triangle), optionally zooming into it forever. Carpet: the Sierpinski carpet fractal. Clouds: drifting fractal noise. Polka: dots on a triangular lattice, optionally varied and half inverted. Voronoi: cells round wandering seeds, each cell's colour drifting through the palette. Their settings are in Background options.",
        "bg_options" => "Background options: the floor's colour, brightness, pattern contrast and tile size, sway and turning, and the moving patterns' flow, quasicrystal waves, raindrops, polka dots and the fractal (which one, and its infinite zoom).",
        "halo_options" => "Halo options: how the sound halo looks: its size swing, whether it bounces by frequency, and its colour. Sound halo (in Appearance) switches it on.",
        "bg_lum" => "Floor brightness, 0 (no floor) to 10.",
        "bg_fractal" => "Fractal floor: which fractal. Julia set: z^2 + c from each point, its constant c drifting round a circle so the shape keeps changing (Pattern flow sets how fast). Mandelbrot set: z^2 + c from 0, c each point. Burning Ship: the same on the absolute values, a ship in flames. Newton: Newton's method on z^3 - 1, each point coloured by the root it runs to. Sierpinski triangle: triangles cut out of triangles.",
        "bg_sound" => "Floor patterns (all but solid): how their colours follow the sound (with a Sound source in the Inputs dialog). Pulse: the pattern's contrast swells with the loudness and fades in quiet. Beat: loud sounds push the colour cycling on, so the colours lurch with the beat. Pitch: the colours shift round the palette with the pitch, bass one way and treble the other.",
        "bg_zoom" => "Fractal floor: dive into the fractal forever, toward a point whose detail never runs out, at the Zoom speed; the iterations grow with the depth so the edge stays sharp. The escape-time fractals dive a trillion times (40 doublings), fade through grey and start again at another point; the Sierpinski triangle repeats itself exactly and never stops.",
        "bg_invert_half" => "Polka floor: swap light and dark on one side of a line through the centre of the floor (the line turns when the floor turns).",
        "bg_rotate" => "Whether the floor pattern slowly turns about the centre, and which way (seen from above). Floor turn period sets how fast.",
        "bg_waves" => "Quasicrystal floor: the number of plane waves, which sets its rotational symmetry (7 = sevenfold).",
        "bg_wave_speed" => "How fast the moving floor patterns flow: the quasicrystal's waves, the raindrops' ripples, the ocean's waves, the fractal Julia set's drift, the clouds and the Voronoi cells. Still holds them all.",
        "wireframe" => "Draw the edges of every solid over its shading.",
        "stats" => "A line of metric readings and frame rate along the bottom of the screen.",
        "fps_invert" => "Normally a busy machine animates faster; inverted, it slows down when busy.",
        "metrics" => "Choose up to 12 solids and what drives each one's size, spin, colour and complexity (its shape), as a metric's value or its change over a period. Applies every run, random look or not.",
        "metric_on" => "Show this solid. Unticked rows are left out.",
        "metric_shape" => "The solid's shape. Auto: the random look's shape for its metric (or that metric's own). With a complexity input, the shape it starts from at rest.",
        "metric_size" => "What sets the solid's size: small when idle, full size at full load. Off: always the smallest size. \
            Temperatures read 30 to 95 \u{b0}C; clocks against the highest they reach; voltages across the range seen since the start. \
            NVIDIA and AMD graphics cards report their own temperature and clock (AMD also its voltage). On Windows the CPU's temperature and voltage \
            need LibreHardwareMonitor or OpenHardwareMonitor running; without it the CPU temperature is the hottest ACPI thermal zone, where Windows has one.",
        "metric_curvature" => "The solid's curvature, -10 to +10: 0 is the flat-faced solid; toward +10 its faces bulge out until it is a sphere through its corners; toward -10 each face is dished in through its corners, pinching the edges (hyperboloid-like). With a curvature input, the curvature it reaches at the input's full load.",
        "metric_curvature_input" => "What sets how far the solid curves: flat when idle, the slider's curvature at full load (any metric: CPU, GPU, temperatures, clocks, voltages...). Off: the slider's curvature all the time. Changes show in a running preview.",
        "metric_curvature_both" => "\u{b1}: the curvature input sweeps both ways: the slider's curvature reversed when idle (-6 for +6), flat at half load, the slider's curvature at full load. Unticked: flat when idle.",
        "metric_truncation" => "The solid's truncation, 0 to 1: every corner is cut off, from none at 0 to down to its edges' midpoints at 1 (a cube becomes a cuboctahedron, a tetrahedron an octahedron). The truncated solids are points on the way: a cube at 0.59 is the truncated cube, a tetrahedron, octahedron or icosahedron at 0.67 its truncated self. With a truncation input, the truncation it reaches at the input's full load. Changes show in a running preview.",
        "metric_truncation_input" => "What sets how far the solid's corners are cut: none when idle, the slider's truncation at full load (any metric: CPU, RAM, disk, network, GPU, temperatures, clocks, voltages...). Off: the slider's truncation all the time.",
        "metric_expansion" => "Expansion: what pushes the solid's faces apart. Idle, it is whole; as the load rises it turns hollow and its faces fly out along their normals as thin plates, at full load as far as Expansion radius in Tuning says (and back together as the load falls). Like Size, but for the faces (any metric: CPU, RAM, disk, network, GPU, temperatures, clocks, voltages...). Off: always whole.",
        "metric_truncation_invert" => "\u{b1}: the truncation input is inverted: the slider's truncation when idle, none at full load (the solid sharpens as it gets busy). Unticked: none when idle.",
        "split_cpu" => "Split the CPU into its cores: every solid driven by the whole CPU becomes one solid per logical core (CPU0, CPU1, ...), alike in everything else. Up to 32 solids in all.",
        "metric_spin" => "What sets how fast the solid spins (rx/read on one axis and tx/write on the other for network and disks). Off: the idle spin.",
        "metric_colour" => "What sets the solid's colour when Colour by is Load. Off: the start of the gradient.",
        "metric_complexity" => "What changes the solid's shape: idle stays at its own shape, more load steps up through solids with more edges, to the most complex at full load. Off: the shape never changes.",
        "metric_delta" => "\u{394}: use how much this metric changed over the delta period instead of its value, scaled to the largest change lately. A steady load reads as 0, a rise or fall as up to 1.",
        "delta_period" => "How far back a \u{394} input compares, in seconds (1 to 600): short periods catch quick spikes, long ones slow trends.",
        "fps_cap" => "Highest frame rate: the display's refresh rate, or a lower fixed cap.",
        "budget" => "Share of CPU time the rendering may use; the text size is chosen so it fits.",
        "overdrive" => "Ignore the CPU budget: rendering takes all the CPU time it wants (the text is sized for the whole CPU at the full frame rate, and frames render back to back). Expect full CPU load, heat and fan noise.",
        "density" => "Space heating value",
        "density_manual" => "Manual: the text size comes from the rendering resolution alone (Standard = 60 rows of text, Double = 120, ... Boiler mode = 360), not from the speed test and CPU budget. Expect more CPU load at high resolutions.",
        "levels" => "How many glyphs from dark to bright: 8, 16 or 32 (a custom character ramp, in the Rendering dialog, takes their place).",
        "custom_ramp" => "Draw with a character ramp of your own instead of the luminosity levels' 8, 16 or 32 glyphs. It is saved with the other settings, on or off.",
        "ramp" => "The glyphs from darkest to brightest, 2 or more; start with a space for black. Each cell takes the glyph whose place in this string matches its brightness.",
        "colors" => "Colours per gradient: 16, 32, 64 or 128. More gives smoother colour; brightness colouring then redraws more cells each frame.",
        "sound" => "A second wireframe around each solid that swells and shrinks with the sound (what it listens to is in the Inputs dialog).",
        "halo_swing" => "How far the sound halo grows and shrinks around 1.2x the solid's size: +-10%, +-30% or +-60% of its radius.",
        "halo_color" => "Colour of the sound halo (with a colour gradient on). Under: whatever it passes over. Solid: its own solid's colour. Size: quiet halos at the gradient's start, loud ones at its end. Bass: the bass level, which also sets its brightness.",
        "halo_bands" => "On: each solid's halo follows its own frequency band, simple solids the bass and complex ones the treble. Off: every halo follows the overall level.",
        "dynamic" => "Dynamic mode: while it runs, the screensaver changes one setting of its look at random every 5 to 15 seconds: layout, camera, colours, the floor, wireframe, halo, dynamic lights or tags, whichever show at the moment. The changes glide where settings do, and are never saved; it starts from the look chosen here (or the random one).",
        "lights" => "Dynamic lights: how many small moving lights there are, their colours, movement, style, intensity and reaction to sound, and the Solar layout's sun. The button shows how many of these settings are set.",
        "inputs" => "Inputs: which performance metrics the screensaver uses, and which sound device its sound halo, sound colours and light reactivity listen to.",
        "sound_source" => "What the sound features (the sound halo, colour by sound, light reactivity) listen to: what the computer plays, on the default output device or a chosen one, or a microphone or line in. Off: nothing; the halo isn't drawn. A microphone is listened to only while the screensaver or a preview runs with one of those features on; nothing is recorded or sent, and Windows must allow desktop apps to use the microphone. A chosen output that is gone gives way to the default one; a chosen microphone that is gone is silent.",
        "sound_gain" => "Multiplies the sound's level before anything follows it: raise it for a quiet microphone. The level then adjusts itself to the last few seconds, as always.",
        "use_cpu" => "Use the CPU load (the whole CPU's and each core's). Unticked metrics are left out of the solids: an input reading one is off, and a solid with nothing else to read isn't shown.",
        "use_ram" => "Use the memory in use. Unticked: inputs reading it are off, and solids with nothing else to read aren't shown.",
        "use_disk" => "Use the reads and writes of all disks together. Unticked: inputs reading it are off, and solids with nothing else to read aren't shown.",
        "use_net" => "Use the traffic of all network adapters together. Unticked: inputs reading it are off, and solids with nothing else to read aren't shown.",
        "use_gpu" => "Use the GPU load. Unticked: inputs reading it are off, and solids with nothing else to read aren't shown.",
        "use_nic" => "Use single network adapters' traffic (the busiest one's, or a named one's). Unticked: inputs reading it are off, and solids with nothing else to read aren't shown.",
        "use_disk_dev" => "Use single disks' reads and writes (the busiest one's, or a named one's). Unticked: inputs reading it are off, and solids with nothing else to read aren't shown.",
        "use_cpu_temp" => "Use the CPU's temperature. Unticked: inputs reading it are off, and solids with nothing else to read aren't shown.",
        "use_gpu_temp" => "Use the GPU's temperature. Unticked: inputs reading it are off, and solids with nothing else to read aren't shown.",
        "use_cpu_freq" => "Use the CPU's clock. Unticked: inputs reading it are off, and solids with nothing else to read aren't shown.",
        "use_gpu_freq" => "Use the GPU's clock. Unticked: inputs reading it are off, and solids with nothing else to read aren't shown.",
        "use_cpu_volt" => "Use the CPU's core voltage. Unticked: inputs reading it are off, and solids with nothing else to read aren't shown.",
        "use_gpu_volt" => "Use the GPU's core voltage. Unticked: inputs reading it are off, and solids with nothing else to read aren't shown.",
        "use_disk_temp" => "Use the disks' temperatures (the hottest one's, or a named one's). Unticked: inputs reading them are off, and solids with nothing else to read aren't shown.",
        "use_sound" => "Use the sound as metrics: its level, its bass, mid and treble, and its pitch, so solids can be driven by sound alone. Unticked (or with the sound source off): inputs reading it are off, and solids with nothing else to read aren't shown.",
        "sound_channel" => "The channel everything that follows the sound hears: the mix of all channels, or one on its own (left, right, centre, the subwoofer, rear or side). A sound input in the Metrics dialog can pick a channel of its own instead.",
        "sound_response" => "How quickly sound inputs follow the sound: short times jump with every beat, long ones glide with the music's swell. The halo, colours and lights keep their own pace.",
        "sound_gate" => "Sound quieter than this is taken as silence, so background hiss or a fan by the microphone doesn't drive anything. Off: everything is heard.",
        "sound_bass" => "How much the bass (below 250 Hz) counts, in the sound's spectrum: for the halo, the colours, the lights and the sound inputs. 0%: left out.",
        "sound_mid" => "How much the mids (250 Hz to 4 kHz) count, in the sound's spectrum. 0%: left out.",
        "sound_treble" => "How much the treble (above 4 kHz) counts, in the sound's spectrum. 0%: left out.",
        "sound_left" => "The left channel's gain, before the channels are mixed or heard on their own. 0%: silent.",
        "sound_right" => "The right channel's gain, before the channels are mixed or heard on their own. 0%: silent.",
        "sound_other" => "The gain of every channel past left and right (centre, subwoofer, rear, side), before the channels are mixed or heard on their own. 0%: silent.",
        "dyn_lights" => "Small coloured lights (0 to 10) that move among the solids, lighting and tinting whatever the camera sees, with soft shadows; looking straight at one shows its glow. Each light costs about one more shadow ray per sample, so many of them slow rendering (the governor makes up for it).",
        "dyn_motion" => "How the dynamic lights move. Random: each wanders smoothly over and among the solids. Orbit: each circles a solid of its own (solids are shared out evenly), on its own tilted orbit. Pogo: each hops from spot to spot in high arcs, touching down near the floor. Trailing: each follows behind a solid of its own along its way. Leading: each runs ahead of one. In layouts that stand still, a solid's way is round the centre.",
        "dyn_style" => "How the dynamic lights themselves look (what they light is the same). Gradient: a soft radial glow, brightest at the light and fading out, reaching further the higher the light intensity. Circle: a solid disc. Invisible: not drawn at all, only their light and shadows show. The solar layout's sun is always a disc.",
        "dyn_intensity" => "How bright the dynamic lights are, x1 (standard) to x15: light falls off with distance, so x4 lights a surface twice as far away as brightly, and a gradient light's glow reaches further. With light reactivity on, this is their brightness at full loudness.",
        "dyn_react" => "Light reactivity: the dynamic lights follow the sound (what is listened to is in the Inputs dialog). Loudness sets their brightness (dim in silence, the full light intensity when loud) and pitch their colour: bass red, through yellow, green and blue, to treble violet, each light a shade of its own. Off: the light colours and intensity as set.",
        "dyn_palette" => "The dynamic lights' colours, spread evenly along the palette: a colour preset (Rainbow gives every light its own hue), White, or Match (the solids' colour). Each is used at full brightness.",
        "floor_clearance" => "Keep the solids off the floor so nothing clips into it: they float high enough that even the largest sound halo clears the floor (the camera aims higher with them). Off, they rest just above the floor at any size: lower and grounded, but a big halo can dip into the floor.",
        "far_ground" => "Draw the floor 8 times further out, toward the horizon. Past the normal distance it is shaded cheaply (averaged pattern, exact lighting, no sampling), so it costs little.",
        "tag_fixed" => "For tags beside, below or trailing their solids. On: placed for each solid's current size, so the leader line keeps one length as it grows and shrinks. Off: placed for the solid at full size, so tags hold still.",
        "tag_place" => "Circle: on a circle 80% of the picture's height across, each gliding round to the point nearest its solid. Beside: next to each solid, toward the picture's nearest corner. Fixed corner: stacked in the corner on its solid's side. Below: centred under each solid. Trailing: behind each solid as it moves.",
        "tag_font_random" => "Draw block-letter tags in a randomly chosen font each run: strokes, or pixel letters of #, o, *, @ or [] bricks. Off: the stroke letters.",
        "auto_distance" => "The camera follows the solids' average position and moves in and out so every solid stays in frame (exploding ones as far as their faces fly): closer when they are small or bunched up, further back as they grow or spread. Not with the focus camera.",
        "tags" => "A label with each solid's metric, joined to it by a short line.",
        "tag_color" => "Tag colour with a gradient on: complementary to the theme, a tint of the theme, or white. Always kept readable.",
        "tag_text" => "Auto: one line from 10 px text up; finer text gets three-row block letters, drawn 2x or 3x as large on the finest. Line: always one line. Blocks to Blocks 4x: always block letters at that size, for fine pitch resolutions.",
        "shift" => "OLED burn-in protection: move the whole picture by one pixel at random intervals.",
        "shift_min_frames" => "Fewest frames between burn-in shifts.",
        "shift_max_frames" => "Most frames between burn-in shifts.",
        "shift_radius" => "How far, in pixels, the picture may drift from centre.",
        _ => "",
    }
}

/// A dialog option's shown text: long descriptions shortened to their
/// leading word ("Resonance: orbit, 3 waves ..." → "Resonance").
pub fn short_label(label: &str) -> String {
    if label.chars().count() > 10 && label.contains(' ') {
        let first = label.split_whitespace().next().unwrap_or(label);
        first.trim_end_matches([':', ',', '(']).to_string()
    } else {
        label.to_string()
    }
}
/// Quasicrystal wave counts offered in the dialog.
pub const WAVES_CHOICE_MIN: u32 = 3;
pub const WAVES_CHOICE_MAX: u32 = 12;
/// Quasicrystal flow speeds offered in the dialog: (radians/s, shown text).
pub const WAVE_SPEEDS: [(&str, &str); 5] =
    [("0", "Still"), ("0.3", "Slow"), ("0.6", "Medium"), ("1.2", "Fast"), ("2.4", "Very fast")];
/// Largest burn-in drift from the centred position, pixels per axis.
pub const SHIFT_RADIUS_MAX: u8 = 25;
/// Highest rendering resolution (Boiler mode: 6x the characters per axis).
pub const DENSITY_MAX: u8 = 6;

fn on_off(v: bool) -> String {
    if v { "on" } else { "off" }.to_string()
}

fn parse_on_off(s: &str) -> Option<bool> {
    match s {
        "on" | "1" | "true" | "yes" => Some(true),
        "off" | "0" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn layout_id(l: Layout) -> &'static str {
    l.id()
}

/// `s` with its first letter in capitals (shown option names; the INI
/// values stay lowercase).
fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// The Colour and Background colour setting that means the custom gradient.
pub const CUSTOM: &str = "custom";
/// INI key of the custom gradient (`#rrggbb:#rrggbb:...`).
pub const CUSTOM_GRADIENT_KEY: &str = "custom_gradient";
/// Colours a custom gradient can have.
pub const CUSTOM_STOPS_MAX: usize = 8;
/// The custom gradient before one is made: night blue to pale gold.
pub const CUSTOM_GRADIENT_DEFAULT: [u32; 4] = [0x0b1d3a, 0x2f6db5, 0x7ad3e8, 0xf4f1c9];

/// A gradient's colours as stored: `#rrggbb:#rrggbb:...`.
pub fn gradient_text(stops: &[u32]) -> String {
    stops.iter().map(|c| format!("#{:06x}", c & 0xff_ffff)).collect::<Vec<_>>().join(":")
}

/// A stored custom gradient: 2..=[`CUSTOM_STOPS_MAX`] hex colours
/// (`#rrggbb` or `rrggbb`, separated by `:` `,` `;` `/` or spaces).
pub fn parse_gradient(v: &str) -> Option<Vec<u32>> {
    let v = v.trim().trim_matches('"');
    let stops: Option<Vec<u32>> = v.split([',', ':', ';', '/', ' ']).filter(|p| !p.is_empty()).map(parse_hex_color).collect();
    stops.filter(|s| (2..=CUSTOM_STOPS_MAX).contains(&s.len()))
}

/// `#rrggbb`, `rrggbb` or `#rgb` as 0xRRGGBB.
pub fn parse_hex_color(s: &str) -> Option<u32> {
    let h = s.trim().trim_start_matches('#');
    match h.len() {
        6 => u32::from_str_radix(h, 16).ok(),
        3 => {
            let v = u32::from_str_radix(h, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 0xf, (v >> 4) & 0xf, v & 0xf);
            Some(((r * 17) << 16) | ((g * 17) << 8) | (b * 17))
        }
        _ => None,
    }
}

/// Ways the Custom colour dialog generates a gradient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harmony {
    /// Random hues, dark to light.
    Random,
    /// Neighbouring hues round the first colour's, dark to light.
    Analogous,
    /// From the first colour's hue across to its opposite.
    Complementary,
    /// The first colour's hue and the two a third of the wheel away.
    Triadic,
    /// The first colour's own shades, black through it to white.
    Shades,
}

impl Harmony {
    pub const ALL: [Harmony; 5] = [Harmony::Random, Harmony::Analogous, Harmony::Complementary, Harmony::Triadic, Harmony::Shades];

    pub fn label(self) -> &'static str {
        match self {
            Harmony::Random => "&Random",
            Harmony::Analogous => "&Analogous",
            Harmony::Complementary => "Co&mplementary",
            Harmony::Triadic => "&Triadic",
            Harmony::Shades => "S&hades",
        }
    }
}

/// 0xRRGGBB as (hue 0..1, saturation, lightness).
pub fn rgb_to_hsl(c: u32) -> (f32, f32, f32) {
    let [r, g, b] = [(c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff].map(|v| v as f32 / 255.0);
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let l = (hi + lo) / 2.0;
    let d = hi - lo;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    let h = if hi == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if hi == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } / 6.0;
    (h, s.min(1.0), l)
}

/// (hue 0..1 (wraps), saturation, lightness) as 0xRRGGBB.
pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> u32 {
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(1.0) * 6.0;
    let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let to = |v: f32| (((v + m).clamp(0.0, 1.0)) * 255.0).round() as u32;
    (to(r) << 16) | (to(g) << 8) | to(b)
}

/// A gradient of `n` colours made `how`, from `first` (the first colour
/// now; Random ignores it). Each runs dark to light, so it reads as a
/// brightness ramp too.
pub fn generate_gradient(how: Harmony, first: u32, n: usize, rng: &mut fastrand::Rng) -> Vec<u32> {
    let n = n.clamp(2, CUSTOM_STOPS_MAX);
    let (h0, s0, _) = rgb_to_hsl(first);
    let s0 = if s0 < 0.15 { 0.65 } else { s0 };
    let at = |k: usize| k as f32 / (n - 1) as f32;
    // dark to light, never quite black or white
    let light = |k: usize| 0.08 + 0.82 * at(k);
    match how {
        Harmony::Random => {
            let (base, step) = (rng.f32(), (rng.f32() - 0.5) * 0.5);
            let sat = 0.5 + 0.4 * rng.f32();
            (0..n).map(|k| hsl_to_rgb(base + step * k as f32 + 0.04 * (rng.f32() - 0.5), sat, light(k))).collect()
        }
        Harmony::Analogous => (0..n).map(|k| hsl_to_rgb(h0 + (at(k) - 0.5) / 6.0, s0, light(k))).collect(),
        Harmony::Complementary => (0..n).map(|k| hsl_to_rgb(h0 + 0.5 * at(k), s0, light(k))).collect(),
        Harmony::Triadic => (0..n).map(|k| hsl_to_rgb(h0 + (k % 3) as f32 / 3.0, s0, light(k))).collect(),
        Harmony::Shades => (0..n).map(|k| hsl_to_rgb(h0, s0, 0.03 + 0.94 * at(k))).collect(),
    }
}

/// The Light colours drop-down: (INI value, shown text).
pub fn dyn_palettes() -> Vec<(String, String)> {
    let mut v = vec![("white".to_string(), "White".to_string()), ("match".to_string(), "Match (the solids' colour)".to_string())];
    v.extend(color::PRESETS.iter().map(|(id, _, _)| (id.to_string(), capitalized(id))));
    v
}
/// INI key of the sound source.
pub const SOUND_SOURCE_KEY: &str = "sound_source";
/// The sound levels' multipliers offered.
pub const SOUND_GAINS: [u8; 4] = [1, 2, 4, 8];
/// How quickly sound inputs can follow the sound, ms.
pub const SOUND_RESPONSES: [u16; 6] = [30, 60, 120, 250, 500, 1000];
/// The noise gates offered, dB below full scale (0: none).
pub const SOUND_GATES: [u8; 6] = [0, 70, 60, 50, 40, 30];
/// The band and channel gains offered, percent.
pub const SOUND_PERCENTS: [u16; 6] = [0, 25, 50, 100, 200, 400];
/// The Inputs dialog's metric check boxes: (INI key, metric, shown text);
/// one per [`MetricKind::family`] (Sound covers its bass, mid, treble and
/// pitch).
pub const METRIC_SWITCHES: [(&str, MetricKind, &str); 15] = [
    ("use_cpu", MetricKind::Cpu, "CPU load"),
    ("use_ram", MetricKind::Ram, "RAM"),
    ("use_disk", MetricKind::Disk, "Disks (all)"),
    ("use_net", MetricKind::Net, "Network (all)"),
    ("use_gpu", MetricKind::Gpu, "GPU load"),
    ("use_nic", MetricKind::Nic, "Network adapter"),
    ("use_disk_dev", MetricKind::DiskDev, "Disk device"),
    ("use_cpu_temp", MetricKind::CpuTemp, "CPU temperature"),
    ("use_gpu_temp", MetricKind::GpuTemp, "GPU temperature"),
    ("use_cpu_freq", MetricKind::CpuFreq, "CPU frequency"),
    ("use_gpu_freq", MetricKind::GpuFreq, "GPU frequency"),
    ("use_cpu_volt", MetricKind::CpuVolt, "CPU voltage"),
    ("use_gpu_volt", MetricKind::GpuVolt, "GPU voltage"),
    ("use_disk_temp", MetricKind::DiskTemp, "Disk temperature"),
    ("use_sound", MetricKind::Sound, "Sound"),
];

/// The solids with the metrics in `off` switched off: an input reading one
/// is off, and a solid left without inputs isn't shown. With none left, the
/// first metric still on has one.
pub fn solids_without(solids: &[Binding], off: &[MetricKind]) -> Vec<Binding> {
    let left: Vec<Binding> = solids
        .iter()
        .filter_map(|b| {
            let mut b = b.clone();
            for i in b.inputs.iter_mut().filter(|i| i.metric.as_ref().is_some_and(|m| off.contains(&m.kind.family()))) {
                *i = Input::OFF;
            }
            b.primary().is_some().then_some(b)
        })
        .collect();
    match METRIC_SWITCHES.iter().find(|m| !off.contains(&m.1)) {
        Some(&(_, kind, _)) if left.is_empty() => vec![Binding::of(MetricSpec::new(kind))],
        Some(_) => left,
        None => solids.to_vec(),
    }
}

/// INI keys of the Metrics dialog's solids, in order (unused ones unset).
pub const SOLID_KEYS: [&str; MAX_SOLIDS] =
    ["solid1", "solid2", "solid3", "solid4", "solid5", "solid6", "solid7", "solid8", "solid9", "solid10", "solid11", "solid12"];
/// INI key of the delta inputs' period, seconds.
pub const DELTA_PERIOD_KEY: &str = "delta_period";
/// INI key of the Metrics dialog's Split CPU.
pub const SPLIT_CPU_KEY: &str = "split_cpu";

/// The default solids' metrics, one component each, in the solids' order.
pub const DEFAULT_METRICS: [MetricKind; MAX_SOLIDS] = [
    MetricKind::Cpu,
    MetricKind::Ram,
    MetricKind::Gpu,
    MetricKind::Disk,
    MetricKind::Net,
    MetricKind::CpuTemp,
    MetricKind::GpuTemp,
    MetricKind::CpuFreq,
    MetricKind::GpuFreq,
    MetricKind::DiskTemp,
    MetricKind::CpuVolt,
    MetricKind::GpuVolt,
];
/// What a default solid's curvature and truncation inputs reach at full
/// load (a solid that is a truncation of a simpler one instead starts
/// truncated and loses it under load).
pub const DEFAULT_CURVATURE: f32 = 5.0;
pub const DEFAULT_TRUNCATION: f32 = 0.5;

/// The solids before any are chosen: the 12 simplest shapes, simplest
/// first, each with its own component ([`DEFAULT_METRICS`]) driving its
/// size, spin, colour, curvature and truncation (complexity off). A
/// truncated shape is its parent with inverted truncation, so at rest
/// each is its own shape.
pub fn default_solids() -> Vec<Binding> {
    crate::drive::ladder()
        .into_iter()
        .zip(DEFAULT_METRICS)
        .map(|(shape, kind)| {
            let i = Input::abs(MetricSpec::new(kind));
            let mut b = Binding::of(MetricSpec::new(kind));
            b.inputs[Drive::Curvature as usize] = i.clone();
            b.inputs[Drive::Truncation as usize] = i;
            b.curvature = DEFAULT_CURVATURE;
            match shape.truncation_of() {
                // (to the hundredth, as saved)
                Some((parent, t)) => (b.solid, b.truncation, b.trunc_invert) = (Some(parent), (t * 100.0).round() / 100.0, true),
                None => (b.solid, b.truncation) = (Some(shape), DEFAULT_TRUNCATION),
            }
            b
        })
        .collect()
}

/// The five classic solids: CPU, RAM, disk, network and GPU, each driving
/// its solid's size, spin and colour.
fn classic_solids() -> Vec<Binding> {
    ["cpu", "ram", "disk", "net", "gpu"].map(|m| Binding::of(MetricSpec::parse(m).expect("built-in metric"))).to_vec()
}

/// Solids from settings written before the Metrics dialog: the five main
/// metrics plus the former Extra metrics choice (`nic`, `disk` or `both`).
fn solids_from_extras(v: Option<&str>) -> Vec<Binding> {
    let mut s = classic_solids();
    let (nic, disk) = match v {
        Some("nic") => (true, false),
        Some("disk") => (false, true),
        Some("both") => (true, true),
        _ => (false, false),
    };
    for (on, m) in [(nic, MetricKind::Nic), (disk, MetricKind::DiskDev)] {
        if on {
            s.push(Binding::of(MetricSpec::new(m)));
        }
    }
    s
}

/// A dialog drop-down: INI key, label, (INI value, shown text) choices, and
/// whether it is part of the look (greyed out while the look is random).
pub struct Choice {
    pub key: &'static str,
    pub label: &'static str,
    pub options: Vec<(String, String)>,
    pub look: bool,
    /// Shown in the Appearance group (every look setting is; so are a few
    /// that always apply).
    pub appearance: bool,
    /// Shown in this secondary dialog instead of the main one.
    pub panel: Option<Panel>,
}

/// Whether `key` is an on/off setting.
pub fn is_flag(key: &str) -> bool {
    ["random", "shift", "custom_ramp", SPLIT_CPU_KEY].contains(&key)
        || choices().iter().any(|c| c.key == key && c.options.len() == 2 && c.options.iter().all(|(v, _)| v == "on" || v == "off"))
}

/// Every drop-down in the configuration dialog, in display order.
pub fn choices() -> Vec<Choice> {
    let opt = |v: &str, t: &str| (v.to_string(), t.to_string());
    let on_off = || vec![opt("on", "On"), opt("off", "Off")];
    let mut colors = vec![opt("off", "Off (monochrome)")];
    colors.extend(color::PRESETS.iter().map(|(id, _, _)| opt(id, &capitalized(id))));
    colors.push(opt(CUSTOM, "Custom (the Custom colour dialog's)"));
    let mut bg_colors = vec![
        opt("auto", "Auto (by brightness when the solids are)"),
        opt("off", "Off (uncoloured)"),
        opt("match", "Match (the solids' gradient, by brightness)"),
    ];
    bg_colors.extend(color::PRESETS.iter().map(|(id, _, _)| opt(id, &capitalized(id))));
    bg_colors.push(opt(CUSTOM, "Custom (the Custom colour dialog's)"));
    let patterns = Pattern::ALL.iter().map(|p| opt(p.id(), &capitalized(p.id()))).collect();
    let lums = (0..=10).map(|l| opt(&l.to_string(), &if l == 0 { "0 (no floor)".into() } else { l.to_string() })).collect();
    let waves = (WAVES_CHOICE_MIN..=WAVES_CHOICE_MAX).map(|n| opt(&n.to_string(), &format!("{n}-fold"))).collect();
    let speeds = WAVE_SPEEDS.iter().map(|&(v, t)| opt(v, t)).collect();
    let mut caps = vec![opt("display", "Display refresh rate")];
    caps.extend([30, 60, 75, 90, 120, 144, 165, 240].map(|f| opt(&f.to_string(), &format!("{f} fps"))));
    let budgets = [5, 10, 15, 20, 25, 30, 40, 50].map(|b| opt(&b.to_string(), &format!("{b}%"))).to_vec();
    let look = |key, label, options| Choice { key, label, options, look: true, appearance: true, panel: None };
    // shown with the look, but kept as set (not randomised) every run
    let styled = |key, label, options| Choice { key, label, options, look: false, appearance: true, panel: None };
    let always = |key, label, options| Choice { key, label, options, look: false, appearance: false, panel: None };
    // background settings, in the Background options dialog
    let bg_look = |key, label, options| Choice { key, label, options, look: true, appearance: false, panel: Some(Panel::Background) };
    let in_panel =
        |panel, key, label, options| Choice { key, label, options, look: false, appearance: false, panel: Some(panel) };
    let mut v = vec![
        look("layout", "Layout", Layout::ALL.iter().map(|l| opt(l.id(), &capitalized(l.id()))).collect()),
        in_panel(
            Panel::Layout,
            "ordering",
            "Ordering",
            vec![
                opt("listed", "As listed (metric order)"),
                opt("simple", "Simple to complex"),
                opt("complex", "Complex to simple"),
                opt("random", "Random"),
            ],
        ),
        in_panel(Panel::Layout, "orbit_center", "Orbit centre", OrbitCenter::ALL.iter().map(|c| opt(c.id(), c.label())).collect()),
        in_panel(Panel::Layout, "bounce_mode", "Bounce path", BounceMode::ALL.iter().map(|m| opt(m.id(), m.label())).collect()),
        in_panel(
            Panel::Rendering,
            "renderer",
            "Renderer",
            vec![opt("cpu", "CPU: characters"), opt("gpu", "GPU: Space heater, characters"), opt("pixels", "Pixels: Space heater, discrete pixels")],
        ),
        in_panel(Panel::Rendering, "adaptive", "Adaptive quality", on_off()),
        look(
            "camera",
            "Camera",
            vec![
                opt("static", "Static"),
                opt("orbit", "Orbit"),
                opt("focus", "Focus on busiest"),
                opt("tilt", "Tilt: orbit, rising 20-80 degrees and back"),
                opt("resonance", "Resonance: orbit, 3 waves of 20 degrees per turn"),
                opt("pendulum", "Pendulum: swings side to side in front"),
                opt("figure8", "Figure 8: a figure eight in front"),
                opt("swoop", "Swoop: orbit, low and close, then high and far"),
                opt("ellipse", "Ellipse: orbit, close past two sides"),
            ],
        ),
        look("color", "Colour", colors),
        look(
            "color_by",
            "Colour source (solids)",
            vec![
                opt("lum", "Brightness"),
                opt("load", "Load per solid"),
                opt("spin", "Spin speed and direction"),
                opt("sound", "Sound: frequency band per solid"),
            ],
        ),
        bg_look("bg_color", "Background colour", bg_colors),
        look("bg_pattern", "Background pattern", patterns),
        bg_look("bg_lum", "Background luminosity", lums),
        bg_look("bg_waves", "Quasicrystal waves", waves),
        bg_look("bg_fractal", "Fractal", FractalKind::ALL.iter().map(|k| opt(k.id(), k.label())).collect()),
        bg_look("bg_zoom", "Infinite zoom", on_off()),
        bg_look("bg_wave_speed", "Pattern flow", speeds),
        bg_look("bg_invert_half", "Invert half", on_off()),
        bg_look("bg_rotate", "Floor turn", vec![opt("off", "Off"), opt("cw", "Clockwise"), opt("ccw", "Anticlockwise")]),
        in_panel(Panel::Background, "bg_sound", "Sound colouring", FloorSound::ALL.iter().map(|m| opt(m.id(), m.label())).collect()),
        look("wireframe", "Wireframe overlay", on_off()),
        look("stats", "Stats bar", on_off()),
        look("fps_invert", "Inverted frame rate", on_off()),
        always("fps_cap", "Frame-rate cap", caps),
        always("budget", "CPU budget", budgets),
        always("overdrive", "Overdrive", on_off()),
        always(
            "density",
            "Rendering resolution",
            vec![
                opt("1", "Standard"),
                opt("2", "Double"),
                opt("3", "Triple"),
                opt("4", "Quadruple"),
                opt("5", "Quintuple"),
                // a no-break space keeps both words in the drop-down
                opt("6", "Boiler\u{a0}mode"),
            ],
        ),
        always("density_manual", "Manual", on_off()),
        always(
            "levels",
            "Luminosity levels",
            vec![opt("8", "8"), opt("16", "16"), opt("32", "32")],
        ),
        always(
            "colors",
            "Palette size",
            color::PALETTE_SIZES.iter().map(|n| opt(&n.to_string(), &format!("{n} colours"))).collect(),
        ),
        in_panel(Panel::Lights, "dyn_lights", "Number of lights", (0..=MAX_DYN_LIGHTS).map(|n| opt(&n.to_string(), &n.to_string())).collect()),
        in_panel(Panel::Lights, "dyn_palette", "Light colours", dyn_palettes()),
        in_panel(Panel::Lights, "dyn_motion", "Light movement", vec![opt("random", "Random"), opt("orbit", "Orbit"), opt("pogo", "Pogo"), opt("trailing", "Trailing"), opt("leading", "Leading")]),
        in_panel(Panel::Lights, "dyn_style", "Light style", vec![opt("gradient", "Gradient"), opt("circle", "Circle"), opt("invisible", "Invisible")]),
        in_panel(
            Panel::Lights,
            "dyn_intensity",
            "Light intensity",
            (INTENSITY_RANGE.0 as u32..=INTENSITY_RANGE.1 as u32).map(|n| opt(&n.to_string(), &format!("x{n}"))).collect(),
        ),
        in_panel(Panel::Lights, "dyn_react", "Light reactivity", on_off()),
        in_panel(Panel::Lights, "solar_sun", "Dynamic sun (Solar layout)", on_off()),
        always("dynamic", "Dynamic mode", on_off()),
        styled("sound", "Sound halo", on_off()),
        in_panel(
            Panel::Halo,
            "halo_swing",
            "Halo size swing",
            HALO_SWING_PCT.iter().map(|p| opt(&p.to_string(), &format!("\u{b1}{p}%"))).collect(),
        ),
        in_panel(Panel::Halo, "halo_bands", "Halo bounce by frequency", on_off()),
        in_panel(
            Panel::Halo,
            "halo_color",
            "Halo colour",
            vec![
                opt("under", "Under (what it passes over)"),
                opt("solid", "Solid (its own solid's colour)"),
                opt("size", "Size (quiet to loud along the gradient)"),
                opt("bass", "Bass (the bass level)"),
            ],
        ),
        always("auto_distance", "Dynamic camera distance", on_off()),
        styled("far_ground", "Extended floor distance", on_off()),
        styled("floor_clearance", "Minimum floor distance", on_off()),
        styled("tag_fixed", "Fixed tag length", on_off()),
        styled("tags", "Tags", on_off()),
        styled(
            "tag_color",
            "Tag colour",
            crate::color::TagColor::CHOICES.iter().map(|c| opt(&c.id(), c.describe())).collect(),
        ),
        styled(
            "tag_place",
            "Tag positions",
            vec![
                opt("circle", "Circle"),
                opt("beside", "Beside"),
                // a no-break space keeps both words in the drop-down
                opt("corner", "Fixed\u{a0}corner"),
                opt("below", "Below"),
                opt("trailing", "Trailing"),
            ],
        ),
        styled("tag_font_random", "Random font", on_off()),
        styled(
            "tag_text",
            "Tag size",
            vec![
                opt("auto", "Auto (sized to the text: one line, or block letters 1x to 3x)"),
                opt("line", "Line (always one line)"),
                opt("blocks", "Blocks"),
                opt("blocks2", "Blocks 2x"),
                opt("blocks3", "Blocks 3x"),
                opt("blocks4", "Blocks 4x"),
            ],
        ),
        always(
            "shift_radius",
            "Burn-in shift range",
            (1..=SHIFT_RADIUS_MAX).map(|r| opt(&r.to_string(), &format!("\u{b1}{r} px"))).collect(),
        ),
    ];
    v.extend(METRIC_SWITCHES.iter().map(|&(key, _, label)| in_panel(Panel::Inputs, key, label, on_off())));
    v.push(in_panel(
        Panel::Inputs,
        "sound_channel",
        "Channel",
        SoundChannel::ALL.iter().map(|c| opt(c.id(), c.name())).collect(),
    ));
    v.push(in_panel(
        Panel::Inputs,
        "sound_gain",
        "Sensitivity",
        SOUND_GAINS.iter().map(|g| opt(&g.to_string(), &format!("x{g}"))).collect(),
    ));
    v.push(in_panel(
        Panel::Inputs,
        "sound_response",
        "Response",
        SOUND_RESPONSES.iter().map(|r| opt(&r.to_string(), &format!("{r} ms"))).collect(),
    ));
    v.push(in_panel(
        Panel::Inputs,
        "sound_gate",
        "Noise gate",
        SOUND_GATES
            .iter()
            .map(|&g| opt(&g.to_string(), &if g == 0 { "Off".to_string() } else { format!("-{g} dB") }))
            .collect(),
    ));
    let percents = || SOUND_PERCENTS.iter().map(|p| opt(&p.to_string(), &format!("{p}%"))).collect::<Vec<_>>();
    for (key, label) in SOUND_PERCENT_KEYS {
        v.push(in_panel(Panel::Inputs, key, label, percents()));
    }
    v
}

/// The Inputs dialog's band and channel gains: (INI key, shown text).
pub const SOUND_PERCENT_KEYS: [(&str, &str); 6] = [
    ("sound_bass", "Bass"),
    ("sound_mid", "Mid"),
    ("sound_treble", "Treble"),
    ("sound_left", "Left channel"),
    ("sound_right", "Right channel"),
    ("sound_other", "Other channels"),
];

impl ScrSettings {
    /// What the Inputs dialog's sound tuning does to what is heard: the
    /// sensitivity, noise gate and band gains.
    pub fn sound_tuning(&self) -> SoundTuning {
        let p = |v: u16| v as f32 / 100.0;
        SoundTuning {
            gain: self.sound_gain as f32,
            gate: SoundTuning::gate_of_db(self.sound_gate),
            parts: [p(self.sound_bass), p(self.sound_mid), p(self.sound_treble)],
        }
    }

    /// Each channel's gain, in WASAPI order (left, right, then the rest).
    pub fn channel_gains(&self) -> [f32; MAX_CHANNELS] {
        let mut g = [self.sound_other as f32 / 100.0; MAX_CHANNELS];
        g[0] = self.sound_left as f32 / 100.0;
        g[1] = self.sound_right as f32 / 100.0;
        g
    }

    /// How quickly the sound inputs follow the sound: their smoothing's
    /// time constant, seconds.
    pub fn sound_response_tau(&self) -> f32 {
        self.sound_response as f32 / 1000.0
    }

    /// The sound halo shows: it is on, and there is something to listen to.
    pub fn halo_shows(&self) -> bool {
        self.sound && self.sound_source != SoundSource::Off
    }

    /// The rendering CPU budget, share of wall time: the slider's, or all
    /// of it with overdrive on.
    pub fn budget(&self) -> f32 {
        if self.overdrive { 1.0 } else { self.budget_pct as f32 / 100.0 }
    }

    /// `(key, value)` pairs, as the settings file, the log and the preview
    /// have them.
    pub fn to_pairs(&self) -> Vec<(&'static str, String)> {
        let mut v = self.look_pairs();
        // Tuning: every key, empty when not set (so saving clears it).
        for t in &TUNABLES {
            let set = self.tuning.iter().find(|(k, _)| *k == t.key).map(|&(_, x)| t.show(x));
            v.push((t.ini, set.unwrap_or_default()));
        }
        // (cleared: Floor scroll Z, from before the floor was the x, y plane)
        v.push((LEGACY_SCROLL_Z, String::new()));
        v
    }

    fn look_pairs(&self) -> Vec<(&'static str, String)> {
        let mut v = vec![
            ("random", on_off(self.random)),
            ("layout", layout_id(self.layout).into()),
            ("camera", self.camera.id().into()),
            ("color", self.color.clone()),
            ("color_by", self.color_by.id().into()),
            ("bg_color", self.bg_color.clone()),
            (CUSTOM_GRADIENT_KEY, gradient_text(&self.custom_gradient)),
            ("bg_pattern", self.bg_pattern.id().into()),
            ("bg_lum", self.bg_lum.to_string()),
            ("bg_waves", self.bg_waves.to_string()),
            ("bg_wave_speed", self.bg_wave_speed.to_string()),
            ("bg_invert_half", on_off(self.bg_invert_half)),
            ("bg_fractal", self.bg_fractal.id().into()),
            ("bg_zoom", on_off(self.bg_zoom)),
            ("bg_sound", self.bg_sound.id().into()),
            ("bg_rotate", match self.bg_rotate { Spin::Off => "off", Spin::Cw => "cw", Spin::Ccw => "ccw" }.into()),
            ("wireframe", on_off(self.wireframe)),
            ("stats", on_off(self.stats)),
            ("fps_invert", on_off(self.fps_invert)),
            ("dynamic", on_off(self.dynamic)),
            ("fps_cap", self.fps_cap.map_or_else(|| "display".to_string(), |f| f.to_string())),
            ("budget", self.budget_pct.to_string()),
            ("overdrive", on_off(self.overdrive)),
            ("density", self.density.to_string()),
            ("density_manual", on_off(self.density_manual)),
            ("levels", levels_id(self.levels).into()),
            ("custom_ramp", on_off(self.custom_ramp)),
            // quoted, so a leading space (the usual darkest glyph) survives
            // the INI file and the log
            ("ramp", format!("\"{}\"", self.ramp)),
            ("colors", self.colors.to_string()),
            (SOUND_SOURCE_KEY, self.sound_source.id()),
            ("sound_gain", self.sound_gain.to_string()),
            ("sound_channel", self.sound_channel.id().to_string()),
            ("sound_response", self.sound_response.to_string()),
            ("sound_gate", self.sound_gate.to_string()),
            ("sound_bass", self.sound_bass.to_string()),
            ("sound_mid", self.sound_mid.to_string()),
            ("sound_treble", self.sound_treble.to_string()),
            ("sound_left", self.sound_left.to_string()),
            ("sound_right", self.sound_right.to_string()),
            ("sound_other", self.sound_other.to_string()),
            ("sound", on_off(self.sound)),
            ("halo_swing", self.halo_swing.to_string()),
            ("halo_bands", on_off(self.halo_bands)),
            ("halo_color", self.halo_color.id().into()),
            ("ordering", self.ordering.id().into()),
            ("orbit_center", self.orbit_center.id().into()),
            ("bounce_mode", self.bounce_mode.id().into()),
            ("adaptive", on_off(self.adaptive)),
            ("renderer", self.renderer_id().into()),
            ("auto_distance", on_off(self.auto_distance)),
            ("far_ground", on_off(self.far_ground)),
            ("floor_clearance", on_off(self.floor_clearance)),
            ("dyn_lights", self.dyn_lights.to_string()),
            ("solar_sun", on_off(self.solar_sun)),
            ("dyn_motion", self.dyn_motion.id().into()),
            ("dyn_palette", self.dyn_palette.clone()),
            ("dyn_style", self.dyn_style.id().into()),
            ("dyn_intensity", self.dyn_intensity.to_string()),
            ("dyn_react", on_off(self.dyn_react)),
            ("tag_fixed", on_off(self.tag_fixed)),
            ("tags", on_off(self.tags)),
            ("tag_color", self.tag_color.id()),
            ("tag_text", self.tag_text.id().into()),
            ("tag_place", self.tag_place.id().into()),
            ("tag_font_random", on_off(self.tag_font_random)),
            ("shift", on_off(self.shift)),
            ("shift_min_frames", self.shift_min_frames.to_string()),
            ("shift_max_frames", self.shift_max_frames.to_string()),
            ("shift_radius", self.shift_radius.to_string()),
        ];
        v.extend(METRIC_SWITCHES.iter().map(|&(key, kind, _)| (key, on_off(!self.metrics_off.contains(&kind)))));
        // the Metrics dialog: every solid key, empty (unset) past the last solid
        for (k, key) in SOLID_KEYS.iter().enumerate() {
            v.push((key, self.solids.get(k).map(Binding::text).unwrap_or_default()));
        }
        v.push((DELTA_PERIOD_KEY, self.delta_period.to_string()));
        v.push((SPLIT_CPU_KEY, on_off(self.split_cpu)));
        v
    }

    /// Read settings through `get(key)`; missing or invalid values fall back
    /// to the defaults, one key at a time.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let d = Self::default();
        let val = |k: &str| get(k).map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty());
        let flag = |k: &str, def: bool| val(k).and_then(|v| parse_on_off(&v)).unwrap_or(def);
        let num = |k: &str| val(k).and_then(|v| v.parse::<u32>().ok());
        let percent = |k: &str, d: u16| num(k).and_then(|p| SOUND_PERCENTS.into_iter().find(|&x| x as u32 == p)).unwrap_or(d);
        let shift_min = num("shift_min_frames").filter(|v| (1..=SHIFT_FRAMES_MAX).contains(v)).unwrap_or(d.shift_min_frames);
        let shift_max = num("shift_max_frames")
            .filter(|v| (1..=SHIFT_FRAMES_MAX).contains(v))
            .unwrap_or(d.shift_max_frames)
            .max(shift_min);
        Self {
            random: flag("random", d.random),
            layout: val("layout").and_then(|v| v.parse().ok()).unwrap_or(d.layout),
            camera: val("camera").and_then(|v| v.parse().ok()).unwrap_or(d.camera),
            color: val("color")
                .filter(|v| v == "off" || v == CUSTOM || color::PRESETS.iter().any(|(id, _, _)| id == v))
                .unwrap_or(d.color.clone()),
            color_by: val("color_by").and_then(|v| v.parse().ok()).unwrap_or(d.color_by),
            bg_color: val("bg_color")
                .filter(|v| ["auto", "off", "match", CUSTOM].contains(&v.as_str()) || color::PRESETS.iter().any(|(id, _, _)| id == v))
                .unwrap_or(d.bg_color.clone()),
            bg_pattern: val("bg_pattern")
                .and_then(|v| v.parse().ok())
                .unwrap_or(d.bg_pattern),
            bg_lum: num("bg_lum").filter(|l| *l <= 10).map_or(d.bg_lum, |l| l as u8),
            bg_waves: num("bg_waves").filter(|n| (WAVES_CHOICE_MIN..=WAVES_CHOICE_MAX).contains(n)).unwrap_or(d.bg_waves),
            bg_wave_speed: val("bg_wave_speed")
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|v| v.is_finite() && (-20.0..=20.0).contains(v))
                .unwrap_or(d.bg_wave_speed),
            bg_invert_half: flag("bg_invert_half", d.bg_invert_half),
            bg_fractal: val("bg_fractal").and_then(|v| v.parse().ok()).unwrap_or(d.bg_fractal),
            bg_zoom: flag("bg_zoom", d.bg_zoom),
            bg_sound: val("bg_sound").and_then(|v| v.parse().ok()).unwrap_or(d.bg_sound),
            bg_rotate: val("bg_rotate").and_then(|v| v.parse().ok()).unwrap_or(d.bg_rotate),
            custom_gradient: get(CUSTOM_GRADIENT_KEY).and_then(|v| parse_gradient(&v)).unwrap_or(d.custom_gradient.clone()),
            wireframe: flag("wireframe", d.wireframe),
            stats: flag("stats", d.stats),
            fps_invert: flag("fps_invert", d.fps_invert),
            dynamic: flag("dynamic", d.dynamic),
            // (settings from before the Metrics dialog: the Extra metrics choice)
            solids: if SOLID_KEYS.iter().any(|k| get(k).is_some_and(|v| !v.trim().is_empty())) {
                let s: Vec<Binding> = SOLID_KEYS.iter().filter_map(|k| Binding::parse(get(k)?.trim()).ok()).collect();
                if s.is_empty() { d.solids.clone() } else { s }
            } else if let Some(extras) = val("extras") {
                solids_from_extras(Some(&extras))
            } else {
                d.solids.clone()
            },
            delta_period: num(DELTA_PERIOD_KEY)
                .filter(|p| (DELTA_PERIOD_RANGE.0 as u32..=DELTA_PERIOD_RANGE.1 as u32).contains(p))
                .unwrap_or(d.delta_period),
            split_cpu: flag(SPLIT_CPU_KEY, d.split_cpu),
            fps_cap: match val("fps_cap").as_deref() {
                None | Some("display") => None,
                Some(v) => v.parse::<u32>().ok().filter(|f| (30..=240).contains(f)).or(d.fps_cap),
            },
            budget_pct: num("budget").filter(|b| (1..=100).contains(b)).map_or(d.budget_pct, |b| b as u8),
            overdrive: flag("overdrive", d.overdrive),
            density: num("density").filter(|v| (1..=DENSITY_MAX as u32).contains(v)).map_or(d.density, |v| v as u8),
            density_manual: flag("density_manual", d.density_manual),
            levels: val("levels").and_then(|v| parse_levels(&v)).unwrap_or(d.levels),
            custom_ramp: flag("custom_ramp", d.custom_ramp),
            ramp: get("ramp").and_then(|v| parse_ramp(&v)).unwrap_or(d.ramp.clone()),
            colors: num("colors").map(|n| n as usize).filter(|n| color::PALETTE_SIZES.contains(n)).unwrap_or(d.colors),
            metrics_off: {
                let off: Vec<MetricKind> = METRIC_SWITCHES.iter().filter(|m| !flag(m.0, true)).map(|m| m.1).collect();
                if off.len() == METRIC_SWITCHES.len() { Vec::new() } else { off }
            },
            // (a device's id as it is, capitals and all)
            sound_source: get(SOUND_SOURCE_KEY).and_then(|v| SoundSource::parse(&v)).unwrap_or(d.sound_source.clone()),
            sound_gain: num("sound_gain").and_then(|g| SOUND_GAINS.into_iter().find(|&x| x as u32 == g)).unwrap_or(d.sound_gain),
            sound_channel: val("sound_channel").and_then(|v| SoundChannel::parse(&v)).unwrap_or(d.sound_channel),
            sound_response: num("sound_response")
                .and_then(|r| SOUND_RESPONSES.into_iter().find(|&x| x as u32 == r))
                .unwrap_or(d.sound_response),
            sound_gate: num("sound_gate").and_then(|g| SOUND_GATES.into_iter().find(|&x| x as u32 == g)).unwrap_or(d.sound_gate),
            sound_bass: percent("sound_bass", d.sound_bass),
            sound_mid: percent("sound_mid", d.sound_mid),
            sound_treble: percent("sound_treble", d.sound_treble),
            sound_left: percent("sound_left", d.sound_left),
            sound_right: percent("sound_right", d.sound_right),
            sound_other: percent("sound_other", d.sound_other),
            sound: flag("sound", d.sound),
            halo_swing: num("halo_swing")
                .and_then(|p| HALO_SWING_PCT.into_iter().find(|&q| q as u32 == p))
                .or_else(|| val("halo_wide").and_then(|v| parse_on_off(&v)).map(|w| if w { 30 } else { 10 }))
                .unwrap_or(d.halo_swing),
            tuning: TUNABLES
                .iter()
                .filter_map(|t| {
                    let num = |k: &str| val(k)?.parse::<f32>().ok().filter(|v| v.is_finite());
                    // Floor scroll Z from before the floor was the x, y plane:
                    // z ran toward the camera, y runs away from it
                    let v = num(t.ini).or_else(|| (t.key == "bg_scroll_y").then(|| num(LEGACY_SCROLL_Z).map(|z| -z)).flatten())?;
                    Some((t.key, t.snap(v)))
                })
                .collect(),
            halo_bands: flag("halo_bands", d.halo_bands),
            halo_color: val("halo_color").and_then(|v| color::HaloColor::parse(&v)).unwrap_or(d.halo_color),
            ordering: val("ordering").and_then(|v| v.parse().ok()).unwrap_or(d.ordering),
            orbit_center: val("orbit_center").and_then(|v| v.parse().ok()).unwrap_or(d.orbit_center),
            bounce_mode: val("bounce_mode").and_then(|v| v.parse().ok()).unwrap_or(d.bounce_mode),
            adaptive: flag("adaptive", d.adaptive),
            // (renderer=; before it, two switches: space_heater, space_heater_pixels)
            space_heater: match val("renderer").as_deref() {
                Some("gpu" | "pixels") => true,
                Some(_) => false,
                None => flag("space_heater", d.space_heater),
            },
            space_heater_pixels: match val("renderer").as_deref() {
                Some("pixels") => true,
                Some(_) => false,
                None => flag("space_heater_pixels", d.space_heater_pixels),
            },
            auto_distance: flag("auto_distance", d.auto_distance),
            far_ground: flag("far_ground", d.far_ground),
            floor_clearance: flag("floor_clearance", d.floor_clearance),
            dyn_lights: num("dyn_lights").filter(|n| *n <= MAX_DYN_LIGHTS as u32).map_or(d.dyn_lights, |n| n as u8),
            dyn_motion: val("dyn_motion").and_then(|v| v.parse().ok()).unwrap_or(d.dyn_motion),
            solar_sun: flag("solar_sun", d.solar_sun),
            dyn_palette: val("dyn_palette").filter(|v| dyn_palettes().iter().any(|(id, _)| id == v)).unwrap_or(d.dyn_palette.clone()),
            dyn_style: val("dyn_style").and_then(|v| v.parse().ok()).unwrap_or(d.dyn_style),
            dyn_intensity: num("dyn_intensity")
                .filter(|n| (INTENSITY_RANGE.0 as u32..=INTENSITY_RANGE.1 as u32).contains(n))
                .map_or(d.dyn_intensity, |n| n as u8),
            dyn_react: flag("dyn_react", d.dyn_react),
            tag_fixed: flag("tag_fixed", d.tag_fixed),
            tags: flag("tags", d.tags),
            tag_color: val("tag_color").and_then(|v| v.parse().ok()).unwrap_or(d.tag_color),
            tag_text: val("tag_text").and_then(|v| TagText::parse(&v)).unwrap_or(d.tag_text),
            // (settings from before Tag positions: fixed tag length meant
            // tags beside their solids, off the circle)
            tag_place: val("tag_place")
                .and_then(|v| v.parse().ok())
                .or_else(|| flag("tag_fixed", false).then_some(crate::overlay::TagPlace::Beside))
                .unwrap_or(d.tag_place),
            tag_font_random: flag("tag_font_random", d.tag_font_random),
            shift: flag("shift", d.shift),
            shift_min_frames: shift_min,
            shift_max_frames: shift_max,
            shift_radius: num("shift_radius")
                .filter(|r| (1..=SHIFT_RADIUS_MAX as u32).contains(r))
                .map_or(d.shift_radius, |r| r as u8),
        }
    }

    /// A colour setting as the config takes it: `custom` becomes the
    /// custom gradient's colours.
    fn color_spec(&self, v: &str) -> String {
        if v == CUSTOM { gradient_text(&self.custom_gradient) } else { v.to_string() }
    }

    /// The solids (always), and unless the look is random, the chosen look
    /// in place of the random one.
    /// The Renderer drop-down's value: `cpu`, `gpu` or `pixels`.
    pub fn renderer_id(&self) -> &'static str {
        match (self.space_heater, self.space_heater_pixels) {
            (false, _) => "cpu",
            (true, false) => "gpu",
            (true, true) => "pixels",
        }
    }

    pub fn apply(&self, c: &mut Config) {
        self.apply_solids(c);
        if self.random {
            return;
        }
        c.layout = self.layout;
        c.camera = self.camera;
        c.color = self.color_spec(&self.color);
        c.color_by = self.color_by;
        c.bg_color = self.color_spec(&self.bg_color);
        c.bg_pattern = self.bg_pattern;
        c.bg_lum = self.bg_lum as f32;
        c.bg_waves = self.bg_waves;
        c.bg_wave_speed = self.bg_wave_speed;
        c.bg_invert_half = self.bg_invert_half;
        c.bg_fractal = self.bg_fractal;
        c.bg_zoom = self.bg_zoom;
        c.bg_rotate = self.bg_rotate;
        c.wireframe = self.wireframe;
        c.show_stats = self.stats;
        c.fps_invert = self.fps_invert;
    }

    /// The Metrics dialog's solids as the config's bindings. A solid left
    /// on Auto takes the random look's solid for its metric while that is
    /// free (so a random look still shuffles the shapes), else whatever the
    /// config picks.
    fn apply_solids(&self, c: &mut Config) {
        // nothing to hear: as sound switched off
        let mut off = self.metrics_off.clone();
        if self.sound_source == SoundSource::Off && !off.contains(&MetricKind::Sound) {
            off.push(MetricKind::Sound);
        }
        let solids = solids_without(&self.solids, &off);
        let mut taken: Vec<SolidKind> = solids.iter().filter_map(|b| b.solid).collect();
        c.bindings = solids
            .iter()
            .take(MAX_SOLIDS)
            .map(|b| {
                let mut b = b.clone();
                let complexity = b.input(Drive::Complexity).metric.is_some();
                if b.solid.is_none() && !complexity {
                    let random = b.primary().and_then(|m| c.solids.get(&m.key())).and_then(|id| SolidKind::from_id(id));
                    if let Some(k) = random.filter(|k| !taken.contains(k)) {
                        taken.push(k);
                        b.solid = Some(k);
                    }
                }
                b.text()
            })
            .collect();
        c.delta_period = self.delta_period as f32;
        c.split_cpu = self.split_cpu;
    }
}

// ------------------------------------------------------------------ dynamic mode

/// Dynamic mode: seconds between changes, the least and the most.
pub const DYNAMIC_SECS: (f32, f32) = (5.0, 15.0);

/// The settings Dynamic mode changes: what the picture looks like (not its
/// size, speed, cost, or what it shows).
pub const DYNAMIC_KEYS: [&str; 19] = [
    "layout",
    "camera",
    "color",
    "color_by",
    "bg_color",
    "bg_pattern",
    "bg_lum",
    "bg_waves",
    "bg_wave_speed",
    "bg_invert_half",
    "bg_fractal",
    "bg_zoom",
    "bg_rotate",
    "wireframe",
    "halo_color",
    "dyn_palette",
    "dyn_motion",
    "dyn_style",
    "tag_color",
];

/// Dynamic mode: picks one setting at a time and another value for it.
#[derive(Debug, Clone)]
pub struct Dynamic {
    rng: fastrand::Rng,
}

impl Dynamic {
    pub fn new(seed: u64) -> Self {
        Self { rng: fastrand::Rng::with_seed(seed ^ 0x00D1_4A31_C0DE) }
    }

    /// How long until the next change.
    pub fn gap(&mut self) -> std::time::Duration {
        let (lo, hi) = DYNAMIC_SECS;
        std::time::Duration::from_secs_f32(lo + (hi - lo) * self.rng.f32())
    }

    /// Change one setting that shows in the running look `c` (chosen by `s`)
    /// to another of its values: which, and to what.
    pub fn change(&mut self, c: &mut Config, s: &mut ScrSettings) -> Option<(&'static str, String)> {
        let keys: Vec<&str> = DYNAMIC_KEYS.into_iter().filter(|k| shows(k, c, s)).collect();
        let key = *keys.get(self.rng.usize(..keys.len().max(1)))?;
        let key = DYNAMIC_KEYS.into_iter().find(|k| *k == key)?;
        let now = look_value(key, c, s);
        let others: Vec<String> = choices()
            .into_iter()
            .find(|x| x.key == key)?
            .options
            .into_iter()
            .map(|(v, _)| v)
            // (no floor, or no colour, would hide most of the rest for good)
            .filter(|v| !matches!((key, v.as_str()), ("bg_lum", "0") | ("color", "off")))
            .filter(|v| !(key == "color_by" && v == "sound" && !s.halo_shows()))
            .filter(|v| set_value(key, v, c, s).0 != now)
            .collect();
        let v = others.get(self.rng.usize(..others.len().max(1)))?.clone();
        let (_, config, settings) = set_value(key, &v, c, s);
        (*c, *s) = (config, settings);
        Some((key, v))
    }
}

/// Whether setting `key` makes a difference to look `c`.
fn shows(key: &str, c: &Config, s: &ScrSettings) -> bool {
    let floor = c.bg_lum > 0.0;
    let coloured = !c.color.trim().eq_ignore_ascii_case("off");
    let lights = c.dyn_lights > 0;
    match key {
        "color_by" => coloured,
        "bg_color" | "bg_pattern" | "bg_lum" => floor,
        "bg_waves" => floor && c.bg_pattern == Pattern::Quasicrystal,
        "bg_wave_speed" => floor && c.bg_pattern.animated(),
        "bg_invert_half" => floor && c.bg_pattern == Pattern::Polka,
        "bg_fractal" | "bg_zoom" => floor && c.bg_pattern == Pattern::Fractal,
        "bg_rotate" => floor && c.bg_pattern != Pattern::Solid,
        "halo_color" => s.halo_shows() && coloured,
        "dyn_palette" | "dyn_motion" | "dyn_style" => lights,
        "tag_color" => s.tags && coloured,
        _ => true,
    }
}

/// Look `c`'s value of setting `key`, to tell values apart.
fn look_value(key: &str, c: &Config, s: &ScrSettings) -> String {
    match key {
        "layout" => c.layout.id().into(),
        "camera" => c.camera.id().into(),
        "color" => c.color.clone(),
        "color_by" => c.color_by.id().into(),
        "bg_color" => c.bg_color.clone(),
        "bg_pattern" => c.bg_pattern.id().into(),
        "bg_lum" => c.bg_lum.to_string(),
        "bg_waves" => c.bg_waves.to_string(),
        "bg_wave_speed" => c.bg_wave_speed.to_string(),
        "bg_invert_half" => c.bg_invert_half.to_string(),
        "bg_fractal" => c.bg_fractal.id().into(),
        "bg_zoom" => c.bg_zoom.to_string(),
        "bg_rotate" => format!("{:?}", c.bg_rotate),
        "wireframe" => c.wireframe.to_string(),
        "halo_color" => c.halo_color.id().into(),
        "dyn_palette" => c.dyn_palette.clone(),
        "dyn_motion" => c.dyn_motion.id().into(),
        "dyn_style" => c.dyn_style.id().into(),
        "tag_color" => s.tag_color.id(),
        _ => String::new(),
    }
}

/// Look `c` (and `s`) with setting `key` at `v`, after its value there.
fn set_value(key: &str, v: &str, c: &Config, s: &ScrSettings) -> (String, Config, ScrSettings) {
    let gradient = gradient_text(&s.custom_gradient);
    let one = ScrSettings::from_lookup(|k| match k {
        CUSTOM_GRADIENT_KEY => Some(gradient.clone()),
        _ => (k == key).then(|| v.to_string()),
    });
    let (mut c, mut s) = (c.clone(), s.clone());
    match key {
        "layout" => c.layout = one.layout,
        "camera" => c.camera = one.camera,
        "color" => c.color = one.color_spec(&one.color),
        "color_by" => c.color_by = one.color_by,
        "bg_color" => c.bg_color = one.color_spec(&one.bg_color),
        "bg_pattern" => c.bg_pattern = one.bg_pattern,
        "bg_lum" => c.bg_lum = one.bg_lum as f32,
        "bg_waves" => c.bg_waves = one.bg_waves,
        "bg_wave_speed" => c.bg_wave_speed = one.bg_wave_speed,
        "bg_invert_half" => c.bg_invert_half = one.bg_invert_half,
        "bg_fractal" => c.bg_fractal = one.bg_fractal,
        "bg_zoom" => c.bg_zoom = one.bg_zoom,
        "bg_rotate" => c.bg_rotate = one.bg_rotate,
        "wireframe" => c.wireframe = one.wireframe,
        "halo_color" => c.halo_color = one.halo_color,
        "dyn_palette" => c.dyn_palette = one.dyn_palette,
        "dyn_motion" => c.dyn_motion = one.dyn_motion,
        "dyn_style" => c.dyn_style = one.dyn_style,
        "tag_color" => s.tag_color = one.tag_color,
        _ => {}
    }
    (look_value(key, &c, &s), c, s)
}

// ------------------------------------------------------------------ burn-in shift

/// OLED burn-in protection: every N frames (N random in `min..=max`) the
/// picture moves 1 px horizontally and 1 px vertically, drifting within
/// ±`radius` px of its centred position.
#[derive(Debug, Clone)]
pub struct PixelShift {
    offset: (i32, i32),
    radius: i32,
    min: u32,
    max: u32,
    left: u32,
    rng: fastrand::Rng,
}

impl PixelShift {
    pub fn new(seed: u64, radius: u8, min_frames: u32, max_frames: u32) -> Self {
        let min = min_frames.max(1);
        let max = max_frames.max(min);
        let mut rng = fastrand::Rng::with_seed(seed);
        let left = rng.u32(min..=max);
        Self { offset: (0, 0), radius: radius.max(1) as i32, min, max, left, rng }
    }

    pub fn offset(&self) -> (i32, i32) {
        self.offset
    }

    /// Call once per drawn frame; returns true when the picture moved.
    pub fn tick(&mut self) -> bool {
        self.left = self.left.saturating_sub(1);
        if self.left > 0 {
            return false;
        }
        let r = self.radius;
        let step = |v: i32, rng: &mut fastrand::Rng| {
            let d = if rng.bool() { 1 } else { -1 };
            if (v + d).abs() > r { v - d } else { v + d }
        };
        self.offset = (step(self.offset.0, &mut self.rng), step(self.offset.1, &mut self.rng));
        self.left = self.rng.u32(self.min..=self.max);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_that_do_nothing_with_their_dialog_as_set_are_idle() {
        let with = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|p| p.0 == k).map_or(String::new(), |p| p.1.to_string());
        assert!(idle_in_dialog("bounce_offset", with(&[("bounce_mode", "centre")])));
        assert!(!idle_in_dialog("bounce_offset", with(&[("bounce_mode", "both")])));
        assert!(idle_in_dialog("dyn_motion", with(&[("dyn_lights", "0")])));
        assert!(!idle_in_dialog("dyn_motion", with(&[("dyn_lights", "3")])));
        assert!(!idle_in_dialog("solar_sun", with(&[("dyn_lights", "0")])), "the sun needs no lights");
        for k in ["sound_gate", "sound_bass", "sound_other"] {
            assert!(idle_in_dialog(k, with(&[(SOUND_SOURCE_KEY, "off")])), "{k}");
            assert!(!idle_in_dialog(k, with(&[(SOUND_SOURCE_KEY, "output")])), "{k}");
        }
        assert!(!idle_in_dialog("spacing_exp", with(&[])));
    }

    #[test]
    fn overdrive_takes_the_whole_cpu() {
        let d = Display { width: 2560, height: 1440, refresh: 60 };
        let s = ScrSettings { random: false, budget_pct: 10, ..ScrSettings::default() };
        let od = ScrSettings { overdrive: true, ..s.clone() };
        assert_eq!((s.budget(), od.budget()), (0.10, 1.0));
        let (p, q) = (plan(&d, 4, &s).unwrap(), plan(&d, 4, &od).unwrap());
        assert_eq!(q.budget, 1.0);
        // the same speed test sizes the text for all of the CPU: smaller text, more cells
        let (px_full, ..) = font_height(&d, q.config.fps_max, p.sec_per_cell, 1.0);
        let (px_ten, ..) = font_height(&d, p.config.fps_max, p.sec_per_cell, 0.10);
        assert!(px_full <= px_ten);
        assert!(text_size_changed(&s, &od), "overdrive sets the text size");
        assert!(preview_settings(&preview_text(&od)).overdrive);
    }

    #[test]
    fn preview_file_round_trips_and_text_size_changes_are_told_apart() {
        let s = ScrSettings {
            random: false,
            camera: CameraMode::Tilt,
            tuning: vec![("orbit_period", 40.0)],
            fps_cap: Some(30),
            ..ScrSettings::default()
        };
        assert_eq!(preview_settings(&preview_text(&s)), s);
        assert_eq!(preview_settings(""), ScrSettings::default());
        // everything applies live; the text size settings re-size the text
        let live = ScrSettings { camera: CameraMode::Orbit, sound: false, colors: 64, random: true, ..s.clone() };
        assert!(!text_size_changed(&s, &live));
        for edited in [
            ScrSettings { budget_pct: 40, ..s.clone() },
            ScrSettings { density: 1, ..s.clone() },
            ScrSettings { fps_cap: None, ..s.clone() },
        ] {
            assert!(text_size_changed(&s, &edited));
        }
        let d = Display { width: 1920, height: 1080, refresh: 60 };
        let cfg = plan_config(&d, 9, &s);
        let coarse = text_size(&d, &cfg, &ScrSettings { density_manual: true, density: 1, ..s.clone() }, 1e-6);
        let fine = text_size(&d, &cfg, &ScrSettings { density_manual: true, density: 2, ..s.clone() }, 1e-6);
        assert!(fine.0 < coarse.0, "a finer resolution: smaller text");
        for k in TEXT_SIZE_KEYS {
            assert!(choices().iter().any(|c| c.key == k), "{k} is a dialog setting");
        }
        // the cheap re-plan is the plan's own config
        let d = Display { width: 1920, height: 1080, refresh: 60 };
        let p = plan(&d, 9, &s).unwrap();
        assert_eq!(plan_config(&d, 9, &s).to_toml(), p.config.to_toml());
    }

    #[test]
    fn default_solids_are_the_simplest_twelve_each_with_its_own_component() {
        let s = default_solids();
        assert_eq!(s.len(), MAX_SOLIDS);
        // at rest (inputs idle) each is its own shape: a truncated one starts
        // truncated, and they climb the complexity ladder
        let rest: Vec<SolidKind> = s
            .iter()
            .map(|b| {
                let parent = b.solid.unwrap();
                match SolidKind::ALL.iter().find(|k| k.truncation_of().is_some_and(|(p, t)| p == parent && (t - b.truncation).abs() < 0.01)) {
                    Some(&k) if b.trunc_invert => k,
                    _ => parent,
                }
            })
            .collect();
        assert_eq!(rest, crate::drive::ladder()[..MAX_SOLIDS]);
        let mut seen = Vec::new();
        for b in &s {
            let m = b.primary().unwrap().clone();
            assert!(!seen.contains(&m), "{m:?}: each its own component");
            seen.push(m.clone());
            for d in Drive::ALL {
                let want = if matches!(d, Drive::Complexity | Drive::Expansion) { None } else { Some(&m) };
                assert_eq!(b.input(d).metric.as_ref(), want, "{d:?}");
            }
            assert!(b.curvature > 0.0 && b.truncation > 0.0);
            // and they survive the settings file
            assert_eq!(Binding::parse(&b.text()).unwrap(), *b, "{}", b.text());
        }
        // nothing saved: these; settings from before the Metrics dialog keep theirs
        assert_eq!(ScrSettings::from_lookup(|_| None).solids, s);
    }

    #[test]
    fn metrics_switched_off_leave_the_solids() {
        let solid = |t: &str| Binding::parse(t).unwrap();
        let all = [solid("cube|cpu|cpu|cpu"), solid("auto|gpu|gpu|gpu"), solid("auto|cpu:2|gpu-temp|gpu|off|-6@gpu@both")];
        let texts = |off: &[MetricKind]| solids_without(&all, off).iter().map(Binding::text).collect::<Vec<_>>();
        assert_eq!(texts(&[]), all.iter().map(Binding::text).collect::<Vec<_>>());
        // inputs go off one by one; a solid with none left goes too
        assert_eq!(texts(&[MetricKind::Gpu]), ["cube|cpu|cpu|cpu|off", "auto|cpu:2|gpu-temp|off|off|-6"]);
        // every core is the CPU's
        assert_eq!(texts(&[MetricKind::Cpu]), ["auto|gpu|gpu|gpu|off", "auto|off|gpu-temp|gpu|off|-6@gpu@both"]);
        // none left: the first metric still on
        assert_eq!(texts(&[MetricKind::Cpu, MetricKind::Gpu, MetricKind::GpuTemp]), ["auto|ram|ram|ram|off"]);
        // and whatever is left can be shown
        let mut s = ScrSettings { metrics_off: vec![MetricKind::Cpu, MetricKind::Gpu], ..ScrSettings::default() };
        for random in [true, false] {
            s.random = random;
            let c = plan_config(&Display { width: 1920, height: 1080, refresh: 60 }, 3, &s);
            // (of the 12 default solids, the CPU's and the GPU's go)
            assert_eq!(c.bindings.len(), MAX_SOLIDS - 2);
            assert_eq!(c.resolve_slots().unwrap().len(), MAX_SOLIDS - 2);
        }
        // all off (by hand) is as none
        let none = ScrSettings::from_lookup(|k| k.starts_with("use_").then(|| "off".into()));
        assert!(none.metrics_off.is_empty());
        let families: Vec<MetricKind> = MetricKind::ALL.into_iter().filter(|k| k.family() == *k).collect();
        assert_eq!(METRIC_SWITCHES.map(|m| m.1).to_vec(), families);
    }

    #[test]
    fn without_a_sound_source_nothing_follows_sound() {
        let d = Display { width: 1920, height: 1080, refresh: 60 };
        let mut s = ScrSettings { random: false, color_by: ColorBy::Sound, dyn_react: true, dyn_lights: 2, ..ScrSettings::default() };
        assert!(s.halo_shows());
        let c = plan_config(&d, 1, &s);
        assert!(c.dyn_react && c.color_by == ColorBy::Sound);
        s.sound_source = SoundSource::Off;
        assert!(!s.halo_shows());
        let c = plan_config(&d, 1, &s);
        assert!(!c.dyn_react && c.color_by == ColorBy::Load);
        for junk in ["", "loud", "input:"] {
            assert_eq!(ScrSettings::from_lookup(|k| (k == SOUND_SOURCE_KEY).then(|| junk.into())).sound_source, SoundSource::Output);
        }
        assert_eq!(ScrSettings::from_lookup(|k| (k == "sound_gain").then(|| "3".into())).sound_gain, 1);
        // with nothing to hear, a solid driven by sound alone gives way
        s.solids = vec![Binding::parse("auto|sound|sound-bass:left").unwrap(), Binding::parse("auto|cpu").unwrap()];
        let c = plan_config(&d, 1, &s);
        assert!(!c.bindings.is_empty() && c.bindings.iter().all(|b| !b.contains("sound")), "{:?}", c.bindings);
    }

    #[test]
    fn sound_tuning_settings() {
        let d = ScrSettings::default();
        let t = d.sound_tuning();
        assert_eq!((t.gain, t.gate, t.parts), (1.0, 0.0, [1.0; 3]));
        assert_eq!(d.channel_gains(), [1.0; MAX_CHANNELS]);
        let pairs: Vec<(&str, String)> = [
            ("sound_channel", "Right"),
            ("sound_response", "500"),
            ("sound_gate", "50"),
            ("sound_bass", "200"),
            ("sound_treble", "0"),
            ("sound_left", "25"),
            ("sound_other", "400"),
            ("sound_mid", "33"),
        ]
        .into_iter()
        .map(|(k, v)| (k, v.to_string()))
        .collect();
        let s = ScrSettings::from_lookup(|k| pairs.iter().find(|p| p.0 == k).map(|p| p.1.clone()));
        assert_eq!(s.sound_channel, SoundChannel::Ch(1));
        assert_eq!(s.sound_response_tau(), 0.5);
        let t = s.sound_tuning();
        assert!((t.gate - 10f32.powf(-2.5)).abs() < 1e-6);
        // 33% is not offered: the default
        assert_eq!(t.parts, [2.0, 1.0, 0.0]);
        let g = s.channel_gains();
        assert_eq!((g[0], g[1], g[2], g[7]), (0.25, 1.0, 4.0, 4.0));
        // written back as read
        let back = ScrSettings::from_lookup(|k| s.look_pairs().into_iter().find(|p| p.0 == k).map(|p| p.1));
        assert!(back == s);
    }

    #[test]
    fn dynamic_mode_changes_one_setting_at_a_time() {
        let d = Display { width: 1920, height: 1080, refresh: 60 };
        let mut seen = std::collections::BTreeSet::new();
        for (seed, random) in [(1u64, false), (2, true), (3, true)] {
            let mut s = ScrSettings { random, dynamic: true, dyn_lights: 3, bg_pattern: Pattern::Quasicrystal, ..ScrSettings::default() };
            let mut c = plan_config(&d, seed, &s);
            let mut dy = Dynamic::new(seed);
            for k in 0..600 {
                let gap = dy.gap().as_secs_f32();
                assert!((DYNAMIC_SECS.0..=DYNAMIC_SECS.1).contains(&gap), "{gap}");
                let (was_c, was_s) = (c.clone(), s.clone());
                let had_floor = c.bg_lum > 0.0;
                let (key, v) = dy.change(&mut c, &mut s).expect("there is always something");
                seen.insert(key);
                // exactly one setting, to another value
                let (a, b) = (was_c.to_toml(), c.to_toml());
                let lines = a.lines().zip(b.lines()).filter(|(x, y)| x != y).count() + usize::from(was_s != s);
                assert_eq!(a.lines().count(), b.lines().count(), "{key}={v}");
                assert_eq!(lines, 1, "{k}: {key}={v}");
                // one that can be run
                let mut clean = c.clone();
                clean.sanitize();
                assert_eq!(clean, c, "{key}={v}");
                assert!(c.color_map().is_ok() && c.resolve_slots().is_ok(), "{key}={v}");
                assert_eq!(c.bg_lum > 0.0, had_floor, "the floor stays");
                if k % 60 == 0 {
                    build_scene(&c, &c.resolve_slots().unwrap());
                }
            }
        }
        assert_eq!(seen.len(), DYNAMIC_KEYS.len(), "all of them, in time: {seen:?}");
        // what doesn't show is left alone: no sound, tags, lights or floor
        let mut s = ScrSettings { random: false, sound: false, tags: false, bg_lum: 0, ..ScrSettings::default() };
        let mut c = plan_config(&d, 5, &s);
        let mut dy = Dynamic::new(9);
        for _ in 0..300 {
            let (key, v) = dy.change(&mut c, &mut s).unwrap();
            assert!(["layout", "camera", "color", "color_by", "wireframe"].contains(&key), "{key}");
            assert!((key, v.as_str()) != ("color_by", "sound"));
        }
        // the same seed, the same changes; every key is a setting of the dialog
        let mut two = [Dynamic::new(4), Dynamic::new(4)].map(|mut d| (d.gap(), d.change(&mut c.clone(), &mut s.clone())));
        two[0].0 = two[1].0;
        assert_eq!(two[0], two[1]);
        for k in DYNAMIC_KEYS {
            assert!(choices().iter().any(|x| x.key == k), "{k}");
        }
        assert!(is_flag("dynamic") && choices().iter().any(|x| x.key == "dynamic" && !x.appearance && !x.look && x.panel.is_none()));
    }

    #[test]
    fn previews_are_started_with_arguments_and_edited_over_input() {
        let s = ScrSettings {
            random: false,
            layout: Layout::Solar,
            color: "off".into(),
            ramp: " .\"= #%@".into(),
            custom_ramp: true,
            solids: ["cube|disk-dev:C:\\|cpu", "auto|nic:Wi-Fi 2|ram"].iter().map(|b| Binding::parse(b).unwrap()).collect(),
            tuning: vec![("orbit_period", 45.0)],
            ..ScrSettings::default()
        };
        let mut args = vec!["full".to_string(), "--live".into()];
        args.extend(launch_args(&s));
        let l = parse_launch(&args).unwrap();
        assert_eq!((l.full, l.live), (true, true));
        assert_eq!(l.settings, Some(s.clone()));
        assert!(args.iter().map(|a| a.len() + 3).sum::<usize>() < 4000, "far within Windows' 32767");
        // a few solids, some of them where the defaults have them
        for n in 1..=5 {
            let mut solids = default_solids()[..n].to_vec();
            solids.rotate_left(n / 2);
            let s = ScrSettings { solids, ..ScrSettings::default() };
            assert_eq!(parse_launch(&launch_args(&s)).unwrap().settings.unwrap_or_default(), s, "{n}");
        }
        // nothing given: the saved settings; all at their defaults: no arguments
        assert_eq!(parse_launch(&[]).unwrap(), Launch::default());
        assert!(launch_args(&ScrSettings::default()).is_empty());
        let a = |v: &[&str]| parse_launch(&v.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&["/full"]).unwrap(), Launch { full: true, ..Launch::default() });
        assert_eq!(a(&["--set", "layout=line", "--set", "layout=stack"]).unwrap().settings.unwrap().layout, Layout::Stack);
        for bad in [&["--set"][..], &["--set", "layout"], &["--set", "nonsense=1"], &["--frobnicate"]] {
            assert!(a(bad).is_err(), "{bad:?}");
        }

        // over input: every edit, in order, whole ones only
        let other = ScrSettings { layout: Layout::Line, ..s.clone() };
        let text = format!("{}\n\r\n{}\n\n{}", preview_text(&s), preview_text(&other), preview_text(&s));
        let mut got = Vec::new();
        read_edits(text.as_bytes(), |e| got.push(e));
        assert_eq!(got, [s.clone(), other], "the last was cut short");
        // junk, or without end: defaults, or given up on
        let mut n = 0;
        read_edits(&b"\xff\xfe=\x00\nlayout\n\n"[..], |e| {
            n += 1;
            assert_eq!(e, ScrSettings::default());
        });
        assert_eq!(n, 1);
        read_edits(std::io::BufReader::new(std::io::repeat(b'x')), |_| panic!("no end"));
        read_edits("a=b\n".repeat(100_000).as_bytes(), |_| panic!("too long"));
    }

    const WQHD: Display = Display { width: 2560, height: 1440, refresh: 144 };

    #[test]
    fn a_chosen_look_keeps_the_floor_as_the_dialog_shows_it() {
        let d = Config::default();
        let chosen = ScrSettings { random: false, tuning: vec![("bg_scroll_x", 0.25)], ..ScrSettings::default() };
        let mut rolled = false;
        for seed in 0..40 {
            // Random start off: auto Background sliders at the default the
            // dialog shows, the floor still (no random scroll, sway or turn)
            let c = plan_config(&WQHD, seed, &chosen);
            assert_eq!((c.bg_scroll, c.bg_sway, c.bg_rotate), ([0.25, 0.0], 0.0, Spin::Off), "seed {seed}");
            assert_eq!((c.bg_dot_size, c.bg_dot_spacing, c.bg_scale), (d.bg_dot_size, d.bg_dot_spacing, d.bg_scale));
            // Floor turn as chosen
            let turning = plan_config(&WQHD, seed, &ScrSettings { bg_rotate: Spin::Cw, ..chosen.clone() });
            assert_eq!(turning.bg_rotate, Spin::Cw);
            // Random start on: still rolled
            let r = plan_config(&WQHD, seed, &ScrSettings { random: true, ..chosen.clone() });
            assert_eq!(r.bg_scroll[0], 0.25, "set sliders apply to a random look too");
            rolled |= r.bg_sway > 0.0 || r.bg_rotate != Spin::Off;
        }
        assert!(rolled, "a random look still moves its floor sometimes");
    }

    #[test]
    fn random_configs_are_valid_and_cheap() {
        let mut seen_layouts = std::collections::HashSet::new();
        for seed in 0..200 {
            let c = randomize(&mut fastrand::Rng::with_seed(seed), &WQHD);
            let slots = c.resolve_slots().unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            assert!((5..=7).contains(&slots.len()));
            assert_eq!((c.spp, c.bounces, c.adaptive_quality), (1, 1, true), "cheap settings");
            assert!(!c.legend, "no corner legend");
            assert_eq!(c.fps_max, 144.0);
            c.color_map().unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            let kinds: std::collections::HashSet<_> = slots.iter().map(|s| s.solid).collect();
            assert_eq!(kinds.len(), slots.len(), "distinct solids");
            // round-trips through the TOML the launcher writes
            assert_eq!(Config::from_toml(&c.to_toml()).unwrap(), c);
            seen_layouts.insert(format!("{:?}{:?}", c.layout, c.camera));
        }
        assert!(seen_layouts.len() >= 5, "varied: {seen_layouts:?}");
        // same seed, same result
        let a = randomize(&mut fastrand::Rng::with_seed(9), &WQHD);
        assert_eq!(a, randomize(&mut fastrand::Rng::with_seed(9), &WQHD));
    }

    #[test]
    fn fps_follows_refresh_rate() {
        assert_eq!(fps_for(&Display { refresh: 60, ..WQHD }), 60.0);
        assert_eq!(fps_for(&Display { refresh: 165, ..WQHD }), 165.0);
        assert_eq!(fps_for(&Display { refresh: 1, ..WQHD }), 60.0, "unknown");
        assert_eq!(fps_for(&Display { refresh: 24, ..WQHD }), 30.0);
        assert_eq!(fps_for(&Display { refresh: 500, ..WQHD }), 240.0);
    }

    #[test]
    fn font_keeps_render_within_budget() {
        let spc = 2e-7; // 0.2 µs per cell
        let (px, cols, rows) = font_height(&WQHD, 144.0, spc, RENDER_BUDGET);
        assert!((FONT_MIN..=FONT_MAX).contains(&px));
        let load = (cols * rows) as f32 * spc * 144.0;
        assert!(load <= RENDER_BUDGET * 1.1, "{px}px {cols}x{rows}: {load}");
        // slower machine or faster display ⇒ bigger font, fewer cells
        let (px_slow, ..) = font_height(&WQHD, 144.0, spc * 4.0, RENDER_BUDGET);
        let (px_60, ..) = font_height(&Display { refresh: 60, ..WQHD }, 60.0, spc, RENDER_BUDGET);
        assert!(px_slow > px && px_60 < px);
        // never smaller than the minimum, never larger than the maximum
        assert_eq!(font_height(&WQHD, 60.0, 1e-12, RENDER_BUDGET).0, FONT_MIN);
        assert_eq!(font_height(&WQHD, 240.0, 1e-3, RENDER_BUDGET).0, FONT_MAX);
    }

    #[test]
    fn double_density_halves_the_font() {
        let (px, cols, rows) = font_height(&WQHD, 144.0, 2e-7, RENDER_BUDGET);
        let (px1, cols1, rows1) = apply_density(&WQHD, px, 1);
        assert_eq!((px1, cols1, rows1), (px, cols, rows), "density 1 is unchanged");
        let (px2, cols2, rows2) = apply_density(&WQHD, 20, 2);
        assert_eq!(px2, 10);
        assert_eq!((cols2, rows2), (465, 144));
        assert_eq!(apply_density(&WQHD, FONT_MIN, 2).0, 4);
        assert_eq!(apply_density(&WQHD, 18, 6).0, 3, "Boiler mode: a sixth of the height");
        assert_eq!(apply_density(&WQHD, 5, 6).0, FONT_FLOOR, "never below the floor");
        // the plan uses it: density 2 ⇒ half the font (or the floor) of the
        // budget size from the plan's own speed test (two separate speed
        // tests can differ, so compare against the same measurement)
        let two = plan(&WQHD, 5, &ScrSettings::default()).unwrap();
        let (budget_px, ..) = font_height(&WQHD, two.config.fps_max, two.sec_per_cell, two.budget);
        let one = apply_density(&WQHD, budget_px, 1);
        assert_eq!(two.font_px, ((budget_px as f32 / 2.0).round() as i16).max(FONT_FLOOR));
        assert!(two.font_px == FONT_FLOOR || (two.est_grid.0 > one.1 && two.est_grid.1 > one.2));
    }

    #[test]
    fn luminosity_levels_pick_the_ramp() {
        let ramp32 = crate::ascii::Ramp::new(crate::ascii::RAMP_32);
        assert_eq!(ramp32.len(), 32);
        let distinct: std::collections::HashSet<char> = crate::ascii::RAMP_32.chars().collect();
        assert_eq!(distinct.len(), 32, "32 different glyphs");
        assert!(crate::ascii::RAMP_32.starts_with(' '), "darkest is blank");
        for random in [true, false] {
            for (l, n) in [(Levels::L8, 8), (Levels::L16, 16), (Levels::L32, 32)] {
                let p = plan(&WQHD, 2, &ScrSettings { levels: l, random, ..ScrSettings::default() }).unwrap();
                assert_eq!(crate::ascii::Ramp::new(&p.config.ramp).len(), n, "{l:?}");
            }
        }
        // the 8-level ramp: distinct glyphs, the classic ramp's order, blank to @
        let r8: Vec<char> = crate::ascii::RAMP_8.chars().collect();
        assert_eq!(r8.iter().collect::<std::collections::HashSet<_>>().len(), 8);
        let pos: Vec<usize> = r8.iter().map(|c| crate::ascii::CLASSIC_RAMP.chars().position(|d| d == *c).unwrap()).collect();
        assert!(pos.windows(2).all(|p| p[0] < p[1]) && pos[0] == 0 && pos[7] == 9, "{pos:?}");
        // no random choice any more: the default is 16 levels, every run
        for seed in 0..20 {
            let p = plan(&WQHD, seed, &ScrSettings::default()).unwrap();
            assert_eq!(p.config.ramp, crate::ascii::DEFAULT_RAMP, "seed {seed}");
        }
        // older INI values: `auto` falls back to the default, `10` becomes 8
        let s = ScrSettings::from_lookup(|k| (k == "levels").then(|| "auto".to_string()));
        assert_eq!(s.levels, Levels::L16);
        let s = ScrSettings::from_lookup(|k| (k == "levels").then(|| "10".to_string()));
        assert_eq!(s.levels, Levels::L8);
        // tag text: auto is one line from 10 px, then block letters growing
        // as the text gets finer; the manual sizes are as chosen
        let auto: Vec<u8> = [12, 10, 9, 5, 4, 3, 2].iter().map(|&px| TagText::Auto.scale(px)).collect();
        assert_eq!(auto, [0, 0, 1, 1, 2, 2, 3]);
        assert_eq!((TagText::Blocks(1).scale(20), TagText::Blocks(4).scale(20), TagText::Line.scale(2)), (1, 4, 0));
        for (v, t) in [("blocks", TagText::Blocks(1)), ("blocks3", TagText::Blocks(3)), ("line", TagText::Line)] {
            let s = ScrSettings::from_lookup(|k| (k == "tag_text").then(|| v.to_string()));
            assert_eq!(s.tag_text, t);
            assert_eq!(t.id(), v, "round trip");
        }
        // tag positions: older settings with fixed tag length on meant beside
        use crate::overlay::TagPlace;
        let pos = |pairs: &[(&str, &str)]| ScrSettings::from_lookup(lookup(pairs)).tag_place;
        assert_eq!(pos(&[]), TagPlace::Circle);
        assert_eq!(pos(&[("tag_fixed", "on")]), TagPlace::Beside);
        assert_eq!(pos(&[("tag_fixed", "on"), ("tag_place", "below")]), TagPlace::Below);
        assert_eq!(pos(&[("tag_place", "corner")]), TagPlace::Corner);
        // manual rendering resolution: 60 rows per step, whatever the budget
        let d = Display { width: 2560, height: 1440, refresh: 60 };
        assert_eq!(manual_font(&d, 1).0, 24);
        assert_eq!(manual_font(&d, 2).0, 12);
        assert_eq!(manual_font(&d, 6).0, 4);
        assert!(text_size_changed(&ScrSettings::default(), &ScrSettings { density_manual: true, ..ScrSettings::default() }));
        assert_eq!(ScrSettings::default().tag_text, TagText::Auto);
        // the dialog offers 8, 16 and 32 only
        let lv = choices().into_iter().find(|c| c.key == "levels").unwrap();
        let ids: Vec<&str> = lv.options.iter().map(|o| o.0.as_str()).collect();
        assert_eq!(ids, ["8", "16", "32"]);
    }

    #[test]
    fn plan_measures_and_records() {
        let p = plan(&WQHD, 3, &ScrSettings::default()).unwrap();
        assert!(p.sec_per_cell > 0.0 && p.sec_per_cell < 1e-3);
        let t = p.to_toml(&WQHD, 3);
        assert!(t.starts_with("# platomon screensaver run (seed 3)"));
        assert_eq!(Config::from_toml(&t).unwrap(), p.config, "header is only comments");
    }

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: std::collections::HashMap<String, String> =
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k| m.get(k).cloned()
    }

    #[test]
    fn settings_roundtrip_and_defaults() {
        let d = ScrSettings::default();
        assert_eq!(ScrSettings::from_lookup(|_| None), d, "missing file = defaults");
        assert_eq!((d.random, d.shift, d.budget_pct, d.fps_cap), (true, true, 15, None));
        let s = ScrSettings {
            random: false,
            layout: Layout::Sphere,
            camera: CameraMode::Focus,
            color: "viridis".into(),
            color_by: ColorBy::Spin,
            bg_color: "ice".into(),
            custom_gradient: vec![0x102030, 0xffeedd, 0x00ff80],
            bg_pattern: Pattern::Hex,
            bg_lum: 0,
            bg_waves: 5,
            bg_wave_speed: 0.0,
            bg_invert_half: true,
            bg_fractal: FractalKind::BurningShip,
            bg_zoom: true,
            bg_sound: FloorSound::Beat,
            bg_rotate: Spin::Ccw,
            wireframe: true,
            stats: false,
            fps_invert: true,
            solids: vec![
                Binding::parse("cube|delta:cpu|ram|nic:Ethernet 2|off").unwrap(),
                Binding::parse("auto|off|off|off|delta:disk-dev:C:\\").unwrap(),
            ],
            delta_period: 45,
            split_cpu: true,
            fps_cap: Some(60),
            budget_pct: 25,
            overdrive: true,
            density: 1,
            levels: Levels::L32,
            density_manual: true,
            custom_ramp: true,
            // a leading space and a quote inside: both must survive
            ramp: " .:\"=x@".into(),
            colors: 64,
            metrics_off: vec![MetricKind::Gpu, MetricKind::DiskTemp],
            sound_source: SoundSource::InputDevice("{0.0.1.00000000}.{AB-cd}".into()),
            sound_gain: 4,
            sound_channel: SoundChannel::Ch(3),
            sound_response: 60,
            sound_gate: 40,
            sound_bass: 400,
            sound_mid: 0,
            sound_treble: 50,
            sound_left: 25,
            sound_right: 200,
            sound_other: 0,
            sound: false,
            halo_swing: 60,
            tuning: vec![("orbit_period", 45.0), ("max_spin", 2.5)],
            halo_bands: false,
            dynamic: true,
            halo_color: crate::color::HaloColor::Size,
            ordering: Ordering::Complex,
            orbit_center: OrbitCenter::Spin,
            bounce_mode: BounceMode::Both,
            adaptive: false,
            space_heater: true,
            space_heater_pixels: true,
            auto_distance: true,
            far_ground: true,
            floor_clearance: false,
            dyn_lights: 7,
            dyn_motion: LightMotion::Pogo,
            solar_sun: true,
            dyn_palette: "match".into(),
            dyn_style: LightStyle::Gradient,
            dyn_intensity: 9,
            dyn_react: true,
            tag_fixed: true,
            tags: false,
            tag_color: crate::color::TagColor::Theme,
            tag_text: TagText::Blocks(3),
            tag_place: crate::overlay::TagPlace::Trailing,
            tag_font_random: true,
            shift: false,
            shift_min_frames: 10,
            shift_max_frames: 20,
            shift_radius: 3,
        };
        let pairs = s.to_pairs();
        let back = ScrSettings::from_lookup(|k| pairs.iter().find(|(pk, _)| *pk == k).map(|(_, v)| v.clone()));
        assert_eq!(back, s);
        // the custom ramp: through the preview/log text (values trimmed), as
        // the INI reader hands it back (quotes already dropped), and junk
        assert_eq!(preview_settings(&preview_text(&s)).ramp, s.ramp);
        let unquoted = ScrSettings::from_lookup(lookup(&[("ramp", " .oO@")]));
        assert_eq!(unquoted.ramp, " .oO@");
        for junk in ["x", "\"\"", "a\tb"] {
            assert_eq!(ScrSettings::from_lookup(lookup(&[("ramp", junk)])).ramp, d.ramp, "{junk:?}");
        }
        let display = Display { width: 1920, height: 1080, refresh: 60 };
        assert_eq!(plan_config(&display, 1, &s).ramp, s.ramp, "on: the custom ramp is drawn");
        let off = ScrSettings { custom_ramp: false, ..s.clone() };
        assert_eq!(plan_config(&display, 1, &off).ramp, crate::ascii::RAMP_32, "off: the levels' ramp");
        // junk falls back per key (old per-setting "random" values included);
        // max < min is raised to min
        let j = ScrSettings::from_lookup(lookup(&[
            ("layout", "random"),
            ("color", "plaid"),
            ("bg_lum", "11"),
            ("fps_cap", "5"),
            ("budget", "0"),
            ("shift_min_frames", "500"),
            ("shift_max_frames", "100"),
            ("wireframe", "ON"),
            ("random", "off"),
        ]));
        assert_eq!((j.layout, j.color.as_str(), j.bg_lum, j.fps_cap, j.budget_pct), (d.layout, "inferno", 2, None, 15));
        assert_eq!((j.shift_min_frames, j.shift_max_frames, j.wireframe, j.random), (500, 500, true, false));
    }

    #[test]
    fn custom_gradient_round_trips_and_colours_the_run() {
        assert_eq!(parse_gradient("#0b1d3a:2f6db5, #FFF"), Some(vec![0x0b1d3a, 0x2f6db5, 0xffffff]));
        assert_eq!(parse_gradient("\"#000:#fff\""), Some(vec![0, 0xffffff]), "quotes dropped");
        for junk in ["#000", "", "#12345:#000", "#000:#111:#222:#333:#444:#555:#666:#777:#888"] {
            assert_eq!(parse_gradient(junk), None, "{junk:?}");
        }
        assert_eq!(gradient_text(&[0x0b1d3a, 0xff]), "#0b1d3a:#0000ff");
        let s = ScrSettings { random: false, color: CUSTOM.into(), bg_color: CUSTOM.into(), custom_gradient: vec![0x101010, 0xff8800], ..ScrSettings::default() };
        let pairs = s.to_pairs();
        let back = ScrSettings::from_lookup(|k| pairs.iter().find(|(pk, _)| *pk == k).map(|(_, v)| v.clone()));
        assert_eq!((back.color.as_str(), back.bg_color.as_str(), &back.custom_gradient), (CUSTOM, CUSTOM, &s.custom_gradient));
        let c = plan_config(&WQHD, 3, &s);
        assert_eq!((c.color.as_str(), c.bg_color.as_str()), ("#101010:#ff8800", "#101010:#ff8800"));
        assert!(c.color_map().unwrap().is_some(), "the renderer takes it");
        // a junk stored gradient falls back to the default one
        assert_eq!(ScrSettings::from_lookup(lookup(&[(CUSTOM_GRADIENT_KEY, "nope")])).custom_gradient, CUSTOM_GRADIENT_DEFAULT);
    }

    #[test]
    fn generated_gradients_run_dark_to_light_and_keep_the_hue() {
        let lum = |c: u32| rgb_to_hsl(c).2;
        let mut rng = fastrand::Rng::with_seed(9);
        for how in Harmony::ALL {
            for n in [2, 5, 8] {
                let g = generate_gradient(how, 0x2f6db5, n, &mut rng);
                assert_eq!(g.len(), n);
                assert!(g.windows(2).all(|w| lum(w[0]) < lum(w[1]) + 0.02), "{how:?} {n}: {:x?}", g);
            }
        }
        let base = rgb_to_hsl(0x2f6db5).0;
        for c in generate_gradient(Harmony::Shades, 0x2f6db5, 6, &mut rng).iter().skip(1).take(4) {
            assert!((rgb_to_hsl(*c).0 - base).abs() < 0.02, "shades keep the hue: {c:06x}");
        }
        for c in [0x000000u32, 0xffffff, 0xff0000, 0x00ff80, 0x2f6db5, 0x7f7f7f] {
            let (h, s, l) = rgb_to_hsl(c);
            let back = hsl_to_rgb(h, s, l);
            for sh in [16, 8, 0] {
                assert!((((c >> sh) & 0xff) as i32 - ((back >> sh) & 0xff) as i32).abs() <= 1, "{c:06x} -> {back:06x}");
            }
        }
        assert_eq!(parse_hex_color("#f80"), Some(0xff8800));
    }

    #[test]
    fn solids_migrate_from_extra_metrics_and_apply_every_run() {
        let keys = |s: &ScrSettings| s.solids.iter().map(|b| b.primary().unwrap().key()).collect::<Vec<_>>();
        // settings from before the Metrics dialog
        assert_eq!(keys(&ScrSettings::from_lookup(lookup(&[("extras", "both")]))), ["cpu", "ram", "disk", "net", "gpu", "nic", "disk-dev"]);
        assert_eq!(keys(&ScrSettings::from_lookup(lookup(&[("extras", "disk")]))), ["cpu", "ram", "disk", "net", "gpu", "disk-dev"]);
        assert_eq!(ScrSettings::from_lookup(lookup(&[("extras", "none")])).solids, classic_solids());
        // solid keys win over it; gaps and junk rows are skipped
        let s = ScrSettings::from_lookup(lookup(&[("extras", "both"), ("solid2", "auto|gpu"), ("solid5", "auto|blob"), ("solid7", "cube|ram")]));
        assert_eq!(keys(&s), ["gpu", "ram"]);
        assert_eq!(ScrSettings::from_lookup(lookup(&[("delta_period", "0")])).delta_period, 10);
        // random look or not, the solids are the dialog's
        for random in [true, false] {
            let s = ScrSettings { random, delta_period: 30, ..s.clone() };
            for seed in 0..4 {
                let c = plan_config(&WQHD, seed, &s);
                let slots = c.resolve_slots().unwrap();
                assert_eq!(slots.len(), 2);
                assert_eq!(slots[1].solid, SolidKind::Cube);
                assert_ne!(slots[0].solid, SolidKind::Cube, "auto takes a free shape");
                assert_eq!(c.delta_period, 30.0);
            }
        }
    }

    #[test]
    fn every_dialog_choice_parses() {
        let keys: Vec<&str> = ScrSettings::default().to_pairs().iter().map(|(k, _)| *k).collect();
        let looks: Vec<&str> = choices().iter().filter(|c| c.look).map(|c| c.key).collect();
        assert_eq!(
            looks,
            ["layout", "camera", "color", "color_by", "bg_color", "bg_pattern", "bg_lum", "bg_waves", "bg_fractal", "bg_zoom", "bg_wave_speed", "bg_invert_half", "bg_rotate", "wireframe", "stats", "fps_invert"]
        );
        for c in choices() {
            assert!(keys.contains(&c.key), "{} is a settings key", c.key);
            // (old INI files used "random" per setting; the ordering's and the
            // light movement's random are their own, newer choices)
            assert!(["ordering", "dyn_motion"].contains(&c.key) || c.options.iter().all(|(v, _)| v != "random"), "{}: no per-setting random", c.key);
            for (v, _) in &c.options {
                let s = ScrSettings::from_lookup(lookup(&[(c.key, v)]));
                let written = s.to_pairs().into_iter().find(|(k, _)| *k == c.key).unwrap().1;
                assert_eq!(&written, v, "{}={v} survives a round trip", c.key);
            }
        }
        // the default of each choice is one of its options
        for (k, v) in ScrSettings::default().to_pairs() {
            if let Some(c) = choices().into_iter().find(|c| c.key == k) {
                assert!(c.options.iter().any(|(o, _)| *o == v), "default {k}={v} listed");
            }
        }
    }

    #[test]
    fn tuning_applies_every_run_and_snaps_to_its_steps() {
        for random in [true, false] {
            let s = ScrSettings { random, tuning: vec![("orbit_period", 45.0), ("bg_scale", 2.0), ("exposure", 1.3)], ..ScrSettings::default() };
            for seed in 0..5 {
                let c = plan(&WQHD, seed, &s).unwrap().config;
                assert_eq!((c.orbit_period, c.bg_scale, c.exposure), (45.0, 2.0, 1.3), "random {random} seed {seed}");
            }
        }
        // out of range or off-step values from the INI snap to the slider
        let s = ScrSettings::from_lookup(lookup(&[("tune_orbit_period", "47"), ("tune_max_spin", "99"), ("tune_bg_sway", "x")]));
        assert_eq!(s.tuning, vec![("orbit_period", 45.0), ("max_spin", 8.0)]);
        // the Renderer drop-down, and the two switches it replaced
        for (pairs, want) in [
            (&[("renderer", "pixels")][..], ("pixels", true, true)),
            (&[("renderer", "gpu")][..], ("gpu", true, false)),
            (&[("renderer", "cpu"), ("space_heater", "on")][..], ("cpu", false, false)),
            (&[("space_heater", "on"), ("space_heater_pixels", "on")][..], ("pixels", true, true)),
            (&[("space_heater", "on")][..], ("gpu", true, false)),
            (&[][..], ("cpu", false, false)),
        ] {
            let s = ScrSettings::from_lookup(lookup(pairs));
            assert_eq!((s.renderer_id(), s.space_heater, s.space_heater_pixels), want, "{pairs:?}");
            assert!(s.to_pairs().iter().any(|(k, v)| *k == "renderer" && v == want.0), "saved as renderer=");
            let mut c = Config::default();
            plan_config(&WQHD, 1, &s).clone_into(&mut c);
            assert_eq!((c.gpu, c.gpu_pixels), (want.1, want.2));
        }
        assert!(choices().iter().any(|c| c.key == "renderer" && c.panel == Some(Panel::Rendering) && c.options.len() == 3));
        // Floor scroll Z from before the floor was the x, y plane reads as
        // Floor scroll Y, negated (same motion); a saved Y wins; saving clears Z
        let old = ScrSettings::from_lookup(lookup(&[("tune_bg_scroll_z", "0.3")]));
        assert_eq!(old.tuning, vec![("bg_scroll_y", -0.3)]);
        let both = ScrSettings::from_lookup(lookup(&[("tune_bg_scroll_z", "0.3"), ("tune_bg_scroll_y", "0.5")]));
        assert_eq!(both.tuning, vec![("bg_scroll_y", 0.5)]);
        assert!(old.to_pairs().iter().any(|(k, v)| *k == "tune_bg_scroll_z" && v.is_empty()));
        assert!(old.to_pairs().iter().any(|(k, v)| *k == "tune_bg_scroll_y" && v == "-0.30"), "{:?}", old.to_pairs().iter().find(|p| p.0 == "tune_bg_scroll_y"));
        for t in TUNABLES {
            assert_eq!(t.value_at(0), t.min, "{}", t.key);
            assert!((t.value_at(t.steps()) - t.max).abs() < 1e-4, "{}", t.key);
            let d = get_tunable(&Config::default(), t.key);
            assert!(d.is_finite() && (t.min..=t.max).contains(&d), "{}: default {d} inside the slider", t.key);
            let mut c = Config::default();
            set_tunable(&mut c, t.key, t.max);
            assert_eq!(get_tunable(&c, t.key), t.max, "{}", t.key);
        }
        // the old on/off halo key still reads: on = 30%, off = 10%
        assert_eq!(ScrSettings::from_lookup(lookup(&[("halo_wide", "on")])).halo_swing, 30);
        assert_eq!(ScrSettings::from_lookup(lookup(&[("halo_wide", "off")])).halo_swing, 10);
        assert_eq!(ScrSettings::from_lookup(lookup(&[("halo_swing", "60"), ("halo_wide", "off")])).halo_swing, 60);
    }

    #[test]
    fn master_toggle_decides_between_random_and_chosen_look() {
        let chosen = ScrSettings {
            random: false,
            layout: Layout::Rings,
            camera: CameraMode::Static,
            color: "off".into(),
            wireframe: false,
            solids: solids_from_extras(Some("disk")),
            bg_lum: 0,
            fps_cap: Some(60),
            budget_pct: 10,
            ..ScrSettings::default()
        };
        for seed in 0..3 {
            let p = plan(&WQHD, seed, &chosen).unwrap();
            let c = &p.config;
            assert_eq!((c.layout, c.camera, c.color.as_str(), c.wireframe), (Layout::Rings, CameraMode::Static, "off", false));
            assert_eq!((c.bg_pattern, c.show_stats, c.fps_invert), (Pattern::Checker, false, false));
            let slots = c.resolve_slots().unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            let keys: Vec<String> = slots.iter().map(|s| s.metric.key()).collect();
            assert_eq!(keys, ["cpu", "ram", "disk", "net", "gpu", "disk-dev"]);
            assert_eq!((c.bg_lum, c.fps_max, p.budget), (0.0, 60.0, 0.1));
        }
        // master toggle on: the look fields are ignored (the solids are
        // not), cap and budget still apply
        let random = ScrSettings { random: true, ..chosen.clone() };
        let mut looks = std::collections::HashSet::new();
        for seed in 0..40 {
            let mut c = randomize(&mut fastrand::Rng::with_seed(seed), &WQHD);
            let before = c.clone();
            random.apply(&mut c);
            assert_eq!(c, Config { bindings: c.bindings.clone(), delta_period: c.delta_period, ..before }, "random look untouched");
            assert_eq!(c.bindings.len(), 6);
            looks.insert(format!("{:?}{:?}{}", c.layout, c.camera, c.color));
        }
        assert!(looks.len() > 10, "varied looks: {}", looks.len());
        let p = plan(&WQHD, 1, &random).unwrap();
        assert_eq!((p.config.fps_max, p.budget), (60.0, 0.1));
    }

    #[test]
    fn pixel_shift_moves_one_pixel_within_range_at_random_intervals() {
        let mut p = PixelShift::new(7, 2, 5, 9);
        let mut last = p.offset();
        let mut since = 0;
        let mut gaps = std::collections::HashSet::new();
        for _ in 0..5_000 {
            since += 1;
            if p.tick() {
                let o = p.offset();
                assert_eq!(((o.0 - last.0).abs(), (o.1 - last.1).abs()), (1, 1), "1x1 px step");
                assert!(o.0.abs() <= 2 && o.1.abs() <= 2, "within range: {o:?}");
                assert!((5..=9).contains(&since), "interval {since}");
                gaps.insert(since);
                last = o;
                since = 0;
            } else {
                assert_eq!(p.offset(), last);
            }
        }
        assert!(gaps.len() >= 4, "intervals vary: {gaps:?}");
        let mut one = PixelShift::new(1, 1, 1, 1);
        for _ in 0..50 {
            assert!(one.tick());
            assert!(one.offset().0.abs() <= 1 && one.offset().1.abs() <= 1);
        }
    }

    #[test]
    fn shift_range_goes_up_to_25_px() {
        // every range 1..=25 is offered and survives the INI round trip
        let c = choices().into_iter().find(|c| c.key == "shift_radius").unwrap();
        assert_eq!(c.options.len(), 25);
        assert_eq!(c.options.last().unwrap().1, "\u{b1}25 px");
        assert_eq!(ScrSettings::from_lookup(lookup(&[("shift_radius", "25")])).shift_radius, 25);
        assert_eq!(ScrSettings::from_lookup(lookup(&[("shift_radius", "26")])).shift_radius, 2, "beyond the max: default");
        // a 25 px range drifts that far and no further, 1 px per axis per step
        let mut p = PixelShift::new(3, 25, 1, 1);
        let (mut max_x, mut max_y) = (0, 0);
        let mut last = p.offset();
        for _ in 0..200_000 {
            assert!(p.tick());
            let o = p.offset();
            assert_eq!(((o.0 - last.0).abs(), (o.1 - last.1).abs()), (1, 1));
            assert!(o.0.abs() <= 25 && o.1.abs() <= 25, "{o:?}");
            (max_x, max_y) = (max_x.max(o.0.abs()), max_y.max(o.1.abs()));
            last = o;
        }
        assert_eq!((max_x, max_y), (25, 25), "reaches the edge of the range");
    }
}
