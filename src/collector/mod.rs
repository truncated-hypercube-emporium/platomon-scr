//! Background collector thread. Asks the metrics daemon at `poll_hz` (or, on
//! systems without one yet, samples this machine itself) and publishes the
//! latest immutable [`RawMetrics`] snapshot.

#[cfg(not(windows))]
mod local;
#[cfg(windows)]
mod remote;

pub use platomon_proto::metrics::{IoSample, RawMetrics, SensorSample};
pub use platomon_proto::wire;
use platomon_proto::{Catalog, Snapshot};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

type Shared = Arc<Mutex<Option<RawMetrics>>>;
type Stop = Arc<AtomicBool>;

/// Where the metrics come from, or why there are none.
type Source = Arc<Mutex<Result<String, String>>>;

/// Environment variable naming a metrics daemon to ask instead of the
/// user's own.
pub const DAEMON_VAR: &str = "PLATOMON_DAEMON";

#[cfg(windows)]
static ENDS_WITH_US: AtomicBool = AtomicBool::new(false);

/// A daemon started from now on ends with this process. For a screensaver:
/// Windows waits for the processes it started too before it gives the desktop
/// back.
#[cfg(windows)]
pub fn end_daemon_with_us() {
    ENDS_WITH_US.store(true, Ordering::Relaxed);
}

/// Asking more often than this gives no new CPU readings.
const MIN_INTERVAL: Duration = Duration::from_millis(200);

pub struct Collector {
    shared: Shared,
    stop: Stop,
    handle: Option<JoinHandle<()>>,
    source: Source,
}

impl Collector {
    /// Ask the user's own daemon, started (from platomon's folder) when
    /// needed, or the one [`DAEMON_VAR`] names.
    pub fn spawn(poll_hz: f32) -> Self {
        #[cfg(windows)]
        return match named() {
            Some(name) => Self::spawn_remote(&name, poll_hz),
            None => {
                let name = platomon_proto::pipe::default_name();
                Self::start(poll_hz, move |s, stop, source, interval| remote::run(s, stop, source, interval, name, true))
            }
        };
        #[cfg(not(windows))]
        Self::start(poll_hz, local::run)
    }

    /// Ask the metrics daemon called `name`, if it is there.
    #[cfg(windows)]
    pub fn spawn_remote(name: &str, poll_hz: f32) -> Self {
        let name = name.to_string();
        Self::start(poll_hz, move |s, stop, source, interval| remote::run(s, stop, source, interval, name, false))
    }

    fn start(poll_hz: f32, run: impl FnOnce(Shared, Stop, Source, Duration) + Send + 'static) -> Self {
        let shared: Shared = Arc::default();
        let stop: Stop = Arc::default();
        let source: Source = Arc::new(Mutex::new(Ok("starting".into())));
        let interval = Duration::from_secs_f32(1.0 / poll_hz.clamp(0.5, 20.0)).max(MIN_INTERVAL);

        let (s, st, so) = (shared.clone(), stop.clone(), source.clone());
        let handle =
            thread::Builder::new().name("platomon-collector".into()).spawn(move || run(s, st, so, interval)).ok();

        Self { shared, stop, handle, source }
    }

    /// Latest snapshot, if any has been published yet.
    pub fn latest(&self) -> Option<RawMetrics> {
        self.shared.lock().ok().and_then(|g| g.clone())
    }

    /// Where the metrics come from, or why there are none.
    pub fn source(&self) -> Result<String, String> {
        self.source.lock().map_or_else(|_| Err("the collector stopped".into()), |s| s.clone())
    }

    /// For the stats bar: that there are no metrics (`""`: there are).
    pub fn warning(&self) -> &'static str {
        if self.source().is_err() { " | no metrics daemon" } else { "" }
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

#[cfg(windows)]
fn named() -> Option<String> {
    std::env::var(DAEMON_VAR).ok().filter(|n| platomon_proto::valid_name(n))
}

/// One look at everything there is, for `--list sensors`: the daemon's name,
/// its devices and sources, and a sample.
pub fn probe() -> Result<(String, Catalog, Snapshot), String> {
    #[cfg(windows)]
    return match named() {
        Some(name) => remote::probe(&name, false),
        None => remote::probe(&platomon_proto::pipe::default_name(), true),
    };
    #[cfg(not(windows))]
    local::probe()
}
