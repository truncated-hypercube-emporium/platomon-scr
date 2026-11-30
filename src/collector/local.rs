//! Sampling in platomon's own process, on systems that have no metrics
//! daemon yet.

use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use platomon_driver::Sampler;
use platomon_proto::{Catalog, Snapshot, Source as From, wire::to_wire};

use super::{Shared, Source, Stop};

const NONE: &str = "this machine's counters can't be read";

pub(super) fn run(shared: Shared, stop: Stop, source: Source, interval: Duration) {
    let sampler = Sampler::new();
    if let Ok(mut s) = source.lock() {
        *s = sampler.as_ref().map(|_| "this machine".to_string()).ok_or(NONE.into());
    }
    let Some(mut sampler) = sampler else { return };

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

pub(super) fn probe() -> Result<(String, Catalog, Snapshot), String> {
    let mut s = Sampler::new().ok_or(NONE)?;
    s.sample(0.25);
    thread::sleep(Duration::from_secs(1));
    let (mut c, readings) = to_wire(&s.sample(1.0));
    let from = |name: String| From { name, working: true, note: String::new() };
    c.sources = vec![from(format!("GPU load: {}", s.gpu_backend())), from(format!("sensors: {}", s.sensor_sources()))];
    Ok(("this machine".into(), c, Snapshot { seq: 1, elapsed: 1.0, catalog: 0, readings }))
}
