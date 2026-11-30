//! Throwaway test: the motherboard's voltages from a Nuvoton NCT6792D
//! through PawnIO's LpcIO module (as administrator, `LpcIO.bin` beside this
//! program): `vcore FILE`.
//!
//! What it writes to hardware ports, and nothing else:
//! * the chip's own "enter" (87 87) and "exit" (AA) sequences, and the
//!   selection of its hardware monitor (device 0B);
//! * the hardware monitor's index port (which register to look at), and its
//!   bank select (register 4E), put back afterwards.
//!
//! LpcIO's search for the chip's ports, done once, selects each of the
//! chip's devices in turn. No fan, voltage or lock setting is touched; if
//! the monitor is locked, the test says so and stops. Every access is made
//! holding the mutex other monitoring programs use.

#![cfg(windows)]

use std::ffi::{CStr, c_void};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn CreateMutexW(sa: *mut c_void, own: i32, name: *const u16) -> isize;
    fn WaitForSingleObject(h: isize, ms: u32) -> u32;
    fn ReleaseMutex(h: isize) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

type Open = unsafe extern "system" fn(*mut isize) -> i32;
type Load = unsafe extern "system" fn(isize, *const u8, usize) -> i32;
type Execute = unsafe extern "system" fn(isize, *const u8, *const u64, usize, *mut u64, usize, *mut usize) -> i32;
type Close = unsafe extern "system" fn(isize) -> i32;

struct Module {
    handle: isize,
    execute: Execute,
    close: Close,
}

impl Module {
    fn open(file: &Path) -> Result<Self, String> {
        let dll = r"C:\Program Files\PawnIO\PawnIOLib.dll";
        // SAFETY: a fixed, absolute path; exports by name with their
        // PawnIOLib.h signatures; the library stays loaded.
        let (open, load, execute, close) = unsafe {
            let lib = LoadLibraryExW(wide(dll).as_ptr(), std::ptr::null_mut(), 0x100 | 0x800);
            let sym = |n: &CStr| {
                let p = if lib.is_null() { std::ptr::null_mut() } else { GetProcAddress(lib, n.as_ptr() as *const u8) };
                if p.is_null() { Err(format!("{n:?} not found in {dll}")) } else { Ok(p) }
            };
            (
                std::mem::transmute::<*mut c_void, Open>(sym(c"pawnio_open")?),
                std::mem::transmute::<*mut c_void, Load>(sym(c"pawnio_load")?),
                std::mem::transmute::<*mut c_void, Execute>(sym(c"pawnio_execute")?),
                std::mem::transmute::<*mut c_void, Close>(sym(c"pawnio_close")?),
            )
        };
        let blob = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let mut handle = 0isize;
        // SAFETY: a valid out pointer.
        let hr = unsafe { open(&mut handle) };
        if hr < 0 {
            return Err(format!("pawnio_open 0x{:08x} (run as administrator)", hr as u32));
        }
        let me = Self { handle, execute, close };
        // SAFETY: our open handle; `blob` is `blob.len()` bytes.
        let hr = unsafe { load(handle, blob.as_ptr(), blob.len()) };
        if hr < 0 { Err(format!("{} refused: 0x{:08x}", file.display(), hr as u32)) } else { Ok(me) }
    }

    fn call<const N: usize>(&self, name: &CStr, input: &[u64]) -> Result<[u64; N], String> {
        let (mut out, mut n) = ([0u64; N], 0usize);
        // SAFETY: our open handle; a NUL-terminated name; both buffers with
        // their lengths.
        let hr =
            unsafe { (self.execute)(self.handle, name.as_ptr() as *const u8, input.as_ptr(), input.len(), out.as_mut_ptr(), N, &mut n) };
        if hr < 0 || n != N { Err(format!("{name:?} {input:x?}: 0x{:08x}", hr as u32)) } else { Ok(out) }
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: our handle, closed once.
        unsafe { (self.close)(self.handle) };
    }
}

/// The mutex monitoring programs hold while they use these ports.
struct IsaBus(isize);

struct Held<'a>(&'a IsaBus);

impl IsaBus {
    fn open() -> Result<Self, String> {
        // SAFETY: a NUL-terminated name.
        let h = unsafe { CreateMutexW(std::ptr::null_mut(), 0, wide(r"Global\Access_ISABUS.HTP.Method").as_ptr()) };
        if h == 0 { Err(format!("the ISA bus mutex: {}", std::io::Error::last_os_error())) } else { Ok(Self(h)) }
    }

