//! Configuration: defaults, TOML loading, sanitising and slot resolution.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::aspect::AspectMode;
use crate::clock::FpsCurve;
use crate::color::{self, ColorBy, ColorMap, Gradient, HaloColor};
use crate::scene::{Arrangement, BounceMode, BounceParams, SolarSizes, DISTANCE_SCALE_RANGE, Layout, OrbitCenter, OrbitParams, Ordering, SPACING_RANGE};
use crate::drive::{Binding, Curve, DELTA_PERIOD_RANGE, INPUTS, Input, MAX_SOLIDS, Trunc};
use crate::scene::lights::{INTENSITY_RANGE, LightMotion, LightStyle, MAX_DYN_LIGHTS};
use crate::scene::sdf::{CURVATURE_RANGE, TRUNCATION_RANGE};
use crate::metrics::{MetricKind, MetricSpec};
use crate::overlay::{LEGEND_SIZE_MAX, LEGEND_SIZE_MIN, LegendParams, LegendPos, TagPlace};
use crate::scene::camera::{CameraMode, OrbitDir};
use crate::scene::ground::{self, GroundParams, Pattern, PatternShape, Spin};
use crate::scene::{FloorSound, FractalKind};
use crate::scene::sdf::SolidKind;

/// Most solids shown at once.
pub const MAX_SLOTS: usize = 16;

/// Per-metric-kind weights for the activity score (applies to every instance).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Weights {
    pub cpu: f32,
    pub ram: f32,
    pub disk: f32,
    pub net: f32,
    pub gpu: f32,
    pub nic: f32,
    pub disk_dev: f32,
}

impl Default for Weights {
    fn default() -> Self {
        Self { cpu: 1.0, ram: 1.0, disk: 1.0, net: 1.0, gpu: 1.0, nic: 1.0, disk_dev: 1.0 }
    }
}

impl Weights {
    /// A temperature, clock or voltage weighs as its CPU, GPU or disk.
    pub fn get(&self, k: MetricKind) -> f32 {
        match k {
            MetricKind::DiskTemp => self.disk_dev,
            _ if k.is_sensor() => {
                if k.is_gpu() { self.gpu } else { self.cpu }
            }
            MetricKind::Cpu => self.cpu,
            MetricKind::Ram => self.ram,
            MetricKind::Disk => self.disk,
            MetricKind::Net => self.net,
            MetricKind::Gpu => self.gpu,
            MetricKind::Nic => self.nic,
            MetricKind::DiskDev => self.disk_dev,
            // (sensors: above)
            _ => self.cpu,
        }
    }
}

/// Most solids in all once the CPU is split into cores (the GPU renderer's
/// limit).
pub const MAX_SPLIT_SOLIDS: usize = 32;

/// The machine's logical cores (what the collector reports per core).
pub fn logical_cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// `slots` with each one using the whole CPU (`cpu`) turned into one per
/// core (`cpu:0`, `cpu:1`, ...), alike in everything else. With too many
/// cores for [`MAX_SPLIT_SOLIDS`], the first cores that fit (the other
/// solids stay).
pub fn split_cpu_slots(slots: Vec<SlotSpec>, cores: usize) -> Vec<SlotSpec> {
    let whole = MetricSpec::new(MetricKind::Cpu);
    let uses = |s: &SlotSpec| s.inputs.iter().any(|i| i.metric.as_ref() == Some(&whole));
    let split = slots.iter().filter(|s| uses(s)).count();
    if split == 0 || cores < 2 {
        return slots;
    }
    let room = MAX_SPLIT_SOLIDS.saturating_sub(slots.len() - split);
    let per = (room / split).clamp(1, cores);
    let mut out = Vec::new();
    for s in slots {
        if !uses(&s) {
            out.push(s);
            continue;
        }
        for c in 0..per {
            let core = MetricSpec { kind: MetricKind::Cpu, instance: Some(c.to_string()) };
            let inputs = s.inputs.clone().map(|mut i| {
                if i.metric.as_ref() == Some(&whole) {
                    i.metric = Some(core.clone());
                }
                i
            });
            let metric = if s.metric == whole { core.clone() } else { s.metric.clone() };
            out.push(SlotSpec { metric, inputs, ..s.clone() });
        }
    }
    out
}

