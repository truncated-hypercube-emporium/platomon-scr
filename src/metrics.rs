//! Metric selection, normalisation, smoothing, rolling peaks and the activity score.
//!
//! Each displayed solid is a *slot* bound to a [`MetricSpec`] (`cpu`, `nic:Ethernet`, ...).
//! Raw samples arrive at ~4 Hz ([`MetricsState::ingest`]); the renderer calls
//! [`MetricsState::tick`] every frame so the solids move smoothly in between.

use crate::audio::{BandPart, Envelope, Heard, Pitch, SoundChannel, part_level};
use crate::collector::{IoSample, RawMetrics};
pub use platomon_proto::metrics::self_cpu_system_basis;
use crate::config::{Config, Weights};
use crate::scene::sdf::SolidKind;

/// Fraction of the primary spin applied to the secondary axis for metrics
/// that only have one activity signal.
const TILT: f32 = 0.35;
const MB: f64 = 1_000_000.0;
/// Auto-selected instances switch only when another is this much busier.
const AUTO_HYSTERESIS: f64 = 1.5;

// ---------------------------------------------------------------- metric ids

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetricKind {
    Cpu,
    Ram,
    Disk,
    Net,
    Gpu,
    /// One network adapter.
    Nic,
    /// One disk / volume.
    DiskDev,
    /// Temperatures, °C.
    CpuTemp,
    GpuTemp,
    /// Clocks, MHz.
    CpuFreq,
    GpuFreq,
    /// Core voltages, V.
    CpuVolt,
    GpuVolt,
    /// One disk's temperature.
    DiskTemp,
    /// The sound's loudness (instance: a channel, see [`SoundChannel`]).
    Sound,
    /// How loud its bass, mid and treble are.
    SoundBass,
    SoundMid,
    SoundTreble,
    /// Where it sits on the spectrum, 0 bass ..= 1 treble.
    SoundPitch,
}

/// Temperatures map this range, °C, onto 0..=1.
pub const TEMP_RANGE: (f32, f32) = (30.0, 95.0);
/// A voltage's range reads at least this wide, V, so the noise of a steady
/// one stays small.
pub const VOLT_SPAN: f32 = 0.25;

impl MetricKind {
    pub const ALL: [MetricKind; 19] = [
        MetricKind::Cpu,
        MetricKind::Ram,
        MetricKind::Disk,
        MetricKind::Net,
        MetricKind::Gpu,
        MetricKind::Nic,
        MetricKind::DiskDev,
        MetricKind::CpuTemp,
        MetricKind::GpuTemp,
        MetricKind::CpuFreq,
        MetricKind::GpuFreq,
        MetricKind::CpuVolt,
        MetricKind::GpuVolt,
        MetricKind::DiskTemp,
        MetricKind::Sound,
        MetricKind::SoundBass,
        MetricKind::SoundMid,
        MetricKind::SoundTreble,
        MetricKind::SoundPitch,
    ];

