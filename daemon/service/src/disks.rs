//! The disks' temperatures that only administrators can read: a RAID
//! volume's member disks (through the RAID driver's CSMI interface; the
//! volume's is its hottest member's), and disks behind a USB adapter that
//! passes ATA commands through (SAT). Disks whose temperature any user can
//! read are left to the metrics daemon.
//!
//! Read on a thread of its own (a disk can take seconds to answer), only
//! while someone asks, and with the daemon's care for disks that spin: one
//! asleep is left alone, and one is read again only after it has been used.
//! Nothing is ever written to a disk: only SMART READ DATA and IDENTIFY
//! DEVICE are sent.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A disk without moving parts is read this often, one that spins (or gave
/// nothing) this often...
const EVERY: Duration = Duration::from_secs(5);
const EVERY_SPINNING: Duration = Duration::from_secs(60);
/// ...and its reading is good for this long.
const VALID: Duration = Duration::from_secs(30);
const VALID_SPINNING: Duration = Duration::from_secs(600);
/// The disks are looked for again after this.
const RESCAN: Duration = Duration::from_secs(60);
/// Reading goes on this long after someone last asked.
const LINGER: Duration = Duration::from_secs(5);

/// A disk, opened.
pub trait Disk {
    /// Not asleep (as far as Windows knows).
    fn awake(&self) -> bool;
    /// It has (or may have) moving parts.
    fn spins(&self) -> bool;
    /// Bytes read and written so far, if counted.
    fn moved(&self) -> Option<u64>;
    /// Its temperature as only an administrator can read it.
    fn temp(&self) -> Option<f32>;
}

/// The machine's disks.
pub trait Disks: Send {
    /// The disks (by number) whose temperature only an administrator can
    /// read, and that may give one.
    fn find(&self) -> Vec<u32>;
    fn open(&self, disk: u32) -> Option<Box<dyn Disk>>;
}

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

#[derive(Default)]
struct Book {
    found: Vec<u32>,
    scanned: Option<Instant>,
    disks: HashMap<u32, Known>,
}

impl Book {
    fn refresh(&mut self, source: &dyn Disks, now: Instant) -> Vec<(u32, f32)> {
        if self.scanned.is_none_or(|t| now.saturating_duration_since(t) >= RESCAN) {
            self.found = source.find();
            self.scanned = Some(now);
            self.disks.retain(|d, _| self.found.contains(d));
        }
        let mut out = Vec::new();
        for &d in &self.found {
            let k = self.disks.entry(d).or_default();
            k.refresh(source, d, now);
            out.extend(k.temp(now).map(|t| (d, t)));
        }
        out
    }
}

#[derive(Default)]
struct State {
    asked: Option<Instant>,
    found: Vec<u32>,
    temps: Vec<(u32, f32)>,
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
    pub fn new() -> Option<Self> {
        Self::over(Box::new(win::Physical::default()))
    }

    pub fn over(disks: Box<dyn Disks>) -> Option<Self> {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        std::thread::Builder::new().name("disk temperatures".into()).spawn(move || run(&s, &*disks)).ok()?;
        Some(Self { shared })
    }

