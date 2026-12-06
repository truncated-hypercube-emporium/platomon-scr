use std::io::{self, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use clap::{Parser, ValueEnum};
use crossterm::{cursor, event, execute, terminal};

use platomon::ascii::{self, Ramp, StatsLine};
use platomon::aspect::{self, AspectMode, PRESETS};
use platomon::clock::{self, FrameClock, SPIN_MARGIN};
use platomon::color::{self, ColorBy, ColorMap, Gradient};
use platomon::collector::{Collector, wire::from_wire};
use platomon::config::{Config, SlotSpec, split_assignment};
use platomon::debug::{self, Avg, DebugPanel};
use platomon::drive::Drives;
use platomon::metrics::{Channel, MetricKind, MetricsState, Reading, activity_score};
use platomon::overlay::{LegendPos, OverlayOptions, Overlays, TagPlace};
use platomon::render::{AnyRenderer, QualityGovernor, RenderSettings, TraceSettings};
use platomon::scene::camera::{CameraMode, CameraParams, OrbitDir};
use platomon::scene::ground::{Pattern, Spin, parse_vec2};
use platomon::scene::sdf::{Polyhedron, SolidKind};
use platomon::scene::{AnimParams, BounceMode, FloorSound, FractalKind, Layout, OrbitCenter, Ordering, Scene, SlotLayout};
use platomon::ui::{self, Action};

/// Longest sleep between input polls while waiting for a frame deadline.
const INPUT_SLICE: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ListWhat {
    Solids,
    Metrics,
    Aspects,
    Sensors,
    Patterns,
    Gradients,
}

/// Platonic-solid ASCII system monitor.
///
/// One path-traced solid per metric, on concentric rings. Keys: s = stats bar,
/// l = legend, w = wireframe, t = tags, q / Esc / Ctrl-C = quit.
#[derive(Parser, Debug)]
#[command(name = "platomon", version, about, long_about = None)]
struct Cli {
    /// Config file (TOML). Default: <config dir>/platomon/config.toml if present.
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
    /// Print solids, metrics, aspect presets or this machine's disks/adapters, then exit.
    #[arg(long, value_name = "WHAT")]
    list: Option<ListWhat>,
    /// Print the effective configuration as TOML and exit.
    #[arg(long)]
    print_config: bool,
    /// Render one frame to stdout (e.g. 120x40) and exit.
    #[arg(long, value_name = "COLSxROWS")]
    snapshot: Option<String>,
    /// Seconds of animation (camera, background motion) to simulate before the snapshot.
    #[arg(long, value_name = "SECS", default_value_t = 0.3)]
    snapshot_time: f32,
    /// Append one CSV line per second (fps, quality, render time, grid) to PATH while running.
    #[arg(long, value_name = "PATH")]
    perf_log: Option<PathBuf>,
    /// Show the stats bar at start.
    #[arg(long)]
    stats: bool,
    /// Screensaver: quit on any key, click or mouse movement.
    #[arg(long, hide = true)]
    exit_on_input: bool,
    /// Screensaver: write the input that ended the run to PATH.
    #[arg(long, hide = true, value_name = "PATH")]
    wake_log: Option<PathBuf>,
    /// Windows console: set the font before starting, e.g. Consolas:16.
    #[arg(long, hide = true, value_name = "FACE:HEIGHT")]
    console_font: Option<String>,
    /// Windows console: go fullscreen before starting.
    #[arg(long, hide = true)]
    console_fullscreen: bool,

    // ---- metrics & solids
    /// Metrics to show, one solid each (max 16): cpu,ram,disk,net,gpu,nic[:NAME],disk-dev[:NAME].
    #[arg(long, value_delimiter = ',', value_name = "METRIC[,METRIC...]")]
    show: Option<Vec<String>>,
    /// Solid for a metric (repeatable). `nic=...` applies to every nic slot.
    #[arg(long, value_name = "METRIC=SOLID")]
    solid: Vec<String>,
    /// Ring for a metric, 0 = innermost (repeatable).
    #[arg(long, value_name = "METRIC=N")]
    ring: Vec<String>,
    /// One solid with its own inputs (repeatable, max 12; replaces --show):
    /// SHAPE|SIZE|SPIN|COLOUR|COMPLEXITY[|CURVATURE[|TRUNCATION]], e.g.
    /// "auto|cpu|delta:ram|cpu|off|-5|0.4@gpu-temp".
    /// SHAPE is a solid or auto; each input a metric, delta:METRIC (its change
    /// over --delta-period) or off. CURVATURE is -10..10 (dished to spherical),
    /// or VALUE@INPUT: flat when the input is idle, VALUE at full load
    /// (VALUE@INPUT@both: -VALUE idle). TRUNCATION is 0..1 (corners cut down
    /// to the edges' midpoints at 1), or VALUE@INPUT: none when idle, VALUE at
    /// full load (VALUE@INPUT@inv: VALUE idle, none at full load).
    #[arg(long, value_name = "SHAPE|SIZE|SPIN|COLOUR|COMPLEXITY[|CURVATURE[|TRUNCATION]]")]
    bind: Vec<String>,
    /// Seconds a delta input measures the change over (1..600).
    #[arg(long, value_name = "SECS")]
    delta_period: Option<f32>,
    /// Split the CPU into its cores: every solid driven by the whole CPU
    /// becomes one per logical core (cpu:0, cpu:1, ...; 32 solids at most).
    #[arg(long)]
    split_cpu: bool,
    /// Curvature of every solid that sets none of its own (--bind's sixth
    /// field): -10 (faces dished in, hyperboloid-like) to 10 (spherical);
    /// 0 = flat faces.
    #[arg(long, value_name = "-10..10", allow_negative_numbers = true)]
    curvature: Option<f32>,
    /// Truncation of every solid that sets none of its own (--bind's seventh
    /// field): 0 (none) to 1 (every corner cut to its edges' midpoints; a
    /// cube at 0.59 is the truncated cube).
    #[arg(long, value_name = "0..1")]
    truncation: Option<f32>,

    // ---- rendering
    /// Samples per pixel.
    #[arg(long, value_name = "N")]
    spp: Option<u32>,
    /// Indirect bounces.
    #[arg(long, value_name = "N")]
    bounces: Option<u32>,
    /// Frame-rate floor (idle).
    #[arg(long, value_name = "FPS")]
    fps_min: Option<f32>,
    /// Frame-rate ceiling (full load).
    #[arg(long, value_name = "FPS")]
    fps_max: Option<f32>,
    /// Invert the load/fps relationship: idle runs at --fps-max, full load at --fps-min.
    #[arg(long)]
    fps_invert: bool,
    /// Glyph ramp, darkest first.
    #[arg(long, value_name = "STR")]
    ramp: Option<String>,
    /// Terminal cell width / height.
    #[arg(long, value_name = "FLOAT")]
    char_aspect: Option<f32>,

    // ---- overlays
    /// Show the legend: a wireframe of each solid with its metric (key l).
    #[arg(long)]
    legend: bool,
    /// Legend font size 1..5: 1-2 terminal text, 3-5 block letters (1-3 cells per pixel). Implies --legend.
    #[arg(long, value_name = "1..5")]
    legend_size: Option<u8>,
    /// Legend background opacity 0..1 (0 = see-through, 1 = solid). Implies --legend.
    #[arg(long, value_name = "0..1")]
    legend_opacity: Option<f32>,
    /// Legend corner: tl, tr, bl, br (or top-left, ...). Implies --legend.
    #[arg(long, value_name = "CORNER")]
    legend_pos: Option<LegendPos>,
    /// Overlay each solid's wireframe in inverted luminosity (key w).
    #[arg(long)]
    wireframe: bool,
    /// Tag each solid with its metric: the text floats at a fixed place with a line to the solid (key t).
    #[arg(long)]
    tags: bool,
    /// Tag colour with a gradient: theme, complement (default), white or #RRGGBB; lifted to stay readable.
    #[arg(long, value_name = "MODE|#RRGGBB")]
    tag_color: Option<String>,
    /// Draw tag text as three-row block letters, easier to read on small fonts.
    #[arg(long)]
    tag_blocks: bool,
    /// Fixed tag length (beside, below and trailing tags): leader lines keep one length,
    /// growing only to keep tags off other solids.
    #[arg(long)]
    tag_fixed_length: bool,
    /// Where tags go: circle (round the picture's centre, nearest each solid), beside,
    /// corner (stacked in the picture's corners), below or trailing (behind moving solids).
    #[arg(long, value_name = "circle|beside|corner|below|trailing")]
    tag_place: Option<TagPlace>,
    /// Extended floor: draw the ground plane 8x further out (shaded cheaply past the normal distance).
    #[arg(long)]
    far_ground: bool,
    /// Dynamic lights: this many (0..10) small coloured lights moving among
    /// the solids, lighting and tinting what the camera sees.
    #[arg(long, value_name = "0..10")]
    dyn_lights: Option<u32>,
    /// How the dynamic lights move: random (wandering), orbit (round a solid each), pogo (hopping), trailing or leading (a solid each).
    #[arg(long, value_name = "random|orbit|pogo|trailing|leading")]
    light_motion: Option<platomon::scene::lights::LightMotion>,
    /// The dynamic lights' colours: rainbow or another gradient preset (see
    /// --list gradients), white, or match (the solids' gradient).
    #[arg(long, value_name = "PALETTE")]
    light_colors: Option<String>,
    /// How the dynamic lights themselves look: gradient (a soft glow),
    /// circle (a disc) or invisible (only their light shows).
    #[arg(long, value_name = "gradient|circle|invisible")]
    light_style: Option<platomon::scene::lights::LightStyle>,
    /// The dynamic lights' intensity, 1 (standard) to 15: x4 lights a surface
    /// twice as far away as brightly.
    #[arg(long, value_name = "1..15")]
    light_intensity: Option<f32>,
    /// Let the solids rest just above the floor instead of floating so their
    /// largest halo clears it (a big halo can then dip into the floor).
    #[arg(long)]
    no_floor_clearance: bool,
    /// Solar layout: a glowing sun inside the busiest solid, no solid in the
    /// centre; every solid orbits it as a planet or a moon.
    #[arg(long)]
    solar_sun: bool,

    // ---- colour
    /// Colour gradient: off, a preset (see --list gradients) or hex stops like "#000:#f80:#fff".
    #[arg(long, value_name = "GRADIENT")]
    color: Option<String>,
    /// What picks the solids' colour: lum (brightness), load (each solid by its metric) or spin (speed and direction seen from the camera). Implies a default gradient.
    #[arg(long, value_name = "lum|load|spin")]
    color_by: Option<ColorBy>,
    /// Palette size: 16, 32, 64 or 128 colours per gradient (default 16).
    #[arg(long, value_name = "16|32|64|128", value_parser = ["16", "32", "64", "128"])]
    colors: Option<String>,
    /// Background colouring: auto, off, match (the solids' gradient by brightness) or a gradient of its own.
    #[arg(long, value_name = "auto|off|match|GRADIENT")]
    bg_color: Option<String>,
    /// Run the gradient backwards.
    #[arg(long)]
    color_reverse: bool,

    // ---- layout
    /// rings (on the ground), sphere (concentric spherical shells; --ring picks the shell),
    /// line (one evenly spaced row), stack (one above another in the centre) or orbit
    /// (one solid in the centre, the others on orbits around it).
    #[arg(long, value_name = "rings|sphere|line|stack|orbit|solar|bounce")]
    layout: Option<Layout>,
    /// Orbit layout: the solid in the centre, cpu, ram, net, disk, size (the largest at the
    /// moment) or spin (the fastest).
    #[arg(long, value_name = "cpu|ram|net|disk|size|spin")]
    orbit_center: Option<OrbitCenter>,
    /// Orbit layout: angular speed of the innermost orbit, radians/s, 0.05..2 (default 0.35).
    #[arg(long, value_name = "RAD/S")]
    orbit_velocity: Option<f32>,
    /// Orbit layout: tilt of the orbits, degrees, 0..90 (default 15).
    #[arg(long, value_name = "DEG")]
    orbit_inclination: Option<f32>,
    /// Orbit layout: 0 = circles, up to 0.8 = long ellipses (default 0.15).
    #[arg(long, value_name = "0..0.8")]
    orbit_eccentricity: Option<f32>,
    /// Orbit layout: how much each orbit's size step, speed, tilt, shape and direction
    /// differ from the others, 0..1 (default 0.3).
    #[arg(long, value_name = "0..1")]
    orbit_variation: Option<f32>,
    /// Bounce layout: the paths through the centre, offset to the side (at right angles to
    /// the centre), or both alternately.
    #[arg(long, value_name = "centre|offset|both")]
    bounce_mode: Option<BounceMode>,
    /// Bounce layout: how high a hop rises, world units, 0.5..12 (default 4).
    #[arg(long, value_name = "UNITS")]
    bounce_height: Option<f32>,
    /// Bounce layout: seconds per hop, 0.5..8 (default 2.5).
    #[arg(long, value_name = "SECS")]
    bounce_period: Option<f32>,
    /// Bounce layout: an offset path's distance from the centre, as a share of the radius,
    /// 0.1..0.9 (default 0.5).
    #[arg(long, value_name = "0.1..0.9")]
    bounce_offset: Option<f32>,
    /// Bounce layout: how much a solid's load sets its hops' height, 0..1 (default 0.5).
    #[arg(long, value_name = "0..1")]
    bounce_response: Option<f32>,
    /// Solar layout: the innermost planet's size, as a share of the sun's, 0.1..1 (default 0.85).
    #[arg(long, value_name = "0.1..1")]
    solar_planet_inner: Option<f32>,
    /// Solar layout: the outermost planet's size, as a share of the sun's, 0.1..1 (default 0.45).
    #[arg(long, value_name = "0.1..1")]
    solar_planet_outer: Option<f32>,
    /// Solar layout: a moon's size, as a share of its planet's, 0.1..1 (default 0.6).
    #[arg(long, value_name = "0.1..1")]
    solar_moon: Option<f32>,
    /// Which solid takes which place: listed (metric order), simple (simplest first),
    /// complex (most complex first) or random.
    #[arg(long, value_name = "listed|simple|complex|random")]
    ordering: Option<Ordering>,
    /// Neighbour spacing as a multiple of the standard, 0.25..4 (default 1); orbits are
    /// 10% x this of their radius apart.
    #[arg(long, value_name = "FLOAT")]
    spacing: Option<f32>,
    /// Distance scaling, -2..2: each solid's size times 1 + N x (its nearest neighbour's
    /// distance / the standard spacing - 1); positive grows isolated solids, negative shrinks
    /// them (default 0 = off).
    #[arg(long, value_name = "-2..2", allow_hyphen_values = true)]
    distance_scale: Option<f32>,

    // ---- display ratio
    /// Picture ratio: fill, a preset (vga, wxga, fhd, uwqhd, ... see --list aspects) or W:H.
    #[arg(long, value_name = "PRESET|W:H")]
    aspect: Option<String>,
    /// letterbox (blank margins) or crop (fill the terminal, cut overflow).
    #[arg(long, value_name = "MODE")]
    aspect_mode: Option<AspectMode>,

    // ---- camera
    /// static, orbit (circle the centroid of the solids), focus (glide toward the busiest solid), tilt (orbit while rising 20-80° and back, holding half a period at each end) or resonance (orbit with three 20° up-and-down waves per turn).
    #[arg(long, value_name = "MODE")]
    camera: Option<CameraMode>,
    /// Move the camera in and out so every solid stays in frame (all cameras but focus).
    #[arg(long)]
    auto_distance: bool,
    /// Focus camera: 0 = only turn toward the busiest solid, 1 = close-up.
    #[arg(long, value_name = "0..1")]
    focus_zoom: Option<f32>,
    /// Focus camera: glide time constant, seconds.
    #[arg(long, value_name = "SECS")]
    focus_tau: Option<f32>,
    /// The camera's vertical field of view, degrees (10-120).
    #[arg(long, value_name = "DEG")]
    camera_fov: Option<f32>,
    /// How far exploding solids' faces fly at full size, as a share of the
    /// solid's diameter (0-2).
    #[arg(long, value_name = "DIAMETERS")]
    explode_radius: Option<f32>,
    /// Seconds per orbit.
    #[arg(long, value_name = "SECS")]
    orbit_period: Option<f32>,
    /// random, cw or ccw (seen from above).
    #[arg(long, value_name = "DIR")]
    orbit_dir: Option<OrbitDir>,
    /// Orbit radius in world units (default: fit the layout).
    #[arg(long, value_name = "FLOAT")]
    orbit_radius: Option<f32>,
    /// Camera height (default: fit the layout).
    #[arg(long, value_name = "FLOAT")]
    orbit_height: Option<f32>,
    /// Vertical drift while orbiting; 0 = level circle.
    #[arg(long, value_name = "FLOAT")]
    orbit_bob: Option<f32>,
    /// Seed for random choices (orbit direction).
    #[arg(long, value_name = "U64")]
    seed: Option<u64>,

    // ---- background (ground plane)
    /// Background luminosity 0..10: 5 = original, 0 = no background surface.
    #[arg(long, value_name = "0..10")]
    bg_lum: Option<f32>,
    /// Background pattern: solid, checker, diamond, brick, triangles, hex, radial, quasicrystal.
    #[arg(long, value_name = "PATTERN")]
    bg_pattern: Option<Pattern>,
    /// Pattern tone spread around the luminosity, 0..1.
    #[arg(long, value_name = "0..1")]
    bg_contrast: Option<f32>,
    /// Tile size in world units (a full-size solid is 2 across).
    #[arg(long, value_name = "FLOAT")]
    bg_scale: Option<f32>,
    /// Constant pattern translation across the floor (x, y), world units/s, e.g. 0.5:0 or -0.2:0.3.
    #[arg(long, value_name = "DX:DY", allow_hyphen_values = true)]
    bg_scroll: Option<String>,
    /// Radius of a circular back-and-forth translation; 0 = off.
    #[arg(long, value_name = "FLOAT")]
    bg_sway: Option<f32>,
    /// Seconds per sway cycle.
    #[arg(long, value_name = "SECS")]
    bg_sway_period: Option<f32>,
    /// Rotate the background about the camera's focal point: off, cw, ccw.
    #[arg(long, value_name = "DIR")]
    bg_rotate: Option<Spin>,
    /// Seconds per background revolution.
    #[arg(long, value_name = "SECS")]
    bg_rotate_period: Option<f32>,
    /// Quasicrystal background: number of plane waves, 3..24 (its rotational symmetry; default 7).
    #[arg(long, value_name = "N")]
    bg_waves: Option<u32>,
    /// Animated backgrounds' flow: the quasicrystal's wave phase speed in radians/s (0 = still,
    /// negative = reverse; default 0.6); rain, ocean, a fractal's Julia set and clouds move in proportion.
    #[arg(long, value_name = "RAD/S", allow_hyphen_values = true)]
    bg_wave_speed: Option<f32>,
    /// Rain background: raindrops rippling at once, 1..48 (default 12).
    #[arg(long, value_name = "N")]
    bg_drops: Option<u32>,
    /// Rain background: distance between ripples, tiles (default 0.9).
    #[arg(long, value_name = "TILES")]
    bg_ripple: Option<f32>,
    /// Rain background: seconds a drop's rings last (default 4.5).
    #[arg(long, value_name = "SECS")]
    bg_drop_life: Option<f32>,
    /// Ocean background: wind direction, degrees (default 30).
    #[arg(long, value_name = "DEG")]
    bg_wind: Option<f32>,
    /// Ocean background: crest sharpness, 0 = plain sine waves (default 0.6).
    #[arg(long, value_name = "FLOAT")]
    bg_chop: Option<f32>,
    /// Fractal background: which fractal: julia, mandelbrot, burningship, newton,
    /// sierpinski (default julia).
    #[arg(long, value_name = "KIND")]
    bg_fractal: Option<FractalKind>,
    /// Fractal background: zoom into it forever, its iterations (detail) growing with the depth.
    #[arg(long)]
    bg_zoom: bool,
    /// Fractal background: how fast the zoom dives, doublings of magnification a minute,
    /// 0.5..60 (default 6).
    #[arg(long, value_name = "PER_MIN")]
    bg_zoom_rate: Option<f32>,
    /// Colour cycling of the floor pattern (any but solid), cycles a minute; negative runs it
    /// backwards (default 0 = off, up to 60).
    #[arg(long, value_name = "PER_MIN", allow_hyphen_values = true)]
    bg_cycle: Option<f32>,
    /// How the floor pattern's colours follow the sound (screensaver with sound on): off, pulse
    /// (its contrast swells with the loudness), beat (loud sounds push the colour cycle on), pitch (the
    /// colours shift with the pitch).
    #[arg(long, value_name = "MODE")]
    bg_sound: Option<FloorSound>,
    /// Fractal background: iterations, more = finer edge detail (default 28; the zoom adds 5 a doubling).
    #[arg(long, value_name = "N")]
    bg_julia_iter: Option<u32>,
    /// Fractal background, Julia set: radius of the circle its constant drifts round (default 0.7885).
    #[arg(long, value_name = "FLOAT")]
    bg_julia_shape: Option<f32>,
    /// Carpet background: scales the squares are cut out at (default 5).
    #[arg(long, value_name = "N")]
    bg_carpet_levels: Option<u32>,
    /// Clouds background: octaves of noise (default 5).
    #[arg(long, value_name = "N")]
    bg_octaves: Option<u32>,
    /// Clouds background: each finer octave's strength, 0.1..0.9 (default 0.5).
    #[arg(long, value_name = "FLOAT")]
    bg_roughness: Option<f32>,
    /// Radial background: sectors round the focal point (default 12).
    #[arg(long, value_name = "N")]
    bg_sectors: Option<u32>,
    /// Triangles background: how many palette tones the triangles take,
    /// 2..8 (default 2; triangles sharing an edge never match).
    #[arg(long, value_name = "N")]
    bg_tri_colors: Option<u32>,
    /// Voronoi background: the dark edges between cells, tiles 0..0.3
    /// (default 0.06; 0 = none).
    #[arg(long, value_name = "TILES")]
    bg_cell_edge: Option<f32>,
    /// Voronoi background: how fast each cell's colour drifts, 0..4
    /// (default 1; 0 = fixed colours).
    #[arg(long, value_name = "X")]
    bg_cell_cycle: Option<f32>,
    /// Polka background: each dot's size across, tiles (default 0.5).
    #[arg(long, value_name = "TILES")]
    bg_dot_size: Option<f32>,
    /// Polka background: distance between neighbouring dots, tiles (default 1).
    #[arg(long, value_name = "TILES")]
    bg_dot_spacing: Option<f32>,
    /// Polka background: how much dot sizes and places vary, 0..1 (default 0).
    #[arg(long, value_name = "FLOAT")]
    bg_dot_variability: Option<f32>,
    /// Polka background: invert the dots on one side of a line through the centre.
    #[arg(long)]
    bg_invert_half: bool,
    /// Space heater: render on the GPU through Vulkan (builds with the `gpu`
    /// feature; the CPU renders when there is no Vulkan 1.1 GPU).
    #[arg(long)]
    gpu: bool,
}

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("platomon: {msg}");
    std::process::exit(2);
}

