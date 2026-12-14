//! What a record holds: a format byte, then entries, each a tag and a
//! value. The framing is the same on every board and in every region; what
//! a tag means is the user's (`heatbus_node::stored` for heatbus).
//!
//! A payload is [`FORMAT`], then entries to its end. An entry is its tag
//! (u16), its value's length in bytes (u16), both little-endian, and the
//! value. A tag appears at most once; a reader takes the first.
//!
//! The rules that keep stored data readable across firmware updates and
//! rollbacks:
//! - a tag keeps its meaning for good. New data gets a new tag; a tag no
//!   longer used is never given to anything else;
//! - only a value that was set is stored, whatever it was set to, even the
//!   default's value (owner, 14.12.2026). A missing entry is the default,
//!   whatever the firmware reading it takes the default to be, so a
//!   firmware update that changes a default changes it only where nobody
//!   set the value ([`Settings`]);
//! - a reader takes a value only at the length it expects and if it is
//!   valid, and the default otherwise;
//! - a save carries over every entry of the previous record that this
//!   firmware does not take ([`Writer::carry`], [`Settings::takes`]): a tag
//!   it does not know, or a value it cannot read, such as a colour a newer
//!   firmware added. An older firmware keeps what a newer one stored, and
//!   the newer one finds it again after a rollback and a roll forward. An
//!   entry it takes but did not write is a value reset to its default, and
//!   is dropped;
//! - [`FORMAT`] changes only if this framing does. A payload of a newer
//!   format ([`Stored::Newer`]) was written by a newer firmware: read it as
//!   nothing, and never write over it.

use core::fmt;

/// The framing of entries this firmware writes.
pub const FORMAT: u8 = 1;
/// An entry's tag and length.
const HEADER: usize = 4;

/// A payload as read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stored<'a> {
    /// Entries in this firmware's format.
    Entries(Entries<'a>),
    /// A newer format: read it as nothing, and do not write over it.
    Newer,
    /// No entries: an empty payload, or a layout before [`FORMAT`] 1.
    Unreadable,
}

impl<'a> Stored<'a> {
    /// The entries, where the payload holds any this firmware can read.
    pub const fn entries(self) -> Option<Entries<'a>> {
        match self {
            Stored::Entries(e) => Some(e),
            Stored::Newer | Stored::Unreadable => None,
        }
    }
}

/// Read `payload`.
pub const fn read(payload: &[u8]) -> Stored<'_> {
    match payload.split_first() {
        Some((&FORMAT, rest)) => Stored::Entries(Entries { bytes: rest }),
        Some((&format, _)) if format > FORMAT => Stored::Newer,
        _ => Stored::Unreadable,
    }
}

/// One entry: a tag and its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    /// What the value is.
    pub tag: u16,
    /// The value's bytes.
    pub value: &'a [u8],
}

/// A payload's entries, in order. A truncated entry at the end, which no
/// writer leaves, ends them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entries<'a> {
    bytes: &'a [u8],
}

impl<'a> Entries<'a> {
    /// The value of the first entry with `tag`.
    pub fn get(self, tag: u16) -> Option<&'a [u8]> {
        self.into_iter().find(|e| e.tag == tag).map(|e| e.value)
    }
}

impl<'a> IntoIterator for Entries<'a> {
    type Item = Entry<'a>;
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Iter<'a> {
        Iter { bytes: self.bytes }
    }
}

/// The entries of [`Entries`], one at a time.
#[derive(Clone, Debug)]
pub struct Iter<'a> {
    bytes: &'a [u8],
}

impl<'a> Iterator for Iter<'a> {
    type Item = Entry<'a>;

    fn next(&mut self) -> Option<Entry<'a>> {
        let (header, rest) = self.bytes.split_first_chunk::<HEADER>()?;
        let [t0, t1, l0, l1] = *header;
        let len = usize::from(u16::from_le_bytes([l0, l1]));
        let Some((value, rest)) = rest.split_at_checked(len) else {
            self.bytes = &[];
            return None;
        };
        self.bytes = rest;
        Some(Entry { tag: u16::from_le_bytes([t0, t1]), value })
    }
}

