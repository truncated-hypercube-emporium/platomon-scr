//! Throwaway test: what can a metrics daemon read on this PC through PawnIO
//! and through the GPU driver, as a normal user, as an administrator, and
//! as a service in session 0 (with all of LocalSystem's privileges, and with
//! them trimmed)?
//!
//! * `pawnio-spike probe FILE [MODULES]`: probe in this process, write FILE.
//! * `pawnio-spike all FILE` (as administrator): probe here, then from a
//!   temporary service, twice; write everything to FILE. The service and its
//!   folder in Program Files are removed at the end.
//!
//! It only reads: the one PawnIO call it makes is `ioctl_read_msr`.

#![cfg(windows)]

use std::ffi::c_void;
use std::fmt::Write as _;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use platomon_driver::{gpu::GpuSampler, sensors::SensorSampler, system::SystemSampler};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PROBE_LIMIT: Duration = Duration::from_secs(60);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn GetCurrentThread() -> isize;
    fn SetThreadAffinityMask(thread: isize, mask: usize) -> usize;
    fn GetCurrentProcessId() -> u32;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
}

// ------------------------------------------------------------ PawnIO

type Open = unsafe extern "system" fn(*mut isize) -> i32;
type Load = unsafe extern "system" fn(isize, *const u8, usize) -> i32;
type Execute = unsafe extern "system" fn(isize, *const u8, *const u64, usize, *mut u64, usize, *mut usize) -> i32;
type Close = unsafe extern "system" fn(isize) -> i32;

struct PawnIo {
    handle: isize,
    execute: Execute,
    close: Close,
}

impl PawnIo {
    fn open(module: &Path) -> Result<Self, String> {
        // (the fixed folder only: an elevated program must not search for DLLs)
        let dll = r"C:\Program Files\PawnIO\PawnIOLib.dll";
        // SAFETY: a NUL-terminated path; exports by name with their
        // PawnIOLib.h signatures; the library stays loaded.
        let (open, load, execute, close) = unsafe {
            let lib = LoadLibraryW(wide(dll).as_ptr());
            if lib.is_null() {
                return Err(format!("can't load {dll}"));
            }
            let sym = |n: &std::ffi::CStr| {
                let p = GetProcAddress(lib, n.as_ptr() as *const u8);
                if p.is_null() { Err(format!("{n:?} missing from PawnIOLib.dll")) } else { Ok(p) }
            };
            (
                std::mem::transmute::<*mut c_void, Open>(sym(c"pawnio_open")?),
                std::mem::transmute::<*mut c_void, Load>(sym(c"pawnio_load")?),
                std::mem::transmute::<*mut c_void, Execute>(sym(c"pawnio_execute")?),
                std::mem::transmute::<*mut c_void, Close>(sym(c"pawnio_close")?),
            )
        };
        let blob = std::fs::read(module).map_err(|e| format!("{}: {e}", module.display()))?;
        let mut handle = 0isize;
        // SAFETY: a valid out pointer.
        let hr = unsafe { open(&mut handle) };
        if hr < 0 {
            return Err(format!("pawnio_open: 0x{:08x}{}", hr as u32, if hr as u32 == 0x8007_0005 { " (access denied)" } else { "" }));
        }
        let me = Self { handle, execute, close };
        // SAFETY: our open handle; `blob` is `blob.len()` bytes.
        let hr = unsafe { load(handle, blob.as_ptr(), blob.len()) };
        if hr < 0 {
            return Err(format!("pawnio_load: 0x{:08x}", hr as u32));
        }
        Ok(me)
    }

    fn msr(&self, msr: u32) -> Result<u64, String> {
        let (input, mut out, mut n) = (msr as u64, 0u64, 0usize);
        // SAFETY: our open handle; a NUL-terminated name; one u64 in and out.
        let hr = unsafe { (self.execute)(self.handle, c"ioctl_read_msr".as_ptr() as *const u8, &input, 1, &mut out, 1, &mut n) };
        match (hr < 0, n) {
            (true, _) => Err(format!("0x{:08x}", hr as u32)),
            (_, 0) => Err("no value".into()),
            _ => Ok(out),
        }
    }
}

impl Drop for PawnIo {
    fn drop(&mut self) {
        // SAFETY: our handle, closed once.
        unsafe { (self.close)(self.handle) };
    }
}