/// Every tunable, with defaults.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    // --- what to show ---
    /// Metrics, one solid each: `cpu`, `ram`, `disk`, `net`, `gpu`, `nic[:NAME]`, `disk-dev[:NAME]`.
    pub show: Vec<String>,
    /// Per-solid inputs, one solid each, instead of `show`:
    /// `SHAPE|SIZE|SPIN|COLOUR|COMPLEXITY` (see [`crate::drive::Binding`]).
    pub bindings: Vec<String>,
    /// Delta inputs measure the change over this many seconds.
    pub delta_period: f32,
    /// Split the CPU into its cores: every solid the whole CPU drives
    /// becomes one per logical core.
    pub split_cpu: bool,
    /// Curvature of every solid that sets none of its own, -10 (dished
    /// faces, hyperboloid-like) to +10 (spherical); 0 = flat faces.
    pub curvature: f32,
    /// Truncation factor of every solid that sets none of its own, 0 (none)
    /// to 1 (every vertex cut to its edges' midpoints).
    pub truncation: f32,

    // --- frame rate ---
    pub fps_min: f32,
    pub fps_max: f32,
    pub fps_curve: FpsCurve,
    /// Maximum change of the target fps, in fps per second.
    pub fps_slew: f32,
    /// Invert the load → fps mapping: idle runs at `fps_max`, full load at `fps_min`.
    pub fps_invert: bool,

    // --- renderer ---
    pub spp: u32,
    pub bounces: u32,
    pub max_steps: u32,
    pub max_dist: f32,
    /// Drop spp / bounces when the frame budget is missed.
    pub adaptive_quality: bool,
    /// Space heater: render on the GPU (Vulkan) when the build has it and
    /// the scene is one the GPU covers; the CPU otherwise.
    pub gpu: bool,
    /// Space heater's discrete pixels: with the GPU, trace one ray per
    /// screen pixel and draw the picture as pixels, not characters
    /// (screensaver only).
    pub gpu_pixels: bool,

    // --- output ---
    pub ramp: String,
    /// Width / height of one terminal cell.
    pub char_aspect: f32,
    pub exposure: f32,
    pub show_stats: bool,
    /// `fill`, a preset (`vga`, `wxga`, `fhd`, `uwqhd`, ...) or `W:H`.
    pub aspect: String,
    pub aspect_mode: AspectMode,

    // --- overlays ---
    /// Legend of solid wireframes and their metrics (key `l`).
    pub legend: bool,
    /// 1..=5: 1–2 terminal text, 3–5 block letters; icons grow with it.
    pub legend_size: u8,
    /// Legend background: 0 = see-through, 1 = solid.
    pub legend_opacity: f32,
    /// top-left, top-right, bottom-left, bottom-right.
    pub legend_pos: LegendPos,
    /// Inverted-luminosity wireframe over every solid (key `w`).
    pub wireframe: bool,
    /// Solid tags: each solid's metric floats at a fixed place on screen with
    /// a leader line to the solid (key `t`).
    pub tags: bool,
    /// Tag colour with a gradient on: `theme`, `complement`, `white` or
    /// `#RRGGBB` (always lifted to stay readable on black).
    pub tag_color: String,
    /// Tag text as three-row block letters (for small text).
    pub tag_blocks: bool,

    // --- colour ---
    /// `off`, a gradient preset (`inferno`, `viridis`, `traffic`, ...) or hex
    /// stops like `"#000:#f80:#fff"`.
    pub color: String,
    /// `lum`: colour by brightness; `load`: each solid by its metric's load;
    /// `spin`: by its spin speed and direction; `sound`: by the loudness of
    /// its own frequency band (screensaver only).
    pub color_by: ColorBy,
    /// Palette size: 16, 32, 64 or 128 colours per gradient.
    pub colors: usize,
    /// Background colouring: `auto`, `off`, `match` (the solids' gradient by
    /// brightness) or a gradient of its own (preset or hex stops).
    pub bg_color: String,
    /// Removed (24-bit colour is gone; see `colors`). Still accepted so older
    /// config files load; ignored.
    #[serde(skip_serializing)]
    pub color_depth: Option<String>,
    pub color_reverse: bool,

    // --- layout ---
    /// `rings` (on the ground), `sphere` (concentric spherical shells),
    /// `line` (one evenly spaced row) or `stack` (one above another).
    pub layout: Layout,
    /// Which solid goes where: `listed` (metric order), `simple` (simplest
    /// first), `complex` (most complex first) or `random`.
    pub ordering: Ordering,
    /// Neighbour spacing as a multiple of the standard, 0.25..=4 (orbits:
    /// each 10% × this of its radius beyond the last).
    pub spacing: f32,
    /// Distance scaling, -2..=2: each solid's size times 1 + k × (its
    /// nearest neighbour's distance / the standard spacing − 1); 0 = off.
    pub distance_scale: f32,
    /// Orbit layout: the solid in the centre, `cpu`, `ram`, `net`, `disk`,
    /// `size` (the largest at the moment) or `spin` (the fastest).
    pub orbit_center: OrbitCenter,
    /// Orbit layout: angular speed of the innermost orbit, radians/s.
    pub orbit_velocity: f32,
    /// Orbit layout: tilt of the orbits, degrees (0..=90).
    pub orbit_inclination: f32,
    /// Orbit layout: 0 = circles, up to 0.8 = long ellipses.
    pub orbit_eccentricity: f32,
    /// Orbit layout: spread of the other orbit settings between orbits, 0..=1.
    pub orbit_variation: f32,
    /// Bounce layout: the paths through the centre, beside it, or both.
    pub bounce_mode: BounceMode,
    /// Bounce layout: how high a hop rises, world units (0.5..=12).
    pub bounce_height: f32,
    /// Bounce layout: seconds per hop (0.5..=8).
    pub bounce_period: f32,
    /// Bounce layout: an offset path's distance from the centre, as a
    /// share of the circle's radius (0.1..=0.9).
    pub bounce_offset: f32,
    /// Bounce layout: how much a solid's load sets its hops' height, 0..=1.
    pub bounce_response: f32,
    /// Solar layout: the innermost and outermost planet's size, as shares of
    /// the sun's, and a moon's, as a share of its planet's (0.1..=1).
    pub solar_planet_inner: f32,
    pub solar_planet_outer: f32,
    pub solar_moon: f32,

    // --- camera ---
    pub camera: CameraMode,
    /// Seconds per revolution.
    pub orbit_period: f32,
    pub orbit_dir: OrbitDir,
    /// World units; unset = fit the layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orbit_radius: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orbit_height: Option<f32>,
    /// Vertical drift amplitude while orbiting.
    pub orbit_bob: f32,
    /// Focus camera: 0 = only turn toward the busiest solid, 1 = close-up.
    pub focus_zoom: f32,
    /// Focus camera: glide time constant, seconds.
    pub focus_tau: f32,
    /// Move the camera in and out so every solid stays in frame, looking at
    /// their average position (all cameras but focus).
    pub auto_distance: bool,
    /// The camera's vertical field of view, degrees.
    pub camera_fov: f32,
    /// How far exploding solids' faces fly at full size, as a share of the
    /// solid's diameter.
    pub explode_radius: f32,
    /// Draw the ground plane 8x further out, shaded cheaply (averaged, no
    /// sampling) past the normal render distance.
    pub far_ground: bool,
    /// Dynamic lights: how many (0..=10), how they move, and their colours
    /// (`rainbow` or another gradient preset, `white`, or `match`: the
    /// solids' gradient).
    pub dyn_lights: u32,
    pub dyn_motion: LightMotion,
    /// Solar layout: a glowing sun inside the busiest solid; every solid orbits.
    pub solar_sun: bool,
    pub dyn_palette: String,
    /// How the dynamic lights look (gradient, circle or invisible), their
    /// intensity (1..=15 times the standard radiance), and light
    /// reactivity: the sound's loudness sets their radiance and its pitch
    /// their colour.
    pub dyn_style: LightStyle,
    pub dyn_intensity: f32,
    pub dyn_react: bool,
    /// Minimum floor distance: solids float so even their largest halo
    /// clears the floor (off: they rest just above it).
    pub floor_clearance: bool,
    /// Fixed tag length: tags placed for each solid's current size so the
    /// leader keeps one length, growing only to keep tags off other solids.
    pub tag_fixed_len: bool,
    /// Where tags go: `circle` (round the picture's centre), `beside`,
    /// `corner` (stacked in the corners), `below` or `trailing`.
    pub tag_place: TagPlace,
    /// Sound halo colour (with a gradient on): `under` (what it passes
    /// over), `solid` (its own solid's colour), `size` (quiet → loud along
    /// the gradient) or `bass`. The halo itself is the screensaver's.
    pub halo_color: HaloColor,
    /// RNG seed for random choices (orbit direction); unset = random.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,

    // --- background (ground plane) ---
    /// 0 = no background surface, 5 = original, 10 = brightest.
    pub bg_lum: f32,
    pub bg_pattern: Pattern,
    /// Tile tone spread around `bg_lum`, 0..=1.
    pub bg_contrast: f32,
    /// Tile size, world units.
    pub bg_scale: f32,
    /// Constant pattern translation across the floor [x, y], world units/s.
    pub bg_scroll: [f32; 2],
    /// Radius of a circular back-and-forth translation; 0 = none.
    pub bg_sway: f32,
    pub bg_sway_period: f32,
    /// Rotation about the camera's focal point: off, cw, ccw.
    pub bg_rotate: Spin,
    /// Seconds per revolution.
    pub bg_rotate_period: f32,
    /// Quasicrystal pattern: number of plane waves (3..=24; its symmetry).
    pub bg_waves: u32,
    /// Animated patterns' flow: the quasicrystal's wave phase speed,
    /// radians/s (0 = still); the others move in proportion.
    pub bg_wave_speed: f32,
    /// Rain pattern: raindrops rippling at once.
    pub bg_drops: u32,
    /// Rain: distance between ripples (tiles) and a drop's life (s).
    pub bg_ripple: f32,
    pub bg_drop_life: f32,
    /// Ocean: wind direction (degrees) and crest sharpness.
    pub bg_wind: f32,
    pub bg_chop: f32,
    /// Fractal: iterations at the top (the zoom adds more), and the radius
    /// the Julia set's constant drifts round.
    pub bg_julia_iter: u32,
    pub bg_julia_shape: f32,
    /// Fractal: which one, whether it zooms in forever, and how fast
    /// (doublings of magnification a minute).
    pub bg_fractal: FractalKind,
    pub bg_zoom: bool,
    pub bg_zoom_rate: f32,
    /// Colour cycling of every floor pattern, cycles a minute (0 = off).
    pub bg_cycle: f32,
    /// How the floor's colours follow the sound (screensaver).
    pub bg_sound: FloorSound,
    /// Sierpinski carpet: scales holes are cut at.
    pub bg_carpet_levels: u32,
    /// Clouds: octaves, and each finer octave's strength.
    pub bg_octaves: u32,
    pub bg_roughness: f32,
    /// Radial: sectors round the focal point.
    pub bg_sectors: u32,
    /// Triangles background: how many palette tones the triangles take (2..8).
    pub bg_tri_colors: u32,
    /// Voronoi background: the cells' dark edges (tiles, 0..0.3) and how fast
    /// each cell's colour drifts (0..4; 0 = fixed).
    pub bg_cell_edge: f32,
    pub bg_cell_cycle: f32,
    /// Polka dots: size across and spacing (tiles), how much both vary
    /// (0..=1), and one half of the floor inverted.
    pub bg_dot_size: f32,
    pub bg_dot_spacing: f32,
    pub bg_dot_variability: f32,
    pub bg_invert_half: bool,

    // --- animation ---
    pub min_scale: f32,
    pub max_scale: f32,
    /// rad/s at full activity.
    pub max_spin: f32,
    /// rad/s at zero activity.
    pub idle_spin: f32,
    /// EMA time constant for all smoothed signals, seconds.
    pub smoothing_tau: f32,

    // --- collector / metrics ---
    pub poll_hz: f32,
    /// Floor for rolling peaks of rate metrics, bytes/s.
    pub rate_floor_bytes: f64,
    /// Fraction of the rolling peak lost per second.
    pub peak_decay_per_sec: f64,

    // --- tables (must stay last for TOML) ---
    /// metric key → solid id, e.g. `cpu = "truncated-icosahedron"`.
    pub solids: BTreeMap<String, String>,
    /// metric key → ring index (0 = innermost).
    pub rings: BTreeMap<String, u32>,
    pub weights: Weights,
    /// The settings dialog's table ([`crate::settings`]): not platomon's own.
    #[serde(skip_serializing)]
    pub screensaver: Option<toml::Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            show: ["cpu", "ram", "disk", "net", "gpu"].map(String::from).to_vec(),
            bindings: Vec::new(),
            delta_period: crate::drive::DELTA_PERIOD_DEFAULT,
            split_cpu: false,
            curvature: 0.0,
            truncation: 0.0,
            fps_min: 5.0,
            fps_max: 150.0,
            fps_curve: FpsCurve::Sqrt,
            fps_slew: 60.0,
            fps_invert: false,
            spp: 2,
            bounces: 2,
            max_steps: 64,
            max_dist: 50.0,
            adaptive_quality: true,
            gpu: false,
            gpu_pixels: false,
            ramp: crate::ascii::DEFAULT_RAMP.to_string(),
            char_aspect: 0.5,
            exposure: 1.0,
            show_stats: false,
            aspect: "fill".to_string(),
            aspect_mode: AspectMode::Letterbox,
            legend: false,
            legend_size: LegendParams::default().size,
            legend_opacity: LegendParams::default().opacity,
            legend_pos: LegendPos::TopLeft,
            wireframe: false,
            tags: false,
            tag_color: "complement".to_string(),
            tag_blocks: false,
            color: "off".to_string(),
            color_by: ColorBy::Lum,
            colors: color::DEFAULT_COLORS,
            bg_color: color::BG_COLOR_DEFAULT.into(),
            color_depth: None,
            color_reverse: false,
            layout: Layout::Rings,
            ordering: Ordering::Listed,
            spacing: 1.0,
            distance_scale: 0.0,
            orbit_center: OrbitParams::default().center,
            orbit_velocity: OrbitParams::default().velocity,
            orbit_inclination: OrbitParams::default().inclination,
            orbit_eccentricity: OrbitParams::default().eccentricity,
            orbit_variation: OrbitParams::default().variation,
            bounce_mode: BounceParams::default().mode,
            bounce_height: BounceParams::default().height,
            bounce_period: BounceParams::default().period,
            bounce_offset: BounceParams::default().offset,
            bounce_response: BounceParams::default().response,
            solar_planet_inner: SolarSizes::default().planet_inner,
            solar_planet_outer: SolarSizes::default().planet_outer,
            solar_moon: SolarSizes::default().moon,
            focus_zoom: 0.6,
            focus_tau: 1.5,
            camera_fov: crate::scene::CameraParams::default().fov,
            explode_radius: crate::scene::EXPLODE_RADIUS_DEFAULT,
            auto_distance: false,
            far_ground: false,
            dyn_lights: 0,
            dyn_motion: LightMotion::Random,
            solar_sun: false,
            dyn_palette: "rainbow".into(),
            dyn_style: LightStyle::Circle,
            dyn_intensity: 1.0,
            dyn_react: false,
            floor_clearance: true,
            tag_fixed_len: false,
            tag_place: TagPlace::Circle,
            halo_color: HaloColor::Under,
            camera: CameraMode::Static,
            orbit_period: 60.0,
            orbit_dir: OrbitDir::Random,
            orbit_radius: None,
            orbit_height: None,
            orbit_bob: 0.3,
            seed: None,
            bg_lum: ground::LUM_REF,
            bg_pattern: Pattern::Solid,
            bg_contrast: 0.5,
            bg_scale: 1.0,
            bg_scroll: [0.0, 0.0],
            bg_sway: 0.0,
            bg_sway_period: 10.0,
            bg_rotate: Spin::Off,
            bg_rotate_period: 60.0,
            bg_waves: crate::scene::ground::WAVES_DEFAULT,
            bg_wave_speed: crate::scene::ground::WAVE_SPEED_DEFAULT,
            bg_drops: crate::scene::ground::DROPS_DEFAULT,
            bg_ripple: PatternShape::default().ripple,
            bg_drop_life: PatternShape::default().drop_life,
            bg_wind: PatternShape::default().wind,
            bg_chop: PatternShape::default().chop,
            bg_julia_iter: PatternShape::default().julia_iter,
            bg_julia_shape: PatternShape::default().julia_shape,
            bg_fractal: FractalKind::Julia,
            bg_zoom: false,
            bg_zoom_rate: PatternShape::default().zoom_rate,
            bg_cycle: 0.0,
            bg_sound: FloorSound::Off,
            bg_carpet_levels: PatternShape::default().carpet_levels,
            bg_octaves: PatternShape::default().octaves,
            bg_roughness: PatternShape::default().roughness,
            bg_sectors: PatternShape::default().sectors,
            bg_tri_colors: PatternShape::default().tri_colors,
            bg_cell_edge: PatternShape::default().cell_edge,
            bg_cell_cycle: PatternShape::default().cell_cycle,
            bg_dot_size: PatternShape::default().dot_size,
            bg_dot_spacing: PatternShape::default().dot_spacing,
            bg_dot_variability: PatternShape::default().dot_variability,
            bg_invert_half: false,
            min_scale: 0.45,
            max_scale: 1.0,
            max_spin: 3.0,
            idle_spin: 0.15,
            smoothing_tau: 0.35,
            poll_hz: 4.0,
            rate_floor_bytes: 1_000_000.0,
            peak_decay_per_sec: 0.01,
            solids: BTreeMap::new(),
            rings: BTreeMap::new(),
            weights: Weights::default(),
            screensaver: None,
        }
    }
}

