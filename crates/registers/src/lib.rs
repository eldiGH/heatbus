//! The heatbus register map.
//!
//! Everything in [`generated`](self) (re-exported at the crate root) comes from
//! `spec/registers.toml` through `heatbus-regen`; this file holds only the
//! metadata types those tables are made of, and value formatting for tools.
//!
//! Layout of the generated part:
//!
//! - [`PROTOCOL_VERSION`] (with [`PROTOCOL_MAJOR`], [`PROTOCOL_MINOR`]),
//!   [`DEFAULT_UNIT_ID`]
//! - [`enums`]: one Rust enum per `[[enum]]`, each with a `DEF` describing it
//! - [`bits`]: one module of masks per `[[bitfield]]`, each with a `DEF`
//! - one module per `[[block]]` ([`room_unit`], [`coordinator`]): a [`Reg`]
//!   constant per register, `REGISTERS`, `RANGES`, `BLOCK`, and for device
//!   blocks an `Image` struct holding the raw values of the whole block.
//!
//! The spec's texts (the `doc` of a register, an enum, a bit) are there only
//! with the feature `docs`, which the host tools take: no device shows them,
//! and in a coordinator's image they took 62 KB.
//!
//! Wire conventions: holding registers; a 32-bit value occupies two
//! registers, **high word first**; signed values are two's complement.
//!
//! Versions (§5.2): `protocol_version` is `major << 8 | minor`. The major
//! changes when a register moves or changes meaning, the minor when registers
//! are added; see [`compatible`]. Each register records the minor that added
//! it ([`Reg::since_minor`]), so a master knows which ones an older device
//! lacks: there they read 0. The header (`0x0000–0x0002`) and `cmd`
//! (`0x0060`) never move on any device type, so any master can identify any
//! device and update it.
//!
//! A firmware's release has a number of its own, [`Release`], split
//! otherwise: 4 bits of major, 12 of minor.
#![no_std]

use core::fmt;

#[rustfmt::skip]
mod generated;
pub use generated::*;

/// The major part of a `major << 8 | minor` protocol version.
pub const fn major(version: u16) -> u8 {
    version.to_be_bytes()[0]
}

/// The minor part of a `major << 8 | minor` protocol version.
pub const fn minor(version: u16) -> u8 {
    version.to_be_bytes()[1]
}

/// A firmware release's number, as `fw_version` holds it (§12.7): the major
/// in its top 4 bits, the minor in the 12 below, shown as `major.minor`. So
/// 0.243 is `0x00F3`, 0.256 `0x0100` and 1.0 `0x1000`, and the numbers
/// order as the releases do (owner, 27.12.2026; until then 8 bits each,
/// which reads the same up to 0.255).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Release(pub u16);

impl Release {
    /// The bits of a release's number that hold its minor.
    pub const MINOR_BITS: u32 = 12;
    /// The highest major: 15.
    pub const MAX_MAJOR: u8 = 0x0F;
    /// The highest minor: 4095.
    pub const MAX_MINOR: u16 = (1 << Self::MINOR_BITS) - 1;

    /// Release `major.minor`; `None` where either is beyond its bits.
    pub const fn new(major: u8, minor: u16) -> Option<Self> {
        if major > Self::MAX_MAJOR || minor > Self::MAX_MINOR {
            return None;
        }
        // Lossless: `u16::from` is not `const`.
        Some(Self(((major as u16) << Self::MINOR_BITS) | minor))
    }

    /// Its major, 0–15.
    pub const fn major(self) -> u8 {
        self.0.to_be_bytes()[0] >> 4
    }

    /// Its minor, 0–4095.
    pub const fn minor(self) -> u16 {
        self.0 & Self::MAX_MINOR
    }

