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
    planets: Vec<Ring>,
    moons: Vec<Ring>,
    roles: Vec<Role>,
    pending: Option<(Vec<Role>, f32)>,
    /// Per slot: offset from its role's place, gliding to zero, and its rate.
    lag: Vec<(Vec3A, Vec3A)>,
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
    pub fn new(order: &[usize], p: &OrbitParams, sun_light: bool, spacing: f32, max_r: f32, clearance: f32, seed: u64) -> Self {
        let p = p.sanitized();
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
        // moons: each ring clear of the planet and of the ring inside it
        let mut moons = Vec::new();
        let mut rm = 2.0 * rd + gap;
        for k in 0..max_moons {
            if k > 0 {
                rm += 2.0 * rd + gap;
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
        let moon_reach = moons.last().map_or(0.0, |m| m.r) + rd;
        // planets: the innermost's moons clear of the sun, each planet clear
        // of the moons of the one inside it
        let sun_radius = SUN_SIZE * max_r;
        let core = if sun_light { sun_radius } else { max_r };
        let mut planets = Vec::new();
        let mut r = core + gap + moon_reach.max(rd);
        for k in 0..max_planets.max(1) {
            if k > 0 {
                r += moon_reach.max(rd) + rd + gap;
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
        Self {
            centre: Vec3A::new(0.0, 0.0, height + clearance),
            sun_light,
            planets,
            moons,
            roles,
            pending: None,
            lag: vec![(Vec3A::ZERO, Vec3A::ZERO); n],
            t: 0.0,
            reach,
            max_tilt,
            sun_radius,
        }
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
                let mut s = Solar::new(&order, &p, sun, 2.6, 1.0, 1.9, 7);
                let rd = DESIGN_SIZE;
                for step in 0..400 {
                    s.advance(&ch(&vec![0.5; n]), 0.05);
                    let pos: Vec<Vec3A> = (0..n).map(|i| s.position(i)).collect();
                    for i in 0..n {
                        assert!(pos[i].z - 1.0 * 1.8 >= 0.0, "n={n} sun={sun}: above the floor: {}", pos[i].z);
                        assert!((pos[i] - s.centre).length() <= s.reach + 1e-3, "n={n}: within reach");
                        if sun {
                            assert!((pos[i] - s.centre).length() > s.sun_radius + rd, "n={n}: clear of the sun");
                        }
                        for j in i + 1..n {
                            // a planet never meets the sun, another planet or its own moons
                            let (a, b) = (s.roles()[i], s.roles()[j]);
                            let related = match (a, b) {
                                (Role::Moon { host: h1, .. }, Role::Moon { host: h2, .. }) => h1 == h2,
                                _ => true,
                            };
                            if related {
                                assert!((pos[i] - pos[j]).length() >= 2.0 * rd - 1e-3, "n={n} sun={sun} step {step}: {i} ({a:?}) and {j} ({b:?}) touch");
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
    fn the_largest_takes_the_centre_and_glides_there() {
        let p = OrbitParams::default();
        let mut s = Solar::new(&[0, 1, 2, 3, 4], &p, false, 2.6, 1.0, 1.9, 3);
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