/// One displayed solid.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotSpec {
    /// The metric it is known by (its tag, the orbit centre, its weight).
    pub metric: MetricSpec,
    pub solid: SolidKind,
    /// Requested ring; `None` = automatic.
    pub ring: Option<u32>,
    /// What drives its size, spin, colour, complexity, curvature and truncation.
    pub inputs: [Input; INPUTS],
    /// Curvature, -10 (dished) to +10 (spherical): fixed, or reached at its
    /// curvature input's full load (one way or both).
    pub curvature: Curve,
    /// Truncation factor, 0 to 1: fixed, or reached at its truncation
    /// input's full load (or when idle, inverted).
    pub truncation: Trunc,
    /// It explodes over the top tenth of its size range.
    pub explode: bool,
}

impl SlotSpec {
    /// Which of `slots` explode (for [`crate::scene::Scene::set_bursting`]).
    pub fn bursting(slots: &[SlotSpec]) -> Vec<bool> {
        slots.iter().map(|s| s.explode).collect()
    }

    /// The (shape, inputs, curvature, truncation) a [`crate::drive::Drives`] takes.
    pub fn drives(slots: &[SlotSpec]) -> Vec<(SolidKind, [Input; INPUTS], Curve, Trunc)> {
        slots.iter().map(|s| (s.solid, s.inputs.clone(), s.curvature, s.truncation)).collect()
    }

