//! What the service answers: the CPU's temperature and voltage, read when
//! asked for (and no more than [`EVERY`] so often, however many ask), and
//! the temperatures of disks only an administrator can read ([`disks`]).
//!
//! [`disks`]: crate::disks

use std::sync::Mutex;
use std::time::{Duration, Instant};

use platomon_proto::{Catalog, Device, Kind, Metric, Provider, Reading, Snapshot, Source};

use crate::disks::{DiskTemps, device_id};
use crate::vcore::{Trouble, Vcore};

/// Readings are taken no more often than this...
pub const EVERY: Duration = Duration::from_millis(100);
/// ...and a source that can't be opened is tried again after this (sooner
/// when it was only busy).
const REOPEN: Duration = Duration::from_secs(30);
const REOPEN_BUSY: Duration = Duration::from_secs(1);

/// Reads model-specific registers, by number.
pub trait Msrs: Send {
    fn read(&self, msr: u32) -> Result<u64, String>;
}

const TEMPERATURE_TARGET: u32 = 0x1A2;
const THERM_STATUS: u32 = 0x19C;
const PACKAGE_THERM_STATUS: u32 = 0x1B1;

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

type Open<T> = Box<dyn Fn() -> Result<T, Trouble> + Send>;

/// A source, opened again now and then while it doesn't work.
struct Part<T> {
    open: Open<T>,
    now: Result<T, Trouble>,
    opened: Instant,
}

impl<T> Part<T> {
    fn new(open: Open<T>) -> Self {
        Self { now: open(), open, opened: Instant::now() }
    }

    fn retry(&mut self) {
        let after = if matches!(self.now, Err(Trouble::Busy)) { REOPEN_BUSY } else { REOPEN };
        if self.now.is_err() && self.opened.elapsed() >= after {
            self.now = (self.open)();
            self.opened = Instant::now();
        }
    }

    fn fail(&mut self, e: Trouble) {
        self.now = Err(e);
        self.opened = Instant::now();
    }

    fn source(&self, name: &str) -> Source {
        Source { name: name.into(), working: self.now.is_ok(), note: self.now.as_ref().err().map(ToString::to_string).unwrap_or_default() }
    }
}

struct State {
    msrs: Part<Box<dyn Msrs>>,
    vcore: Part<Vcore>,
    taken: Option<Instant>,
    seq: u64,
    elapsed: f64,
    readings: Vec<Reading>,
    disks: Option<DiskTemps>,
    /// The disks looked after, by number.
    found: Vec<u32>,
    /// When anyone last asked.
    asked: Instant,
}

pub struct Sensors {
    state: Mutex<State>,
    instance: u64,
}

impl Sensors {
    pub fn new(msrs: Open<Box<dyn Msrs>>, vcore: Open<Vcore>, disks: Option<DiskTemps>, instance: u64) -> Self {
        let now = Instant::now();
        let (msrs, vcore) = (Part::new(msrs), Part::new(vcore));
        let state = State { msrs, vcore, taken: None, seq: 0, elapsed: 1.0, readings: vec![], disks, found: vec![], asked: now };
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
        self.msrs.retry();
        self.vcore.retry();
        self.elapsed = self.taken.map_or(1.0, |t| (now - t).as_secs_f64());
        self.taken = Some(now);
        self.seq += 1;
        self.readings.clear();
        let temp = self.msrs.now.as_ref().ok().and_then(|m| temperature(&**m));
        let volt = match &mut self.vcore.now {
            Ok(v) => match v.read() {
                Ok(v) => Some(v).filter(|&v| Metric::Volt.plausible(v)),
                Err(e) => {
                    self.vcore.fail(e);
                    None
                }
            },
            Err(_) => None,
        };
        for (metric, value) in [(Metric::Temp, temp), (Metric::Volt, volt)] {
            self.readings.extend(value.map(|value| Reading { device: "cpu".into(), metric, value }));
        }
        if let Some(d) = &self.disks {
            let (found, temps) = d.latest();
            self.found = found;
            self.readings.extend(temps.into_iter().map(|(n, t)| Reading { device: device_id(n), metric: Metric::Temp, value: f64::from(t) }));
        }
    }

    /// The catalog's revision: it moves on when a source starts or stops
    /// working, or the disks looked after change.
    fn rev(&self) -> u32 {
        let disks = self.found.iter().fold(0u32, |m, &d| m | 1u32.wrapping_shl(d));
        1 + u32::from(self.msrs.now.is_err()) + 2 * u32::from(self.vcore.now.is_err()) + 4 * (disks % (1 << 29))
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
        let sources = vec![s.msrs.source("CPU temperature"), s.vcore.source("CPU voltage")];
        let cpu = Device { id: "cpu".into(), kind: Kind::Cpu, name: "CPU".into(), alt: None };
        let disks = s.found.iter().map(|&d| Device { id: device_id(d), kind: Kind::Disk, name: format!("PhysicalDrive{d}"), alt: None });
        Catalog { rev: s.rev(), devices: std::iter::once(cpu).chain(disks).collect(), sources }
    }

