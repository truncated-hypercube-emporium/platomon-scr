//! platomon's installer: one program that carries everything and puts each
//! piece where it belongs.
//!
//! - `platomon.scr`, `platomon-config.exe` → System32 (where Screen Saver
//!   Settings finds the screensaver)
//! - `platomon.exe` (the terminal monitor) and the uninstaller →
//!   `Program Files\platomon`, listed in Settings › Apps
//! - `platomond.exe`, the metrics daemon → `Program Files\platomon\sensors`
//! - optional, the sensor subsystem: the sensor service (`platomon-service.exe`,
//!   `IntelMSR.bin`, `LpcIO.bin`) → `Program Files\platomon\sensors` too,
//!   registered by its own `install`, and PawnIO, the driver it reads the CPU
//!   through: its own setup, downloaded from its release (pinned, checked
//!   against its SHA-256) and run if it is missing. Intel CPUs only (so far)
//!
//! `platomon-setup` installs (or updates, moving what earlier versions put in
//! System32 and `Program Files\platomon-service`), `platomon-setup uninstall`
//! removes (PawnIO and the settings in `%APPDATA%\platomon` stay), `--list`
//! shows what it carries and what is installed. `--yes` takes every default
//! without asking; `--no-sensors` leaves out the sensor subsystem. It asks
//! Windows for administrator rights when it needs them.

#![windows_subsystem = "windows"]

mod gui;

use std::ffi::c_void;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use platomon_proto::SERVICE_NAME;
use platomon_proto::place;

pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Settings › Apps' entry.
pub(crate) const APP_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\platomon";
const PAWNIO_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO";
/// PawnIO's setup, as released (https://github.com/namazso/PawnIO.Setup).
const PAWNIO_URL: &str = "https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe";
const PAWNIO_SHA256: &str = "1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032";
const SERVICE_EXE: &str = "platomon-service.exe";
const DAEMON_EXE: &str = "platomond.exe";
const UNINSTALLER: &str = "uninstall.exe";
/// Where earlier versions put the sensor service, in Program Files.
const OLD_SERVICE_DIR: &str = "platomon-service";
/// What the sensor subsystem adds, for people choosing it.
pub(crate) const SENSORS_ABOUT: &str = "Adds the readings Windows doesn't give programs on its own: the CPU's temperature, its core voltage (on motherboards platomon knows), and the temperatures of disks only administrators may ask. It installs PawnIO, a signed driver the CPU readings go through (its own setup, downloaded from its GitHub release and checked before it runs), and the \"platomon sensors\" service, which starts when platomon asks and stops by itself. Without it platomon still shows load, memory, disk and network activity and the rest Windows reports to any program.";
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Dest {
    /// System32.
    System,
    /// Program Files\platomon.
    Programs,
    /// Program Files\platomon\sensors: the metrics daemon.
    Sensors,
    /// Program Files\platomon\sensors too: the optional sensor service.
    Service,
}

struct Item {
    name: &'static str,
    dest: Dest,
    bytes: &'static [u8],
}

macro_rules! payload {
    ($($name:literal => $dest:ident),* $(,)?) => {
        /// The files it carries (build.rs: FILES), none if built without them.
        #[cfg(payload)]
        const PAYLOAD: &[Item] = &[$(Item { name: $name, dest: Dest::$dest, bytes: include_bytes!(concat!(env!("PLATOMON_DIST"), "/", $name)) }),*];
        #[cfg(not(payload))]
        const PAYLOAD: &[Item] = &[];
        /// Their names and places, built with them or not.
        const NAMES: &[(&str, Dest)] = &[$(($name, Dest::$dest)),*];
    };
}

payload! {
    "platomon.scr" => System,
    "platomon-config.exe" => System,
    "platomond.exe" => Sensors,
    "platomon.exe" => Programs,
    "platomon-service.exe" => Service,
    "IntelMSR.bin" => Service,
    "LpcIO.bin" => Service,
}

