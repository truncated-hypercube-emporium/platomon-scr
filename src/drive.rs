//! Per-solid inputs: which metric drives each solid's size, spin, colour,
//! complexity (its shape), curvature, truncation and expansion, as the metric's value
//! or as how much it changed over a period (delta).
//!
//! A solid is described by a [`Binding`], written
//! `SHAPE|SIZE|SPIN|COLOUR|COMPLEXITY[|CURVATURE[|TRUNCATION[|EXPANSION]]]`: `SHAPE` is
//! a solid id or `auto`, each input a metric (`cpu`, `nic:Ethernet`, ...),
//! `delta:METRIC` for its change, or `off`. `CURVATURE` is a value from -10
//! to +10, alone (fixed) or as `VALUE@INPUT` (flat when the input is idle,
//! `VALUE` at full load), or `VALUE@INPUT@both` (both ways: `-VALUE` when
//! idle, flat at half load, `VALUE` at full load). `TRUNCATION` is a factor
//! from 0 to 1, alone (fixed), as `VALUE@INPUT` (none when idle, `VALUE` at
//! full load) or `VALUE@INPUT@inv` (inverted: `VALUE` when idle, none at
//! full load). `EXPANSION` is an input: as its load rises the solid's faces
//! fly apart, whole when idle, as far as the Expansion radius at full load
//! (the older `SIZE@explode` reads as the size input driving it too).
//! [`Drives`] turns the metrics' channels into each solid's channel every
//! frame.

use std::collections::VecDeque;

use crate::metrics::{Channel, Ema, MetricSpec, MetricsState, Reading, RollingPeak};
use crate::scene::sdf::{CURVATURE_RANGE, SolidKind, TRUNCATION_RANGE};

/// Inputs per solid: size, spin, colour, complexity, curvature, truncation,
/// expansion.
pub const INPUTS: usize = 7;

/// Most solids the Metrics dialog sets up.
pub const MAX_SOLIDS: usize = 12;
/// Delta period, seconds.
pub const DELTA_PERIOD_RANGE: (f32, f32) = (1.0, 600.0);
pub const DELTA_PERIOD_DEFAULT: f32 = 10.0;
const DELTA_PREFIX: &str = "delta:";
/// How often a delta input remembers its value, seconds.
const SAMPLE_EVERY: f32 = 0.1;
/// A change this small (of the 0..=1 value) never reads as full scale.
const DELTA_FLOOR: f64 = 0.05;
/// The delta's rolling peak fades by this fraction a second.
const DELTA_DECAY: f64 = 0.02;
/// Delta outputs settle with this time constant, seconds.
const DELTA_TAU: f32 = 0.35;
/// A complexity-driven solid changes shape only once its input is this far
/// (in steps) past the middle between two shapes.
const SHAPE_HYSTERESIS: f32 = 0.35;

/// What an input drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drive {
    Size,
    Spin,
    Color,
    Complexity,
    Curvature,
    Truncation,
    /// How far its faces fly apart.
    Expansion,
}

impl Drive {
    pub const ALL: [Drive; INPUTS] =
        [Drive::Size, Drive::Spin, Drive::Color, Drive::Complexity, Drive::Curvature, Drive::Truncation, Drive::Expansion];

    pub fn id(self) -> &'static str {
        match self {
            Drive::Size => "size",
            Drive::Spin => "spin",
            Drive::Color => "colour",
            Drive::Complexity => "complexity",
            Drive::Curvature => "curvature",
            Drive::Truncation => "truncation",
            Drive::Expansion => "expansion",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Drive::Size => "Size",
            Drive::Spin => "Spin",
            Drive::Color => "Colour",
            Drive::Complexity => "Complexity",
            Drive::Curvature => "Curvature",
            Drive::Truncation => "Truncation",
            Drive::Expansion => "Expansion",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// One input: a metric (or none), absolute or its change.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Input {
    pub metric: Option<MetricSpec>,
    /// The change over the delta period instead of the value.
    pub delta: bool,
}

impl Input {
    pub const OFF: Input = Input { metric: None, delta: false };

    pub fn abs(m: MetricSpec) -> Self {
        Self { metric: Some(m), delta: false }
    }

    /// `off`, `METRIC` or `delta:METRIC`.
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s.is_empty() || ["off", "none"].iter().any(|o| s.eq_ignore_ascii_case(o)) {
            return Ok(Self::OFF);
        }
        let (delta, m) = match s.get(..DELTA_PREFIX.len()) {
            Some(p) if p.eq_ignore_ascii_case(DELTA_PREFIX) => (true, &s[DELTA_PREFIX.len()..]),
            _ => (false, s),
        };
        Ok(Self { metric: Some(MetricSpec::parse(m)?), delta })
    }

    pub fn text(&self) -> String {
        match (&self.metric, self.delta) {
            (None, _) => "off".into(),
            (Some(m), false) => m.key(),
            (Some(m), true) => format!("{DELTA_PREFIX}{}", m.key()),
        }
    }
}

/// A curvature value as text: whole numbers without a point (`-6`, `2.5`).
pub fn curvature_text(c: f32) -> String {
    let c = (c * 10.0).round() / 10.0;
    if c.fract() == 0.0 { format!("{}", c as i32) } else { format!("{c:.1}") }
}