    /// The release that `text` names, `major.minor` in decimal (`0.106`);
    /// `None` for anything else, or where a part is beyond its bits.
    pub const fn parse(text: &str) -> Option<Self> {
        let b = text.as_bytes();
        let mut i = 0;
        let mut parts = [0u16; 2];
        let mut part = 0;
        let mut digits = 0;
        while i < b.len() {
            match b[i] {
                b'.' if part == 0 && digits > 0 => {
                    part = 1;
                    digits = 0;
                }
                // Four digits stay far inside a u16.
                d if d.is_ascii_digit() && digits < 4 => {
                    parts[part] = parts[part] * 10 + (d - b'0') as u16;
                    digits += 1;
                }
                _ => return None,
            }
            i += 1;
        }
        if part != 1 || digits == 0 || parts[0] > Self::MAX_MAJOR as u16 {
            return None;
        }
        Self::new(parts[0].to_le_bytes()[0], parts[1])
    }
}

impl fmt::Display for Release {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major(), self.minor())
    }
}

/// The two words of a 32-bit register's `bits`, high word first, as the
/// wire carries them. [`Reg::bits_from_words`] joins them again.
pub const fn words_of(bits: u32) -> [u16; 2] {
    let [a, b, c, d] = bits.to_be_bytes();
    [u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])]
}

/// The low 32 bits of `v`, two's complement: what two registers hold of it.
const fn low_bits(value: i64) -> u32 {
    let [.., a, b, c, d] = value.to_be_bytes();
    u32::from_be_bytes([a, b, c, d])
}

/// Whether a device reporting `protocol_version` speaks this map: the same
/// major. A later minor only adds registers this build does not know; an
/// earlier one lacks the registers added since, which read 0 there.
pub const fn compatible(protocol_version: u16) -> bool {
    major(protocol_version) == PROTOCOL_MAJOR
}

/// "Not available" sentinels, one per type (wire convention): what a
/// measurement reads when there is no value. The generator checks that every
/// register's `na` is the sentinel of its type.
pub mod na {
    /// `0xFFFF`.
    pub const U16: u16 = u16::MAX;
    /// `0x8000`.
    pub const I16: i16 = i16::MIN;
    /// `0xFFFF_FFFF`.
    pub const U32: u32 = u32::MAX;
    /// `0x8000_0000`.
    pub const I32: i32 = i32::MIN;
}

/// Wire type of a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Type {
    /// Unsigned, one register.
    U16,
    /// Two's complement, one register.
    I16,
    /// Unsigned, two registers, high word first.
    U32,
    /// Two's complement, two registers, high word first.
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

    /// Whether the type is two's complement.
    pub const fn signed(self) -> bool {
        matches!(self, Type::I16 | Type::I32)
    }

    /// Interpret a raw bit pattern (as read off the wire) as a number.
    pub const fn value(self, bits: u32) -> i64 {
        match self {
            Type::U16 => (bits & 0xFFFF) as i64,
            Type::I16 => {
                let [.., hi, lo] = bits.to_be_bytes();
                i16::from_be_bytes([hi, lo]) as i64
            }
            Type::U32 => bits as i64,
            Type::I32 => bits.cast_signed() as i64,
        }
    }

    /// The raw bit pattern of the type's [`na`] sentinel.
    pub const fn na(self) -> u32 {
        match self {
            Type::U16 => na::U16 as u32,
            Type::I16 => na::I16.cast_unsigned() as u32,
            Type::U32 => na::U32,
            Type::I32 => na::I32.cast_unsigned(),
        }
    }

    /// The type's name in the spec: `u16`.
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
    /// Read-only; a write gets exception 02.
    Read,
    /// Read and written.
    ReadWrite,
    /// Write-only; reads return 0.
    Write,
}

impl Access {
    /// Whether a write may reach the register.
    pub const fn writable(self) -> bool {
        matches!(self, Access::ReadWrite | Access::Write)
    }