    /// The disks looked after (by number), and the latest temperature of
    /// each that has one. Never waits for a disk.
    pub fn latest(&self) -> (Vec<u32>, Vec<(u32, f32)>) {
        let mut s = self.shared.lock();
        s.asked = Some(Instant::now());
        self.shared.news.notify_all();
        (s.found.clone(), s.temps.clone())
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
        {
            let mut s = shared.lock();
            while !s.stop && s.asked.is_none_or(|t| t.elapsed() > LINGER) {
                s = shared.news.wait(s).unwrap_or_else(|e| e.into_inner());
            }
            if s.stop {
                return;
            }
        }
        let temps = book.refresh(disks, Instant::now());
        let mut s = shared.lock();
        s.temps = temps;
        s.found = book.found.clone();
        let until = Instant::now() + Duration::from_secs(1);
        while !s.stop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            s = shared.news.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// A disk's device id in the service's catalog, and back.
pub fn device_id(disk: u32) -> String {
    format!("physicaldrive{disk}")
}

#[cfg(windows)]
mod win {
    use super::{Disk, Disks};
    use platomon_proto::smart::{from_descriptor, from_smart, identify_serial, same_serial};
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(name: *const u16, access: u32, share: u32, security: *const c_void, how: u32, flags: u32, template: *mut c_void) -> *mut c_void;
        fn DeviceIoControl(h: *mut c_void, code: u32, input: *const c_void, inlen: u32, out: *mut c_void, outlen: u32, got: *mut u32, ov: *mut c_void) -> i32;
        fn GetDevicePowerState(h: *mut c_void, on: *mut i32) -> i32;
        fn CloseHandle(h: isize) -> i32;
    }

    const READ_WRITE: u32 = 0xC000_0000;
    const SHARE_READ_WRITE: u32 = 3;
    const OPEN_EXISTING: u32 = 3;
    const DISK_PERFORMANCE: u32 = 0x7_0020;
    const STORAGE_PREDICT_FAILURE: u32 = 0x2D_1100;
    const STORAGE_QUERY_PROPERTY: u32 = 0x2D_1400;
    const SCSI_PASS_THROUGH: u32 = 0x4_D004;
    const SCSI_MINIPORT: u32 = 0x4_D008;
    const SCSI_GET_ADDRESS: u32 = 0x4_1018;
    const DEVICE_PROPERTY: u32 = 0;
    const SEEK_PENALTY: u32 = 7;
    const DEVICE_TEMPERATURE: u32 = 52;
    const BUS_USB: u32 = 7;
    const BUS_RAID: u32 = 8;
    /// The most disks looked for.
    const MAX_DISKS: u32 = 32;
    /// ATA: SMART READ DATA (with its feature and signature), IDENTIFY DEVICE.
    const SMART: (u8, u8, u8, u8) = (0xB0, 0xD0, 0x4F, 0xC2);
    const IDENTIFY: (u8, u8, u8, u8) = (0xEC, 0, 0, 0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// A device opened for questions; `rw` (administrators only) for
    /// commands passed through to the disk.
    struct Handle(*mut c_void);

    impl Handle {
        fn open(name: &str, rw: bool) -> Option<Self> {
            let w = wide(name);
            let access = if rw { READ_WRITE } else { 0 };
            // SAFETY: a NUL-terminated name; no security attributes or template.
            let h = unsafe { CreateFileW(w.as_ptr(), access, SHARE_READ_WRITE, null(), OPEN_EXISTING, 0, null_mut()) };
            (!h.is_null() && h as isize != -1).then_some(Self(h))
        }

        /// Ask with `input`, the answer's bytes (`max` at most).
        fn ask(&self, code: u32, input: &[u8], max: usize) -> Option<Vec<u8>> {
            let mut buf = vec![0u64; max.div_ceil(8)];
            let mut got = 0;
            // SAFETY: our handle; buffers of at least the lengths given.
            let ok = unsafe {
                DeviceIoControl(self.0, code, input.as_ptr().cast(), input.len() as u32, buf.as_mut_ptr().cast(), max as u32, &mut got, null_mut())
            };
            let bytes = buf.iter().flat_map(|w| w.to_ne_bytes()).take((got as usize).min(max)).collect();
            (ok != 0).then_some(bytes)
        }

        /// Ask with `buf`, which the answer fills.
        fn exchange(&self, code: u32, buf: &mut [u8]) -> bool {
            // (8-byte aligned, as the structures inside want)
            let mut words = vec![0u64; buf.len().div_ceil(8)];
            // SAFETY: `words` covers `buf.len()` bytes.
            let bytes = unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), buf.len()) };
            bytes.copy_from_slice(buf);
            let mut got = 0;
            let len = buf.len() as u32;
            // SAFETY: our handle; one buffer of `len` bytes both ways.
            let ok = unsafe { DeviceIoControl(self.0, code, bytes.as_ptr().cast(), len, bytes.as_mut_ptr().cast(), len, &mut got, null_mut()) };
            buf.copy_from_slice(bytes);
            ok != 0
        }

        fn property(&self, id: u32, max: usize) -> Option<Vec<u8>> {
            let mut q = [0u8; 12];
            q[..4].copy_from_slice(&id.to_le_bytes());
            self.ask(STORAGE_QUERY_PROPERTY, &q, max)
        }

