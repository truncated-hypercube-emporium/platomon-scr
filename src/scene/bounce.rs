//! The bounce layout: every solid hops back and forth across the floor on
//! a parabolic arc, landing at each end of its path and leaving again.
//!
//! A path is a straight chord of a circle round the scene's centre, seen
//! from above. Through the centre it is a diameter, and the arc's top is
//! above the middle of the floor; offset, the chord is moved to the side,
//! still at right angles to the line from the centre (so every arc faces
//! the middle). The paths are spread evenly round the centre.
//!
//! Every hop takes the same time, so the solids keep their places in the
//! rhythm: each one's phase is picked when the layout is made so that no
//! two ever come within a solid's width of each other seen from above,
//! wherever their paths cross (the circle is widened until they don't).
//! That holds however high each one hops, so a solid's load can lift its
//! next hop ([`BounceParams::response`]) without any risk of a collision.
//!
//! The vertical modes hop in place instead: each solid straight up and
//! down over its own spot round the circle (spaced a solid's width apart),
//! as a wave running round it or all together.

use glam::Vec3A;
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

use crate::metrics::Channel;

/// Where the bouncing paths run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BounceMode {
    /// Every path through the centre: the arcs top out above the middle.
    #[default]
    Centre,
    /// Every path offset to the side, at right angles to the centre.
    Offset,
    /// Alternately one and the other.
    Both,
    /// Straight up and down, each in its own place round the circle, one
    /// after another (a wave running round it).
    Wave,
    /// Straight up and down, each in its own place, all together.
    Together,
}

impl BounceMode {
    pub const ALL: [BounceMode; 5] = [BounceMode::Centre, BounceMode::Offset, BounceMode::Both, BounceMode::Wave, BounceMode::Together];

    pub fn id(self) -> &'static str {
        match self {
            BounceMode::Centre => "centre",
            BounceMode::Offset => "offset",
            BounceMode::Both => "both",
            BounceMode::Wave => "wave",
            BounceMode::Together => "together",
        }
    }

    /// Shown name.
    pub fn label(self) -> &'static str {
        match self {
            BounceMode::Centre => "Through the centre",
            BounceMode::Offset => "Offset to the side",
            BounceMode::Both => "Both (alternating)",
            // (short enough to be shown whole in the drop-down)
            BounceMode::Wave => "Vert. wave",
            BounceMode::Together => "Vert. sync",
        }
    }

    /// Bouncing straight up and down in place.
    pub fn vertical(self) -> bool {
        matches!(self, BounceMode::Wave | BounceMode::Together)
    }
}

impl std::str::FromStr for BounceMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim().to_ascii_lowercase();
        let s = match s.as_str() {
            "center" | "through" | "middle" => "centre",
            "side" | "aside" => "offset",
            "mixed" | "alternate" | "alternating" => "both",
            "vertical" | "up" | "inplace" | "in-place" => "wave",
            "unison" | "vertical-together" => "together",
            other => other,
        };
        Self::ALL.into_iter().find(|m| m.id() == s).ok_or_else(|| format!("unknown bounce path '{s}' (centre|offset|both|wave|together)"))
    }
}

/// The bounce layout's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BounceParams {
    pub mode: BounceMode,
    /// How high a hop rises above where it lands, world units.
    pub height: f32,
    /// Seconds per hop, from one end of its path to the other.
    pub period: f32,
    /// How far an offset path runs from the centre, as a share of the
    /// circle's radius.
    pub offset: f32,
    /// 0 = every hop as high as the next; toward 1 = an idle solid's hops
    /// stay low and a busy one's rise to the full height (each hop takes
    /// its height when it leaves the floor).
    pub response: f32,
}

impl Default for BounceParams {
    fn default() -> Self {
        Self { mode: BounceMode::Centre, height: 4.0, period: 2.5, offset: 0.5, response: 0.5 }
    }
}

