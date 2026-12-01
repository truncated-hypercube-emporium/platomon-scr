//! [`RawMetrics`] to and from the daemon protocol's catalog and readings.

use std::collections::HashMap;

use crate::{Catalog, Device, Kind, Metric, Reading};

use crate::metrics::{GpuSample, IoSample, RawMetrics};

/// More logical processors, disks or adapters than this are not believed.
const MAX_DEVICES: usize = 1024;

/// A sample as a catalog (its `rev` 0) and readings.
pub fn to_wire(m: &RawMetrics) -> (Catalog, Vec<Reading>) {
    let mut devices: Vec<Device> = Vec::new();
    let mut readings = Vec::new();
    let mut put = |id: &str, kind, name: &str, alt: Option<&str>, values: &[(Metric, Option<f64>)]| {
        if values.iter().all(|v| v.1.is_none()) {
            return;
        }
        devices.push(Device { id: id.into(), kind, name: name.into(), alt: alt.map(Into::into) });
        for &(metric, v) in values {
            readings.extend(v.map(|value| Reading { device: id.into(), metric, value }));
        }
    };
    let f = |v: Option<f32>| v.map(f64::from);
    let s = &m.sensors;
    put(
        "cpu",
        Kind::Cpu,
        "CPU",
        None,
        &[
            (Metric::Load, f(m.cpu_total)),
            (Metric::Temp, f(s.cpu_temp)),
            (Metric::Clock, f(s.cpu_clock)),
            (Metric::ClockBase, f(s.cpu_clock_base)),
            (Metric::Volt, f(s.cpu_volt)),
        ],
    );
    for (n, &c) in m.cpu_cores.iter().enumerate() {
        put(&format!("cpu:{n}"), Kind::Core, &n.to_string(), None, &[(Metric::Load, Some(c.into()))]);
    }
    put(
        "mem",
        Kind::Memory,
        "Memory",
        None,
        &[(Metric::Used, m.mem_used.map(|v| v as f64)), (Metric::Total, m.mem_total.map(|v| v as f64))],
    );
    put("disk:*", Kind::AllDisks, "All disks", None, &[(Metric::RateIn, m.disk_read_bps), (Metric::RateOut, m.disk_write_bps)]);
    put("net:*", Kind::AllNets, "All adapters", None, &[(Metric::RateIn, m.net_rx_bps), (Metric::RateOut, m.net_tx_bps)]);
    for (list, kind, what) in [(&m.disks, Kind::Disk, "disk"), (&m.nics, Kind::Net, "net")] {
        for d in list {
            // (disks can share a name; not a mount point too)
            let id = format!("{what}:{}{}", d.name, d.alt.as_ref().map_or(String::new(), |a| format!("@{a}")));
            put(&id, kind, &d.name, d.alt.as_deref(), &[(Metric::RateIn, Some(d.a_bps)), (Metric::RateOut, Some(d.b_bps)), (Metric::Temp, f(d.temp))]);
        }
    }
    let only = [GpuSample {
        id: "gpu:0".into(),
        name: "GPU".into(),
        util: m.gpu_util,
        mem_util: m.gpu_mem_util,
        temp: s.gpu_temp,
        clock: s.gpu_clock,
        clock_max: s.gpu_clock_max,
        volt: s.gpu_volt,
    }];
    for g in if m.gpus.is_empty() { &only[..] } else { &m.gpus } {
        put(
            &g.id,
            Kind::Gpu,
            &g.name,
            None,
            &[
                (Metric::Load, f(g.util)),
                (Metric::MemLoad, f(g.mem_util)),
                (Metric::Temp, f(g.temp)),
                (Metric::Clock, f(g.clock)),
                (Metric::ClockMax, f(g.clock_max)),
                (Metric::Volt, f(g.volt)),
            ],
        );
    }
    (Catalog { rev: 0, devices, sources: vec![] }, readings)
}