    fn hold(&self) -> Result<Held<'_>, String> {
        // SAFETY: our handle. (0: taken; 0x80: taken from one that died)
        match unsafe { WaitForSingleObject(self.0, 2000) } {
            0 | 0x80 => Ok(Held(self)),
            _ => Err("the ISA bus is busy".into()),
        }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        // SAFETY: taken by `hold`, on this thread.
        unsafe { ReleaseMutex(self.0.0) };
    }
}

const BANK_SELECT: u8 = 0x4E;
/// OCCT's names for this board's (MSI X99A RAIDER) inputs, in the chip's order.
const NAMES: [&str; 15] =
    ["VCCIN", "+5V", "AVCC", "3VCC", "+12V", "DRAM VPP", "VCCIO", "3VSB", "VBAT", "VTT", "Vcore", "DRAM VPP", "DRAM C/D", "DRAM A/B", "VIN7"];

struct Chip {
    lpc: Module,
    bus: IsaBus,
    base: u64,
}

impl Chip {
    /// Find the chip and its hardware monitor.
    fn find(lpc: Module, bus: IsaBus, r: &mut String) -> Result<Self, String> {
        let held = bus.hold()?;
        for (slot, port) in [(0u64, 0x2eu64), (1, 0x4e)] {
            lpc.call::<0>(c"ioctl_select_slot", &[slot])?;
            lpc.call::<0>(c"ioctl_pio_outb", &[port, 0x87])?;
            lpc.call::<0>(c"ioctl_pio_outb", &[port, 0x87])?;
            let mut look = || -> Result<Option<u64>, String> {
                let reg = |n: u64| lpc.call::<1>(c"ioctl_superio_inb", &[n]).map(|v| v[0]);
                let (id, rev) = (reg(0x20)?, reg(0x21)?);
                let _ = writeln!(r, "slot {slot}: chip id {id:02X} {rev:02X}");
                if id != 0xC9 || !matches!(rev, 0x11 | 0x13) {
                    return Ok(None);
                }
                lpc.call::<0>(c"ioctl_find_bars", &[])?;
                lpc.call::<0>(c"ioctl_superio_outb", &[0x07, 0x0B])?;
                let base = lpc.call::<1>(c"ioctl_superio_inw", &[0x60])?[0];
                std::thread::sleep(Duration::from_millis(1));
                let again = lpc.call::<1>(c"ioctl_superio_inw", &[0x60])?[0];
                let _ = writeln!(r, "hardware monitor at {base:04X} (again {again:04X}), active {:02X}, lock register {:02X}", reg(0x30)?, reg(0x28)?);
                Ok((base == again && base >= 0x100 && base & 7 == 0).then_some(base))
            };
            let found = look();
            // (always left as it was)
            lpc.call::<0>(c"ioctl_pio_outb", &[port, 0xAA])?;
            if let Some(base) = found? {
                drop(held);
                return Ok(Self { lpc, bus, base });
            }
        }
        Err("no NCT6792D here".into())
    }

    fn index(&self, reg: u8) -> Result<(), String> {
        self.lpc.call::<0>(c"ioctl_pio_outb", &[self.base + 5, reg.into()]).map(drop)
    }

    fn data(&self) -> Result<u8, String> {
        Ok(self.lpc.call::<1>(c"ioctl_pio_inb", &[self.base + 6])?[0] as u8)
    }

    fn set_bank(&self, bank: u8) -> Result<(), String> {
        self.index(BANK_SELECT)?;
        // the only write to the data port there is: the bank
        self.lpc.call::<0>(c"ioctl_pio_outb", &[self.base + 6, bank.into()]).map(drop)
    }

    /// Registers of one bank; the bank selected before is put back.
    fn read(&self, bank: u8, regs: &[u8]) -> Result<Vec<u8>, String> {
        let _held = self.bus.hold()?;
        self.index(BANK_SELECT)?;
        let before = self.data()?;
        self.set_bank(bank)?;
        let values = regs.iter().map(|&x| self.index(x).and_then(|_| self.data())).collect::<Result<Vec<u8>, String>>();
        // (someone else in between: the values may be from another bank)
        self.index(BANK_SELECT)?;
        let still = self.data()?;
        self.set_bank(before)?;
        match still & 0x0f == bank & 0x0f {
            true => values,
            false => Err(format!("the bank changed under us ({still:02X})")),
        }
    }
}

