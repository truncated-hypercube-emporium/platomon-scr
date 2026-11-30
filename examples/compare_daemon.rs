//! The built-in collector and a metrics daemon, side by side:
//!
//! ```text
//! cargo run --release --example compare_daemon -- NAME [SECONDS]
//! ```
//!
//! Each reading's mean over the time, from both. They sample at different
//! moments, so rates and loads differ a little; a reading only one of them
//! has is marked.

use platomon::collector::{Collector, RawMetrics};
use std::collections::BTreeMap;
use std::time::Duration;

type Means = BTreeMap<String, (f64, u32)>;

fn add(to: &mut Means, m: &RawMetrics) {
    let mut put = |k: &str, v: Option<f64>| {
        if let Some(v) = v {
            let e = to.entry(k.into()).or_default();
            *e = (e.0 + v, e.1 + 1);
        }
    };
    let f = |v: Option<f32>| v.map(f64::from);
    let s = &m.sensors;
    put("cpu load %", f(m.cpu_total));
    put("cpu own %", f(m.cpu_self));
    put("cpu cores", Some(m.cpu_cores.len() as f64));
    let mean = m.cpu_cores.iter().sum::<f32>() / m.cpu_cores.len().max(1) as f32;
    put("cpu core mean %", (!m.cpu_cores.is_empty()).then_some(mean.into()));
    put("cpu temp C", f(s.cpu_temp));
    put("cpu clock MHz", f(s.cpu_clock));
    put("cpu base MHz", f(s.cpu_clock_base));
    put("cpu volt V", f(s.cpu_volt));
    put("mem used GB", m.mem_used.map(|v| v as f64 / 1e9));
    put("mem total GB", m.mem_total.map(|v| v as f64 / 1e9));
    put("gpu load %", f(m.gpu_util));
    put("gpu mem load %", f(m.gpu_mem_util));
    put("gpu temp C", f(s.gpu_temp));
    put("gpu clock MHz", f(s.gpu_clock));
    put("gpu max MHz", f(s.gpu_clock_max));
    put("gpu volt V", f(s.gpu_volt));
    for (k, v) in [("disk read", m.disk_read_bps), ("disk write", m.disk_write_bps), ("net in", m.net_rx_bps), ("net out", m.net_tx_bps)] {
        put(&format!("{k} MB/s"), v.map(|v| v / 1e6));
    }
    put("disks", Some(m.disks.len() as f64));
    put("adapters", Some(m.nics.len() as f64));
}

/// What names the disks and adapters (settings pick them by these).
fn names(m: &RawMetrics) -> Vec<String> {
    let mut v: Vec<String> = m.disks.iter().chain(&m.nics).map(|d| format!("{}|{}", d.name, d.alt.as_deref().unwrap_or(""))).collect();
    v.sort();
    v
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(name) = args.next() else { return eprintln!("compare_daemon NAME [SECONDS]") };
    let seconds = args.next().and_then(|s| s.parse().ok()).unwrap_or(30u64);
    let (here, there) = (Collector::spawn_local(4.0), Collector::spawn_remote(&name, 4.0));
    std::thread::sleep(Duration::from_secs(5));
    let (mut a, mut b) = (Means::new(), Means::new());
    let (mut same_names, mut n) = (0, 0);
    let (mut seq_a, mut seq_b) = (0, 0);
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(seconds) {
        std::thread::sleep(Duration::from_millis(50));
        if let (Some(x), Some(y)) = (here.latest(), there.latest()) {
            if x.seq != seq_a {
                seq_a = x.seq;
                add(&mut a, &x);
                n += 1;
                same_names += u32::from(names(&x) == names(&y));
            }
            if y.seq != seq_b {
                seq_b = y.seq;
                add(&mut b, &y);
            }
        }
    }
    println!("{:<18}{:>14}{:>14}   ({seconds} s; {} and {} samples; {})", "", "built in", "daemon", seq_a, seq_b, there.gpu_backend());
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort();
    keys.dedup();
    let show = |m: &Means, k: &str| m.get(k).map_or("-".to_string(), |v| format!("{:.3}", v.0 / f64::from(v.1)));
    for k in keys {
        let mark = if a.contains_key(k) != b.contains_key(k) { "   ONLY ONE" } else { "" };
        println!("{k:<18}{:>14}{:>14}{mark}", show(&a, k), show(&b, k));
    }
    println!("disk and adapter names alike in {same_names} of {n} samples");
}
