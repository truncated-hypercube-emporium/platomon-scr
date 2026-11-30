//! Dynamic lights: up to [`MAX_DYN_LIGHTS`] small coloured lights moving
//! among the solids (wandering at random, hopping like pogo sticks, or
//! orbiting, trailing or leading a solid each). They light what the camera
//! sees first (no bounces), with shadows, and tint it their colour; a camera
//! ray that meets one sees its glow. A solid with a light inside it doesn't
//! block that light.

use glam::Vec3A;
use std::f32::consts::TAU;

/// Most dynamic lights.
pub const MAX_DYN_LIGHTS: usize = 10;
/// A dynamic light's radius, world units.
pub const DYN_RADIUS: f32 = 0.14;
/// A dynamic light's radiance: from 2.5 units away it lights a surface
/// facing it about a third as brightly as the scene's main light.
pub const DYN_EMISSION: f32 = 160.0;

/// Light intensity range: the lights' radiance as a multiple of
/// [`DYN_EMISSION`]. Light falls off with the square of distance, so x4
/// lights a surface twice as far away as brightly.
pub const INTENSITY_RANGE: (f32, f32) = (1.0, 15.0);

/// How a dynamic light itself looks to the camera (what it lights is the
/// same either way).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LightStyle {
    /// A soft radial glow, brightest at the light and fading out, reaching
    /// further the brighter the light.
    Gradient,
    /// A solid disc: the light's sphere at its full radiance.
    #[default]
    Circle,
    /// Not drawn: only its light shows.
    Invisible,
}

impl LightStyle {
    pub const ALL: [LightStyle; 3] = [LightStyle::Gradient, LightStyle::Circle, LightStyle::Invisible];

    pub fn id(self) -> &'static str {
        match self {
            LightStyle::Gradient => "gradient",
            LightStyle::Circle => "circle",
            LightStyle::Invisible => "invisible",
        }
    }

    /// The renderers' number for it (the GPU's too).
    pub fn code(self) -> u32 {
        match self {
            LightStyle::Gradient => 0,
            LightStyle::Circle => 1,
            LightStyle::Invisible => 2,
        }
    }
}

impl std::str::FromStr for LightStyle {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|m| m.id() == s).ok_or_else(|| format!("unknown light style '{s}' (gradient|circle|invisible)"))
    }
}

/// Gradient style: how far out the glow reaches, in light radii, at
/// [`DYN_EMISSION`] (the 4th root of the radiance's multiple further at
/// more: x16 reaches twice as far).
pub const GLOW_REACH: f32 = 10.0;
/// Gradient style: the whole glow's size (its bright core and its reach).
pub const GLOW_SIZE: f32 = 0.2;

/// Gradient style: the glow a camera ray passing `b` from the centre of a
/// light of radius `r` and radiance `e` sees: the full radiance within its
/// core (the light shrunk by [`GLOW_SIZE`]), falling with the 4th power of
/// the distance outside it and faded to nothing at its reach.
pub fn glow(b: f32, r: f32, e: f32) -> f32 {
    let r = r * GLOW_SIZE;
    let reach = r * GLOW_REACH * (e / DYN_EMISSION).max(0.0).sqrt().sqrt();
    // (a NaN distance glows nothing)
    if b.is_nan() || b >= reach || r <= 0.0 {
        return 0.0;
    }
    let q = r * r / (b * b).max(r * r);
    e * q * q * (1.0 - b / reach)
}

/// Light reactivity: the share of its radiance a light keeps in silence
/// (loud sound brings it to the full intensity).
pub const REACT_FLOOR: f32 = 0.15;

/// Light reactivity: the colour for a sound's place on the spectrum, 0
/// (bass) red through yellow, green, cyan and blue to violet (1, treble),
/// moved `shift` (turns of hue) for each light's own shade.
pub fn pitch_color(place: f32, shift: f32) -> [f32; 3] {
    let p = if place.is_finite() { place.clamp(0.0, 1.0) } else { 0.0 };
    let h = (p * 0.8 + shift).rem_euclid(1.0) * 6.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    match h as u32 {
        0 => [1.0, x, 0.0],
        1 => [x, 1.0, 0.0],
        2 => [0.0, 1.0, x],
        3 => [0.0, x, 1.0],
        4 => [x, 0.0, 1.0],
        _ => [1.0, 0.0, x],
    }
}

