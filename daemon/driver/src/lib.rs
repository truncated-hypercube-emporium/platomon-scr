//! platomon's readings of this machine: CPU, memory, disks, network, GPU and
//! sensors, from whatever the operating system and the GPU's driver give a
//! normal user. The metrics daemon answers from it; until it is the only
//! source, platomon can sample in its own process too.

pub mod gpu;
pub mod sensors;
pub mod system;
pub mod wire;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

/// Sampling more often than this gives no new CPU readings.
pub const MIN_INTERVAL: Duration = sysinfo::MINIMUM_CPU_UPDATE_INTERVAL;
/// Throughput of one disk or network adapter, bytes/s.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IoSample {
    /// Adapter name, or disk name.
    pub name: String,
    /// Alternative name accepted for selection (a disk's mount point).
    pub alt: Option<String>,
    /// read / rx
    pub a_bps: f64,
    /// write / tx
    pub b_bps: f64,
}

impl IoSample {
    /// Case-insensitive match on name or alt, ignoring trailing path separators.
    pub fn matches(&self, want: &str) -> bool {
        let norm = |s: &str| s.trim().trim_end_matches(['\\', '/']).to_ascii_lowercase();
        let w = norm(want);
        !w.is_empty() && (norm(&self.name) == w || self.alt.as_deref().is_some_and(|a| norm(a) == w))
    }
}

/// One raw sample. `None` means "this platform / machine can't provide it".
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawMetrics {
    /// Increments with every published sample.
    pub seq: u64,
    /// Seconds since the previous sample.
    pub elapsed: f64,
    /// System-wide CPU utilisation, 0..=100.
    pub cpu_total: Option<f32>,
    /// This process's CPU utilisation on the same system-wide 0..=100 basis.
    pub cpu_self: Option<f32>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub disk_read_bps: Option<f64>,
    pub disk_write_bps: Option<f64>,
    pub net_rx_bps: Option<f64>,
    pub net_tx_bps: Option<f64>,
    /// 0..=100
    pub gpu_util: Option<f32>,
    /// 0..=100
    pub gpu_mem_util: Option<f32>,
    /// Each logical core's utilisation, 0..=100 (empty when unavailable).
    pub cpu_cores: Vec<f32>,
    /// Temperatures, clocks and voltages.
    pub sensors: sensors::SensorSample,
    /// Per disk (empty when unavailable).
    pub disks: Vec<IoSample>,
    /// Per network adapter, loopback excluded (empty when unavailable).
    pub nics: Vec<IoSample>,
}

/// sysinfo reports a process's CPU as % of one core; convert to the
/// system-wide 0..=100 basis used by global CPU usage.
pub fn self_cpu_system_basis(process_pct: f32, ncpus: usize) -> f32 {
    if !process_pct.is_finite() {
        return 0.0;
    }
    (process_pct / ncpus.max(1) as f32).clamp(0.0, 100.0)
}

/// Every source, sampled together.
pub struct Sampler {
    sys: system::SystemSampler,
    gpu: Option<gpu::GpuSampler>,
    sensors: Option<sensors::SensorSampler>,
}

impl Sampler {
    /// `None` when the system's own counters can't be opened at all.
    pub fn new() -> Option<Self> {
        // Construction touches OS APIs; a panic must never take the app down.
        Some(Self {
            sys: catch_unwind(system::SystemSampler::new).ok()?,
            gpu: catch_unwind(gpu::GpuSampler::new).ok(),
            sensors: catch_unwind(sensors::SensorSampler::new).ok(),
        })
    }

    /// Where the GPU's load comes from.
    pub fn gpu_backend(&self) -> &'static str {
        self.gpu.as_ref().map_or("none", |g| g.backend_name())
    }

    /// Where the sensors' readings come from.
    pub fn sensor_sources(&self) -> String {
        self.sensors.as_ref().map_or("none".into(), |s| s.sources())
    }

    /// One sample, `elapsed` seconds after the last (its `seq` is 0).
    pub fn sample(&mut self, elapsed: f64) -> RawMetrics {
        let (sys, gpu, sensors) = (&mut self.sys, &mut self.gpu, &mut self.sensors);
        let sampled = catch_unwind(AssertUnwindSafe(|| {
            let mut m = sys.sample(elapsed);
            let g = gpu.as_mut().and_then(|g| g.sample());
            if let Some(g) = g {
                m.gpu_util = Some(g.util);
                m.gpu_mem_util = g.mem_util;
            }
            if let Some(s) = sensors.as_mut() {
                m.sensors = merge_sensors(s.sample(), g, &m);
            }
            m
        }));
        sampled.unwrap_or_else(|_| {
            // a backend that panicked once is not trusted again
            self.gpu = None;
            self.sensors = None;
            RawMetrics { elapsed, ..RawMetrics::default() }
        })
    }
}
/// The sensors' readings, with the GPU backend's (NVML: more direct than a
/// hardware monitor's) for the GPU and the system sampler's CPU clock
/// where the sensors have none.
fn merge_sensors(s: sensors::SensorSample, g: Option<gpu::GpuSample>, m: &RawMetrics) -> sensors::SensorSample {
    let mut out = s.or(m.sensors);
    if let Some(g) = g {
        out.gpu_temp = g.temp.or(out.gpu_temp);
        out.gpu_clock = g.clock.or(out.gpu_clock);
        out.gpu_clock_max = g.clock_max.or(out.gpu_clock_max);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_backend_readings_win_for_the_gpu() {
        let s = sensors::SensorSample { gpu_temp: Some(40.0), gpu_volt: Some(0.9), cpu_temp: Some(50.0), ..Default::default() };
        let g = gpu::GpuSample { util: 1.0, mem_util: None, temp: Some(45.0), clock: Some(1500.0), clock_max: None };
        let m = RawMetrics { sensors: sensors::SensorSample { cpu_clock: Some(3000.0), ..Default::default() }, ..Default::default() };
        let r = merge_sensors(s, Some(g), &m);
        assert_eq!((r.gpu_temp, r.gpu_clock, r.gpu_volt, r.cpu_temp, r.cpu_clock), (Some(45.0), Some(1500.0), Some(0.9), Some(50.0), Some(3000.0)));
    }

    #[test]
    fn io_sample_matching() {
        let d = IoSample { name: "Windows".into(), alt: Some(r"C:\".into()), ..Default::default() };
        assert!(d.matches("windows"));
        assert!(d.matches("C:"));
        assert!(d.matches(r"c:\"));
        assert!(!d.matches("D:"));
        assert!(!d.matches(""));
        let n = IoSample { name: "eth0".into(), ..Default::default() };
        assert!(n.matches("ETH0") && !n.matches("eth1"));
    }
}
