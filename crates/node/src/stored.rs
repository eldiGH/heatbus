//! What heatbus's tags mean in a stored record (§12.8): the entries of
//! `heatbus_store::entries`, on every board and in every region.
//!
//! A tag falls in one of three spaces:
//! - [`OWN`]: the device's own register at the tag's address, its value
//!   the register's words as on the wire (big-endian, high word first);
//! - [`ROOM_UNIT`]: a room-unit register at the address `tag - ROOM_UNIT`,
//!   in the same form, as a coordinator keeps it on its units;
//! - [`ITEMS`] and up: values with no register, each listed here, never
//!   reused.
//!
//! A value at its default has no entry (`heatbus_store::entries::Settings`).
//! A register's value is read back only at its width and only if a write
//! would take it ([`Reg::accepts`]); otherwise its default applies. A
//! register keeps its address for good (a move is a new major protocol
//! version), so its tag does too.

use heatbus_registers::Reg;
use heatbus_store::entries::{Entries, EntryError, Writer};

/// The device's own registers, by address.
pub const OWN: u16 = 0x0000;
/// Room-unit registers as a coordinator keeps them on its units.
pub const ROOM_UNIT: u16 = 0x1000;
/// The first tag of the items with no register.
pub const ITEMS: u16 = 0x2000;

/// A zone's condensation guard (§10.5): the margin over the dew point,
/// i16 in 0.1 K, or 0x8000 with the guard off. A coordinator's zone region.
pub const CONDENSATION_MARGIN: u16 = ITEMS;

/// The tag of `reg` in `space`.
pub const fn tag(space: u16, reg: &Reg) -> u16 {
    assert!(reg.addr < ROOM_UNIT, "register addresses lie below the first tag space's end");
    space + reg.addr
}

/// Store `reg`'s raw bits under its tag in `space`.
pub fn put_register(w: &mut Writer<'_>, space: u16, reg: &Reg, bits: u32) -> Result<(), EntryError> {
    let bytes = bits.to_be_bytes();
    let width = 2 * usize::from(reg.words());
    w.put(tag(space, reg), &bytes[bytes.len() - width..])
}

/// `reg`'s raw bits stored under its tag in `space`, if they are there at
/// its width and a write would take them.
pub fn register(entries: Entries<'_>, space: u16, reg: &Reg) -> Option<u32> {
    let value = entries.get(tag(space, reg))?;
    if value.len() != 2 * usize::from(reg.words()) {
        return None;
    }
    let bits = value.iter().fold(0, |bits, &b| (bits << 8) | u32::from(b));
    reg.accepts(bits).then_some(bits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_registers::{coordinator, room_unit as ru};
    use heatbus_store::entries::{Stored, read};

    #[test]
    fn every_register_has_a_tag_in_its_space() {
        for reg in ru::REGISTERS.iter().chain(coordinator::REGISTERS) {
            assert!(reg.last() < ROOM_UNIT, "{}", reg.name);
        }
    }

    #[test]
    fn a_register_is_stored_as_on_the_wire_and_read_back_if_a_write_would_take_it() {
        let mut buf = [0; 32];
        let mut w = Writer::new(&mut buf).unwrap();
        put_register(&mut w, ROOM_UNIT, &ru::SETPOINT_MIN, 165).unwrap();
        put_register(&mut w, OWN, &ru::LOCAL_TIME, 0x0102_0304).unwrap();
        put_register(&mut w, OWN, &ru::SETPOINT_MAX, 400).unwrap();
        let payload = w.finish();
        assert_eq!(payload[1..7], [0x07, 0x10, 2, 0, 0, 165], "tag 0x1007, big-endian value");
        let Stored::Entries(e) = read(payload) else { panic!() };
        assert_eq!(register(e, ROOM_UNIT, &ru::SETPOINT_MIN), Some(165));
        assert_eq!(register(e, OWN, &ru::SETPOINT_MIN), None, "another space");
        assert_eq!(register(e, OWN, &ru::LOCAL_TIME), Some(0x0102_0304), "two words, high first");
        assert_eq!(register(e, OWN, &ru::SETPOINT_MAX), None, "40.0 °C: no write would take it");
    }
}
