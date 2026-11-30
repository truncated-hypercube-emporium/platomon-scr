//! The measured core voltage, from the motherboard's monitoring chip, on
//! boards known well enough: which of the chip's inputs it is differs from
//! board to board, so on any other there is no reading (and no port is
//! touched at all).
//!
//! Reading the chip means writing to its ports. All that is ever written:
//! its enter and exit sequences, the selection of its devices (once, when
//! the service starts), and then, for each reading, which register to look
//! at and the bank it is in, which is put back. Every access is made holding
//! the mutex monitoring programs share. A chip that is locked, or not the
//! one expected, is left alone.

use std::time::{Duration, Instant};

/// Wait this long for other monitoring programs.
pub const BUS_WAIT: Duration = Duration::from_millis(60);
/// While they keep the bus busy, the last reading holds this long.
const HOLD: Duration = Duration::from_secs(2);

/// What the chip is reached through (PawnIO's LpcIO module).
pub trait Ports: Send {
    /// Read and write a port, one of the chip's only.
    fn inb(&self, port: u16) -> Result<u8, String>;
    fn outb(&self, port: u16, value: u8) -> Result<(), String>;
    /// Use the chip at this slot (0: ports 2E and 2F, 1: 4E and 4F).
    fn select_slot(&self, slot: u8) -> Result<(), String>;
    /// Learn the chip's own ports (while its configuration is entered).
    fn find_ports(&self) -> Result<(), String>;
    /// Read and write the chip's configuration.
    fn config(&self, reg: u8) -> Result<u8, String>;
    fn set_config(&self, reg: u8, value: u8) -> Result<(), String>;
}

/// Why there is no reading.
#[derive(Debug, Clone, PartialEq)]
pub enum Trouble {
    /// Other programs use the chip just now: ask again.
    Busy,
    /// Something is wrong with it: leave it alone for a while.
    Wrong(String),
}

impl From<String> for Trouble {
    fn from(e: String) -> Self {
        Trouble::Wrong(e)
    }
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trouble::Busy => f.write_str("another monitoring program is using the chip"),
            Trouble::Wrong(e) => f.write_str(e),
        }
    }
}

/// The mutex monitoring programs share for these ports.
pub trait Bus: Send {
    /// Run `f` holding it.
    fn hold(&self, f: &mut dyn FnMut() -> Result<(), Trouble>) -> Result<(), Trouble>;
}

/// A motherboard and where its core voltage is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Board {
    /// In its product name.
    pub product: &'static str,
    pub slot: u8,
    /// The chip's id and revision.
    pub chip: [u8; 2],
    /// The register of the input the core voltage is on: bank and number.
    pub input: (u8, u8),
    /// Volts a step.
    pub step: f64,
}

/// Boards this was tried on.
pub const BOARDS: [Board; 1] = [
    // MSI X99A RAIDER: Nuvoton NCT6792D, input 10 (input 0 is VCCIN)
    Board { product: "(MS-7885)", slot: 1, chip: [0xC9, 0x11], input: (4, 0x8A), step: 0.008 },
];

/// The board with this product name, if it is known.
pub fn board(product: &str) -> Option<Board> {
    BOARDS.into_iter().find(|b| product.contains(b.product))
}

const CHIP_ID: u8 = 0x20;
const CHIP_REVISION: u8 = 0x21;
const DEVICE: u8 = 0x07;
const MONITOR: u8 = 0x0B;
const BASE: u8 = 0x60;
/// The monitor's ports: which register, and what is in it.
const INDEX: u16 = 5;
const DATA: u16 = 6;
const BANK: u8 = 0x4E;
/// Nuvoton's vendor code: its halves in two banks.
const VENDOR: u8 = 0x4F;
const VENDOR_ID: [(u8, u8); 2] = [(0x80, 0x5C), (0x00, 0xA3)];

pub struct Vcore {
    ports: Box<dyn Ports>,
    bus: Box<dyn Bus>,
    board: Board,
    base: u16,
    last: Option<(f64, Instant)>,
}

impl Vcore {
    /// Find the chip `board` should have, and make sure it is that one.
    pub fn open(ports: Box<dyn Ports>, bus: Box<dyn Bus>, board: Board) -> Result<Self, Trouble> {
        let mut base = 0u16;
        bus.hold(&mut || {
            let port = if board.slot == 0 { 0x2E } else { 0x4E };
            ports.select_slot(board.slot)?;
            ports.outb(port, 0x87)?;
            let found = ports.outb(port, 0x87).and_then(|_| {
                let id = [ports.config(CHIP_ID)?, ports.config(CHIP_REVISION)?];
                if id != board.chip {
                    return Err(format!("chip {:02X}{:02X} is not the board's", id[0], id[1]));
                }
                ports.find_ports()?;
                ports.set_config(DEVICE, MONITOR)?;
                let word = || Ok::<u16, String>(u16::from_be_bytes([ports.config(BASE)?, ports.config(BASE + 1)?]));
                let (a, b) = (word()?, word()?);
                (a == b && a >= 0x100 && a & 7 == 0 && a < 0xFFF8).then_some(a).ok_or(format!("no monitor ports ({a:04X}, {b:04X})"))
            });
            // (its configuration is always left)
            ports.outb(port, 0xAA)?;
            base = found?;
            Ok(())
        })?;
        let mut me = Self { ports, bus, board, base, last: None };
        me.read_now().map(|_| me)
    }