/// The curvature field's both-ways marker: `VALUE@INPUT@both`.
const BOTH: &str = "both";

/// A solid's curvature setting.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Curve {
    /// -10..=10: the curvature (input off), or what full load reaches.
    pub value: f32,
    /// With an input: it sweeps from -value (idle) through flat to +value.
    pub both: bool,
}

impl Curve {
    pub const FLAT: Curve = Curve { value: 0.0, both: false };

    pub fn fixed(value: f32) -> Self {
        Self { value, both: false }
    }

    /// The curvature at input level `l` (0..=1).
    pub fn at(self, l: f32) -> f32 {
        let l = l.clamp(0.0, 1.0);
        if self.both { self.value * (2.0 * l - 1.0) } else { self.value * l }
    }
}

/// A truncation factor as text: `0.35`, `1`, `0.5`.
pub fn truncation_text(t: f32) -> String {
    let s = format!("{:.2}", (t * 100.0).round() / 100.0);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The truncation field's inverted marker: `VALUE@INPUT@inv`.
const INV: &str = "inv";

/// The size field's old explode marker, `SIZE@explode`: read as the size
/// input driving expansion too.
const EXPLODE: &str = "explode";

/// A solid's truncation setting.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Trunc {
    /// 0..=1: the truncation (input off), or what full load reaches.
    pub value: f32,
    /// With an input: inverted, `value` when idle, none at full load.
    pub invert: bool,
}

impl Trunc {
    pub const NONE: Trunc = Trunc { value: 0.0, invert: false };

    pub fn fixed(value: f32) -> Self {
        Self { value, invert: false }
    }

    /// The truncation at input level `l` (0..=1).
    pub fn at(self, l: f32) -> f32 {
        let l = l.clamp(0.0, 1.0);
        if self.invert { self.value * (1.0 - l) } else { self.value * l }
    }
}

/// `VALUE`, `VALUE@INPUT` or `VALUE@INPUT@inv` (a truncation factor, what
/// scales it, and whether inverted).
fn parse_truncation(s: &str) -> Result<(f32, Input, bool), String> {
    let mut parts = s.split('@').map(str::trim);
    let v = parts.next().unwrap_or("");
    let (v, input) = match parts.next() {
        Some(i) => (v, Input::parse(i)?),
        None if v.eq_ignore_ascii_case("off") || v.is_empty() => ("0", Input::OFF),
        None => (v, Input::OFF),
    };
    let invert = match parts.next() {
        None => false,
        Some(b) if b.eq_ignore_ascii_case(INV) && input.metric.is_some() => true,
        Some(b) => return Err(format!("truncation '{s}': '@{b}' (only VALUE@INPUT@{INV})")),
    };
    if parts.next().is_some() {
        return Err(format!("truncation '{s}': expected VALUE, VALUE@INPUT or VALUE@INPUT@{INV}"));
    }
    let t = v.parse::<f32>().ok().filter(|t| t.is_finite()).ok_or_else(|| format!("truncation '{v}': a number from 0 to 1"))?;
    if !(TRUNCATION_RANGE.0..=TRUNCATION_RANGE.1).contains(&t) {
        return Err(format!("truncation {t}: from 0 (none) to 1 (cut to the edges' midpoints)"));
    }
    Ok((t, input, invert))
}

/// `VALUE`, `VALUE@INPUT` or `VALUE@INPUT@both` (a curvature, what scales
/// it, and whether it scales both ways).
fn parse_curvature(s: &str) -> Result<(f32, Input, bool), String> {
    let mut parts = s.split('@').map(str::trim);
    let v = parts.next().unwrap_or("");
    let (v, input) = match parts.next() {
        Some(i) => (v, Input::parse(i)?),
        None if v.eq_ignore_ascii_case("off") || v.is_empty() => ("0", Input::OFF),
        None => (v, Input::OFF),
    };
    let both = match parts.next() {
        None => false,
        Some(b) if b.eq_ignore_ascii_case(BOTH) && input.metric.is_some() => true,
        Some(b) => return Err(format!("curvature '{s}': '@{b}' (only VALUE@INPUT@{BOTH})")),
    };
    if parts.next().is_some() {
        return Err(format!("curvature '{s}': expected VALUE, VALUE@INPUT or VALUE@INPUT@{BOTH}"));
    }
    let c = v.parse::<f32>().ok().filter(|c| c.is_finite()).ok_or_else(|| format!("curvature '{v}': a number from -10 to 10"))?;
    if !(CURVATURE_RANGE.0..=CURVATURE_RANGE.1).contains(&c) {
        return Err(format!("curvature {c}: from -10 (hyperboloid) to 10 (spherical)"));
    }
    Ok((c, input, both))
}

/// One solid: its shape, its inputs (in [`Drive::ALL`] order), its
/// curvature and its truncation.
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    /// `None` = automatic.
    pub solid: Option<SolidKind>,
    pub inputs: [Input; INPUTS],
    /// Curvature, -10..=10: the solid's (input off), or what it reaches at
    /// its curvature input's full load (flat when idle).
    pub curvature: f32,
    /// The curvature input sweeps both ways: -curvature idle, +curvature at full load.
    pub curve_both: bool,
    /// Truncation factor, 0..=1: the solid's (input off), or what it
    /// reaches at its truncation input's full load (none when idle).
    pub truncation: f32,
    /// The truncation input is inverted: the factor when idle, none at full load.
    pub trunc_invert: bool,
}