    /// Its truncation with its truncation input (if any) at `level` (0..=1).
    pub fn truncation_at(&self, level: f32) -> f32 {
        if self.inputs[5].metric.is_some() { self.truncation.at(level) } else { self.truncation.value }
    }

    /// The most it is truncated (the costliest: more planes to test).
    pub fn worst_truncation(&self) -> f32 {
        self.truncation_at(0.0).max(self.truncation_at(1.0))
    }

    /// Its curvature with its curvature input (if any) at `level` (0..=1).
    pub fn curvature_at(&self, level: f32) -> f32 {
        if self.inputs[4].metric.is_some() { self.curvature.at(level) } else { self.curvature.value }
    }

    /// The costliest curvature it can reach (to time the worst frame): the
    /// most negative (dished faces trace about twice as slowly as flat or
    /// bulging ones), else the most curved.
    pub fn worst_curvature(&self) -> f32 {
        let reach = [self.curvature_at(0.0), self.curvature_at(1.0)];
        let low = reach[0].min(reach[1]);
        if low < 0.0 { low } else { reach[0].max(reach[1]) }
    }
}

fn finite_or(v: f32, d: f32) -> f32 {
    if v.is_finite() { v } else { d }
}

/// Find the table entry for `spec`: an exact key wins over a kind-wide key
/// (`nic` applies to every `nic:*` slot).
fn lookup<'a, V>(table: &'a [(MetricSpec, V)], spec: &MetricSpec) -> Option<&'a V> {
    table
        .iter()
        .find(|(k, _)| k == spec)
        .or_else(|| table.iter().find(|(k, _)| k.instance.is_none() && k.kind == spec.kind))
        .map(|(_, v)| v)
}

impl Config {
    /// `<platform config dir>/platomon/config.toml`
    pub fn default_path() -> Option<PathBuf> {
        crate::settings::path()
    }

    pub fn from_toml(text: &str) -> Result<Self, String> {
        let mut c: Self = toml::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
        c.screensaver = None;
        c.colors = color::palette_size(c.colors);
        c.color_depth = None;
        Ok(c)
    }

    /// Load from an explicit path (must exist), else the default path if it
    /// exists, else defaults.
    pub fn load(explicit: Option<&Path>) -> Result<Self, String> {
        let path = match explicit {
            Some(p) => p.to_path_buf(),
            None => match Self::default_path() {
                Some(p) if p.is_file() => p,
                _ => return Ok(Self::default()),
            },
        };
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read config {}: {e}", path.display()))?;
        Self::from_toml(&text).map_err(|e| format!("invalid config {}: {e}", path.display()))
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_else(|e| format!("# cannot serialise config: {e}\n"))
    }