/// Why an entry could not be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum EntryError {
    /// The payload has no room for it.
    Full,
    /// The payload has an entry with this tag already.
    Duplicate(u16),
}

impl fmt::Display for EntryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EntryError::Full => f.write_str("the record has no room for the entry"),
            EntryError::Duplicate(tag) => write!(f, "the record has an entry tagged 0x{tag:04X} already"),
        }
    }
}

impl core::error::Error for EntryError {}

/// Settings that a region holds as entries.
///
/// A value that nobody set has no entry: a firmware takes a missing entry
/// as its own default, so an update that changes a default changes only
/// the values nobody set.
pub trait Settings: Sized {
    /// Write an entry for each value that was set, whatever its value.
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError>;

    /// The settings `payload` holds, each value it lacks, or holds at a
    /// length or value this firmware does not take, unset and at its
    /// default. A payload with no entries this firmware can read gives the
    /// defaults.
    fn from_payload(payload: &[u8]) -> Self;

    /// Whether [`Settings::from_payload`] takes `value` under `tag`. A save
    /// drops the previous record's entry it would take and did not write,
    /// a value reset to its default, and carries over every other.
    fn takes(tag: u16, value: &[u8]) -> bool;
}

/// A payload being written into a buffer: [`FORMAT`], then entries.
#[derive(Debug)]
pub struct Writer<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> Writer<'a> {
    /// Start a payload in `buf`.
    pub fn new(buf: &'a mut [u8]) -> Result<Writer<'a>, EntryError> {
        let first = buf.first_mut().ok_or(EntryError::Full)?;
        *first = FORMAT;
        Ok(Writer { buf, len: 1 })
    }

    /// Add an entry.
    pub fn put(&mut self, tag: u16, value: &[u8]) -> Result<(), EntryError> {
        if self.entries().into_iter().any(|e| e.tag == tag) {
            return Err(EntryError::Duplicate(tag));
        }
        let len = u16::try_from(value.len()).map_err(|_| EntryError::Full)?;
        let end = self.len + HEADER + value.len();
        let room = self.buf.get_mut(self.len..end).ok_or(EntryError::Full)?;
        let (header, rest) = room.split_at_mut(HEADER);
        header[..2].copy_from_slice(&tag.to_le_bytes());
        header[2..].copy_from_slice(&len.to_le_bytes());
        rest.copy_from_slice(value);
        self.len = end;
        Ok(())
    }

    /// Add every entry of `previous`, the record this one replaces, that
    /// this firmware does not take (`takes`, [`Settings::takes`]) and this
    /// payload does not have, as far as they fit. Call it after the entries
    /// of this save. Returns how many did not fit.
    pub fn carry(&mut self, previous: &[u8], takes: impl Fn(u16, &[u8]) -> bool) -> u32 {
        let Stored::Entries(entries) = read(previous) else { return 0 };
        let mut dropped = 0;
        for e in entries.into_iter().filter(|e| !takes(e.tag, e.value)) {
            match self.put(e.tag, e.value) {
                Ok(()) | Err(EntryError::Duplicate(_)) => {}
                Err(EntryError::Full) => dropped += 1,
            }
        }
        dropped
    }

    /// The payload.
    pub fn finish(self) -> &'a [u8] {
        let Writer { buf, len } = self;
        &buf[..len]
    }

    /// The entries written so far.
    fn entries(&self) -> Entries<'_> {
        Entries { bytes: &self.buf[1..self.len] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn entries(payload: &[u8]) -> Vec<(u16, Vec<u8>)> {
        match read(payload) {
            Stored::Entries(e) => e.into_iter().map(|e| (e.tag, e.value.to_vec())).collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn entries_are_read_as_written() {
        let mut buf = [0; 64];
        let mut w = Writer::new(&mut buf).unwrap();
        w.put(0x0007, &[0, 50]).unwrap();
        w.put(0x2000, &[]).unwrap();
        w.put(0x1043, &[0, 1]).unwrap();
        let payload = w.finish();
        assert_eq!(payload[..5], [FORMAT, 0x07, 0x00, 0x02, 0x00], "little-endian tag and length");
        assert_eq!(entries(payload), [(0x0007, vec![0, 50]), (0x2000, vec![]), (0x1043, vec![0, 1])]);
        let Stored::Entries(e) = read(payload) else { unreachable!() };
        assert_eq!((e.get(0x1043), e.get(0x1044)), (Some(&[0, 1][..]), None));
    }

    #[test]
    fn a_tag_is_written_once_and_a_full_payload_takes_nothing() {
        let mut buf = [0; 10];
        let mut w = Writer::new(&mut buf).unwrap();
        w.put(1, &[9]).unwrap();
        assert_eq!(w.put(1, &[8]), Err(EntryError::Duplicate(1)));
        assert_eq!(w.put(2, &[1, 2]), Err(EntryError::Full), "1 + 5 + 6 > 10");
        w.put(2, &[]).unwrap();
        assert_eq!(entries(w.finish()), [(1, vec![9]), (2, vec![])]);
        assert_eq!(Writer::new(&mut []).map(|_| ()), Err(EntryError::Full));
    }

    #[test]
    fn a_save_carries_what_it_does_not_take() {
        // A newer firmware stored tags 1 to 6. This one takes tags 1, 3, 4
        // and 5, but not 5's value 9, which only the newer one knows.
        let takes = |tag, value: &[u8]| [1, 3, 4, 5].contains(&tag) && value != [9];
        let mut newer = [0; 64];
        let mut w = Writer::new(&mut newer).unwrap();
        for (tag, value) in [(1, [1]), (2, [2]), (3, [3]), (4, [4]), (5, [9]), (6, [6])] {
            w.put(tag, &value).unwrap();
        }
        let newer = w.finish().to_vec();
        // It sets 3 and 1, resets 4, leaves 5 alone, and sets 6 over a tag
        // it does not know.
        let mut buf = [0; 64];
        let mut w = Writer::new(&mut buf).unwrap();
        w.put(3, &[33]).unwrap();
        w.put(1, &[11]).unwrap();
        w.put(6, &[66]).unwrap();
        assert_eq!(w.carry(&newer, takes), 0);
        assert_eq!(
            entries(w.finish()),
            [(3, vec![33]), (1, vec![11]), (6, vec![66]), (2, vec![2]), (5, vec![9])],
            "its own values; tags 2 and 5 kept; tag 4 back at its default"
        );
    }

    #[test]
    fn what_does_not_fit_is_dropped_whole() {
        let mut old = [0; 64];
        let mut w = Writer::new(&mut old).unwrap();
        w.put(5, &[0; 20]).unwrap();
        w.put(6, &[6]).unwrap();
        let old = w.finish().to_vec();
        let mut buf = [0; 16];
        let mut w = Writer::new(&mut buf).unwrap();
        w.put(1, &[1, 1]).unwrap();
        assert_eq!(w.carry(&old, |_, _| false), 1, "tag 5 does not fit");
        assert_eq!(entries(w.finish()), [(1, vec![1, 1]), (6, vec![6])]);
    }

    #[test]
    fn a_newer_format_is_left_alone_and_anything_else_holds_nothing() {
        assert_eq!(read(&[FORMAT + 1, 1, 0, 0, 0]), Stored::Newer);
        assert_eq!(read(&[]), Stored::Unreadable);
        assert_eq!(read(&[0, 1, 0, 0xA0]), Stored::Unreadable, "before format 1");
        let mut buf = [0; 16];
        let mut w = Writer::new(&mut buf).unwrap();
        assert_eq!(w.carry(&[FORMAT + 1, 1, 0, 1, 0, 7], |_, _| false), 0);
        assert_eq!(w.finish(), [FORMAT], "nothing carried from a format it cannot read");
    }

    #[test]
    fn a_truncated_entry_ends_them() {
        assert_eq!(entries(&[FORMAT, 1, 0, 1, 0, 9, 2, 0, 5, 0, 1]), [(1, vec![9])]);
    }
}
