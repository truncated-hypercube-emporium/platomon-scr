//! Windows: a named pipe on this machine only, for this user or (the sensor
//! service's) for whoever is logged in. Whoever connects checks who owns it.

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::client::Link;
use crate::{MAX_ANSWER, MAX_REQUEST, Provider, answer, read_message, valid_name, write_message};

/// Room for the largest answer: a client that doesn't read what it asked for
/// is let go, never waited for.
const OUT_BUFFER: u32 = MAX_ANSWER as u32 + 4096;
const IN_BUFFER: u32 = 16 * 1024;
/// Most connections at once.
pub const MAX_CLIENTS: u32 = 8;
/// A client that asks nothing for this long is let go.
const IDLE: Duration = Duration::from_secs(60);

const PIPE_ACCESS_DUPLEX: u32 = 0x3;
const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x8;
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
const ERROR_BROKEN_PIPE: i32 = 109;
const ERROR_PIPE_BUSY: i32 = 231;
const ERROR_PIPE_CONNECTED: i32 = 535;
const TOKEN_QUERY: u32 = 0x8;
const TOKEN_USER: u32 = 1;
const PIPE_NOWAIT: u32 = 0x1;
const SE_KERNEL_OBJECT: u32 = 6;
const OWNER_SECURITY_INFORMATION: u32 = 1;
/// The system's own SID.
const SYSTEM: &str = "S-1-5-18";
/// What a client needs: read and write data, read attributes and the owner,
/// wait. (Not "append", which on a pipe means making more instances of it.)
const CLIENT_ACCESS: u32 = 0x0012_0083;

/// Who may connect to a listener, and who owns it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// This user (and the system) only.
    User,
    /// A service's: whoever is logged in at this machine may ask; only the
    /// system may serve.
    Service,
}

/// Who must own the pipe a client connects to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Me,
    System,
}

#[repr(C)]
struct SecurityAttributes {
    len: u32,
    descriptor: *mut c_void,
    inherit: i32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateNamedPipeW(name: *const u16, open: u32, mode: u32, max: u32, out: u32, inp: u32, wait: u32, sa: *const SecurityAttributes) -> isize;
    fn ConnectNamedPipe(pipe: isize, overlapped: *mut c_void) -> i32;
    fn PeekNamedPipe(pipe: isize, buf: *mut c_void, len: u32, read: *mut u32, avail: *mut u32, left: *mut u32) -> i32;
    fn GetCurrentProcess() -> isize;
    fn GetCurrentProcessId() -> u32;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    fn CloseHandle(h: isize) -> i32;
    fn LocalFree(p: *mut c_void) -> *mut c_void;
    fn SetNamedPipeHandleState(pipe: isize, mode: *const u32, collect: *const u32, timeout: *const u32) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenSCManagerW(machine: *const u16, database: *const u16, access: u32) -> isize;
    fn OpenServiceW(manager: isize, name: *const u16, access: u32) -> isize;
    fn StartServiceW(service: isize, argc: u32, argv: *const *const u16) -> i32;
    fn CloseServiceHandle(h: isize) -> i32;
    fn OpenProcessToken(process: isize, access: u32, token: *mut isize) -> i32;
    fn GetTokenInformation(token: isize, class: u32, info: *mut c_void, len: u32, need: *mut u32) -> i32;
    fn GetSecurityInfo(
        handle: isize,
        kind: u32,
        info: u32,
        owner: *mut *mut c_void,
        group: *mut *mut c_void,
        dacl: *mut *mut c_void,
        sacl: *mut *mut c_void,
        descriptor: *mut *mut c_void,
    ) -> u32;
    fn ConvertSidToStringSidW(sid: *mut c_void, out: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(s: *const u16, rev: u32, out: *mut *mut c_void, size: *mut u32) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The user's daemon's usual name: one for each logged-in session.
pub fn default_name() -> String {
    let mut session = 0u32;
    // SAFETY: a valid out pointer (left 0 on failure).
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) };
    format!("{}-{session}", crate::DEFAULT_NAME)
}

fn path(name: &str) -> String {
    format!(r"\\.\pipe\{name}")
}

/// This process's user, as a SID string.
fn user_sid() -> io::Result<String> {
    // SAFETY: handles and pointers from the calls before, freed once; the
    // buffer is aligned for TOKEN_USER (a pointer first) and large enough.
    unsafe {
        let mut token = 0isize;
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = [0u64; 32];
        let mut need = 0;
        let ok = GetTokenInformation(token, TOKEN_USER, buf.as_mut_ptr() as *mut c_void, size_of_val(&buf) as u32, &mut need);
        let e = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(e);
        }
        sid_text(buf[0] as usize as *mut c_void)
    }
}