        /// The bus it is on, and its serial number.
        fn device(&self) -> Option<(u32, Option<String>)> {
            let b = self.property(DEVICE_PROPERTY, 1024)?;
            let long = |at: usize| b.get(at..at + 4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
            let serial = long(24).filter(|&o| o > 0).and_then(|o| {
                let s = b.get(o as usize..)?;
                let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
                Some(String::from_utf8_lossy(&s[..end]).trim().to_string()).filter(|s| !s.is_empty())
            });
            Some((long(28)?, serial))
        }

        /// The SCSI port it is on (`\\.\ScsiN:`).
        fn port(&self) -> Option<u8> {
            self.ask(SCSI_GET_ADDRESS, &[], 8).and_then(|b| b.get(4).copied())
        }

        /// Its temperature as any user can read it.
        fn plain_temp(&self) -> Option<f32> {
            self.property(DEVICE_TEMPERATURE, 1048)
                .and_then(|b| from_descriptor(&b))
                .or_else(|| self.ask(STORAGE_PREDICT_FAILURE, &[], 516).and_then(|b| from_smart(b.get(4..)?)))
        }

        /// SMART data through a USB adapter's ATA PASS-THROUGH (SAT), with
        /// the 16- or else the 12-byte command.
        fn sat_smart(&self) -> Option<Vec<u8>> {
            let ptr = size_of::<usize>();
            let round = |n: usize| n.div_ceil(ptr) * ptr;
            // SCSI_PASS_THROUGH, then 32 bytes of sense, then the data
            let data_at = round(20); // DataBufferOffset (a ULONG_PTR)
            let sense_at = data_at + ptr;
            let cdb_at = sense_at + 4;
            let size = round(cdb_at + 16);
            let data = size + 32;
            for len in [16u8, 12] {
                let mut b = vec![0u8; data + 512];
                b[..2].copy_from_slice(&(size as u16).to_le_bytes());
                b[6] = len; // CdbLength
                b[7] = 32; // SenseInfoLength
                b[8] = 1; // DataIn
                b[12..16].copy_from_slice(&512u32.to_le_bytes());
                b[16..20].copy_from_slice(&10u32.to_le_bytes()); // seconds
                b[data_at..data_at + ptr].copy_from_slice(&data.to_le_bytes()[..ptr]);
                b[sense_at..sense_at + 4].copy_from_slice(&(size as u32).to_le_bytes());
                let c = &mut b[cdb_at..cdb_at + 16];
                // PIO data-in; to the device, in blocks, the count in the sector count
                let (proto, flags) = (4 << 1, 0x0E);
                if len == 16 {
                    c[..15].copy_from_slice(&[0x85, proto, flags, 0, SMART.1, 0, 1, 0, 1, 0, SMART.2, 0, SMART.3, 0xA0, SMART.0]);
                } else {
                    c[..10].copy_from_slice(&[0xA1, proto, flags, SMART.1, 1, 1, SMART.2, SMART.3, 0xA0, SMART.0]);
                }
                // (status 0: good)
                if self.exchange(SCSI_PASS_THROUGH, &mut b) && b[2] == 0 && from_smart(&b[data..]).is_some() {
                    return Some(b[data..].to_vec());
                }
            }
            None
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: our handle, closed once.
            unsafe { CloseHandle(self.0 as isize) };
        }
    }

    /// The CSMI request header (SRB_IO_CONTROL) for a buffer of `total`.
    fn csmi(total: usize, signature: &[u8; 8], code: u32) -> Vec<u8> {
        let mut b = vec![0u8; total];
        b[..4].copy_from_slice(&28u32.to_le_bytes());
        b[4..12].copy_from_slice(signature);
        b[12..16].copy_from_slice(&30u32.to_le_bytes()); // seconds
        b[16..20].copy_from_slice(&code.to_le_bytes());
        b[24..28].copy_from_slice(&((total - 28) as u32).to_le_bytes());
        b
    }

    const CSMI_SAS: &[u8; 8] = b"CSMISAS\0";
    const PHY_INFO: u32 = 20;
    const STP_PASSTHRU: u32 = 25;

    /// A disk on a RAID controller's port (a CSMI phy's attached device).
    struct Member {
        phy: u8,
        port: u8,
        address: [u8; 8],
    }

    /// The SATA disks a RAID controller has.
    fn members(scsi: &Handle) -> Vec<Member> {
        let mut b = csmi(28 + 4 + 32 * 64, CSMI_SAS, PHY_INFO);
        if !scsi.exchange(SCSI_MINIPORT, &mut b) || b[20..24] != [0; 4] {
            return vec![];
        }
        (0..usize::from(b[28]).min(32))
            .filter_map(|n| {
                let e = 32 + 64 * n;
                let attached = e + 36;
                // a device there, that speaks SATA or STP
                (b[attached] != 0 && b[attached + 3] & 0x05 != 0).then(|| Member {
                    phy: b[attached + 20],
                    port: b[e + 28],
                    address: b[attached + 12..attached + 20].try_into().unwrap_or_default(),
                })
            })
            .collect()
    }