    /// The access as the reference shows it: `R`, `R/W`, `W`.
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
    /// A number, scaled by the register's `decimals`.
    Plain,
    /// One of an enum's values.
    Enum(&'static EnumDef),
    /// A set of flags.
    Bits(&'static BitfieldDef),
    /// A protocol version, `major << 8 | minor`, shown as `major.minor`.
    Version,
    /// A firmware release's number, [`Release`], shown as `major.minor`.
    Release,
}

/// An `[[enum]]` of the spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnumDef {
    /// Its Rust name: `Mode`.
    pub name: &'static str,
    /// What it stands for.
    #[cfg(feature = "docs")]
    pub doc: &'static str,
    /// A choice made in code where the design is silent.
    pub provisional: bool,
    /// Its values, in order.
    pub values: &'static [EnumValue],
}

impl EnumDef {
    /// The name of `value`, if it is one of the enum's.
    pub fn name_of(&self, value: u16) -> Option<&'static str> {
        self.values.iter().find(|v| v.value == value).map(|v| v.name)
    }

    /// The value named `name`, if there is one.
    pub fn value_of(&self, name: &str) -> Option<u16> {
        self.values.iter().find(|v| v.name == name).map(|v| v.value)
    }
}

/// One value of an [`EnumDef`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnumValue {
    /// Its name in the spec: `heat`.
    pub name: &'static str,
    /// The raw register value.
    pub value: u16,
    /// What it means.
    #[cfg(feature = "docs")]
    pub doc: &'static str,
}

/// A `[[bitfield]]` of the spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BitfieldDef {
    /// Its name in the spec: `ErrorFlags`.
    pub name: &'static str,
    /// What it stands for.
    #[cfg(feature = "docs")]
    pub doc: &'static str,
    /// A choice made in code where the design is silent.
    pub provisional: bool,
    /// Its bits, in order.
    pub bits: &'static [Bit],
}

/// One bit of a [`BitfieldDef`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bit {
    /// Its name in the spec: `sensor_fault`.
    pub name: &'static str,
    /// Its position, 0 for the least significant.
    pub bit: u8,
    /// What it means while set.
    #[cfg(feature = "docs")]
    pub doc: &'static str,
}

impl Bit {
    /// The bit as a mask of the register.
    pub const fn mask(&self) -> u16 {
        1 << self.bit
    }
}

/// One register (or register pair, for 32-bit values) of a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reg {
    /// Its name in the spec: `setpoint_effective`.
    pub name: &'static str,
    /// Its (first) address.
    pub addr: u16,
    /// Its type on the wire.
    pub ty: Type,
    /// Who may write it.
    pub access: Access,
    /// Physical unit, empty for plain counts and enums.
    pub unit: &'static str,
    /// Physical value = raw / 10^decimals.
    pub decimals: u8,
    /// Kept in NVM across a reboot.
    pub nvm: bool,
    /// Raw value at first boot or after NVM loss.
    pub default: Option<i32>,
    /// Raw inclusive range a write must fall in.
    pub range: Option<(i32, i32)>,
    /// Raw bit pattern meaning "not available".
    pub na: Option<u32>,
    /// How the value reads beyond its number.
    pub kind: Kind,
    /// The register this one is a read-only copy of (the hot block, §5.4).
    pub alias_of: Option<&'static Reg>,
    /// The protocol minor that added the register (§5.2); 0 for the first.
    pub since_minor: u8,
    /// A choice made in code where the design is silent.
    pub provisional: bool,
    /// What it holds, from the spec.
    #[cfg(feature = "docs")]
    pub doc: &'static str,
}

impl Reg {
    /// Whether a device reporting `protocol_version`, of a [`compatible`]
    /// major, has this register. On one that lacks it the address is a gap
    /// and reads 0.
    pub const fn present_on(&self, protocol_version: u16) -> bool {
        minor(protocol_version) >= self.since_minor
    }

    /// Number of 16-bit registers the value occupies.
    pub const fn words(&self) -> u16 {
        self.ty.words()
    }

