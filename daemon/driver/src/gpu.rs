//! The GPUs' own readings:
//! 1. each NVIDIA GPU's: NVML's (cargo feature `nvidia`, loaded at runtime — no link-time
//!    dependency) and its core voltage from NVAPI (Windows);
//! 2. the load of the rest together: Linux sysfs `gpu_busy_percent` (AMD amdgpu, some Intel Xe),
//!    else sysinfo's `Gpus` (Windows PDH GPU engine counters, macOS IOKit, some Linux).
//!
//! Every backend failure degrades to `None`; nothing here may panic the collector.

pub use platomon_proto::metrics::GpuSample;

/// The device the GPUs that aren't told apart are (NVIDIA's have their own).
pub const OTHER: &str = "gpu:0";

/// NVIDIA GPUs' readings.
trait Nvidia {
    fn name(&self) -> &'static str;
    fn sample(&self) -> Vec<GpuSample>;
}

#[cfg(feature = "nvidia")]
mod nvidia {
    use super::{GpuSample, Nvidia};
    use crate::nvapi::NvApi;
    use nvml_wrapper::Nvml;
    use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};

    pub struct Driver {
        nvml: Nvml,
        /// (NVML index, PCI bus, device id, name)
        gpus: Vec<(u32, Option<u32>, String, String)>,
        nvapi: Option<NvApi>,
    }

    impl Driver {
        pub fn new() -> Option<Self> {
            // NVML loads a shared library; guard against any panic inside the wrapper.
            let r = std::panic::catch_unwind(|| {
                let nvml = Nvml::init().ok()?;
                let mut gpus = vec![];
                for i in 0..nvml.device_count().ok()? {
                    let Ok(d) = nvml.device_by_index(i) else { continue };
                    let pci = d.pci_info().ok();
                    let id = pci.as_ref().map_or(format!("gpu:nvidia-n{i}"), |p| format!("gpu:nvidia-{:x}-{:x}-{:x}", p.domain, p.bus, p.device));
                    let name = d.name().map_or("NVIDIA GPU".into(), |n| n.chars().filter(|c| !c.is_control()).take(80).collect());
                    gpus.push((i, pci.map(|p| p.bus), id, name));
                }
                (!gpus.is_empty()).then(|| Self { nvml, gpus, nvapi: NvApi::new() })
            });
            r.ok().flatten()
        }
    }

    impl Nvidia for Driver {
        fn name(&self) -> &'static str {
            if self.nvapi.is_some() { "NVIDIA NVML + NVAPI" } else { "NVIDIA NVML" }
        }

        fn sample(&self) -> Vec<GpuSample> {
            let one = |(i, bus, id, name): &(u32, Option<u32>, String, String)| {
                let d = self.nvml.device_by_index(*i).ok()?;
                // (older cards give some of these only)
                let u = d.utilization_rates().ok();
                let clock = |c: Result<u32, _>| c.ok().filter(|&c| c > 0).map(|c| c as f32);
                Some(GpuSample {
                    id: id.clone(),
                    name: name.clone(),
                    util: u.as_ref().map(|u| (u.gpu as f32).min(100.0)),
                    mem_util: u.map(|u| (u.memory as f32).min(100.0)),
                    temp: d.temperature(TemperatureSensor::Gpu).ok().map(|t| t as f32),
                    clock: clock(d.clock_info(Clock::Graphics)),
                    clock_max: clock(d.max_clock_info(Clock::Graphics)),
                    volt: bus.and_then(|b| self.nvapi.as_ref()?.volt(b)).filter(|v| (0.2..3.0).contains(v)),
                })
            };
            self.gpus.iter().filter_map(one).collect()
        }
    }
}

/// The load of the other GPUs.
enum Rest {
    #[cfg(target_os = "linux")]
    Sysfs(Vec<std::path::PathBuf>),
    Sysinfo(sysinfo::Gpus),
    None,
}

pub struct GpuSampler {
    nvidia: Option<Box<dyn Nvidia>>,
    rest: Rest,
}

#[cfg(target_os = "linux")]
fn try_sysfs() -> Option<Rest> {
    let mut paths = Vec::new();
    let rd = std::fs::read_dir("/sys/class/drm").ok()?;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // card0, card1 ... but not card0-DP-1 connectors
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let p = e.path().join("device").join("gpu_busy_percent");
        if std::fs::read_to_string(&p).ok().and_then(|s| s.trim().parse::<f32>().ok()).is_some() {
            paths.push(p);
        }
    }
    (!paths.is_empty()).then_some(Rest::Sysfs(paths))
}

fn try_sysinfo() -> Option<Rest> {
    let gpus = sysinfo::Gpus::new_with_refreshed_list().ok()?;
    (!gpus.is_empty()).then_some(Rest::Sysinfo(gpus))
}

#[cfg(target_os = "linux")]
fn read_pct(p: &std::path::Path) -> Option<f32> {
    std::fs::read_to_string(p).ok()?.trim().parse::<f32>().ok().map(|v| v.clamp(0.0, 100.0))
}

/// Whether an adapter (its maker, its name) is NVIDIA's.
fn is_nvidia(vendor: Option<&str>, model: Option<&str>) -> bool {
    [vendor, model].into_iter().flatten().any(|s| s.to_ascii_lowercase().contains("nvidia"))
}

/// Whether it is Windows' software renderer.
fn is_software(vendor: Option<&str>) -> bool {
    vendor.is_some_and(|v| v.to_ascii_lowercase().contains("microsoft"))
}