impl Eq for Binding {}

impl Binding {
    /// The classic solid: `metric` drives size, spin and colour.
    pub fn of(metric: MetricSpec) -> Self {
        let i = Input::abs(metric);
        Self {
            solid: None,
            inputs: [i.clone(), i.clone(), i, Input::OFF, Input::OFF, Input::OFF, Input::OFF],
            curvature: 0.0,
            curve_both: false,
            truncation: 0.0,
            trunc_invert: false,
        }
    }

    /// `SHAPE|SIZE|SPIN|COLOUR|COMPLEXITY|CURVATURE|TRUNCATION|EXPANSION`;
    /// missing spin and colour follow size, missing complexity and
    /// expansion are off, missing curvature and truncation 0.
    pub fn parse(s: &str) -> Result<Self, String> {
        let f: Vec<&str> = s.split('|').map(str::trim).collect();
        if f.len() < 2 || f.len() > 8 {
            return Err(format!("expected SHAPE|SIZE|SPIN|COLOUR|COMPLEXITY|CURVATURE|TRUNCATION|EXPANSION, got '{s}'"));
        }
        let solid = match f[0] {
            "" => None,
            v if v.eq_ignore_ascii_case("auto") => None,
            v => Some(SolidKind::from_id(v).ok_or_else(|| format!("unknown solid '{v}' (see --list solids)"))?),
        };
        let (size, explode) = match f[1].rsplit_once('@') {
            Some((m, e)) if e.trim().eq_ignore_ascii_case(EXPLODE) => (m, true),
            Some((_, e)) => return Err(format!("size '{}': '@{e}' (only SIZE@{EXPLODE})", f[1])),
            None => (f[1], false),
        };
        let size = Input::parse(size)?;
        let at = |k: usize, d: &Input| f.get(k).map_or(Ok(d.clone()), |v| Input::parse(v));
        let (curvature, curve_in, curve_both) = match f.get(5) {
            Some(v) => parse_curvature(v).map_err(|e| format!("'{s}': {e}"))?,
            None => (0.0, Input::OFF, false),
        };
        let (truncation, trunc_in, trunc_invert) = match f.get(6) {
            Some(v) => parse_truncation(v).map_err(|e| format!("'{s}': {e}"))?,
            None => (0.0, Input::OFF, false),
        };
        // (the old explode marker: the size input expands it too)
        let expansion = at(7, if explode { &size } else { &Input::OFF })?;
        let inputs = [size.clone(), at(2, &size)?, at(3, &size)?, at(4, &Input::OFF)?, curve_in, trunc_in, expansion];
        if inputs.iter().all(|i| i.metric.is_none()) {
            return Err(format!("'{s}': a solid needs at least one input"));
        }
        Ok(Self { solid, inputs, curvature, curve_both, truncation, trunc_invert })
    }

    /// Its curvature setting.
    pub fn curve(&self) -> Curve {
        Curve { value: self.curvature, both: self.curve_both && self.inputs[4].metric.is_some() }
    }

    /// Its truncation setting.
    pub fn trunc(&self) -> Trunc {
        Trunc { value: self.truncation, invert: self.trunc_invert && self.inputs[5].metric.is_some() }
    }

    /// The binding's text; the curvature, truncation and expansion fields
    /// only when set (curvature and truncation `0` when only a later one is).
    pub fn text(&self) -> String {
        let shape = self.solid.map_or("auto", |k| k.id());
        let inputs: Vec<String> = self.inputs[..4].iter().map(Input::text).collect();
        let expand = &self.inputs[6];
        let expand_tail = if expand.metric.is_some() { format!("|{}", expand.text()) } else { String::new() };
        let trunc = &self.inputs[5];
        let trunc_tail = match (trunc.metric.is_some(), self.truncation != 0.0) {
            (false, false) if expand_tail.is_empty() => String::new(),
            (false, _) => format!("|{}", truncation_text(self.truncation)),
            (true, _) => format!("|{}@{}{}", truncation_text(self.truncation), trunc.text(), if self.trunc_invert { "@inv" } else { "" }),
        };
        let curve = &self.inputs[4];
        let tail = match (curve.metric.is_some(), self.curvature != 0.0) {
            (false, false) if trunc_tail.is_empty() => String::new(),
            (false, _) => format!("|{}", curvature_text(self.curvature)),
            (true, _) => format!("|{}@{}{}", curvature_text(self.curvature), curve.text(), if self.curve_both { "@both" } else { "" }),
        };
        format!("{shape}|{}{tail}{trunc_tail}{expand_tail}", inputs.join("|"))
    }

    pub fn input(&self, d: Drive) -> &Input {
        &self.inputs[d.index()]
    }

    /// The metric the solid is known by: its size input's, else the first set.
    pub fn primary(&self) -> Option<&MetricSpec> {
        self.inputs.iter().find_map(|i| i.metric.as_ref())
    }
}

/// The shapes from simplest to most complex.
pub fn ladder() -> Vec<SolidKind> {
    let mut l = SolidKind::ALL.to_vec();
    l.sort_by(|a, b| a.complexity().total_cmp(&b.complexity()));
    l
}