/// A daemon's readings as a sample (`seq`, `elapsed` and `cpu_self` are the
/// caller's). Readings of devices not in the catalog are left out. With
/// several GPUs, the busiest one's readings, never a mix (and each one's in
/// `gpus`).
pub fn from_wire(c: &Catalog, readings: &[Reading]) -> RawMetrics {
    let mut of: HashMap<&str, HashMap<Metric, f64>> = HashMap::new();
    for r in readings.iter().filter(|r| r.metric.plausible(r.value)) {
        of.entry(&r.device).or_default().insert(r.metric, r.value);
    }
    let get = |d: &Device, m: Metric| of.get(d.id.as_str()).and_then(|v| v.get(&m)).copied();
    let get32 = |d: &Device, m: Metric| get(d, m).map(|v| v as f32);
    let kind = |k: Kind| c.devices.iter().filter(move |d| d.kind == k).take(MAX_DEVICES);

    let mut m = RawMetrics::default();
    if let Some(d) = kind(Kind::Cpu).next() {
        m.cpu_total = get32(d, Metric::Load);
        m.sensors.cpu_temp = get32(d, Metric::Temp);
        m.sensors.cpu_clock = get32(d, Metric::Clock);
        m.sensors.cpu_clock_base = get32(d, Metric::ClockBase);
        m.sensors.cpu_volt = get32(d, Metric::Volt);
    }
    // the cores by number (one without a reading is idle, not left out: the
    // others keep their numbers)
    for d in kind(Kind::Core) {
        if let (Some(n), Some(v)) = (d.name.parse::<usize>().ok().filter(|&n| n < MAX_DEVICES), get32(d, Metric::Load)) {
            if m.cpu_cores.len() <= n {
                m.cpu_cores.resize(n + 1, 0.0);
            }
            m.cpu_cores[n] = v;
        }
    }
    if let Some(d) = kind(Kind::Memory).next() {
        m.mem_total = get(d, Metric::Total).map(|v| v as u64);
        m.mem_used = get(d, Metric::Used).map(|v| v as u64);
    }
    let io = |k: Kind| -> Vec<IoSample> {
        let one = |d: &Device| {
            let (a, b) = (get(d, Metric::RateIn), get(d, Metric::RateOut));
            (a.is_some() || b.is_some()).then(|| IoSample {
                name: d.name.clone(),
                alt: d.alt.clone(),
                a_bps: a.unwrap_or(0.0),
                b_bps: b.unwrap_or(0.0),
                temp: get32(d, Metric::Temp),
            })
        };
        kind(k).filter_map(one).collect()
    };
    m.disks = io(Kind::Disk);
    m.nics = io(Kind::Net);
    // the daemon's own total, else the sum
    let total = |k: Kind, each: &[IoSample]| match io(k).into_iter().next() {
        Some(t) => Some((t.a_bps, t.b_bps)),
        None if each.is_empty() => None,
        None => Some((each.iter().map(|d| d.a_bps).sum(), each.iter().map(|d| d.b_bps).sum())),
    };
    (m.disk_read_bps, m.disk_write_bps) = total(Kind::AllDisks, &m.disks).unzip();
    (m.net_rx_bps, m.net_tx_bps) = total(Kind::AllNets, &m.nics).unzip();
    m.gpus = kind(Kind::Gpu)
        .map(|d| GpuSample {
            id: d.id.clone(),
            name: d.name.clone(),
            util: get32(d, Metric::Load),
            mem_util: get32(d, Metric::MemLoad),
            temp: get32(d, Metric::Temp),
            clock: get32(d, Metric::Clock),
            clock_max: get32(d, Metric::ClockMax),
            volt: get32(d, Metric::Volt),
        })
        .collect();
    use_busiest(&mut m);
    m
}

