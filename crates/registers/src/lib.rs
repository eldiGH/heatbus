//! The heatbus register map.
//!
//! Everything in [`generated`](self) (re-exported at the crate root) comes from
//! `spec/registers.toml` through `heatbus-regen`; this file holds only the
//! metadata types those tables are made of, and value formatting for tools.
//!
//! Layout of the generated part:
//!
//! - [`PROTOCOL_VERSION`], [`DEFAULT_UNIT_ID`]
//! - [`enums`]: one Rust enum per `[[enum]]`, each with a `DEF` describing it
//! - [`bits`]: one module of masks per `[[bitfield]]`, each with a `DEF`
//! - one module per `[[block]]` ([`room_unit`], [`coordinator`]): a [`Reg`]
//!   constant per register, `REGISTERS`, `RANGES`, `BLOCK`, and for device
//!   blocks an `Image` struct holding the raw values of the whole block.
//!
//! Wire conventions: holding registers; a 32-bit value occupies two
//! registers, **high word first**; signed values are two's complement.
#![no_std]

use core::fmt;

#[rustfmt::skip]
mod generated;
pub use generated::*;

/// Wire type of a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Type {
    U16,
    I16,
    U32,
    I32,
}

impl Type {
    /// Number of 16-bit registers the value occupies.
    pub const fn words(self) -> u16 {
        match self {
            Type::U16 | Type::I16 => 1,
            Type::U32 | Type::I32 => 2,
        }
    }

    pub const fn signed(self) -> bool {
        matches!(self, Type::I16 | Type::I32)
    }

    /// Interpret a raw bit pattern (as read off the wire) as a number.
    pub const fn value(self, bits: u32) -> i64 {
        match self {
            Type::U16 => (bits & 0xFFFF) as i64,
            Type::I16 => (bits as u16) as i16 as i64,
            Type::U32 => bits as i64,
            Type::I32 => bits as i32 as i64,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Type::U16 => "u16",
            Type::I16 => "i16",
            Type::U32 => "u32",
            Type::I32 => "i32",
        }
    }
}

/// Who may do what with a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Access {
    Read,
    ReadWrite,
    /// Write-only; reads return 0.
    Write,
}

impl Access {
    pub const fn writable(self) -> bool {
        matches!(self, Access::ReadWrite | Access::Write)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Access::Read => "R",
            Access::ReadWrite => "R/W",
            Access::Write => "W",
        }
    }
}

/// How a register's value is interpreted beyond its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Enum(&'static EnumDef),
    Bits(&'static BitfieldDef),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnumDef {
    pub name: &'static str,
    pub doc: &'static str,
    pub provisional: bool,
    pub values: &'static [EnumValue],
}

impl EnumDef {
    pub fn name_of(&self, value: u16) -> Option<&'static str> {
        self.values.iter().find(|v| v.value == value).map(|v| v.name)
    }

    pub fn value_of(&self, name: &str) -> Option<u16> {
        self.values.iter().find(|v| v.name == name).map(|v| v.value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnumValue {
    pub name: &'static str,
    pub value: u16,
    pub doc: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BitfieldDef {
    pub name: &'static str,
    pub doc: &'static str,
    pub provisional: bool,
    pub bits: &'static [Bit],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bit {
    pub name: &'static str,
    pub bit: u8,
    pub doc: &'static str,
}

impl Bit {
    pub const fn mask(&self) -> u16 {
        1 << self.bit
    }
}

/// One register (or register pair, for 32-bit values) of a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reg {
    pub name: &'static str,
    pub addr: u16,
    pub ty: Type,
    pub access: Access,
    /// Physical unit, empty for plain counts and enums.
    pub unit: &'static str,
    /// Physical value = raw / 10^decimals.
    pub decimals: u8,
    pub nvm: bool,
    /// Raw value at first boot or after NVM loss.
    pub default: Option<i32>,
    /// Raw inclusive range a write must fall in.
    pub range: Option<(i32, i32)>,
    /// Raw bit pattern meaning "not available".
    pub na: Option<u32>,
    pub kind: Kind,
    /// Name of the register this one is a read-only alias of.
    pub alias_of: Option<&'static str>,
    /// A choice made in code where the design is silent.
    pub provisional: bool,
    pub doc: &'static str,
}

impl Reg {
    pub const fn words(&self) -> u16 {
        self.ty.words()
    }

    /// Address of the register's last word.
    pub const fn last(&self) -> u16 {
        self.addr + self.ty.words() - 1
    }

    pub const fn contains(&self, addr: u16) -> bool {
        addr >= self.addr && addr <= self.last()
    }

    /// Assemble the raw bit pattern from the register's words, high word first.
    pub fn bits_from_words(&self, words: &[u16]) -> Option<u32> {
        match (self.ty.words(), words) {
            (1, [w, ..]) => Some(*w as u32),
            (2, [hi, lo, ..]) => Some(((*hi as u32) << 16) | *lo as u32),
            _ => None,
        }
    }

    /// Whether `raw` is inside the write range (always true without one).
    pub fn in_range(&self, raw: i64) -> bool {
        match self.range {
            Some((lo, hi)) => raw >= lo as i64 && raw <= hi as i64,
            None => true,
        }
    }

    /// Displayable physical value of a raw bit pattern: `21.37 °C`, `heat`, `n/a`.
    pub fn display(&self, bits: u32) -> RegValue<'_> {
        RegValue { reg: self, bits }
    }
}

/// A register value formatted for people. See [`Reg::display`].
pub struct RegValue<'a> {
    reg: &'a Reg,
    bits: u32,
}