fn apply_cli(cfg: &mut Config, cli: &Cli) -> Result<(), String> {
    macro_rules! set {
        ($($f:ident),*) => { $( if let Some(v) = cli.$f.clone() { cfg.$f = v; } )* };
    }
    set!(spp, bounces, fps_min, fps_max, ramp, char_aspect, aspect, aspect_mode, camera, orbit_period, orbit_dir, orbit_bob);
    set!(bg_lum, bg_pattern, bg_contrast, bg_scale, bg_sway, bg_sway_period, bg_rotate, bg_rotate_period, bg_waves, bg_wave_speed, bg_drops);
    set!(bg_ripple, bg_drop_life, bg_wind, bg_chop, bg_julia_iter, bg_julia_shape, bg_carpet_levels, bg_octaves, bg_roughness, bg_sectors, bg_tri_colors, bg_cell_edge, bg_cell_cycle);
    set!(bg_dot_size, bg_dot_spacing, bg_dot_variability, bg_fractal, bg_zoom_rate, bg_cycle, bg_sound);
    set!(legend_size, legend_opacity, legend_pos, tag_place);
    set!(color, color_by, bg_color, layout, ordering, spacing, focus_zoom, focus_tau, camera_fov, explode_radius);
    set!(distance_scale, orbit_center, orbit_velocity, orbit_inclination, orbit_eccentricity, orbit_variation);
    set!(bounce_mode, bounce_height, bounce_period, bounce_offset, bounce_response);
    set!(solar_planet_inner, solar_planet_outer, solar_moon);
    if let Some(n) = &cli.colors {
        cfg.colors = n.parse().unwrap_or(color::DEFAULT_COLORS);
    }
    if cfg.color_by == ColorBy::Sound {
        return Err("--color-by sound needs the output-device meter: screensaver only".into());
    }
    if cli.color_reverse {
        cfg.color_reverse = true;
    }
    if cli.auto_distance {
        cfg.auto_distance = true;
    }
    if cli.tag_fixed_length {
        cfg.tag_fixed_len = true;
    }
    if cli.bg_invert_half {
        cfg.bg_invert_half = true;
    }
    if cli.bg_zoom {
        cfg.bg_zoom = true;
    }
    if cli.gpu {
        cfg.gpu = true;
    }
    if let Some(n) = cli.dyn_lights {
        cfg.dyn_lights = n;
    }
    if let Some(m) = cli.light_motion {
        cfg.dyn_motion = m;
    }
    if let Some(p) = &cli.light_colors {
        cfg.dyn_palette = p.trim().to_string();
    }
    if let Some(s) = cli.light_style {
        cfg.dyn_style = s;
    }
    if let Some(i) = cli.light_intensity {
        cfg.dyn_intensity = i;
    }
    if cli.far_ground {
        cfg.far_ground = true;
    }
    if cli.solar_sun {
        cfg.solar_sun = true;
    }
    if cli.no_floor_clearance {
        cfg.floor_clearance = false;
    }
    // Choosing a colour source (or reversing) without a gradient picks a default one.
    if (cli.color_by.is_some() || cli.color_reverse) && cli.color.is_none() && cfg.color.trim() == "off" {
        cfg.color = platomon::color::default_for(cfg.color_by).to_string();
    }
    if cli.legend || cli.legend_size.is_some() || cli.legend_opacity.is_some() || cli.legend_pos.is_some() {
        cfg.legend = true;
    }
    if cli.wireframe {
        cfg.wireframe = true;
    }
    if cli.tags {
        cfg.tags = true;
    }
    if cli.tag_blocks {
        cfg.tag_blocks = true;
    }
    if let Some(c) = &cli.tag_color {
        c.parse::<platomon::color::TagColor>().map_err(|e| format!("--tag-color: {e}"))?;
        cfg.tag_color = c.clone();
    }
    if cli.fps_invert {
        cfg.fps_invert = true;
    }
    if let Some(s) = &cli.bg_scroll {
        cfg.bg_scroll = parse_vec2(s).map_err(|e| format!("--bg-scroll: {e}"))?;
    }
    if cli.orbit_radius.is_some() {
        cfg.orbit_radius = cli.orbit_radius;
    }
    if cli.orbit_height.is_some() {
        cfg.orbit_height = cli.orbit_height;
    }
    if cli.seed.is_some() {
        cfg.seed = cli.seed;
    }
    if let Some(show) = &cli.show {
        cfg.show = show.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    }
    for a in &cli.solid {
        let (k, v) = split_assignment(a).map_err(|e| format!("--solid: {e}"))?;
        cfg.solids.insert(k, v);
    }
    for a in &cli.ring {
        let (k, v) = split_assignment(a).map_err(|e| format!("--ring: {e}"))?;
        let n: u32 = v.parse().map_err(|_| format!("--ring {a}: ring must be a number 0..=15"))?;
        if n > 15 {
            return Err(format!("--ring {a}: ring must be 0..=15"));
        }
        cfg.rings.insert(k, n);
    }
    if !cli.bind.is_empty() {
        cfg.bindings = cli.bind.iter().map(|s| s.trim().to_string()).collect();
    }
    if let Some(p) = cli.delta_period {
        cfg.delta_period = p;
    }
    if cli.split_cpu {
        cfg.split_cpu = true;
    }
    if let Some(c) = cli.curvature {
        cfg.curvature = c;
    }
    if let Some(t) = cli.truncation {
        cfg.truncation = t;
    }
    if cli.stats {
        cfg.show_stats = true;
    }
    Ok(())
}