    pub fn id(self) -> &'static str {
        match self {
            MetricKind::Cpu => "cpu",
            MetricKind::Ram => "ram",
            MetricKind::Disk => "disk",
            MetricKind::Net => "net",
            MetricKind::Gpu => "gpu",
            MetricKind::Nic => "nic",
            MetricKind::DiskDev => "disk-dev",
            MetricKind::CpuTemp => "cpu-temp",
            MetricKind::GpuTemp => "gpu-temp",
            MetricKind::CpuFreq => "cpu-freq",
            MetricKind::GpuFreq => "gpu-freq",
            MetricKind::CpuVolt => "cpu-volt",
            MetricKind::GpuVolt => "gpu-volt",
            MetricKind::DiskTemp => "disk-temp",
            MetricKind::Sound => "sound",
            MetricKind::SoundBass => "sound-bass",
            MetricKind::SoundMid => "sound-mid",
            MetricKind::SoundTreble => "sound-treble",
            MetricKind::SoundPitch => "sound-pitch",
        }
    }

    /// Heard, not measured: read from the sound meter at the frame rate.
    pub fn is_sound(self) -> bool {
        matches!(self, Self::Sound | Self::SoundBass | Self::SoundMid | Self::SoundTreble | Self::SoundPitch)
    }

    /// The kind the Inputs dialog switches it with: every sound metric is
    /// switched as [`MetricKind::Sound`].
    pub fn family(self) -> Self {
        if self.is_sound() { Self::Sound } else { self }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase().replace('_', "-");
        Self::ALL.into_iter().find(|k| k.id() == s)
    }

    /// Takes an optional `:INSTANCE` suffix (for `cpu`, a core's number;
    /// for the sound, a channel).
    pub fn has_instance(self) -> bool {
        matches!(self, MetricKind::Nic | MetricKind::DiskDev | MetricKind::DiskTemp | MetricKind::Cpu) || self.is_sound()
    }

    /// A temperature, clock or voltage (read from the sensors).
    pub fn is_sensor(self) -> bool {
        matches!(self, Self::CpuTemp | Self::GpuTemp | Self::CpuFreq | Self::GpuFreq | Self::CpuVolt | Self::GpuVolt | Self::DiskTemp)
    }

    /// Of the GPU (its weight is the GPU's).
    pub fn is_gpu(self) -> bool {
        matches!(self, Self::Gpu | Self::GpuTemp | Self::GpuFreq | Self::GpuVolt)
    }

    pub fn default_solid(self) -> SolidKind {
        match self {
            MetricKind::Cpu => SolidKind::Icosahedron,
            MetricKind::Ram => SolidKind::Cube,
            MetricKind::Disk => SolidKind::Octahedron,
            MetricKind::Net => SolidKind::Tetrahedron,
            MetricKind::Gpu => SolidKind::Dodecahedron,
            MetricKind::Nic => SolidKind::RhombicDodecahedron,
            MetricKind::DiskDev => SolidKind::TruncatedCube,
            MetricKind::CpuTemp => SolidKind::TruncatedTetrahedron,
            MetricKind::GpuTemp => SolidKind::TruncatedDodecahedron,
            MetricKind::CpuFreq => SolidKind::Cuboctahedron,
            MetricKind::GpuFreq => SolidKind::Icosidodecahedron,
            MetricKind::CpuVolt => SolidKind::TruncatedOctahedron,
            MetricKind::GpuVolt => SolidKind::RhombicTriacontahedron,
            MetricKind::DiskTemp => SolidKind::Rhombicuboctahedron,
            MetricKind::Sound => SolidKind::TruncatedIcosahedron,
            MetricKind::SoundBass => SolidKind::Cube,
            MetricKind::SoundMid => SolidKind::Octahedron,
            MetricKind::SoundTreble => SolidKind::Icosahedron,
            MetricKind::SoundPitch => SolidKind::Dodecahedron,
        }
    }

    /// (scale, spin) description for `--list metrics`.
    pub fn describe(self) -> (&'static str, &'static str) {
        match self {
            MetricKind::Cpu => ("utilisation (minus platomon); cpu:N one core", "utilisation"),
            MetricKind::CpuTemp => ("CPU temperature, 30 to 95 °C", "temperature"),
            MetricKind::GpuTemp => ("GPU temperature, 30 to 95 °C", "temperature"),
            MetricKind::CpuFreq => ("CPU clock / highest seen (at least nominal)", "clock"),
            MetricKind::GpuFreq => ("GPU core clock / its maximum", "clock"),
            MetricKind::CpuVolt => ("CPU core voltage, across the range seen", "voltage"),
            MetricKind::GpuVolt => ("GPU core voltage, across the range seen", "voltage"),
            MetricKind::DiskTemp => ("one disk's temperature (default: hottest), 30 to 95 °C", "temperature"),
            MetricKind::Ram => ("used / total", "rate of change of used memory"),
            MetricKind::Disk => ("all disks, read+write", "Y = read, X = write"),
            MetricKind::Net => ("all adapters, rx+tx", "Y = rx, X = tx"),
            MetricKind::Gpu => ("utilisation (busiest GPU)", "memory-controller util, else utilisation"),
            MetricKind::Nic => ("one adapter, rx+tx (default: busiest)", "Y = rx, X = tx"),
            MetricKind::DiskDev => ("one disk, read+write (default: busiest)", "Y = read, X = write"),
            MetricKind::Sound => ("the sound's loudness (screensaver; sound:left one channel)", "loudness"),
            MetricKind::SoundBass => ("the sound's bass, up to 250 Hz", "bass"),
            MetricKind::SoundMid => ("the sound's mid range, 250 Hz to 4 kHz", "mid range"),
            MetricKind::SoundTreble => ("the sound's treble, from 4 kHz", "treble"),
            MetricKind::SoundPitch => ("where the sound sits on the spectrum: bass 0, treble 1", "pitch"),
        }
    }
}

/// A metric plus optional instance: `cpu`, `nic`, `nic:Ethernet`, `disk-dev:C:\`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MetricSpec {
    pub kind: MetricKind,
    /// `None` = automatic (busiest; of disk temperatures, the hottest).
    pub instance: Option<String>,
}

impl MetricSpec {
    pub fn new(kind: MetricKind) -> Self {
        Self { kind, instance: None }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let (k, inst) = match s.split_once(':') {
            Some((k, i)) => (k, Some(i.trim())),
            None => (s, None),
        };
        let kind = MetricKind::from_id(k).ok_or_else(|| format!("unknown metric '{k}' (see --list metrics)"))?;
        let instance = match inst {
            Some(i) if !kind.has_instance() => {
                return Err(format!("metric '{}' takes no ':{i}' instance", kind.id()));
            }
            None | Some("") => None,
            Some(i) if i.eq_ignore_ascii_case("auto") => None,
            Some(i) if kind == MetricKind::Cpu && i.parse::<usize>().is_err() => {
                return Err(format!("cpu:{i}: a core is picked by its number (cpu:0, cpu:1, ...)"));
            }
            // a channel, by its id (as written back)
            Some(i) if kind.is_sound() => match SoundChannel::parse(i) {
                Some(c) => Some(c.id().to_string()),
                None => {
                    return Err(format!(
                        "{}:{i}: a channel is mix, left, right, centre, lfe, rear-left, rear-right, side-left, side-right or 1 to 8",
                        kind.id()
                    ));
                }
            },
            Some(i) => Some(i.to_string()),
        };
        Ok(Self { kind, instance })
    }

    /// A sound metric's own channel (`None`: the one the Inputs dialog
    /// sets, or not a sound metric).
    pub fn channel(&self) -> Option<SoundChannel> {
        self.kind.is_sound().then(|| self.instance.as_deref().and_then(SoundChannel::parse)).flatten()
    }

    /// Canonical key used by `--solid`, `--ring` and the config tables.
    pub fn key(&self) -> String {
        match &self.instance {
            Some(i) => format!("{}:{}", self.kind.id(), i),
            None => self.kind.id().to_string(),
        }
    }
}

// ---------------------------------------------------------------- primitives

/// Exponential moving average with a time constant (frame-rate independent).
#[derive(Debug, Clone, Copy)]
pub struct Ema {
    value: f32,
    tau: f32,
}

impl Ema {
    pub fn new(tau: f32) -> Self {
        Self { value: 0.0, tau: tau.max(1e-4) }
    }

    pub fn alpha(dt: f32, tau: f32) -> f32 {
        if dt <= 0.0 { 0.0 } else { 1.0 - (-dt / tau.max(1e-4)).exp() }
    }

    pub fn update(&mut self, target: f32, dt: f32) -> f32 {
        self.value += (target - self.value) * Self::alpha(dt, self.tau);
        self.value
    }

