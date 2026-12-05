//! Windows: a named pipe on this machine only, for this user or (the sensor
//! service's) for whoever is logged in. Whoever connects checks who owns it.

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::client::Link;
use crate::{Body, MAX_ANSWER, MAX_REQUEST, Provider, answer, read_message, valid_name, write_message};

/// Room for the largest answer: a client that doesn't read what it asked for
/// is let go, never waited for.
const OUT_BUFFER: u32 = MAX_ANSWER as u32 + 4096;
const IN_BUFFER: u32 = 16 * 1024;
/// Most connections at once (the pipe has a few instances more, so there is
/// always one for a newcomer)...
pub const MAX_CLIENTS: usize = 16;
const SPARE: u32 = 4;
/// ...and from one process.
pub const PER_PROCESS: usize = 4;
/// A client that hasn't asked anything yet has this long...
const FIRST: Duration = Duration::from_secs(5);
/// Between two answers to one client: it can't keep the daemon busy.
const PACE: Duration = Duration::from_millis(5);
/// ...and one that asks nothing more for this long is let go.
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
    /// system (and an administrator's program, which could as well replace
    /// the service) may serve.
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
    fn GetNamedPipeClientProcessId(pipe: isize, pid: *mut u32) -> i32;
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
    /// Set from elsewhere to end it.
    over: Arc<AtomicBool>,
}

impl Conn {
    fn new(file: File, until: Instant) -> Self {
        Self { file, until, over: Arc::default() }
    }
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
            if Instant::now() >= self.until || self.over.load(Ordering::Relaxed) {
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
                return Ok(Conn::new(file, until));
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
                MAX_CLIENTS as u32 + SPARE,
                OUT_BUFFER,
                IN_BUFFER,
                0,
                &sa,
            );
            if h == -1 { Err(io::Error::last_os_error()) } else { Ok(File::from_raw_handle(h as *mut c_void)) }
        }
    }

    /// An instance, as soon as not all of them are in use (which is soon:
    /// there are more than clients may stay).
    fn free_instance(&self) -> io::Result<File> {
        loop {
            match self.instance(0) {
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => std::thread::sleep(Duration::from_millis(10)),
                r => return r,
            }
        }
    }

    /// Wait for a client.
    pub fn accept(&mut self) -> io::Result<Conn> {
        let file = self.next.take().map_or_else(|| self.free_instance(), Ok)?;
        // SAFETY: our pipe instance, opened for blocking use.
        let met = match unsafe { ConnectNamedPipe(file.as_raw_handle() as isize, std::ptr::null_mut()) } {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        };
        // the next instance before this one can close, so the name stays ours
        // (even if that means waiting: were all of them to close meanwhile,
        // the name would be gone)
        self.next = self.free_instance().ok();
        match met {
            Err(e) if e.raw_os_error() != Some(ERROR_PIPE_CONNECTED) => Err(e),
            _ => {
                // reads look before they read; writes must not wait either
                let mode = PIPE_NOWAIT;
                // SAFETY: our connected pipe; a valid mode, nothing else.
                let ok = unsafe {
                    SetNamedPipeHandleState(file.as_raw_handle() as isize, &mode, std::ptr::null(), std::ptr::null())
                };
                if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(Conn::new(file, Instant::now() + FIRST)) }
            }
        }
    }
}

/// A connection being answered.
struct Guest {
    process: u32,
    /// When it last asked (or came).
    asked: Instant,
    over: Arc<AtomicBool>,
}

/// Who is connected. A process may have only so many connections; when
/// there are too many in all, whoever has been quiet longest leaves, so
/// holding connections without asking keeps nobody else out.
#[derive(Default)]
struct Guests(Mutex<Vec<Guest>>);

impl Guests {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Guest>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Let `c` in (`false`: its process has enough already).
    fn admit(&self, c: &Conn, per_process: usize) -> bool {
        let mut process = 0u32;
        // SAFETY: our connected pipe; a valid out pointer.
        if unsafe { GetNamedPipeClientProcessId(c.file.as_raw_handle() as isize, &mut process) } == 0 {
            return false;
        }
        let mut all = self.lock();
        if all.iter().filter(|g| g.process == process).count() >= per_process {
            return false;
        }
        while all.len() >= MAX_CLIENTS {
            let Some(k) = (0..all.len()).min_by_key(|&k| all[k].asked) else { break };
            all.swap_remove(k).over.store(true, Ordering::Relaxed);
        }
        all.push(Guest { process, asked: Instant::now(), over: c.over.clone() });
        true
    }