fn test(r: &mut String) -> Result<(), String> {
    let here = std::env::current_exe().map_err(|e| e.to_string())?;
    let lpc = Module::open(&here.with_file_name("LpcIO.bin"))?;
    let _ = writeln!(r, "LpcIO loaded");
    let msr = Module::open(&here.with_file_name("IntelMSR.bin")).ok();
    let chip = Chip::find(lpc, IsaBus::open()?, r)?;
    let vendor = [chip.read(0x80, &[0x4F])?[0], chip.read(0x00, &[0x4F])?[0]];
    let _ = writeln!(r, "vendor {:02X}{:02X} (5CA3 = Nuvoton)", vendor[0], vendor[1]);
    if vendor != [0x5C, 0xA3] {
        return Err("the hardware monitor doesn't answer (locked?); stopped without changing anything".into());
    }
    let inputs: Vec<u8> = (0x80..0x8F).collect();
    let _ = writeln!(r, "\nall inputs (raw x 8 mV):");
    for (n, (v, name)) in chip.read(4, &inputs)?.iter().zip(NAMES).enumerate() {
        let _ = writeln!(r, "  IN{n:<2} {name:<9} raw {v:3}  {:.3} V", f64::from(*v) * 0.008);
    }
    let _ = writeln!(r, "\ntime since start, IN0, IN10, VID, package:");
    let start = Instant::now();
    let (mut lo, mut hi, mut errors) = (255u8, 0u8, 0);
    for phase in ["idle", "busy", "idle"] {
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            if phase == "busy" {
                for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
                    s.spawn(|| {
                        let mut x = 1.000_001f64;
                        while !stop.load(Ordering::Relaxed) {
                            x = std::hint::black_box(x * 1.000_000_1 + 1e-9);
                        }
                    });
                }
            }
            for _ in 0..24 {
                std::thread::sleep(Duration::from_millis(330));
                match chip.read(4, &[0x80, 0x8A]) {
                    Ok(v) => {
                        (lo, hi) = (lo.min(v[1]), hi.max(v[1]));
                        let m = |n: u64| msr.as_ref().and_then(|m| m.call::<1>(c"ioctl_read_msr", &[n]).ok()).map(|v| v[0]);
                        let vid = m(0x198).map_or(0.0, |v| ((v >> 32) & 0xffff) as f64 / 8192.0);
                        let temp = m(0x1A2).zip(m(0x1B1)).map_or(0, |(t, p)| ((t >> 16) & 0xff) as i64 - ((p >> 16) & 0x7f) as i64);
                        let (v0, v10) = (f64::from(v[0]) * 0.008, f64::from(v[1]) * 0.008);
                        let _ = writeln!(r, "  {:5.1} s {phase}  {v0:.3} V  {v10:.3} V  VID {vid:.3} V  {temp} C", start.elapsed().as_secs_f64());
                    }
                    Err(e) => {
                        errors += 1;
                        let _ = writeln!(r, "  {:5.1} s {phase}  {e}", start.elapsed().as_secs_f64());
                    }
                }
            }
            stop.store(true, Ordering::Relaxed);
        });
    }
    let _ = writeln!(r, "IN10 from {:.3} to {:.3} V; {errors} of 72 reads failed", f64::from(lo) * 0.008, f64::from(hi) * 0.008);
    let t = Instant::now();
    let ok = (0..200).filter(|_| chip.read(4, &[0x8A]).is_ok()).count();
    let _ = writeln!(r, "{ok} of 200 quick reads, {:.0} us each", t.elapsed().as_secs_f64() * 1e6 / 200.0);
    Ok(())
}

fn main() {
    let Some(file) = std::env::args().nth(1) else { return eprintln!("vcore FILE (as administrator)") };
    println!("Reading the motherboard's voltages (about 30 s)...");
    let mut r = String::new();
    if let Err(e) = test(&mut r) {
        let _ = writeln!(r, "STOPPED: {e}");
    }
    let _ = writeln!(r, "end");
    let _ = std::fs::write(file, &r);
    println!("{r}");
}
