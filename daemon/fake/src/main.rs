//! A metrics daemon for testing platomon without hardware:
//!
//! ```text
//! platomon-fake-daemon [--name NAME] [--play FILE] [--fail HOW]
//! ```
//!
//! It plays waves, or a recording (`--play`, made by the `record_metrics`
//! example: a catalog, then a snapshot a line), over and over. `--fail`
//! misbehaves instead: `silent` (never answers), `garbage`, `drop` (hangs
//! up) or `stall` (the same sample forever).

#[cfg(not(windows))]
fn main() {
    eprintln!("the fake daemon runs on Windows only for now");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    if let Err(e) = fake::run(std::env::args().skip(1).collect()) {
        eprintln!("platomon-fake-daemon: {e}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod fake {
    use std::f64::consts::TAU;
    use std::io::Write;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant, SystemTime};

    use platomon_proto::pipe::{Listener, default_name, serve};
    use platomon_proto::{Catalog, Device, Kind, Metric, Provider, Reading, Snapshot, Source};

    /// Samples a second.
    const HZ: f64 = 4.0;
    const CORES: usize = 8;

    struct Fake {
        start: Instant,
        instance: u64,
        stall: bool,
        catalog: Catalog,
        /// Played in turn (empty: waves).
        recording: Vec<Snapshot>,
    }

    fn device(id: &str, kind: Kind, name: &str, alt: Option<&str>) -> Device {
        Device { id: id.into(), kind, name: name.into(), alt: alt.map(Into::into) }
    }

    fn wave_catalog() -> Catalog {
        let mut devices = vec![
            device("cpu", Kind::Cpu, "Fake CPU", None),
            device("mem", Kind::Memory, "Memory", None),
            device("disk:*", Kind::AllDisks, "All disks", None),
            device("disk:a", Kind::Disk, "Disk A", Some("A:\\")),
            device("disk:b", Kind::Disk, "Disk B", Some("B:\\")),
            device("net:*", Kind::AllNets, "All adapters", None),
            device("net:wired", Kind::Net, "Wired", None),
            device("net:radio", Kind::Net, "Radio", None),
            device("gpu:0", Kind::Gpu, "Fake GPU", None),
            device("gpu:1", Kind::Gpu, "Fake second GPU", None),
        ];
        devices.extend((0..CORES).map(|n| device(&format!("cpu:{n}"), Kind::Core, &n.to_string(), None)));
        Catalog { rev: 1, devices, sources: vec![Source { name: "waves".into(), working: true, note: String::new() }] }
    }

    /// Every reading at `t` seconds: slow sines, each with a period of its own.
    fn waves(t: f64) -> Vec<Reading> {
        let w = |period: f64, phase: f64| 0.5 - 0.5 * (TAU * (t / period + phase)).cos();
        let mut out = Vec::new();
        let mut put = |device: &str, metric, value| out.push(Reading { device: device.into(), metric, value });
        let cpu = w(20.0, 0.0);
        put("cpu", Metric::Load, 5.0 + 90.0 * cpu);
        put("cpu", Metric::Temp, 35.0 + 50.0 * cpu);
        put("cpu", Metric::Clock, 1200.0 + 3000.0 * cpu);
        put("cpu", Metric::ClockBase, 3000.0);
        put("cpu", Metric::Volt, 0.8 + 0.4 * cpu);
        for n in 0..CORES {
            put(&format!("cpu:{n}"), Metric::Load, 100.0 * w(8.0 + n as f64, n as f64 / CORES as f64));
        }
        put("mem", Metric::Total, 16e9);
        put("mem", Metric::Used, 3e9 + 11e9 * w(40.0, 0.2));
        let d = [200e6 * w(12.0, 0.0), 80e6 * w(9.0, 0.3), 30e6 * w(25.0, 0.5), 60e6 * w(7.0, 0.1)];
        for (id, r, wr) in [("disk:a", d[0], d[1]), ("disk:b", d[2], d[3]), ("disk:*", d[0] + d[2], d[1] + d[3])] {
            put(id, Metric::RateIn, r);
            put(id, Metric::RateOut, wr);
        }
        put("disk:a", Metric::Temp, 30.0 + 40.0 * w(30.0, 0.0));
        put("disk:b", Metric::Temp, 30.0 + 15.0 * w(50.0, 0.5));
        let n = [90e6 * w(15.0, 0.4), 9e6 * w(6.0, 0.0), 20e6 * w(11.0, 0.7), 4e6 * w(10.0, 0.2)];
        for (id, r, tx) in [("net:wired", n[0], n[1]), ("net:radio", n[2], n[3]), ("net:*", n[0] + n[2], n[1] + n[3])] {
            put(id, Metric::RateIn, r);
            put(id, Metric::RateOut, tx);
        }
        for (id, g) in [("gpu:0", w(30.0, 0.5)), ("gpu:1", 0.3 * w(13.0, 0.0))] {
            put(id, Metric::Load, 100.0 * g);
            put(id, Metric::Temp, 40.0 + 40.0 * g);
            put(id, Metric::Clock, 500.0 + 1500.0 * g);
            put(id, Metric::ClockMax, 2000.0);
            put(id, Metric::Volt, 0.7 + 0.4 * g);
        }
        out
    }

    impl Provider for Fake {
        fn name(&self) -> String {
            "fake".into()
        }
        fn instance(&self) -> u64 {
            self.instance
        }
        fn catalog(&self) -> Catalog {
            self.catalog.clone()
        }
        fn snapshot(&self) -> Snapshot {
            let seq = if self.stall { 1 } else { 1 + (self.start.elapsed().as_secs_f64() * HZ) as u64 };
            if self.recording.is_empty() {
                return Snapshot { seq, elapsed: 1.0 / HZ, catalog: self.catalog.rev, readings: waves(seq as f64 / HZ) };
            }
            let s = &self.recording[(seq - 1) as usize % self.recording.len()];
            Snapshot { seq, elapsed: 1.0 / HZ, catalog: self.catalog.rev, readings: s.readings.clone() }
        }
    }

    fn load(file: &str) -> Result<(Catalog, Vec<Snapshot>), String> {
        let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
        let mut lines = text.lines();
        let catalog = serde_json::from_str(lines.next().unwrap_or("")).map_err(|e| format!("{file}: no catalog: {e}"))?;
        let all: Result<Vec<Snapshot>, _> = lines.map(serde_json::from_str).collect();
        let all = all.map_err(|e| format!("{file}: {e}"))?;
        if all.is_empty() { Err(format!("{file}: no samples")) } else { Ok((catalog, all)) }
    }

    pub fn run(args: Vec<String>) -> Result<(), String> {
        let (mut name, mut play, mut fail) = (default_name(), None, String::new());
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            let mut value = || it.next().ok_or(format!("{a} needs a value"));
            match a.as_str() {
                "--name" => name = value()?,
                "--play" => play = Some(value()?),
                "--fail" => fail = value()?,
                _ => return Err(format!("unknown argument '{a}' (--name, --play, --fail)")),
            }
        }
        let (catalog, recording) = match play {
            Some(f) => load(&f)?,
            None => (wave_catalog(), vec![]),
        };
        let mut l = Listener::bind(&name).map_err(|e| format!("{name}: {e}"))?;
        println!("{name}: ready");
        match fail.as_str() {
            "" | "stall" => {}
            "silent" => {
                let mut held = Vec::new();
                loop {
                    held.extend(l.accept().ok());
                    // keep the latest few, so new clients still get in
                    if held.len() > 4 {
                        held.remove(0);
                    }
                }
            }
            "garbage" => loop {
                if let Ok(mut c) = l.accept() {
                    let _ = c.write_all(b"\x05\0\0\0{{{{{\xff\xff\xff\xff");
                    std::thread::sleep(Duration::from_millis(300));
                }
            },
            "drop" => loop {
                drop(l.accept());
            },
            other => return Err(format!("unknown failure '{other}' (silent, garbage, drop, stall)")),
        }
        let instance = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        let p = Fake { start: Instant::now(), instance, stall: fail == "stall", catalog, recording };
        serve(l, Arc::new(p), Arc::new(AtomicBool::new(false))).map_err(|e| e.to_string())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn waves_are_plausible_and_in_the_catalog() {
            let c = wave_catalog();
            for k in 0..500 {
                for r in waves(k as f64 * 0.37) {
                    assert!(r.metric.plausible(r.value), "{r:?}");
                    assert!(c.devices.iter().any(|d| d.id == r.device), "{r:?}");
                }
            }
        }

        #[test]
        fn the_recorded_sample_loads() {
            let (c, all) = load(concat!(env!("CARGO_MANIFEST_DIR"), "/samples/desktop.jsonl")).unwrap();
            assert!(all.len() > 10);
            for r in all.iter().flat_map(|s| &s.readings) {
                assert!(c.devices.iter().any(|d| d.id == r.device) && r.metric.plausible(r.value), "{r:?}");
            }
        }
    }
}