fn main() {
    let cli = Cli::parse();
    let mut cfg = Config::load(cli.config.as_deref()).unwrap_or_else(|e| fail(e));
    apply_cli(&mut cfg, &cli).unwrap_or_else(|e| fail(e));
    cfg.sanitize();

    if let Some(what) = cli.list {
        list(what);
        return;
    }
    if cli.print_config {
        print!("{}", cfg.to_toml());
        return;
    }
    let slots = cfg.resolve_slots().unwrap_or_else(|e| fail(e));
    let ratio = aspect::parse_aspect(&cfg.aspect).unwrap_or_else(|e| fail(e));

    if let Some(spec) = &cli.snapshot {
        let Some((w, h)) = spec.split_once(['x', 'X']).and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
        else {
            fail("--snapshot expects COLSxROWS, e.g. 120x40");
        };
        println!("{}", snapshot(&cfg, &slots, ratio, (w, h), cli.snapshot_time));
        return;
    }
    let cmap = cfg.color_map().unwrap_or_else(|e| fail(format!("--color: {e}")));

    let perf = match cli.perf_log.as_deref().map(PerfLog::create).transpose() {
        Ok(p) => p,
        Err(e) => fail(format!("--perf-log: {e}")),
    };
    setup_console(&cli, &mut cfg);
    let flags = RunFlags {
        exit_on_input: cli.exit_on_input,
        console_fullscreen: cli.console_fullscreen,
        wake_log: cli.wake_log.clone(),
    };
    if let Err(e) = run(&cfg, &slots, ratio, perf, cmap.as_ref(), flags) {
        restore_terminal();
        eprintln!("platomon: {e}");
        std::process::exit(1);
    }
}