/// # Safety
/// `sid` must point to a valid SID.
unsafe fn sid_text(sid: *mut c_void) -> io::Result<String> {
    // SAFETY: the caller's SID; a NUL-terminated string, freed once.
    unsafe {
        let mut s: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(sid, &mut s) == 0 {
            return Err(io::Error::last_os_error());
        }
        let len = (0..).take_while(|&i| *s.add(i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(s, len));
        LocalFree(s as *mut c_void);
        Ok(text)
    }
}

/// Who owns an open pipe, as a SID string.
fn owner_of(f: &File) -> io::Result<String> {
    let (mut owner, mut descriptor) = (std::ptr::null_mut(), std::ptr::null_mut());
    let null = std::ptr::null_mut();
    // SAFETY: our open handle and valid out pointers; the owner points into
    // the descriptor, freed after it is read.
    unsafe {
        let e = GetSecurityInfo(
            f.as_raw_handle() as isize,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null,
            null,
            null,
            &mut descriptor,
        );
        if e != 0 {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
        let sid = if owner.is_null() { Ok(String::new()) } else { sid_text(owner) };
        LocalFree(descriptor);
        sid
    }
}

/// Ask Windows to start a service (fine if it runs already).
pub fn start_service(name: &str) -> io::Result<()> {
    const CONNECT: u32 = 0x1;
    const START: u32 = 0x10;
    const ALREADY_RUNNING: i32 = 1056;
    // SAFETY: NUL-terminated names; handles from the calls before, each
    // closed once.
    unsafe {
        let m = OpenSCManagerW(std::ptr::null(), std::ptr::null(), CONNECT);
        if m == 0 {
            return Err(io::Error::last_os_error());
        }
        let s = OpenServiceW(m, wide(name).as_ptr(), START);
        let mut done = if s == 0 { Err(io::Error::last_os_error()) } else { Ok(()) };
        if s != 0 {
            if StartServiceW(s, 0, std::ptr::null()) == 0 {
                let e = io::Error::last_os_error();
                done = if e.raw_os_error() == Some(ALREADY_RUNNING) { Ok(()) } else { Err(e) };
            }
            CloseServiceHandle(s);
        }
        CloseServiceHandle(m);
        done
    }
}

/// One end of the pipe; a read gives up at the limit.
pub struct Conn {
    file: File,
    until: Instant,
}

impl Link for Conn {
    fn set_limit(&mut self, limit: Duration) {
        self.until = Instant::now() + limit;
    }
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut nap = Duration::from_millis(1);
        loop {
            let mut avail = 0u32;
            // SAFETY: our open pipe; only the available count is asked for.
            let ok = unsafe {
                let null = std::ptr::null_mut();
                PeekNamedPipe(self.file.as_raw_handle() as isize, null, 0, null as *mut u32, &mut avail, null as *mut u32)
            };
            if ok == 0 {
                let e = io::Error::last_os_error();
                return if e.raw_os_error() == Some(ERROR_BROKEN_PIPE) { Ok(0) } else { Err(e) };
            }
            if avail > 0 {
                let n = buf.len().min(avail as usize);
                return self.file.read(&mut buf[..n]);
            }
            if Instant::now() >= self.until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(nap);
            nap = (nap * 2).min(Duration::from_millis(16));
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        // (a pipe's flush would wait for the other side to read)
        Ok(())
    }
}

/// Open the pipe called `name`, if `owner` owns it. (The other side may
/// learn who is asking, not act as them.)
pub fn connect(name: &str, limit: Duration, owner: Owner) -> io::Result<Conn> {
    let until = Instant::now() + limit;
    loop {
        let f = std::fs::OpenOptions::new().access_mode(CLIENT_ACCESS).security_qos_flags(SECURITY_IDENTIFICATION).open(path(name));
        match f {
            Ok(file) => {
                let want = if owner == Owner::System { SYSTEM.to_string() } else { user_sid()? };
                if owner_of(&file)? != want {
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied, "someone else's pipe"));
                }
                return Ok(Conn { file, until });
            }
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e),
        }
    }
}

/// The daemon's side.
pub struct Listener {
    name: Vec<u16>,
    descriptor: *mut c_void,
    /// The instance the next client gets.
    next: Option<File>,
}