    /// Clamp everything into a usable range. Never fails.
    pub fn sanitize(&mut self) {
        self.colors = color::palette_size(self.colors);
        let d = Self::default();
        self.fps_min = finite_or(self.fps_min, d.fps_min).max(1.0);
        self.fps_max = finite_or(self.fps_max, d.fps_max).max(self.fps_min);
        self.fps_slew = finite_or(self.fps_slew, d.fps_slew).max(0.1);

        self.spp = self.spp.clamp(1, 64);
        self.bounces = self.bounces.min(8);
        self.max_steps = self.max_steps.clamp(8, 1024);
        self.max_dist = finite_or(self.max_dist, d.max_dist).clamp(5.0, 1000.0);
        self.spacing = finite_or(self.spacing, d.spacing).clamp(SPACING_RANGE.0, SPACING_RANGE.1);
        self.distance_scale = finite_or(self.distance_scale, 0.0).clamp(DISTANCE_SCALE_RANGE.0, DISTANCE_SCALE_RANGE.1);
        self.delta_period = finite_or(self.delta_period, d.delta_period).clamp(DELTA_PERIOD_RANGE.0, DELTA_PERIOD_RANGE.1);
        self.curvature = finite_or(self.curvature, 0.0).clamp(CURVATURE_RANGE.0, CURVATURE_RANGE.1);
        self.truncation = finite_or(self.truncation, 0.0).clamp(TRUNCATION_RANGE.0, TRUNCATION_RANGE.1);
        self.dyn_lights = self.dyn_lights.min(MAX_DYN_LIGHTS as u32);
        self.dyn_intensity = finite_or(self.dyn_intensity, 1.0).clamp(INTENSITY_RANGE.0, INTENSITY_RANGE.1);
        let o = self.orbit_params().sanitized();
        (self.orbit_velocity, self.orbit_inclination, self.orbit_eccentricity, self.orbit_variation) =
            (o.velocity, o.inclination, o.eccentricity, o.variation);
        let b = self.bounce_params().sanitized();
        (self.bounce_height, self.bounce_period, self.bounce_offset, self.bounce_response) = (b.height, b.period, b.offset, b.response);
        let z = self.solar_sizes().sanitized();
        (self.solar_planet_inner, self.solar_planet_outer, self.solar_moon) = (z.planet_inner, z.planet_outer, z.moon);

        if self.ramp.chars().count() < 2 {
            self.ramp = d.ramp.clone();
        }
        self.char_aspect = finite_or(self.char_aspect, d.char_aspect).clamp(0.1, 4.0);
        self.exposure = finite_or(self.exposure, d.exposure).clamp(0.01, 100.0);

        self.legend_size = self.legend_size.clamp(LEGEND_SIZE_MIN, LEGEND_SIZE_MAX);
        self.legend_opacity = finite_or(self.legend_opacity, d.legend_opacity).clamp(0.0, 1.0);

        self.focus_zoom = finite_or(self.focus_zoom, d.focus_zoom).clamp(0.0, 1.0);
        self.focus_tau = finite_or(self.focus_tau, d.focus_tau).clamp(0.05, 60.0);
        self.camera_fov = finite_or(self.camera_fov, d.camera_fov).clamp(crate::scene::camera::FOV_RANGE.0, crate::scene::camera::FOV_RANGE.1);
        self.explode_radius = finite_or(self.explode_radius, d.explode_radius).clamp(0.0, 0.5 * crate::scene::sdf::BURST_MAX);
        if self.color.trim().is_empty() {
            self.color = d.color.clone();
        }

        self.orbit_period = finite_or(self.orbit_period, d.orbit_period).clamp(2.0, 86_400.0);
        self.orbit_bob = finite_or(self.orbit_bob, d.orbit_bob).clamp(0.0, 10.0);

        self.bg_lum = finite_or(self.bg_lum, d.bg_lum).clamp(0.0, ground::LUM_MAX);
        self.bg_contrast = finite_or(self.bg_contrast, d.bg_contrast).clamp(0.0, 1.0);
        self.bg_scale = finite_or(self.bg_scale, d.bg_scale).clamp(0.05, 100.0);
        for v in &mut self.bg_scroll {
            *v = finite_or(*v, 0.0).clamp(-100.0, 100.0);
        }
        self.bg_sway = finite_or(self.bg_sway, d.bg_sway).clamp(0.0, 100.0);
        self.bg_sway_period = finite_or(self.bg_sway_period, d.bg_sway_period).clamp(0.5, 86_400.0);
        self.bg_rotate_period = finite_or(self.bg_rotate_period, d.bg_rotate_period).clamp(0.5, 86_400.0);
        self.bg_waves = self.bg_waves.clamp(crate::scene::ground::WAVES_MIN, crate::scene::ground::WAVES_MAX);
        self.bg_wave_speed = finite_or(self.bg_wave_speed, d.bg_wave_speed).clamp(-20.0, 20.0);
        self.bg_drops = self.bg_drops.clamp(crate::scene::ground::DROPS_MIN, crate::scene::ground::DROPS_MAX);
        let s = self.pattern_shape().sanitized();
        (self.bg_ripple, self.bg_drop_life, self.bg_wind, self.bg_chop) = (s.ripple, s.drop_life, s.wind, s.chop);
        (self.bg_julia_iter, self.bg_julia_shape, self.bg_carpet_levels) = (s.julia_iter, s.julia_shape, s.carpet_levels);
        self.bg_zoom_rate = s.zoom_rate;
        self.bg_cycle = finite_or(self.bg_cycle, 0.0).clamp(-ground::CYCLE_MAX, ground::CYCLE_MAX);
        (self.bg_octaves, self.bg_roughness, self.bg_sectors) = (s.octaves, s.roughness, s.sectors);
        self.bg_tri_colors = s.tri_colors;
        (self.bg_cell_edge, self.bg_cell_cycle) = (s.cell_edge, s.cell_cycle);
        (self.bg_dot_size, self.bg_dot_spacing, self.bg_dot_variability) = (s.dot_size, s.dot_spacing, s.dot_variability);
        for v in [&mut self.orbit_radius, &mut self.orbit_height] {
            *v = v.filter(|x| x.is_finite()).map(|x| x.clamp(0.5, 500.0));
        }

        self.min_scale = finite_or(self.min_scale, d.min_scale).clamp(0.05, 1.0);
        self.max_scale = finite_or(self.max_scale, d.max_scale).clamp(self.min_scale, 1.0);
        self.idle_spin = finite_or(self.idle_spin, d.idle_spin).max(0.0);
        self.max_spin = finite_or(self.max_spin, d.max_spin).max(self.idle_spin);
        self.smoothing_tau = finite_or(self.smoothing_tau, d.smoothing_tau).clamp(0.01, 10.0);

        self.poll_hz = finite_or(self.poll_hz, d.poll_hz).clamp(0.5, 20.0);
        if !self.rate_floor_bytes.is_finite() || self.rate_floor_bytes < 1.0 {
            self.rate_floor_bytes = d.rate_floor_bytes;
        }
        if !self.peak_decay_per_sec.is_finite() {
            self.peak_decay_per_sec = d.peak_decay_per_sec;
        }
        self.peak_decay_per_sec = self.peak_decay_per_sec.clamp(0.0, 0.99);

        let w = &mut self.weights;
        for v in [&mut w.cpu, &mut w.ram, &mut w.disk, &mut w.net, &mut w.gpu, &mut w.nic, &mut w.disk_dev] {
            *v = finite_or(*v, 1.0).max(0.0);
        }
    }

    /// The solar layout's body sizes.
    pub fn solar_sizes(&self) -> SolarSizes {
        SolarSizes { planet_inner: self.solar_planet_inner, planet_outer: self.solar_planet_outer, moon: self.solar_moon }
    }

    /// The bounce layout's settings.
    pub fn bounce_params(&self) -> BounceParams {
        BounceParams {
            mode: self.bounce_mode,
            height: self.bounce_height,
            period: self.bounce_period,
            offset: self.bounce_offset,
            response: self.bounce_response,
        }
    }

    /// The orbit layout's settings.
    pub fn orbit_params(&self) -> OrbitParams {
        OrbitParams {
            center: self.orbit_center,
            velocity: self.orbit_velocity,
            inclination: self.orbit_inclination,
            eccentricity: self.orbit_eccentricity,
            variation: self.orbit_variation,
        }
    }

