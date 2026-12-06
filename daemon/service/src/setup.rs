//! `install`, `uninstall` and `status`. The first two need administrator
//! rights; nothing else of platomon's does.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use platomon_proto::SERVICE_NAME;
use platomon_proto::client::Client;

use crate::pawnio::{self, LPC_MODULE, MODULE};
use crate::vcore;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const EXE: &str = "platomon-service.exe";
/// Those logged in may start the service and see its state; only the system
/// and administrators may stop, change or remove it.
const PERMISSIONS: &str = "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWRPLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)";
/// All the service keeps of LocalSystem's privileges.
const PRIVILEGES: &str = "SeChangeNotifyPrivilege";

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemDirectoryW(buf: *mut u16, len: u32) -> u32;
}

/// `sc.exe` in the system's own folder (never one found along the way).
fn sc() -> Result<PathBuf, String> {
    let mut buf = [0u16; 300];
    // SAFETY: `buf` holds `len` units.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return Err("can't find the system folder".into());
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buf[..n])).join("sc.exe"))
}

fn run(args: &str) -> Result<String, String> {
    let out = Command::new(sc()?).raw_arg(args).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| format!("sc: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() { Ok(text) } else { Err(format!("sc {}: {text}", args.split(' ').next().unwrap_or(""))) }
}

/// Where the service lives, `Program Files\platomon\sensors` (beside the
/// metrics daemon): from the registry, not the environment (which whoever
/// starts the installer could change).
fn home() -> Result<PathBuf, String> {
    platomon_proto::place::sensors().ok_or("can't find Program Files".into())
}

/// Where earlier versions put it, `Program Files\platomon-service`.
fn old_home() -> Option<PathBuf> {
    platomon_proto::place::program_files().map(|p| p.join("platomon-service"))
}

/// Remove the service's files from `dir`, and `dir` if that empties it.
fn remove_files(dir: &Path) -> Result<(), String> {
    for f in [EXE, MODULE, LPC_MODULE] {
        let p = dir.join(f);
        if p.exists() {
            patiently(|| std::fs::remove_file(&p)).map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    // (only if empty: nothing in it that isn't the service's goes)
    let _ = std::fs::remove_dir(dir);
    Ok(())
}

fn exists() -> bool {
    run(&format!("query {SERVICE_NAME}")).is_ok()
}

/// Stop the service and wait until it has.
fn stop() {
    let _ = run(&format!("stop {SERVICE_NAME}"));
    for _ in 0..50 {
        match run(&format!("query {SERVICE_NAME}")) {
            Ok(t) if !t.contains("STOPPED") => std::thread::sleep(Duration::from_millis(100)),
            _ => break,
        }
    }
}

/// Keep trying for a few seconds (a program just stopped holds its file).
fn patiently<T>(mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut r = f();
    for _ in 0..15 {
        if r.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
        r = f();
    }
    r
}

/// Remove the service and its files.
pub fn uninstall() -> Result<(), String> {
    let dir = home()?;
    if exists() {
        stop();
        run(&format!("delete {SERVICE_NAME}"))?;
    }
    if let Some(old) = old_home() {
        remove_files(&old)?;
    }
    remove_files(&dir)
}

/// Install (or update) the service from this program and the modules
/// beside it.
pub fn install() -> Result<(), String> {
    if !pawnio::intel() {
        return Err("only Intel CPUs are supported so far".into());
    }
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let module = me.with_file_name(MODULE);
    let lpc = me.with_file_name(LPC_MODULE);
    let board = pawnio::board_name().and_then(|b| vcore::board(&b));
    if !module.is_file() {
        return Err(format!("{} is missing: get {MODULE} from https://github.com/namazso/PawnIO.Modules/releases", module.display()));
    }
    if pawnio::library().is_none() {
        println!("Note: PawnIO is not installed (https://pawnio.eu); the service has no readings until it is.");
    }
    match (board.is_some(), lpc.is_file()) {
        (true, false) => println!("Note: no {LPC_MODULE} beside this program, so no CPU voltage."),
        (false, _) => println!("Note: this motherboard is not known well enough, so no CPU voltage."),
        (true, true) => {}
    }
    let dir = home()?;
    let exe = dir.join(EXE);
    if exists() {
        stop();
    }
    let done = (|| {
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if me != exe {
            patiently(|| std::fs::copy(&me, &exe)).map_err(|e| format!("{}: {e}", exe.display()))?;
        }
        if module != dir.join(MODULE) {
            std::fs::copy(&module, dir.join(MODULE)).map_err(|e| format!("{MODULE}: {e}"))?;
        }
        // (only where it is of use)
        if board.is_some() && lpc.is_file() && lpc != dir.join(LPC_MODULE) {
            std::fs::copy(&lpc, dir.join(LPC_MODULE)).map_err(|e| format!("{LPC_MODULE}: {e}"))?;
        }
        let config = format!("{SERVICE_NAME} binPath= \"\\\"{}\\\" service\" start= demand obj= LocalSystem", exe.display());
        run(&format!("{} {config} DisplayName= \"platomon sensors\"", if exists() { "config" } else { "create" }))?;
        run(&format!("description {SERVICE_NAME} \"Reads the CPU's temperature and voltage through PawnIO, and disk temperatures only administrators can read, for platomon. Started when platomon asks, stops by itself.\""))?;
        run(&format!("privs {SERVICE_NAME} {PRIVILEGES}"))?;
        run(&format!("sidtype {SERVICE_NAME} unrestricted"))?;
        run(&format!("sdset {SERVICE_NAME} {PERMISSIONS}"))
    })();
    if let Err(e) = done {
        // no half-installed service
        let undone = uninstall();
        return Err(format!("{e}{}", undone.err().map_or(String::new(), |u| format!("\n(and undoing it: {u})"))));
    }
    // an earlier version's copy, unless that is this program
    if let Some(old) = old_home().filter(|o| *o != dir && me.parent() != Some(o.as_path())) {
        let _ = remove_files(&old);
    }
    Ok(())
}

/// What is installed and what it reads (needs no rights).
pub fn status() -> Result<(), String> {
    let dir = home()?;
    println!("files:   {} ({})", dir.display(), if dir.join(EXE).is_file() { "installed" } else { "not installed" });
    println!("PawnIO:  {}", pawnio::library().map_or("not installed".into(), |p| p.display().to_string()));
    if !exists() {
        println!("service: not installed");
        return Ok(());
    }
    let started = platomon_proto::pipe::start_service(SERVICE_NAME);
    println!("service: installed; start: {}", started.map_or_else(|e| e.to_string(), |_| "ok".into()));
    let limit = Duration::from_secs(2);
    let client = patiently(|| Client::connect_system(SERVICE_NAME, limit));
    let mut c = client.map_err(|e| format!("can't reach it: {e}"))?;
    println!("answers: {}", c.daemon);
    let s = c.sample().map_err(|e| e.to_string())?;
    for r in &s.readings {
        println!("  {} {} {:.3}", r.device, r.metric.id(), r.value);
    }
    for x in c.catalog().map_err(|e| e.to_string())?.sources {
        println!("  {}: {}", x.name, if x.working { "working".into() } else { x.note });
    }
    Ok(())
}