// ------------------------------------------------------------------ Windows

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemDirectoryW(buf: *mut u16, len: u32) -> u32;
    fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    fn LoadLibraryW(name: *const u16) -> isize;
    fn GetProcAddress(module: isize, name: *const u8) -> *const c_void;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn CloseHandle(h: isize) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: isize, access: u32, token: *mut isize) -> i32;
    fn GetTokenInformation(token: isize, class: u32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
    fn RegGetValueW(key: isize, sub: *const u16, value: *const u16, flags: u32, ty: *mut u32, data: *mut c_void, len: *mut u32) -> i32;
}

const HKLM: isize = 0x8000_0002u32 as i32 as isize;
const RRF_RT_REG_SZ: u32 = 0x2;
const MOVEFILE_DELAY_UNTIL_REBOOT: u32 = 0x4;

pub(crate) fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

/// Running with administrator rights (elevated)?
pub(crate) fn admin() -> bool {
    const TOKEN_QUERY: u32 = 0x8;
    const TOKEN_ELEVATION: u32 = 20;
    let mut token = 0isize;
    let mut elevated = 0u32;
    let mut len = 0u32;
    // SAFETY: this process's own token, closed after; `elevated` holds the
    // TOKEN_ELEVATION it asks for.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let ok = GetTokenInformation(token, TOKEN_ELEVATION, &mut elevated as *mut u32 as *mut c_void, 4, &mut len);
        CloseHandle(token);
        ok != 0 && elevated != 0
    }
}

/// A text value of HKEY_LOCAL_MACHINE.
pub(crate) fn machine_value(sub: &str, value: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = size_of_val(&buf) as u32;
    // SAFETY: NUL-terminated names; `buf` holds `len` bytes.
    let r = unsafe {
        RegGetValueW(HKLM, wide(sub).as_ptr(), wide(value).as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut c_void, &mut len)
    };
    let text = String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1).min(buf.len())]);
    (r == 0 && !text.trim().is_empty()).then(|| text.trim().to_string())
}

/// The system's own folder (System32), never one the environment names.
pub(crate) fn system_dir() -> PathBuf {
    let mut buf = [0u16; 300];
    // SAFETY: `buf` holds `len` units.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return PathBuf::from(r"C:\Windows\System32");
    }
    PathBuf::from(String::from_utf16_lossy(&buf[..n]))
}

fn program_files() -> Result<PathBuf, String> {
    place::program_files().ok_or_else(|| "can't find Program Files".into())
}

pub(crate) fn dest_dir(d: Dest) -> Result<PathBuf, String> {
    Ok(match d {
        Dest::System => system_dir(),
        Dest::Programs => program_files()?.join(place::FOLDER),
        Dest::Sensors | Dest::Service => program_files()?.join(place::FOLDER).join(place::SENSORS),
    })
}

/// What earlier versions installed where this one doesn't put it: the
/// daemon in System32 and, with `service`, the service in its own folder.
fn old_places(service: bool) -> Vec<PathBuf> {
    let mut old = vec![system_dir().join(DAEMON_EXE)];
    if let Ok(pf) = program_files().map(|p| p.join(OLD_SERVICE_DIR))
        && service
    {
        old.extend(NAMES.iter().filter(|(_, d)| *d == Dest::Service).map(|(n, _)| pf.join(n)));
        old.push(pf);
    }
    old
}

/// Remove what [`old_places`] lists (files, then their folder if empty).
fn remove_old(service: bool) -> Result<String, String> {
    let mut gone = 0;
    for p in old_places(service) {
        if p.is_dir() {
            if std::fs::remove_dir(&p).is_ok() {
                gone += 1;
            }
        } else if p.is_file() {
            remove(&p)?;
            gone += 1;
        }
    }
    Ok(if gone == 0 { "none there".into() } else { String::new() })
}

/// The installed sensor service's program: where this version puts it, else
/// where an earlier one did.
pub(crate) fn installed_service() -> Option<PathBuf> {
    let new = dest_dir(Dest::Service).ok().map(|d| d.join(SERVICE_EXE));
    let old = program_files().ok().map(|p| p.join(OLD_SERVICE_DIR).join(SERVICE_EXE));
    new.into_iter().chain(old).find(|p| p.is_file())
}