    /// How `slots` are placed (the random ordering and the orbits'
    /// variation follow the seed).
    pub fn arrangement(&self, slots: &[SlotSpec]) -> Arrangement {
        // A metric centre: that metric's solid, or its per-device kind's.
        let kinds: &[MetricKind] = match self.orbit_center {
            OrbitCenter::Cpu => &[MetricKind::Cpu],
            OrbitCenter::Ram => &[MetricKind::Ram],
            OrbitCenter::Net => &[MetricKind::Net, MetricKind::Nic],
            OrbitCenter::Disk => &[MetricKind::Disk, MetricKind::DiskDev],
            OrbitCenter::Size | OrbitCenter::Spin => &[],
        };
        let center_slot = kinds.iter().find_map(|k| slots.iter().position(|s| s.metric.kind == *k));
        Arrangement {
            layout: self.layout,
            ordering: self.ordering,
            spacing: self.spacing,
            distance_scale: self.distance_scale,
            seed: self.seed.unwrap_or(0),
            orbit: self.orbit_params(),
            center_slot,
            halo_clearance: self.floor_clearance,
            sun: self.solar_sun,
            bounce: self.bounce_params(),
            solar_sizes: self.solar_sizes(),
        }
    }

    /// The background patterns' own settings.
    pub fn pattern_shape(&self) -> PatternShape {
        PatternShape {
            ripple: self.bg_ripple,
            drop_life: self.bg_drop_life,
            wind: self.bg_wind,
            chop: self.bg_chop,
            julia_iter: self.bg_julia_iter,
            julia_shape: self.bg_julia_shape,
            fractal: self.bg_fractal,
            zoom: self.bg_zoom,
            zoom_rate: self.bg_zoom_rate,
            carpet_levels: self.bg_carpet_levels,
            octaves: self.bg_octaves,
            roughness: self.bg_roughness,
            sectors: self.bg_sectors,
            tri_colors: self.bg_tri_colors,
            cell_edge: self.bg_cell_edge,
            cell_cycle: self.bg_cell_cycle,
            dot_size: self.bg_dot_size,
            dot_spacing: self.bg_dot_spacing,
            dot_variability: self.bg_dot_variability,
            invert_half: self.bg_invert_half,
        }
    }

    pub fn ground_params(&self) -> GroundParams {
        GroundParams {
            lum: self.bg_lum,
            pattern: self.bg_pattern,
            contrast: self.bg_contrast,
            scale: self.bg_scale,
            scroll: self.bg_scroll,
            sway: self.bg_sway,
            sway_period: self.bg_sway_period,
            rotate: self.bg_rotate,
            rotate_period: self.bg_rotate_period,
            waves: self.bg_waves,
            wave_speed: self.bg_wave_speed,
            drops: self.bg_drops,
            seed: self.seed.unwrap_or(0),
            shape: self.pattern_shape(),
            cycle: self.bg_cycle,
            sound: self.bg_sound,
        }
    }

    /// Tag colour for this configuration's gradient (`cmap`); the default
    /// text colour in monochrome or for an unknown `tag_color`.
    pub fn tag_ink(&self, cmap: Option<&ColorMap>) -> u32 {
        let mode = self.tag_color.parse::<crate::color::TagColor>().unwrap_or(crate::color::TagColor::Complement);
        mode.resolve(cmap.map(|m| &m.gradient))
    }

    /// The colour mapping, or `None` for monochrome (`color = "off"`).
    pub fn color_map(&self) -> Result<Option<ColorMap>, String> {
        let solid = if matches!(self.color.trim().to_ascii_lowercase().as_str(), "off" | "none" | "mono") {
            None
        } else {
            let g = Gradient::parse(&self.color)?;
            Some(if self.color_reverse { g.reversed() } else { g })
        };
        let bg = color::bg_gradient(&self.bg_color, solid.as_ref(), self.color_by)?;
        let map = ColorMap::new(solid, self.color_by, self.colors, bg);
        // monochrome with dynamic lights: plain ink, for them to tint
        if map.is_none() && self.dyn_lights > 0 {
            let ink = Gradient::from_stops(&[color::MONO_INK, color::MONO_INK]);
            return Ok(ColorMap::new(Some(ink.clone()), ColorBy::Lum, self.colors, Some(ink)));
        }
        Ok(map)
    }

    /// The dynamic lights' colours, one per light: evenly along the
    /// palette's gradient (`white`: all white; `match`: the solids'
    /// gradient, else the rainbow).
    pub fn dyn_light_colors(&self) -> Vec<u32> {
        let n = self.dyn_lights.min(MAX_DYN_LIGHTS as u32) as usize;
        let spec = self.dyn_palette.trim().to_ascii_lowercase();
        if spec == "white" {
            return vec![0xffffff; n];
        }
        let g = match spec.as_str() {
            "match" => Gradient::parse(&self.color).ok(),
            s => Gradient::parse(s).ok(),
        }
        .unwrap_or_else(|| Gradient::parse("rainbow").expect("built-in gradient"));
        (0..n).map(|i| g.sample((i as f32 + 0.5) / n.max(1) as f32, 1.0)).collect()
    }

    pub fn legend_params(&self) -> LegendParams {
        LegendParams { size: self.legend_size, opacity: self.legend_opacity, pos: self.legend_pos }
    }

    /// Resolve `show`, `solids` and `rings` (or `bindings`) into slots.
    /// Errors are meant for the user.
    pub fn resolve_slots(&self) -> Result<Vec<SlotSpec>, String> {
        let slots = self.resolve_unsplit()?;
        Ok(if self.split_cpu { split_cpu_slots(slots, logical_cores()) } else { slots })
    }

    fn resolve_unsplit(&self) -> Result<Vec<SlotSpec>, String> {
        if !self.bindings.is_empty() {
            return self.resolve_bindings();
        }
        let mut specs: Vec<MetricSpec> = Vec::new();
        for s in &self.show {
            let spec = MetricSpec::parse(s)?;
            if specs.contains(&spec) {
                return Err(format!("metric '{}' listed twice in show", spec.key()));
            }
            specs.push(spec);
        }
        if specs.is_empty() {
            return Err("nothing to show: --show needs at least one metric".into());
        }
        if specs.len() > MAX_SLOTS {
            return Err(format!("at most {MAX_SLOTS} metrics can be shown (got {})", specs.len()));
        }

        let parse_keys = |keys: Vec<&String>, what: &str| -> Result<Vec<MetricSpec>, String> {
            keys.into_iter()
                .map(|k| {
                    let spec = MetricSpec::parse(k).map_err(|e| format!("{what} '{k}': {e}"))?;
                    let used = specs.iter().any(|s| *s == spec || (spec.instance.is_none() && s.kind == spec.kind));
                    if used { Ok(spec) } else { Err(format!("{what} '{k}': metric is not in show")) }
                })
                .collect()
        };

        let solid_keys = parse_keys(self.solids.keys().collect(), "solid for")?;
        let mut solids = Vec::new();
        for (spec, id) in solid_keys.into_iter().zip(self.solids.values()) {
            let kind = SolidKind::from_id(id).ok_or_else(|| format!("unknown solid '{id}' (see --list solids)"))?;
            solids.push((spec, kind));
        }
        let ring_keys = parse_keys(self.rings.keys().collect(), "ring for")?;
        let rings: Vec<(MetricSpec, u32)> = ring_keys.into_iter().zip(self.rings.values().copied()).collect();

        Ok(specs
            .into_iter()
            .map(|m| SlotSpec {
                solid: lookup(&solids, &m).copied().unwrap_or(m.kind.default_solid()),
                ring: lookup(&rings, &m).copied(),
                inputs: Binding::of(m.clone()).inputs,
                curvature: Curve::fixed(self.curvature),
                truncation: Trunc::fixed(self.truncation),
                explode: false,
                metric: m,
            })
            .collect())
    }