    fn at(&self, reg: u8) -> Result<u8, String> {
        self.ports.outb(self.base + INDEX, reg)?;
        self.ports.inb(self.base + DATA)
    }

    fn set_bank(&self, bank: u8) -> Result<(), String> {
        self.ports.outb(self.base + INDEX, BANK)?;
        // the only thing ever written to the data port
        self.ports.outb(self.base + DATA, bank)
    }

    /// A register's value, if nobody changed the bank meanwhile.
    fn register(&self, bank: u8, reg: u8) -> Result<u8, Trouble> {
        self.set_bank(bank)?;
        let v = self.at(reg)?;
        if self.at(BANK)? == bank { Ok(v) } else { Err(Trouble::Busy) }
    }

    /// The voltage now (the chip checked again along the way).
    fn read_now(&mut self) -> Result<f64, Trouble> {
        let mut raw = 0u8;
        self.bus.hold(&mut || {
            let before = self.at(BANK)?;
            let read = || {
                for (bank, id) in VENDOR_ID {
                    if self.register(bank, VENDOR)? != id {
                        return Err(Trouble::Wrong("the monitoring chip doesn't answer (locked?)".into()));
                    }
                }
                self.register(self.board.input.0, self.board.input.1)
            };
            let got = read();
            self.set_bank(before)?;
            raw = got?;
            Ok(())
        })?;
        // (all bits alike: nothing there)
        if raw == 0 || raw == 0xFF {
            return Err(Trouble::Wrong("no voltage on the input".into()));
        }
        let v = f64::from(raw) * self.board.step;
        self.last = Some((v, Instant::now()));
        Ok(v)
    }