    /// Address of the register's last word.
    pub const fn last(&self) -> u16 {
        self.addr + self.ty.words() - 1
    }

    /// Whether `addr` is one of the register's words.
    pub const fn contains(&self, addr: u16) -> bool {
        addr >= self.addr && addr <= self.last()
    }

    /// Assemble the raw bit pattern from the register's words, high word first.
    pub fn bits_from_words(&self, words: &[u16]) -> Option<u32> {
        match (self.ty.words(), words) {
            (1, [w, ..]) => Some(u32::from(*w)),
            (2, [hi, lo, ..]) => Some((u32::from(*hi) << 16) | u32::from(*lo)),
            _ => None,
        }
    }

    /// Whether `raw` is inside the write range (always true without one).
    pub fn in_range(&self, raw: i64) -> bool {
        match self.range {
            Some((lo, hi)) => raw >= i64::from(lo) && raw <= i64::from(hi),
            None => true,
        }
    }

    /// Whether the register takes the raw bit pattern `bits`: its "not
    /// available" sentinel, or a value inside its write range and, for an
    /// enum, one of the enum's values. What a write must pass, and a stored
    /// value read back.
    pub fn accepts(&self, bits: u32) -> bool {
        let named = match self.kind {
            Kind::Enum(def) => u16::try_from(bits).is_ok_and(|v| def.name_of(v).is_some()),
            _ => true,
        };
        self.na == Some(bits) || (self.in_range(self.ty.value(bits)) && named)
    }

    /// Displayable physical value of a raw bit pattern: `21.37 °C`, `heat`, `n/a`.
    pub const fn display(&self, bits: u32) -> RegValue<'_> {
        RegValue { reg: self, bits }
    }

    /// The raw bit pattern of a value written as [`Reg::display`] shows it,
    /// without the unit: `21.5`, `-0.25`, `heat`, `n/a`; or raw bits as
    /// `0x…`. The write range is not checked: the device answers that.
    pub fn parse(&self, text: &str) -> Result<u32, ParseError> {
        let text = text.trim();
        if text == "n/a" {
            return self.na.ok_or(ParseError::NoSentinel);
        }
        let mask = if self.ty.words() == 1 { 0xFFFF } else { u32::MAX };
        if let Some(hex) = text.strip_prefix("0x") {
            let bits = u32::from_str_radix(hex, 16).map_err(|_| ParseError::Invalid)?;
            return if bits <= mask { Ok(bits) } else { Err(ParseError::OutOfType) };
        }
        if let Kind::Enum(def) = self.kind
            && let Some(value) = def.value_of(text)
        {
            return Ok(u32::from(value));
        }
        if self.kind == Kind::Version
            && let Some((major, minor)) = text.split_once('.')
        {
            let part = |s: &str| s.parse::<u8>().map_err(|_| ParseError::Invalid);
            return Ok((u32::from(part(major)?) << 8) | u32::from(part(minor)?));
        }
        if self.kind == Kind::Release && text.contains('.') {
            return Release::parse(text).map(|r| u32::from(r.0)).ok_or(ParseError::Invalid);
        }
        let raw = parse_scaled(text, self.decimals)?;
        let (lo, hi) = match self.ty {
            Type::U16 => (0, i64::from(u16::MAX)),
            Type::I16 => (i64::from(i16::MIN), i64::from(i16::MAX)),
            Type::U32 => (0, i64::from(u32::MAX)),
            Type::I32 => (i64::from(i32::MIN), i64::from(i32::MAX)),
        };
        if raw < lo || raw > hi {
            return Err(ParseError::OutOfType);
        }
        // Two's complement, cut to the register's width.
        Ok(low_bits(raw) & mask)
    }
}