    /// Slots from `bindings`. An automatic shape is the primary metric's
    /// own solid (or, with `solids` naming one for it, that), else the
    /// first not yet taken; one driven by complexity starts at the simplest.
    fn resolve_bindings(&self) -> Result<Vec<SlotSpec>, String> {
        if self.bindings.len() > MAX_SOLIDS {
            return Err(format!("at most {MAX_SOLIDS} solids can be bound (got {})", self.bindings.len()));
        }
        let bound: Vec<Binding> = self
            .bindings
            .iter()
            .enumerate()
            .map(|(i, b)| Binding::parse(b).map_err(|e| format!("binding {}: {e}", i + 1)))
            .collect::<Result<_, _>>()?;
        let mut used: Vec<SolidKind> = bound.iter().filter_map(|b| b.solid).collect();
        let mut slots = Vec::new();
        for b in bound {
            let metric = b.primary().cloned().expect("a parsed binding has an input");
            let solid = match b.solid {
                Some(k) => k,
                None if b.inputs[3].metric.is_some() => SolidKind::Tetrahedron,
                None => {
                    let wanted = self
                        .solids
                        .get(&metric.key())
                        .or_else(|| self.solids.get(metric.kind.id()))
                        .and_then(|id| SolidKind::from_id(id))
                        .unwrap_or(metric.kind.default_solid());
                    let k = if used.contains(&wanted) {
                        SolidKind::ALL.into_iter().find(|k| !used.contains(k)).unwrap_or(wanted)
                    } else {
                        wanted
                    };
                    used.push(k);
                    k
                }
            };
            // (a flat solid with no curvature input takes the global curvature)
            let curvature = if b.curvature == 0.0 && b.inputs[4].metric.is_none() { Curve::fixed(self.curvature) } else { b.curve() };
            // (likewise an untruncated one with no truncation input)
            let truncation = if b.truncation == 0.0 && b.inputs[5].metric.is_none() { Trunc::fixed(self.truncation) } else { b.trunc() };
            slots.push(SlotSpec { metric, solid, ring: None, inputs: b.inputs, curvature, truncation, explode: b.explode });
        }
        Ok(slots)
    }
}