/// A delta input's memory: its value over the last period.
#[derive(Debug, Clone)]
struct Delta {
    hist: VecDeque<(f32, [f32; 3])>,
    next: f32,
    peak: RollingPeak,
    out: [Ema; 3],
}

impl Delta {
    fn new() -> Self {
        Self { hist: VecDeque::new(), next: 0.0, peak: RollingPeak::new(DELTA_FLOOR, DELTA_DECAY), out: [Ema::new(DELTA_TAU); 3] }
    }

    /// How far `now` is from the value `period` seconds ago (the oldest
    /// remembered until then), each 0..=1 of the largest change lately.
    fn step(&mut self, t: f32, now: [f32; 3], period: f32, dt: f32) -> [f32; 3] {
        if t >= self.next {
            self.hist.push_back((t, now));
            self.next = t + SAMPLE_EVERY;
        }
        while self.hist.len() > 1 && self.hist[1].0 <= t - period {
            self.hist.pop_front();
        }
        let then = self.hist.front().map_or(now, |h| h.1);
        let d = [0, 1, 2].map(|k| (now[k] - then[k]).abs());
        let p = self.peak.update(d.iter().copied().fold(0.0, f32::max) as f64, dt as f64) as f32;
        [0, 1, 2].map(|k| self.out[k].update((d[k] / p).clamp(0.0, 1.0), dt).clamp(0.0, 1.0))
    }
}

#[derive(Debug, Clone)]
struct Link {
    /// Index into the sources.
    src: Option<usize>,
    delta: Option<Delta>,
}

/// Every solid's inputs, fed from one [`MetricsState`] over the distinct
/// metrics they use ([`Drives::sources`]).
pub struct Drives {
    sources: Vec<MetricSpec>,
    links: Vec<[Link; INPUTS]>,
    /// Each solid's curvature setting, and its curvature now.
    curve_set: Vec<Curve>,
    curvature: Vec<f32>,
    /// Each solid's truncation setting, and its truncation now.
    trunc_set: Vec<Trunc>,
    truncation: Vec<f32>,
    /// Each solid's expansion now, 0 (whole) ..= 1 (as far as it flies).
    expansion: Vec<f32>,
    /// Each solid's inputs (to match them up with a previous run's).
    inputs: Vec<[Input; INPUTS]>,
    /// Complexity: the shape each solid starts from (its index in the
    /// ladder) and the step it is on now.
    base: Vec<usize>,
    step: Vec<usize>,
    ladder: Vec<SolidKind>,
    period: f32,
    t: f32,
    channels: Vec<Channel>,
    color: Vec<Channel>,
}

impl Drives {
    /// `solids`: each solid's shape at rest, its inputs, and its curvature
    /// and truncation settings.
    pub fn new(solids: &[(SolidKind, [Input; INPUTS], Curve, Trunc)], period: f32) -> Self {
        let mut sources: Vec<MetricSpec> = Vec::new();
        // primary metrics first, so the stats bar follows the solids
        let order = solids.iter().flat_map(|(_, ins, _, _)| ins.iter()).filter_map(|i| i.metric.as_ref());
        for m in order {
            if !sources.contains(m) {
                sources.push(m.clone());
            }
        }
        let links = solids
            .iter()
            .map(|(_, ins, _, _)| {
                ins.clone().map(|i| Link {
                    src: i.metric.as_ref().and_then(|m| sources.iter().position(|s| s == m)),
                    delta: (i.delta && i.metric.is_some()).then(Delta::new),
                })
            })
            .collect();
        let ladder = ladder();
        let base: Vec<usize> = solids.iter().map(|(k, ..)| ladder.iter().position(|l| l == k).unwrap_or(0)).collect();
        let curve_set: Vec<Curve> =
            solids.iter().map(|s| Curve { value: s.2.value.clamp(CURVATURE_RANGE.0, CURVATURE_RANGE.1), both: s.2.both && s.1[4].metric.is_some() }).collect();
        // (an input starts the solid flat, until it has a reading)
        let curvature = solids.iter().zip(&curve_set).map(|(s, c)| if s.1[4].metric.is_some() { 0.0 } else { c.value }).collect();
        let value = |t: f32| if t.is_finite() { t.clamp(TRUNCATION_RANGE.0, TRUNCATION_RANGE.1) } else { 0.0 };
        let trunc_set: Vec<Trunc> = solids.iter().map(|s| Trunc { value: value(s.3.value), invert: s.3.invert && s.1[5].metric.is_some() }).collect();
        // (an input starts it untruncated, until it has a reading)
        let truncation = solids.iter().zip(&trunc_set).map(|(s, t)| if s.1[5].metric.is_some() { 0.0 } else { t.value }).collect();
        let n = solids.len();
        let period = if period.is_finite() { period.clamp(DELTA_PERIOD_RANGE.0, DELTA_PERIOD_RANGE.1) } else { DELTA_PERIOD_DEFAULT };
        Self {
            sources,
            links,
            curve_set,
            curvature,
            trunc_set,
            truncation,
            expansion: vec![0.0; n],
            inputs: solids.iter().map(|s| s.1.clone()).collect(),
            step: vec![0; n],
            base,
            ladder,
            period,
            t: 0.0,
            channels: vec![Channel::default(); n],
            color: vec![Channel::default(); n],
        }
    }

    /// The distinct metrics the solids use (what the [`MetricsState`] reads).
    pub fn sources(&self) -> &[MetricSpec] {
        &self.sources
    }