pub const HEIGHT_RANGE: (f32, f32) = (0.5, 12.0);
pub const PERIOD_RANGE: (f32, f32) = (0.5, 8.0);
pub const OFFSET_RANGE: (f32, f32) = (0.1, 0.9);
/// The lowest hop, as a share of the full height, at full response.
const LOWEST_HOP: f32 = 0.2;

impl BounceParams {
    /// Every value finite and in range.
    pub fn sanitized(self) -> Self {
        let d = Self::default();
        let fix = |v: f32, d: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        Self {
            mode: self.mode,
            height: fix(self.height, d.height, HEIGHT_RANGE.0, HEIGHT_RANGE.1),
            period: fix(self.period, d.period, PERIOD_RANGE.0, PERIOD_RANGE.1),
            offset: fix(self.offset, d.offset, OFFSET_RANGE.0, OFFSET_RANGE.1),
            response: fix(self.response, d.response, 0.0, 1.0),
        }
    }
}

/// One solid's path, seen from above: it runs along `along`, `side` from
/// the centre (along `normal`), `half` to either side of its middle.
#[derive(Debug, Clone, Copy)]
struct Path {
    along: Vec3A,
    normal: Vec3A,
    /// Share of the circle's radius the path is off the centre.
    side: f32,
    /// Where in the rhythm it is, 0..2 (0..1 out, 1..2 back).
    phase: f32,
    /// Hopping in place (straight up and down).
    still: bool,
}

impl Path {
    /// Its point seen from above at `u` (0..2) on a circle of `radius`.
    fn ground(&self, u: f32, radius: f32) -> Vec3A {
        if self.still {
            return self.normal * (self.side * radius);
        }
        let half = radius * (1.0 - self.side * self.side).max(0.0).sqrt();
        let s = travel(u);
        self.normal * (self.side * radius) + self.along * (half * (2.0 * s - 1.0))
    }
}

/// How far along its path a solid is at `u` (0..2): out, then back.
fn travel(u: f32) -> f32 {
    let u = u.rem_euclid(2.0);
    if u < 1.0 { u } else { 2.0 - u }
}

/// The bouncing solids.
#[derive(Debug, Clone)]
pub struct Bounces {
    params: BounceParams,
    /// By slot.
    paths: Vec<Path>,
    /// The height each one's current hop rises to.
    hop: Vec<f32>,
    /// Hops since the start, 0..2 (the rhythm repeats after two).
    t: f32,
    /// The circle the paths run in: its centre on the floor, and radius.
    pub centre: Vec3A,
    pub radius: f32,
    /// Where a solid's centre is when it lands.
    low: f32,
    /// How far from the centre a solid reaches, seen from above (with its
    /// size), and how high its centre gets.
    pub reach: f32,
    pub top: f32,
}

/// How closely the solids may pass seen from above: their largest width,
/// and a little more.
const CLEARANCE: f32 = 2.1;
/// Moments of the rhythm the paths are tried at, and phases tried.
const SAMPLES: usize = 96;
const PHASES: usize = 48;

impl Bounces {
    /// The paths for the slots in placement `order`, round `centre` (on the
    /// floor): at least `min_radius` across, with solids of radius up to
    /// `max_r` whose centres land at height `low`.
    pub fn new(order: &[usize], params: &BounceParams, centre: Vec3A, min_radius: f32, max_r: f32, low: f32) -> Self {
        let params = params.sanitized();
        let n = order.len();
        let mut paths: Vec<Path> = (0..n).map(|k| Self::path(params.mode, params.offset, k, n)).collect();
        // the circle, widened until no two solids pass too close
        let need = CLEARANCE * max_r;
        let mut radius = min_radius.max(need);
        if params.mode.vertical() {
            // in place: neighbours round the circle far enough apart, and
            // the rhythm a wave round it or all at once
            if n > 1 {
                radius = radius.max(need / (2.0 * (PI / n as f32).sin()) * 1.001);
            }
            let wave = params.mode == BounceMode::Wave;
            for (k, p) in paths.iter_mut().enumerate() {
                p.phase = if wave { k as f32 / n as f32 } else { 0.0 };
            }
        } else {
            for _ in 0..60 {
                if Self::schedule(&mut paths, radius, need) {
                    break;
                }
                radius *= 1.05;
            }
        }
        // (by slot)
        let mut by_slot = paths.clone();
        for (k, &slot) in order.iter().enumerate() {
            if let Some(p) = by_slot.get_mut(slot) {
                *p = paths[k];
            }
        }
        let height = params.height;
        Self {
            params,
            paths: by_slot,
            hop: vec![height; n],
            t: 0.0,
            centre,
            radius,
            low,
            reach: radius + max_r,
            top: low + height,
        }
    }