// SAFETY: the descriptor is only read, and freed when dropped.
unsafe impl Send for Listener {}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion call, freed once.
        unsafe { LocalFree(self.descriptor) };
    }
}

impl Listener {
    /// Take the name. Fails if anyone has it already.
    pub fn bind(name: &str) -> io::Result<Self> {
        Self::bind_for(name, Access::User)
    }

    pub fn bind_for(name: &str, access: Access) -> io::Result<Self> {
        if !valid_name(name) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a daemon's name"));
        }
        let sddl = match access {
            // full access for the system and this user, nobody else
            Access::User => {
                let me = user_sid()?;
                format!("O:{me}D:P(A;;GA;;;SY)(A;;GA;;;{me})")
            }
            // the system's own; those logged in may ask; not over a network
            Access::Service => format!("O:SYD:P(D;;GA;;;NU)(A;;GA;;;SY)(A;;{CLIENT_ACCESS:#x};;;IU)"),
        };
        let sddl = wide(&sddl);
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: a NUL-terminated string and valid out pointers.
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut descriptor, std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut me = Self { name: wide(&path(name)), descriptor, next: None };
        me.next = Some(me.instance(FILE_FLAG_FIRST_PIPE_INSTANCE)?);
        Ok(me)
    }

    fn instance(&self, flags: u32) -> io::Result<File> {
        let sa = SecurityAttributes { len: size_of::<SecurityAttributes>() as u32, descriptor: self.descriptor, inherit: 0 };
        // SAFETY: a NUL-terminated name; attributes that outlive the call; a
        // valid handle is owned by the File alone.
        unsafe {
            let h = CreateNamedPipeW(
                self.name.as_ptr(),
                PIPE_ACCESS_DUPLEX | flags,
                PIPE_REJECT_REMOTE_CLIENTS,
                MAX_CLIENTS,
                OUT_BUFFER,
                IN_BUFFER,
                0,
                &sa,
            );
            if h == -1 { Err(io::Error::last_os_error()) } else { Ok(File::from_raw_handle(h as *mut c_void)) }
        }
    }

    /// Wait for a client.
    pub fn accept(&mut self) -> io::Result<Conn> {
        let file = loop {
            match self.next.take().map_or_else(|| self.instance(0), Ok) {
                Ok(f) => break f,
                // every instance is in use
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => std::thread::sleep(Duration::from_millis(100)),
                Err(e) => return Err(e),
            }
        };
        // SAFETY: our pipe instance, opened for blocking use.
        let met = match unsafe { ConnectNamedPipe(file.as_raw_handle() as isize, std::ptr::null_mut()) } {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        };
        // the next instance before this one can close, so the name stays ours
        self.next = self.instance(0).ok();
        match met {
            Err(e) if e.raw_os_error() != Some(ERROR_PIPE_CONNECTED) => Err(e),
            _ => {
                // reads look before they read; writes must not wait either
                let mode = PIPE_NOWAIT;
                // SAFETY: our connected pipe; a valid mode, nothing else.
                let ok = unsafe {
                    SetNamedPipeHandleState(file.as_raw_handle() as isize, &mode, std::ptr::null(), std::ptr::null())
                };
                if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(Conn { file, until: Instant::now() + IDLE }) }
            }
        }
    }
}

/// Answer one client until it leaves, errs or goes quiet.
pub fn serve_client(mut c: Conn, p: &dyn Provider) -> io::Result<()> {
    loop {
        c.set_limit(IDLE);
        let Some(bytes) = read_message(&mut c, MAX_REQUEST)? else { return Ok(()) };
        write_message(&mut c, &answer(p, &bytes), MAX_ANSWER)?;
    }
}