    pub fn len(&self) -> usize {
        self.links.len()
    }

    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    /// Advance by `dt` seconds with the metrics' smoothed channels.
    pub fn tick(&mut self, m: &MetricsState, dt: f32) {
        self.t += dt.max(0.0);
        let (t, period) = (self.t, self.period);
        for (i, links) in self.links.iter_mut().enumerate() {
            // each input's (available, [level, spin y, spin x], activity)
            let mut vals = [(false, [0.0f32; 3], 0.0f32); INPUTS];
            for (v, l) in vals.iter_mut().zip(links.iter_mut()) {
                let Some(src) = l.src.filter(|&s| s < m.len()) else { continue };
                let c = m.channel(src);
                let now = [c.level, c.spin_y, c.spin_x];
                *v = match &mut l.delta {
                    Some(d) if c.available => {
                        let x = d.step(t, now, period, dt);
                        (true, x, x[0])
                    }
                    _ => (c.available, now, c.activity),
                };
            }
            let [size, spin, color, cplx, curve, trunc, expand] = vals;
            let on = |d: Drive, v: (bool, [f32; 3], f32)| links[d.index()].src.is_some() && v.0;
            self.channels[i] = Channel {
                available: vals.iter().zip(Drive::ALL).any(|(&v, d)| on(d, v)),
                level: if on(Drive::Size, size) { size.1[0] } else { 0.0 },
                spin_y: if on(Drive::Spin, spin) { spin.1[1] } else { 0.0 },
                spin_x: if on(Drive::Spin, spin) { spin.1[2] } else { 0.0 },
                activity: if on(Drive::Size, size) { size.2 } else { 0.0 },
            };
            self.color[i] =
                Channel { available: on(Drive::Color, color), level: if on(Drive::Color, color) { color.1[0] } else { 0.0 }, ..Channel::default() };
            // curvature: the setting, scaled by its input when it has one
            // (one way or both; an unavailable input leaves the solid flat)
            self.curvature[i] = if links[Drive::Curvature.index()].src.is_some() {
                if curve.0 { self.curve_set[i].at(curve.1[0]) } else { 0.0 }
            } else {
                self.curve_set[i].value
            };
            // truncation: likewise (an unavailable input leaves it untruncated)
            self.truncation[i] = if links[Drive::Truncation.index()].src.is_some() {
                if trunc.0 { self.trunc_set[i].at(trunc.1[0]) } else { 0.0 }
            } else {
                self.trunc_set[i].value
            };
            // expansion: its input's level (whole without one, or while it
            // has no reading)
            self.expansion[i] = if on(Drive::Expansion, expand) { expand.1[0].clamp(0.0, 1.0) } else { 0.0 };
            if on(Drive::Complexity, cplx) {
                let steps = self.ladder.len() - 1 - self.base[i];
                let target = cplx.1[0].clamp(0.0, 1.0) * steps as f32;
                let cur = self.step[i] as f32;
                if (target - cur).abs() > 0.5 + SHAPE_HYSTERESIS {
                    self.step[i] = (target.round() as usize).min(steps);
                }
            }
        }
    }

    /// Each solid's channel: size and activity from its size input, spin
    /// from its spin input.
    pub fn channels(&self) -> &[Channel] {
        &self.channels
    }

    /// Each solid's colour input, as a channel (its level is the value).
    pub fn color_channels(&self) -> &[Channel] {
        &self.color
    }

    /// Each solid's curvature now, -10..=10.
    pub fn curvatures(&self) -> &[f32] {
        &self.curvature
    }

    /// Each solid's truncation factor now, 0..=1.
    pub fn truncations(&self) -> &[f32] {
        &self.truncation
    }

    /// Each solid's expansion now: 0 (whole) ..= 1 (its faces as far out as
    /// they fly).
    pub fn expansions(&self) -> &[f32] {
        &self.expansion
    }

    /// Carry on from `old` (the drives before a settings change): each
    /// solid whose input is the same keeps that input's memory (a delta's
    /// history), and one with the same shape and complexity input keeps the
    /// step it climbed to, so nothing restarts.
    pub fn inherit(&mut self, old: &Drives) {
        self.t = old.t;
        for i in 0..self.links.len().min(old.links.len()) {
            for d in 0..INPUTS {
                if self.inputs[i][d] == old.inputs[i][d] {
                    self.links[i][d].delta.clone_from(&old.links[i][d].delta);
                }
            }
            let c = Drive::Complexity.index();
            if self.base[i] == old.base[i] && self.inputs[i][c] == old.inputs[i][c] {
                self.step[i] = old.step[i];
            }
        }
    }

