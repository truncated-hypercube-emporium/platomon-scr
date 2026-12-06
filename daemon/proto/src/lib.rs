//! The protocol between platomon and its metrics daemon.
//!
//! The client asks, the daemon answers, one request at a time. A message is
//! a `u32` length (little endian) and that many bytes of JSON. Requests can
//! only ask for readings: nothing in them names a file, a register or an
//! address. Either side may gain fields and metrics without a new
//! [`VERSION`]: unknown fields are ignored and unknown metrics read as
//! [`Metric::Unknown`].

pub mod client;
pub mod metrics;
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
pub mod place;
pub mod smart;
pub mod wire;

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

/// Client and daemon must agree on this.
pub const VERSION: u16 = 1;
/// The daemon's usual name.
pub const DEFAULT_NAME: &str = "platomon-metrics";
/// The sensor service's name, as a service and as a pipe.
pub const SERVICE_NAME: &str = "platomon-sensors";
/// Largest request and answer, bytes.
pub const MAX_REQUEST: usize = 4 * 1024;
pub const MAX_ANSWER: usize = 256 * 1024;

/// What a reading measures; its unit is fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Metric {
    /// Utilisation, 0..=100.
    Load,
    /// A GPU's memory controller, 0..=100.
    MemLoad,
    /// Bytes.
    Used,
    Total,
    /// Bytes per second: read or received, written or sent.
    RateIn,
    RateOut,
    /// Degrees Celsius.
    Temp,
    /// MHz: now, nominal, and the most it can reach.
    Clock,
    ClockBase,
    ClockMax,
    /// Volts.
    Volt,
    /// Something this version doesn't know.
    Unknown,
}

impl Metric {
    pub const ALL: [Metric; 11] = [
        Metric::Load,
        Metric::MemLoad,
        Metric::Used,
        Metric::Total,
        Metric::RateIn,
        Metric::RateOut,
        Metric::Temp,
        Metric::Clock,
        Metric::ClockBase,
        Metric::ClockMax,
        Metric::Volt,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Metric::Load => "load",
            Metric::MemLoad => "mem-load",
            Metric::Used => "used",
            Metric::Total => "total",
            Metric::RateIn => "rate-in",
            Metric::RateOut => "rate-out",
            Metric::Temp => "temp",
            Metric::Clock => "clock",
            Metric::ClockBase => "clock-base",
            Metric::ClockMax => "clock-max",
            Metric::Volt => "volt",
            Metric::Unknown => "unknown",
        }
    }

    /// Whether `v` can be a reading of this (a daemon's answer is checked:
    /// a broken one must not reach the solids).
    pub fn plausible(self, v: f64) -> bool {
        v.is_finite()
            && match self {
                Metric::Load | Metric::MemLoad => (0.0..=100.0).contains(&v),
                Metric::Used | Metric::Total => (0.0..1e18).contains(&v),
                Metric::RateIn | Metric::RateOut => (0.0..1e15).contains(&v),
                Metric::Temp => (-20.0..150.0).contains(&v),
                Metric::Clock | Metric::ClockBase | Metric::ClockMax => (1.0..20_000.0).contains(&v),
                Metric::Volt => (0.2..3.0).contains(&v),
                Metric::Unknown => false,
            }
    }
}

impl From<String> for Metric {
    fn from(s: String) -> Self {
        Self::ALL.into_iter().find(|m| m.id() == s).unwrap_or(Metric::Unknown)
    }
}

impl From<Metric> for String {
    fn from(m: Metric) -> Self {
        m.id().into()
    }
}

/// What a device is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Kind {
    Cpu,
    /// A logical processor; its name is its number.
    Core,
    Memory,
    Disk,
    /// Every disk together.
    AllDisks,
    Net,
    /// Every network adapter together (loopback excluded).
    AllNets,
    Gpu,
    Unknown,
}

impl Kind {
    pub const ALL: [Kind; 8] =
        [Kind::Cpu, Kind::Core, Kind::Memory, Kind::Disk, Kind::AllDisks, Kind::Net, Kind::AllNets, Kind::Gpu];