    /// The voltage: now, or (while the chip is busy) a moment ago.
    pub fn read(&mut self) -> Result<f64, Trouble> {
        match (self.read_now(), self.last) {
            (Ok(v), _) => Ok(v),
            (Err(Trouble::Busy), Some((v, t))) if t.elapsed() < HOLD => Ok(v),
            (Err(e), _) => Err(e),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A simulated NCT6792D, which fails the test on any write but those
    /// the module says it makes.
    pub struct Chip {
        pub id: [u8; 2],
        pub base: u16,
        pub vendor: [u8; 2],
        pub vcore: u8,
        /// Someone else changes the bank after this many data reads.
        pub meddle: Option<u32>,
        index: u8,
        pub bank: u8,
        entered: u8,
        found: bool,
        device: u8,
        slot: Option<u8>,
        pub writes: u32,
        reads: u32,
        pub busy: bool,
        held: bool,
    }

    impl Chip {
        pub fn new() -> Self {
            Self {
                id: [0xC9, 0x11],
                base: 0x0A10,
                vendor: [0x5C, 0xA3],
                vcore: 112,
                meddle: None,
                index: 0,
                bank: 2,
                entered: 0,
                found: false,
                device: 0,
                slot: None,
                writes: 0,
                reads: 0,
                busy: false,
                held: false,
            }
        }
    }

    #[derive(Clone)]
    pub struct Sim(pub Arc<Mutex<Chip>>);

    impl Sim {
        pub fn new(c: Chip) -> Self {
            Self(Arc::new(Mutex::new(c)))
        }
        fn chip(&self) -> std::sync::MutexGuard<'_, Chip> {
            self.0.lock().unwrap_or_else(|e| e.into_inner())
        }
    }

    impl Ports for Sim {
        fn inb(&self, port: u16) -> Result<u8, String> {
            let mut c = self.chip();
            assert!(c.held, "a port read without the mutex");
            assert!(c.found && port == c.base + DATA, "read of port {port:04X}");
            c.reads += 1;
            if c.meddle == Some(c.reads) {
                c.bank = 7;
            }
            Ok(match (c.bank, c.index) {
                (_, BANK) => c.bank,
                (0x80, VENDOR) => c.vendor[0],
                (0x00, VENDOR) => c.vendor[1],
                (4, 0x80) => 120,
                (4, 0x8A) => c.vcore,
                _ => 0x55,
            })
        }
        fn outb(&self, port: u16, value: u8) -> Result<(), String> {
            let mut c = self.chip();
            assert!(c.held, "a port write without the mutex");
            c.writes += 1;
            match (port, value) {
                (0x4E, 0x87) if c.slot == Some(1) => c.entered += 1,
                (0x4E, 0xAA) if c.slot == Some(1) => c.entered = 0,
                (p, v) if c.found && p == c.base + INDEX => c.index = v,
                (p, v) if c.found && p == c.base + DATA => {
                    assert_eq!(c.index, BANK, "a write of {v:02X} to register {:02X} of bank {}", c.index, c.bank);
                    c.bank = v;
                }
                _ => panic!("a write of {value:02X} to port {port:04X}"),
            }
            Ok(())
        }
        fn select_slot(&self, slot: u8) -> Result<(), String> {
            self.chip().slot = Some(slot);
            Ok(())
        }
        fn find_ports(&self) -> Result<(), String> {
            let mut c = self.chip();
            assert!(c.held && c.entered == 2);
            c.found = true;
            Ok(())
        }
        fn config(&self, reg: u8) -> Result<u8, String> {
            let c = self.chip();
            assert!(c.held && c.entered == 2, "configuration read outside it");
            let base = c.base.to_be_bytes();
            Ok(match reg {
                CHIP_ID => c.id[0],
                CHIP_REVISION => c.id[1],
                BASE if c.device == MONITOR => base[0],
                0x61 if c.device == MONITOR => base[1],
                _ => 0xFF,
            })
        }
        fn set_config(&self, reg: u8, value: u8) -> Result<(), String> {
            let mut c = self.chip();
            assert!(c.held && c.entered == 2);
            assert_eq!((reg, value), (DEVICE, MONITOR), "the only configuration write there is");
            c.device = value;
            Ok(())
        }
    }

    impl Bus for Sim {
        fn hold(&self, f: &mut dyn FnMut() -> Result<(), Trouble>) -> Result<(), Trouble> {
            {
                let mut c = self.chip();
                if c.busy {
                    return Err(Trouble::Busy);
                }
                assert!(!c.held);
                c.held = true;
            }
            let r = f();
            let mut c = self.chip();
            assert_eq!(c.entered, 0, "its configuration left");
            c.held = false;
            r
        }
    }

    pub fn open(sim: &Sim) -> Result<Vcore, Trouble> {
        Vcore::open(Box::new(sim.clone()), Box::new(sim.clone()), BOARDS[0])
    }

    #[test]
    fn it_reads_the_boards_input_and_puts_the_bank_back() {
        let sim = Sim::new(Chip::new());
        let mut v = open(&sim).unwrap();
        for raw in [99u8, 112, 142] {
            sim.chip().vcore = raw;
            assert!((v.read().unwrap() - f64::from(raw) * 0.008).abs() < 1e-9);
            assert_eq!(sim.chip().bank, 2, "as it was before");
        }
    }

    #[test]
    fn only_known_boards_are_touched() {
        assert_eq!(board("X99A RAIDER (MS-7885)"), Some(BOARDS[0]));
        for other in ["", "X99A RAIDER", "Z97 GAMING 5 (MS-7917)", "MS-7885"] {
            assert_eq!(board(other), None, "{other}");
        }
    }

    #[test]
    fn anything_unexpected_is_left_alone() {
        // another chip: no search for ports, configuration left
        let sim = Sim::new(Chip { id: [0xD1, 0x21], ..Chip::new() });
        assert!(open(&sim).is_err());
        assert!(!sim.chip().found && sim.chip().entered == 0);
        // no sensible ports
        for base in [0, 0x50, 0xFFFF, 0x0A13] {
            assert!(open(&Sim::new(Chip { base, ..Chip::new() })).is_err(), "{base:04X}");
        }
        // locked, or not Nuvoton's
        let sim = Sim::new(Chip { vendor: [0xFF, 0xFF], ..Chip::new() });
        assert!(open(&sim).is_err());
        assert_eq!(sim.chip().bank, 2, "put back all the same");
        // nothing on the input
        for vcore in [0, 0xFF] {
            assert!(open(&Sim::new(Chip { vcore, ..Chip::new() })).is_err());
        }
        // busy: nothing is written
        let sim = Sim::new(Chip { busy: true, ..Chip::new() });
        assert!(open(&sim).is_err());
        assert_eq!(sim.chip().writes, 0);
        // a chip that stops answering: at once, nothing from before
        let sim = Sim::new(Chip::new());
        let mut v = open(&sim).unwrap();
        sim.chip().vendor = [0xFF, 0xFF];
        assert!(matches!(v.read(), Err(Trouble::Wrong(_))));
    }

    #[test]
    fn interference_is_noticed_and_busy_moments_bridged() {
        let sim = Sim::new(Chip::new());
        let mut v = open(&sim).unwrap();
        let good = v.read().unwrap();
        // someone changes the bank at any point of a read: never a wrong value
        for k in 1..=8 {
            {
                let mut c = sim.chip();
                (c.meddle, c.vcore) = (Some(c.reads + k), 130);
            }
            let now = v.read_now();
            assert!(now.as_ref().map_or(true, |x| (x - 1.04).abs() < 1e-9), "after {k}: {now:?}");
            let mut c = sim.chip();
            (c.meddle, c.bank) = (None, 2);
        }
        sim.chip().vcore = 112;
        assert_eq!(v.read().unwrap(), good);
        // busy for a moment: the last reading; for long: none
        sim.chip().busy = true;
        assert_eq!(v.read().unwrap(), good);
        std::thread::sleep(HOLD + Duration::from_millis(50));
        assert_eq!(v.read(), Err(Trouble::Busy));
        sim.chip().busy = false;
        assert_eq!(v.read().unwrap(), good);
    }
}