/// Split `KEY=VALUE` at the last `=` (keys like `disk-dev:C:\` contain no `=`).
pub fn split_assignment(s: &str) -> Result<(String, String), String> {
    let (k, v) = s.rsplit_once('=').ok_or_else(|| format!("expected METRIC=VALUE, got '{s}'"))?;
    let (k, v) = (k.trim(), v.trim());
    if k.is_empty() || v.is_empty() {
        return Err(format!("expected METRIC=VALUE, got '{s}'"));
    }
    Ok((k.to_string(), v.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curvature_for_snapshots_and_the_speed_test() {
        let cfg = Config {
            bindings: vec![
                "cube|cpu|cpu|cpu|off|-6".into(),
                "cube|cpu|cpu|cpu|off|8@ram".into(),
                "cube|cpu|cpu|cpu|off|8@ram@both".into(),
                "cube|cpu|cpu|cpu|off|-4@ram".into(),
                "cube|cpu".into(),
            ],
            curvature: 3.0,
            ..Config::default()
        };
        let s = cfg.resolve_slots().unwrap();
        let at = |l: f32| s.iter().map(|x| x.curvature_at(l)).collect::<Vec<_>>();
        assert_eq!(at(0.5), [-6.0, 4.0, 0.0, -2.0, 3.0], "fixed, one way, both ways, one way down, the global curvature");
        let worst: Vec<f32> = s.iter().map(SlotSpec::worst_curvature).collect();
        assert_eq!(worst, [-6.0, 8.0, -8.0, -4.0, 3.0], "± reaches its dished end when idle");
    }

    #[test]
    fn split_cpu_makes_a_solid_per_core() {
        let cfg = Config { bindings: vec!["cube|cpu|cpu|ram".into(), "auto|ram".into(), "auto|cpu-temp|cpu".into()], ..Config::default() };
        let slots = cfg.resolve_slots().unwrap();
        let split = split_cpu_slots(slots.clone(), 4);
        assert_eq!(split.len(), 4 + 1 + 4);
        assert_eq!(split[2].metric.key(), "cpu:2");
        assert_eq!(split[2].solid, SolidKind::Cube, "cores keep their solid's shape");
        assert_eq!(split[2].inputs[2].metric.as_ref().map(MetricSpec::key).as_deref(), Some("ram"), "other inputs stay");
        assert_eq!(split[4].metric.key(), "ram");
        assert_eq!(split[7].metric.key(), "cpu-temp", "known by its size input");
        assert_eq!(split[7].inputs[1].metric.as_ref().map(MetricSpec::key).as_deref(), Some("cpu:2"));
        assert_eq!(split_cpu_slots(slots.clone(), 1), slots, "one core: nothing to split");
        // 64 cores: the two CPU solids share what the other one leaves
        let many = split_cpu_slots(slots, 64);
        assert_eq!(many.len(), 1 + 2 * ((MAX_SPLIT_SOLIDS - 1) / 2));
        assert!(many.len() <= MAX_SPLIT_SOLIDS);
        let on = Config { split_cpu: true, ..cfg };
        assert_eq!(on.resolve_slots().unwrap().len(), if logical_cores() > 1 { 1 + 2 * logical_cores().min(15) } else { 3 });
    }

    #[test]
    fn defaults_roundtrip_through_toml() {
        let mut c = Config::default();
        c.solids.insert("cpu".into(), "cube".into());
        c.rings.insert("ram".into(), 1);
        c.orbit_radius = Some(12.0);
        let back = Config::from_toml(&c.to_toml()).unwrap();
        assert_eq!(c, back);
    }

    #[test]
    fn partial_toml_uses_defaults() {
        let c = Config::from_toml("spp = 4\ncamera = \"orbit\"\n[weights]\ngpu = 0.0\n[solids]\n\"nic:eth0\" = \"cube\"\n")
            .unwrap();
        assert_eq!(c.spp, 4);
        assert_eq!(c.camera, CameraMode::Orbit);
        assert_eq!(c.weights.gpu, 0.0);
        assert_eq!(c.weights.cpu, 1.0);
        assert_eq!(c.solids["nic:eth0"], "cube");
        assert_eq!(c.show.len(), 5);
    }

    #[test]
    fn unknown_keys_rejected() {
        assert!(Config::from_toml("nope = 1").is_err());
        assert!(Config::from_toml("camera = \"spin\"").is_err());
    }

    #[test]
    fn fps_bounds_clamped() {
        let mut c = Config { fps_min: 0.0, fps_max: -3.0, ..Config::default() };
        c.sanitize();
        assert_eq!((c.fps_min, c.fps_max), (1.0, 1.0));
        let mut c = Config { fps_min: 200.0, fps_max: 100.0, ..Config::default() };
        c.sanitize();
        assert!(c.fps_min == 200.0 && c.fps_min <= c.fps_max);
    }

    #[test]
    fn bad_values_replaced() {
        let mut c = Config { ramp: "x".into(), spp: 0, orbit_radius: Some(f32::NAN), ..Config::default() };
        c.sanitize();
        assert_eq!(c.ramp, Config::default().ramp);
        assert_eq!(c.spp, 1);
        assert_eq!(c.orbit_radius, None);
    }

    #[test]
    fn default_slots() {
        let s = Config::default().resolve_slots().unwrap();
        let solids: Vec<_> = s.iter().map(|x| x.solid).collect();
        assert_eq!(
            solids,
            [
                SolidKind::Icosahedron,
                SolidKind::Cube,
                SolidKind::Octahedron,
                SolidKind::Tetrahedron,
                SolidKind::Dodecahedron
            ]
        );
        assert!(s.iter().all(|x| x.ring.is_none()));
    }

    #[test]
    fn slot_overrides_and_errors() {
        let mut c = Config { show: vec!["cpu".into(), "nic:eth0".into(), "nic:wlan0".into()], ..Config::default() };
        c.solids.insert("nic".into(), "cube".into());
        c.solids.insert("nic:wlan0".into(), "rhombic-triacontahedron".into());
        c.rings.insert("NIC".into(), 2);
        let s = c.resolve_slots().unwrap();
        assert_eq!(s[1].solid, SolidKind::Cube, "kind-wide key");
        assert_eq!(s[2].solid, SolidKind::RhombicTriacontahedron, "exact key wins");
        assert_eq!((s[0].ring, s[1].ring, s[2].ring), (None, Some(2), Some(2)));

        let bad = |f: &dyn Fn(&mut Config)| {
            let mut c = Config::default();
            f(&mut c);
            c.resolve_slots().unwrap_err()
        };
        assert!(bad(&|c| c.show = vec!["cpu".into(), "cpu".into()]).contains("twice"));
        assert!(bad(&|c| c.show.clear()).contains("nothing"));
        assert!(bad(&|c| c.show = vec!["fan".into()]).contains("unknown metric"));
        assert!(bad(&|c| c.show = (0..17).map(|i| format!("nic:n{i}")).collect()).contains("at most"));
        assert!(bad(&|c| _ = c.solids.insert("cpu".into(), "sphere".into())).contains("unknown solid"));
        assert!(bad(&|c| _ = c.solids.insert("nic".into(), "cube".into())).contains("not in show"));
        assert!(bad(&|c| _ = c.rings.insert("gpu:0".into(), 1)).contains("takes no"));
    }

    #[test]
    fn background_settings() {
        let c = Config::from_toml(
            "bg_lum = 0.0\nbg_pattern = \"hex\"\nbg_scroll = [0.5, -1.0]\nbg_rotate = \"cw\"\n",
        )
        .unwrap();
        let g = c.ground_params();
        assert_eq!((g.lum, g.pattern, g.scroll, g.rotate), (0.0, Pattern::Hex, [0.5, -1.0], Spin::Cw));
        assert!(Config::from_toml("bg_pattern = \"plaid\"").is_err());
        let mut c = Config { bg_lum: 50.0, bg_contrast: -1.0, bg_scroll: [f32::NAN, 3.0], ..Config::default() };
        c.sanitize();
        assert_eq!((c.bg_lum, c.bg_contrast, c.bg_scroll), (10.0, 0.0, [0.0, 3.0]));
        assert_eq!(Config::default().bg_lum, 5.0, "default reproduces the original ground");
    }

    #[test]
    fn colour_layout_and_focus_settings() {
        assert_eq!(Config::default().color_map().unwrap(), None);
        let c = Config::from_toml(
            "color = \"viridis\"\ncolor_by = \"load\"\ncolor_depth = \"256\"\ncolor_reverse = true\nlayout = \"sphere\"\ncamera = \"focus\"\nfocus_zoom = 0.9\n",
        )
        .unwrap();
        let m = c.color_map().unwrap().unwrap();
        assert_eq!((m.by, m.size, m.bg.is_none()), (ColorBy::Load, 16, true), "old color_depth ignored, 16 colours");
        assert_eq!(m.gradient.sample(0.0, 1.0), 0xfde725, "reversed: starts at viridis' yellow");
        assert_eq!((c.layout, c.camera, c.focus_zoom), (Layout::Sphere, CameraMode::Focus, 0.9));
        assert!(Config { color: "plaid".into(), ..Config::default() }.color_map().is_err());
        // palette size snaps to an offered one; the background maps on its own
        let c2 = Config::from_toml("color = \"off\"\nbg_color = \"ice\"\ncolors = 100\n").unwrap();
        let m2 = c2.color_map().unwrap().unwrap();
        assert_eq!((c2.colors, m2.solid.is_none(), m2.bg.as_ref().map(|p| p.len())), (128, true, Some(128)));
        assert!(Config { bg_color: "plaid".into(), ..Config::default() }.color_map().is_err());
        assert!(Config::from_toml("layout = \"cube\"").is_err());
        let back = Config::from_toml(&c.to_toml()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn overlay_settings() {
        let c = Config::from_toml("legend = true\nlegend_pos = \"bottom-right\"\nlegend_size = 4\nwireframe = true\n")
            .unwrap();
        let p = c.legend_params();
        assert!(c.legend && c.wireframe);
        assert_eq!((p.pos, p.size), (LegendPos::BottomRight, 4));
        let mut c = Config { legend_size: 9, legend_opacity: f32::NAN, ..Config::default() };
        c.sanitize();
        assert_eq!((c.legend_size, c.legend_opacity), (LEGEND_SIZE_MAX, 0.85));
        assert!(Config::from_toml("legend_pos = \"middle\"").is_err());
    }

    #[test]
    fn assignment_split() {
        assert_eq!(split_assignment("cpu=cube").unwrap(), ("cpu".into(), "cube".into()));
        assert_eq!(split_assignment(r"disk-dev:C:\=cube").unwrap(), (r"disk-dev:C:\".into(), "cube".into()));
        assert!(split_assignment("cpu").is_err());
        assert!(split_assignment("cpu=").is_err());
    }
}
