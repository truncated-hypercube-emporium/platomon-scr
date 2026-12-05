//! platomon's metrics daemon, for the user it runs as (no administrator
//! rights):
//!
//! ```text
//! platomond [--name NAME] [--hz RATE] [--idle SECONDS] [--with PID]
//! platomond --once
//! ```
//!
//! It samples only while someone asks, and exits after `--idle` seconds
//! (60; 0 = never) without a request, or with process `PID`. `--once` prints
//! one sample and exits.
//!
//! The CPU's temperature and voltage come from the sensor service, if that
//! is installed (`service.rs`), as do the temperatures of disks only an
//! administrator can read (RAID members, disks behind USB).

#[cfg(not(windows))]
fn main() {
    eprintln!("platomond runs on Windows only for now");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    if let Err(e) = daemon::main(std::env::args().skip(1).collect()) {
        eprintln!("platomond: {e}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod service;

#[cfg(windows)]
mod daemon {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant, SystemTime};

    use platomon_driver::{MIN_INTERVAL, RawMetrics, Sampler, wire::to_wire};
    use platomon_proto::pipe::{Listener, default_name, serve};
    use platomon_proto::{Catalog, Provider, Snapshot, Source};

    use crate::service::CpuSensors;

    /// Sampling goes on this long after the last request.
    const LINGER: Duration = Duration::from_secs(5);
    /// How long a request waits for the first sample (or the first after a
    /// pause) rather than be answered with nothing, or with an old one.
    const FIRST: Duration = Duration::from_millis(400);

    #[derive(Default)]
    struct State {
        catalog: Catalog,
        snapshot: Snapshot,
        /// When `snapshot` was taken.
        taken: Option<Instant>,
        /// When anyone last asked.
        asked: Option<Instant>,
        sources: Vec<Source>,
    }

    impl State {
        /// Take in a sample; the catalog's `rev` moves on when its devices do.
        fn put(&mut self, m: &RawMetrics) {
            let (mut c, readings) = to_wire(m);
            c.sources = self.sources.clone();
            c.rev = self.catalog.rev;
            if c != self.catalog || c.rev == 0 {
                c.rev = c.rev.wrapping_add(1).max(1);
                self.catalog = c;
            }
            let seq = self.snapshot.seq + 1;
            self.snapshot = Snapshot { seq, elapsed: m.elapsed, catalog: self.catalog.rev, readings };
            self.taken = Some(Instant::now());
        }

        fn wanted(&self) -> bool {
            self.asked.is_some_and(|t| t.elapsed() < LINGER)
        }
    }

    #[derive(Default)]
    struct Shared {
        state: Mutex<State>,
        /// Someone asked, or a sample came.
        news: Condvar,
        instance: u64,
        /// A sample older than this is no answer.
        fresh: Duration,
    }

    /// [`Shared::fresh`] when sampling every `interval`: some samples may be late.
    fn freshness(interval: Duration) -> Duration {
        (interval * 3).max(Duration::from_secs(1))
    }

    impl Shared {
        fn lock(&self) -> std::sync::MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|e| e.into_inner())
        }

        /// Note a request, and wait (a little) for a recent sample.
        fn recent(&self) -> std::sync::MutexGuard<'_, State> {
            let mut s = self.lock();
            s.asked = Some(Instant::now());
            self.news.notify_all();
            let until = Instant::now() + FIRST;
            while s.taken.is_none_or(|t| t.elapsed() > self.fresh) && Instant::now() < until {
                let left = until.saturating_duration_since(Instant::now());
                s = self.news.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
            }
            s
        }
    }

    impl Provider for Shared {
        fn name(&self) -> String {
            format!("platomond {}", env!("CARGO_PKG_VERSION"))
        }
        fn instance(&self) -> u64 {
            self.instance
        }
        fn catalog(&self) -> Catalog {
            self.recent().catalog.clone()
        }
        fn snapshot(&self) -> Snapshot {
            let s = self.recent();
            // (an old sample, from before a pause, is no answer)
            match s.taken {
                Some(t) if t.elapsed() <= self.fresh => s.snapshot.clone(),
                _ => Snapshot { readings: vec![], ..s.snapshot.clone() },
            }
        }
    }

    /// How many disks (as listed) give their temperature.
    fn disks(m: &RawMetrics) -> String {
        format!("disk temperatures: {} of {} disks", m.disks.iter().filter(|d| d.temp.is_some()).count(), m.disks.len())
    }

    /// Sample while wanted.
    fn sample(shared: &Shared, interval: Duration) {
        let Some(mut sampler) = Sampler::new() else { return };
        let note = |name: String| Source { name, working: true, note: String::new() };
        shared.lock().sources =
            vec![note(format!("GPU: {}", sampler.gpu_backend())), note(format!("sensors: {}", sampler.sensor_sources()))];
        let mut last = Instant::now();
        let mut cpu = CpuSensors::default();
        loop {
            let mut s = shared.lock();
            while !s.wanted() {
                s = shared.news.wait(s).unwrap_or_else(|e| e.into_inner());
            }
            drop(s);
            // the counters need a moment since their last reading: after a
            // pause, read them once to start from now
            if last.elapsed() > shared.fresh {
                let start = Instant::now();
                sampler.sample(start.duration_since(last).as_secs_f64());
                last = start;
            }
            std::thread::sleep(interval.saturating_sub(last.elapsed()));
            // (from start to start: a sample takes a while itself)
            let start = Instant::now();
            let mut m = sampler.sample(start.duration_since(last).as_secs_f64());
            last = start;
            cpu.add_to(&mut m.sensors);
            // (taken in by the next sample's disks)
            sampler.set_elevated_disk_temps(cpu.disk_temps());
            let sources = sampler.sensor_sources();
            let mut s = shared.lock();
            // (a hardware monitor, and the service, can come and go)
            s.sources.truncate(1);
            s.sources.push(note(format!("sensors: {sources}")));
            s.sources.push(cpu.source());
            s.sources.push(note(disks(&m)));
            s.put(&RawMetrics { cpu_self: None, ..m });
            drop(s);
            shared.news.notify_all();
        }
    }

    fn once() -> Result<(), String> {
        let mut s = Sampler::new().ok_or("can't read this machine")?;
        s.sample(0.25);
        std::thread::sleep(Duration::from_secs(1));
        let mut m = s.sample(1.0);
        // (the service may have to start first)
        let mut cpu = CpuSensors::default();
        for _ in 0..20 {
            cpu.retry_now();
            if cpu.add_to(&mut m.sensors) || cpu.missing() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        // (a disk may take a while to answer; the service's disks too)
        let start = Instant::now();
        while cpu.disk_temps().is_empty() && !cpu.missing() && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(200));
            cpu.add_to(&mut m.sensors);
        }
        s.set_elevated_disk_temps(cpu.disk_temps());
        while !s.disk_temps(&mut m) && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        s.disk_temps(&mut m);
        let (c, readings) = to_wire(&m);
        println!("GPU: {}; sensors: {}; {}", s.gpu_backend(), s.sensor_sources(), disks(&m));
        let x = cpu.source();
        println!("{}: {}", x.name, if x.working { "working" } else { &x.note });
        for d in &c.devices {
            let values: Vec<String> =
                readings.iter().filter(|r| r.device == d.id).map(|r| format!("{} {:.3}", r.metric.id(), r.value)).collect();
            println!("{:<24} {}", d.id, values.join("  "));
        }
        Ok(())
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn WaitForSingleObject(h: isize, ms: u32) -> u32;
        fn CloseHandle(h: isize) -> i32;
        fn GetCurrentProcess() -> isize;
        fn TerminateProcess(h: isize, code: u32) -> i32;
    }

    /// Wait until process `pid` is gone (it may be already).
    fn wait_for_end(pid: u32) {
        const SYNCHRONIZE: u32 = 0x0010_0000;
        // SAFETY: a handle to wait on, closed once.
        unsafe {
            let h = OpenProcess(SYNCHRONIZE, 0, pid);
            if h != 0 {
                WaitForSingleObject(h, u32::MAX);
                CloseHandle(h);
            }
        }
    }

    pub fn main(args: Vec<String>) -> Result<(), String> {
        let (mut name, mut hz, mut idle, mut with) = (default_name(), 4.0f32, 60u64, None::<u32>);
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            let mut value = || it.next().ok_or(format!("{a} needs a value"));
            let bad = |v: &str| format!("{a}: not a number: {v}");
            match a.as_str() {
                "--once" => return once(),
                "--name" => name = value()?,
                "--hz" => hz = value().and_then(|v| v.parse().map_err(|_| bad(&v)))?,
                "--idle" => idle = value().and_then(|v| v.parse().map_err(|_| bad(&v)))?,
                "--with" => with = Some(value().and_then(|v| v.parse().map_err(|_| bad(&v)))?),
                _ => return Err(format!("unknown argument '{a}' (--once, --name, --hz, --idle, --with)")),
            }
        }
        if let Some(pid) = with {
            std::thread::spawn(move || {
                wait_for_end(pid);
                // (at once: whoever waits for us shouldn't wait for a
                // driver's library to unload)
                // SAFETY: our own process.
                unsafe { TerminateProcess(GetCurrentProcess(), 0) };
            });
        }
        let hz = if hz.is_finite() { hz.clamp(0.5, 20.0) } else { 4.0 };
        let interval = Duration::from_secs_f32(1.0 / hz).max(MIN_INTERVAL);
        // (another that has the name already serves as well)
        let listener = Listener::bind(&name).map_err(|e| format!("{name}: {e}"))?;
        let instance = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        let shared = Arc::new(Shared { instance, fresh: freshness(interval), ..Shared::default() });
        shared.lock().asked = Some(Instant::now());
        let s = shared.clone();
        std::thread::spawn(move || sample(&s, interval));
        if idle > 0 {
            let s = shared.clone();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    if s.lock().asked.is_none_or(|t| t.elapsed() >= Duration::from_secs(idle)) {
                        std::process::exit(0);
                    }
                }
            });
        }
        let stop = Arc::new(AtomicBool::new(false));
        let done = serve(listener, shared, stop.clone()).map_err(|e| e.to_string());
        stop.store(true, Ordering::Relaxed);
        done
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use platomon_proto::{Ask, Body, Kind, Request, VERSION, answer};

        fn ask(s: &Shared, ask: Ask) -> Body {
            // (as the pipe does it)
            let bytes = {
                struct Buf(Vec<u8>);
                impl std::io::Write for Buf {
                    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                        self.0.extend_from_slice(b);
                        Ok(b.len())
                    }
                    fn flush(&mut self) -> std::io::Result<()> {
                        Ok(())
                    }
                }
                let mut b = Buf(vec![]);
                platomon_proto::write_message(&mut b, &Request { v: VERSION, id: 1, ask }, 4096).unwrap();
                b.0[4..].to_vec()
            };
            answer(s, &bytes).body
        }

        #[test]
        fn it_notices_a_process_ending() {
            let mut child = std::process::Command::new("ping").args(["-n", "3", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
            let pid = child.id();
            let start = Instant::now();
            wait_for_end(pid);
            let took = start.elapsed();
            assert!(took > Duration::from_millis(500) && took < Duration::from_secs(10), "{took:?}");
            child.wait().unwrap();
            drop(child);
            // long gone: no waiting
            let start = Instant::now();
            wait_for_end(u32::MAX - 3);
            assert!(start.elapsed() < Duration::from_secs(1));
        }

        #[test]
        fn the_catalog_changes_only_with_the_devices() {
            let mut s = State::default();
            let m = |cores: usize, v: f32| RawMetrics { cpu_total: Some(v), cpu_cores: vec![v; cores], elapsed: 0.25, ..RawMetrics::default() };
            s.put(&m(2, 10.0));
            let rev = s.catalog.rev;
            assert!(rev > 0);
            s.put(&m(2, 90.0));
            assert_eq!((s.catalog.rev, s.snapshot.seq), (rev, 2), "other values, the same catalog");
            s.put(&m(3, 90.0));
            assert_ne!(s.catalog.rev, rev);
            assert_eq!(s.snapshot.catalog, s.catalog.rev);
        }

        #[test]
        fn it_samples_only_while_asked() {
            let shared = Arc::new(Shared { fresh: freshness(MIN_INTERVAL), ..Shared::default() });
            let s = shared.clone();
            std::thread::spawn(move || sample(&s, MIN_INTERVAL));
            std::thread::sleep(Duration::from_millis(600));
            assert_eq!(shared.lock().snapshot.seq, 0, "nobody asked");
            let start = Instant::now();
            let mut got = 0;
            while got == 0 && start.elapsed() < Duration::from_secs(10) {
                if let Body::Sample(x) = ask(&shared, Ask::Sample { kinds: vec![Kind::Cpu] }) {
                    got = x.readings.len();
                }
            }
            assert!(got > 0, "the CPU's readings");
            assert!(matches!(ask(&shared, Ask::Catalog), Body::Catalog(c) if !c.devices.is_empty() && c.rev > 0));
            // nobody asks any more: it stops
            std::thread::sleep(LINGER + Duration::from_millis(800));
            let seq = shared.lock().snapshot.seq;
            std::thread::sleep(Duration::from_millis(900));
            assert_eq!(shared.lock().snapshot.seq, seq);
            // and an old sample is never the answer
            let Body::Sample(x) = ask(&shared, Ask::Sample { kinds: vec![] }) else { panic!() };
            assert!(x.readings.is_empty() || x.seq > seq);
        }
    }
}