/// Run the service's own `install` or `uninstall`.
fn service_command(exe: &Path, what: &str) -> Result<String, String> {
    let dir = exe.parent().unwrap_or(Path::new("."));
    let out = Command::new(exe).arg(what).current_dir(dir).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| e.to_string())?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).trim().to_string();
    if out.status.success() { Ok(text.replace('\n', "\n    ")) } else { Err(text) }
}

/// A program in System32, run without a window; its output.
fn sys(exe: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(system_dir().join(exe)).args(args).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| format!("{exe}: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() {
        Ok(text)
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(format!("{exe}: {}", if err.is_empty() { text } else { err }))
    }
}

/// Delete `p` when Windows next starts.
fn delete_at_restart(p: &Path) -> bool {
    // SAFETY: a NUL-terminated path; no new name (delete).
    unsafe { MoveFileExW(wide(p).as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) != 0 }
}

/// Is this an Intel CPU (what the sensor service reads so far)?
pub(crate) fn intel() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let r = std::arch::x86_64::__cpuid(0);
        [r.ebx, r.edx, r.ecx].iter().flat_map(|x| x.to_le_bytes()).eq(*b"GenuineIntel")
    }
    #[cfg(not(target_arch = "x86_64"))]
    false
}

/// PawnIO's library, where its setup says it put it.
pub(crate) fn pawnio() -> Option<PathBuf> {
    let dir = machine_value(PAWNIO_KEY, "InstallLocation")?;
    Some(Path::new(&dir).join("PawnIOLib.dll")).filter(|p| p.is_absolute() && p.is_file())
}

fn service_exists() -> bool {
    sys("sc.exe", &["query", SERVICE_NAME]).is_ok()
}

/// Stop the sensor service and wait until it has.
fn stop_service() {
    let _ = sys("sc.exe", &["stop", SERVICE_NAME]);
    for _ in 0..50 {
        match sys("sc.exe", &["query", SERVICE_NAME]) {
            Ok(t) if !t.contains("STOPPED") => std::thread::sleep(Duration::from_millis(100)),
            _ => break,
        }
    }
}

// ------------------------------------------------------------------ files

/// Write `bytes` to `path`. One in use (a running program) can't be
/// overwritten but can be renamed: it is moved aside and deleted when
/// Windows next starts.
fn put(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let show = |e: std::io::Error| format!("{}: {e}", path.display());
    if std::fs::read(path).is_ok_and(|b| b == bytes) {
        return Ok(());
    }
    let new = path.with_file_name(format!("{}.new", file_name(path)));
    std::fs::write(&new, bytes).map_err(show)?;
    if std::fs::rename(&new, path).is_ok() {
        return Ok(());
    }
    let old = aside(path);
    let moved = std::fs::rename(path, &old).and_then(|_| std::fs::rename(&new, path));
    if let Err(e) = moved {
        let _ = std::fs::remove_file(&new);
        return Err(show(e));
    }
    if std::fs::remove_file(&old).is_err() {
        delete_at_restart(&old);
    }
    Ok(())
}