/// The GPUs: NVIDIA's own readings, and the rest together. `loads` is each
/// adapter's as Windows sees it: (it is NVIDIA's, load).
fn combine(mut nvidia: Vec<GpuSample>, loads: &[(bool, f32)], rest_mem: Option<f32>) -> Vec<GpuSample> {
    let most = |of: bool| loads.iter().filter(|l| l.0 == of).map(|l| l.1).reduce(f32::max);
    if nvidia.is_empty() {
        // (not told apart)
        let util = loads.iter().map(|l| l.1).reduce(f32::max);
        return util.map(|_| GpuSample { id: OTHER.into(), name: "GPU".into(), util, mem_util: rest_mem, ..Default::default() }).into_iter().collect();
    }
    // a card too old to give its load to NVML
    if let [only] = &mut nvidia[..]
        && only.util.is_none()
    {
        only.util = most(true);
    }
    if let Some(util) = most(false) {
        nvidia.push(GpuSample { id: OTHER.into(), name: "GPU".into(), util: Some(util), mem_util: rest_mem, ..Default::default() });
    }
    nvidia
}

impl GpuSampler {
    pub fn new() -> Self {
        let nvidia: Option<Box<dyn Nvidia>> = None;
        #[cfg(feature = "nvidia")]
        let nvidia = nvidia.or_else(|| Some(Box::new(nvidia::Driver::new()?) as Box<dyn Nvidia>));
        let rest: Option<Rest> = None;
        #[cfg(target_os = "linux")]
        let rest = rest.or_else(try_sysfs);
        Self { nvidia, rest: rest.or_else(try_sysinfo).unwrap_or(Rest::None) }
    }

    pub fn backend_name(&self) -> String {
        let rest = match self.rest {
            #[cfg(target_os = "linux")]
            Rest::Sysfs(_) => "sysfs",
            Rest::Sysinfo(_) => "sysinfo",
            Rest::None => "none",
        };
        match &self.nvidia {
            Some(n) if rest == "none" => n.name().into(),
            Some(n) => format!("{} + {rest}", n.name()),
            None => rest.into(),
        }
    }

    /// Whether NVIDIA's GPUs give their own readings.
    pub fn nvidia(&self) -> bool {
        self.nvidia.is_some()
    }

    /// Every GPU there is something about.
    pub fn sample(&mut self) -> Vec<GpuSample> {
        let nvidia = self.nvidia.as_ref().map_or(vec![], |n| n.sample());
        match &mut self.rest {
            #[cfg(target_os = "linux")]
            Rest::Sysfs(paths) => {
                let busiest = paths
                    .iter()
                    .filter_map(|p| Some((read_pct(p)?, p.parent().and_then(|d| read_pct(&d.join("mem_busy_percent"))))))
                    .reduce(|a, b| if b.0 > a.0 { b } else { a });
                let loads: Vec<_> = busiest.iter().map(|b| (false, b.0)).collect();
                combine(nvidia, &loads, busiest.and_then(|b| b.1))
            }
            Rest::Sysinfo(gpus) => {
                gpus.refresh(false);
                let loads: Vec<(bool, f32)> = gpus
                    .iter()
                    .filter(|g| nvidia.is_empty() || !is_software(g.vendor()))
                    .filter_map(|g| Some((is_nvidia(g.vendor(), g.model()), g.usage().filter(|u| u.is_finite())?.clamp(0.0, 100.0))))
                    .collect();
                combine(nvidia, &loads, None)
            }
            Rest::None => combine(nvidia, &[], None),
        }
    }
}

impl Default for GpuSampler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nv(id: &str, util: Option<f32>) -> GpuSample {
        GpuSample { id: id.into(), util, temp: Some(50.0), ..Default::default() }
    }

    struct Cards(Vec<GpuSample>);
    impl Nvidia for Cards {
        fn name(&self) -> &'static str {
            "cards"
        }
        fn sample(&self) -> Vec<GpuSample> {
            self.0.clone()
        }
    }

    #[test]
    fn gpus_are_told_apart() {
        let ids = |l: &[GpuSample]| l.iter().map(|g| (g.id.clone(), g.util)).collect::<Vec<_>>();
        // no NVIDIA driver: the busiest, as ever
        assert_eq!(ids(&combine(vec![], &[(false, 10.0), (true, 30.0)], None)), [(OTHER.into(), Some(30.0))]);
        assert!(combine(vec![], &[], None).is_empty());
        // a laptop: its own graphics beside the NVIDIA card, whose load is NVML's
        let both = combine(vec![nv("n", Some(5.0))], &[(false, 40.0), (true, 99.0)], None);
        assert_eq!(ids(&both), [("n".into(), Some(5.0)), (OTHER.into(), Some(40.0))]);
        assert_eq!(both[1].temp, None, "not the other card's");
        // an old card that won't say
        assert_eq!(ids(&combine(vec![nv("n", None)], &[(true, 60.0)], None)), [("n".into(), Some(60.0))]);
        // (of two, which is which isn't known)
        assert_eq!(ids(&combine(vec![nv("a", None), nv("b", None)], &[(true, 60.0)], None)), [("a".into(), None), ("b".into(), None)]);
        assert!(is_nvidia(Some("NVIDIA"), None) && is_nvidia(None, Some("NVIDIA GeForce RTX 3060")) && !is_nvidia(Some("AMD"), Some("Radeon")));
        let s = GpuSampler { nvidia: Some(Box::new(Cards(vec![nv("n", Some(5.0))]))), rest: Rest::None };
        let mut s = s;
        assert_eq!((ids(&s.sample()), s.backend_name(), s.nvidia()), (vec![("n".into(), Some(5.0))], "cards".into(), true));
    }
}
