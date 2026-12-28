//! heatbus room unit sensors (§7.2, §7.5, §11.2) as **sans-I/O drivers**:
//! what to write to each chip, how long it needs, what its reply means.
//! Nothing here touches a bus or a clock. The platform performs the I²C
//! transactions [`Sensors`] asks for and hands back what it read, so every
//! command, check and conversion is tested on the host, and the firmwares
//! share one copy.
//!
//! | Module | Part | Measures |
//! |---|---|---|
//! | [`sht4x`] | SHT45 | air temperature, humidity |
//! | [`scd4x`] | SCD41 | CO₂, low-power periodic, 30 s (§11.2) |
//! | [`sgp41`] | SGP41 | VOC and NOx raw signals |
//! | [`gas_index`] | | Sensirion's VOC and NOx indices from those signals |
//! | [`bmp390`] | BMP390 | barometric pressure |
//! | [`apds9960`] | APDS-9960 | ambient light (§7.2) |
//! | [`thermometers`] | | whether the room's temperature is to be believed (§10.4) |
//!
//! [`bus_clear`] frees a bus that a slave holds after its master's reset.
//!
//! [`Sensors`] runs them all on one bus. Each sensor is looked for at
//! start-up, and once a minute after that; one that never answers is left
//! out, which is how the reduced variant of the board (no SCD41, no SGP41,
//! §7.5) runs the same firmware.
//! Measurements come out in register units, so [`Measurements`] goes
//! straight into the room unit's model.
//!
//! **Contract** (one transaction at a time, times in the platform's
//! milliseconds):
//!
//! 1. Wait until [`Sensors::due_ms`]. It is `u64::MAX` while a
//!    transaction is out.
//! 2. Take the transaction from [`Sensors::next`] and perform it: a write, a
//!    write then a read after a repeated start, or a read ([`Op`]).
//! 3. Hand the outcome to [`Sensors::done`]: the bytes read (empty for a
//!    write), or `None` if the bus failed (no acknowledge, a timeout). It
//!    returns what changed, for the log.
//!
//! The platform may share the bus with other devices between transactions:
//! no exchange relies on the bus staying claimed across a wait.
#![cfg_attr(not(test), no_std)]

use core::fmt;

use heatbus_registers::bits::sensor_flags;

use crate::thermometers::Doubt;

pub mod apds9960;
pub mod bmp390;
pub mod bus_clear;
pub mod gas_index;
pub mod scd4x;
pub mod sgp41;
pub mod sht4x;
pub mod thermometers;

mod hub;
mod sensirion;

pub use hub::{Measurements, Sensors};

/// Most bytes a transaction writes: the SGP41's measurement command with its
/// two compensation words.
pub const MAX_WRITE: usize = 8;
/// Most bytes a transaction reads: the BMP390's calibration.
pub const MAX_READ: usize = 21;

/// One sensor of the room unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Sensor {
    /// Temperature and humidity.
    Sht4x,
    /// CO₂.
    Scd4x,
    /// VOC and NOx.
    Sgp41,
    /// Pressure.
    Bmp390,
    /// Ambient light.
    Apds9960,
}

impl Sensor {
    /// Every sensor, in the order [`Sensors`] serves them when two are due
    /// together: the SHT4x first, as the SGP41 compensates with its reading.
    pub const ALL: [Sensor; 5] = [Sensor::Sht4x, Sensor::Bmp390, Sensor::Apds9960, Sensor::Sgp41, Sensor::Scd4x];

    /// Its part name.
    pub const fn name(self) -> &'static str {
        match self {
            Sensor::Sht4x => "SHT4x",
            Sensor::Scd4x => "SCD4x",
            Sensor::Sgp41 => "SGP41",
            Sensor::Bmp390 => "BMP390",
            Sensor::Apds9960 => "APDS-9960",
        }
    }

    /// Its bits in `sensor_flags`: present, healthy.
    pub const fn flags(self) -> (u16, u16) {
        match self {
            Sensor::Sht4x => (sensor_flags::SHT4X_PRESENT, sensor_flags::SHT4X_HEALTHY),
            Sensor::Scd4x => (sensor_flags::SCD4X_PRESENT, sensor_flags::SCD4X_HEALTHY),
            Sensor::Sgp41 => (sensor_flags::SGP4X_PRESENT, sensor_flags::SGP4X_HEALTHY),
            Sensor::Bmp390 => (sensor_flags::BMP390_PRESENT, sensor_flags::BMP390_HEALTHY),
            Sensor::Apds9960 => (sensor_flags::APDS9960_PRESENT, sensor_flags::APDS9960_HEALTHY),
        }
    }
}