/// Remove `path`; one in use is moved aside and deleted when Windows next
/// starts. Whether it is gone (or going).
fn remove(path: &Path) -> Result<(), String> {
    if !path.exists() || std::fs::remove_file(path).is_ok() {
        return Ok(());
    }
    let old = aside(path);
    std::fs::rename(path, &old).map_err(|e| format!("{}: {e}", path.display()))?;
    if std::fs::remove_file(&old).is_err() && !delete_at_restart(&old) {
        return Err(format!("{}: in use", path.display()));
    }
    Ok(())
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A free name to move `path` aside to.
fn aside(path: &Path) -> PathBuf {
    (1..)
        .map(|k| path.with_file_name(format!("{}.old{k}", file_name(path))))
        .find(|p| !p.exists())
        .unwrap_or_else(|| path.with_extension("old"))
}

// ------------------------------------------------------------------ talking

/// Where the steps are told, and what was chosen.
pub(crate) struct Ui {
    /// The setup window the log goes to; none, the console.
    pub(crate) window: Option<isize>,
    /// Install the sensor subsystem (PawnIO and the sensor service).
    pub(crate) sensors: bool,
    /// Add Windows Defender exclusions.
    pub(crate) defender: bool,
    pub(crate) failed: Vec<String>,
}

impl Ui {
    /// Some text, as it is.
    fn write(&self, text: &str) {
        match self.window {
            Some(h) => gui::log(h, text),
            None => {
                print!("{text}");
                let _ = std::io::stdout().flush();
            }
        }
    }

    /// A line.
    pub(crate) fn say(&self, text: &str) {
        self.write(&format!("{text}\n"));
    }

    /// One step: its name, then how it went.
    pub(crate) fn step(&mut self, what: &str, f: impl FnOnce() -> Result<String, String>) -> bool {
        self.write(&format!("  {what}... "));
        let ok = match f() {
            Ok(note) => {
                self.say(if note.is_empty() { "done" } else { &note });
                true
            }
            Err(e) => {
                self.say(&format!("FAILED\n    {}", e.replace('\n', "\n    ")));
                self.failed.push(what.to_string());
                false
            }
        };
        if let Some(h) = self.window {
            gui::stepped(h);
        }
        ok
    }
}

/// How many steps [`install`] takes (for the progress bar; about).
pub(crate) fn install_steps(sensors: bool, defender: bool) -> u32 {
    let files = NAMES.iter().filter(|(_, d)| !matches!(d, Dest::Service)).count() as u32;
    // + the two folders, the uninstaller, Settings > Apps, earlier versions
    files + 5 + if sensors && intel() { 2 + u32::from(pawnio().is_none()) } else { 0 } + u32::from(defender)
}

/// How many steps [`uninstall`] takes.
pub(crate) fn uninstall_steps() -> u32 {
    7
}
// ------------------------------------------------------------------ install

pub(crate) fn install(ui: &mut Ui) {
    ui.say(&format!("platomon {VERSION} setup\n"));
    if PAYLOAD.is_empty() {
        ui.failed.push("this installer was built without platomon's files (build dist first)".into());
        return;
    }
    let sysdir = system_dir();
    let excluded = exclusions();

    // the screensaver's preview and the metrics daemon hold their files;
    // both are safe to stop (the daemon starts again when needed)
    let _ = sys("taskkill.exe", &["/F", "/IM", "platomon.scr"]);
    let _ = sys("taskkill.exe", &["/F", "/IM", DAEMON_EXE]);

    ui.say(&format!("The screensaver and its settings ({}):", sysdir.display()));
    for item in PAYLOAD.iter().filter(|i| i.dest == Dest::System) {
        ui.step(item.name, || put(&sysdir.join(item.name), item.bytes).map(|_| String::new()));
    }

    ui.say("\nThe terminal monitor and the uninstaller:");
    let programs = dest_dir(Dest::Programs);
    match &programs {
        Ok(dir) => {
            ui.step(&format!("{}", dir.display()), || std::fs::create_dir_all(dir).map(|_| String::new()).map_err(|e| e.to_string()));
            for item in PAYLOAD.iter().filter(|i| i.dest == Dest::Programs) {
                ui.step(item.name, || put(&dir.join(item.name), item.bytes).map(|_| String::new()));
            }
            ui.step(UNINSTALLER, || {
                let me = std::env::current_exe().map_err(|e| e.to_string())?;
                let bytes = std::fs::read(&me).map_err(|e| format!("{}: {e}", me.display()))?;
                put(&dir.join(UNINSTALLER), &bytes).map(|_| String::new())
            });
            ui.step("listing it in Settings > Apps", || register(dir));
        }
        Err(e) => ui.failed.push(e.clone()),
    }

    let sensors = dest_dir(Dest::Sensors);
    ui.say("\nThe metrics daemon:");
    match &sensors {
        Ok(dir) => {
            ui.step(&format!("{}", dir.display()), || std::fs::create_dir_all(dir).map(|_| String::new()).map_err(|e| e.to_string()));
            for item in PAYLOAD.iter().filter(|i| i.dest == Dest::Sensors) {
                ui.step(item.name, || put(&dir.join(item.name), item.bytes).map(|_| String::new()));
            }
        }
        Err(e) => ui.failed.push(e.clone()),
    }

    ui.say("\nThe sensor subsystem (PawnIO and the sensor service):");
    let had = installed_service();
    if !intel() {
        ui.say("  not installed: the sensor service reads Intel CPUs only so far");
    } else if !ui.sensors {
        match &had {
            Some(exe) => ui.say(&format!("  not chosen; the sensor service already at {} stays (uninstalling platomon removes it)", exe.display())),
            None => ui.say("  not chosen (run setup again to add it)"),
        }
    } else if let Ok(dir) = &sensors {
        if pawnio().is_none() {
            ui.step("PawnIO (downloading its setup, which opens)", get_pawnio);
        } else {
            ui.say("  PawnIO: installed");
        }
        if pawnio().is_none() {
            ui.say("  (without PawnIO the service gives no CPU readings until it is installed)");
        }
        ui.step("the sensor service's files", || {
            if service_exists() {
                stop_service();
            }
            for item in PAYLOAD.iter().filter(|i| i.dest == Dest::Service) {
                put(&dir.join(item.name), item.bytes)?;
            }
            Ok(String::new())
        });
        ui.step("registering the service", || service_command(&dir.join(SERVICE_EXE), "install"));
    }

    // an earlier version's daemon in System32 goes, and its service's folder
    // unless that is the service still registered
    let service_moved = installed_service().is_none_or(|exe| sensors.as_ref().is_ok_and(|d| exe.starts_with(d)));
    ui.say("");
    ui.step("removing what earlier versions put elsewhere", || remove_old(service_moved));

    if ui.defender {
        // (and none left for where earlier versions put them)
        let _ = defender("Remove-MpPreference", &[system_dir().join(DAEMON_EXE)]);
        ui.step("Windows Defender exclusions", || defender("Add-MpPreference", &excluded));
    }

    if ui.failed.is_empty() {
        ui.say("\nInstalled. Pick \"platomon\" in Settings > Personalization > Lock screen > Screen saver.");
    }
}

/// Open Screen Saver Settings.
pub(crate) fn open_screensaver_settings() {
    let _ = Command::new(system_dir().join("control.exe")).arg("desk.cpl,,@screensaver").spawn();
}
/// The files Windows Defender is asked to leave alone: the screensaver's and
/// the metrics daemon (which it starts).
fn exclusions() -> Vec<PathBuf> {
    NAMES
        .iter()
        .filter(|(_, d)| matches!(d, Dest::System | Dest::Sensors))
        .filter_map(|(n, d)| dest_dir(*d).ok().map(|p| p.join(n)))
        .collect()
}

/// Settings › Apps' entry for platomon, its uninstaller in `dir`.
fn register(dir: &Path) -> Result<String, String> {
    let size: usize = PAYLOAD.iter().map(|i| i.bytes.len()).sum::<usize>() / 1024;
    let uninstall = format!("\"{}\" uninstall", dir.join(UNINSTALLER).display());
    let key = format!(r"HKLM\{APP_KEY}");
    let values: [(&str, &str, String); 9] = [
        ("DisplayName", "REG_SZ", "platomon".into()),
        ("DisplayVersion", "REG_SZ", VERSION.into()),
        ("Publisher", "REG_SZ", "truncated-hypercube-emporium".into()),
        ("InstallLocation", "REG_SZ", dir.display().to_string()),
        ("DisplayIcon", "REG_SZ", dir.join("platomon.exe").display().to_string()),
        ("UninstallString", "REG_SZ", uninstall),
        ("NoModify", "REG_DWORD", "1".into()),
        ("NoRepair", "REG_DWORD", "1".into()),
        ("EstimatedSize", "REG_DWORD", size.to_string()),
    ];
    for (name, ty, data) in values {
        sys("reg.exe", &["add", &key, "/v", name, "/t", ty, "/d", &data, "/f"])?;
    }
    Ok(String::new())
}

/// Windows Defender exclusions for `files`: `verb` Add-MpPreference or
/// Remove-MpPreference.
fn defender(verb: &str, files: &[PathBuf]) -> Result<String, String> {
    let list = files.iter().map(|f| format!("'{}'", f.display().to_string().replace('\'', "''"))).collect::<Vec<_>>().join(",");
    let ps = system_dir().join(r"WindowsPowerShell\v1.0\powershell.exe");
    let out = Command::new(ps)
        .args(["-NoProfile", "-NonInteractive", "-Command", &format!("{verb} -ExclusionPath {list} -ErrorAction Stop")])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("powershell: {e}"))?;
    if out.status.success() { Ok(String::new()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

/// Download PawnIO's setup, check it is the one released, and run it.
fn get_pawnio() -> Result<String, String> {
    let dir = std::env::temp_dir().join(format!("platomon-setup-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("PawnIO_setup.exe");
    let done = (|| {
        let f = file.display().to_string();
        sys("curl.exe", &["-fsSL", "--proto", "=https", "--retry", "2", "-o", &f, PAWNIO_URL])?;
        let sum = sha256_of(&sys("certutil.exe", &["-hashfile", &f, "SHA256"])?).ok_or("can't check what was downloaded")?;
        if sum != PAWNIO_SHA256 {
            return Err(format!("the download is not PawnIO's released setup (SHA-256 {sum}): not run"));
        }
        let status = Command::new(&file).status().map_err(|e| e.to_string())?;
        match pawnio() {
            Some(_) => Ok("installed".to_string()),
            None => Err(format!("PawnIO's setup ended ({status}) without installing it")),
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    done
}

/// The SHA-256 in what `certutil -hashfile ... SHA256` prints.
fn sha256_of(certutil: &str) -> Option<String> {
    certutil.lines().map(|l| l.replace(' ', "").to_ascii_lowercase()).find(|l| l.len() == 64 && l.bytes().all(|b| b.is_ascii_hexdigit()))
}

// ------------------------------------------------------------------ uninstall

pub(crate) fn uninstall(ui: &mut Ui) {
    ui.say(&format!("platomon {VERSION}: removing it\n"));
    let sysdir = system_dir();
    let screensaver: Vec<PathBuf> = NAMES.iter().filter(|(_, d)| *d == Dest::System).map(|(n, _)| sysdir.join(n)).collect();
    let _ = sys("taskkill.exe", &["/F", "/IM", "platomon.scr"]);
    let _ = sys("taskkill.exe", &["/F", "/IM", DAEMON_EXE]);

    if let Some(exe) = installed_service() {
        ui.step("the sensor service", || service_command(&exe, "uninstall"));
    } else if service_exists() {
        ui.step("the sensor service", || {
            stop_service();
            sys("sc.exe", &["delete", SERVICE_NAME])
        });
    }
    // (only those it added; none there is no failure)
    let mut excluded = exclusions();
    excluded.push(sysdir.join(DAEMON_EXE));
    let _ = defender("Remove-MpPreference", &excluded);
    for f in &screensaver {
        ui.step(&f.display().to_string(), || remove(f).map(|_| String::new()));
    }
    ui.step("what earlier versions put elsewhere", || remove_old(true));
    if let Ok(dir) = dest_dir(Dest::Sensors) {
        ui.step(&dir.display().to_string(), || {
            for (n, _) in NAMES.iter().filter(|(_, d)| matches!(d, Dest::Sensors | Dest::Service)) {
                remove(&dir.join(n))?;
            }
            if dir.exists() && std::fs::remove_dir(&dir).is_err() {
                delete_at_restart(&dir);
            }
            Ok(String::new())
        });
    }
    if let Ok(dir) = dest_dir(Dest::Programs) {
        ui.step(&dir.display().to_string(), || {
            for (n, _) in NAMES.iter().filter(|(_, d)| *d == Dest::Programs) {
                remove(&dir.join(n))?;
            }
            // (this program, if it is the uninstaller there, and the folder
            // go when Windows next starts)
            remove(&dir.join(UNINSTALLER))?;
            if std::fs::remove_dir(&dir).is_err() {
                delete_at_restart(&dir);
            }
            Ok(String::new())
        });
    }
    ui.step("its entry in Settings > Apps", || match machine_value(APP_KEY, "DisplayName") {
        Some(_) => sys("reg.exe", &["delete", &format!(r"HKLM\{APP_KEY}"), "/f"]).map(|_| String::new()),
        None => Ok(String::new()),
    });
    ui.say("\nPawnIO stays (remove it in Settings > Apps if nothing else uses it), as do your settings in %APPDATA%\\platomon.");
}

// ------------------------------------------------------------------ status

fn list() {
    println!("platomon {VERSION} setup{}", if PAYLOAD.is_empty() { " (built WITHOUT its files)" } else { "" });
    for (name, d) in NAMES {
        let dir = dest_dir(*d).map(|p| p.display().to_string()).unwrap_or_else(|e| e);
        let size = PAYLOAD.iter().find(|i| i.name == *name).map_or("-".into(), |i| format!("{:.1} MB", i.bytes.len() as f64 / 1e6));
        let path = dest_dir(*d).map(|p| p.join(name));
        let there = match &path {
            Ok(p) if p.is_file() => match PAYLOAD.iter().find(|i| i.name == *name) {
                Some(i) if std::fs::read(p).is_ok_and(|b| b == i.bytes) => "installed, this version",
                _ => "installed, another version",
            },
            _ => "not installed",
        };
        let optional = if *d == Dest::Service { ", sensor subsystem" } else { "" };
        println!("  {name:<22} {size:>8}  -> {dir}  ({there}{optional})");
    }
    if let Some(old) = old_places(true).into_iter().filter(|p| p.is_file()).map(|p| p.display().to_string()).reduce(|a, b| format!("{a}, {b}")) {
        println!("  from an earlier version: {old}");
    }
    println!("  PawnIO: {}", pawnio().map_or("not installed".into(), |p| p.display().to_string()));
    println!("  sensor service: {}{}", if service_exists() { "registered" } else { "not registered" }, if intel() { "" } else { " (Intel CPUs only)" });
    println!("  Settings > Apps entry: {}", machine_value(APP_KEY, "DisplayVersion").map_or("none".into(), |v| format!("platomon {v}")));
}

// ------------------------------------------------------------------ main

/// Run again as administrator with `args` (Windows asks); whether it started.
pub(crate) fn elevate(args: &[String]) -> bool {
    type ShellExecute = unsafe extern "system" fn(isize, *const u16, *const u16, *const u16, *const u16, i32) -> isize;
    let Ok(me) = std::env::current_exe() else { return false };
    let quote = |s: &str| if s.contains(' ') { format!("\"{s}\"") } else { s.to_string() };
    let params = args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ");
    // (shell32 from the system's folder, found at run time)
    // SAFETY: a NUL-terminated path and name; ShellExecuteW has that
    // signature; NUL-terminated strings that outlive the call.
    unsafe {
        let lib = LoadLibraryW(wide(system_dir().join("shell32.dll")).as_ptr());
        let f = if lib == 0 { std::ptr::null() } else { GetProcAddress(lib, c"ShellExecuteW".as_ptr().cast()) };
        if f.is_null() {
            return false;
        }
        let run: ShellExecute = std::mem::transmute(f);
        run(0, wide("runas").as_ptr(), wide(&me).as_ptr(), wide(&params).as_ptr(), std::ptr::null(), 1) > 32
    }
}

/// The help, for `--help`.
const HELP: &str = "\
platomon-setup [install | uninstall] [--yes] [--no-sensors] [--no-defender] [--list]
  (none)         the setup window
  uninstall      the window that removes platomon (PawnIO and your settings stay)
  --yes          install (or uninstall) without the window, taking every default
  --no-sensors   leave out the sensor subsystem (PawnIO and the sensor service)
  --no-defender  add no Windows Defender exclusions
  --list         what it carries, and what is installed";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    let yes = has("--yes") || has("/S");
    let words: Vec<&str> = args.iter().map(String::as_str).filter(|a| !a.starts_with('-') && *a != "/S").collect();
    let uninstalling = match words.as_slice() {
        [] | ["install"] => false,
        ["uninstall"] => true,
        _ => {
            gui::console();
            println!("{HELP}");
            std::process::exit(2);
        }
    };
    if has("--list") {
        gui::console();
        list();
        return;
    }
    if has("--help") || has("-h") || has("/?") {
        gui::console();
        println!("{HELP}");
        return;
    }
    let (sensors, defender) = (!has("--no-sensors"), !has("--no-defender"));
    if !yes {
        let mode = if uninstalling { gui::Mode::Uninstall } else { gui::Mode::Install };
        // (`--run`: started again as administrator, to do what was chosen)
        std::process::exit(gui::run(mode, has("--run"), sensors, defender));
    }
    gui::console();
    if !admin() {
        println!("platomon-setup needs administrator rights: Windows asks for them now.");
        if !elevate(&args) {
            println!("Not started as administrator: nothing was changed.");
            std::process::exit(1);
        }
        return;
    }
    let mut ui = Ui { window: None, sensors, defender, failed: Vec::new() };
    if uninstalling { uninstall(&mut ui) } else { install(&mut ui) }
    if !ui.failed.is_empty() {
        println!("\nFinished with problems: {}", ui.failed.join("; "));
    }
    std::process::exit(if ui.failed.is_empty() { 0 } else { 1 });
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carries_every_file_or_none() {
        assert_eq!(NAMES.len(), 7);
        assert!(PAYLOAD.is_empty() || PAYLOAD.len() == NAMES.len());
        for (item, (name, d)) in PAYLOAD.iter().zip(NAMES) {
            assert_eq!((item.name, item.dest), (*name, *d));
            assert!(!item.bytes.is_empty(), "{name}");
        }
        // (the programs are programs)
        for item in PAYLOAD.iter().filter(|i| i.name.ends_with(".exe") || i.name.ends_with(".scr")) {
            assert_eq!(&item.bytes[..2], b"MZ", "{}", item.name);
        }
    }

    #[test]
    fn reads_certutils_sum() {
        let out = "SHA256 hash of C:\\x\\PawnIO_setup.exe:\r\n1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032\r\nCertUtil: -hashfile command completed successfully.";
        assert_eq!(sha256_of(out).as_deref(), Some(PAWNIO_SHA256));
        // (older ones space the bytes)
        let spaced = "SHA256 hash of x:\n1f 51 9a 22 e4 71 87 f7 0a 13 79 a4 8c a6 04 98 1c 4f cf 69 4f 4e 65 b7 34 aa a7 4a 9f ba 30 32\nok";
        assert_eq!(sha256_of(spaced).as_deref(), Some(PAWNIO_SHA256));
        assert_eq!(sha256_of("CertUtil: error"), None);
    }

    #[test]
    fn files_go_where_they_belong() {
        assert_eq!(dest_dir(Dest::System).unwrap(), system_dir());
        assert!(system_dir().join("sc.exe").is_file());
        let pf = program_files().unwrap();
        let home = pf.join("platomon");
        assert_eq!(dest_dir(Dest::Programs).unwrap(), home);
        // the daemon and the service share platomon's sensors folder
        assert_eq!(dest_dir(Dest::Sensors).unwrap(), home.join("sensors"));
        assert_eq!(dest_dir(Dest::Service).unwrap(), home.join("sensors"));
        assert_eq!(NAMES.iter().find(|(n, _)| *n == DAEMON_EXE).map(|x| x.1), Some(Dest::Sensors));
        assert_eq!(NAMES.iter().filter(|(_, d)| *d == Dest::Service).count(), 3);
        // what scans skip: the screensaver's two files and the daemon, where
        // they are installed
        let ex = exclusions();
        assert_eq!(ex.len(), 3);
        assert!(ex.contains(&home.join("sensors").join(DAEMON_EXE)) && ex.contains(&system_dir().join("platomon.scr")));
        // what earlier versions left: the daemon in System32, and the
        // service's folder only when asked
        assert_eq!(old_places(false), [system_dir().join(DAEMON_EXE)]);
        let old = old_places(true);
        assert_eq!(old.len(), 5);
        assert_eq!(old.last().unwrap(), &pf.join("platomon-service"));
    }

    #[test]
    fn describes_the_sensor_subsystem() {
        for what in ["PawnIO", "temperature", "voltage", "service", "Without it"] {
            assert!(SENSORS_ABOUT.contains(what), "{what}");
        }
        // (one paragraph: the window wraps it)
        assert!(!SENSORS_ABOUT.contains('\n'));
    }

    #[test]
    fn put_replaces_and_moves_aside_files_in_use() {
        let dir = std::env::temp_dir().join(format!("platomon-setup-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.bin");
        put(&f, b"one").unwrap();
        put(&f, b"two").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two");
        remove(&f).unwrap();
        assert!(!f.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
