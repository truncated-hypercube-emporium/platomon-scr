//! The solar-system layout: the largest solid in the centre as the sun,
//! the larger half of the rest on planetary orbits round it, and the
//! smaller half as moons circling the planets (the largest moons round the
//! largest planets). Optionally a glowing sun light shines from inside the
//! busiest solid (scene/mod.rs), and every solid is a planet or a moon.
//!
//! The rings are spaced for solids of a typical size ([`DESIGN_SIZE`] of
//! the largest): a planet never meets the sun, another planet or its own
//! moons; the moons of neighbouring planets can pass close, as crossing
//! orbits do in the orbit layout.
//!
//! The bodies get progressively smaller outward (by default): the sun full
//! size, the planets from [`SolarSizes::planet_inner`] of it (the innermost)
//! to [`SolarSizes::planet_outer`], each moon [`SolarSizes::moon`] of its
//! planet's size and a little
//! smaller again for each ring further out ([`Solar::size`]), and the rings
//! are spaced for those sizes.
//!
//! Roles follow the solids' sizes (their size inputs), with some
//! stickiness and a hold, so a solid only changes role when it has clearly
//! outgrown another for a moment; it then glides to its new place on a
//! critically damped spring, never jumping.

use glam::{Mat3A, Vec3A};
use std::f32::consts::{PI, TAU};

use super::orbit::{INCLINATION_MAX, OrbitParams};
use crate::metrics::Channel;

/// A solid's place in the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Sun,
    /// Planet `k` (0 = innermost, the largest).
    Planet(usize),
    /// Moon `k` (0 = innermost) of planet `host`.
    Moon { host: usize, k: usize },
}

impl Role {
    /// 2 sun, 1 planet, 0 moon.
    fn tier(self) -> u8 {
        match self {
            Role::Sun => 2,
            Role::Planet(_) => 1,
            Role::Moon { .. } => 0,
        }
    }
}

/// A circular orbit, tilted: radius, angular speed, start angle, plane.
#[derive(Debug, Clone, Copy)]
struct Ring {
    r: f32,
    w: f32,
    phase: f32,
    rot: Mat3A,
    tilt: f32,
}

impl Ring {
    fn at(&self, t: f32, extra_phase: f32) -> Vec3A {
        let a = self.phase + extra_phase + self.w * t;
        self.rot * Vec3A::new(self.r * a.cos(), self.r * a.sin(), 0.0)
    }
}

/// A current role holder's score bonus (per tier), so near-equal solids
/// don't swap places back and forth...
const STICKINESS: f32 = 0.06;
/// ...and how long (seconds) a new order must hold before roles change.
const ROLE_HOLD: f32 = 1.5;
/// Natural frequency of the glide to a new place, radians/s.
const GLIDE_RATE: f32 = 2.0;
/// Moons go round this much faster than the innermost planet.
const MOON_SPEED: f32 = 2.4;
/// The rings are spaced for solids this share of the largest size.
pub const DESIGN_SIZE: f32 = 0.75;
/// The sun light's radius, as a share of the largest solid's.
const SUN_SIZE: f32 = 1.2;
/// The bodies' sizes: the innermost and outermost planet's, as shares of
/// the sun's, and a moon's as a share of its planet's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolarSizes {
    pub planet_inner: f32,
    pub planet_outer: f32,
    pub moon: f32,
}

impl Default for SolarSizes {
    fn default() -> Self {
        Self { planet_inner: 0.85, planet_outer: 0.45, moon: 0.6 }
    }
}

/// The range of every [`SolarSizes`] share.
pub const SIZE_RANGE: (f32, f32) = (0.1, 1.0);

