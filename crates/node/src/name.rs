//! A zone's name (§5.7, a proposal of 15.12.2026): what the admin page and
//! HA show for it, set by its parent and kept on its coordinator.
//!
//! Up to [`NAME_BYTES`] bytes of text ([`crate::text`]), as the
//! coordinator's zone page shows them; none shows as the zone's number.
//! Polish words take two bytes a letter where they differ from ASCII, so a
//! name of 24 bytes holds "Łazienka na piętrze" (21).

use crate::text::Text;

/// The registers a name takes.
pub const NAME_REGISTERS: usize = 12;
/// The bytes a name holds.
pub const NAME_BYTES: usize = 2 * NAME_REGISTERS;

/// A zone's name.
pub type Name = Text<NAME_BYTES>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_utf8_padded_with_zeros_and_carried_two_bytes_a_register() {
        let name = Name::of("Łazienka na piętrze").unwrap();
        assert_eq!(name.as_str(), "Łazienka na piętrze");
        assert_eq!(name.word(0), u16::from_be_bytes([0xC5, 0x81]), "Ł, two bytes");
        assert_eq!(name.word(11), 0, "padding");
        assert_eq!(Name::from_bytes(name.bytes()), Some(name), "stored and read back");
        assert!(Name::EMPTY.is_empty() && Name::EMPTY.as_str().is_empty());
        assert_eq!(Name::of(&"x".repeat(NAME_BYTES)).map(|n| n.as_str().len()), Some(NAME_BYTES), "full");
        assert_eq!(Name::of(&"x".repeat(NAME_BYTES + 1)), None, "too long");
    }

    #[test]
    fn only_a_valid_name_is_taken() {
        assert_eq!(Name::of("tab\there"), None, "a control character");
        assert_eq!(Name::of("a\0b"), None, "a 0 byte inside");
        let mut bytes = [0; NAME_BYTES];
        bytes[..2].copy_from_slice(&[0xC5, 0x41]);
        assert_eq!(Name::from_bytes(&bytes), None, "not UTF-8");
        bytes[..3].copy_from_slice(b"a\0b");
        assert_eq!(Name::from_bytes(&bytes), None, "something after the padding");
        assert_eq!(Name::from_bytes(&[0; 10]), None, "part of a name");
    }

    #[test]
    fn a_write_changes_the_registers_it_names_if_the_name_stays_valid() {
        let name = Name::of("Salon").unwrap();
        // "Sa", "lo", "n\0": the last register becomes "a\0".
        assert_eq!(name.written(2, &[u16::from_be_bytes(*b"a\0")]).unwrap().as_str(), "Saloa");
        assert_eq!(name.written(0, &[0]), None, "a 0 byte before \"lon\"");
        assert_eq!(name.written(0, &[0; NAME_REGISTERS]), Some(Name::EMPTY), "cleared");
        assert_eq!(name.written(11, &[0, 0]), None, "past the end");
    }
}
