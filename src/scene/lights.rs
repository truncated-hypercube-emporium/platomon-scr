//! Dynamic lights: up to [`MAX_DYN_LIGHTS`] small coloured lights moving
//! among the solids (wandering at random, orbiting the scene, or hopping
//! like pogo sticks). They light what the camera sees first (no bounces),
//! with shadows, and tint it their colour; a camera ray that meets one sees
//! its glow.

use glam::Vec3A;
use std::f32::consts::TAU;

/// Most dynamic lights.
pub const MAX_DYN_LIGHTS: usize = 10;
/// A dynamic light's radius, world units.
pub const DYN_RADIUS: f32 = 0.14;
/// A dynamic light's radiance: from 2.5 units away it lights a surface
/// facing it about a third as brightly as the scene's main light.
pub const DYN_EMISSION: f32 = 160.0;

/// How the dynamic lights move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LightMotion {
    /// Each wanders smoothly over and among the solids.
    #[default]
    Random,
    /// Each circles the scene at its own radius, height, speed and direction.
    Orbit,
    /// Each hops from spot to spot in high arcs.
    Pogo,
}

impl LightMotion {
    pub const ALL: [LightMotion; 3] = [LightMotion::Random, LightMotion::Orbit, LightMotion::Pogo];

    pub fn id(self) -> &'static str {
        match self {
            LightMotion::Random => "random",
            LightMotion::Orbit => "orbit",
            LightMotion::Pogo => "pogo",
        }
    }
}

impl std::str::FromStr for LightMotion {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|m| m.id() == s).ok_or_else(|| format!("unknown light motion '{s}' (random|orbit|pogo)"))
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
}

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
}

/// The solar layout's sun: its colour (warm), radiance and how much its
/// size and radiance swing with activity.
pub const SUN_COLOR: u32 = 0xffc060;
pub const SUN_EMISSION: f32 = 150.0;
const SUN_SWING: f32 = 0.3;

/// The sun at `centre`, radius `r`, at activity `a` (0..=1): it swells and
/// brightens as the system gets busier.
pub fn sun_light(centre: Vec3A, r: f32, a: f32) -> DynLight {
    let a = if a.is_finite() { a.clamp(0.0, 1.0) } else { 0.0 };
    DynLight {
        center: centre,
        radius: r * (1.0 - SUN_SWING * (1.0 - a)),
        emission: SUN_EMISSION * (0.7 + 0.6 * a),
        color: light_color(SUN_COLOR),
    }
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
        let lights = (0..n)
            .map(|i| DynLight { center: centre, radius: DYN_RADIUS, emission: DYN_EMISSION, color: light_color(colors[i % colors.len()]) })
            .collect();
        let mut me = Self { lights, paths, motion, t: 0.0, centre, reach: reach.max(1.0), z: (z.0, z.1.max(z.0 + 0.5)) };
        me.place();
        me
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
        for (l, p) in self.lights.iter_mut().zip(&self.paths) {
            let pos = match self.motion {
                LightMotion::Orbit => {
                    // a circle at its own radius and height, bobbing a little
                    let a = p.phase[0] + p.dir * (0.6 * p.freq[0]) * t;
                    let r = reach * p.reach;
                    let z = z0 + zr * (0.3 + 0.6 * p.height) + 0.15 * zr * (p.phase[1] + p.freq[1] * t).sin();
                    Vec3A::new(c.x + r * a.cos(), c.y + r * a.sin(), z)
                }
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
        for motion in LightMotion::ALL {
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
}