impl SolarSizes {
    /// Every share finite and in range.
    pub fn sanitized(self) -> Self {
        let d = Self::default();
        let fix = |v: f32, d: f32| if v.is_finite() { v.clamp(SIZE_RANGE.0, SIZE_RANGE.1) } else { d };
        Self { planet_inner: fix(self.planet_inner, d.planet_inner), planet_outer: fix(self.planet_outer, d.planet_outer), moon: fix(self.moon, d.moon) }
    }
}
/// ...less this share for each moon ring further out...
const MOON_STEP: f32 = 0.15;
/// ...but never below this share of the sun's.
const SMALLEST: f32 = 0.15;
/// How quickly (1/s) a solid takes its new size after changing role.
const SIZE_RATE: f32 = 2.0;

/// Planet `k` of `count`'s size, as a share of the sun's: from the inner
/// size to the outer one, evenly.
fn planet_size(z: &SolarSizes, k: usize, count: usize) -> f32 {
    let last = count.saturating_sub(1).max(1) as f32;
    z.planet_inner + (z.planet_outer - z.planet_inner) * (k as f32 / last).min(1.0)
}

/// Moon `k`'s size round a planet of size `planet` (both shares of the sun's).
fn moon_size(z: &SolarSizes, planet: f32, k: usize) -> f32 {
    (planet * z.moon * (1.0 - MOON_STEP * k as f32)).max(SMALLEST)
}

/// The roles for `n` solids ranked largest first (`ranked`), with or
/// without a sun light in the centre.
pub fn roles(ranked: &[usize], sun_light: bool) -> Vec<Role> {
    let n = ranked.len();
    let mut out = vec![Role::Sun; n];
    let rest: &[usize] = if sun_light { ranked } else { ranked.get(1..).unwrap_or(&[]) };
    let m = rest.len();
    let planets = m.div_ceil(2).max(m.min(1));
    for (i, &slot) in rest.iter().enumerate() {
        out[slot] = if i < planets {
            Role::Planet(i)
        } else {
            let j = i - planets;
            Role::Moon { host: j % planets, k: j / planets }
        };
    }
    out
}

/// The solar system: rings and roles, and where each solid is.
#[derive(Debug, Clone)]
pub struct Solar {
    /// The system's centre (raised so nothing reaches the floor).
    pub centre: Vec3A,
    sun_light: bool,
    sizes: SolarSizes,
    planets: Vec<Ring>,
    moons: Vec<Ring>,
    roles: Vec<Role>,
    pending: Option<(Vec<Role>, f32)>,
    /// Per slot: offset from its role's place, gliding to zero, and its rate.
    lag: Vec<(Vec3A, Vec3A)>,
    /// Per slot: its size for its role (gliding after a change of role).
    size: Vec<f32>,
    t: f32,
    /// Furthest any solid's centre gets from the centre.
    pub reach: f32,
    /// Steepest orbit, radians.
    pub max_tilt: f32,
    /// The sun light's radius (with `sun_light`).
    pub sun_radius: f32,
}

