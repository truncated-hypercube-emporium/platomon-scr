//! What the service answers: the CPU's temperature and voltage, read when
//! asked for (and no more than [`EVERY`] so often, however many ask).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use platomon_proto::{Catalog, Device, Kind, Metric, Provider, Reading, Snapshot, Source};

/// Readings are taken no more often than this...
pub const EVERY: Duration = Duration::from_millis(100);
/// ...and a source that can't be opened is tried again after this.
const REOPEN: Duration = Duration::from_secs(30);

/// Reads model-specific registers, by number.
pub trait Msrs: Send {
    fn read(&self, msr: u32) -> Result<u64, String>;
}

const TEMPERATURE_TARGET: u32 = 0x1A2;
const THERM_STATUS: u32 = 0x19C;
const PACKAGE_THERM_STATUS: u32 = 0x1B1;
const PERF_STATUS: u32 = 0x198;

/// The package's temperature (else this core's), degrees Celsius: the
/// CPU's limit less how far below it the sensor reads.
fn temperature(m: &dyn Msrs) -> Option<f64> {
    let limit = match (m.read(TEMPERATURE_TARGET).ok()? >> 16) & 0xff {
        0 => 100, // (a few older parts don't say)
        t => t,
    };
    let below = |v: u64| (v >> 16) & 0x7f;
    let below = match m.read(PACKAGE_THERM_STATUS) {
        Ok(v) => below(v),
        // (the core's says whether its reading is valid)
        Err(_) => below(m.read(THERM_STATUS).ok().filter(|v| v & (1 << 31) != 0)?),
    };
    let t = limit as f64 - below as f64;
    Metric::Temp.plausible(t).then_some(t)
}

/// The core voltage, volts.
fn voltage(m: &dyn Msrs) -> Option<f64> {
    let v = ((m.read(PERF_STATUS).ok()? >> 32) & 0xffff) as f64 / 8192.0;
    Metric::Volt.plausible(v).then_some(v)
}

type Open = Box<dyn Fn() -> Result<Box<dyn Msrs>, String> + Send>;

struct State {
    open: Open,
    msrs: Result<Box<dyn Msrs>, String>,
    opened: Instant,
    taken: Option<Instant>,
    seq: u64,
    elapsed: f64,
    readings: Vec<Reading>,
    /// When anyone last asked.
    asked: Instant,
}

pub struct Sensors {
    state: Mutex<State>,
    instance: u64,
}

impl Sensors {
    pub fn new(open: Open, instance: u64) -> Self {
        let msrs = open();
        let now = Instant::now();
        let state = State { open, msrs, opened: now, taken: None, seq: 0, elapsed: 1.0, readings: vec![], asked: now };
        Self { state: Mutex::new(state), instance }
    }

    /// How long since anyone asked for readings.
    pub fn quiet(&self) -> Duration {
        self.lock().asked.elapsed()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl State {
    fn refresh(&mut self) {
        let now = Instant::now();
        self.asked = now;
        if self.taken.is_some_and(|t| now - t < EVERY) {
            return;
        }
        if self.msrs.is_err() && now - self.opened >= REOPEN {
            self.opened = now;
            self.msrs = (self.open)();
        }
        self.elapsed = self.taken.map_or(1.0, |t| (now - t).as_secs_f64());
        self.taken = Some(now);
        self.seq += 1;
        self.readings.clear();
        if let Ok(m) = &self.msrs {
            for (metric, value) in [(Metric::Temp, temperature(&**m)), (Metric::Volt, voltage(&**m))] {
                self.readings.extend(value.map(|value| Reading { device: "cpu".into(), metric, value }));
            }
        }
    }
}

impl Provider for Sensors {
    fn name(&self) -> String {
        format!("platomon-service {}", env!("CARGO_PKG_VERSION"))
    }

    fn instance(&self) -> u64 {
        self.instance
    }

    fn catalog(&self) -> Catalog {
        let s = self.lock();
        let source = match &s.msrs {
            Ok(_) => Source { name: "PawnIO".into(), working: true, note: String::new() },
            Err(e) => Source { name: "PawnIO".into(), working: false, note: e.clone() },
        };
        let cpu = Device { id: "cpu".into(), kind: Kind::Cpu, name: "CPU".into(), alt: None };
        // (the devices never change; whether the source works can)
        Catalog { rev: if s.msrs.is_ok() { 1 } else { 2 }, devices: vec![cpu], sources: vec![source] }
    }

    fn snapshot(&self) -> Snapshot {
        let mut s = self.lock();
        s.refresh();
        Snapshot { seq: s.seq, elapsed: s.elapsed, catalog: if s.msrs.is_ok() { 1 } else { 2 }, readings: s.readings.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Fake(HashMap<u32, u64>, Arc<AtomicU32>);
    impl Msrs for Fake {
        fn read(&self, msr: u32) -> Result<u64, String> {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.get(&msr).copied().ok_or("refused".into())
        }
    }

    fn fake(regs: &[(u32, u64)]) -> Fake {
        Fake(regs.iter().copied().collect(), Arc::default())
    }

    #[test]
    fn registers_are_read_as_the_cpu_means_them() {
        // an i7-5960X's own answers (tools/pawnio-spike)
        let m = fake(&[(0x1A2, 0x641200), (0x1B1, 0x882d0000), (0x19C, 0x88320000), (0x198, 0x242e_0000_2800)]);
        assert_eq!(temperature(&m), Some(55.0));
        assert!((voltage(&m).unwrap() - 1.1306).abs() < 1e-3);
        // no package sensor: the core's, if valid
        assert_eq!(temperature(&fake(&[(0x1A2, 0x641200), (0x19C, 0x88320000)])), Some(50.0));
        assert_eq!(temperature(&fake(&[(0x1A2, 0x641200), (0x19C, 0x00320000)])), None);
        // nothing, or nonsense
        assert_eq!(temperature(&fake(&[])), None);
        assert_eq!(temperature(&fake(&[(0x1A2, 0xff0000), (0x1B1, 0)])), None, "255 degrees");
        assert_eq!(voltage(&fake(&[(0x198, 0)])), None);
        assert_eq!(voltage(&fake(&[(0x198, u64::MAX)])), None);
    }

    #[test]
    fn many_asking_read_no_more_often() {
        let count: Arc<AtomicU32> = Arc::default();
        let c = count.clone();
        let regs: HashMap<u32, u64> = [(0x1A2, 0x641200), (0x1B1, 0x882d0000), (0x198, 0x242e_0000_2800)].into();
        let s = Sensors::new(Box::new(move || Ok(Box::new(Fake(regs.clone(), c.clone())))), 1);
        for _ in 0..1000 {
            assert_eq!(s.snapshot().readings.len(), 2);
        }
        let reads = count.load(Ordering::Relaxed);
        assert!(reads < 60, "{reads} reads for 1000 questions");
        assert!(s.quiet() < Duration::from_secs(1));
        assert!(s.catalog().sources[0].working);
    }

    #[test]
    fn without_pawnio_it_says_why() {
        let s = Sensors::new(Box::new(|| Err("PawnIO is not installed".into())), 1);
        assert!(s.snapshot().readings.is_empty());
        let c = s.catalog();
        assert_eq!((c.sources[0].working, c.sources[0].note.as_str()), (false, "PawnIO is not installed"));
        assert_eq!(c.rev, s.snapshot().catalog);
    }
}