/// How the dynamic lights move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LightMotion {
    /// Each wanders smoothly over and among the solids.
    #[default]
    Random,
    /// Each circles a solid of its own, on its own tilted orbit.
    Orbit,
    /// Each hops from spot to spot in high arcs.
    Pogo,
    /// Each follows behind a solid of its own.
    Trailing,
    /// Each runs ahead of a solid of its own.
    Leading,
}

impl LightMotion {
    pub const ALL: [LightMotion; 5] =
        [LightMotion::Random, LightMotion::Orbit, LightMotion::Pogo, LightMotion::Trailing, LightMotion::Leading];

    pub fn id(self) -> &'static str {
        match self {
            LightMotion::Random => "random",
            LightMotion::Orbit => "orbit",
            LightMotion::Pogo => "pogo",
            LightMotion::Trailing => "trailing",
            LightMotion::Leading => "leading",
        }
    }
}

impl std::str::FromStr for LightMotion {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|m| m.id() == s).ok_or_else(|| format!("unknown light motion '{s}' (random|orbit|pogo|trailing|leading)"))
    }
}

/// One dynamic light as the renderers see it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynLight {
    pub center: Vec3A,
    pub radius: f32,
    pub emission: f32,
    /// Its colour, the brightest channel 1.
    pub color: [f32; 3],
    /// The solids its centre is inside (bit `i` = solid `i`): they don't
    /// block its light, nor the camera's view of it.
    pub inside: u64,
}

impl DynLight {
    /// Whether solid `id` contains the light (the floor never does).
    #[inline]
    pub fn is_inside(&self, id: u8) -> bool {
        id < 64 && self.inside & (1 << id) != 0
    }
}

/// A solid as the lights that keep to one see it.
#[derive(Debug, Clone, Copy)]
struct Body {
    center: Vec3A,
    scale: f32,
    /// Its smoothed velocity, units/s.
    vel: Vec3A,
    /// Which way it is heading (unit).
    dir: Vec3A,
}

/// Solids slower than this (units/s) count as standing still.
const STILL: f32 = 0.03;
/// Smoothing of a solid's velocity and heading, seconds.
const HEADING_TAU: f32 = 0.4;
/// The lowest a light keeping to a solid goes.
const BODY_FLOOR: f32 = DYN_RADIUS + 0.02;

/// A light's own motion parameters (fixed for the run).
#[derive(Debug, Clone, Copy)]
struct Path {
    phase: [f32; 3],
    /// Angular frequencies, rad/s.
    freq: [f32; 3],
    /// Share of the scene's reach it keeps to (0..1).
    reach: f32,
    /// Height between the lowest and highest a light goes (0..1).
    height: f32,
    /// Orbit direction, ±1.
    dir: f32,
    /// Pogo: seconds per hop, and a seed for its spots.
    hop: f32,
    seed: u64,
}

/// The dynamic lights and their motion.
#[derive(Debug, Clone, Default)]
pub struct DynLights {
    pub lights: Vec<DynLight>,
    paths: Vec<Path>,
    motion: LightMotion,
    t: f32,
    centre: Vec3A,
    /// How far out from the centre they range, and between which heights.
    reach: f32,
    z: (f32, f32),
    /// The solids, for the motions that keep to one ([`Self::follow`]), and
    /// which one each light takes (in turn).
    bodies: Vec<Body>,
    turns: Vec<usize>,
    seed: u64,
    /// Each moving light's own colour (from the palette).
    base_colors: Vec<[f32; 3]>,
    /// How the moving lights look ([`LightStyle`]; the sun is always a disc).
    style: LightStyle,
    /// Their radiance, a multiple of [`DYN_EMISSION`] ([`INTENSITY_RANGE`]).
    intensity: f32,
    /// Light reactivity, when on: the sound's loudness (0..=1) and its
    /// place on the spectrum (0 bass ..= 1 treble).
    react: Option<(f32, f32)>,
}

/// The solar layout's sun: its colour (warm), radiance and how much its
/// size and radiance swing with activity.
pub const SUN_COLOR: u32 = 0xffc060;
pub const SUN_EMISSION: f32 = 150.0;
const SUN_SWING: f32 = 0.3;
/// The sun's radius is at most this share of its solid's circumradius, and
/// its radiance is raised at most this much for being shrunk.
const SUN_FIT: f32 = 0.4;
const SUN_BOOST_MAX: f32 = 8.0;

