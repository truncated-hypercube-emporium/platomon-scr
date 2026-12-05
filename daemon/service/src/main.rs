//! platomon's sensor service: the CPU's temperature and (on motherboards
//! known well enough, see vcore.rs) its measured core voltage through the
//! PawnIO driver, which opens only for administrators and the system, and
//! the temperatures of disks only they can read (RAID members, disks behind
//! USB; see disks.rs). The
//! only part of platomon that runs with such rights; it takes no settings
//! and answers two readings over a local pipe ([`platomon_proto`]).
//!
//! ```text
//! platomon-service install            (as administrator)
//! platomon-service uninstall          (as administrator)
//! platomon-service status
//! ```
//!
//! Windows starts it when platomon's daemon asks, and it stops after
//! [`IDLE`](service::IDLE) without a question.

#[cfg(not(windows))]
fn main() {
    eprintln!("platomon-service is for Windows");
    std::process::exit(2);
}

#[cfg(windows)]
mod disks;
#[cfg(windows)]
mod pawnio;
#[cfg(windows)]
mod sensors;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod setup;
#[cfg(windows)]
mod vcore;

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (done, hold) = match (args.first().map(String::as_str), args.get(1)) {
        (Some("service"), None) => (service::run(), false),
        (Some("install"), None) => (setup::install().map(|_| println!("Installed.")), true),
        (Some("uninstall"), None) => (setup::uninstall().map(|_| println!("Removed.")), true),
        (Some("status"), None) => (setup::status(), false),
        _ => (Err("install | uninstall | status".into()), false),
    };
    if let Err(e) = done {
        eprintln!("platomon-service: {e}");
        if hold {
            // (an administrator's window closes with the program)
            eprintln!("Press Enter to close.");
            let _ = std::io::stdin().read_line(&mut String::new());
        }
        std::process::exit(1);
    }
}