    pub fn value(&self) -> f32 {
        self.value
    }
}

/// A peak that decays by `decay_per_sec` (fraction) every second, never below `floor`.
#[derive(Debug, Clone, Copy)]
pub struct RollingPeak {
    peak: f64,
    floor: f64,
    decay_per_sec: f64,
}

impl RollingPeak {
    pub fn new(floor: f64, decay_per_sec: f64) -> Self {
        Self { peak: floor, floor, decay_per_sec: decay_per_sec.clamp(0.0, 0.999) }
    }

    pub fn update(&mut self, x: f64, dt: f64) -> f64 {
        let decayed = self.peak * (1.0 - self.decay_per_sec).powf(dt.max(0.0));
        let x = if x.is_finite() { x } else { 0.0 };
        self.peak = decayed.max(x).max(self.floor);
        self.peak
    }

    pub fn peak(&self) -> f64 {
        self.peak
    }
}

/// `log1p`-compressed rate in 0..=1 relative to `peak`, with `unit` as the
/// compression knee (the rolling-peak floor).
pub fn normalize_rate(x: f64, peak: f64, unit: f64) -> f32 {
    if !(x.is_finite() && x > 0.0) {
        return 0.0;
    }
    let unit = unit.max(1e-9);
    let denom = (peak.max(unit) / unit).ln_1p();
    ((x / unit).ln_1p() / denom).clamp(0.0, 1.0) as f32
}

/// Feedback-loop guard: system CPU minus our own share, clamped to 0..=100.
pub fn subtract_self_cpu(total_pct: f32, self_pct: f32) -> f32 {
    let t = if total_pct.is_finite() { total_pct } else { 0.0 };
    let s = if self_pct.is_finite() { self_pct.max(0.0) } else { 0.0 };
    (t - s).clamp(0.0, 100.0)
}

/// Weighted mean of activity over available channels. Unavailable channels'
/// weights are excluded entirely.
pub fn activity_score(channels: &[Channel], weights: &[f32]) -> f32 {
    let (mut num, mut den) = (0.0f32, 0.0f32);
    for (c, &w) in channels.iter().zip(weights) {
        if c.available && w > 0.0 {
            num += w * c.activity.clamp(0.0, 1.0);
            den += w;
        }
    }
    if den > 0.0 { (num / den).clamp(0.0, 1.0) } else { 0.0 }
}

/// Pick an instance by name, or (auto) the busiest with hysteresis.
fn pick<'a>(list: &'a [IoSample], want: Option<&str>, chosen: &mut Option<String>) -> Option<&'a IoSample> {
    if let Some(w) = want {
        return list.iter().find(|s| s.matches(w));
    }
    let total = |s: &IoSample| s.a_bps + s.b_bps;
    let busiest = list.iter().max_by(|a, b| total(a).total_cmp(&total(b)))?;
    let current = chosen.as_deref().and_then(|c| list.iter().find(|s| s.name == c));
    let p = match current {
        Some(c) if total(busiest) <= AUTO_HYSTERESIS * total(c) + 1e3 => c,
        _ => busiest,
    };
    *chosen = Some(p.name.clone());
    Some(p)
}

// ---------------------------------------------------------------- state

/// A slot's normalised signals, all 0..=1.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Channel {
    pub available: bool,
    /// Drives scale.
    pub level: f32,
    pub spin_y: f32,
    pub spin_x: f32,
    /// Contribution to the fps activity score. Equals `level` except for RAM,
    /// whose level (used/total) is a fill state, not activity — there the
    /// rate of change is used so an idle machine can settle near fps_min.
    pub activity: f32,
}

/// Human-readable values of one slot for the stats bar.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub kind: MetricKind,
    /// Resolved instance name (for `nic` / `disk-dev`).
    pub name: Option<String>,
    pub pct: Option<f32>,
    /// MB/s: read / rx.
    pub a: Option<f64>,
    /// MB/s: write / tx.
    pub b: Option<f64>,
    /// A sensor's reading: °C, MHz or V.
    pub value: Option<f32>,
}

impl Reading {
    pub fn empty(kind: MetricKind) -> Self {
        Self { kind, name: None, pct: None, a: None, b: None, value: None }
    }
}

/// A steady signal: `u` drives size, spin (a little of it sideways) and activity.
fn steady(u: f32) -> Channel {
    let u = if u.is_finite() { u.clamp(0.0, 1.0) } else { 0.0 };
    Channel { available: true, level: u, spin_y: u, spin_x: u * TILT, activity: u }
}

/// A temperature, °C, as 0..=1 over [`TEMP_RANGE`].
pub fn temp_level(c: f32) -> f32 {
    ((c - TEMP_RANGE.0) / (TEMP_RANGE.1 - TEMP_RANGE.0)).clamp(0.0, 1.0)
}

/// A clock's top before it is seen higher, MHz, when its rated one is
/// unknown (so an idle GPU's first 20 MHz doesn't read as full).
pub const CLOCK_FLOOR: f32 = 1000.0;

/// A clock against the most it reaches: the larger of `max` (the nominal or
/// rated clock; else [`CLOCK_FLOOR`]) and the highest seen so far (`seen`, updated).
pub fn clock_level(mhz: f32, max: Option<f32>, seen: &mut Option<(f32, f32)>) -> f32 {
    let hi = seen.map_or(mhz, |(_, h)| h.max(mhz)).max(max.unwrap_or(CLOCK_FLOOR)).max(1.0);
    *seen = Some((0.0, hi));
    (mhz / hi).clamp(0.0, 1.0)
}

/// A voltage across the range seen so far (`seen`, updated; at least
/// [`VOLT_SPAN`] wide).
pub fn volt_level(v: f32, seen: &mut Option<(f32, f32)>) -> f32 {
    let (lo, hi) = seen.map_or((v, v), |(l, h)| (l.min(v), h.max(v)));
    *seen = Some((lo, hi));
    ((v - lo) / (hi - lo).max(VOLT_SPAN)).clamp(0.0, 1.0)
}

