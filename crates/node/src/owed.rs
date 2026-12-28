//! Which of a zone's levels a coordinator still owes the coordinators
//! below it (§8.7): their temperature changed here, and a child the zone is
//! kept on has not taken it yet.
//!
//! A level's temperature flows both ways, the last change winning, and a
//! parent knows its own change from the child's by what both last agreed on
//! ([`crate::poll::child::ZoneSync`]). That is in RAM: a parent that
//! restarts, or finds a child that did, has forgotten it, and would take the
//! child's older temperature for a change at the wall (bench, 17.12.2026).
//! So the levels owed are kept with the zone, in flash with it: those go
//! down, and of the others the child's wins.
//!
//! Marked wherever a level's new temperature is noted
//! ([`Zone::note_levels`](crate::config::Zone::note_levels)), and settled
//! once every child the zone leads through holds it, at once where it leads
//! through none. That usually takes less than the two seconds after which
//! the zone is saved, so nothing of it is stored; only a restart meanwhile,
//! or a child out of reach, leaves a mark in flash. No setting: nothing of
//! it is on the wire or in a backup.

use heatbus_control::levels::{LEVELS, Level};

/// The levels of a zone still owed below, bit n for level n.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Owed(u8);

const _: () = assert!(LEVELS <= u8::BITS as usize, "a level is a bit");

impl Owed {
    /// Nothing owed.
    pub const NONE: Owed = Owed(0);

    /// Whether any level is.
    pub const fn any(self) -> bool {
        self.0 != 0
    }

    /// Whether `level` is.
    pub const fn has(self, level: Level) -> bool {
        self.0 & 1 << level.number() != 0
    }

    /// `level` changed here.
    pub const fn mark(&mut self, level: Level) {
        self.0 |= 1 << level.number();
    }

    /// `level` is held below, or out of use.
    pub const fn settle(&mut self, level: Level) {
        self.0 &= !(1 << level.number());
    }

    /// The levels of either.
    #[must_use]
    pub const fn union(self, other: Owed) -> Owed {
        Owed(self.0 | other.0)
    }

    /// Those of these that are not in `other`.
    #[must_use]
    pub const fn without(self, other: Owed) -> Owed {
        Owed(self.0 & !other.0)
    }

    /// As stored, a byte.
    pub const fn bytes(self) -> [u8; 1] {
        [self.0]
    }

    /// Those of [`Owed::bytes`], if it is a byte and there are any.
    pub fn from_bytes(bytes: &[u8]) -> Option<Owed> {
        let &[bits] = bytes else { return None };
        (bits != 0).then_some(Owed(bits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_marked_is_owed_until_it_is_settled_and_is_stored_as_a_bit() {
        let mut owed = Owed::NONE;
        let third = Level::new(3).unwrap();
        owed.mark(Level::NORMAL);
        owed.mark(third);
        assert_eq!((owed.has(Level::NORMAL), owed.has(third), owed.has(Level::new(1).unwrap())), (true, true, false));
        assert_eq!(owed.bytes(), [0b1001]);
        assert_eq!(Owed::from_bytes(&owed.bytes()), Some(owed));
        let mut one = Owed::NONE;
        one.mark(third);
        assert_eq!((owed.without(one).bytes(), owed.without(one).union(one)), ([0b0001], owed));
        owed.settle(third);
        owed.settle(Level::NORMAL);
        assert_eq!(owed, Owed::NONE);
        assert_eq!(Owed::from_bytes(&owed.bytes()), None, "nothing is not stored");
        assert_eq!(Owed::from_bytes(&[1, 0]), None);
    }
}