    /// Each solid's shape now.
    pub fn shapes(&self) -> impl Iterator<Item = SolidKind> + '_ {
        self.base.iter().zip(&self.step).map(|(&b, &s)| self.ladder[(b + s).min(self.ladder.len() - 1)])
    }

    /// Each solid's reading for its tag: its primary metric's.
    pub fn readings<'a>(&self, m: &'a MetricsState) -> Vec<Option<&'a Reading>> {
        let all = m.readings();
        self.links.iter().map(|l| l.iter().find_map(|x| x.src).and_then(|s| all.get(s).copied())).collect()
    }

    /// Each solid's activity weight: its primary metric's kind's.
    pub fn weights(&self, w: &crate::config::Weights) -> Vec<f32> {
        self.links
            .iter()
            .map(|l| l.iter().find_map(|x| x.src).map_or(0.0, |s| w.get(self.sources[s].kind)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collector::RawMetrics;
    use crate::config::Config;

    fn spec(s: &str) -> MetricSpec {
        MetricSpec::parse(s).unwrap()
    }

    #[test]
    fn bindings_round_trip_and_default_sensibly() {
        let b = Binding::parse("auto|cpu").unwrap();
        assert_eq!(b, Binding::of(spec("cpu")));
        assert_eq!(b.text(), "auto|cpu|cpu|cpu|off");
        let b = Binding::parse("cube|off|delta:ram|nic:Ethernet 2|delta:disk-dev:C:\\").unwrap();
        assert_eq!(b.solid, Some(SolidKind::Cube));
        assert_eq!(b.inputs[0], Input::OFF);
        assert_eq!(b.inputs[1], Input { metric: Some(spec("ram")), delta: true });
        assert_eq!(b.primary(), Some(&spec("ram")));
        assert_eq!(Binding::parse(&b.text()).unwrap(), b);
        assert!(Binding::parse("auto|off|off|off|off").is_err(), "no input");
        assert!(Binding::parse("cpu").is_err(), "no shape field");
        assert!(Binding::parse("blob|cpu").is_err());
        assert!(Binding::parse("auto|fan").is_err());
        assert_eq!(Binding::parse("auto|cpu-temp|cpu:2|gpu-volt").unwrap().text(), "auto|cpu-temp|cpu:2|gpu-volt|off");
        assert_eq!(Input::parse("DELTA:gpu").unwrap().text(), "delta:gpu");
        // expansion: the eighth field, an input (curvature and truncation
        // written as 0 before it); the old explode marker on the size field
        // reads as the size input expanding it too
        let b = Binding::parse("cube|cpu|cpu|cpu|off|0|0|delta:gpu").unwrap();
        assert_eq!(b.inputs[6], Input { metric: Some(spec("gpu")), delta: true });
        assert_eq!(b.text(), "cube|cpu|cpu|cpu|off|0|0|delta:gpu");
        assert_eq!(Binding::parse(&b.text()).unwrap(), b);
        let b = Binding::parse("cube|delta:cpu@explode").unwrap();
        assert!(b.inputs[6] == b.inputs[0] && b.inputs[1] == b.inputs[0] && b.inputs[0] == Input { metric: Some(spec("cpu")), delta: true });
        assert_eq!(b.text(), "cube|delta:cpu|delta:cpu|delta:cpu|off|0|0|delta:cpu");
        assert_eq!(Binding::parse("cube|cpu").unwrap().inputs[6], Input::OFF);
        assert_eq!(Binding::parse("auto|off|off|off|off|0|0|ram").unwrap().primary(), Some(&spec("ram")), "expansion alone is an input");
        assert!(Binding::parse("cube|cpu@boom").is_err());
        assert!(Binding::parse("cube|cpu|cpu|cpu|off|0|0|cpu|x").is_err(), "nine fields");
        // curvature: fixed, or scaled by an input; only written when set
        let b = Binding::parse("auto|cpu|cpu|cpu|off|-6").unwrap();
        assert_eq!((b.curvature, b.inputs[4].clone()), (-6.0, Input::OFF));
        assert_eq!(b.text(), "auto|cpu|cpu|cpu|off|-6");
        let b = Binding::parse("cube|ram|ram|ram|off|7.5@delta:cpu-temp").unwrap();
        assert_eq!(b.curvature, 7.5);
        assert_eq!(b.inputs[4], Input { metric: Some(spec("cpu-temp")), delta: true });
        assert_eq!(Binding::parse(&b.text()).unwrap(), b);
        assert_eq!(Binding::parse("auto|cpu|cpu|cpu|off|0").unwrap().text(), "auto|cpu|cpu|cpu|off");
        assert_eq!(Binding::parse("auto|off|off|off|off|4@gpu").unwrap().primary(), Some(&spec("gpu")), "curvature alone is an input");
        assert!(Binding::parse("auto|cpu|cpu|cpu|off|11").is_err());
        assert!(Binding::parse("auto|cpu|cpu|cpu|off|bent").is_err());
        assert!(Binding::parse("auto|cpu|cpu|cpu|off|5@fan").is_err());
        let b = Binding::parse("auto|cpu|cpu|cpu|off|-6@gpu-temp@BOTH").unwrap();
        assert_eq!((b.curvature, b.curve_both, b.curve()), (-6.0, true, Curve { value: -6.0, both: true }));
        assert_eq!(b.text(), "auto|cpu|cpu|cpu|off|-6@gpu-temp@both");
        assert!(Binding::parse("auto|cpu|cpu|cpu|off|6@both").is_err(), "both ways needs an input");
        assert!(Binding::parse("auto|cpu|cpu|cpu|off|6@cpu@twice").is_err());
        assert_eq!((Curve { value: 4.0, both: true }.at(0.0), Curve { value: 4.0, both: true }.at(0.5), Curve::fixed(4.0).at(0.5)), (-4.0, 0.0, 2.0));
    }

    #[test]
    fn curvature_follows_its_input() {
        let solids = [
            (SolidKind::Cube, Binding::parse("cube|cpu|cpu|cpu|off|-8").unwrap().inputs, Curve::fixed(-8.0), Trunc::NONE),
            (SolidKind::Cube, Binding::parse("cube|cpu|cpu|cpu|off|10@cpu").unwrap().inputs, Curve::fixed(10.0), Trunc::NONE),
            (SolidKind::Cube, Binding::parse("cube|cpu|cpu|cpu|off|-10@gpu").unwrap().inputs, Curve::fixed(-10.0), Trunc::NONE),
            (SolidKind::Cube, Binding::parse("cube|cpu|cpu|cpu|off|10@cpu@both").unwrap().inputs, Curve { value: 10.0, both: true }, Trunc::NONE),
        ];
        let mut d = Drives::new(&solids, 10.0);
        assert_eq!(d.curvatures(), [-8.0, 0.0, 0.0, 0.0], "an input starts flat");
        let mut m = MetricsState::new(&Config::default(), d.sources());
        let mut seq = 0;
        run(&mut d, &mut m, &mut seq, 60.0, 20.0);
        let c = d.curvatures();
        assert_eq!(c[0], -8.0, "fixed");
        assert!((c[1] - 6.0).abs() < 0.1, "60% load: 6 of 10: {}", c[1]);
        assert_eq!(c[2], 0.0, "no GPU here in the test: flat");
        assert!((c[3] - 2.0).abs() < 0.2, "both ways, 60% load: 10 x (2 x 0.6 - 1) = 2: {}", c[3]);
        run(&mut d, &mut m, &mut seq, 10.0, 20.0);
        assert!((d.curvatures()[3] + 8.0).abs() < 0.2, "both ways, 10% load: -8: {}", d.curvatures()[3]);
        assert!((d.curvatures()[1] - 1.0).abs() < 0.2, "one way, 10% load: 1");
    }

    #[test]
    fn truncation_parses_and_follows_its_input_either_way() {
        let b = Binding::parse("cube|cpu|cpu|cpu|off|0|0.35").unwrap();
        assert_eq!((b.truncation, b.inputs[5].clone(), b.text()), (0.35, Input::OFF, "cube|cpu|cpu|cpu|off|0|0.35".to_string()));
        let b = Binding::parse("auto|cpu|cpu|cpu|off|-4@gpu|1@delta:ram@INV").unwrap();
        assert_eq!((b.truncation, b.trunc_invert, b.trunc()), (1.0, true, Trunc { value: 1.0, invert: true }));
        assert_eq!(b.text(), "auto|cpu|cpu|cpu|off|-4@gpu|1@delta:ram@inv");
        assert_eq!(Binding::parse(&b.text()).unwrap(), b);
        assert_eq!(Binding::parse("auto|cpu|cpu|cpu|off|0|0").unwrap().text(), "auto|cpu|cpu|cpu|off", "unset: not written");
        assert_eq!(Binding::parse("auto|off|off|off|off|0|0.5@cpu-temp").unwrap().primary(), Some(&spec("cpu-temp")), "truncation alone is an input");
        assert!(Binding::parse("auto|cpu|cpu|cpu|off|0|1.5").is_err());
        assert!(Binding::parse("auto|cpu|cpu|cpu|off|0|-0.1").is_err());
        assert!(Binding::parse("auto|cpu|cpu|cpu|off|0|0.5@inv").is_err(), "inverted needs an input");
        assert!(Binding::parse("auto|cpu|cpu|cpu|off|0|0.5|fan").is_err(), "no such expansion input");
        assert_eq!((truncation_text(0.5), truncation_text(1.0), truncation_text(0.333)), ("0.5".to_string(), "1".to_string(), "0.33".to_string()));
        let solids = [
            (SolidKind::Cube, Binding::parse("cube|cpu|cpu|cpu|off|0|0.6").unwrap().inputs, Curve::FLAT, Trunc::fixed(0.6)),
            (SolidKind::Cube, Binding::parse("cube|cpu|cpu|cpu|off|0|1@cpu").unwrap().inputs, Curve::FLAT, Trunc::fixed(1.0)),
            (SolidKind::Cube, Binding::parse("cube|cpu|cpu|cpu|off|0|1@cpu@inv").unwrap().inputs, Curve::FLAT, Trunc { value: 1.0, invert: true }),
            (SolidKind::Cube, Binding::parse("cube|cpu|cpu|cpu|off|0|1@gpu@inv").unwrap().inputs, Curve::FLAT, Trunc { value: 1.0, invert: true }),
        ];
        let mut d = Drives::new(&solids, 10.0);
        assert_eq!(d.truncations(), [0.6, 0.0, 0.0, 0.0], "an input starts untruncated");
        let mut m = MetricsState::new(&Config::default(), d.sources());
        let mut seq = 0;
        run(&mut d, &mut m, &mut seq, 70.0, 20.0);
        let t = d.truncations();
        assert_eq!(t[0], 0.6, "fixed");
        assert!((t[1] - 0.7).abs() < 0.02, "70% load: 0.7: {}", t[1]);
        assert!((t[2] - 0.3).abs() < 0.02, "inverted, 70% load: 0.3: {}", t[2]);
        assert_eq!(t[3], 0.0, "no GPU here in the test: none");
        // a settings change keeps what it can: the same inputs keep their memory
        let mut again = Drives::new(&solids, 10.0);
        again.inherit(&d);
        assert_eq!(again.t, d.t);
        let level = m.channel(0).level;
        let mut m2 = MetricsState::new(&Config::default(), again.sources());
        m2.inherit(m);
        assert_eq!(m2.channel(0).level, level, "the metrics keep their smoothed values");
    }

    #[test]
    fn expansion_follows_its_input() {
        let solids = [
            (SolidKind::Cube, Binding::parse("cube|cpu").unwrap().inputs, Curve::FLAT, Trunc::NONE),
            (SolidKind::Cube, Binding::parse("cube|ram|ram|ram|off|0|0|cpu").unwrap().inputs, Curve::FLAT, Trunc::NONE),
            (SolidKind::Cube, Binding::parse("cube|cpu|cpu|cpu|off|0|0|gpu").unwrap().inputs, Curve::FLAT, Trunc::NONE),
        ];
        let mut d = Drives::new(&solids, 10.0);
        assert_eq!(d.expansions(), [0.0, 0.0, 0.0], "whole until there is a reading");
        let mut m = MetricsState::new(&Config::default(), d.sources());
        let mut seq = 0;
        run(&mut d, &mut m, &mut seq, 40.0, 20.0);
        let e = d.expansions();
        assert_eq!(e[0], 0.0, "no expansion input: whole");
        assert!((e[1] - 0.4).abs() < 0.02, "40% load: 0.4: {}", e[1]);
        assert_eq!(e[2], 0.0, "no GPU here in the test: whole");
        run(&mut d, &mut m, &mut seq, 90.0, 20.0);
        assert!((d.expansions()[1] - 0.9).abs() < 0.02, "and on up: {}", d.expansions()[1]);
    }
    fn raw(seq: u64, cpu: f32) -> RawMetrics {
        RawMetrics { seq, elapsed: 0.25, cpu_total: Some(cpu), cpu_self: Some(0.0), mem_used: Some(4), mem_total: Some(8), ..RawMetrics::default() }
    }

    fn run(d: &mut Drives, m: &mut MetricsState, seq: &mut u64, cpu: f32, secs: f32) {
        let steps = (secs / 0.05) as usize;
        for k in 0..steps {
            if k % 5 == 0 {
                *seq += 1;
                m.ingest(&raw(*seq, cpu));
            }
            m.tick(0.05);
            d.tick(m, 0.05);
        }
    }

    #[test]
    fn inputs_route_and_delta_reads_change_not_level() {
        let solids = [
            (SolidKind::Cube, Binding::parse("cube|cpu|ram|ram|off").unwrap().inputs, Curve::FLAT, Trunc::NONE),
            (SolidKind::Tetrahedron, Binding::parse("tetrahedron|delta:cpu|off|cpu|cpu").unwrap().inputs, Curve::FLAT, Trunc::NONE),
        ];
        let mut d = Drives::new(&solids, 2.0);
        assert_eq!(d.sources(), [spec("cpu"), spec("ram")]);
        let mut m = MetricsState::new(&Config::default(), d.sources());
        let mut seq = 0;
        run(&mut d, &mut m, &mut seq, 60.0, 20.0);
        let c = d.channels();
        assert!((c[0].level - 0.6).abs() < 0.01, "absolute cpu size: {:?}", c[0]);
        assert!(c[0].spin_y < 0.01, "ram spin: memory is not changing");
        assert!(c[1].level < 0.05, "steady cpu: no change over the period: {:?}", c[1]);
        assert_eq!((c[1].spin_y, c[1].spin_x), (0.0, 0.0), "spin off");
        assert!((d.color_channels()[0].level - 0.5).abs() < 0.01, "ram colour");
        // a jump reads as a full-scale change, then fades once it is older than the period
        run(&mut d, &mut m, &mut seq, 10.0, 1.5);
        assert!(d.channels()[1].level > 0.8, "{:?}", d.channels()[1]);
        run(&mut d, &mut m, &mut seq, 10.0, 6.0);
        assert!(d.channels()[1].level < 0.05, "{:?}", d.channels()[1]);
        assert!(d.readings(&m)[1].is_some_and(|r| r.pct.is_some()));
    }

    #[test]
    fn complexity_climbs_the_ladder_with_hysteresis() {
        let l = ladder();
        assert_eq!(l[0], SolidKind::Tetrahedron);
        assert!(l.windows(2).all(|w| w[0].complexity() <= w[1].complexity()));
        let solids = [(SolidKind::Tetrahedron, Binding::parse("tetrahedron|off|off|off|cpu").unwrap().inputs, Curve::FLAT, Trunc::NONE)];
        let mut d = Drives::new(&solids, 10.0);
        let mut m = MetricsState::new(&Config::default(), d.sources());
        let mut seq = 0;
        run(&mut d, &mut m, &mut seq, 0.0, 5.0);
        assert_eq!(d.shapes().next(), Some(SolidKind::Tetrahedron));
        run(&mut d, &mut m, &mut seq, 100.0, 10.0);
        assert_eq!(d.shapes().next(), Some(*l.last().unwrap()), "full load: the most complex");
        run(&mut d, &mut m, &mut seq, 50.0, 10.0);
        let mid = d.shapes().next().unwrap();
        assert!(mid != l[0] && mid != *l.last().unwrap(), "{mid:?}");
    }
}