    fn asked(&self, c: &Conn) {
        if let Some(g) = self.lock().iter_mut().find(|g| Arc::ptr_eq(&g.over, &c.over)) {
            g.asked = Instant::now();
        }
    }

    fn left(&self, c: &Conn) {
        self.lock().retain(|g| !Arc::ptr_eq(&g.over, &c.over));
    }
}

/// Answer one client until it leaves, errs, goes quiet or has to go.
fn serve_client(c: &mut Conn, p: &dyn Provider, guests: &Guests) -> io::Result<()> {
    let mut limit = FIRST;
    loop {
        c.set_limit(limit);
        let Some(bytes) = read_message(c, MAX_REQUEST)? else { return Ok(()) };
        let a = answer(p, &bytes);
        // (something that isn't a request counts as nothing asked)
        if !matches!(a.body, Body::Error { .. }) {
            guests.asked(c);
            limit = IDLE;
        }
        write_message(c, &a, MAX_ANSWER)?;
        std::thread::sleep(PACE);
    }
}

/// Answer clients until `stop` (noticed when the next client comes).
pub fn serve(l: Listener, p: Arc<dyn Provider>, stop: Arc<AtomicBool>) -> io::Result<()> {
    serve_some(l, p, stop, PER_PROCESS)
}

fn serve_some(mut l: Listener, p: Arc<dyn Provider>, stop: Arc<AtomicBool>, per_process: usize) -> io::Result<()> {
    let guests = Arc::new(Guests::default());
    while !stop.load(Ordering::Relaxed) {
        match l.accept() {
            Ok(mut c) if guests.admit(&c, per_process) => {
                let (p, guests) = (p.clone(), guests.clone());
                // (no thread to be had: the client is turned away)
                let _ = std::thread::Builder::new().name("client".into()).spawn(move || {
                    let _ = serve_client(&mut c, &*p, &guests);
                    guests.left(&c);
                });
            }
            Ok(_) => {}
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
        std::thread::spawn(move || serve_some(l, Arc::new(Fixed), s, 100));
        stop
    }

    /// A provider whose catalog nearly fills an answer.
    struct Large;
    impl Provider for Large {
        fn name(&self) -> String {
            "large".into()
        }
        fn instance(&self) -> u64 {
            1
        }
        fn catalog(&self) -> Catalog {
            let d = |n: usize| Device { id: format!("core:{n}"), kind: Kind::Core, name: "x".repeat(60), alt: None };
            Catalog { rev: 1, devices: (0..1500).map(d).collect(), sources: vec![] }
        }
        fn snapshot(&self) -> Snapshot {
            Snapshot::default()
        }
    }

    /// Whether this process runs with administrator rights.
    fn elevated() -> bool {
        const TOKEN_ELEVATION: u32 = 20;
        let (mut token, mut on, mut need) = (0isize, 0u32, 0u32);
        // SAFETY: our own process's token, closed once; a u32 as asked for.
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let ok = GetTokenInformation(token, TOKEN_ELEVATION, &mut on as *mut u32 as *mut c_void, 4, &mut need);
            CloseHandle(token);
            ok != 0 && on != 0
        }
    }

    /// A few pseudo-random numbers, the same every run.
    struct Dice(u64);
    impl Dice {
        fn roll(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn bytes(&mut self, most: u64) -> Vec<u8> {
            (0..self.roll() % (most + 1)).map(|_| self.roll() as u8).collect()
        }
    }

    #[test]
    fn holding_every_connection_keeps_nobody_out() {
        let name = unique("full");
        let stop = start(&name);
        // one that asks all along, and then far more than there is room for
        // that say hello (so they may stay a while) and nothing more
        let mut regular = Client::connect(&name, Duration::from_secs(5)).unwrap();
        let mut held = Vec::new();
        let start = Instant::now();
        for k in 0..4 * MAX_CLIENTS {
            held.push(Client::connect(&name, Duration::from_secs(2)).unwrap_or_else(|e| panic!("{k}: {e}")));
            assert!(regular.sample().is_ok(), "the regular is still served after {k}");
        }
        // and a newcomer gets in too
        assert!(Client::connect(&name, Duration::from_secs(5)).unwrap().sample().is_ok());
        assert!(regular.sample().is_ok());
        // (room is made at once, not when the holders' time is up)
        assert!(start.elapsed() < Duration::from_secs(4), "{:?}", start.elapsed());
        drop(held);
        stop.store(true, Ordering::Relaxed);
        let _ = Client::connect(&name, LIMIT);
    }

    #[test]
    fn one_process_gets_only_so_many() {
        let name = unique("each");
        let l = Listener::bind(&name).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        std::thread::spawn(move || serve(l, Arc::new(Fixed), s));
        let mut mine: Vec<Client> = (0..PER_PROCESS).map(|_| Client::connect(&name, Duration::from_secs(5)).unwrap()).collect();
        assert!(Client::connect(&name, Duration::from_secs(1)).is_err(), "one too many");
        assert!(mine.iter_mut().all(|c| c.sample().is_ok()), "the others stay");
        // one leaves: there is room again
        mine.pop();
        let start = Instant::now();
        while Client::connect(&name, Duration::from_secs(1)).is_err() {
            assert!(start.elapsed() < Duration::from_secs(3));
        }
        stop.store(true, Ordering::Relaxed);
        drop(mine);
        std::thread::sleep(Duration::from_millis(100));
        let _ = Client::connect(&name, LIMIT);
    }

    #[test]
    fn a_silent_newcomer_is_let_go_soon() {
        let name = unique("mute");
        let stop = start(&name);
        let mut c = connect(&name, LIMIT, Owner::Me).unwrap();
        // (junk and half a message don't buy time)
        let _ = c.write_all(b"\x02\0\0\0{}\x50\0\0");
        c.set_limit(Duration::from_secs(20));
        let start = Instant::now();
        let mut buf = [0; 256];
        while c.read(&mut buf).is_ok_and(|n| n > 0) {}
        let t = start.elapsed();
        assert!(t < FIRST + Duration::from_secs(2), "{t:?}");
        stop.store(true, Ordering::Relaxed);
        let _ = Client::connect(&name, LIMIT);
    }

    #[test]
    fn it_paces_a_client_that_floods_it() {
        let name = unique("flood");
        let stop = start(&name);
        let mut c = Client::connect(&name, Duration::from_secs(5)).unwrap();
        let start = Instant::now();
        for _ in 0..100 {
            c.sample().unwrap();
        }
        assert!(start.elapsed() >= PACE * 90, "{:?}", start.elapsed());
        stop.store(true, Ordering::Relaxed);
        let _ = Client::connect(&name, LIMIT);
    }

    #[test]
    fn random_junk_doesnt_stop_it() {
        let name = unique("junk");
        let stop = start(&name);
        let mut dice = Dice(0x1234_5678_9abc_def1);
        let mut regular = Client::connect(&name, Duration::from_secs(5)).unwrap();
        for k in 0..300 {
            let mut c = connect(&name, Duration::from_secs(5), Owner::Me).unwrap();
            let body = dice.bytes(600);
            // raw, or framed (with a right or a wrong length)
            let _ = match k % 3 {
                0 => c.write_all(&body),
                1 => c.write_all(&[&(body.len() as u32).to_le_bytes()[..], &body].concat()),
                _ => c.write_all(&[&(dice.roll() as u32).to_le_bytes()[..], &body].concat()),
            };
            // (often enough never to be the quietest, which may have to go)
            if k % 5 == 0 {
                assert!(regular.sample().is_ok(), "after {k}");
            }
        }
        assert!(Client::connect(&name, Duration::from_secs(5)).unwrap().catalog().is_ok());
        stop.store(true, Ordering::Relaxed);
        let _ = Client::connect(&name, LIMIT);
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
        let l = Listener::bind(&name).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        std::thread::spawn(move || serve(l, Arc::new(Large), s));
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
        // and nobody without administrator rights can make one that passes
        // (CI runs with them, and then can)
        let made = Listener::bind_for(&unique("service"), Access::Service);
        assert!(made.is_err() || elevated(), "made without administrator rights");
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