    fn snapshot(&self) -> Snapshot {
        let mut s = self.lock();
        s.refresh();
        Snapshot { seq: s.seq, elapsed: s.elapsed, catalog: s.rev(), readings: s.readings.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;
    use crate::vcore::tests::{Chip, Sim, open};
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
        let m = fake(&[(0x1A2, 0x641200), (0x1B1, 0x882d0000), (0x19C, 0x88320000)]);
        assert_eq!(temperature(&m), Some(55.0));
        // no package sensor: the core's, if valid
        assert_eq!(temperature(&fake(&[(0x1A2, 0x641200), (0x19C, 0x88320000)])), Some(50.0));
        assert_eq!(temperature(&fake(&[(0x1A2, 0x641200), (0x19C, 0x00320000)])), None);
        // nothing, or nonsense
        assert_eq!(temperature(&fake(&[])), None);
        assert_eq!(temperature(&fake(&[(0x1A2, 0xff0000), (0x1B1, 0)])), None, "255 degrees");
    }

    #[test]
    fn many_asking_read_no_more_often() {
        let count: Arc<AtomicU32> = Arc::default();
        let c = count.clone();
        let regs: HashMap<u32, u64> = [(0x1A2, 0x641200), (0x1B1, 0x882d0000)].into();
        let sim = Sim::new(Chip::new());
        let chip = sim.clone();
        let s = Sensors::new(Box::new(move || Ok(Box::new(Fake(regs.clone(), c.clone())))), Box::new(move || open(&sim)), None, 1);
        for _ in 0..1000 {
            assert_eq!(s.snapshot().readings.len(), 2);
        }
        let reads = count.load(Ordering::Relaxed);
        assert!(reads < 60, "{reads} reads for 1000 questions");
        assert!(chip.0.lock().unwrap().writes < 600, "and as few of the chip");
        assert!(s.quiet() < Duration::from_secs(1));
        assert!(s.catalog().sources.iter().all(|x| x.working));
    }

    #[test]
    fn without_pawnio_it_says_why() {
        let s = Sensors::new(Box::new(|| Err(Trouble::Wrong("PawnIO is not installed".into()))), Box::new(|| Err(Trouble::Wrong("no known board".into()))), None, 1);
        assert!(s.snapshot().readings.is_empty());
        let c = s.catalog();
        assert_eq!((c.sources[0].working, c.sources[0].note.as_str()), (false, "PawnIO is not installed"));
        assert_eq!(c.rev, s.snapshot().catalog);
        assert_eq!(c.sources[1].note, "no known board");
    }

    #[test]
    fn one_source_failing_leaves_the_other() {
        let sim = Sim::new(Chip::new());
        let chip = sim.clone();
        let regs: HashMap<u32, u64> = [(0x1A2, 0x641200), (0x1B1, 0x882d0000)].into();
        let s = Sensors::new(Box::new(move || Ok(Box::new(Fake(regs.clone(), Arc::default())))), Box::new(move || open(&sim)), None, 1);
        assert_eq!(s.snapshot().readings.len(), 2);
        let rev = s.catalog().rev;
        // others use the chip for a while: gone, then back within seconds
        chip.0.lock().unwrap().busy = true;
        std::thread::sleep(Duration::from_millis(2300));
        assert_eq!(s.snapshot().readings.len(), 1);
        assert!(s.catalog().sources[1].note.contains("using the chip"));
        chip.0.lock().unwrap().busy = false;
        std::thread::sleep(REOPEN_BUSY + EVERY);
        assert_eq!(s.snapshot().readings.len(), 2, "back");
        assert_eq!(s.catalog().rev, rev);
        // the chip is locked while it runs: temperature only, and why
        chip.0.lock().unwrap().vendor = [0xFF, 0xFF];
        std::thread::sleep(EVERY * 2);
        let x = s.snapshot();
        assert_eq!(x.readings.iter().map(|r| r.metric).collect::<Vec<_>>(), [Metric::Temp]);
        let c = s.catalog();
        assert!(c.sources[0].working && !c.sources[1].working && c.rev != rev && c.rev == x.catalog);
        // and it is left alone until it is time to look again
        let writes = chip.0.lock().unwrap().writes;
        std::thread::sleep(REOPEN_BUSY + EVERY * 2);
        assert_eq!(s.snapshot().readings.len(), 1);
        assert_eq!(chip.0.lock().unwrap().writes, writes);
    }
}