/// The sun at `centre`, radius `r`, at activity `a` (0..=1): it swells and
/// brightens as the system gets busier.
pub fn sun_light(centre: Vec3A, r: f32, a: f32) -> DynLight {
    let a = if a.is_finite() { a.clamp(0.0, 1.0) } else { 0.0 };
    DynLight {
        center: centre,
        radius: r * (1.0 - SUN_SWING * (1.0 - a)),
        emission: SUN_EMISSION * (0.7 + 0.6 * a),
        color: light_color(SUN_COLOR),
        inside: 0,
    }
}

/// The sun inside a solid of circumradius `host`: [`sun_light`] shrunk to
/// fit, its radiance raised to make up for the size (within reason).
pub fn sun_inside(centre: Vec3A, r: f32, host: f32, a: f32) -> DynLight {
    let full = sun_light(centre, r, a);
    let radius = full.radius.min(SUN_FIT * host).max(1e-3);
    let k = (full.radius / radius).powi(2).min(SUN_BOOST_MAX);
    DynLight { radius, emission: full.emission * k, ..full }
}

/// `0xRRGGBB` as a colour with its brightest channel 1 (black: white).
pub fn light_color(c: u32) -> [f32; 3] {
    let ch = [(c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff].map(|v| v as f32 / 255.0);
    let m = ch[0].max(ch[1]).max(ch[2]);
    if m <= 1e-3 { [1.0; 3] } else { ch.map(|v| v / m) }
}

/// A point on the unit disc from `seed` (uniform by area).
fn disc(seed: u64) -> (f32, f32) {
    let mut r = fastrand::Rng::with_seed(seed);
    let (a, d) = (r.f32() * TAU, r.f32().sqrt());
    (d * a.cos(), d * a.sin())
}

impl DynLights {
    /// `n` lights (at most [`MAX_DYN_LIGHTS`]) coloured from `colors` in
    /// turn, moving by `motion` round `centre`, out to `reach` and between
    /// heights `z` (low, high). The same `seed` gives the same paths.
    pub fn new(n: usize, motion: LightMotion, colors: &[u32], seed: u64, centre: Vec3A, reach: f32, z: (f32, f32)) -> Self {
        let n = n.min(MAX_DYN_LIGHTS);
        let mut rng = fastrand::Rng::with_seed(seed ^ 0x5EED_0116_E7A5);
        let paths: Vec<Path> = (0..n)
            .map(|i| Path {
                phase: [rng.f32() * TAU, rng.f32() * TAU, rng.f32() * TAU],
                // 6 to 20 s per wander cycle on each axis, unrelated to each other
                freq: [0, 1, 2].map(|_| TAU / (6.0 + 14.0 * rng.f32())),
                reach: 0.45 + 0.55 * (i as f32 + rng.f32()) / n.max(1) as f32,
                height: rng.f32(),
                dir: if rng.bool() { 1.0 } else { -1.0 },
                hop: 0.9 + 0.8 * rng.f32(),
                seed: rng.u64(..),
            })
            .collect();
        let colors: Vec<u32> = if colors.is_empty() { vec![0xffffff] } else { colors.to_vec() };
        let base_colors: Vec<[f32; 3]> = (0..n).map(|i| light_color(colors[i % colors.len()])).collect();
        let lights = base_colors
            .iter()
            .map(|&color| DynLight { center: centre, radius: DYN_RADIUS, emission: DYN_EMISSION, color, inside: 0 })
            .collect();
        let mut me = Self {
            lights,
            paths,
            motion,
            t: 0.0,
            centre,
            reach: reach.max(1.0),
            z: (z.0, z.1.max(z.0 + 0.5)),
            bodies: Vec::new(),
            turns: Vec::new(),
            seed,
            base_colors,
            style: LightStyle::Circle,
            intensity: 1.0,
            react: None,
        };
        me.place();
        me
    }

    /// How the moving lights look, and their intensity ([`INTENSITY_RANGE`]).
    pub fn set_look(&mut self, style: LightStyle, intensity: f32) {
        self.style = style;
        self.intensity =
            if intensity.is_finite() { intensity.clamp(INTENSITY_RANGE.0, INTENSITY_RANGE.1) } else { INTENSITY_RANGE.0 };
        self.refresh();
    }

    /// Light reactivity: `Some((loudness, place))` (each 0..=1, the place
    /// on the spectrum 0 bass ..= 1 treble) sets the moving lights'
    /// radiance by the loudness and their colour by the place; `None` gives
    /// them back their own.
    pub fn react(&mut self, sound: Option<(f32, f32)>) {
        let clean = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        self.react = sound.map(|(l, p)| (clean(l), clean(p)));
        self.refresh();
    }

    pub fn style(&self) -> LightStyle {
        self.style
    }

    pub fn intensity(&self) -> f32 {
        self.intensity
    }

    /// How many of [`Self::lights`] move (the first ones; the sun follows).
    pub fn moving(&self) -> usize {
        self.paths.len()
    }

    /// How light `i` looks: the moving lights' style, the sun a disc.
    pub fn style_of(&self, i: usize) -> LightStyle {
        if i < self.paths.len() { self.style } else { LightStyle::Circle }
    }

    /// The moving lights' radiance and colour from the intensity and the
    /// sound.
    fn refresh(&mut self) {
        let n = self.paths.len().max(1) as f32;
        let level = self.react.map_or(1.0, |(l, _)| REACT_FLOOR + (1.0 - REACT_FLOOR) * l);
        for (i, (l, base)) in self.lights.iter_mut().zip(&self.base_colors).enumerate() {
            l.emission = DYN_EMISSION * self.intensity * level;
            // every light near the sound's colour, each a shade of its own
            l.color = self.react.map_or(*base, |(_, p)| pitch_color(p, 0.08 * (i as f32 / n - 0.5)));
        }
    }

    /// Every light the renderers draw: the moving ones, then the sun (if any).
    pub fn len(&self) -> usize {
        self.lights.len()
    }

    /// Put a sun in (or take it out): it follows the moving lights in
    /// `lights` and keeps still unless set again.
    pub fn set_sun(&mut self, sun: Option<DynLight>) {
        self.lights.truncate(self.paths.len());
        self.lights.extend(sun);
    }

    /// The sun, if there is one.
    /// Carry on from `old` (the lights before a settings change): the same
    /// count moving the same way picks up where they were on their paths.
    pub fn carry_phase(&mut self, old: &DynLights) {
        if self.paths.len() == old.paths.len() && self.motion == old.motion {
            self.t = old.t;
            if self.bodies.len() == old.bodies.len() {
                for (b, o) in self.bodies.iter_mut().zip(&old.bodies) {
                    (b.vel, b.dir) = (o.vel, o.dir);
                }
            }
            self.advance(0.0);
        }
    }

    pub fn sun(&self) -> Option<DynLight> {
        (self.lights.len() > self.paths.len()).then(|| self.lights[self.lights.len() - 1])
    }

    pub fn is_empty(&self) -> bool {
        self.lights.is_empty()
    }

    pub fn motion(&self) -> LightMotion {
        self.motion
    }

    /// Where the solids are now (centre, circumradius), `dt` seconds after
    /// the last call; `moving` when the layout itself moves them. A solid
    /// that stands still heads round the scene's centre, anticlockwise.
    pub fn follow(&mut self, solids: impl ExactSizeIterator<Item = (Vec3A, f32)>, moving: bool, dt: f32) {
        let c = self.centre;
        let fresh = self.bodies.len() != solids.len();
        if fresh {
            self.bodies.clear();
            self.turns = (0..solids.len()).collect();
            fastrand::Rng::with_seed(self.seed ^ 0x00B0_D1E5).shuffle(&mut self.turns);
        }
        for (i, (center, scale)) in solids.enumerate() {
            let off = Vec3A::new(center.x - c.x, center.y - c.y, 0.0);
            let round = if off.length() > 0.05 { Vec3A::new(-off.y, off.x, 0.0).normalize() } else { Vec3A::X };
            if fresh {
                self.bodies.push(Body { center, scale, vel: Vec3A::ZERO, dir: round });
                continue;
            }
            let b = &mut self.bodies[i];
            if dt > 1e-5 && dt.is_finite() {
                let a = 1.0 - (-dt / HEADING_TAU).exp();
                b.vel += ((center - b.center) / dt - b.vel) * a;
                let speed = b.vel.length();
                let want = if moving && speed > STILL { b.vel / speed } else { round };
                let d = b.dir + (want - b.dir) * a;
                b.dir = if d.length() > 1e-2 { d.normalize() } else { want };
            }
            (b.center, b.scale) = (center, scale);
        }
    }

    /// Where light `i` (path `p`) is, for the motions that keep to a solid.
    fn beside_solid(&self, i: usize, p: &Path) -> Vec3A {
        let t = self.t;
        let n = self.bodies.len().max(1);
        // (before the scene's solids are known: a body in the centre)
        let lone = Body { center: self.centre, scale: 1.0, vel: Vec3A::ZERO, dir: Vec3A::X };
        let b = self.turns.get(i % n).and_then(|&k| self.bodies.get(k)).copied().unwrap_or(lone);
        // further lights of the same solid keep further out
        let rank = (i / n) as f32;
        let pos = if self.motion == LightMotion::Orbit {
            let r = 1.3 * b.scale + 0.3 + 0.3 * rank;
            let tilt = 1.05 * (2.0 * p.height - 1.0);
            let (ss, cs) = p.phase[1].sin_cos();
            let (st, ct) = tilt.sin_cos();
            let (sa, ca) = (p.phase[0] + p.dir * 1.5 * p.freq[0] * t).sin_cos();
            b.center + Vec3A::new(cs, ss, 0.0) * (r * ca) + Vec3A::new(-ss * ct, cs * ct, st) * (r * sa)
        } else {
            let way = if self.motion == LightMotion::Leading { 1.0 } else { -1.0 };
            let d = 1.3 * b.scale + 0.3 + 0.5 * rank;
            let side = b.dir.cross(Vec3A::Z).normalize_or_zero();
            // swaying and bobbing a little behind (or ahead of) it
            let sway = 0.3 * d * (p.phase[0] + 1.5 * p.freq[0] * t).sin();
            let bob = 0.2 * d * (p.phase[1] + 1.5 * p.freq[1] * t).sin();
            b.center + b.dir * (way * d) + side * sway + Vec3A::Z * bob
        };
        Vec3A::new(pos.x, pos.y, pos.z.max(BODY_FLOOR))
    }

    /// Move them on by `dt` seconds.
    pub fn advance(&mut self, dt: f32) {
        if self.lights.is_empty() || !dt.is_finite() {
            return;
        }
        self.t += dt.max(0.0);
        self.place();
    }

    /// Every light where it is at time `self.t`.
    fn place(&mut self) {
        let (t, c, reach, (z0, z1)) = (self.t, self.centre, self.reach, self.z);
        let zr = z1 - z0;
        if matches!(self.motion, LightMotion::Orbit | LightMotion::Trailing | LightMotion::Leading) {
            for i in 0..self.paths.len() {
                self.lights[i].center = self.beside_solid(i, &self.paths[i]);
            }
            return;
        }
        for (l, p) in self.lights.iter_mut().zip(&self.paths) {
            let pos = match self.motion {
                // (placed above)
                LightMotion::Orbit | LightMotion::Trailing | LightMotion::Leading => l.center,
                LightMotion::Random => {
                    // two unrelated sines per axis: smooth, never repeating soon
                    let w = |k: usize, f2: f32| {
                        0.65 * (p.phase[k] + p.freq[k] * t).sin() + 0.35 * (1.7 * p.phase[(k + 1) % 3] + f2 * p.freq[(k + 2) % 3] * t).sin()
                    };
                    let r = reach * p.reach;
                    let z = z0 + zr * (0.5 + 0.5 * w(2, 2.3));
                    Vec3A::new(c.x + r * w(0, 1.9), c.y + r * w(1, 2.7), z)
                }
                LightMotion::Pogo => {
                    // hop k goes from spot k to spot k + 1 in a parabola
                    let s = t / p.hop + p.phase[0] / TAU;
                    let k = s.floor();
                    let u = s - k;
                    let spot = |k: f32| {
                        let (x, y) = disc(p.seed ^ (k as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
                        Vec3A::new(c.x + reach * p.reach * x, c.y + reach * p.reach * y, 0.0)
                    };
                    let (a, b) = (spot(k), spot(k + 1.0));
                    let xy = a + (b - a) * u;
                    let z = z0 + zr * (0.4 + 0.6 * p.height) * 4.0 * u * (1.0 - u);
                    Vec3A::new(xy.x, xy.y, z)
                }
            };
            // never further out than its reach, nor below the floor
            let off = Vec3A::new(pos.x - c.x, pos.y - c.y, 0.0);
            let limit = reach * p.reach;
            let off = if off.length() > limit { off * (limit / off.length()) } else { off };
            l.center = Vec3A::new(c.x + off.x, c.y + off.y, pos.z.max(z0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lights_move_within_their_bounds() {
        let c = Vec3A::new(1.0, -2.0, 1.5);
        for motion in [LightMotion::Random, LightMotion::Pogo] {
            let mut l = DynLights::new(10, motion, &[0xff0000, 0x00ff00, 0x2040ff], 7, c, 5.0, (0.4, 4.0));
            assert_eq!(l.len(), 10);
            assert_eq!(l.lights[1].color, [0.0, 1.0, 0.0]);
            assert_eq!(l.lights[2].color, [32.0 / 255.0, 64.0 / 255.0, 1.0], "brightest channel 1");
            assert_eq!(l.lights[3].color, [1.0, 0.0, 0.0], "colours repeat");
            let start: Vec<Vec3A> = l.lights.iter().map(|x| x.center).collect();
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for _ in 0..600 {
                l.advance(0.05);
                for x in &l.lights {
                    let flat = Vec3A::new(x.center.x - c.x, x.center.y - c.y, 0.0).length();
                    assert!(flat <= 5.0 + 1e-3, "{motion:?}: within reach: {flat}");
                    assert!((0.4 - 1e-4..=4.0 + 1e-4).contains(&x.center.z), "{motion:?}: z {}", x.center.z);
                    lo = lo.min(x.center.z);
                    hi = hi.max(x.center.z);
                }
            }
            assert!(l.lights.iter().zip(&start).all(|(x, s)| (x.center - *s).length() > 1e-3) || motion == LightMotion::Pogo, "{motion:?} moves");
            assert!(hi - lo > 1.0, "{motion:?} moves up and down: {lo}..{hi}");
            // the same seed, the same paths
            let mut again = DynLights::new(10, motion, &[0xffffff], 7, c, 5.0, (0.4, 4.0));
            again.advance(30.0);
            let mut once = DynLights::new(10, motion, &[0xffffff], 7, c, 5.0, (0.4, 4.0));
            for _ in 0..600 {
                once.advance(0.05);
            }
            assert!(again.lights.iter().zip(&once.lights).all(|(a, b)| (a.center - b.center).length() < 1e-2), "{motion:?}");
        }
        // pogo: back at the floor between hops
        let mut p = DynLights::new(1, LightMotion::Pogo, &[], 3, c, 5.0, (0.4, 4.0));
        let lows = (0..400).filter(|_| {
            p.advance(0.01);
            p.lights[0].center.z < 0.45
        });
        assert!(lows.count() > 0, "lands");
        assert!(DynLights::new(20, LightMotion::Orbit, &[], 1, c, 5.0, (0.4, 4.0)).len() == MAX_DYN_LIGHTS);
        assert_eq!(light_color(0), [1.0; 3], "black reads as white");
    }

    #[test]
    fn lights_keep_to_their_solids() {
        let c = Vec3A::new(0.0, 0.0, 2.0);
        // three solids, the first circling the centre, the others still
        let at = |t: f32| {
            let a = 0.5 * t;
            [(Vec3A::new(4.0 * a.cos(), 4.0 * a.sin(), 2.0), 1.0), (Vec3A::new(-9.0, 0.0, 2.0), 0.5), (Vec3A::new(0.0, 15.0, 2.0), 0.8)]
        };
        for motion in [LightMotion::Orbit, LightMotion::Trailing, LightMotion::Leading] {
            let mut l = DynLights::new(4, motion, &[], 7, c, 5.0, (0.4, 4.0));
            l.follow(at(0.0).into_iter(), true, 0.0);
            l.advance(0.0);
            let mut turned = 0.0;
            for k in 1..400 {
                let (dt, t) = (0.05, k as f32 * 0.05);
                let was: Vec<Vec3A> = l.lights.iter().map(|x| x.center).collect();
                l.follow(at(t).into_iter(), true, dt);
                l.advance(dt);
                for (i, x) in l.lights.iter().enumerate() {
                    let host = l.turns[i % 3];
                    let (hc, hs) = at(t)[host];
                    let d = (x.center - hc).length();
                    assert!(d > hs + DYN_RADIUS && d < 1.3 * hs + 2.0, "{motion:?}: light {i} beside solid {host}: {d}");
                    assert!((x.center - was[i]).length() < 0.6, "{motion:?}: no jumps");
                    turned += (x.center - was[i]).length();
                    // once settled: behind or ahead of the moving solid
                    if host == 0 && k > 60 {
                        let a = 0.5 * t;
                        let ahead = (x.center - hc).dot(Vec3A::new(-a.sin(), a.cos(), 0.0));
                        match motion {
                            LightMotion::Trailing => assert!(ahead < -0.5, "trailing: {ahead}"),
                            LightMotion::Leading => assert!(ahead > 0.5, "leading: {ahead}"),
                            _ => {}
                        }
                    }
                }
            }
            assert!(turned > 5.0, "{motion:?} moves");
            assert!((0..3).all(|s| l.turns.contains(&s)), "every solid gets a light before any gets a second");
        }
        assert_eq!("Trailing".parse::<LightMotion>(), Ok(LightMotion::Trailing));
        assert_eq!("leading".parse::<LightMotion>(), Ok(LightMotion::Leading));
    }

    #[test]
    fn the_sun_fits_its_solid() {
        let full = sun_light(Vec3A::ZERO, 1.2, 1.0);
        let s = sun_inside(Vec3A::ZERO, 1.2, 0.8, 1.0);
        assert!(s.radius < 0.8 && s.emission > full.emission);
        assert!(s.emission * s.radius * s.radius <= full.emission * full.radius * full.radius * 1.001, "no more light than before");
        assert!(sun_inside(Vec3A::ZERO, 1.2, 0.0, 0.5).radius > 0.0);
    }

    #[test]
    fn style_intensity_and_reactivity() {
        let c = Vec3A::new(0.0, 0.0, 1.0);
        let mut l = DynLights::new(3, LightMotion::Orbit, &[0xff0000, 0x00ff00], 1, c, 5.0, (0.4, 4.0));
        l.set_sun(Some(sun_light(c, 0.5, 1.0)));
        let sun = l.sun().unwrap();
        assert_eq!((l.style(), l.intensity()), (LightStyle::Circle, 1.0), "a disc at the standard radiance");
        l.set_look(LightStyle::Gradient, 4.0);
        assert!(l.lights[..3].iter().all(|x| x.emission == 4.0 * DYN_EMISSION));
        assert_eq!((l.style_of(0), l.style_of(3)), (LightStyle::Gradient, LightStyle::Circle), "the sun stays a disc");
        assert_eq!(l.sun(), Some(sun), "and as bright as it was");
        l.set_look(LightStyle::Invisible, 99.0);
        assert_eq!(l.intensity(), INTENSITY_RANGE.1, "clamped");
        l.set_look(LightStyle::Circle, 2.0);
        // reactivity: dim in silence, the full intensity when loud; bass red, treble violet
        l.react(Some((0.0, 0.0)));
        assert!((l.lights[0].emission - 2.0 * DYN_EMISSION * REACT_FLOOR).abs() < 1e-3);
        assert!(l.lights[0].color[0] == 1.0 && l.lights[0].color[2] < 0.5, "bass: red {:?}", l.lights[0].color);
        l.react(Some((1.0, 1.0)));
        assert_eq!(l.lights[1].emission, 2.0 * DYN_EMISSION);
        assert!(l.lights[1].color[2] == 1.0 && l.lights[1].color[1] < 0.3, "treble: violet {:?}", l.lights[1].color);
        assert_ne!(l.lights[0].color, l.lights[2].color, "each a shade of its own");
        l.react(None);
        assert_eq!((l.lights[0].color, l.lights[1].color), ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), "their own colours back");
        assert_eq!(l.sun(), Some(sun));
        assert_eq!("Gradient".parse::<LightStyle>(), Ok(LightStyle::Gradient));
        assert!("glow".parse::<LightStyle>().is_err());
    }

    #[test]
    fn the_glow_fades_out_and_reaches_further_when_brighter() {
        let (r, e) = (DYN_RADIUS, DYN_EMISSION);
        // distances in cores: the glow is a fifth of the light's own size
        let at = |cores: f32, e: f32| glow(cores * GLOW_SIZE * r, r, e);
        assert_eq!(at(0.0, e), e, "full radiance in the core");
        let (near, far) = (at(2.0, e), at(8.0, e));
        assert!(e > near && near > far && far > 0.0, "{near} {far}");
        assert_eq!(at(GLOW_REACH, e), 0.0, "nothing at its reach");
        assert!(at(GLOW_REACH * 1.9, 16.0 * e) > 0.0, "x16 reaches twice as far");
        assert!(at(3.0, e) < 2.0 && at(3.0, 15.0 * e) > 2.0, "a soft halo, brighter when more intense");
        assert_eq!(glow(f32::NAN, r, e), 0.0);
    }
}