    /// Place `k` of `n`'s path (before its phase is picked).
    fn path(mode: BounceMode, side: f32, k: usize, n: usize) -> Path {
        if mode.vertical() {
            // a path of no length: a spot on the circle (one alone in the
            // middle), spread evenly round it
            let angle = TAU * k as f32 / n.max(1) as f32;
            let normal = Vec3A::new(angle.cos(), angle.sin(), 0.0);
            let along = Vec3A::new(-angle.sin(), angle.cos(), 0.0);
            return Path { along, normal, side: if n > 1 { 1.0 } else { 0.0 }, phase: 0.0, still: true };
        }
        let offset = match mode {
            BounceMode::Centre => false,
            BounceMode::Offset => true,
            BounceMode::Both => k % 2 == 1,
            BounceMode::Wave | BounceMode::Together => unreachable!(),
        };
        // diameters spread over half a turn (each covers both sides),
        // offset paths over a whole one (each keeps to its side)
        let (count, of) = match mode {
            BounceMode::Both => (if offset { n / 2 } else { n.div_ceil(2) }, k / 2),
            _ => (n, k),
        };
        let count = count.max(1) as f32;
        let angle = if offset { TAU * of as f32 / count + PI / (2.0 * count) } else { PI * of as f32 / count };
        let along = Vec3A::new(angle.cos(), angle.sin(), 0.0);
        let normal = Vec3A::new(-angle.sin(), angle.cos(), 0.0);
        Path { along, normal, side: if offset { side } else { 0.0 }, phase: 0.0, still: false }
    }

    /// The closest any two of `paths` come seen from above on a circle of
    /// `radius`, with their phases as they are.
    fn closest(paths: &[Path], radius: f32) -> f32 {
        let at: Vec<Vec<Vec3A>> =
            paths.iter().map(|p| (0..SAMPLES).map(|m| p.ground(p.phase + 2.0 * m as f32 / SAMPLES as f32, radius)).collect()).collect();
        let mut d = f32::INFINITY;
        for i in 0..at.len() {
            for j in 0..i {
                for m in 0..SAMPLES {
                    d = d.min((at[i][m] - at[j][m]).length());
                }
            }
        }
        d
    }

    /// Give the paths phases that keep the solids `need` apart seen from
    /// above on a circle of `radius`, if it can: first the solids crossing
    /// the middle one after another at even intervals (neighbouring paths
    /// in turn, which keeps them furthest apart), else phases picked one
    /// path after another as far from the others as they can be.
    fn schedule(paths: &mut [Path], radius: f32, need: f32) -> bool {
        let n = paths.len().max(1) as f32;
        for share in [1.0, 2.0] {
            for (k, p) in paths.iter_mut().enumerate() {
                p.phase = (share * k as f32 / n).rem_euclid(2.0);
            }
            if Self::closest(paths, radius) >= need {
                return true;
            }
        }
        // the paths through the middle in turn, the others fitted round them
        let through: Vec<usize> = (0..paths.len()).filter(|&k| paths[k].side == 0.0).collect();
        if !through.is_empty() && through.len() < paths.len() {
            for (j, &k) in through.iter().enumerate() {
                paths[k].phase = j as f32 / through.len() as f32;
            }
            let free: Vec<bool> = paths.iter().map(|p| p.side != 0.0).collect();
            if Self::pick(paths, radius, &free) >= need {
                return true;
            }
        }
        Self::pick(paths, radius, &vec![true; paths.len()]) >= need
    }