impl fmt::Display for Sensor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What the platform does on the bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Op {
    /// Write the bytes.
    Write,
    /// Write the bytes (a register address), then read this many after a
    /// repeated start.
    WriteRead(usize),
    /// Read this many bytes: a Sensirion sensor's reply to the command
    /// written in an earlier transaction.
    Read(usize),
}

/// One I²C transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Transaction {
    /// The 7-bit address.
    pub address: u8,
    /// What to do.
    pub op: Op,
    bytes: [u8; MAX_WRITE],
    len: usize,
}

impl Transaction {
    /// Write `bytes` to `address`, at most [`MAX_WRITE`] of them.
    const fn write(address: u8, bytes: &[u8]) -> Transaction {
        Transaction::new(address, Op::Write, bytes)
    }

    /// Write `register`, then read `len` bytes from there.
    const fn read_register(address: u8, register: u8, len: usize) -> Transaction {
        Transaction::new(address, Op::WriteRead(len), &[register])
    }

    /// Read `len` bytes.
    const fn read(address: u8, len: usize) -> Transaction {
        Transaction::new(address, Op::Read(len), &[])
    }

    const fn new(address: u8, op: Op, bytes: &[u8]) -> Transaction {
        let mut out = [0; MAX_WRITE];
        let mut i = 0;
        while i < bytes.len() {
            out[i] = bytes[i];
            i += 1;
        }
        Transaction { address, op, bytes: out, len: bytes.len() }
    }

    /// The bytes to write: empty for [`Op::Read`].
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    /// How many bytes it reads: 0 for [`Op::Write`].
    pub const fn read_len(&self) -> usize {
        match self.op {
            Op::Write => 0,
            Op::WriteRead(n) | Op::Read(n) => n,
        }
    }
}

/// Why a sensor's exchange failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Fault {
    /// Nothing acknowledged, or the bus failed.
    Bus,
    /// A word's checksum did not match.
    Crc,
    /// The reply had the wrong length.
    Length,
    /// A chip answered with another chip's identity.
    Identity(u8),
    /// The chip had no measurement ready when it should have.
    NotReady,
    /// The measurement lies outside what the chip can measure.
    OutOfRange,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fault::Bus => f.write_str("no answer on the bus"),
            Fault::Crc => f.write_str("checksum mismatch"),
            Fault::Length => f.write_str("reply of the wrong length"),
            Fault::Identity(id) => write!(f, "another chip answered (id {id:#04x})"),
            Fault::NotReady => f.write_str("no measurement ready"),
            Fault::OutOfRange => f.write_str("measurement out of range"),
        }
    }
}

impl core::error::Error for Fault {}

/// What a successful exchange with a sensor did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Progress {
    /// A step on the way: a command taken, a setting written, a status
    /// read.
    Step,
    /// A measurement was read.
    Measured,
}

/// What changed, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Event {
    /// The sensor answered for the first time.
    Found(Sensor),
    /// The sensor did not answer at start-up, and is left out until it
    /// does.
    Missing(Sensor, Fault),
    /// A sensor that worked failed; it is started again.
    Failed(Sensor, Fault),
    /// A failed sensor works again.
    Recovered(Sensor),
    /// The SHT4x answers, and is not believed: the room's temperature and
    /// humidity are not measured until it is.
    Doubted(Doubt),
    /// The SHT4x is believed again.
    Believed,
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Event::Found(s) => write!(f, "{s} found"),
            Event::Missing(s, fault) => write!(f, "{s} not found: {fault}"),
            Event::Failed(s, fault) => write!(f, "{s} failed: {fault}"),
            Event::Recovered(s) => write!(f, "{s} works again"),
            Event::Doubted(doubt) => write!(f, "{} is not believed: {doubt}", Sensor::Sht4x),
            Event::Believed => write!(f, "{} is believed again", Sensor::Sht4x),
        }
    }
}
