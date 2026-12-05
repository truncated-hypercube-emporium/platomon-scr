//! Running as a Windows service.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::{Duration, SystemTime};

use platomon_proto::SERVICE_NAME;
use platomon_proto::pipe::{Access, Listener, serve};

use crate::pawnio::{self, IsaBus, LPC_MODULE, MODULE, PawnIo};
use crate::disks::DiskTemps;
use crate::sensors::{Msrs, Sensors};
use crate::vcore::{self, Trouble, Vcore};
use crate::wide;

/// It stops after this long without a question.
pub const IDLE: Duration = Duration::from_secs(60);

#[repr(C)]
struct Status {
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

type Handler = unsafe extern "system" fn(u32);

#[link(name = "advapi32")]
unsafe extern "system" {
    fn StartServiceCtrlDispatcherW(table: *const TableEntry) -> i32;
    fn RegisterServiceCtrlHandlerW(name: *const u16, handler: Handler) -> isize;
    fn SetServiceStatus(h: isize, s: *const Status) -> i32;
}

const OWN_PROCESS: u32 = 0x10;
const STOPPED: u32 = 1;
const START_PENDING: u32 = 2;
const RUNNING: u32 = 4;
const ACCEPT_STOP_AND_SHUTDOWN: u32 = 1 | 4;
const CONTROL_STOP: u32 = 1;
const CONTROL_SHUTDOWN: u32 = 5;
const ERROR_SERVICE_SPECIFIC: u32 = 1066;

static HANDLE: AtomicIsize = AtomicIsize::new(0);

fn set(state: u32, failed: bool) {
    let s = Status {
        kind: OWN_PROCESS,
        state,
        accepted: if state == RUNNING { ACCEPT_STOP_AND_SHUTDOWN } else { 0 },
        exit: if failed { ERROR_SERVICE_SPECIFIC } else { 0 },
        specific: u32::from(failed),
        checkpoint: 0,
        hint: 5000,
    };
    // SAFETY: the handle registered in `service_main`; a valid status.
    unsafe { SetServiceStatus(HANDLE.load(Ordering::Relaxed), &s) };
}

/// Done: tell Windows, and go (the driver's handle closes with the process).
fn stop(failed: bool) -> ! {
    set(STOPPED, failed);
    std::process::exit(i32::from(failed));
}

unsafe extern "system" fn on_control(what: u32) {
    if what == CONTROL_STOP || what == CONTROL_SHUTDOWN {
        stop(false);
    }
}

unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    // SAFETY: called by the dispatcher; a NUL-terminated name.
    HANDLE.store(unsafe { RegisterServiceCtrlHandlerW(wide(SERVICE_NAME).as_ptr(), on_control) }, Ordering::Relaxed);
    set(START_PENDING, false);
    // (the pipe first: if someone else has the name, that is all)
    let Ok(listener) = Listener::bind_for(SERVICE_NAME, Access::Service) else { stop(true) };
    let dir: PathBuf = std::env::current_exe().ok().and_then(|e| e.parent().map(Into::into)).unwrap_or_default();
    let instance = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
    let msr = dir.join(MODULE);
    let msrs = move || match pawnio::intel() {
        true => PawnIo::open(&msr).map(|p| Box::new(p) as Box<dyn Msrs>),
        false => Err("only Intel CPUs are supported so far".to_string()),
    };
    let lpc = dir.join(LPC_MODULE);
    let vcore = move || {
        let board = pawnio::board_name().and_then(|b| vcore::board(&b)).ok_or(Trouble::Wrong("this motherboard is not known well enough".into()))?;
        Vcore::open(Box::new(PawnIo::open(&lpc)?), Box::new(IsaBus::open()?), board)
    };
    let sensors = Arc::new(Sensors::new(Box::new(move || msrs().map_err(Trouble::Wrong)), Box::new(vcore), DiskTemps::new(), instance));
    set(RUNNING, false);
    let s = sensors.clone();
    std::thread::spawn(move || {
        while s.quiet() < IDLE {
            std::thread::sleep(Duration::from_secs(1));
        }
        stop(false)
    });
    let failed = serve(listener, sensors, Arc::new(AtomicBool::new(false))).is_err();
    stop(failed)
}

/// `service`: what Windows runs.
pub fn run() -> Result<(), String> {
    let name = wide(SERVICE_NAME);
    let table = [TableEntry { name: name.as_ptr(), main: Some(service_main) }, TableEntry { name: std::ptr::null(), main: None }];
    // SAFETY: a null-terminated table that outlives the call.
    match unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } {
        0 => Err("this is for Windows to run, as a service".into()),
        _ => Ok(()),
    }
}