    /// Pick the `free` paths' phases, one after another, so that the closest
    /// any two solids come seen from above is as far as it can be (the
    /// others keep theirs); that distance.
    fn pick(paths: &mut [Path], radius: f32, free: &[bool]) -> f32 {
        let at = |p: &Path, m: usize| p.ground(p.phase + 2.0 * m as f32 / SAMPLES as f32, radius);
        // (the fixed ones first, as placed)
        let order: Vec<usize> = (0..paths.len()).filter(|&k| !free[k]).chain((0..paths.len()).filter(|&k| free[k])).collect();
        let fixed: Vec<Path> = (0..paths.len()).filter(|&k| !free[k]).map(|k| paths[k]).collect();
        let mut closest = Self::closest(&fixed, radius);
        for (pos, &k) in order.iter().enumerate() {
            if !free[k] {
                continue;
            }
            let placed = &order[..pos];
            let mut best = (f32::NEG_INFINITY, 0.0);
            for c in 0..PHASES {
                let mut p = paths[k];
                p.phase = 2.0 * c as f32 / PHASES as f32;
                let d = placed
                    .iter()
                    .copied()
                    .flat_map(|j| (0..SAMPLES).map(move |m| (j, m)))
                    .map(|(j, m)| (at(&p, m) - at(&paths[j], m)).length())
                    .fold(f32::INFINITY, f32::min);
                if d > best.0 + 1e-4 {
                    best = (d, p.phase);
                }
            }
            paths[k].phase = best.1;
            closest = closest.min(best.0);
        }
        closest
    }

    /// The settings it was made with.
    pub fn params(&self) -> &BounceParams {
        &self.params
    }

    /// Solid `slot`'s centre now.
    pub fn position(&self, slot: usize) -> Vec3A {
        let Some(p) = self.paths.get(slot) else { return self.centre + Vec3A::Z * self.low };
        let u = self.t + p.phase;
        let s = travel(u);
        let h = self.hop.get(slot).copied().unwrap_or(self.params.height);
        self.centre + p.ground(u, self.radius) + Vec3A::Z * (self.low + h * 4.0 * s * (1.0 - s))
    }

    /// Move on `dt` seconds; a hop leaving the floor takes its height from
    /// its solid's load.
    pub fn advance(&mut self, channels: &[Channel], dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let was = self.t;
        self.t = (self.t + dt / self.params.period).rem_euclid(2.0);
        let full = self.params.height;
        let r = self.params.response;
        for (i, p) in self.paths.iter().enumerate() {
            // (a hop starts each time its rhythm passes a whole number)
            let before = (was + p.phase).floor();
            let after = (was + p.phase + dt / self.params.period).floor();
            if after > before {
                let c = channels.get(i).copied().unwrap_or_default();
                let level = if c.available { c.level.clamp(0.0, 1.0) } else { 0.0 };
                self.hop[i] = full * (1.0 - r * (1.0 - LOWEST_HOP) * (1.0 - level));
            }
        }
    }