    pub fn id(self) -> &'static str {
        match self {
            Kind::Cpu => "cpu",
            Kind::Core => "core",
            Kind::Memory => "memory",
            Kind::Disk => "disk",
            Kind::AllDisks => "all-disks",
            Kind::Net => "net",
            Kind::AllNets => "all-nets",
            Kind::Gpu => "gpu",
            Kind::Unknown => "unknown",
        }
    }
}

impl From<String> for Kind {
    fn from(s: String) -> Self {
        Self::ALL.into_iter().find(|k| k.id() == s).unwrap_or(Kind::Unknown)
    }
}

impl From<Kind> for String {
    fn from(k: Kind) -> Self {
        k.id().into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    /// Stable across samples (and restarts, where the system allows).
    pub id: String,
    pub kind: Kind,
    pub name: String,
    /// Another name it goes by (a disk's mount point).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
}

/// Where readings come from, and why one is missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub name: String,
    pub working: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    /// Changes whenever the devices do ([`Snapshot::catalog`]).
    pub rev: u32,
    pub devices: Vec<Device>,
    #[serde(default)]
    pub sources: Vec<Source>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    /// [`Device::id`].
    pub device: String,
    pub metric: Metric,
    pub value: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Goes up with every sample the daemon takes.
    pub seq: u64,
    /// Seconds since its previous sample.
    pub elapsed: f64,
    /// The [`Catalog::rev`] the readings belong to.
    pub catalog: u32,
    /// A missing reading is not available (never 0).
    pub readings: Vec<Reading>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub v: u16,
    pub id: u32,
    pub ask: Ask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ask {
    Hello,
    Catalog,
    /// The latest sample: of these kinds of device only, or (empty) of all.
    Sample { kinds: Vec<Kind> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    /// The request's.
    pub id: u32,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Body {
    /// `instance` differs each time the daemon starts.
    Hello { version: u16, daemon: String, instance: u64 },
    Catalog(Catalog),
    Sample(Snapshot),
    Error { message: String },
}

/// What a daemon answers from.
pub trait Provider: Send + Sync {
    fn name(&self) -> String;
    fn instance(&self) -> u64;
    fn catalog(&self) -> Catalog;
    fn snapshot(&self) -> Snapshot;
}

/// The answer to one request's bytes.
pub fn answer(p: &dyn Provider, bytes: &[u8]) -> Answer {
    let error = |id, message: String| Answer { id, body: Body::Error { message } };
    let r: Request = match serde_json::from_slice(bytes) {
        Ok(r) => r,
        // (not the parser's own words: they can quote the request)
        Err(_) => return error(0, "not a request".into()),
    };
    // any version may say hello, to learn which this is
    if r.v != VERSION && r.ask != Ask::Hello {
        return error(r.id, format!("protocol {} asked for, this is {VERSION}", r.v));
    }
    let body = match r.ask {
        Ask::Hello => Body::Hello { version: VERSION, daemon: p.name(), instance: p.instance() },
        Ask::Catalog => Body::Catalog(p.catalog()),
        Ask::Sample { kinds } => {
            let mut s = p.snapshot();
            s.readings.retain(|r| r.metric.plausible(r.value));
            if !kinds.is_empty() {
                let c = p.catalog();
                s.readings.retain(|r| c.devices.iter().any(|d| d.id == r.device && kinds.contains(&d.kind)));
            }
            Body::Sample(s)
        }
    };
    Answer { id: r.id, body }
}

/// Whether `name` can be a daemon's: no path, no other machine.
pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn invalid(e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

/// Send one message of at most `max` bytes, in one write.
pub fn write_message(w: &mut impl Write, m: &impl Serialize, max: usize) -> io::Result<()> {
    let body = serde_json::to_vec(m).map_err(invalid)?;
    if body.len() > max {
        return Err(invalid("message too large"));
    }
    let mut out = (body.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(&body);
    w.write_all(&out)?;
    w.flush()
}

/// Receive one message's bytes (`None`: the other side is done). A length
/// over `max` is refused before anything is allocated for it.
pub fn read_message(r: &mut impl Read, max: usize) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        match r.read(&mut len[got..])? {
            0 if got == 0 => return Ok(None),
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => got += n,
        }
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > max {
        return Err(invalid("message too large"));
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body)?;
    Ok(Some(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;

    impl Provider for Fixed {
        fn name(&self) -> String {
            "fixed".into()
        }
        fn instance(&self) -> u64 {
            7
        }
        fn catalog(&self) -> Catalog {
            let d = |id: &str, kind| Device { id: id.into(), kind, name: id.into(), alt: None };
            Catalog { rev: 1, devices: vec![d("cpu", Kind::Cpu), d("gpu:0", Kind::Gpu)], sources: vec![] }
        }
        fn snapshot(&self) -> Snapshot {
            let r = |d: &str, metric, value| Reading { device: d.into(), metric, value };
            let readings = vec![
                r("cpu", Metric::Load, 40.0),
                r("cpu", Metric::Temp, f64::NAN),
                r("gpu:0", Metric::Load, 250.0),
                r("gpu:0", Metric::Temp, 60.0),
            ];
            Snapshot { seq: 3, elapsed: 0.25, catalog: 1, readings }
        }
    }

    fn ask(v: u16, ask: Ask) -> Body {
        answer(&Fixed, &serde_json::to_vec(&Request { v, id: 9, ask }).unwrap()).body
    }

    #[test]
    fn requests_are_answered_and_bad_ones_refused() {
        assert!(matches!(ask(VERSION, Ask::Hello), Body::Hello { version: VERSION, instance: 7, .. }));
        assert!(matches!(ask(99, Ask::Hello), Body::Hello { .. }), "any version may ask which this is");
        assert!(matches!(ask(99, Ask::Catalog), Body::Error { .. }));
        let Body::Sample(s) = ask(VERSION, Ask::Sample { kinds: vec![] }) else { panic!() };
        assert_eq!(s.readings.len(), 2, "impossible values are left out: {:?}", s.readings);
        let Body::Sample(s) = ask(VERSION, Ask::Sample { kinds: vec![Kind::Gpu] }) else { panic!() };
        assert_eq!(s.readings, [Reading { device: "gpu:0".into(), metric: Metric::Temp, value: 60.0 }]);
        for bad in [&b""[..], b"{", b"[]", b"null", br#"{"v":1,"id":1,"ask":{"read-file":"x"}}"#, b"\xff\xfe"] {
            assert!(matches!(answer(&Fixed, bad).body, Body::Error { .. }), "{bad:?}");
        }
    }

    #[test]
    fn newer_daemons_are_understood() {
        let s: Snapshot = serde_json::from_str(
            r#"{"seq":1,"elapsed":0.2,"catalog":4,"new":true,"readings":[{"device":"x","metric":"fan","value":900,"rpm":1}]}"#,
        )
        .unwrap();
        assert_eq!(s.readings[0].metric, Metric::Unknown);
        assert!(!s.readings[0].metric.plausible(900.0));
        let d: Device = serde_json::from_str(r#"{"id":"n","kind":"npu","name":"NPU"}"#).unwrap();
        assert_eq!(d.kind, Kind::Unknown);
        for m in Metric::ALL {
            assert_eq!(Metric::from(m.id().to_string()), m);
        }
        for k in Kind::ALL {
            assert_eq!(Kind::from(k.id().to_string()), k);
        }
    }

    #[test]
    fn framing_is_bounded() {
        let mut b = Vec::new();
        write_message(&mut b, &Request { v: 1, id: 2, ask: Ask::Catalog }, MAX_REQUEST).unwrap();
        let mut r = &b[..];
        assert!(read_message(&mut r, MAX_REQUEST).unwrap().is_some());
        assert!(read_message(&mut r, MAX_REQUEST).unwrap().is_none(), "a clean end");
        assert!(read_message(&mut &b[..b.len() - 1], MAX_REQUEST).is_err(), "cut short");
        assert!(read_message(&mut &b[..2], MAX_REQUEST).is_err(), "cut short in the length");
        assert!(read_message(&mut &u32::MAX.to_le_bytes()[..], MAX_REQUEST).is_err(), "4 GB refused");
        assert!(write_message(&mut Vec::new(), &"x".repeat(100), 50).is_err());
    }

    /// Pseudo-random, the same every run.
    fn roll(s: &mut u64) -> u64 {
        *s ^= *s << 13;
        *s ^= *s >> 7;
        *s ^= *s << 17;
        *s
    }

    /// `b` with a few bytes changed, dropped, doubled or added.
    fn mutate(b: &[u8], s: &mut u64) -> Vec<u8> {
        let mut b = b.to_vec();
        for _ in 0..1 + roll(s) % 6 {
            let at = (roll(s) % (b.len() as u64 + 1)) as usize;
            match roll(s) % 4 {
                0 if at < b.len() => b[at] = roll(s) as u8,
                1 if at < b.len() => drop(b.remove(at)),
                2 if at < b.len() => b.insert(at, b[at]),
                _ => b.insert(at, br#"{}[]",:0919eE+-."#[(roll(s) % 16) as usize]),
            }
        }
        b
    }

    #[test]
    fn mutated_requests_never_get_more_than_readings() {
        let mut s = 0x9e37_79b9_7f4a_7c15u64;
        let asks = [Ask::Hello, Ask::Catalog, Ask::Sample { kinds: vec![] }, Ask::Sample { kinds: vec![Kind::Gpu, Kind::Cpu] }];
        for k in 0..40_000 {
            let good = serde_json::to_vec(&Request { v: VERSION, id: k, ask: asks[k as usize % 4].clone() }).unwrap();
            let a = answer(&Fixed, &mutate(&good, &mut s));
            // whatever it was: an answer that fits, with nothing impossible
            assert!(serde_json::to_vec(&a).unwrap().len() < 2000);
            if let Body::Sample(x) = a.body {
                assert!(x.readings.len() <= 2 && x.readings.iter().all(|r| r.metric.plausible(r.value)));
            }
        }
        // deep nesting is refused, not followed
        for open in ["[", "{\"a\":"] {
            assert!(matches!(answer(&Fixed, open.repeat(800).as_bytes()).body, Body::Error { .. }));
        }
    }

    /// Answers with the same bytes to everything.
    struct Says(Vec<u8>, usize);
    impl Read for Says {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(self.0.len() - self.1);
            buf[..n].copy_from_slice(&self.0[self.1..self.1 + n]);
            self.1 += n;
            Ok(n)
        }
    }
    impl Write for Says {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl client::Link for Says {
        fn set_limit(&mut self, _: std::time::Duration) {}
    }

    #[test]
    fn a_client_survives_any_daemon() {
        let mut s = 0xdead_beef_cafe_f00du64;
        let frame = |b: &[u8]| [&(b.len() as u32).to_le_bytes()[..], b].concat();
        let hello = serde_json::to_vec(&Answer { id: 1, body: Body::Hello { version: VERSION, daemon: "d".into(), instance: 1 } }).unwrap();
        let sample = serde_json::to_vec(&Answer { id: 2, body: Body::Sample(Fixed.snapshot_clean()) }).unwrap();
        let catalog = serde_json::to_vec(&Answer { id: 2, body: Body::Catalog(Fixed.catalog()) }).unwrap();
        let mut got = 0;
        for k in 0..20_000 {
            let (h, body) = (if k % 5 == 0 { mutate(&hello, &mut s) } else { hello.clone() }, if k % 2 == 0 { &sample } else { &catalog });
            let mut all = [frame(&h), frame(&mutate(body, &mut s))].concat();
            if k % 7 == 0 {
                all = mutate(&all, &mut s);
            }
            let Ok(mut c) = client::Client::over(Box::new(Says(all, 0)), std::time::Duration::from_millis(1)) else { continue };
            assert!(!c.daemon.chars().any(char::is_control));
            if k % 2 == 0 {
                if let Ok(x) = c.sample() {
                    got += 1;
                    assert!(x.elapsed.is_finite() && x.elapsed > 0.0);
                    assert!(x.readings.iter().all(|r| r.metric.plausible(r.value)));
                }
            } else {
                got += u32::from(c.catalog().is_ok());
            }
        }
        assert!(got > 100, "some get through: {got}");
    }

    impl Fixed {
        fn snapshot_clean(&self) -> Snapshot {
            let mut s = self.snapshot();
            s.readings.retain(|r| r.value.is_finite());
            s
        }
    }

    #[test]
    fn names_are_plain() {
        assert!(valid_name(DEFAULT_NAME) && valid_name("a_1"));
        for bad in ["", "a/b", r"a\b", "a.b", r"..\x", "a b", "é", &"x".repeat(65)] {
            assert!(!valid_name(bad), "{bad}");
        }
    }
}
