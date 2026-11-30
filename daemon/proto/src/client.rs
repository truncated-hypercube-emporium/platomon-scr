//! The asking side.

use std::io::{self, Read, Write};
use std::time::Duration;

use crate::{Answer, Ask, Body, Catalog, MAX_ANSWER, MAX_REQUEST, Request, Snapshot, VERSION, invalid, read_message, write_message};

/// A connection whose reads give up after a set time.
pub trait Link: Read + Write + Send {
    fn set_limit(&mut self, limit: Duration);
}

/// A connection to a daemon. After an error it is out of step: drop it.
pub struct Client {
    link: Box<dyn Link>,
    limit: Duration,
    next: u32,
    /// What the daemon calls itself, and which run of it this is.
    pub daemon: String,
    pub instance: u64,
}

impl Client {
    /// Connect to this user's daemon called `name`; every answer within
    /// `limit`.
    pub fn connect(name: &str, limit: Duration) -> io::Result<Self> {
        Self::connect_to(name, limit, false)
    }

    /// Connect to a service called `name`: only one the system runs.
    pub fn connect_system(name: &str, limit: Duration) -> io::Result<Self> {
        Self::connect_to(name, limit, true)
    }

    fn connect_to(name: &str, limit: Duration, system: bool) -> io::Result<Self> {
        if !crate::valid_name(name) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a daemon's name"));
        }
        #[cfg(windows)]
        {
            use crate::pipe::{Owner, connect};
            let owner = if system { Owner::System } else { Owner::Me };
            Self::over(Box::new(connect(name, limit, owner)?), limit)
        }
        #[cfg(not(windows))]
        {
            let _ = (limit, system);
            Err(io::Error::new(io::ErrorKind::Unsupported, "no daemon on this system yet"))
        }
    }

    /// Say hello over `link`.
    pub fn over(link: Box<dyn Link>, limit: Duration) -> io::Result<Self> {
        let mut me = Self { link, limit, next: 0, daemon: String::new(), instance: 0 };
        match me.ask(Ask::Hello)? {
            Body::Hello { version: VERSION, daemon, instance } => {
                // (shown to the user: short and printable)
                me.daemon = daemon.chars().filter(|c| !c.is_control()).take(64).collect();
                me.instance = instance;
                Ok(me)
            }
            Body::Hello { version, .. } => Err(invalid(format!("the daemon speaks protocol {version}, this is {VERSION}"))),
            _ => Err(invalid("not a daemon")),
        }
    }

    fn ask(&mut self, ask: Ask) -> io::Result<Body> {
        self.next = self.next.wrapping_add(1);
        self.link.set_limit(self.limit);
        write_message(&mut self.link, &Request { v: VERSION, id: self.next, ask }, MAX_REQUEST)?;
        let bytes = read_message(&mut self.link, MAX_ANSWER)?.ok_or(io::ErrorKind::UnexpectedEof)?;
        let a: Answer = serde_json::from_slice(&bytes).map_err(invalid)?;
        match a.body {
            Body::Error { message } => Err(io::Error::other(message.chars().filter(|c| !c.is_control()).take(200).collect::<String>())),
            body if a.id == self.next => Ok(body),
            _ => Err(invalid("an answer to something else")),
        }
    }

    pub fn catalog(&mut self) -> io::Result<Catalog> {
        match self.ask(Ask::Catalog)? {
            Body::Catalog(c) => Ok(c),
            _ => Err(invalid("not a catalog")),
        }
    }

    /// The daemon's latest sample, implausible readings left out.
    pub fn sample(&mut self) -> io::Result<Snapshot> {
        match self.ask(Ask::Sample { kinds: vec![] })? {
            Body::Sample(mut s) => {
                s.readings.retain(|r| r.metric.plausible(r.value));
                s.elapsed = if s.elapsed.is_finite() { s.elapsed.clamp(1e-3, 60.0) } else { 1.0 };
                Ok(s)
            }
            _ => Err(invalid("not a sample")),
        }
    }
}