#[derive(Debug, Clone, Copy)]
struct Smoothed {
    level: Ema,
    spin_y: Ema,
    spin_x: Ema,
    activity: Ema,
}

struct Slot {
    spec: MetricSpec,
    target: Channel,
    smooth: Smoothed,
    peak: RollingPeak,
    last_mem: Option<u64>,
    chosen: Option<String>,
    /// A clock's or voltage's (lowest, highest) seen.
    seen: Option<(f32, f32)>,
    reading: Reading,
    /// A sound metric's auto-gained level and pitch.
    ear: Option<Ear>,
}

/// How a sound metric follows what is heard.
#[derive(Debug, Clone)]
struct Ear {
    level: Envelope,
    pitch: Pitch,
}

impl Ear {
    fn new(kind: MetricKind) -> Self {
        // single parts of the spectrum are far quieter than the whole
        let floor = if kind == MetricKind::Sound { Envelope::REF_FLOOR } else { crate::audio::BAND_REF_FLOOR };
        Self { level: Envelope::with_floor(floor), pitch: Pitch::default() }
    }
}

/// How quickly sound metrics follow the sound by default: the smoothing's
/// time constant, seconds.
pub const SOUND_RESPONSE_DEFAULT: f32 = 0.1;

pub struct MetricsState {
    slots: Vec<Slot>,
    unit: f64,
    last_seq: u64,
}

impl MetricsState {
    pub fn new(cfg: &Config, specs: &[MetricSpec]) -> Self {
        let smoothed = |tau| {
            let e = Ema::new(tau);
            Smoothed { level: e, spin_y: e, spin_x: e, activity: e }
        };
        let peak = RollingPeak::new(cfg.rate_floor_bytes, cfg.peak_decay_per_sec);
        let slots = specs
            .iter()
            .map(|s| Slot {
                spec: s.clone(),
                target: Channel::default(),
                smooth: smoothed(if s.kind.is_sound() { SOUND_RESPONSE_DEFAULT } else { cfg.smoothing_tau }),
                peak,
                last_mem: None,
                chosen: None,
                seen: None,
                reading: Reading::empty(s.kind),
                ear: s.kind.is_sound().then(|| Ear::new(s.kind)),
            })
            .collect();
        Self { slots, unit: cfg.rate_floor_bytes, last_seq: 0 }
    }

    /// How quickly the sound metrics follow the sound: their smoothing's
    /// time constant, seconds.
    pub fn set_sound_response(&mut self, tau: f32) {
        let tau = if tau.is_finite() { tau.max(1e-4) } else { SOUND_RESPONSE_DEFAULT };
        for s in self.slots.iter_mut().filter(|s| s.spec.kind.is_sound()) {
            for e in [&mut s.smooth.level, &mut s.smooth.spin_y, &mut s.smooth.spin_x, &mut s.smooth.activity] {
                e.tau = tau;
            }
        }
    }

    /// The channels the sound metrics listen to (`None`: the Inputs
    /// dialog's), each once; empty when none is read.
    pub fn hears(&self) -> Vec<Option<SoundChannel>> {
        let mut v = Vec::new();
        for s in self.slots.iter().filter(|s| s.spec.kind.is_sound()) {
            let c = s.spec.channel();
            if !v.contains(&c) {
                v.push(c);
            }
        }
        v
    }

