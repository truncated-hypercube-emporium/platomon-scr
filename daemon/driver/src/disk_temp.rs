//! The disks' temperatures, as Windows gives them to a normal user: the
//! storage driver's own reading (NVMe, and SATA where the driver has it),
//! else the disk's SMART data.
//!
//! A thread of its own reads them (a disk can take seconds to answer), and
//! only while someone asks. A disk that spins is left alone when it is
//! asleep, and when nothing has read or written it since the last reading:
//! asking must not keep it from sleeping.
//!
//! Disks behind a RAID controller or most USB adapters give none here; the
//! sensor service (run as administrator) may read them, and its readings
//! (by disk number) fill in for those ([`DiskTemps::set_elevated`]).

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use platomon_proto::metrics::IoSample;

/// A disk without moving parts is read this often, one that spins this often
/// (as is one that gave nothing).
const EVERY: Duration = Duration::from_secs(5);
const EVERY_SPINNING: Duration = Duration::from_secs(60);
/// A reading older than this is no reading.
const VALID: Duration = Duration::from_secs(30);
const VALID_SPINNING: Duration = Duration::from_secs(600);
/// Which disks a volume is on is looked up again after this.
const REMAP: Duration = Duration::from_secs(60);
/// Reading goes on this long after someone last asked.
const LINGER: Duration = Duration::from_secs(5);

pub use platomon_proto::smart::{from_descriptor, from_smart};

/// A disk, opened.
pub trait Drive {
    /// Not asleep (as far as Windows knows).
    fn awake(&self) -> bool;
    /// It has (or may have) moving parts.
    fn spins(&self) -> bool;
    /// Bytes read and written so far, if counted.
    fn moved(&self) -> Option<u64>;
    fn temp(&self) -> Option<f32>;
}

/// Where the disks are.
pub trait Disks: Send {
    /// The numbers of the disks a volume (by its mount point) is on.
    fn of_volume(&self, mount: &str) -> Vec<u32>;
    fn open(&self, disk: u32) -> Option<Box<dyn Drive>>;
}

/// What is known of one disk.
#[derive(Debug, Default)]
struct Known {
    temp: Option<(f32, Instant)>,
    spins: bool,
    moved: Option<u64>,
    next: Option<Instant>,
}

impl Known {
    fn refresh(&mut self, disks: &dyn Disks, disk: u32, now: Instant) {
        if self.next.is_some_and(|t| now < t) {
            return;
        }
        let Some(d) = disks.open(disk) else {
            *self = Self { next: Some(now + EVERY_SPINNING), ..Self::default() };
            return;
        };
        self.spins = d.spins();
        self.next = Some(now + EVERY_SPINNING);
        if !d.awake() {
            self.temp = None;
            return;
        }
        if self.spins && self.moved.is_some() && d.moved() == self.moved {
            return;
        }
        self.temp = d.temp().map(|t| (t, now));
        self.moved = d.moved();
        if self.temp.is_some() && !self.spins {
            self.next = Some(now + EVERY);
        }
    }

    fn temp(&self, now: Instant) -> Option<f32> {
        let valid = if self.spins { VALID_SPINNING } else { VALID };
        self.temp.filter(|t| now.saturating_duration_since(t.1) < valid).map(|t| t.0)
    }
}

/// The volumes asked about, and the disks they are on.
#[derive(Default)]
struct Book {
    volumes: HashMap<String, (Vec<u32>, Option<Instant>)>,
    disks: HashMap<u32, Known>,
}

impl Book {
    /// Look at what is due, for these volumes: the temperature of each (its
    /// hottest disk's).
    fn refresh(&mut self, source: &dyn Disks, wanted: &[String], now: Instant) -> HashMap<String, f32> {
        self.volumes.retain(|v, _| wanted.contains(v));
        for w in wanted {
            let (on, next) = self.volumes.entry(w.clone()).or_default();
            if next.is_none_or(|t| now >= t) {
                *on = source.of_volume(w);
                *next = Some(now + REMAP);
            }
        }
        let mut out = HashMap::new();
        for (v, (on, _)) in &self.volumes {
            for &d in on {
                let k = self.disks.entry(d).or_default();
                k.refresh(source, d, now);
                if let Some(t) = k.temp(now) {
                    let hottest = out.entry(v.clone()).or_insert(t);
                    *hottest = t.max(*hottest);
                }
            }
        }
        out
    }
}