impl Solar {
    /// The system for `order` (slots, largest first at the start: the
    /// placement order), neighbours `spacing` apart (centre to centre),
    /// solids at most `max_r` in radius, the lowest any solid can go
    /// `clearance` above the floor.
    #[allow(clippy::too_many_arguments)]
    pub fn new(order: &[usize], p: &OrbitParams, sizes: &SolarSizes, sun_light: bool, spacing: f32, max_r: f32, clearance: f32, seed: u64) -> Self {
        let p = p.sanitized();
        let z = sizes.sanitized();
        let n = order.len();
        let roles = roles(order, sun_light);
        let n_planets = roles.iter().filter(|r| matches!(r, Role::Planet(_))).count();
        let moons_per = roles.iter().filter_map(|r| if let Role::Moon { k, .. } = r { Some(k + 1) } else { None }).max().unwrap_or(0);
        // every solid could be a planet or a moon later: room for the most
        // there can be of each
        let max_planets = if sun_light { n.div_ceil(2) } else { n.saturating_sub(1).div_ceil(2) }.max(n_planets);
        let max_moons = n.saturating_sub(max_planets + usize::from(!sun_light)).div_ceil(max_planets.max(1)).max(moons_per);
        let mut rng = fastrand::Rng::with_seed(seed ^ 0x501a_75e5);
        let var = p.variation;
        let signed = |rng: &mut fastrand::Rng| rng.f32() * 2.0 - 1.0;
        let s = spacing.max(1e-3);
        let gap = 0.1 * s;
        let rd = DESIGN_SIZE * max_r;
        let mut max_tilt = 0.0f32;
        // (each body's size for its role: the rings are spaced for the
        // largest planet's moons, so the smaller planets' fit too)
        let count = max_planets.max(1);
        let p0 = (0..count).map(|k| planet_size(&z, k, count)).fold(0.0, f32::max);
        let moon = |k: usize| rd * moon_size(&z, p0, k);
        // moons: each ring clear of the planet and of the ring inside it
        let mut moons = Vec::new();
        let mut rm = rd * p0 + moon(0) + gap;
        for k in 0..max_moons {
            if k > 0 {
                rm += moon(k - 1) + moon(k) + gap;
            }
            let tilt = (p.inclination * 1.5 + 25.0 * var * signed(&mut rng)).clamp(0.0, INCLINATION_MAX).to_radians();
            max_tilt = max_tilt.max(tilt);
            let node = TAU * rng.f32();
            moons.push(Ring {
                r: rm,
                w: 0.0,
                phase: TAU * rng.f32(),
                rot: Mat3A::from_rotation_z(node) * Mat3A::from_rotation_x(tilt),
                tilt,
            });
        }
        let moon_reach = moons.last().map_or(0.0, |m| m.r) + moon(max_moons.saturating_sub(1));
        // how far a planet and its moons reach from its ring
        let around = |k: usize| moon_reach.max(rd * planet_size(&z, k, count));
        // planets: the innermost's moons clear of the sun, each planet clear
        // of the moons of the one inside it
        let sun_radius = SUN_SIZE * max_r;
        let core = if sun_light { sun_radius } else { max_r };
        let mut planets = Vec::new();
        let mut r = core + gap + around(0);
        for k in 0..count {
            if k > 0 {
                r += around(k - 1) + around(k) + gap;
            }
            let tilt = (p.inclination + 30.0 * var * signed(&mut rng)).clamp(0.0, INCLINATION_MAX).to_radians();
            max_tilt = max_tilt.max(tilt);
            let node = PI * var * signed(&mut rng);
            planets.push(Ring {
                r,
                w: 0.0,
                // spread the planets round the sun (golden angle)
                phase: (k as f32 * 2.399_963 + PI * var * signed(&mut rng)).rem_euclid(TAU),
                rot: Mat3A::from_rotation_z(node) * Mat3A::from_rotation_x(tilt),
                tilt,
            });
        }
        // Kepler's third law: outer planets slower, as r^1.5; moons quicker
        let r0 = planets[0].r;
        for (k, pl) in planets.iter_mut().enumerate() {
            let dir = if var > 0.5 && k % 3 == 2 { -1.0 } else { 1.0 };
            pl.w = dir * p.velocity * (r0 / pl.r).powf(1.5) * (1.0 + 0.4 * var * signed(&mut rng)).max(0.3);
        }
        if let Some(m0) = moons.first().map(|m| m.r) {
            for m in &mut moons {
                m.w = p.velocity * MOON_SPEED * (m0 / m.r).powf(1.5);
            }
        }
        let reach = planets.last().map_or(0.0, |pl| pl.r) + moon_reach;
        // the lowest point: a planet tilted down, its moon below it
        let height = planets.iter().map(|pl| pl.r * pl.tilt.sin()).fold(0.0, f32::max) + moons.last().map_or(0.0, |m| m.r);
        let size = vec![1.0; n];
        let mut s = Self {
            centre: Vec3A::new(0.0, 0.0, height + clearance),
            sun_light,
            sizes: z,
            planets,
            moons,
            roles,
            pending: None,
            lag: vec![(Vec3A::ZERO, Vec3A::ZERO); n],
            size,
            t: 0.0,
            reach,
            max_tilt,
            sun_radius,
        };
        s.size = s.roles.iter().map(|&r| s.role_size(r)).collect();
        s
    }