    /// An ATA command that reads 512 bytes, sent to `m`.
    fn ata_read(scsi: &Handle, m: &Member, (command, feature, mid, high): (u8, u8, u8, u8)) -> Option<Vec<u8>> {
        let (params, status, data) = (28, 28 + 44, 28 + 44 + 92);
        let mut b = csmi(data + 512, CSMI_SAS, STP_PASSTHRU);
        b[params] = m.phy;
        b[params + 1] = m.port;
        b[params + 4..params + 12].copy_from_slice(&m.address);
        // a register host-to-device FIS
        let f = params + 16;
        b[f..f + 13].copy_from_slice(&[0x27, 0x80, command, feature, 1, mid, high, 0xA0, 0, 0, 0, 0, 1]);
        // PIO, read
        b[params + 36..params + 40].copy_from_slice(&0x11u32.to_le_bytes());
        b[params + 40..params + 44].copy_from_slice(&512u32.to_le_bytes());
        (scsi.exchange(SCSI_MINIPORT, &mut b) && b[20..24] == [0; 4] && b[status] == 0).then(|| b[data..].to_vec())
    }

    /// How a disk's temperature is read.
    #[derive(Clone)]
    enum Way {
        /// Its RAID controller's member disks, but for these serial numbers
        /// (disks of the same controller that aren't in the volume).
        Raid { port: u8, not: Vec<String> },
        Sat,
    }

    struct Opened {
        disk: Handle,
        way: Way,
    }

    impl Disk for Opened {
        fn awake(&self) -> bool {
            let mut on = 0;
            // SAFETY: our handle, a valid out pointer.
            unsafe { GetDevicePowerState(self.disk.0, &mut on) == 0 || on != 0 }
        }

        fn spins(&self) -> bool {
            self.disk.property(SEEK_PENALTY, 16).is_none_or(|b| b.get(8) != Some(&0))
        }

        fn moved(&self) -> Option<u64> {
            let b = self.disk.ask(DISK_PERFORMANCE, &[], 88)?;
            let at = |n: usize| b.get(n..n + 8).map(|w| u64::from_le_bytes(w.try_into().unwrap_or_default()));
            Some(at(0)?.wrapping_add(at(8)?))
        }

        fn temp(&self) -> Option<f32> {
            match &self.way {
                Way::Sat => self.disk.sat_smart().and_then(|b| from_smart(&b)),
                Way::Raid { port, not } => {
                    let scsi = Handle::open(&format!(r"\\.\Scsi{port}:"), true)?;
                    members(&scsi)
                        .iter()
                        .filter(|m| {
                            let serial = ata_read(&scsi, m, IDENTIFY).and_then(|b| identify_serial(&b));
                            serial.is_none_or(|s| !not.iter().any(|n| same_serial(n, &s)))
                        })
                        .filter_map(|m| ata_read(&scsi, m, SMART).and_then(|b| from_smart(&b)))
                        .reduce(f32::max)
                }
            }
        }
    }

    /// The disks, each looked at once when first found: whether (and how)
    /// only an administrator can read its temperature. Finding them reads
    /// nothing from the disks themselves.
    #[derive(Default)]
    pub struct Physical {
        ways: std::sync::Mutex<std::collections::HashMap<u32, Option<Way>>>,
    }

    impl Physical {
        fn name(disk: u32) -> String {
            format!(r"\\.\PhysicalDrive{disk}")
        }

        /// How to read `disk`, if only an administrator can: a RAID volume,
        /// or a disk behind USB that gives no temperature to anyone.
        fn way(disk: u32) -> Option<Way> {
            let h = Handle::open(&Self::name(disk), true)?;
            let (bus, _) = h.device()?;
            match bus {
                BUS_RAID => {
                    let port = h.port()?;
                    // the other disks on that controller (not in the volume)
                    let not = (0..MAX_DISKS)
                        .filter(|&d| d != disk)
                        .filter_map(|d| Handle::open(&Self::name(d), false))
                        .filter(|o| o.port() == Some(port))
                        .filter_map(|o| o.device())
                        .filter(|(bus, _)| *bus != BUS_RAID)
                        .filter_map(|(_, serial)| serial)
                        .collect();
                    Some(Way::Raid { port, not })
                }
                BUS_USB if h.plain_temp().is_none() => Some(Way::Sat),
                _ => None,
            }
        }
    }