/// Make the single GPU readings the busiest GPU's.
pub fn use_busiest(m: &mut RawMetrics) {
    let Some(g) = GpuSample::busiest(&m.gpus) else { return };
    m.gpu_util = g.util;
    m.gpu_mem_util = g.mem_util;
    m.sensors.gpu_temp = g.temp;
    m.sensors.gpu_clock = g.clock;
    m.sensors.gpu_clock_max = g.clock_max;
    m.sensors.gpu_volt = g.volt;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::SensorSample;

    fn full() -> RawMetrics {
        let io = |name: &str, alt: Option<&str>, a, b, temp| IoSample { name: name.into(), alt: alt.map(Into::into), a_bps: a, b_bps: b, temp };
        RawMetrics {
            cpu_total: Some(37.5),
            cpu_cores: vec![10.0, 0.0, 99.5],
            mem_used: Some(6_000_000_001),
            mem_total: Some(68_612_644_864),
            disk_read_bps: Some(3.0),
            disk_write_bps: Some(7.0),
            net_rx_bps: Some(5.0),
            net_tx_bps: Some(6.0),
            gpu_util: Some(50.0),
            gpu_mem_util: Some(20.0),
            sensors: SensorSample {
                cpu_temp: Some(52.0),
                cpu_clock: Some(3987.0),
                cpu_clock_base: Some(3000.0),
                cpu_volt: Some(1.125),
                gpu_temp: Some(49.0),
                gpu_clock: Some(785.0),
                gpu_clock_max: Some(2000.0),
                gpu_volt: Some(0.75),
            },
            // two disks of one name
            disks: vec![io("Data", Some("C:\\"), 1.0, 3.0, Some(44.0)), io("Data", Some("D:\\"), 2.0, 4.0, None)],
            nics: vec![io("Ethernet", None, 5.0, 6.0, None)],
            ..RawMetrics::default()
        }
    }

    #[test]
    fn samples_survive_the_trip() {
        let m = full();
        let (c, r) = to_wire(&m);
        let back = from_wire(&c, &r);
        assert_eq!((back.gpus.len(), back.gpus[0].util), (1, Some(50.0)));
        assert_eq!(RawMetrics { gpus: vec![], ..back }, m);
        // several GPUs: each one's, and the busiest one's
        let g = |id: &str, util, temp| GpuSample { id: id.into(), name: id.into(), util, temp, ..Default::default() };
        let mut two = RawMetrics { gpus: vec![g("a", Some(5.0), Some(70.0)), g("b", Some(80.0), None), g("c", None, Some(30.0))], ..full() };
        let (c, r) = to_wire(&two);
        use_busiest(&mut two);
        assert_eq!((two.gpu_util, two.sensors.gpu_temp, two.sensors.gpu_volt), (Some(80.0), None, None));
        assert_eq!(from_wire(&c, &r), two);
        // and what isn't available stays so
        let (c, r) = to_wire(&RawMetrics::default());
        assert!(c.devices.is_empty() && r.is_empty());
        assert_eq!(from_wire(&c, &r), RawMetrics::default());
    }

    #[test]
    fn odd_answers_are_read_safely() {
        let dev = |id: &str, kind, name: &str| Device { id: id.into(), kind, name: name.into(), alt: None };
        let r = |d: &str, metric, value| Reading { device: d.into(), metric, value };
        let c = Catalog {
            rev: 1,
            devices: vec![
                dev("g0", Kind::Gpu, "first"),
                dev("g1", Kind::Gpu, "second"),
                dev("c", Kind::Core, "4000000000"),
                dev("c3", Kind::Core, "3"),
                dev("d", Kind::Disk, "D"),
                dev("x", Kind::Unknown, "?"),
            ],
            sources: vec![],
        };
        let m = from_wire(
            &c,
            &[
                r("g0", Metric::Load, 10.0),
                r("g0", Metric::Temp, 80.0),
                r("g1", Metric::Load, 60.0),
                r("c", Metric::Load, 5.0),
                r("c3", Metric::Load, 5.0),
                r("d", Metric::RateIn, 8.0),
                r("nowhere", Metric::Load, 1.0),
                r("x", Metric::Unknown, 1.0),
                r("g1", Metric::Volt, f64::INFINITY),
            ],
        );
        assert_eq!((m.gpu_util, m.sensors.gpu_temp, m.sensors.gpu_volt), (Some(60.0), None, None), "the busiest GPU's only, no mix");
        assert_eq!(m.cpu_cores, [0.0, 0.0, 0.0, 5.0], "an absurd core is ignored");
        assert_eq!((m.disk_read_bps, m.disk_write_bps), (Some(8.0), Some(0.0)), "no total: the sum");
    }
}