const MSRS: [(u32, &str); 9] = [
    (0x1A2, "temperature target (TjMax)"),
    (0x1B1, "package thermal status"),
    (0x19C, "core thermal status"),
    (0x198, "performance status (core voltage)"),
    (0x0CE, "platform info (base ratio)"),
    (0x0E7, "MPERF"),
    (0x0E8, "APERF"),
    (0x606, "RAPL units"),
    (0x611, "package energy"),
];

/// Degrees below TjMax, from a thermal status register.
fn below(v: u64) -> f64 {
    ((v >> 16) & 0x7f) as f64
}

fn report_pawnio(r: &mut String, module: &Path) {
    let p = match PawnIo::open(module) {
        Ok(p) => p,
        Err(e) => {
            let _ = writeln!(r, "PawnIO: FAILED: {e}");
            return;
        }
    };
    let _ = writeln!(r, "PawnIO: opened, IntelMSR loaded");
    for (m, what) in MSRS {
        let _ = match p.msr(m) {
            Ok(v) => writeln!(r, "  MSR 0x{m:03X} {what:<36} 0x{v:016x}"),
            Err(e) => writeln!(r, "  MSR 0x{m:03X} {what:<36} REFUSED {e}"),
        };
    }
    let tj = p.msr(0x1A2).map_or(0.0, |v| ((v >> 16) & 0xff) as f64);
    let _ = writeln!(r, "  TjMax {tj:.0} C");

    // the package idle, then with every thread busy, then cooling
    let line = |r: &mut String, phase: &str| {
        let temp = p.msr(0x1B1).map_or("n/a".into(), |v| format!("{:.0} C", tj - below(v)));
        let volt = p.msr(0x198).map_or("n/a".into(), |v| format!("{:.3} V", ((v >> 32) & 0xffff) as f64 / 8192.0));
        let _ = writeln!(r, "  {phase:<8} package {temp:>6}  core voltage {volt}");
    };
    for phase in ["idle", "busy", "cooling"] {
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            if phase == "busy" {
                for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
                    s.spawn(|| {
                        let mut x = 1.000_001f64;
                        while !stop.load(Ordering::Relaxed) {
                            for _ in 0..10_000 {
                                x = std::hint::black_box(x * 1.000_000_1 + 1e-9);
                            }
                        }
                    });
                }
            }
            for _ in 0..3 {
                std::thread::sleep(Duration::from_secs(2));
                line(r, phase);
            }
            stop.store(true, Ordering::Relaxed);
        });
    }

    // each logical processor's own sensor
    let mut cores = Vec::new();
    for c in 0..std::thread::available_parallelism().map_or(1, |n| n.get()).min(64) {
        // SAFETY: the current thread's pseudo handle.
        let old = unsafe { SetThreadAffinityMask(GetCurrentThread(), 1 << c) };
        std::thread::yield_now();
        cores.push(match p.msr(0x19C) {
            Ok(v) if v >> 31 & 1 == 1 => format!("{:.0}", tj - below(v)),
            Ok(_) => "invalid".into(),
            Err(e) => e,
        });
        if old != 0 {
            // SAFETY: as above; the mask it had.
            unsafe { SetThreadAffinityMask(GetCurrentThread(), old) };
        }
    }
    let _ = writeln!(r, "  per logical CPU, C: {}", cores.join(" "));
    // how long one read takes
    let t = Instant::now();
    let n = (0..1000).filter(|_| p.msr(0x1B1).is_ok()).count();
    let _ = writeln!(r, "  {n} of 1000 reads, {:.1} us each", t.elapsed().as_secs_f64() * 1e3);
}

// ------------------------------------------------------------ today's sources

fn report_samplers(r: &mut String) {
    let opt = |v: Option<f32>, u: &str| v.map_or("n/a".to_string(), |v| format!("{v:.3} {u}"));
    let mut sys = SystemSampler::new();
    sys.sample(0.25);
    std::thread::sleep(Duration::from_secs(1));
    let m = sys.sample(1.0);
    let _ = writeln!(
        r,
        "System: cpu {}  cores {}  ram {:?}/{:?}  disks {}  adapters {}",
        opt(m.cpu_total, "%"),
        m.cpu_cores.len(),
        m.mem_used,
        m.mem_total,
        m.disks.len(),
        m.nics.len()
    );
    let mut gpu = GpuSampler::new();
    gpu.sample();
    std::thread::sleep(Duration::from_secs(1));
    let g = gpu.sample();
    let _ = writeln!(r, "GPU load: backend {}  {}", gpu.backend_name(), opt(g.iter().filter_map(|g| g.util).reduce(f32::max), "%"));
    let mut s = SensorSampler::new();
    s.sample();
    std::thread::sleep(Duration::from_secs(1));
    let v = s.sample();
    let _ = writeln!(r, "Sensors: sources {}", s.sources());
    let _ = writeln!(r, "  gpu temp {}  clock {}  volt {}", opt(v.gpu_temp, "C"), opt(v.gpu_clock, "MHz"), opt(v.gpu_volt, "V"));
    let _ = writeln!(r, "  cpu temp {}  clock {}  volt {}", opt(v.cpu_temp, "C"), opt(v.cpu_clock, "MHz"), opt(v.cpu_volt, "V"));
}