#[derive(Default)]
struct State {
    wanted: Vec<String>,
    asked: Option<Instant>,
    temps: HashMap<String, f32>,
    /// The disks each volume is on.
    on: HashMap<String, Vec<u32>>,
    /// The sensor service's readings, by disk number.
    elevated: HashMap<u32, f32>,
    /// When `temps` was last gone through, and for which volumes.
    done: Option<Instant>,
    done_for: Vec<String>,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    news: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Reads the disks' temperatures while asked to.
pub struct DiskTemps {
    shared: Arc<Shared>,
}

impl DiskTemps {
    /// `None` where this platform has no way to.
    pub fn new() -> Option<Self> {
        #[cfg(windows)]
        {
            Self::over(Box::new(win::Physical))
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    pub fn over(disks: Box<dyn Disks>) -> Option<Self> {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        std::thread::Builder::new().name("disk temperatures".into()).spawn(move || run(&s, &*disks)).ok()?;
        Some(Self { shared })
    }

    /// Give these disks the latest of their temperatures. Never waits for one.
    pub fn fill(&self, list: &mut [IoSample]) {
        // (a disk's other name is where it is mounted; with none, its name is)
        let mount = |d: &IoSample| d.alt.clone().unwrap_or_else(|| d.name.clone());
        let mut s = self.shared.lock();
        let now = Instant::now();
        // (nor gives one from before a pause)
        if s.done.is_some_and(|t| now.saturating_duration_since(t) > VALID) {
            s.temps.clear();
        }
        s.asked = Some(now);
        s.wanted = list.iter().map(mount).collect();
        for d in list {
            let m = mount(d);
            // (else the service's, of the disks it is on: their hottest)
            let elevated = || s.on.get(&m)?.iter().filter_map(|n| s.elevated.get(n)).copied().reduce(f32::max);
            d.temp = s.temps.get(&m).copied().or_else(elevated);
        }
        self.shared.news.notify_all();
    }

    /// The sensor service's latest readings, by disk number: what a volume
    /// whose disks give nothing here takes.
    pub fn set_elevated(&self, temps: HashMap<u32, f32>) {
        self.shared.lock().elevated = temps;
    }

    /// Whether every disk last asked about has been looked at.
    pub fn settled(&self) -> bool {
        let s = self.shared.lock();
        s.done.is_some() && s.done_for == s.wanted
    }
}

impl Drop for DiskTemps {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.news.notify_all();
    }
}

fn run(shared: &Shared, disks: &dyn Disks) {
    let mut book = Book::default();
    loop {
        let wanted = {
            let mut s = shared.lock();
            while !s.stop && s.asked.is_none_or(|t| t.elapsed() > LINGER) {
                s = shared.news.wait(s).unwrap_or_else(|e| e.into_inner());
            }
            if s.stop {
                return;
            }
            s.wanted.clone()
        };
        let temps = book.refresh(disks, &wanted, Instant::now());
        let mut s = shared.lock();
        s.temps = temps;
        s.on = book.volumes.iter().map(|(v, (on, _))| (v.clone(), on.clone())).collect();
        s.done = Some(Instant::now());
        s.done_for = wanted;
        // a second, or less when stopped or asked about other disks
        let until = Instant::now() + Duration::from_secs(1);
        while !s.stop && s.wanted == s.done_for {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            s = shared.news.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

#[cfg(windows)]
mod win {
    use super::{Disks, Drive, from_descriptor, from_smart};
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(name: *const u16, access: u32, share: u32, security: *const c_void, how: u32, flags: u32, template: *mut c_void) -> *mut c_void;
        fn DeviceIoControl(h: *mut c_void, code: u32, input: *const c_void, inlen: u32, out: *mut c_void, outlen: u32, got: *mut u32, ov: *mut c_void) -> i32;
        fn GetDevicePowerState(h: *mut c_void, on: *mut i32) -> i32;
        fn GetVolumeNameForVolumeMountPointW(mount: *const u16, name: *mut u16, len: u32) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
    }

    const SHARE_READ_WRITE: u32 = 3;
    const OPEN_EXISTING: u32 = 3;
    const VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x56_0000;
    const DISK_PERFORMANCE: u32 = 0x7_0020;
    const STORAGE_PREDICT_FAILURE: u32 = 0x2D_1100;
    const STORAGE_QUERY_PROPERTY: u32 = 0x2D_1400;
    const SEEK_PENALTY: u32 = 7;
    const DEVICE_TEMPERATURE: u32 = 52;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// A disk or volume, opened for questions only (no reading, no writing:
    /// so anyone may).
    struct Handle(*mut c_void);

    impl Handle {
        fn open(name: &str) -> Option<Self> {
            let w = wide(name);
            // SAFETY: a NUL-terminated name; no security attributes or template.
            let h = unsafe { CreateFileW(w.as_ptr(), 0, SHARE_READ_WRITE, null(), OPEN_EXISTING, 0, null_mut()) };
            (!h.is_null() && h as isize != -1).then_some(Self(h))
        }

        /// The answer's bytes (`max` at most).
        fn ask(&self, code: u32, input: &[u8], max: usize) -> Option<Vec<u8>> {
            // (8-byte aligned)
            let mut buf = vec![0u64; max.div_ceil(8)];
            let mut got = 0;
            // SAFETY: our handle; buffers of at least the lengths given.
            let ok = unsafe {
                DeviceIoControl(self.0, code, input.as_ptr().cast(), input.len() as u32, buf.as_mut_ptr().cast(), max as u32, &mut got, null_mut())
            };
            let bytes = buf.iter().flat_map(|w| w.to_ne_bytes()).take((got as usize).min(max)).collect();
            (ok != 0).then_some(bytes)
        }

        fn property(&self, id: u32, max: usize) -> Option<Vec<u8>> {
            let mut q = [0u8; 12];
            q[..4].copy_from_slice(&id.to_le_bytes());
            self.ask(STORAGE_QUERY_PROPERTY, &q, max)
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: our handle, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    impl Drive for Handle {
        fn awake(&self) -> bool {
            let mut on = 0;
            // SAFETY: our handle, a valid out pointer.
            unsafe { GetDevicePowerState(self.0, &mut on) == 0 || on != 0 }
        }

        fn spins(&self) -> bool {
            // (one that won't say may)
            self.property(SEEK_PENALTY, 16).is_none_or(|b| b.get(8) != Some(&0))
        }

        fn moved(&self) -> Option<u64> {
            let b = self.ask(DISK_PERFORMANCE, &[], 88)?;
            let at = |n: usize| b.get(n..n + 8).map(|w| u64::from_le_bytes(w.try_into().unwrap_or_default()));
            Some(at(0)?.wrapping_add(at(8)?))
        }

        fn temp(&self) -> Option<f32> {
            self.property(DEVICE_TEMPERATURE, 1048)
                .and_then(|b| from_descriptor(&b))
                // (a flag, then the disk's own data)
                .or_else(|| self.ask(STORAGE_PREDICT_FAILURE, &[], 516).and_then(|b| from_smart(b.get(4..)?)))
        }
    }

    pub struct Physical;

    impl Disks for Physical {
        fn of_volume(&self, mount: &str) -> Vec<u32> {
            let mut at = mount.to_string();
            if !at.ends_with('\\') {
                at.push('\\');
            }
            let (at, mut name) = (wide(&at), [0u16; 64]);
            // SAFETY: a NUL-terminated path; `name` holds `len` units.
            if unsafe { GetVolumeNameForVolumeMountPointW(at.as_ptr(), name.as_mut_ptr(), name.len() as u32) } == 0 {
                return vec![];
            }
            let len = name.iter().position(|&c| c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&name[..len]);
            // (with the backslash it would be the volume's root folder)
            let Some(b) = Handle::open(name.trim_end_matches('\\')).and_then(|h| h.ask(VOLUME_GET_VOLUME_DISK_EXTENTS, &[], 8 + 24 * 32)) else {
                return vec![];
            };
            let long = |at: usize| b.get(at..at + 4).map(|w| u32::from_le_bytes(w.try_into().unwrap_or_default()));
            let mut on: Vec<u32> = (0..long(0).unwrap_or(0).min(32) as usize).filter_map(|n| long(8 + 24 * n)).collect();
            on.sort_unstable();
            on.dedup();
            on
        }

        fn open(&self, disk: u32) -> Option<Box<dyn Drive>> {
            Some(Box::new(Handle::open(&format!(r"\\.\PhysicalDrive{disk}"))?))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

    #[test]
    fn descriptors_are_read_as_windows_fills_them() {
        // an NVMe disk's own: 44 degrees, then two unnamed sensors
        let mut nvme = vec![0u8; 72];
        nvme[0] = 40;
        nvme[4] = 72;
        nvme[12] = 3;
        nvme[26] = 44;
        nvme[40] = 1;
        nvme[42] = 61;
        nvme[56] = 2;
        assert_eq!(from_descriptor(&nvme), Some(44.0), "the drive's own, not its hottest sensor");
        nvme[26] = 0;
        assert_eq!(from_descriptor(&nvme), Some(61.0));
        // it says it doesn't know; it claims more sensors than there are; cut short
        let mut none = nvme.clone();
        (none[42], none[43]) = (0, 0x80);
        assert_eq!(from_descriptor(&none), None);
        nvme[12] = 0xff;
        nvme[13] = 0xff;
        assert_eq!(from_descriptor(&nvme), Some(61.0));
        for n in 0..nvme.len() {
            let _ = from_descriptor(&nvme[..n]);
        }
        assert_eq!(from_descriptor(&[]), None);
    }

    fn smart(attributes: &[(u8, u8)]) -> Vec<u8> {
        let mut b = vec![0u8; 512];
        for (n, &(id, raw)) in attributes.iter().enumerate() {
            b[2 + 12 * n] = id;
            b[2 + 12 * n + 5] = raw;
            // (the range it has seen, in the rest of the raw value)
            b[2 + 12 * n + 7] = 10;
            b[2 + 12 * n + 9] = 48;
        }
        b[511] = 0u8.wrapping_sub(b.iter().fold(0u8, |a, &x| a.wrapping_add(x)));
        b
    }

    #[test]
    fn smart_data_is_checked() {
        assert_eq!(from_smart(&smart(&[(9, 200), (194, 25)])), Some(25.0));
        assert_eq!(from_smart(&smart(&[(190, 31), (194, 25)])), Some(25.0));
        assert_eq!(from_smart(&smart(&[(190, 31)])), Some(31.0));
        assert_eq!(from_smart(&smart(&[(190, 31), (194, 0)])), Some(31.0), "0: it doesn't know");
        assert_eq!(from_smart(&smart(&[(194, 240)])), None);
        assert_eq!(from_smart(&smart(&[(9, 40)])), None);
        let mut broken = smart(&[(194, 25)]);
        broken[100] ^= 1;
        assert_eq!(from_smart(&broken), None);
        assert_eq!(from_smart(&broken[..300]), None);
        assert_eq!(from_smart(&[]), None);
    }

    /// Disk 1 spins, 2 doesn't, 3 gives nothing; `pair` is on both 1 and 2.
    #[derive(Default)]
    struct Sim {
        reads: [AtomicU32; 4],
        moved: AtomicU64,
        asleep: AtomicBool,
        slow: AtomicBool,
    }

    struct Rack(Arc<Sim>);
    struct Bay(Arc<Sim>, u32);

    impl Disks for Rack {
        fn of_volume(&self, mount: &str) -> Vec<u32> {
            match mount {
                "hard" => vec![1],
                "solid" => vec![2],
                "usb" => vec![3],
                "pair" => vec![1, 2],
                _ => vec![],
            }
        }
        fn open(&self, disk: u32) -> Option<Box<dyn Drive>> {
            Some(Box::new(Bay(self.0.clone(), disk)))
        }
    }

    impl Drive for Bay {
        fn awake(&self) -> bool {
            self.1 != 1 || !self.0.asleep.load(Relaxed)
        }
        fn spins(&self) -> bool {
            self.1 != 2
        }
        fn moved(&self) -> Option<u64> {
            Some(self.0.moved.load(Relaxed))
        }
        fn temp(&self) -> Option<f32> {
            if self.0.slow.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(700));
            }
            self.0.reads[self.1 as usize].fetch_add(1, Relaxed);
            [None, Some(30.0), Some(50.0), None][self.1 as usize]
        }
    }

    #[test]
    fn idle_and_sleeping_disks_are_left_alone() {
        let sim = Arc::new(Sim::default());
        let rack = Rack(sim.clone());
        let reads = |d: usize| sim.reads[d].load(Relaxed);
        let mut book = Book::default();
        let wanted = ["hard", "solid", "usb", "pair", "gone"].map(String::from);
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut at = |t: u64| book.refresh(&rack, &wanted, t0 + s(t));
        let first = at(0);
        assert_eq!((first.get("hard"), first.get("solid"), first.get("pair")), (Some(&30.0), Some(&50.0), Some(&50.0)), "a pair: its hottest");
        assert!(!first.contains_key("usb") && !first.contains_key("gone"));
        for t in 1..300 {
            let x = at(t);
            assert_eq!((x.get("hard"), x.get("solid")), (Some(&30.0), Some(&50.0)), "at {t}");
        }
        assert_eq!(reads(1), 1, "nothing used it: left alone");
        assert!((58..=61).contains(&reads(2)), "{}", reads(2));
        assert!(reads(3) <= 5, "one that gives nothing is seldom asked");
        // in use: once a minute
        for t in 300..420 {
            sim.moved.fetch_add(1, Relaxed);
            at(t);
        }
        assert!((2..=4).contains(&reads(1)), "{}", reads(1));
        // asleep: never, and no reading
        let before = reads(1);
        sim.asleep.store(true, Relaxed);
        for t in 420..600 {
            sim.moved.fetch_add(1, Relaxed);
            at(t);
        }
        assert_eq!(reads(1), before);
        assert!(!at(600).contains_key("hard"));
        // idle for long: what it was then is no reading
        sim.asleep.store(false, Relaxed);
        assert!(at(700).contains_key("hard"));
        assert!(at(1250).contains_key("hard"));
        assert!(!at(1310).contains_key("hard"));
    }

    /// Asks this machine's disks (prints them; passes whatever they are).
    #[cfg(windows)]
    #[test]
    fn live_disks_answer_without_panicking() {
        for n in 0..8 {
            if let Some(d) = win::Physical.open(n) {
                eprintln!("disk {n}: awake {} spins {} moved {:?} temp {:?} moved {:?}", d.awake(), d.spins(), d.moved(), d.temp(), d.moved());
            }
        }
        for v in ["C:", r"C:\", "", "?", r"Q:\none"] {
            eprintln!("{v}: {:?}", win::Physical.of_volume(v));
        }
    }

    #[test]
    fn a_slow_disk_holds_nobody_up() {
        let sim = Arc::new(Sim::default());
        sim.slow.store(true, Relaxed);
        let d = DiskTemps::over(Box::new(Rack(sim.clone()))).unwrap();
        let disk = |alt: &str| IoSample { name: "Data".into(), alt: Some(alt.into()), ..Default::default() };
        let mut list = [disk("hard"), disk("solid"), IoSample { name: "usb".into(), ..Default::default() }];
        let start = Instant::now();
        for _ in 0..100 {
            d.fill(&mut list);
        }
        assert!(start.elapsed() < Duration::from_millis(300), "{:?}", start.elapsed());
        assert!(list.iter().all(|x| x.temp.is_none()) && !d.settled());
        while !d.settled() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        d.fill(&mut list);
        assert_eq!(list.each_ref().map(|x| x.temp), [Some(30.0), Some(50.0), None]);
        // the service's reading of disk 3 (the usb volume's), not over a disk's own
        d.set_elevated([(3, 23.0), (1, 99.0)].into());
        d.fill(&mut list);
        assert_eq!(list.each_ref().map(|x| x.temp), [Some(30.0), Some(50.0), Some(23.0)]);
        d.set_elevated(HashMap::new());
        d.fill(&mut list);
        assert_eq!(list[2].temp, None, "gone with the service");
    }

    #[test]
    fn nothing_is_read_while_nobody_asks() {
        let sim = Arc::new(Sim::default());
        let d = DiskTemps::over(Box::new(Rack(sim.clone()))).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(sim.reads[2].load(Relaxed), 0);
        let mut list = [IoSample { name: "solid".into(), ..Default::default() }];
        d.fill(&mut list);
        std::thread::sleep(LINGER + EVERY * 2);
        assert!(sim.reads[2].load(Relaxed) <= 2, "{}", sim.reads[2].load(Relaxed));
        drop(d);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(Arc::strong_count(&sim), 1, "its thread ends with it");
    }
}