/// Screensaver switches for the run loop.
#[derive(Debug, Clone)]
struct RunFlags {
    exit_on_input: bool,
    console_fullscreen: bool,
    wake_log: Option<PathBuf>,
}

/// `--console-font` / `--console-fullscreen` (Windows console only). The cell
/// aspect of the new font replaces the configured one unless `--char-aspect`
/// was given.
fn setup_console(cli: &Cli, cfg: &mut Config) {
    if cli.console_font.is_none() && !cli.console_fullscreen {
        return;
    }
    #[cfg(windows)]
    {
        let font = cli
            .console_font
            .as_deref()
            .map(|s| platomon::winconsole::parse_font(s).unwrap_or_else(|e| fail(format!("--console-font: {e}"))));
        let measured = platomon::winconsole::setup(font.as_ref().map(|(f, h)| (f.as_str(), *h)), cli.console_fullscreen);
        if let Some(a) = measured
            && cli.char_aspect.is_none()
        {
            cfg.char_aspect = a.clamp(0.1, 4.0);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = cfg;
        eprintln!("platomon: --console-font / --console-fullscreen only apply to the Windows console; ignored");
    }
}

// ------------------------------------------------------------------ --list

fn list(what: ListWhat) {
    match what {
        ListWhat::Solids => {
            println!("{:<26} {:>5} {:>8}  family", "SOLID", "FACES", "VERTICES");
            for (i, k) in SolidKind::ALL.iter().enumerate() {
                let p = Polyhedron::new(*k);
                let family = match i {
                    0..=4 => "Platonic",
                    13 | 14 => "Catalan",
                    _ => "Archimedean",
                };
                // (the truncated ones are also their parent at a truncation)
                let made = k.truncation_of().map_or_else(String::new, |(parent, t)| format!(" (= {} at --truncation {t:.2})", parent.id()));
                println!("{:<26} {:>5} {:>8}  {family}{made}", k.id(), p.face_planes().len(), p.vertices().len());
            }
        }
        ListWhat::Metrics => {
            println!("{:<18} {:<24} {:<42} SPIN", "METRIC", "DEFAULT SOLID", "SCALE");
            for k in MetricKind::ALL {
                let (scale, spin) = k.describe();
                let id = if k.has_instance() { format!("{}[:NAME]", k.id()) } else { k.id().to_string() };
                println!("{:<18} {:<24} {:<42} {spin}", id, k.default_solid().id(), scale);
            }
            println!("\nNAME: see --list sensors. Without NAME the busiest instance is used.");
        }
        ListWhat::Patterns => {
            println!("{:<13} DESCRIPTION", "PATTERN");
            for p in Pattern::ALL {
                println!("{:<13} {}", p.id(), p.describe());
            }
            println!("\nTiles alternate around --bg-lum by --bg-contrast; --bg-scale sets tile size (the quasicrystal's wavelength).");
            let kinds: Vec<String> = FractalKind::ALL.iter().map(|k| format!("{} ({})", k.id(), k.label())).collect();
            println!("Fractals (--bg-fractal): {}.", kinds.join(", "));
        }
        ListWhat::Gradients => {
            println!("{:<9} {:<32} DESCRIPTION", "GRADIENT", "SWATCH (32 colours)");
            for (id, desc, stops) in color::PRESETS {
                let g = Gradient::from_stops(stops);
                let mut bar = String::new();
                for i in 0..32 {
                    color::push_sgr(&mut bar, g.sample(i as f32 / 31.0, 1.0));
                    bar.push('█');
                }
                color::push_sgr(&mut bar, color::NONE);
                println!("{id:<9} {bar} {desc}");
            }
            println!("\nOr 2+ hex stops, dark/idle first: --color \"#000:#f80:#fff\". --color-reverse flips any gradient.");
        }
        ListWhat::Aspects => {
            println!("{:<8} {:>11}  RATIO", "PRESET", "RESOLUTION");
            for (id, w, h) in PRESETS {
                let res = if id == "square" { "-".to_string() } else { format!("{w}x{h}") };
                println!("{id:<8} {res:>11}  {:.3}", w as f32 / h as f32);
            }
            println!("\nAlso: fill (default) or any W:H, e.g. --aspect 21:9");
        }
        ListWhat::Sensors => {
            let (daemon, catalog, sample) = platomon::collector::probe().unwrap_or_else(|e| fail(format!("no metrics: {e}")));
            let m = from_wire(&catalog, &sample.readings);
            println!("From: {daemon}");
            for s in &catalog.sources {
                println!("  {}{}", s.name, if s.working { String::new() } else { format!(": {}", s.note) });
            }
            println!("\nCPU: {}", m.cpu_total.map_or("n/a".into(), |c| format!("{c:.0}%")));
            let cores: Vec<String> = m.cpu_cores.iter().map(|c| format!("{c:.0}")).collect();
            println!("Cores (use with cpu:N, or --split-cpu): {} [{}%]", cores.len(), cores.join(" "));
            println!("GPU: {}", m.gpu_util.map_or("n/a".into(), |g| format!("{g:.0}%")));
            if m.gpus.len() > 1 {
                for g in &m.gpus {
                    println!("  {:<40} {}", g.name, g.util.map_or("n/a".into(), |u| format!("{u:.0}%")));
                }
            }
            let s = &m.sensors;
            let val = |v: Option<f32>, unit: &str, digits: usize| v.map_or("n/a".into(), |v| format!("{v:.digits$} {unit}"));
            println!("\nSensors:");
            println!("  cpu-temp {:>10}   gpu-temp {:>10}", val(s.cpu_temp, "\u{b0}C", 0), val(s.gpu_temp, "\u{b0}C", 0));
            println!("  cpu-freq {:>10}   gpu-freq {:>10}", val(s.cpu_clock, "MHz", 0), val(s.gpu_clock, "MHz", 0));
            println!("  cpu-volt {:>10}   gpu-volt {:>10}", val(s.cpu_volt, "V", 3), val(s.gpu_volt, "V", 3));
            if cfg!(windows) && (s.cpu_volt.is_none() || s.cpu_temp.is_none()) {
                println!("  (on Windows the CPU's temperature and voltage come from platomon-service, or from");
                println!("   LibreHardwareMonitor or OpenHardwareMonitor while it runs)");
            }
            println!("\nDisks (use with disk-dev:NAME and disk-temp:NAME):");
            if m.disks.is_empty() {
                println!("  none with I/O counters (disk-dev will show n/a)");
            }
            for d in &m.disks {
                let alt = d.alt.as_deref().map(|a| format!("  [{a}]")).unwrap_or_default();
                let temp = d.temp.map_or(String::new(), |t| format!("  {t:.0} \u{b0}C"));
                println!("  {:<24}{alt:<14} r{:>8.2} w{:>8.2} MB/s{temp}", d.name, d.a_bps / 1e6, d.b_bps / 1e6);
            }
            println!("\nNetwork adapters (use with nic:NAME):");
            if m.nics.is_empty() {
                println!("  none");
            }
            for n in &m.nics {
                println!("  {:<38} ↓{:>8.2} ↑{:>8.2} MB/s", n.name, n.a_bps / 1e6, n.b_bps / 1e6);
            }
        }
    }
}

// ------------------------------------------------------------------ setup helpers

fn anim_params(cfg: &Config) -> AnimParams {
    AnimParams { min_scale: cfg.min_scale, max_scale: cfg.max_scale, idle_spin: cfg.idle_spin, max_spin: cfg.max_spin }
}

fn camera_params(cfg: &Config) -> CameraParams {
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

fn build_scene(cfg: &Config, slots: &[SlotSpec]) -> Scene {
    let mut scene = Scene::arranged(&layouts(slots), &anim_params(cfg), &camera_params(cfg), &cfg.arrangement(slots))
        .with_ground(&cfg.ground_params());
    scene.set_dynamic_lights(cfg.dyn_lights as usize, cfg.dyn_motion, &cfg.dyn_light_colors(), cfg.seed.unwrap_or(0));
    scene.dyn_lights.set_look(cfg.dyn_style, cfg.dyn_intensity);
    scene.set_expansion_radius(cfg.explode_radius);
    scene
}

fn render_settings(cfg: &Config, ratio: Option<f32>) -> RenderSettings {
    RenderSettings {
        spp: cfg.spp,
        trace: TraceSettings { bounces: cfg.bounces, max_steps: cfg.max_steps, max_dist: cfg.max_dist, ..TraceSettings::default() }
            .with_far_ground(cfg.far_ground),
        char_aspect: cfg.char_aspect,
        fit_aspect: ratio,
    }
}

fn layouts(slots: &[SlotSpec]) -> Vec<SlotLayout> {
    slots.iter().map(|s| SlotLayout { solid: s.solid, ring: s.ring }).collect()
}

/// One frame with every slot at a fixed demo level.
fn snapshot(cfg: &Config, slots: &[SlotSpec], ratio: Option<f32>, (w, h): (usize, usize), secs: f32) -> String {
    let anim = anim_params(cfg);
    let cmap = cfg.color_map().unwrap_or_else(|e| fail(format!("--color: {e}")));
    let mut scene = build_scene(cfg, slots);
    let levels = [0.7, 0.5, 0.3, 0.9, 0.0, 0.6, 0.4, 0.8];
    let ch: Vec<Channel> = (0..slots.len())
        .map(|i| {
            let l = levels[i % levels.len()];
            Channel { available: true, level: l, spin_y: l, spin_x: 0.2, activity: l }
        })
        .collect();
    // Curvature and truncation: fixed, or from their inputs at the
    // snapshot's made-up level.
    for (i, (s, c)) in slots.iter().zip(&ch).enumerate() {
        scene.set_curvature(i, s.curvature_at(c.level));
        scene.set_truncation(i, s.truncation_at(c.level));
    }
    // Step in ≤0.1 s increments, the way the live loop would.
    let secs = if secs.is_finite() { secs.clamp(0.0, 86_400.0) } else { 0.3 };
    let steps = (secs / 0.1).ceil().max(1.0) as usize;
    for _ in 0..steps {
        scene.update(&ch, &anim, secs / steps as f32);
    }
    let vp = aspect::viewport(w, h, ratio, cfg.aspect_mode, cfg.char_aspect);
    let ramp = Ramp::new(&cfg.ramp);
    let mut r = AnyRenderer::new(cfg.gpu);
    if let Some(why) = r.gpu_problem() {
        eprintln!("platomon: --gpu: {why}; rendering on the CPU");
    }
    let t = std::time::Instant::now();
    r.render(&scene, vp.w, vp.h, &render_settings(cfg, ratio), cfg.exposure, ramp.len());
    if cfg.gpu {
        let on = r.gpu_name().filter(|_| r.on_gpu()).map_or_else(|| "the CPU".to_string(), |n| n.to_string());
        eprintln!("platomon: --gpu: {}x{} rendered on {on} in {:.2} ms", vp.w, vp.h, t.elapsed().as_secs_f64() * 1e3);
    }
    let labels: Vec<String> =
        slots.iter().zip(&ch).map(|(s, c)| format!("{} {:.0}%", s.metric.key().to_uppercase(), c.level * 100.0)).collect();
    let legend = cfg.legend_params();
    let opt = OverlayOptions {
        wireframe: cfg.wireframe,
        legend: cfg.legend.then_some(&legend),
        labels: &labels,
        char_aspect: cfg.char_aspect,
        ramp: &ramp,
        exposure: cfg.exposure,
        color: cmap.as_ref(),
        levels: &{
            let mut v = Vec::new();
            scene.color_values(cfg.color_by, &ch, &mut v);
            v
        },
        halo: None,
        halo_factors: &[],
        halo_color: cfg.halo_color,
        tags: cfg.tags,
        tag_labels: &labels,
        tag_ink: cfg.tag_ink(cmap.as_ref()),
        tag_scale: cfg.tag_blocks as u8,
        tag_place: cfg.tag_place,
        tag_font: platomon::overlay::TagFont::Strokes,
        tag_fixed: cfg.tag_fixed_len,
    };
    let mut overlays = Overlays::new(&scene);
    let mut s = String::new();
    if let Some(view) = r.view() {
        let cells = overlays.compose(&view, vp.w, vp.h, &scene, &opt);
        let colors = cells.colors;
        ascii::compose_plain(cells.chars, colors, vp.w, vp.h, &mut s);
    }
    s
}

/// Legend labels from live readings (compact for block letters).
fn legend_labels(readings: &[&Reading], size: u8, out: &mut Vec<String>) {
    out.clear();
    out.extend(readings.iter().map(|r| if size >= 3 { ui::short_label(r) } else { ui::segment(r) }));
}

// ------------------------------------------------------------------ terminal

/// Mouse capture is only switched on for `--exit-on-input`.
static MOUSE_CAPTURE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn restore_terminal() {
    let mut out = io::stdout();
    if MOUSE_CAPTURE.swap(false, std::sync::atomic::Ordering::SeqCst) {
        let _ = execute!(out, event::DisableMouseCapture);
    }
    let _ = execute!(
        out,
        crossterm::style::ResetColor,
        terminal::EnableLineWrap,
        cursor::Show,
        terminal::LeaveAlternateScreen
    );
    let _ = terminal::disable_raw_mode();
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter(mouse: bool) -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let guard = Self; // restores even if the next line fails
        execute!(
            io::stdout(),
            terminal::EnterAlternateScreen,
            cursor::Hide,
            terminal::DisableLineWrap,
            terminal::Clear(terminal::ClearType::All)
        )?;
        if mouse {
            MOUSE_CAPTURE.store(true, std::sync::atomic::Ordering::SeqCst);
            execute!(io::stdout(), event::EnableMouseCapture)?;
        }
        Ok(guard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// Restore the terminal before the panic message is printed. The collector
/// thread catches its own panics, so it is left alone; anything else
/// (main, rayon workers) is fatal.
fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() == Some("platomon-collector") {
            return;
        }
        restore_terminal();
        default(info);
    }));
}