    /// The size of role `r`, as a share of full size: the sun whole, the
    /// planets smaller outward, each moon smaller than its planet and
    /// smaller outward.
    pub fn role_size(&self, r: Role) -> f32 {
        let count = self.planets.len();
        match r {
            Role::Sun => 1.0,
            Role::Planet(k) => planet_size(&self.sizes, k, count),
            Role::Moon { host, k } => moon_size(&self.sizes, planet_size(&self.sizes, host, count), k),
        }
    }

    /// Solid `i`'s size multiplier now (its role's, gliding after a change).
    pub fn size(&self, i: usize) -> f32 {
        self.size.get(i).copied().unwrap_or(1.0)
    }

    /// Each slot's role now.
    pub fn roles(&self) -> &[Role] {
        &self.roles
    }

    /// Whether there is a sun light (and no solid in the centre).
    pub fn sun_light(&self) -> bool {
        self.sun_light
    }

    /// Where role `r` is now, relative to the centre.
    fn place(&self, r: Role) -> Vec3A {
        let t = self.t;
        match r {
            Role::Sun => Vec3A::ZERO,
            Role::Planet(k) => self.planets[k.min(self.planets.len() - 1)].at(t, 0.0),
            Role::Moon { host, k } => {
                let h = self.planets[host.min(self.planets.len() - 1)].at(t, 0.0);
                // each planet's moons start at their own angle
                h + self.moons.get(k).map_or(Vec3A::ZERO, |m| m.at(t, host as f32 * 1.7))
            }
        }
    }

    /// Solid `i`'s centre now.
    pub fn position(&self, i: usize) -> Vec3A {
        let r = self.roles.get(i).copied().unwrap_or(Role::Sun);
        self.centre + self.place(r) + self.lag.get(i).map_or(Vec3A::ZERO, |l| l.0)
    }

