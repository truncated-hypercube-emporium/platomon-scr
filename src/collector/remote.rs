//! Sampling from the metrics daemon. What it can't answer is not available;
//! while there is no daemon, nothing is.

use std::io;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use platomon_proto::client::Client;
use platomon_proto::metrics::self_cpu_system_basis;
use platomon_proto::{Catalog, Snapshot};

use super::wire::from_wire;
use super::{RawMetrics, Shared, Source, Stop};

/// Every answer within this (platomon waits no longer to close, either).
const LIMIT: Duration = Duration::from_millis(500);
/// Between tries to reach a daemon.
const RETRY: Duration = Duration::from_secs(2);
/// Without a new sample for this long, the daemon's readings are dropped.
const STALE: Duration = Duration::from_secs(5);

/// A daemon that doesn't stay up is started again no sooner than this.
const RELAUNCH: Duration = Duration::from_secs(10);

const MISSING: &str = "platomond.exe is missing (it belongs in Program Files\\platomon\\sensors, or beside this program)";

/// The daemon platomon starts: the one beside this program (as built), else
/// the installed one in `Program Files\platomon\sensors`; no other.
fn daemon_exe() -> Option<std::path::PathBuf> {
    let beside = std::env::current_exe().ok().map(|e| e.with_file_name("platomond.exe"));
    let installed = platomon_proto::place::sensors().map(|d| d.join("platomond.exe"));
    beside.into_iter().chain(installed).find(|p| p.is_file())
}

/// Start the user's daemon ([`daemon_exe`]). It outlives platomon and exits
/// by itself when nobody asks any more; but ends with a screensaver
/// ([`super::end_daemon_with_us`]).
fn start_daemon(name: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const INHERIT: u32 = 1;
    let exe = daemon_exe().ok_or(MISSING)?;
    let dir = exe.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
    // whoever reads our output must not wait for the daemon to end too
    for which in [-10i32, -11, -12] {
        // SAFETY: our own standard handles, if any; only whether children
        // get them changes.
        unsafe { SetHandleInformation(GetStdHandle(which as u32), INHERIT, 0) };
    }
    let mut daemon = Command::new(exe);
    daemon.args(["--name", name]);
    if super::ENDS_WITH_US.load(Ordering::Relaxed) {
        daemon.args(["--with", &std::process::id().to_string()]);
    }
    daemon
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
        .map_err(|e| format!("can't start platomond.exe: {e}"))
}
#[repr(C)]
#[derive(Default)]
struct FileTime {
    low: u32,
    high: u32,
}