// ------------------------------------------------------------------ main loop

/// One frame's timings for [`PerfLog`].
struct PerfSample {
    /// Render + ASCII compose, seconds.
    render: f32,
    /// Write + flush to the terminal, seconds.
    write: f32,
    bytes: usize,
    /// Time spent waiting for the frame deadline (sleep + spin + input), seconds.
    wait: f32,
    /// How far past the deadline the wait actually ended, seconds.
    late: f32,
    achieved: f32,
    target: f32,
    quality: u8,
}

/// Once-per-second CSV of what the frame loop is doing.
struct PerfLog {
    out: io::BufWriter<std::fs::File>,
    start: Instant,
    window: Instant,
    frames: u32,
    render_sum: f32,
    render_max: f32,
    write_sum: f32,
    bytes_sum: usize,
    wait_sum: f32,
    late_sum: f32,
    late_max: f32,
}

impl PerfLog {
    fn create(path: &std::path::Path) -> io::Result<Self> {
        let mut out = io::BufWriter::new(std::fs::File::create(path)?);
        writeln!(
            out,
            "t_s,frames,achieved_fps,target_fps,quality,render_ms_avg,render_ms_max,write_ms_avg,wait_ms_avg,late_ms_avg,late_ms_max,kb_per_frame,cols,rows,solids"
        )?;
        out.flush()?;
        let now = Instant::now();
        Ok(Self {
            out,
            start: now,
            window: now,
            frames: 0,
            render_sum: 0.0,
            render_max: 0.0,
            write_sum: 0.0,
            bytes_sum: 0,
            wait_sum: 0.0,
            late_sum: 0.0,
            late_max: 0.0,
        })
    }