fn run_hidden(exe: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(exe).args(args).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| format!("{exe}: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() { Ok(text) } else { Err(format!("{exe} {}: {text}", args.first().unwrap_or(&""))) }
}

fn system32(exe: &str) -> String {
    format!(r"C:\Windows\System32\{exe}")
}

/// Probe in this process; FILE is rewritten after each part, so a crash or
/// hang in a later one still leaves the earlier ones.
fn probe(file: &Path, modules: &Path) -> i32 {
    let mut r = String::new();
    let mut session = u32::MAX;
    // SAFETY: a valid out pointer.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) };
    let _ = writeln!(r, "session {session}");
    let privs = run_hidden(&system32("whoami.exe"), &["/priv", "/fo", "csv", "/nh"]).map_or(0, |t| t.lines().count());
    let _ = writeln!(r, "privileges in the token: {privs}");
    let save = |r: &str| std::fs::write(file, r).is_ok();
    if !save(&r) {
        return 1;
    }
    report_pawnio(&mut r, &modules.join("IntelMSR.bin"));
    save(&r);
    report_samplers(&mut r);
    let _ = writeln!(r, "probe finished");
    if save(&r) { 0 } else { 1 }
}

/// [`probe`] in a child process, killed if it hangs; its report.
fn probe_child(exe: &Path, file: &Path, modules: &Path) -> String {
    let _ = std::fs::remove_file(file);
    let child = Command::new(exe).arg("probe").arg(file).arg(modules).creation_flags(CREATE_NO_WINDOW).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return format!("can't start the probe: {e}\n"),
    };
    let start = Instant::now();
    let end = loop {
        match child.try_wait() {
            Ok(Some(s)) => break format!("probe exit {:?}\n", s.code()),
            Ok(None) if start.elapsed() < PROBE_LIMIT => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break "probe HUNG: stopped\n".into();
            }
        }
    };
    std::fs::read_to_string(file).unwrap_or_default() + &end
}

// ------------------------------------------------------------ the service

#[repr(C)]
struct ServiceStatus {
    kind: u32,
    state: u32,
    accepted: u32,
    exit: u32,
    specific: u32,
    checkpoint: u32,
    hint: u32,
}

#[repr(C)]
struct TableEntry {
    name: *const u16,
    main: Option<unsafe extern "system" fn(u32, *mut *mut u16)>,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn StartServiceCtrlDispatcherW(table: *const TableEntry) -> i32;
    fn RegisterServiceCtrlHandlerW(name: *const u16, handler: unsafe extern "system" fn(u32)) -> isize;
    fn SetServiceStatus(h: isize, s: *const ServiceStatus) -> i32;
}

static SERVICE_DIR: OnceLock<PathBuf> = OnceLock::new();

unsafe extern "system" fn on_control(_: u32) {}

unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    // SAFETY: called by the service dispatcher; the name is ignored for a
    // service with a process of its own.
    let h = unsafe { RegisterServiceCtrlHandlerW(wide("").as_ptr(), on_control) };
    let set = |state| {
        let s = ServiceStatus { kind: 0x10, state, accepted: 0, exit: 0, specific: 0, checkpoint: 0, hint: 0 };
        // SAFETY: the handle just registered; a valid SERVICE_STATUS.
        unsafe { SetServiceStatus(h, &s) };
    };
    set(4); // running
    if let (Some(dir), Ok(exe)) = (SERVICE_DIR.get(), std::env::current_exe()) {
        let text = probe_child(&exe, &dir.join("probe.txt"), dir);
        let _ = std::fs::write(dir.join("report.txt"), text);
    }
    set(1); // stopped
}

