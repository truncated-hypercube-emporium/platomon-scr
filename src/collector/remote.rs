//! Sampling from a metrics daemon (`PLATOMON_DAEMON` names it) instead of
//! from this machine's own counters. What the daemon can't answer is not
//! available; while there is no daemon, nothing is.

use std::io;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use platomon_proto::client::Client;
use platomon_proto::{Catalog, Snapshot};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use super::wire::from_wire;
use super::{Backend, RawMetrics, Shared, Stop};
use crate::metrics::self_cpu_system_basis;

/// Every answer within this (platomon waits no longer to close, either).
const LIMIT: Duration = Duration::from_millis(500);
/// Between tries to reach a daemon.
const RETRY: Duration = Duration::from_secs(2);
/// Without a new sample for this long, the daemon's readings are dropped.
const STALE: Duration = Duration::from_secs(5);

/// A daemon that doesn't stay up is started again no sooner than this.
const RELAUNCH: Duration = Duration::from_secs(10);

/// Start the user's daemon: the one in platomon's own folder, no other. It
/// outlives platomon and exits by itself when nobody asks any more.
#[cfg(windows)]
fn start_daemon(name: &str) -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Some(exe) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("platomond.exe"))).filter(|e| e.is_file()) else {
        return false;
    };
    let dir = exe.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
    Command::new(exe)
        .args(["--name", name])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .is_ok()
}

#[cfg(not(windows))]
fn start_daemon(_: &str) -> bool {
    false
}

/// This process's own CPU use (the daemon can't tell which one asks).
struct SelfCpu {
    sys: Option<System>,
    pid: Option<Pid>,
    ncpus: usize,
}

impl SelfCpu {
    fn new() -> Self {
        let mut me = Self {
            sys: System::new().ok(),
            pid: sysinfo::get_current_pid().ok(),
            ncpus: thread::available_parallelism().map_or(1, |n| n.get()),
        };
        me.sample();
        me
    }

    fn sample(&mut self) -> Option<f32> {
        let (sys, pid) = (self.sys.as_mut()?, self.pid?);
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing().with_cpu());
        sys.process(pid).map(|p| self_cpu_system_basis(p.cpu_usage(), self.ncpus))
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

pub(super) fn run(shared: Shared, stop: Stop, backend: Backend, interval: Duration, name: String, launch: bool) {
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
            retry = Instant::now() + RETRY;
            // no daemon there: start one, and look again soon
            if launch
                && opened.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                && launched.is_none_or(|t| t.elapsed() >= RELAUNCH)
            {
                launched = Some(Instant::now());
                if start_daemon(&name) {
                    retry = Instant::now() + Duration::from_millis(300);
                }
            }
            link = opened.ok();
            if let Ok(mut b) = backend.lock() {
                *b = if link.is_some() { "daemon" } else { "no daemon" };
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
            Some(Err(_)) => {
                link = None;
                retry = Instant::now() + RETRY;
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

#[cfg(all(test, windows))]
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

        // one comes
        let raw = RawMetrics { cpu_total: Some(42.0), gpu_util: Some(7.0), ..RawMetrics::default() };
        let p = Arc::new(Counting { seq: AtomicU64::new(0), stalled: AtomicBool::new(false), wire: to_wire(&raw) });
        let l = Listener::bind(&name).unwrap();
        let (p2, stop) = (p.clone(), Arc::new(AtomicBool::new(false)));
        thread::spawn(move || serve(l, p2, stop));
        wait("the daemon's reading", Duration::from_secs(6), || c.latest().unwrap().cpu_total == Some(42.0));
        assert_eq!(c.gpu_backend(), "daemon");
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
