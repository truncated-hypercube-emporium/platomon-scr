//! The CPU's temperature and voltage from the sensor service (PawnIO),
//! and the temperatures of disks only it can read, started when needed.
//! Without it they are not available (unless another source has them).

use std::collections::HashMap;
use std::io;
use std::time::{Duration, Instant};

use platomon_driver::sensors::SensorSample;
use platomon_proto::client::Client;
use platomon_proto::pipe::start_service;
use platomon_proto::{Metric, SERVICE_NAME, Source};

/// Every answer within this: it is asked between samples.
const LIMIT: Duration = Duration::from_millis(200);
/// Between tries to reach it: while it starts, and otherwise.
const SOON: Duration = Duration::from_millis(500);
const LATER: Duration = Duration::from_secs(10);

pub struct CpuSensors {
    client: Option<Client>,
    retry: Instant,
    /// Asked Windows to start it, last time it was not there.
    starting: bool,
    /// Why there are no readings ("": there are).
    note: String,
    installed: bool,
    /// Its latest disk temperatures, by disk number.
    disks: HashMap<u32, f32>,
}

impl Default for CpuSensors {
    fn default() -> Self {
        Self { client: None, retry: Instant::now(), starting: false, note: "not asked yet".into(), installed: true, disks: HashMap::new() }
    }
}

impl CpuSensors {
    /// Connect, or have Windows start it.
    fn connect(&mut self) {
        match Client::connect_system(SERVICE_NAME, LIMIT) {
            Ok(c) => {
                self.client = Some(c);
                self.starting = false;
                self.installed = true;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // (asked once per LATER, then looked for again soon)
                let started = if self.starting { Err(io::Error::other("the service doesn't answer")) } else { start_service(SERVICE_NAME) };
                self.starting = started.is_ok();
                self.installed = started.as_ref().err().and_then(io::Error::raw_os_error) != Some(1060);
                self.note = match started {
                    Ok(()) => "starting".into(),
                    Err(_) if !self.installed => "not installed (platomon-service install, as administrator)".into(),
                    Err(e) => e.to_string(),
                };
                self.retry = Instant::now() + if self.starting { SOON } else { LATER };
            }
            Err(e) => {
                self.note = e.to_string();
                self.retry = Instant::now() + LATER;
            }
        }
    }

    /// Put its readings in `s`, over another source's. Whether there were any.
    pub fn add_to(&mut self, s: &mut SensorSample) -> bool {
        if self.client.is_none() && Instant::now() >= self.retry {
            self.connect();
        }
        let Some(c) = &mut self.client else {
            self.disks.clear();
            return false;
        };
        let x = match c.sample() {
            Ok(x) => x,
            Err(e) => {
                self.note = e.to_string();
                self.client = None;
                self.retry = Instant::now() + SOON;
                self.disks.clear();
                return false;
            }
        };
        self.disks = x
            .readings
            .iter()
            .filter(|r| r.metric == Metric::Temp)
            .filter_map(|r| Some((r.device.strip_prefix("physicaldrive")?.parse().ok()?, r.value as f32)))
            .collect();
        for r in x.readings.iter().filter(|r| r.device == "cpu") {
            match r.metric {
                Metric::Temp => s.cpu_temp = Some(r.value as f32),
                Metric::Volt => s.cpu_volt = Some(r.value as f32),
                _ => {}
            }
        }
        if !x.readings.iter().any(|r| r.device == "cpu") {
            // (why, in its own words)
            let why = c.catalog().ok().and_then(|c| c.sources.into_iter().find(|s| !s.working));
            self.note = why.map_or("no readings".into(), |s| s.note.chars().filter(|c| !c.is_control()).take(200).collect());
            return false;
        }
        self.note.clear();
        true
    }

    /// Its latest disk temperatures, by disk number (none without it).
    pub fn disk_temps(&self) -> HashMap<u32, f32> {
        self.disks.clone()
    }

    /// Don't wait to look for it again (`--once`).
    pub fn retry_now(&mut self) {
        self.retry = Instant::now();
    }

    /// Not installed: no use waiting.
    pub fn missing(&self) -> bool {
        !self.installed
    }

    pub fn source(&self) -> Source {
        Source { name: "CPU sensors (PawnIO service)".into(), working: self.note.is_empty(), note: self.note.clone() }
    }
}