    fn frame(&mut self, s: &PerfSample, cols: u16, rows: u16, solids: usize) {
        self.frames += 1;
        self.render_sum += s.render;
        self.render_max = self.render_max.max(s.render);
        self.write_sum += s.write;
        self.bytes_sum += s.bytes;
        self.wait_sum += s.wait;
        self.late_sum += s.late;
        self.late_max = self.late_max.max(s.late);
        if self.window.elapsed() >= Duration::from_secs(1) {
            let n = self.frames as f32;
            let _ = writeln!(
                self.out,
                "{:.1},{},{:.1},{:.1},{},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.1},{},{},{}",
                self.start.elapsed().as_secs_f32(),
                self.frames,
                s.achieved,
                s.target,
                s.quality,
                1000.0 * self.render_sum / n,
                1000.0 * self.render_max,
                1000.0 * self.write_sum / n,
                1000.0 * self.wait_sum / n,
                1000.0 * self.late_sum / n,
                1000.0 * self.late_max,
                self.bytes_sum as f32 / n / 1024.0,
                cols,
                rows,
                solids
            );
            let _ = self.out.flush();
            self.window = Instant::now();
            self.frames = 0;
            self.render_sum = 0.0;
            self.render_max = 0.0;
            self.write_sum = 0.0;
            self.bytes_sum = 0;
            self.wait_sum = 0.0;
            self.late_sum = 0.0;
            self.late_max = 0.0;
        }
    }
}

