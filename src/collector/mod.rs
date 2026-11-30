//! Background collector thread. Polls the system at `poll_hz` and publishes
//! the latest immutable [`RawMetrics`] snapshot. The readings are this
//! machine's own, or (experimental) a metrics daemon's ([`remote`]).

mod remote;

pub use platomon_driver::{IoSample, RawMetrics, gpu, sensors, system, wire};
use platomon_driver::{MIN_INTERVAL, Sampler};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

type Shared = Arc<Mutex<Option<RawMetrics>>>;
type Stop = Arc<AtomicBool>;
type Backend = Arc<Mutex<&'static str>>;

/// Environment variable naming the metrics daemon to sample from, or
/// [`DAEMON_AUTO`].
pub const DAEMON_VAR: &str = "PLATOMON_DAEMON";
/// The user's own daemon, started (from platomon's folder) when needed.
pub const DAEMON_AUTO: &str = "auto";

pub struct Collector {
    shared: Shared,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    gpu_backend: Arc<Mutex<&'static str>>,
}

impl Collector {
    /// Sample this machine, or the daemon [`DAEMON_VAR`] names.
    pub fn spawn(poll_hz: f32) -> Self {
        match std::env::var(DAEMON_VAR) {
            #[cfg(windows)]
            Ok(name) if name == DAEMON_AUTO => {
                let name = platomon_proto::pipe::default_name();
                Self::start(poll_hz, move |s, stop, backend, interval| remote::run(s, stop, backend, interval, name, true))
            }
            Ok(name) if platomon_proto::valid_name(&name) => Self::spawn_remote(&name, poll_hz),
            _ => Self::spawn_local(poll_hz),
        }
    }

    /// Sample this machine.
    pub fn spawn_local(poll_hz: f32) -> Self {
        Self::start(poll_hz, run)
    }

    /// Sample the metrics daemon called `name`.
    pub fn spawn_remote(name: &str, poll_hz: f32) -> Self {
        let name = name.to_string();
        Self::start(poll_hz, move |s, stop, backend, interval| remote::run(s, stop, backend, interval, name, false))
    }

    fn start(poll_hz: f32, run: impl FnOnce(Shared, Stop, Backend, Duration) + Send + 'static) -> Self {
        let shared: Shared = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let gpu_backend = Arc::new(Mutex::new("probing"));
        let interval = Duration::from_secs_f32(1.0 / poll_hz.clamp(0.5, 20.0))
            .max(MIN_INTERVAL);

        let (s, st, gb) = (shared.clone(), stop.clone(), gpu_backend.clone());
        let handle = thread::Builder::new()
            .name("platomon-collector".into())
            .spawn(move || run(s, st, gb, interval))
            .ok();

        Self { shared, stop, handle, gpu_backend }
    }
    /// Latest snapshot, if any has been published yet.
    pub fn latest(&self) -> Option<RawMetrics> {
        self.shared.lock().ok().and_then(|g| g.clone())
    }

    pub fn gpu_backend(&self) -> &'static str {
        self.gpu_backend.lock().map(|g| *g).unwrap_or("?")
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            h.thread().unpark();
            let _ = h.join();
        }
    }
}

fn run(shared: Shared, stop: Stop, gpu_backend: Backend, interval: Duration) {
    let Some(mut sampler) = Sampler::new() else { return };
    if let Ok(mut g) = gpu_backend.lock() {
        *g = sampler.gpu_backend();
    }

    let mut seq = 0u64;
    let mut last = Instant::now();
    thread::park_timeout(interval);

    while !stop.load(Ordering::Relaxed) {
        let start = Instant::now();
        let elapsed = start.duration_since(last).as_secs_f64();
        last = start;

        let mut m = sampler.sample(elapsed);
        seq += 1;
        m.seq = seq;
        if let Ok(mut g) = shared.lock() {
            *g = Some(m);
        }

        let spent = start.elapsed();
        if spent < interval {
            thread::park_timeout(interval - spent);
        }
    }
}