impl FileTime {
    /// In units of 100 ns.
    fn ticks(&self) -> u64 {
        u64::from(self.high) << 32 | u64::from(self.low)
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn GetProcessTimes(h: isize, made: *mut FileTime, ended: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn GetStdHandle(which: u32) -> isize;
    fn SetHandleInformation(h: isize, mask: u32, flags: u32) -> i32;
}

/// This process's own CPU use (the daemon can't tell which one asks).
struct SelfCpu {
    ncpus: usize,
    last: Option<(Instant, u64)>,
}

impl SelfCpu {
    fn new() -> Self {
        let mut me = Self { ncpus: thread::available_parallelism().map_or(1, |n| n.get()), last: None };
        me.sample();
        me
    }

    /// Its share of the whole CPU since the last sample, 0..=100.
    fn sample(&mut self) -> Option<f32> {
        let (mut made, mut ended, mut kernel, mut user) = Default::default();
        // SAFETY: our own process; valid out pointers.
        if unsafe { GetProcessTimes(GetCurrentProcess(), &mut made, &mut ended, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let now = (Instant::now(), kernel.ticks() + user.ticks());
        let before = self.last.replace(now)?;
        let elapsed = (now.0 - before.0).as_secs_f64();
        let used = now.1.saturating_sub(before.1) as f64 * 1e-7;
        (elapsed > 1e-3).then(|| self_cpu_system_basis((100.0 * used / elapsed) as f32, self.ncpus))
    }
}
/// Why the daemon can't be asked, for people.
fn trouble(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => "the metrics daemon is not running".into(),
        io::ErrorKind::TimedOut => "the metrics daemon doesn't answer".into(),
        io::ErrorKind::UnexpectedEof => "the metrics daemon ended".into(),
        _ => format!("the metrics daemon: {e}"),
    }
}

struct Link {
    client: Client,
    catalog: Catalog,
}

impl Link {
    fn open(name: &str) -> io::Result<Self> {
        let mut client = Client::connect(name, LIMIT)?;
        let catalog = client.catalog()?;
        Ok(Self { client, catalog })
    }

    fn sample(&mut self) -> io::Result<Snapshot> {
        let s = self.client.sample()?;
        if s.catalog != self.catalog.rev {
            self.catalog = self.client.catalog()?;
        }
        Ok(s)
    }
}

/// [`super::probe`]: wait until the daemon has sampled, and its sensors are
/// up (or it says why not).
pub(super) fn probe(name: &str, launch: bool) -> Result<(String, Catalog, Snapshot), String> {
    let until = Instant::now() + Duration::from_secs(8);
    let mut started = false;
    let mut link = loop {
        match Link::open(name) {
            Ok(l) => break l,
            Err(e) if launch && !started && e.kind() == io::ErrorKind::NotFound => {
                start_daemon(name)?;
                started = true;
            }
            Err(e) if !started || Instant::now() >= until => return Err(trouble(&e)),
            Err(_) => thread::sleep(Duration::from_millis(200)),
        }
    };
    let settled = Instant::now() + Duration::from_secs(5);
    loop {
        let s = link.client.sample().map_err(|e| trouble(&e))?;
        let c = link.client.catalog().map_err(|e| trouble(&e))?;
        let pending = c.sources.is_empty() || c.sources.iter().any(|x| !x.working && (x.note.contains("starting") || x.note.contains("not asked")));
        if (s.seq >= 3 && !s.readings.is_empty() && !pending) || Instant::now() >= settled {
            return Ok((link.client.daemon, c, s));
        }
        thread::sleep(Duration::from_millis(250));
    }
}

pub(super) fn run(shared: Shared, stop: Stop, source: Source, interval: Duration, name: String, launch: bool) {
    let mut own = SelfCpu::new();
    let mut link: Option<Link> = None;
    let mut retry = Instant::now();
    let mut seq = 0u64;
    // the last sample seen: which run of the daemon and its number, and when
    let mut seen: Option<(u64, u64)> = None;
    let mut fresh = Instant::now();
    let mut empty = false;
    let mut launched: Option<Instant> = None;

    while !stop.load(Ordering::Relaxed) {
        let start = Instant::now();
        if link.is_none() && start >= retry {
            let opened = Link::open(&name);
            let mut trouble = opened.as_ref().err().map(trouble);
            retry = Instant::now() + RETRY;
            // no daemon there: start one, and look again soon
            if launch
                && opened.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                && launched.is_none_or(|t| t.elapsed() >= RELAUNCH)
            {
                launched = Some(Instant::now());
                match start_daemon(&name) {
                    Ok(()) => {
                        retry = Instant::now() + Duration::from_millis(300);
                        trouble = None;
                    }
                    Err(e) => trouble = Some(e),
                }
            }
            // (why it is missing stays the reason while it is)
            let missing = launch && launched.is_some() && daemon_exe().is_none();
            if missing && opened.is_err() {
                trouble = Some(MISSING.into());
            }
            link = opened.ok();
            if let Ok(mut s) = source.lock() {
                *s = match (&link, trouble) {
                    (Some(l), _) => Ok(l.client.daemon.clone()),
                    (None, None) => Ok("starting the metrics daemon".into()),
                    (None, Some(e)) => Err(e),
                };
            }
        }
        let got = link.as_mut().map(|l| l.sample().map(|s| (l.client.instance, s)));
        let mut publish = None;
        match got {
            Some(Ok((instance, s))) if seen != Some((instance, s.seq)) => {
                // (the time it covers: the daemon's, unless samples were missed)
                let next = seen.is_some_and(|(i, n)| i == instance && s.seq == n.wrapping_add(1));
                let elapsed = if next { s.elapsed } else { fresh.elapsed().as_secs_f64().clamp(1e-3, 60.0) };
                let mut m = link.as_ref().map(|l| from_wire(&l.catalog, &s.readings)).unwrap_or_default();
                m.elapsed = elapsed;
                m.cpu_self = own.sample();
                seen = Some((instance, s.seq));
                fresh = Instant::now();
                empty = false;
                publish = Some(m);
            }
            Some(Ok(_)) => {}
            // out of step or gone: start over, soon
            Some(Err(e)) => {
                link = None;
                retry = Instant::now() + RETRY;
                if let Ok(mut s) = source.lock() {
                    *s = Err(trouble(&e));
                }
            }
            None => {}
        }
        if publish.is_none() && !empty && (link.is_none() || fresh.elapsed() >= STALE) {
            empty = true;
            publish = Some(RawMetrics { elapsed: interval.as_secs_f64(), ..RawMetrics::default() });
        }
        if let Some(mut m) = publish {
            seq += 1;
            m.seq = seq;
            if let Ok(mut g) = shared.lock() {
                *g = Some(m);
            }
        }
        let spent = start.elapsed();
        if spent < interval {
            thread::park_timeout(interval - spent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Collector, wire::to_wire};
    use super::*;
    use platomon_proto::pipe::{Listener, serve};
    use platomon_proto::{Provider, Reading};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    struct Counting {
        seq: AtomicU64,
        stalled: AtomicBool,
        wire: (Catalog, Vec<Reading>),
    }

    impl Provider for Counting {
        fn name(&self) -> String {
            "test".into()
        }
        fn instance(&self) -> u64 {
            1
        }
        fn catalog(&self) -> Catalog {
            self.wire.0.clone()
        }
        fn snapshot(&self) -> Snapshot {
            if !self.stalled.load(Ordering::Relaxed) {
                self.seq.fetch_add(1, Ordering::Relaxed);
            }
            Snapshot { seq: self.seq.load(Ordering::Relaxed), elapsed: 0.2, catalog: 0, readings: self.wire.1.clone() }
        }
    }

    fn wait(what: &str, limit: Duration, mut f: impl FnMut() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < limit, "{what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn the_collector_follows_a_daemon() {
        let name = format!("platomon-test-follow-{}", std::process::id());
        let c = Collector::spawn_remote(&name, 10.0);
        // no daemon: nothing available, but samples keep the solids informed
        wait("an empty sample", Duration::from_secs(5), || c.latest().is_some());
        assert_eq!(c.latest().unwrap().cpu_total, None);
        assert_eq!(c.source(), Err("the metrics daemon is not running".to_string()));
        assert!(!c.warning().is_empty());

        // one comes
        let raw = RawMetrics { cpu_total: Some(42.0), gpu_util: Some(7.0), ..RawMetrics::default() };
        let p = Arc::new(Counting { seq: AtomicU64::new(0), stalled: AtomicBool::new(false), wire: to_wire(&raw) });
        let l = Listener::bind(&name).unwrap();
        let (p2, stop) = (p.clone(), Arc::new(AtomicBool::new(false)));
        thread::spawn(move || serve(l, p2, stop));
        wait("the daemon's reading", Duration::from_secs(6), || c.latest().unwrap().cpu_total == Some(42.0));
        assert_eq!(c.source(), Ok("test".to_string()));
        assert_eq!(c.warning(), "");
        let m = c.latest().unwrap();
        assert!(m.cpu_self.is_some() && m.gpu_util == Some(7.0));
        wait("more samples", Duration::from_secs(3), || c.latest().unwrap().seq > m.seq + 2);

        // it stalls: its readings are dropped; it goes on: they are back
        p.stalled.store(true, Ordering::Relaxed);
        wait("stale readings dropped", Duration::from_secs(8), || c.latest().unwrap().cpu_total.is_none());
        p.stalled.store(false, Ordering::Relaxed);
        wait("readings back", Duration::from_secs(3), || c.latest().unwrap().cpu_total == Some(42.0));

        let start = Instant::now();
        drop(c);
        assert!(start.elapsed() < Duration::from_secs(2), "closes promptly");
    }

    #[test]
    fn its_own_cpu_use_is_a_share_of_the_whole() {
        let mut own = SelfCpu::new();
        let start = Instant::now();
        let mut x = 1.0f64;
        while start.elapsed() < Duration::from_millis(300) {
            x = std::hint::black_box(x * 1.000_001);
        }
        let used = own.sample().unwrap();
        // (one thread busy at least; other tests may run beside it)
        let one = 100.0 / own.ncpus as f32;
        assert!(used > 0.4 * one && used <= 100.0, "{used}% of {} CPUs", own.ncpus);
    }

    #[test]
    fn a_daemon_that_isnt_there_says_so() {
        let e = probe(&format!("platomon-test-absent-{}", std::process::id()), false);
        assert_eq!(e.err().unwrap(), "the metrics daemon is not running");
    }

    #[test]
    fn a_silent_daemon_doesnt_hang_it() {
        let name = format!("platomon-test-hang-{}", std::process::id());
        let mut l = Listener::bind(&name).unwrap();
        thread::spawn(move || {
            let mut held = Vec::new();
            for _ in 0..3 {
                held.push(l.accept());
            }
            thread::sleep(Duration::from_secs(20));
        });
        let c = Collector::spawn_remote(&name, 10.0);
        wait("an empty sample", Duration::from_secs(4), || c.latest().is_some());
        let start = Instant::now();
        drop(c);
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
    }
}