/// Answer clients until `stop` (noticed when the next client comes).
pub fn serve(mut l: Listener, p: Arc<dyn Provider>, stop: Arc<AtomicBool>) -> io::Result<()> {
    while !stop.load(Ordering::Relaxed) {
        match l.accept() {
            Ok(c) => {
                let p = p.clone();
                std::thread::spawn(move || serve_client(c, &*p));
            }
            // (a client that left before it was met)
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::Client;
    use crate::{Catalog, Device, Kind, Metric, Reading, Snapshot};

    struct Fixed;
    impl Provider for Fixed {
        fn name(&self) -> String {
            "test\u{1b}[31m".into()
        }
        fn instance(&self) -> u64 {
            5
        }
        fn catalog(&self) -> Catalog {
            Catalog { rev: 2, devices: vec![Device { id: "cpu".into(), kind: Kind::Cpu, name: "CPU".into(), alt: None }], sources: vec![] }
        }
        fn snapshot(&self) -> Snapshot {
            let readings = vec![Reading { device: "cpu".into(), metric: Metric::Load, value: 12.5 }];
            Snapshot { seq: 1, elapsed: 0.25, catalog: 2, readings }
        }
    }

    fn unique(what: &str) -> String {
        format!("platomon-test-{what}-{}", std::process::id())
    }

    const LIMIT: Duration = Duration::from_millis(500);

    fn start(name: &str) -> Arc<AtomicBool> {
        let l = Listener::bind(name).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        std::thread::spawn(move || serve(l, Arc::new(Fixed), s));
        stop
    }

    #[test]
    fn several_clients_ask_at_once() {
        let name = unique("many");
        let stop = start(&name);
        assert!(Listener::bind(&name).is_err(), "the name is taken");
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| {
                    let mut c = Client::connect(&name, Duration::from_secs(5)).unwrap();
                    assert_eq!((c.daemon.as_str(), c.instance), ("test[31m", 5), "control characters dropped");
                    assert_eq!(c.catalog().unwrap().rev, 2);
                    for _ in 0..50 {
                        assert_eq!(c.sample().unwrap().readings[0].value, 12.5);
                    }
                });
            }
        });
        stop.store(true, Ordering::Relaxed);
        let _ = Client::connect(&name, LIMIT);
    }

    #[test]
    fn a_bad_client_doesnt_stop_the_others() {
        let name = unique("bad");
        let stop = start(&name);
        for junk in [&b"\xff\xff\xff\xff"[..], b"\x03\0\0\0abc", b"\x10\0", b""] {
            let mut c = connect(&name, LIMIT, Owner::Me).unwrap();
            let _ = c.write_all(junk);
        }
        // one that connects and says nothing
        let _quiet = connect(&name, LIMIT, Owner::Me).unwrap();
        let mut c = Client::connect(&name, Duration::from_secs(5)).unwrap();
        assert!(c.sample().is_ok());
        stop.store(true, Ordering::Relaxed);
        let _ = Client::connect(&name, LIMIT);
    }

    #[test]
    fn a_client_that_never_reads_is_let_go() {
        let name = unique("deaf");
        let stop = start(&name);
        let mut c = connect(&name, LIMIT, Owner::Me).unwrap();
        let mut one = Vec::new();
        write_message(&mut one, &crate::Request { v: crate::VERSION, id: 1, ask: crate::Ask::Catalog }, MAX_REQUEST).unwrap();
        // more answers than the pipe holds: the daemon hangs up
        let start = Instant::now();
        let mut gone = false;
        while !gone && start.elapsed() < Duration::from_secs(10) {
            gone = c.write_all(&one).is_err();
        }
        assert!(gone, "still connected after {:?}", start.elapsed());
        assert!(Client::connect(&name, LIMIT).unwrap().sample().is_ok(), "others are served");
        stop.store(true, Ordering::Relaxed);
        let _ = Client::connect(&name, LIMIT);
    }

    #[test]
    fn someone_elses_pipe_is_refused() {
        let name = unique("owner");
        let stop = start(&name);
        // ours is not the system's: a fake sensor service is seen through
        let e = connect(&name, LIMIT, Owner::System).err().unwrap();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(Client::connect_system(&name, LIMIT).is_err());
        assert!(connect(&name, LIMIT, Owner::Me).is_ok());
        // and only the system can make one that passes
        assert!(Listener::bind_for(&unique("service"), Access::Service).is_err());
        stop.store(true, Ordering::Relaxed);
        let _ = Client::connect(&name, LIMIT);
    }

    #[test]
    fn a_silent_missing_or_lying_daemon_is_given_up_on() {
        assert!(Client::connect(&unique("none"), LIMIT).is_err());
        assert!(Client::connect(r"..\x", LIMIT).is_err());
        let name = unique("silent");
        let mut l = Listener::bind(&name).unwrap();
        let t = std::thread::spawn(move || {
            let quiet = l.accept().unwrap();
            let mut liar = l.accept().unwrap();
            liar.set_limit(LIMIT);
            let _ = read_message(&mut liar, MAX_REQUEST);
            let _ = liar.write_all(b"\xff\xff\xff\x7f");
            std::thread::sleep(Duration::from_secs(1));
            drop(quiet);
        });
        let start = Instant::now();
        assert!(Client::connect(&name, LIMIT).is_err(), "no answer");
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
        assert!(Client::connect(&name, LIMIT).is_err(), "an absurd length");
        t.join().unwrap();
    }
}