/// Removes the temporary service and folder, whatever happens.
struct Cleanup {
    name: String,
    dir: PathBuf,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = run_hidden(&system32("sc.exe"), &["stop", &self.name]);
        let _ = run_hidden(&system32("sc.exe"), &["delete", &self.name]);
        for _ in 0..20 {
            match std::fs::remove_dir_all(&self.dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(300)),
                _ => break,
            }
        }
    }
}

fn from_service(modules: &Path) -> Result<Vec<(&'static str, String)>, String> {
    let name = format!("platomon-spike-{}", std::process::id());
    let dir = PathBuf::from(r"C:\Program Files").join(&name);
    // (create_dir fails if it is there already: never someone else's folder)
    std::fs::create_dir(&dir).map_err(|e| format!("{}: {e} (run as administrator)", dir.display()))?;
    let _cleanup = Cleanup { name: name.clone(), dir: dir.clone() };
    let exe = dir.join("pawnio-spike.exe");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::copy(me, &exe).map_err(|e| e.to_string())?;
    std::fs::copy(modules.join("IntelMSR.bin"), dir.join("IntelMSR.bin")).map_err(|e| format!("IntelMSR.bin: {e}"))?;
    let sc = system32("sc.exe");
    let out = Command::new(&sc)
        .raw_arg(format!("create {name} binPath= \"\\\"{}\\\" service\" start= demand obj= LocalSystem", exe.display()))
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("sc create: {}", String::from_utf8_lossy(&out.stdout).trim()));
    }
    let mut all = Vec::new();
    for (what, trimmed) in [("SERVICE, all of LocalSystem's privileges", false), ("SERVICE, privileges trimmed to SeChangeNotify", true)] {
        if trimmed {
            run_hidden(&sc, &["privs", &name, "SeChangeNotifyPrivilege"])?;
        }
        let report = dir.join("report.txt");
        let _ = std::fs::remove_file(&report);
        run_hidden(&sc, &["start", &name])?;
        let start = Instant::now();
        while !report.exists() && start.elapsed() < PROBE_LIMIT + Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(300));
        }
        std::thread::sleep(Duration::from_secs(1));
        all.push((what, std::fs::read_to_string(&report).unwrap_or_else(|e| format!("no report: {e}\n"))));
        // let it stop before it is started again
        for _ in 0..30 {
            if run_hidden(&sc, &["query", &name]).is_ok_and(|t| t.contains("STOPPED")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    Ok(all)
}

/// Beside this program, else the user's folder.
fn default_modules() -> PathBuf {
    let here = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_default();
    if here.join("IntelMSR.bin").is_file() {
        return here;
    }
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("platomon").join("pawnio")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let modules = default_modules();
    match (args.first().map(String::as_str), args.get(1)) {
        (Some("probe"), Some(file)) => {
            std::process::exit(probe(Path::new(file), &args.get(2).map_or(modules, PathBuf::from)));
        }
        (Some("all"), Some(file)) => {
            let file = Path::new(file);
            let me = std::env::current_exe().expect("own path");
            println!("Probing as administrator (about 30 s)...");
            let mut r = format!("==== ADMINISTRATOR\n{}", probe_child(&me, &file.with_extension("part"), &modules));
            let _ = std::fs::remove_file(file.with_extension("part"));
            let _ = std::fs::write(file, &r);
            println!("Probing from a temporary service, twice (about 1 min)...");
            match from_service(&modules) {
                Ok(all) => {
                    for (what, text) in all {
                        let _ = write!(r, "\n==== {what}\n{text}");
                    }
                }
                Err(e) => {
                    let _ = writeln!(r, "\n==== SERVICE\nFAILED: {e}");
                }
            }
            let left = run_hidden(&system32("sc.exe"), &["query", &format!("platomon-spike-{}", std::process::id())]).is_ok();
            let folder = Path::new(r"C:\Program Files").join(format!("platomon-spike-{}", std::process::id())).exists();
            let _ = writeln!(r, "\n==== CLEANUP\nservice left: {left}  folder left: {folder}");
            let _ = std::fs::write(file, &r);
            println!("{r}");
        }
        (Some("service"), _) => {
            let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
            let _ = SERVICE_DIR.set(dir.unwrap_or_default());
            let name = wide("");
            let table = [TableEntry { name: name.as_ptr(), main: Some(service_main) }, TableEntry { name: std::ptr::null(), main: None }];
            // SAFETY: a null-terminated table that outlives the call.
            unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
        }
        _ => eprintln!("pawnio-spike probe FILE [MODULES] | all FILE (as administrator)"),
    }
}