/// Why text is not a value of a register. See [`Reg::parse`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Not a number, a value name, `n/a` or `0x…`.
    Invalid,
    /// More decimal places than the register has.
    TooPrecise,
    /// Does not fit the register's type.
    OutOfType,
    /// `n/a` for a register without a "not available" value.
    NoSentinel,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ParseError::Invalid => "not a number, a value name, n/a or 0x…",
            ParseError::TooPrecise => "more decimal places than the register has",
            ParseError::OutOfType => "does not fit the register's type",
            ParseError::NoSentinel => "the register has no \"not available\" value",
        })
    }
}

impl core::error::Error for ParseError {}

/// `text` × 10^decimals, exactly: `"21.5"` with 1 decimal is 215.
fn parse_scaled(text: &str, decimals: u8) -> Result<i64, ParseError> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
    let frac = frac.trim_end_matches('0');
    let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if int.is_empty() || !all_digits(int) || !all_digits(frac) || digits.ends_with('.') {
        return Err(ParseError::Invalid);
    }
    if frac.len() > usize::from(decimals) {
        return Err(ParseError::TooPrecise);
    }
    let mut value: i64 = 0;
    for b in int.bytes().chain(frac.bytes()) {
        value = value.checked_mul(10).and_then(|v| v.checked_add(i64::from(b - b'0'))).ok_or(ParseError::OutOfType)?;
    }
    for _ in frac.len()..usize::from(decimals) {
        value = value.checked_mul(10).ok_or(ParseError::OutOfType)?;
    }
    Ok(if negative { -value } else { value })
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
            Kind::Enum(def) => match u16::try_from(raw).ok().and_then(|v| def.name_of(v)) {
                Some(name) => f.write_str(name),
                None => write!(f, "{raw} (unknown {})", def.name),
            },
            Kind::Bits(_) => write!(f, "{raw:#06x}"),
            Kind::Version => {
                let [.., major, minor] = self.bits.to_be_bytes();
                write!(f, "{major}.{minor}")
            }
            Kind::Release => match u16::try_from(raw) {
                Ok(number) => Release(number).fmt(f),
                Err(_) => write!(f, "{raw}"),
            },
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
    let scale = 10u64.pow(u32::from(decimals));
    let sign = if raw < 0 { "-" } else { "" };
    let abs = raw.unsigned_abs();
    let (int, frac) = (abs / scale, abs % scale);
    write!(f, "{sign}{int}.{frac:0width$}", width = usize::from(decimals))
}

/// A named address range of a block: reserved, or not itemised yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RangeDef {
    /// Its name in the spec: `schedule`.
    pub name: &'static str,
    /// Its first address.
    pub first: u16,
    /// Its last address, inclusive.
    pub last: u16,
    /// What it is kept for.
    #[cfg(feature = "docs")]
    pub doc: &'static str,
}

impl RangeDef {
    /// Number of registers in the range.
    pub const fn len(&self) -> u16 {
        self.last - self.first + 1
    }

    /// Never: a range holds at least its first register.
    pub const fn is_empty(&self) -> bool {
        false
    }

    /// Whether `addr` lies in the range.
    pub const fn contains(&self, addr: u16) -> bool {
        addr >= self.first && addr <= self.last
    }
}

/// A block of registers at a fixed base address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    /// Its module's name: `room_unit`.
    pub name: &'static str,
    /// Its heading in the reference: `Room unit`.
    pub title: &'static str,
    /// What it is, from the spec.
    #[cfg(feature = "docs")]
    pub doc: &'static str,
    /// Its first address.
    pub base: u16,
    /// Its length, in registers.
    pub len: u16,
    /// Its registers, by address.
    pub registers: &'static [Reg],
    /// Its named ranges, by address.
    pub ranges: &'static [RangeDef],
}

impl Block {
    /// Whether `addr` lies in the block.
    pub const fn contains(&self, addr: u16) -> bool {
        addr >= self.base && (addr - self.base) < self.len
    }

