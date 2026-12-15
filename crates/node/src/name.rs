//! A zone's name (§5.7, a proposal of 15.12.2026): what the admin page and
//! HA show for it, set by its parent and kept on its coordinator.
//!
//! Up to [`NAME_BYTES`] bytes of UTF-8, padded with 0 bytes, carried two to
//! a register, the earlier in the high byte, as the coordinator's zone page
//! shows them. All 0 is no name, which shows as the zone's number. A name
//! is valid UTF-8 without control characters, and its first 0 byte ends it:
//! what follows is padding, all 0. Polish words take two bytes a letter
//! where they differ from ASCII, so a name of 24 bytes holds "Łazienka na
//! piętrze" (21).

/// The registers a name takes.
pub const NAME_REGISTERS: usize = 12;
/// The bytes a name holds.
pub const NAME_BYTES: usize = 2 * NAME_REGISTERS;

/// A zone's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Name([u8; NAME_BYTES]);

impl Name {
    /// No name.
    pub const EMPTY: Name = Name([0; NAME_BYTES]);

    /// The name of `bytes`, padding included, if valid: a whole name's
    /// length, UTF-8 without control characters up to its first 0 byte,
    /// and only 0 bytes after it.
    pub fn from_bytes(bytes: &[u8]) -> Option<Name> {
        let bytes: [u8; NAME_BYTES] = bytes.try_into().ok()?;
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(NAME_BYTES);
        let (text, padding) = bytes.split_at(end);
        let text = core::str::from_utf8(text).ok()?;
        (padding.iter().all(|&b| b == 0) && !text.chars().any(char::is_control)).then_some(Name(bytes))
    }

    /// The name of `text`, if it fits and is valid.
    pub fn of(text: &str) -> Option<Name> {
        let mut bytes = [0; NAME_BYTES];
        bytes.get_mut(..text.len())?.copy_from_slice(text.as_bytes());
        (!text.contains('\0')).then_some(())?;
        Name::from_bytes(&bytes)
    }

    /// The name as text, empty for none.
    pub fn as_str(&self) -> &str {
        let end = self.0.iter().position(|&b| b == 0).unwrap_or(NAME_BYTES);
        // Valid by construction; an empty name otherwise.
        core::str::from_utf8(&self.0[..end]).unwrap_or_default()
    }

    /// Whether it is no name.
    pub const fn is_empty(&self) -> bool {
        self.0[0] == 0
    }

    /// Its bytes, padding included: what is stored.
    pub const fn bytes(&self) -> &[u8; NAME_BYTES] {
        &self.0
    }

    /// Its register `i`, 0 past the last.
    pub fn word(&self, i: usize) -> u16 {
        match self.0.get(2 * i..2 * i + 2) {
            Some(&[hi, lo]) => u16::from_be_bytes([hi, lo]),
            _ => 0,
        }
    }

    /// The name with `values` written from its register `first`, if they
    /// lie within it and the name they leave is valid.
    pub fn written(&self, first: usize, values: &[u16]) -> Option<Name> {
        let mut bytes = self.0;
        let span = bytes.get_mut(2 * first..2 * (first + values.len()))?;
        for (pair, value) in span.chunks_exact_mut(2).zip(values) {
            pair.copy_from_slice(&value.to_be_bytes());
        }
        Name::from_bytes(&bytes)
    }
}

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