    /// Go on where `old` was in the rhythm (a preview's reload), with its
    /// hops' heights.
    pub fn carry(&mut self, old: &Bounces) {
        self.t = old.t;
        for (h, o) in self.hop.iter_mut().zip(&old.hop) {
            *h = o.min(self.params.height);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full(n: usize, level: f32) -> Vec<Channel> {
        vec![Channel { available: true, level, spin_y: 0.0, spin_x: 0.0, activity: level }; n]
    }

    /// The closest two solids come seen from above over the whole rhythm,
    /// and the lowest and highest their centres go.
    fn walk(b: &mut Bounces, n: usize, level: f32) -> (f32, f32, f32) {
        let (mut closest, mut low, mut high) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY);
        let ch = full(n, level);
        for _ in 0..2000 {
            b.advance(&ch, b.params.period * 2.0 / 1000.0);
            let p: Vec<Vec3A> = (0..n).map(|i| b.position(i)).collect();
            for i in 0..n {
                low = low.min(p[i].z);
                high = high.max(p[i].z);
                for j in 0..i {
                    let mut d = p[i] - p[j];
                    d.z = 0.0;
                    closest = closest.min(d.length());
                }
            }
        }
        (closest, low, high)
    }

    #[test]
    fn solids_never_meet_whatever_the_paths() {
        for mode in BounceMode::ALL {
            for n in 1..=9 {
                let order: Vec<usize> = (0..n).collect();
                let p = BounceParams { mode, ..BounceParams::default() };
                let mut b = Bounces::new(&order, &p, Vec3A::ZERO, 2.7, 1.2, 1.5);
                let (closest, low, high) = walk(&mut b, n, 1.0);
                if n > 1 {
                    // (sampled between the moments it was planned at)
                    assert!(closest >= CLEARANCE * 1.2 * 0.9, "{mode:?} x{n}: {closest} apart at radius {}", b.radius);
                }
                assert!((low - 1.5).abs() < 0.05, "lands at its height: {low}");
                assert!((high - 5.5).abs() < 0.05, "tops out at the full height: {high}");
                assert!(b.reach >= b.radius && b.top == 5.5);
            }
        }
    }

    #[test]
    fn paths_run_through_the_centre_or_beside_it() {
        let order: Vec<usize> = (0..4).collect();
        let centre = Vec3A::new(3.0, -2.0, 0.0);
        let through = Bounces::new(&order, &BounceParams::default(), centre, 6.0, 1.0, 1.0);
        let side = Bounces::new(&order, &BounceParams { mode: BounceMode::Offset, offset: 0.6, ..BounceParams::default() }, centre, 6.0, 1.0, 1.0);
        for (b, off) in [(&through, 0.0), (&side, 0.6)] {
            for p in &b.paths {
                // the path's line passes `off` of the radius from the centre, at
                // right angles to the way to it
                assert!((p.side - off).abs() < 1e-6);
                assert!(p.along.dot(p.normal).abs() < 1e-6);
                let mid = p.ground(0.5, b.radius);
                assert!((mid.length() - off * b.radius).abs() < 1e-3, "{mid}");
                assert!(mid.normalize_or_zero().dot(p.along).abs() < 1e-3);
                // its ends on the circle
                assert!((p.ground(0.0, b.radius).length() - b.radius).abs() < 1e-3);
            }
        }
        // through the centre: half a hop in, right above it, at the top
        let mut b = through.clone();
        let p0 = b.paths[0].phase;
        b.t = (0.5 - p0).rem_euclid(2.0);
        let top = b.position(0);
        assert!((top - centre).truncate().length() < 1e-3 && (top.z - 5.0).abs() < 1e-3, "{top}");
        // both: alternately
        let both = Bounces::new(&order, &BounceParams { mode: BounceMode::Both, ..BounceParams::default() }, centre, 6.0, 1.0, 1.0);
        assert_eq!(both.paths.iter().map(|p| p.side > 0.0).collect::<Vec<_>>(), [false, true, false, true]);
    }

    #[test]
    fn vertical_bounces_stay_in_place_as_a_wave_or_together() {
        let centre = Vec3A::new(3.0, -2.0, 0.0);
        for mode in [BounceMode::Wave, BounceMode::Together] {
            for n in [1usize, 2, 5, 12] {
                let order: Vec<usize> = (0..n).collect();
                let mut b = Bounces::new(&order, &BounceParams { mode, response: 0.0, ..BounceParams::default() }, centre, 4.0, 1.0, 1.0);
                let start: Vec<Vec3A> = (0..n).map(|i| b.position(i)).collect();
                let mut tops = vec![f32::NAN; n];
                let mut best = vec![f32::NEG_INFINITY; n];
                for m in 0..400 {
                    b.advance(&full(n, 1.0), b.params.period / 200.0);
                    for i in 0..n {
                        let p = b.position(i);
                        // straight up and down over its own spot
                        assert!((p - start[i]).truncate().length() < 1e-4, "{mode:?} x{n}: {i} moved {} -> {p}", start[i]);
                        if p.z > best[i] {
                            best[i] = p.z;
                            tops[i] = m as f32;
                        }
                    }
                }
                if n == 1 {
                    assert!((start[0] - centre).truncate().length() < 1e-4, "alone, in the middle");
                    continue;
                }
                // spread round the circle, a solid's width apart
                for i in 0..n {
                    assert!(((start[i] - centre).truncate().length() - b.radius).abs() < 1e-3);
                    for j in 0..i {
                        assert!((start[i] - start[j]).truncate().length() >= CLEARANCE * 1.0 - 1e-3);
                    }
                }
                // together: all at the top at once; a wave: one after another
                let distinct = {
                    let mut t: Vec<i32> = tops.iter().map(|t| (*t / 2.0).round() as i32).collect();
                    t.sort();
                    t.dedup();
                    t.len()
                };
                if mode == BounceMode::Together {
                    assert_eq!(distinct, 1, "{tops:?}");
                } else {
                    assert!(distinct >= n.min(4), "{tops:?}");
                }
            }
        }
    }

    #[test]
    fn load_lifts_the_next_hop() {
        let order: Vec<usize> = (0..3).collect();
        let mut b = Bounces::new(&order, &BounceParams { response: 1.0, ..BounceParams::default() }, Vec3A::ZERO, 5.0, 1.0, 1.0);
        // (the hops in the air when it starts are full height)
        walk(&mut b, 3, 0.0);
        let (_, _, idle) = walk(&mut b, 3, 0.0);
        assert!((idle - (1.0 + 4.0 * LOWEST_HOP)).abs() < 0.05, "idle hops stay low: {idle}");
        let (_, _, busy) = walk(&mut b, 3, 1.0);
        assert!((busy - 5.0).abs() < 0.05, "{busy}");
        // no response: every hop full height
        let mut flat = Bounces::new(&order, &BounceParams { response: 0.0, ..BounceParams::default() }, Vec3A::ZERO, 5.0, 1.0, 1.0);
        let (_, _, h) = walk(&mut flat, 3, 0.0);
        assert!((h - 5.0).abs() < 0.05);
        // a hop never jumps: from one moment to the next it moves a little
        let mut b = Bounces::new(&order, &BounceParams { response: 1.0, ..BounceParams::default() }, Vec3A::ZERO, 5.0, 1.0, 1.0);
        let mut last = b.position(0);
        for k in 0..400 {
            b.advance(&full(3, if k % 50 < 25 { 0.0 } else { 1.0 }), 0.01);
            let now = b.position(0);
            assert!((now - last).length() < 0.25, "step {k}: {last} -> {now}");
            last = now;
        }
    }

    #[test]
    fn params_parse_and_stay_in_range() {
        assert_eq!("center".parse::<BounceMode>(), Ok(BounceMode::Centre));
        assert_eq!("Both".parse::<BounceMode>(), Ok(BounceMode::Both));
        assert!("sideways".parse::<BounceMode>().is_err());
        assert_eq!("vertical".parse::<BounceMode>(), Ok(BounceMode::Wave));
        assert_eq!("Together".parse::<BounceMode>(), Ok(BounceMode::Together));
        let p = BounceParams { height: f32::NAN, period: 100.0, offset: -1.0, response: 2.0, ..BounceParams::default() }.sanitized();
        assert_eq!((p.height, p.period, p.offset, p.response), (4.0, PERIOD_RANGE.1, OFFSET_RANGE.0, 1.0));
    }
}