impl fmt::Display for RegValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reg = self.reg;
        if reg.na == Some(self.bits) {
            return f.write_str("n/a");
        }
        let raw = reg.ty.value(self.bits);
        match reg.kind {
            Kind::Enum(def) => match def.name_of(raw as u16) {
                Some(name) => f.write_str(name),
                None => write!(f, "{raw} (unknown {})", def.name),
            },
            Kind::Bits(_) => write!(f, "{:#06x}", raw),
            Kind::Plain => {
                fmt_scaled(f, raw, reg.decimals)?;
                if !reg.unit.is_empty() {
                    write!(f, " {}", reg.unit)?;
                }
                Ok(())
            }
        }
    }
}

/// Write `raw / 10^decimals` without floating point.
fn fmt_scaled(f: &mut fmt::Formatter<'_>, raw: i64, decimals: u8) -> fmt::Result {
    if decimals == 0 {
        return write!(f, "{raw}");
    }
    let scale = 10i64.pow(decimals as u32);
    let sign = if raw < 0 { "-" } else { "" };
    let abs = raw.unsigned_abs();
    let (int, frac) = (abs / scale as u64, abs % scale as u64);
    write!(f, "{sign}{int}.{frac:0width$}", width = decimals as usize)
}

/// A named address range of a block: reserved, or not itemised yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RangeDef {
    pub name: &'static str,
    pub first: u16,
    pub last: u16,
    pub doc: &'static str,
}

impl RangeDef {
    pub const fn len(&self) -> u16 {
        self.last - self.first + 1
    }

    pub const fn is_empty(&self) -> bool {
        false
    }

    pub const fn contains(&self, addr: u16) -> bool {
        addr >= self.first && addr <= self.last
    }
}

/// A block of registers at a fixed base address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub name: &'static str,
    pub title: &'static str,
    pub doc: &'static str,
    pub base: u16,
    pub len: u16,
    pub registers: &'static [Reg],
    pub ranges: &'static [RangeDef],
}

impl Block {
    pub const fn contains(&self, addr: u16) -> bool {
        addr >= self.base && (addr - self.base) < self.len
    }

    /// The register occupying `addr`, if any.
    pub fn at(&self, addr: u16) -> Option<&'static Reg> {
        self.registers.iter().find(|r| r.contains(addr))
    }

    pub fn by_name(&self, name: &str) -> Option<&'static Reg> {
        self.registers.iter().find(|r| r.name == name)
    }

    pub fn range(&self, name: &str) -> Option<&'static RangeDef> {
        self.ranges.iter().find(|r| r.name == name)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::ToString;

    #[test]
    fn displays_scaled_values() {
        let r = room_unit::TEMP_AIR;
        assert_eq!(r.display(2137).to_string(), "21.37 °C");
        assert_eq!(r.display((-5i16) as u16 as u32).to_string(), "-0.05 °C");
        assert_eq!(r.display(0x8000).to_string(), "n/a");
        assert_eq!(room_unit::SETPOINT_BASELINE.display(215).to_string(), "21.5 °C");
        assert_eq!(room_unit::MODE.display(1).to_string(), "heat");
        assert_eq!(room_unit::PRESSURE.display(98_300).to_string(), "98300 Pa");
    }

    #[test]
    fn image_reads_u32_high_word_first() {
        let img = room_unit::Image { uptime: 0x0001_0002, ..Default::default() };
        assert_eq!(img.word(room_unit::UPTIME.addr), Some(0x0001));
        assert_eq!(img.word(room_unit::UPTIME.addr + 1), Some(0x0002));
    }

    #[test]
    fn image_reads_gaps_as_zero_and_rejects_outside_block() {
        let img = room_unit::Image::default();
        assert_eq!(img.word(0x0018), Some(0));
        assert_eq!(img.word(room_unit::BASE + room_unit::LEN - 1), Some(0));
        assert_eq!(img.word(room_unit::BASE + room_unit::LEN), None);
    }

    #[test]
    fn aliases_follow_their_target() {
        let img = room_unit::Image { change_counter: 7, temp_air: -120, ..Default::default() };
        assert_eq!(img.word(room_unit::HOT_CHANGE_COUNTER.addr), Some(7));
        assert_eq!(img.word(room_unit::HOT_TEMP_AIR.addr), Some((-120i16) as u16));
    }

    #[test]
    fn set_word_round_trips_every_readable_register() {
        let src =
            room_unit::Image { uptime: 0xDEAD_BEEF, setpoint_baseline: -7, pressure: 101_325, ..Default::default() };
        let mut dst = room_unit::Image::default();
        for addr in room_unit::BASE..room_unit::BASE + room_unit::LEN {
            assert!(dst.set_word(addr, src.word(addr).unwrap()));
        }
        assert_eq!(src, dst);
    }

    #[test]
    fn hot_block_is_contiguous_and_six_long() {
        let hot = room_unit::BLOCK.range("hot").unwrap();
        assert_eq!(hot.len(), 6);
        for addr in hot.first..=hot.last {
            assert!(room_unit::BLOCK.at(addr).unwrap().alias_of.is_some());
        }
    }

    #[test]
    fn enums_round_trip() {
        use enums::Mode;
        assert_eq!(Mode::from_raw(1), Some(Mode::Heat));
        assert_eq!(Mode::Heat.raw(), 1);
        assert_eq!(Mode::from_raw(2), None, "2 is reserved: `hold` was dropped");
        assert_eq!(Mode::from_raw(9), None);
        assert_eq!(Mode::DEF.name_of(0), Some("off"));
    }
}
