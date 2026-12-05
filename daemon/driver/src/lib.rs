//! platomon's readings of this machine: CPU, memory, disks, network, GPU and
//! sensors, from whatever the operating system and the GPU's driver give a
//! normal user. The metrics daemon answers from it; on systems that have no
//! daemon yet, platomon samples with it in its own process.

pub mod disk_temp;
pub mod gpu;
#[cfg(any(feature = "nvidia", test))]
mod nvapi;
pub mod sensors;
pub mod system;

pub use platomon_proto::metrics::{GpuSample, IoSample, RawMetrics, self_cpu_system_basis};
pub use platomon_proto::wire;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

/// Sampling more often than this gives no new CPU readings.
pub const MIN_INTERVAL: Duration = sysinfo::MINIMUM_CPU_UPDATE_INTERVAL;
/// Every source, sampled together.
pub struct Sampler {
    sys: system::SystemSampler,
    gpu: Option<gpu::GpuSampler>,
    sensors: Option<sensors::SensorSampler>,
    disk_temps: Option<disk_temp::DiskTemps>,
}

impl Sampler {
    /// `None` when the system's own counters can't be opened at all.
    pub fn new() -> Option<Self> {
        // Construction touches OS APIs; a panic must never take the app down.
        Some(Self {
            sys: catch_unwind(system::SystemSampler::new).ok()?,
            gpu: catch_unwind(gpu::GpuSampler::new).ok(),
            sensors: catch_unwind(sensors::SensorSampler::new).ok(),
            disk_temps: disk_temp::DiskTemps::new(),
        })
    }

    /// Where the GPUs' own readings come from.
    pub fn gpu_backend(&self) -> String {
        self.gpu.as_ref().map_or("none".into(), |g| g.backend_name())
    }

    /// Bring a sample's disk temperatures up to date. Whether every disk
    /// has been looked at.
    pub fn disk_temps(&self, m: &mut RawMetrics) -> bool {
        self.disk_temps.as_ref().is_none_or(|d| {
            d.fill(&mut m.disks);
            d.settled()
        })
    }

    /// The sensor service's disk temperatures, by disk number: for the
    /// disks that give none to a normal user.
    pub fn set_elevated_disk_temps(&self, temps: std::collections::HashMap<u32, f32>) {
        if let Some(d) = &self.disk_temps {
            d.set_elevated(temps);
        }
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
            let own = gpu.as_ref().is_some_and(|g| g.nvidia());
            let gpus = gpu.as_mut().map_or(vec![], |g| g.sample());
            let found = match sensors.as_mut() {
                Some(s) => Found { all: s.sample(), nvidia: s.nvidia_gpu(), other: s.other_gpu() },
                None => Found::default(),
            };
            merge(&mut m, gpus, found, own);
            m
        }));
        let mut m = sampled.unwrap_or_else(|_| {
            // a backend that panicked once is not trusted again
            self.gpu = None;
            self.sensors = None;
            RawMetrics { elapsed, ..RawMetrics::default() }
        });
        self.disk_temps(&mut m);
        m
    }
}

/// The sensors' readings: everything's, and (with `all`'s for the CPU) an
/// NVIDIA GPU's and any other GPU's apart.
#[derive(Default)]
struct Found {
    all: sensors::SensorSample,
    nvidia: sensors::SensorSample,
    other: sensors::SensorSample,
}

/// Put the sensors' readings in `m`, and each GPU's: its own first (more
/// direct than a hardware monitor's), then the sensors' for that make of
/// GPU; with `own`, NVIDIA's GPUs give theirs, so others are told from them.
/// The system sampler's CPU clock is used where the sensors have none.
fn merge(m: &mut RawMetrics, mut gpus: Vec<GpuSample>, found: Found, own: bool) {
    m.sensors = found.all.or(m.sensors);
    if gpus.is_empty() && !own {
        // (a GPU that gives no load may have sensors all the same)
        return;
    }
    let cards = gpus.iter().filter(|g| g.id != gpu::OTHER).count();
    for g in &mut gpus {
        let s = match g.id == gpu::OTHER {
            true if own => found.other,
            true => found.all,
            // (of several, which one the monitor means isn't known)
            false if cards == 1 => found.nvidia,
            false => sensors::SensorSample::default(),
        };
        g.temp = g.temp.or(s.gpu_temp);
        g.clock = g.clock.or(s.gpu_clock);
        g.clock_max = g.clock_max.or(s.gpu_clock_max);
        g.volt = g.volt.or(s.gpu_volt);
    }
    m.gpus = gpus;
    wire::use_busiest(m);
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_gpu_has_its_own_readings() {
        use sensors::SensorSample;
        let s = |t, v| SensorSample { gpu_temp: Some(t), gpu_volt: Some(v), ..Default::default() };
        let found = || Found { all: SensorSample { cpu_temp: Some(50.0), ..s(40.0, 0.9) }, nvidia: s(41.0, 1.0), other: s(40.0, 0.9) };
        let g = |id: &str, util, temp| GpuSample { id: id.into(), util: Some(util), temp, ..Default::default() };
        let start = || RawMetrics { sensors: SensorSample { cpu_clock: Some(3000.0), ..Default::default() }, ..Default::default() };
        let gpu = |m: &RawMetrics| (m.gpu_util, m.sensors.gpu_temp, m.sensors.gpu_volt);

        // one AMD or Intel GPU: the sensors', as ever
        let mut m = start();
        merge(&mut m, vec![g(gpu::OTHER, 10.0, None)], found(), false);
        assert_eq!(gpu(&m), (Some(10.0), Some(40.0), Some(0.9)));
        assert_eq!((m.sensors.cpu_temp, m.sensors.cpu_clock, m.gpus.len()), (Some(50.0), Some(3000.0), 1));
        // sensors only
        let mut m = start();
        merge(&mut m, vec![], found(), false);
        assert_eq!((gpu(&m), m.gpus.len()), ((None, Some(40.0), Some(0.9)), 0));
        // an NVIDIA card: its own first, what it lacks from its monitor's, never the other's
        let mut m = start();
        merge(&mut m, vec![g("gpu:nvidia-1", 80.0, Some(60.0)), g(gpu::OTHER, 5.0, None)], found(), true);
        assert_eq!(gpu(&m), (Some(80.0), Some(60.0), Some(1.0)));
        assert_eq!((m.gpus[1].temp, m.gpus[1].volt), (Some(40.0), Some(0.9)));
        // the other is busier
        let mut m = start();
        merge(&mut m, vec![g("gpu:nvidia-1", 1.0, Some(60.0)), g(gpu::OTHER, 5.0, None)], found(), true);
        assert_eq!(gpu(&m), (Some(5.0), Some(40.0), Some(0.9)));
        // two NVIDIA cards: the monitor's could be either's
        let mut m = start();
        merge(&mut m, vec![g("gpu:nvidia-1", 1.0, Some(60.0)), g("gpu:nvidia-2", 9.0, Some(70.0))], found(), true);
        assert_eq!(gpu(&m), (Some(9.0), Some(70.0), None));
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