    /// Move everything on by `dt` seconds; re-rank by size (`channels`'
    /// levels) and hand out new roles once a new order has held.
    pub fn advance(&mut self, channels: &[Channel], dt: f32) {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        self.t += dt;
        let n = self.roles.len();
        let score = |i: usize| {
            let l = channels.get(i).filter(|c| c.available).map_or(0.0, |c| c.level.clamp(0.0, 1.0));
            l + STICKINESS * self.roles[i].tier() as f32
        };
        let mut ranked: Vec<usize> = (0..n).collect();
        // largest first; ties keep the current order (planets by rank)
        let rank_key = |i: usize| match self.roles[i] {
            Role::Sun => 0,
            Role::Planet(k) => 1 + k,
            Role::Moon { host, k } => 1000 + k * 100 + host,
        };
        ranked.sort_by(|&a, &b| score(b).total_cmp(&score(a)).then(rank_key(a).cmp(&rank_key(b))));
        let want = roles(&ranked, self.sun_light);
        if want == self.roles {
            self.pending = None;
        } else {
            let held = match &self.pending {
                Some((w, t)) if *w == want => t + dt,
                _ => dt,
            };
            if held >= ROLE_HOLD {
                // keep every solid where it is: the gap to its new place glides away
                let now: Vec<Vec3A> = (0..n).map(|i| self.position(i)).collect();
                self.roles = want;
                let target: Vec<Vec3A> = self.roles.iter().map(|&r| self.centre + self.place(r)).collect();
                for (i, l) in self.lag.iter_mut().enumerate() {
                    *l = (now[i] - target[i], Vec3A::ZERO);
                }
                self.pending = None;
            } else {
                self.pending = Some((want, held));
            }
        }
        // each solid's size toward its role's
        let a = 1.0 - (-SIZE_RATE * dt).exp();
        for i in 0..n {
            let aim = self.role_size(self.roles[i]);
            let s = &mut self.size[i];
            *s += (aim - *s) * a;
        }
        // critically damped glide of each lag to zero, solved exactly
        let decay = (-GLIDE_RATE * dt).exp();
        for (x, v) in &mut self.lag {
            let c = *v + *x * GLIDE_RATE;
            *x = (*x + c * dt) * decay;
            *v = (*v - c * (GLIDE_RATE * dt)) * decay;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(levels: &[f32]) -> Vec<Channel> {
        levels.iter().map(|&l| Channel { available: true, level: l, ..Default::default() }).collect()
    }

    #[test]
    fn roles_split_into_sun_planets_and_moons() {
        assert_eq!(roles(&[2, 0, 1, 3, 4], false), [
            Role::Planet(0),
            Role::Planet(1),
            Role::Sun,
            Role::Moon { host: 0, k: 0 },
            Role::Moon { host: 1, k: 0 },
        ]);
        assert_eq!(roles(&[0, 1], false), [Role::Sun, Role::Planet(0)]);
        assert_eq!(roles(&[0], false), [Role::Sun]);
        // with a sun light every solid orbits
        let r = roles(&[0, 1, 2, 3, 4, 5, 6], true);
        assert_eq!(r.iter().filter(|r| **r == Role::Sun).count(), 0);
        assert_eq!(r.iter().filter(|r| matches!(r, Role::Planet(_))).count(), 4);
        assert_eq!(r[6], Role::Moon { host: 2, k: 0 });
        assert_eq!(roles(&[0], true), [Role::Planet(0)]);
    }

    #[test]
    fn moons_circle_their_planets_and_nothing_collides() {
        let p = OrbitParams { inclination: 20.0, variation: 0.5, ..OrbitParams::default() };
        for sun in [false, true] {
            for n in [2, 5, 8, 12] {
                let order: Vec<usize> = (0..n).collect();
                let mut s = Solar::new(&order, &p, &SolarSizes::default(), sun, 2.6, 1.0, 1.9, 7);
                // (each body at the design share of its role's size)
                let rd = |s: &Solar, i: usize| DESIGN_SIZE * s.role_size(s.roles()[i]);
                for step in 0..400 {
                    s.advance(&ch(&vec![0.5; n]), 0.05);
                    let pos: Vec<Vec3A> = (0..n).map(|i| s.position(i)).collect();
                    for i in 0..n {
                        assert!(pos[i].z - 1.0 * 1.8 >= 0.0, "n={n} sun={sun}: above the floor: {}", pos[i].z);
                        assert!((pos[i] - s.centre).length() <= s.reach + 1e-3, "n={n}: within reach");
                        if sun {
                            assert!((pos[i] - s.centre).length() > s.sun_radius + rd(&s, i), "n={n}: clear of the sun");
                        }
                        for j in i + 1..n {
                            // a planet never meets the sun, another planet or its own moons
                            let (a, b) = (s.roles()[i], s.roles()[j]);
                            let related = match (a, b) {
                                (Role::Moon { host: h1, .. }, Role::Moon { host: h2, .. }) => h1 == h2,
                                _ => true,
                            };
                            if related {
                                assert!((pos[i] - pos[j]).length() >= rd(&s, i) + rd(&s, j) - 1e-3, "n={n} sun={sun} step {step}: {i} ({a:?}) and {j} ({b:?}) touch");
                            }
                        }
                    }
                    // a moon stays at its ring's distance from its planet
                    for i in 0..n {
                        if let Role::Moon { host, k } = s.roles()[i] {
                            let planet = s.roles().iter().position(|r| *r == Role::Planet(host)).unwrap();
                            let d = (pos[i] - pos[planet]).length();
                            assert!((d - s.moons[k].r).abs() < 1e-3, "moon distance {d}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn bodies_get_smaller_outward() {
        let order: Vec<usize> = (0..9).collect();
        let s = Solar::new(&order, &OrbitParams::default(), &SolarSizes::default(), false, 2.6, 1.0, 0.5, 1);
        let size = |r: Role| s.role_size(r);
        assert_eq!(size(Role::Sun), 1.0);
        let planets: Vec<f32> = (0..4).map(|k| size(Role::Planet(k))).collect();
        let d = SolarSizes::default();
        assert!((planets[0] - d.planet_inner).abs() < 1e-6 && (planets[3] - d.planet_outer).abs() < 1e-6, "{planets:?}");
        assert!(planets.windows(2).all(|w| w[1] < w[0]), "planets shrink outward: {planets:?}");
        for (host, &planet) in planets.iter().enumerate() {
            let m0 = size(Role::Moon { host, k: 0 });
            assert!(m0 < planet && size(Role::Moon { host, k: 1 }) < m0 && m0 >= SMALLEST);
        }
        // each solid has its role's size from the start
        for i in 0..9 {
            assert_eq!(s.size(i), size(s.roles()[i]));
        }
        // a change of role: the size glides there
        let mut s = s;
        let sun = s.roles().iter().position(|r| *r == Role::Sun).unwrap();
        let small = s.roles().iter().position(|r| matches!(r, Role::Moon { .. })).unwrap();
        let mut levels = vec![0.3; 9];
        levels[sun] = 0.0;
        levels[small] = 1.0;
        let mut last = s.size(small);
        for _ in 0..300 {
            s.advance(&ch(&levels), 1.0 / 60.0);
            let now = s.size(small);
            assert!(now >= last - 1e-6 && now - last < 0.05, "grows smoothly: {last} -> {now}");
            last = now;
        }
        assert_eq!(s.roles()[small], Role::Sun);
        assert!((last - 1.0).abs() < 0.02, "{last}");
        // sizes of one's own: the same all the way out, and moons as large as planets
        let flat = SolarSizes { planet_inner: 0.5, planet_outer: 0.5, moon: 1.0 };
        let s = Solar::new(&order, &OrbitParams::default(), &flat, false, 2.6, 1.0, 0.5, 1);
        assert_eq!((s.role_size(Role::Planet(0)), s.role_size(Role::Planet(3)), s.role_size(Role::Moon { host: 2, k: 0 })), (0.5, 0.5, 0.5));
        let wild = SolarSizes { planet_inner: f32::NAN, planet_outer: 7.0, moon: 0.0 }.sanitized();
        assert_eq!((wild.planet_inner, wild.planet_outer, wild.moon), (0.85, SIZE_RANGE.1, SIZE_RANGE.0));
    }
    #[test]
    fn the_largest_takes_the_centre_and_glides_there() {
        let p = OrbitParams::default();
        let mut s = Solar::new(&[0, 1, 2, 3, 4], &p, &SolarSizes::default(), false, 2.6, 1.0, 1.9, 3);
        assert_eq!(s.roles()[0], Role::Sun);
        // solid 3 grows past the sun: after the hold it takes the centre
        let mut levels = [0.4, 0.3, 0.2, 0.1, 0.05];
        s.advance(&ch(&levels), 0.05);
        levels[3] = 0.9;
        let before = s.position(3);
        s.advance(&ch(&levels), 0.05);
        assert_eq!(s.roles()[0], Role::Sun, "not before the hold");
        let mut last = s.position(3);
        assert!((last - before).length() < 0.5);
        for _ in 0..40 {
            s.advance(&ch(&levels), 0.05);
            let now = s.position(3);
            assert!((now - last).length() < 0.5, "no jumps: {}", (now - last).length());
            last = now;
        }
        assert_eq!(s.roles()[3], Role::Sun);
        assert!(matches!(s.roles()[0], Role::Planet(_)), "the old sun orbits");
        for _ in 0..200 {
            s.advance(&ch(&levels), 0.05);
        }
        assert!((s.position(3) - s.centre).length() < 0.05, "settled in the centre");
        // a small difference doesn't unseat it
        levels[0] = 0.92;
        for _ in 0..200 {
            s.advance(&ch(&levels), 0.05);
        }
        assert_eq!(s.roles()[3], Role::Sun, "sticky");
    }
}
