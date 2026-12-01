//! One sample of a machine's metrics, as platomon takes it in.

/// One reading of every sensor.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SensorSample {
    /// °C
    pub cpu_temp: Option<f32>,
    /// MHz
    pub cpu_clock: Option<f32>,
    /// The CPU's nominal clock, MHz (boost goes past it).
    pub cpu_clock_base: Option<f32>,
    /// Core voltage, V.
    pub cpu_volt: Option<f32>,
    /// °C
    pub gpu_temp: Option<f32>,
    /// Core clock, MHz.
    pub gpu_clock: Option<f32>,
    /// The highest core clock the GPU reports it can reach, MHz.
    pub gpu_clock_max: Option<f32>,
    /// Core voltage, V.
    pub gpu_volt: Option<f32>,
}

impl SensorSample {
    /// Fill every field `self` lacks from `other`.
    pub fn or(self, other: SensorSample) -> SensorSample {
        SensorSample {
            cpu_temp: self.cpu_temp.or(other.cpu_temp),
            cpu_clock: self.cpu_clock.or(other.cpu_clock),
            cpu_clock_base: self.cpu_clock_base.or(other.cpu_clock_base),
            cpu_volt: self.cpu_volt.or(other.cpu_volt),
            gpu_temp: self.gpu_temp.or(other.gpu_temp),
            gpu_clock: self.gpu_clock.or(other.gpu_clock),
            gpu_clock_max: self.gpu_clock_max.or(other.gpu_clock_max),
            gpu_volt: self.gpu_volt.or(other.gpu_volt),
        }
    }
}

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
    /// A disk's temperature, degrees Celsius.
    pub temp: Option<f32>,
}

/// One GPU's readings, each if it gives it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpuSample {
    /// The same from sample to sample.
    pub id: String,
    pub name: String,
    /// Utilisation, and its memory controller's, 0..=100.
    pub util: Option<f32>,
    pub mem_util: Option<f32>,
    /// Core temperature, degrees Celsius.
    pub temp: Option<f32>,
    /// Core clock now and the most it can reach, MHz.
    pub clock: Option<f32>,
    pub clock_max: Option<f32>,
    /// Core voltage, V.
    pub volt: Option<f32>,
}

impl GpuSample {
    /// The busiest (ties, or none saying: the first).
    pub fn busiest(list: &[GpuSample]) -> Option<&GpuSample> {
        let load = |g: &GpuSample| g.util.unwrap_or(-1.0);
        list.iter().reduce(|a, b| if load(b) > load(a) { b } else { a })
    }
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
    pub sensors: SensorSample,
    /// Each GPU, where they are told apart; the single readings above are
    /// the busiest one's, never a mix.
    pub gpus: Vec<GpuSample>,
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
