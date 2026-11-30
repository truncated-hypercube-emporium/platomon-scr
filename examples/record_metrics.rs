//! Record this machine's metrics for the fake daemon to play:
//!
//! ```text
//! cargo run --release --example record_metrics -- FILE [SECONDS]
//! ```
//!
//! Disks and adapters are renamed (`Disk 1`, `Adapter 1`, ...) and the CPU
//! and GPU have generic names, so a recording says nothing about the machine
//! but its readings.

use platomon::collector::{Collector, wire::to_wire};
use platomon_proto::Snapshot;
use std::time::Duration;

fn line(v: &impl serde::Serialize) -> String {
    serde_json::to_string(v).expect("plain data") + "\n"
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(file) = args.next() else { return eprintln!("record_metrics FILE [SECONDS]") };
    let seconds = args.next().and_then(|s| s.parse().ok()).unwrap_or(40u64);
    let c = Collector::spawn(4.0);
    let mut all = Vec::new();
    for _ in 0..seconds {
        std::thread::sleep(Duration::from_secs(1));
        let Some(mut m) = c.latest() else { continue };
        for (list, what) in [(&mut m.disks, "Disk"), (&mut m.nics, "Adapter")] {
            for (i, d) in list.iter_mut().enumerate() {
                d.name = format!("{what} {}", i + 1);
                d.alt = None;
            }
        }
        all.push((m.elapsed, to_wire(&m)));
    }
    // the fullest catalog (the first samples lack the rates)
    let catalog = all.iter().map(|(_, w)| &w.0).max_by_key(|c| c.devices.len()).cloned().unwrap_or_default();
    let mut out = line(&catalog);
    for (k, (elapsed, (_, readings))) in all.into_iter().enumerate() {
        out += &line(&Snapshot { seq: k as u64 + 1, elapsed, catalog: 0, readings });
    }
    std::fs::write(&file, out).expect("write the recording");
    println!("{file}: {seconds} s, {} devices", catalog.devices.len());
}