fn run(
    cfg: &Config,
    slots: &[SlotSpec],
    ratio: Option<f32>,
    mut perf: Option<PerfLog>,
    cmap: Option<&ColorMap>,
    flags: RunFlags,
) -> io::Result<()> {
    let exit_on_input = flags.exit_on_input;
    install_panic_hook();
    let collector = Collector::spawn(cfg.poll_hz);
    let _guard = TerminalGuard::enter(exit_on_input)?;
    let mut out = io::stdout().lock();
    let mut watch = exit_on_input.then(ui::InputWatch::new);
    // Fullscreen console: pin the window again once the alternate screen is
    // up and twice more while the console host settles.
    let started = Instant::now();
    let mut repins: &[f32] = if flags.console_fullscreen { &[0.0, 0.5, 1.5] } else { &[] };

    let (mut cols, mut rows) = terminal::size()?;
    let mut show_stats = cfg.show_stats;
    let mut need_clear = true;

    let anim = anim_params(cfg);
    let base = render_settings(cfg, ratio);
    let ramp = Ramp::new(&cfg.ramp);
    // each solid's inputs, over the distinct metrics they read
    let mut drives = Drives::new(&SlotSpec::drives(slots), cfg.delta_period);

    let mut scene = build_scene(cfg, slots);
    let mut metrics = MetricsState::new(cfg, drives.sources());
    let mut levels: Vec<f32> = Vec::new();
    let weights = drives.weights(&cfg.weights);
    let mut fps = FrameClock::new(cfg.fps_min, cfg.fps_max, cfg.fps_curve, cfg.fps_slew).inverted(cfg.fps_invert);
    let mut renderer = AnyRenderer::new(cfg.gpu);
    let mut governor = QualityGovernor::default();
    let mut frame = String::with_capacity(cols as usize * rows as usize * 2 + 1024);
    let mut overlays = Overlays::new(&scene);
    let legend = cfg.legend_params();
    let mut show_legend = cfg.legend;
    let mut wireframe = cfg.wireframe;
    let mut tags = cfg.tags;
    let tag_ink = cfg.tag_ink(cmap);
    let mut labels: Vec<String> = Vec::new();
    let mut tag_labels: Vec<String> = Vec::new();
    // F1: the debug panel, and the timings it shows.
    let mut show_debug = false;
    let (mut t_render, mut t_compose, mut t_write, mut t_late) = (Avg::default(), Avg::default(), Avg::default(), Avg::default());
    let (mut frames, mut last_bytes) = (0u64, 0usize);
    let (mut dbg_chars, mut dbg_colors): (Vec<char>, Vec<u32>) = (Vec::new(), Vec::new());

    loop {
        // Wait for the frame deadline, staying responsive to input. Input is
        // polled without blocking: a blocking `event::poll(timeout)` rounds up
        // to the OS timer tick (15.6 ms on Windows), capping fps at ~64, while
        // `thread::sleep` uses a high-resolution timer.
        let deadline = fps.next_deadline();
        let wait_start = Instant::now();
        loop {
            while event::poll(Duration::ZERO)? {
                let ev = event::read()?;
                if let Some(w) = watch.as_mut()
                    && w.wakes(&ev)
                {
                    if let Some(p) = &flags.wake_log {
                        let _ = std::fs::write(
                            p,
                            format!("woke after {:.2} s by {ev:?}\n", started.elapsed().as_secs_f32()),
                        );
                    }
                    return Ok(());
                }
                match ui::map_event(&ev) {
                    Action::Quit => return Ok(()),
                    Action::ToggleStats => {
                        show_stats = !show_stats;
                        need_clear = true;
                    }
                    Action::ToggleLegend => show_legend = !show_legend,
                    Action::ToggleWireframe => wireframe = !wireframe,
                    Action::ToggleTags => tags = !tags,
                    Action::ToggleDebug => {
                        show_debug = !show_debug;
                        for a in [&mut t_render, &mut t_compose, &mut t_write, &mut t_late] {
                            a.reset_peak();
                        }
                    }
                    Action::Resize(w, h) => {
                        (cols, rows) = (w, h);
                        need_clear = true;
                    }
                    Action::None => {}
                }
            }
            let now = Instant::now();
            if now + SPIN_MARGIN >= deadline {
                break;
            }
            std::thread::sleep((deadline - SPIN_MARGIN - now).min(INPUT_SLICE));
        }
        clock::spin_until(deadline);
        let woke = Instant::now();
        let wait_secs = woke.duration_since(wait_start).as_secs_f32();
        let late_secs = woke.saturating_duration_since(deadline).as_secs_f32();

        // Resize events are not delivered by every terminal (e.g. some ConPTY
        // hosts), so also poll the size; a change triggers a full clear.
        if let Ok(size) = terminal::size()
            && size != (cols, rows)
        {
            (cols, rows) = size;
            need_clear = true;
        }

        if let Some((&at, rest)) = repins.split_first()
            && started.elapsed().as_secs_f32() >= at
        {
            repins = rest;
            #[cfg(windows)]
            platomon::winconsole::repin();
            need_clear = true;
            // The window just moved under the pointer: not user input.
            if let Some(w) = watch.as_mut() {
                w.rearm();
            }
        }

        let dt = fps.begin_frame();
        if let Some(raw) = collector.latest() {
            metrics.ingest(&raw);
        }
        metrics.tick(dt);
        drives.tick(&metrics, dt);
        let channels = drives.channels();
        fps.update_target(activity_score(channels, &weights), dt);
        // shape, curvature and truncation: each glides to its setting
        for (i, k) in drives.shapes().enumerate() {
            scene.aim_kind(i, k);
        }
        for (i, &c) in drives.curvatures().iter().enumerate() {
            scene.aim_curvature(i, c);
        }
        for (i, &t) in drives.truncations().iter().enumerate() {
            scene.aim_truncation(i, t);
        }
        for (i, &e) in drives.expansions().iter().enumerate() {
            scene.aim_expansion(i, e);
        }
        scene.update(channels, &anim, dt);
        scene.color_values(cfg.color_by, drives.color_channels(), &mut levels);

        let area_h = (rows as usize).saturating_sub(show_stats as usize);
        let vp = aspect::viewport(cols as usize, area_h, ratio, cfg.aspect_mode, cfg.char_aspect);
        let settings = if cfg.adaptive_quality { governor.apply(base) } else { base };

        let t0 = Instant::now();
        renderer.render(&scene, vp.w, vp.h, &settings, cfg.exposure, ramp.len());
        t_render.push(t0.elapsed().as_secs_f32());
        let tc = Instant::now();
        let stats_text = show_stats.then(|| {
            let extra = if governor.level() > 0 { format!(" | q-{}", governor.level()) } else { String::new() };
            let extra = extra + collector.warning();
            ui::stats_line_fit(&metrics.readings(), fps.achieved_fps(), fps.target_fps(), &extra, cols as usize)
        });
        let stats = stats_text.as_deref().map(|text| StatsLine { text, row: area_h, width: cols as usize });
        // per solid (every solid has at least one input)
        let readings: Vec<&Reading> = drives.readings(&metrics).into_iter().flatten().collect();
        if show_legend {
            legend_labels(&readings, legend.size, &mut labels);
        }
        if tags {
            tag_labels.clear();
            tag_labels.extend(readings.iter().map(|r| ui::short_label(r)));
        }
        let opt = OverlayOptions {
            wireframe,
            legend: show_legend.then_some(&legend),
            labels: &labels,
            char_aspect: cfg.char_aspect,
            ramp: &ramp,
            exposure: cfg.exposure,
            color: cmap,
            levels: &levels,
            halo: None,
            halo_factors: &[],
            halo_color: cfg.halo_color,
            tags,
            tag_labels: &tag_labels,
            tag_ink,
            tag_scale: cfg.tag_blocks as u8,
            tag_place: cfg.tag_place,
            tag_font: platomon::overlay::TagFont::Strokes,
            tag_fixed: cfg.tag_fixed_len,
        };
        if let Some(view) = renderer.view() {
            let cells = overlays.compose(&view, vp.w, vp.h, &scene, &opt);
            if show_debug {
                let mut p = DebugPanel::new();
                debug::program_rows(&mut p, started, frames);
                p.row("metrics", collector.source().unwrap_or_else(|e| e));
                p.section("frame")
                    .row(
                        "fps",
                        format!(
                            "{:.1} achieved, target {:.1} (range {}-{}{})",
                            fps.achieved_fps(),
                            fps.target_fps(),
                            cfg.fps_min,
                            cfg.fps_max,
                            if cfg.fps_invert { ", inverted" } else { "" }
                        ),
                    )
                    .row("grid", format!("{}x{} cells in a {cols}x{rows} terminal", vp.w, vp.h))
                    .row("render", t_render.ms())
                    .row("compose", t_compose.ms())
                    .row("write", format!("{} ({} KB a frame)", t_write.ms(), last_bytes / 1024))
                    .row("late wake", t_late.ms());
                debug::renderer_rows(&mut p, cfg, &renderer, &governor, &base, &settings);
                debug::scene_rows(&mut p, cfg, &scene);
                let lines = p.boxed(vp.w / 2, vp.h);
                dbg_chars.clear();
                dbg_chars.extend_from_slice(cells.chars);
                dbg_colors.clear();
                if let Some(c) = cells.colors {
                    dbg_colors.extend_from_slice(c);
                }
                let has_colors = cells.colors.is_some();
                debug::stamp(&lines, &mut dbg_chars, has_colors.then_some(&mut dbg_colors[..]), vp.w, vp.h, color::NONE);
                ascii::compose_terminal(&dbg_chars, has_colors.then_some(&dbg_colors[..]), &vp, (cols as usize, area_h), stats, &mut frame);
            } else {
                let colors = cells.colors;
                ascii::compose_terminal(cells.chars, colors, &vp, (cols as usize, area_h), stats, &mut frame);
            }
        }
        t_compose.push(tc.elapsed().as_secs_f32());
        let render_secs = t0.elapsed().as_secs_f32();

        if need_clear {
            // Belt and braces: the frame already overwrites every cell.
            frame.insert_str(0, "\x1b[2J");
            need_clear = false;
        }
        let tw = Instant::now();
        out.write_all(frame.as_bytes())?;
        out.flush()?;
        let write_secs = tw.elapsed().as_secs_f32();
        t_write.push(write_secs);
        t_late.push(late_secs);
        last_bytes = frame.len();
        frames += 1;

        governor.update(render_secs, fps.target_fps(), dt);
        if let Some(p) = perf.as_mut() {
            let s = PerfSample {
                render: render_secs,
                write: write_secs,
                bytes: frame.len(),
                wait: wait_secs,
                late: late_secs,
                achieved: fps.achieved_fps(),
                target: fps.target_fps(),
                quality: governor.level(),
            };
            p.frame(&s, cols, rows, slots.len());
        }
    }
}