    /// The register occupying `addr`, if any.
    pub fn at(&self, addr: u16) -> Option<&'static Reg> {
        self.registers.iter().find(|r| r.contains(addr))
    }

    /// The register named `name`, if any.
    pub fn by_name(&self, name: &str) -> Option<&'static Reg> {
        self.registers.iter().find(|r| r.name == name)
    }

    /// The range named `name`, if any.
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
        assert_eq!(r.display(u32::from((-5i16).cast_unsigned())).to_string(), "-0.05 °C");
        assert_eq!(r.display(0x8000).to_string(), "n/a");
        assert_eq!(room_unit::SETPOINT_BASELINE.display(215).to_string(), "21.5 °C");
        assert_eq!(room_unit::MODE.display(1).to_string(), "heat");
        assert_eq!(room_unit::PRESSURE.display(98_300).to_string(), "98300 Pa");
    }

    #[test]
    fn a_register_accepts_its_range_its_sentinel_and_its_enums_values() {
        let baseline = room_unit::SETPOINT_BASELINE;
        assert!(baseline.accepts(215) && !baseline.accepts(400) && !baseline.accepts(u32::from(0x8000u16)));
        assert!(!baseline.accepts(u32::from((-10i16).cast_unsigned())), "below 5.0 °C, as a signed value");
        let floor = room_unit::CONDENSATION_FLOOR;
        assert!(floor.accepts(u32::from(0x8000u16)), "its sentinel");
        let accent = room_unit::ACCENT;
        assert!(accent.accepts(1) && !accent.accepts(99) && !accent.accepts(0xFFFF), "no sentinel");
        let house = coordinator::ACCENT;
        assert!(house.accepts(0xFFFF) && !house.accepts(99), "an enum's sentinel, which is no value of the enum");
    }

    #[test]
    fn parses_what_display_shows() {
        use room_unit::{CAL_TEMP_OFFSET, MODE, PRESSURE, SETPOINT_BASELINE, TEMP_AIR};
        assert_eq!(SETPOINT_BASELINE.parse("21.5"), Ok(215));
        assert_eq!(SETPOINT_BASELINE.parse("21.50"), Ok(215), "trailing zeros are not precision");
        assert_eq!(SETPOINT_BASELINE.parse("21"), Ok(210));
        assert_eq!(SETPOINT_BASELINE.parse("21.55"), Err(ParseError::TooPrecise));
        assert_eq!(CAL_TEMP_OFFSET.parse("-0.5"), Ok(0xFFCE));
        assert_eq!(CAL_TEMP_OFFSET.display(CAL_TEMP_OFFSET.parse("-0.5").unwrap()).to_string(), "-0.50 °C");
        assert_eq!(MODE.parse("heat"), Ok(1));
        assert_eq!(MODE.parse("0"), Ok(0), "an enum also takes its number");
        assert_eq!(TEMP_AIR.parse("n/a"), Ok(0x8000));
        assert_eq!(SETPOINT_BASELINE.parse("n/a"), Err(ParseError::NoSentinel));
        assert_eq!(PRESSURE.parse("98300"), Ok(98_300));
        assert_eq!(TEMP_AIR.parse("0x8000"), Ok(0x8000));
        assert_eq!(TEMP_AIR.parse("0x10000"), Err(ParseError::OutOfType));
        assert_eq!(MODE.parse("70000"), Err(ParseError::OutOfType));
        assert_eq!(TEMP_AIR.parse("400"), Err(ParseError::OutOfType), "400.00 °C is beyond i16");
        assert_eq!(PRESSURE.parse("-1"), Err(ParseError::OutOfType));
        for bad in ["", "-", "1.", ".5", "1.2.3", "abc", "1e3", "+1"] {
            assert_eq!(SETPOINT_BASELINE.parse(bad), Err(ParseError::Invalid), "{bad:?}");
        }
    }

    #[test]
    fn a_release_is_four_bits_of_major_and_twelve_of_minor() {
        // Every release made while both were bytes keeps its number.
        for (text, number) in [("0.1", 0x0001), ("0.243", 0x00F3), ("0.255", 0x00FF)] {
            assert_eq!(Release::parse(text), Some(Release(number)), "{text}");
            assert_eq!(Release(number).to_string(), text);
        }
        for (text, number) in [("0.256", 0x0100), ("0.4095", 0x0FFF), ("1.0", 0x1000), ("15.4095", 0xFFFF)] {
            assert_eq!(Release::parse(text), Some(Release(number)), "{text}");
            assert_eq!(Release(number).to_string(), text);
            assert_eq!(Release::new(Release(number).major(), Release(number).minor()), Some(Release(number)));
        }
        assert!(Release(0x0FFF) < Release(0x1000), "releases order as their numbers");
        assert_eq!(Release::new(16, 0), None);
        assert_eq!(Release::new(0, 4096), None);
        for bad in ["", "1", "1.", ".1", "1.2.3", "16.0", "0.4096", "0.10000", "a.1", "0.-1", " 0.1", "0.1 "] {
            assert_eq!(Release::parse(bad), None, "{bad:?}");
        }
        let fw = room_unit::FW_VERSION;
        assert_eq!(fw.kind, Kind::Release);
        assert_eq!(fw.display(0x0100).to_string(), "0.256");
        assert_eq!(update::UPDATE_VERSION.parse("0.300"), Ok(300));
        assert_eq!(update::UPDATE_VERSION.parse("1.0"), Ok(0x1000));
        assert_eq!(update::UPDATE_VERSION.parse("243"), Ok(243), "the raw number is taken too");
        assert_eq!(update::UPDATE_VERSION.parse("0.4096"), Err(ParseError::Invalid));
    }

    #[test]
    fn versions_are_major_dot_minor() {
        assert_eq!(PROTOCOL_VERSION, u16::from(PROTOCOL_MAJOR) << 8 | u16::from(PROTOCOL_MINOR));
        let v = room_unit::PROTOCOL_VERSION;
        assert_eq!(v.display(0x0102).to_string(), "1.2");
        assert_eq!(v.parse("1.2"), Ok(0x0102));
        assert_eq!(v.parse("0.256"), Err(ParseError::Invalid), "a protocol's minor is a byte");
        assert!(compatible(PROTOCOL_VERSION + 1), "a later minor only adds registers");
        assert!(!compatible(PROTOCOL_VERSION + 0x0100));
        assert!(!compatible(PROTOCOL_VERSION - 0x0100));
    }

    #[test]
    fn a_register_added_later_is_absent_on_an_older_device() {
        let r = room_unit::WALL_MIN;
        assert_eq!(r.since_minor, 1);
        assert!(!r.present_on(0x0100));
        assert!(r.present_on(0x0101));
        assert!(r.present_on(0x0102));
        assert!(room_unit::SETPOINT_BASELINE.present_on(0x0100), "the first registers are everywhere");
        for block in [&room_unit::BLOCK, &coordinator::BLOCK, &update::BLOCK] {
            for r in block.registers {
                assert!(r.present_on(PROTOCOL_VERSION), "{}: added after this build's minor", r.name);
            }
        }
    }

    /// Every device ever deployed is identified and updated through these.
    /// If this test fails, a change is about to cut devices off from updates
    /// (§5.2, §12.7): undo it.
    #[test]
    fn the_header_and_cmd_never_move() {
        use enums::Command;
        for block in [&room_unit::BLOCK, &coordinator::BLOCK] {
            let at = |name| block.by_name(name).map(|r| (r.addr, r.ty, r.access, r.kind));
            assert_eq!(
                at("protocol_version"),
                Some((0x0000, Type::U16, Access::Read, Kind::Version)),
                "{}",
                block.name
            );
            assert_eq!(at("device_type"), Some((0x0001, Type::U16, Access::Read, Kind::Enum(&enums::DeviceType::DEF))));
            assert_eq!(at("fw_version"), Some((0x0002, Type::U16, Access::Read, Kind::Release)));
            assert_eq!(
                at("cmd"),
                Some((0x0060, Type::U16, Access::Write, Kind::Enum(&Command::DEF))),
                "{}",
                block.name
            );
        }
        assert_eq!(enums::DeviceType::Coordinator.raw(), 1);
        assert_eq!(enums::DeviceType::RoomUnit.raw(), 2);
        assert_eq!(Command::Reboot.raw(), 1);
        assert_eq!(Command::Bootloader.raw(), 2);
        assert_eq!(Command::Baud115200.raw(), 4);
        assert_eq!(Command::Baud9600.raw(), 5);
    }

    /// Every device is updated through these, whatever it runs (§12.7):
    /// once released, they never move. If this test fails, undo the change.
    #[test]
    fn the_update_registers_never_move() {
        use enums::{UpdateControl, UpdateState};
        let at = |name| update::BLOCK.by_name(name).map(|r| (r.addr, r.ty, r.access));
        assert_eq!((update::BASE, update::LEN), (0x0F00, 0x0100));
        assert_eq!(at("update_state"), Some((0x0F00, Type::U16, Access::Read)));
        assert_eq!(at("update_error"), Some((0x0F01, Type::U16, Access::Read)));
        assert_eq!(at("update_capacity"), Some((0x0F02, Type::U32, Access::Read)));
        assert_eq!(at("update_received"), Some((0x0F04, Type::U32, Access::Read)));
        assert_eq!(at("update_size"), Some((0x0F06, Type::U32, Access::ReadWrite)));
        assert_eq!(at("update_version"), Some((0x0F08, Type::U16, Access::ReadWrite)));
        assert_eq!(at("update_control"), Some((0x0F19, Type::U16, Access::Write)));
        assert_eq!(at("update_offset"), Some((0x0F20, Type::U32, Access::Write)));
        let range = |name| update::BLOCK.range(name).map(|r| (r.first, r.last));
        assert_eq!(range("update_sha256"), Some((0x0F09, 0x0F18)));
        assert_eq!(range("update_data"), Some((0x0F22, 0x0F99)));
        assert_eq!(UpdateControl::Begin.raw(), 1);
        assert_eq!(UpdateControl::Apply.raw(), 2);
        assert_eq!(UpdateControl::Abort.raw(), 3);
        assert_eq!(UpdateState::Idle.raw(), 0);
        assert_eq!(UpdateState::Ready.raw(), 2);
        assert_eq!(UpdateState::Trial.raw(), 4);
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
        assert_eq!(img.word(room_unit::HOT_TEMP_AIR.addr), Some((-120i16).cast_unsigned()));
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
    fn every_na_is_its_types_sentinel() {
        for reg in room_unit::REGISTERS.iter().chain(coordinator::REGISTERS) {
            assert!(reg.na.is_none_or(|na| na == reg.ty.na()), "{}", reg.name);
        }
    }

    #[test]
    fn hot_block_is_contiguous_copies_and_grows_only_at_its_end() {
        let hot = room_unit::BLOCK.range("hot").unwrap();
        assert_eq!((hot.first, hot.len()), (0x0070, 8));
        let copies = room_unit::REGISTERS.iter().filter(|reg| hot.contains(reg.addr));
        assert_eq!(copies.clone().map(Reg::words).sum::<u16>(), hot.len(), "no gaps");
        assert!(copies.clone().all(|reg| reg.alias_of.is_some()));
        // The six a coordinator has read since 1.0 keep their places: what
        // was added later follows them (§5.4).
        let first = [
            "hot_change_counter",
            "hot_setpoint_effective",
            "hot_temp_air",
            "hot_humidity",
            "hot_error_flags",
            "hot_override_remaining",
        ];
        assert!(copies.map(|reg| reg.name).take(6).eq(first));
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