    /// Feed the sound metrics what each channel sounded like since the last
    /// call (`heard`: `None` where nothing is listened to); `dt` seconds
    /// have passed.
    pub fn hear(&mut self, mut heard: impl FnMut(Option<SoundChannel>) -> Option<Heard>, dt: f32) {
        for slot in self.slots.iter_mut() {
            let Some(ear) = slot.ear.as_mut() else { continue };
            let kind = slot.spec.kind;
            let channel = slot.spec.channel();
            let mut r = Reading::empty(kind);
            r.name = channel.map(|c| c.short().to_string());
            slot.target = match heard(channel) {
                Some(h) => {
                    let pitch = ear.pitch.update(&h.bands, dt);
                    let level = match kind {
                        MetricKind::SoundPitch => pitch,
                        MetricKind::SoundBass => ear.level.update(part_level(&h.bands, BandPart::Bass), dt),
                        MetricKind::SoundMid => ear.level.update(part_level(&h.bands, BandPart::Mid), dt),
                        MetricKind::SoundTreble => ear.level.update(part_level(&h.bands, BandPart::Treble), dt),
                        _ => ear.level.update(h.peak, dt),
                    };
                    r.pct = Some(level * 100.0);
                    steady(level)
                }
                None => Channel::default(),
            };
            slot.reading = r;
        }
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Carry on from `old` (the metrics before a settings change): every
    /// metric read before keeps its smoothed values, its rolling peak and
    /// what it has seen, so the solids it drives don't fall back to idle.
    /// (The smoothing time constant and the peak's floor and decay are this
    /// state's own.)
    pub fn inherit(&mut self, old: MetricsState) {
        self.last_seq = old.last_seq;
        let mut old = old.slots;
        for s in &mut self.slots {
            let Some(k) = old.iter().position(|o| o.spec == s.spec) else { continue };
            let o = old.swap_remove(k);
            let carry = |e: &mut Ema, from: Ema| e.value = from.value;
            carry(&mut s.smooth.level, o.smooth.level);
            carry(&mut s.smooth.spin_y, o.smooth.spin_y);
            carry(&mut s.smooth.spin_x, o.smooth.spin_x);
            carry(&mut s.smooth.activity, o.smooth.activity);
            s.peak.peak = o.peak.peak.max(s.peak.floor);
            s.target = o.target;
            s.last_mem = o.last_mem;
            s.chosen = o.chosen;
            s.seen = o.seen;
            s.reading = o.reading;
            s.ear = o.ear;
        }
    }

    /// Feed a raw snapshot. Repeated snapshots (same `seq`) are ignored.
    pub fn ingest(&mut self, raw: &RawMetrics) {
        if raw.seq == self.last_seq {
            return;
        }
        self.last_seq = raw.seq;
        let dt = raw.elapsed.max(1e-3);
        let unit = self.unit;

        for slot in &mut self.slots {
            let kind = slot.spec.kind;
            if kind.is_sound() {
                // (heard, not sampled: MetricsState::hear)
                continue;
            }
            let mut r = Reading::empty(kind);
            let rate_pair = |peak: &mut RollingPeak, a: f64, b: f64| {
                let (a, b) = (a.max(0.0), b.max(0.0));
                let p = peak.update(a + b, dt);
                let level = normalize_rate(a + b, p, unit);
                Channel {
                    available: true,
                    level,
                    activity: level,
                    spin_y: normalize_rate(a, p, unit),
                    spin_x: normalize_rate(b, p, unit),
                }
            };

            let core = slot.spec.instance.as_deref().and_then(|i| i.parse::<usize>().ok());
            let sensors = &raw.sensors;
            slot.target = match kind {
                // one core: the platomon share comes off each core alike
                MetricKind::Cpu if core.is_some() => {
                    let n = core.unwrap_or(0);
                    r.name = Some(n.to_string());
                    match raw.cpu_cores.get(n) {
                        Some(&c) => {
                            let c = subtract_self_cpu(c, raw.cpu_self.unwrap_or(0.0));
                            r.pct = Some(c);
                            steady(c / 100.0)
                        }
                        None => Channel::default(),
                    }
                }
                MetricKind::CpuTemp | MetricKind::GpuTemp => {
                    let t = if kind == MetricKind::CpuTemp { sensors.cpu_temp } else { sensors.gpu_temp };
                    r.value = t;
                    t.map_or(Channel::default(), |t| steady(temp_level(t)))
                }
                MetricKind::DiskTemp => {
                    r.name = slot.spec.instance.clone();
                    r.value = match slot.spec.instance.as_deref() {
                        // (several volumes may answer to the name: the hottest)
                        Some(w) => raw.disks.iter().filter(|d| d.matches(w)).filter_map(|d| d.temp).reduce(f32::max),
                        None => raw.disks.iter().filter_map(|d| d.temp).reduce(f32::max),
                    };
                    r.value.map_or(Channel::default(), |t| steady(temp_level(t)))
                }
                MetricKind::CpuFreq | MetricKind::GpuFreq => {
                    let (c, max) = if kind == MetricKind::CpuFreq {
                        (sensors.cpu_clock, sensors.cpu_clock_base)
                    } else {
                        (sensors.gpu_clock, sensors.gpu_clock_max)
                    };
                    r.value = c;
                    c.map_or(Channel::default(), |c| steady(clock_level(c, max, &mut slot.seen)))
                }
                MetricKind::CpuVolt | MetricKind::GpuVolt => {
                    let v = if kind == MetricKind::CpuVolt { sensors.cpu_volt } else { sensors.gpu_volt };
                    r.value = v;
                    v.map_or(Channel::default(), |v| steady(volt_level(v, &mut slot.seen)))
                }
                MetricKind::Cpu => match raw.cpu_total {
                    Some(total) => {
                        let c = subtract_self_cpu(total, raw.cpu_self.unwrap_or(0.0));
                        r.pct = Some(c);
                        let u = c / 100.0;
                        Channel { available: true, level: u, spin_y: u, spin_x: u * TILT, activity: u }
                    }
                    None => Channel::default(),
                },
                MetricKind::Ram => match (raw.mem_used, raw.mem_total) {
                    (Some(used), Some(total)) if total > 0 => {
                        let level = (used as f64 / total as f64).clamp(0.0, 1.0) as f32;
                        r.pct = Some(level * 100.0);
                        let rate = slot.last_mem.map_or(0.0, |prev| (used as f64 - prev as f64).abs() / dt);
                        slot.last_mem = Some(used);
                        let p = slot.peak.update(rate, dt);
                        let s = normalize_rate(rate, p, unit);
                        Channel { available: true, level, spin_y: s, spin_x: s * TILT, activity: s }
                    }
                    _ => {
                        slot.last_mem = None;
                        Channel::default()
                    }
                },
                MetricKind::Disk | MetricKind::Net => {
                    let (a, b) = if kind == MetricKind::Disk {
                        (raw.disk_read_bps, raw.disk_write_bps)
                    } else {
                        (raw.net_rx_bps, raw.net_tx_bps)
                    };
                    match (a, b) {
                        (Some(a), Some(b)) => {
                            r.a = Some(a / MB);
                            r.b = Some(b / MB);
                            rate_pair(&mut slot.peak, a, b)
                        }
                        _ => Channel::default(),
                    }
                }
                MetricKind::Nic | MetricKind::DiskDev => {
                    let list = if kind == MetricKind::Nic { &raw.nics } else { &raw.disks };
                    match pick(list, slot.spec.instance.as_deref(), &mut slot.chosen) {
                        Some(s) => {
                            r.name = Some(s.name.clone());
                            r.a = Some(s.a_bps / MB);
                            r.b = Some(s.b_bps / MB);
                            rate_pair(&mut slot.peak, s.a_bps, s.b_bps)
                        }
                        None => {
                            r.name = slot.spec.instance.clone();
                            Channel::default()
                        }
                    }
                }
                MetricKind::Gpu => match raw.gpu_util {
                    Some(g) => {
                        let u = (g / 100.0).clamp(0.0, 1.0);
                        r.pct = Some(u * 100.0);
                        let spin = raw.gpu_mem_util.map_or(u, |m| (m / 100.0).clamp(0.0, 1.0).max(u));
                        Channel { available: true, level: u, spin_y: spin, spin_x: u * TILT, activity: u }
                    }
                    None => Channel::default(),
                },
                // skipped above
                MetricKind::Sound
                | MetricKind::SoundBass
                | MetricKind::SoundMid
                | MetricKind::SoundTreble
                | MetricKind::SoundPitch => Channel::default(),
            };
            slot.reading = r;
        }
    }

    /// Advance smoothing by `dt` seconds of wall-clock time.
    pub fn tick(&mut self, dt: f32) {
        for s in &mut self.slots {
            let t = s.target;
            s.smooth.level.update(t.level, dt);
            s.smooth.spin_y.update(t.spin_y, dt);
            s.smooth.spin_x.update(t.spin_x, dt);
            s.smooth.activity.update(t.activity, dt);
        }
    }

    pub fn channel(&self, i: usize) -> Channel {
        let s = &self.slots[i];
        Channel {
            available: s.target.available,
            level: s.smooth.level.value().clamp(0.0, 1.0),
            spin_y: s.smooth.spin_y.value().clamp(0.0, 1.0),
            spin_x: s.smooth.spin_x.value().clamp(0.0, 1.0),
            activity: s.smooth.activity.value().clamp(0.0, 1.0),
        }
    }

    pub fn channels(&self) -> Vec<Channel> {
        (0..self.slots.len()).map(|i| self.channel(i)).collect()
    }

    pub fn weights(&self, w: &Weights) -> Vec<f32> {
        self.slots.iter().map(|s| w.get(s.spec.kind)).collect()
    }

    pub fn activity(&self, w: &Weights) -> f32 {
        activity_score(&self.channels(), &self.weights(w))
    }

    pub fn readings(&self) -> Vec<&Reading> {
        self.slots.iter().map(|s| &s.reading).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn ema_converges_and_is_rate_independent() {
        let mut a = Ema::new(0.5);
        let mut b = Ema::new(0.5);
        for _ in 0..10 {
            a.update(1.0, 0.1);
        }
        for _ in 0..100 {
            b.update(1.0, 0.01);
        }
        assert!((a.value() - b.value()).abs() < 1e-4);
        assert!(approx(a.value(), 1.0 - (-2.0f32).exp()));
        for _ in 0..1000 {
            a.update(1.0, 0.1);
        }
        assert!(approx(a.value(), 1.0));
        assert_eq!(Ema::alpha(0.0, 1.0), 0.0);
    }

    #[test]
    fn rolling_peak_decays_to_floor() {
        let mut p = RollingPeak::new(1.0, 0.01);
        assert_eq!(p.update(100.0, 0.25), 100.0);
        let after = p.update(0.0, 1.0);
        assert!((after - 99.0).abs() < 1e-9, "decays 1%/s: {after}");
        for _ in 0..100_000 {
            p.update(0.0, 1.0);
        }
        assert_eq!(p.peak(), 1.0);
        assert_eq!(p.update(f64::NAN, 1.0), 1.0);
    }

    #[test]
    fn normalize_rate_bounds() {
        assert_eq!(normalize_rate(0.0, 10.0, 1.0), 0.0);
        assert_eq!(normalize_rate(-5.0, 10.0, 1.0), 0.0);
        assert_eq!(normalize_rate(f64::NAN, 10.0, 1.0), 0.0);
        assert!(approx(normalize_rate(10.0, 10.0, 1.0), 1.0));
        assert_eq!(normalize_rate(1e12, 10.0, 1.0), 1.0);
        assert!(approx(normalize_rate(3.0, 15.0, 1.0), 0.5));
        assert!(normalize_rate(10.0, 100.0, 1.0) > 0.5);
    }

    #[test]
    fn self_cpu_subtraction() {
        assert_eq!(subtract_self_cpu(50.0, 10.0), 40.0);
        assert_eq!(subtract_self_cpu(5.0, 10.0), 0.0);
        assert_eq!(subtract_self_cpu(100.0, 0.0), 100.0);
        assert_eq!(subtract_self_cpu(150.0, 0.0), 100.0);
        assert_eq!(subtract_self_cpu(50.0, f32::NAN), 50.0);
        assert_eq!(subtract_self_cpu(50.0, -5.0), 50.0);
        let s = self_cpu_system_basis(200.0, 8);
        assert_eq!(s, 25.0);
        assert_eq!(subtract_self_cpu(30.0, s), 5.0);
        assert_eq!(self_cpu_system_basis(50.0, 0), 50.0);
    }

    #[test]
    fn activity_excludes_unavailable() {
        let on = |a| Channel { available: true, activity: a, ..Default::default() };
        let off = Channel { available: false, activity: 1.0, ..Default::default() };
        let w = [1.0; 5];
        assert_eq!(activity_score(&[on(1.0), on(0.0), off, off, off], &w), 0.5);
        assert_eq!(activity_score(&[off; 5], &w), 0.0);
        assert_eq!(activity_score(&[on(1.0), on(0.0)], &[3.0, 1.0]), 0.75);
        assert_eq!(activity_score(&[on(1.0), on(0.0)], &[0.0, 0.0]), 0.0);
    }

    #[test]
    fn spec_parsing() {
        assert_eq!(MetricSpec::parse("cpu").unwrap(), MetricSpec::new(MetricKind::Cpu));
        assert_eq!(MetricSpec::parse(" NIC ").unwrap(), MetricSpec::new(MetricKind::Nic));
        assert_eq!(MetricSpec::parse("nic:auto").unwrap(), MetricSpec::new(MetricKind::Nic));
        let d = MetricSpec::parse(r"disk-dev:C:\").unwrap();
        assert_eq!(d.kind, MetricKind::DiskDev);
        assert_eq!(d.instance.as_deref(), Some(r"C:\"));
        assert_eq!(d.key(), r"disk-dev:C:\");
        assert_eq!(MetricSpec::parse("cpu:3").unwrap().instance.as_deref(), Some("3"));
        assert!(MetricSpec::parse("cpu:big").is_err(), "a core by number");
        assert!(MetricSpec::parse("ram:0").is_err());
        assert!(MetricSpec::parse("fan").is_err());
        assert_eq!(MetricSpec::parse("cpu_temp").unwrap().kind, MetricKind::CpuTemp);
        assert!(MetricSpec::parse("gpu-volt:0").is_err());
        assert_eq!(MetricSpec::parse("disk_dev").unwrap().kind, MetricKind::DiskDev);
        for k in MetricKind::ALL {
            assert_eq!(MetricKind::from_id(k.id()), Some(k));
        }
    }

    #[test]
    fn sensors_and_cores_normalise() {
        use crate::collector::SensorSample;
        assert_eq!(temp_level(30.0), 0.0);
        assert_eq!(temp_level(95.0), 1.0);
        assert!(approx(temp_level(62.5), 0.5));
        let mut seen = None;
        assert_eq!(clock_level(2000.0, Some(4000.0), &mut seen), 0.5, "against the nominal clock");
        assert_eq!(clock_level(5000.0, Some(4000.0), &mut seen), 1.0, "boost raises the top");
        assert_eq!(clock_level(2500.0, Some(4000.0), &mut seen), 0.5);
        let mut seen = None;
        assert_eq!(clock_level(20.0, None, &mut seen), 0.02, "an idle clock with no rating isn't full");
        assert_eq!(clock_level(2000.0, None, &mut seen), 1.0);
        assert_eq!(clock_level(500.0, None, &mut seen), 0.25);
        let mut seen = None;
        assert_eq!(volt_level(1.0, &mut seen), 0.0);
        assert!(approx(volt_level(1.1, &mut seen), 0.4), "a narrow range reads over the minimum span");
        assert!(approx(volt_level(1.5, &mut seen), 1.0));
        assert!(approx(volt_level(1.25, &mut seen), 0.5));

        let cfg = Config::default();
        let mut m = MetricsState::new(&cfg, &specs(&["cpu:1", "cpu:9", "cpu-temp", "gpu-freq", "cpu-volt", "gpu-temp"]));
        let r = RawMetrics {
            seq: 1,
            cpu_cores: vec![10.0, 90.0],
            cpu_self: Some(20.0),
            sensors: SensorSample { cpu_temp: Some(62.5), gpu_clock: Some(1000.0), gpu_clock_max: Some(2000.0), cpu_volt: Some(1.2), ..Default::default() },
            ..raw(1)
        };
        m.ingest(&r);
        for _ in 0..200 {
            m.tick(0.05);
        }
        assert!(approx(m.channel(0).level, 0.7), "core 1 less platomon's share: {:?}", m.channel(0));
        assert!(!m.channel(1).available, "no core 9");
        assert!(approx(m.channel(2).level, 0.5));
        assert!(approx(m.channel(3).level, 0.5));
        assert!(m.channel(4).available && m.channel(4).level == 0.0, "first voltage: the bottom of its range");
        assert!(!m.channel(5).available, "no GPU temperature");
        let rd = m.readings();
        assert_eq!((rd[0].name.as_deref(), rd[0].pct), (Some("1"), Some(70.0)));
        assert_eq!((rd[2].value, rd[3].value, rd[4].value, rd[5].value), (Some(62.5), Some(1000.0), Some(1.2), None));
    }

    #[test]
    fn disk_temperatures() {
        let cfg = Config::default();
        let mut m = MetricsState::new(&cfg, &specs(&["disk-temp", "disk-temp:C:", "disk-temp:Data", "disk-temp:gone", "disk_temp:E:\\"]));
        let disk = |name: &str, alt: &str, temp| IoSample { alt: Some(alt.into()), temp, ..io(name, 0.0, 0.0) };
        let disks = vec![disk("System", r"C:\", Some(44.0)), disk("Data", r"D:\", Some(25.0)), disk("Data", r"F:\", Some(62.5)), disk("Stick", r"E:\", None)];
        m.ingest(&RawMetrics { disks, ..raw(1) });
        let rd = m.readings();
        assert_eq!(rd.iter().map(|r| r.value).collect::<Vec<_>>(), [Some(62.5), Some(44.0), Some(62.5), None, None]);
        assert_eq!((rd[0].name.as_deref(), rd[1].name.as_deref()), (None, Some("C:")));
        for _ in 0..200 {
            m.tick(0.05);
        }
        assert!(approx(m.channel(0).level, 0.5));
        assert!(!m.channel(3).available && !m.channel(4).available, "no such disk, and one that gives none");
        m.ingest(&raw(2));
        assert!(!m.channel(0).available, "no disks");
    }

    fn io(name: &str, a: f64, b: f64) -> IoSample {
        IoSample { name: name.into(), a_bps: a, b_bps: b, ..Default::default() }
    }

    #[test]
    fn auto_pick_has_hysteresis() {
        let mut chosen = None;
        let l1 = [io("eth0", 100.0, 0.0), io("wlan0", 5000.0, 0.0)];
        assert_eq!(pick(&l1, None, &mut chosen).unwrap().name, "wlan0");
        let l2 = [io("eth0", 6000.0, 0.0), io("wlan0", 5000.0, 0.0)];
        assert_eq!(pick(&l2, None, &mut chosen).unwrap().name, "wlan0", "sticky within 1.5x");
        let l3 = [io("eth0", 20000.0, 0.0), io("wlan0", 5000.0, 0.0)];
        assert_eq!(pick(&l3, None, &mut chosen).unwrap().name, "eth0");
        assert_eq!(pick(&l3, Some("WLAN0"), &mut chosen).unwrap().name, "wlan0");
        assert!(pick(&l3, Some("nope"), &mut chosen).is_none());
    }

    fn raw(seq: u64) -> RawMetrics {
        RawMetrics {
            seq,
            elapsed: 0.25,
            cpu_total: Some(60.0),
            cpu_self: Some(20.0),
            mem_used: Some(4),
            mem_total: Some(8),
            disk_read_bps: Some(0.0),
            disk_write_bps: Some(0.0),
            nics: vec![io("eth0", 2e6, 1e6)],
            ..RawMetrics::default()
        }
    }

    fn specs(s: &[&str]) -> Vec<MetricSpec> {
        s.iter().map(|x| MetricSpec::parse(x).unwrap()).collect()
    }

    #[test]
    fn state_applies_guard_and_marks_na() {
        let cfg = Config::default();
        let mut m = MetricsState::new(&cfg, &specs(&["cpu", "ram", "disk", "net", "gpu", "nic", "disk-dev:X"]));
        m.ingest(&raw(1));
        for _ in 0..200 {
            m.tick(0.05);
        }
        let cpu = m.channel(0);
        assert!(cpu.available && approx(cpu.level, 0.4), "{cpu:?}");
        assert!(approx(m.channel(1).level, 0.5));
        assert!(!m.channel(3).available, "net n/a");
        assert!(!m.channel(4).available, "gpu n/a");
        assert!(m.channel(5).available, "nic auto-picked");
        assert!(!m.channel(6).available, "named disk missing");
        let r = m.readings();
        assert_eq!(r[0].pct, Some(40.0));
        assert_eq!(r[3].a, None);
        assert_eq!(r[5].name.as_deref(), Some("eth0"));
        assert_eq!(r[5].a, Some(2.0));
        assert_eq!(r[6].name.as_deref(), Some("X"));
        // available: cpu 0.4, ram 0 (no change), disk 0, nic = level at its own peak = 1.0
        assert!(approx(m.activity(&Weights::default()), (0.4 + 1.0) / 4.0));
    }

    #[test]
    fn same_seq_ingested_once() {
        let cfg = Config::default();
        let mut m = MetricsState::new(&cfg, &specs(&["cpu"]));
        let mut r = raw(1);
        m.ingest(&r);
        r.cpu_total = Some(100.0);
        m.ingest(&r);
        assert_eq!(m.readings()[0].pct, Some(40.0));
        r.seq = 2;
        m.ingest(&r);
        assert_eq!(m.readings()[0].pct, Some(80.0));
    }

    #[test]
    fn sound_channels_parse() {
        let p = |s: &str| MetricSpec::parse(s);
        assert_eq!(p("sound").unwrap().channel(), None);
        assert_eq!(p("sound:auto").unwrap().channel(), None);
        assert_eq!(p("sound-bass:Left").unwrap().key(), "sound-bass:left");
        assert_eq!(p("sound-treble:2").unwrap().channel(), Some(SoundChannel::Ch(1)));
        assert_eq!(p("sound-pitch:mix").unwrap().channel(), Some(SoundChannel::Mix));
        assert!(p("sound-mid:loud").is_err());
        assert!(p("sound:9").is_err());
        // others' instances are not channels
        assert_eq!(p("nic:left").unwrap().channel(), None);
    }

    #[test]
    fn sound_metrics_hear_their_channels() {
        let cfg = Config::default();
        let mut m = MetricsState::new(&cfg, &specs(&["cpu", "sound", "sound-bass:left", "sound-treble:right", "sound-pitch"]));
        assert_eq!(m.hears(), vec![None, Some(SoundChannel::Ch(0)), Some(SoundChannel::Ch(1))]);
        // the left is all bass, the right all treble, the mix both
        let mut lows = [0.0f32; crate::audio::BANDS];
        let mut highs = lows;
        for b in 0..crate::audio::BANDS {
            if BandPart::of(b) == BandPart::Bass {
                lows[b] = 0.5;
            } else if BandPart::of(b) == BandPart::Treble {
                highs[b] = 0.5;
            }
        }
        let both: [f32; crate::audio::BANDS] = std::array::from_fn(|b| lows[b].max(highs[b]));
        m.set_sound_response(0.05);
        for _ in 0..100 {
            m.hear(
                |c| match c {
                    None => Some(Heard { peak: 0.5, bands: both }),
                    Some(SoundChannel::Ch(0)) => Some(Heard { peak: 0.5, bands: lows }),
                    Some(SoundChannel::Ch(1)) => Some(Heard { peak: 0.5, bands: highs }),
                    _ => None,
                },
                0.05,
            );
            m.tick(0.05);
        }
        // a steady sound reaches the top of its auto-gain
        for i in 1..=3 {
            assert!(m.channel(i).available && m.channel(i).level > 0.8, "{i}: {:?}", m.channel(i));
        }
        let r = m.readings();
        assert_eq!(r[2].name.as_deref(), Some("L"));
        assert!(r[1].pct.is_some_and(|p| p > 80.0));
        // not sampled: the cpu reads nothing, the sound keeps its level
        m.ingest(&raw(1));
        assert_eq!(m.readings()[0].pct, Some(40.0));
        assert!(m.readings()[1].pct.is_some());
        // the left's treble is silent; the right's pitch would sit high
        let mut s = MetricsState::new(&cfg, &specs(&["sound-treble:left", "sound-pitch:right", "sound"]));
        for _ in 0..100 {
            s.hear(
                |c| match c {
                    Some(SoundChannel::Ch(0)) => Some(Heard { peak: 0.5, bands: lows }),
                    Some(SoundChannel::Ch(1)) => Some(Heard { peak: 0.5, bands: highs }),
                    _ => None,
                },
                0.05,
            );
            s.tick(0.05);
        }
        assert!(s.channel(0).level < 0.05, "{:?}", s.channel(0));
        assert!(s.channel(1).level > 0.6, "{:?}", s.channel(1));
        // nothing heard on the mix: n/a
        assert!(!s.channel(2).available);
    }
}