    impl Disks for Physical {
        fn find(&self) -> Vec<u32> {
            let mut ways = self.ways.lock().unwrap_or_else(|e| e.into_inner());
            // (gone: forgotten, so a disk that comes back is looked at anew)
            ways.retain(|&d, _| Handle::open(&Self::name(d), false).is_some());
            for d in 0..MAX_DISKS {
                if !ways.contains_key(&d) && Handle::open(&Self::name(d), false).is_some() {
                    ways.insert(d, Self::way(d));
                }
            }
            let mut found: Vec<u32> = ways.iter().filter(|(_, w)| w.is_some()).map(|(&d, _)| d).collect();
            found.sort_unstable();
            found
        }

        fn open(&self, disk: u32) -> Option<Box<dyn Disk>> {
            let way = self.ways.lock().unwrap_or_else(|e| e.into_inner()).get(&disk).cloned().flatten()?;
            Some(Box::new(Opened { disk: Handle::open(&Self::name(disk), true)?, way }))
        }
    }
}
#[cfg(not(windows))]
mod win {
    use super::{Disk, Disks};
    #[derive(Default)]
    pub struct Physical;
    impl Disks for Physical {
        fn find(&self) -> Vec<u32> {
            vec![]
        }
        fn open(&self, _: u32) -> Option<Box<dyn Disk>> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

    /// Disk 1 spins, 2 doesn't, 3 gives nothing.
    #[derive(Default)]
    struct Sim {
        reads: [AtomicU32; 4],
        moved: AtomicU64,
        asleep: AtomicBool,
    }
    struct Rack(Arc<Sim>);
    struct Bay(Arc<Sim>, u32);

    impl Disks for Rack {
        fn find(&self) -> Vec<u32> {
            vec![1, 2, 3]
        }
        fn open(&self, disk: u32) -> Option<Box<dyn Disk>> {
            Some(Box::new(Bay(self.0.clone(), disk)))
        }
    }

    impl Disk for Bay {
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
            self.0.reads[self.1 as usize].fetch_add(1, Relaxed);
            [None, Some(30.0), Some(20.0), None][self.1 as usize]
        }
    }

    #[test]
    fn disks_are_read_with_care() {
        let sim = Arc::new(Sim::default());
        let rack = Rack(sim.clone());
        let reads = |d: usize| sim.reads[d].load(Relaxed);
        let mut book = Book::default();
        let t0 = Instant::now();
        let mut at = |t: u64| book.refresh(&rack, t0 + Duration::from_secs(t));
        assert_eq!(at(0), vec![(1, 30.0), (2, 20.0)]);
        for t in 1..300 {
            assert_eq!(at(t), vec![(1, 30.0), (2, 20.0)], "at {t}");
        }
        assert_eq!(reads(1), 1, "unused: left alone");
        assert!((58..=61).contains(&reads(2)), "{}", reads(2));
        assert!(reads(3) <= 6, "one that gives nothing is seldom asked");
        // in use: once a minute; asleep: never, and no reading
        for t in 300..420 {
            sim.moved.fetch_add(1, Relaxed);
            at(t);
        }
        assert!((2..=4).contains(&reads(1)), "{}", reads(1));
        let before = reads(1);
        sim.asleep.store(true, Relaxed);
        for t in 420..600 {
            sim.moved.fetch_add(1, Relaxed);
            at(t);
        }
        assert_eq!(reads(1), before);
        assert_eq!(at(600), vec![(2, 20.0)]);
    }

    #[test]
    fn only_read_while_asked() {
        let sim = Arc::new(Sim::default());
        let d = DiskTemps::over(Box::new(Rack(sim.clone()))).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(sim.reads[2].load(Relaxed), 0, "nobody asked");
        assert_eq!(d.latest(), (vec![], vec![]), "never waits");
        let start = Instant::now();
        while d.latest().1.is_empty() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(d.latest(), (vec![1, 2, 3], vec![(1, 30.0), (2, 20.0)]));
        drop(d);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(Arc::strong_count(&sim), 1, "its thread ends with it");
    }

    /// This machine's disks, as administrator (prints them; passes whatever
    /// they are).
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn live_disks() {
        let p = win::Physical::default();
        let found = p.find();
        eprintln!("found {found:?}");
        for d in found {
            let o = p.open(d).unwrap();
            eprintln!("disk {d}: awake {} spins {} moved {:?} temp {:?}", o.awake(), o.spins(), o.moved(), o.temp());
        }
    }
}
