//! Where the temperature of each of a zone's levels was last changed from,
//! and when (§8.7: the admin must be able to see it).
//!
//! A coordinator notes it for every zone it holds, as the change reaches
//! it: at the wall where it read the change from the zone's room unit, or
//! took it from the child coordinator the unit is below; from the admin
//! page or over MQTT where the root carried the change out; over the bus
//! where its registers were written, by a tool on a port or by the
//! coordinator above. So each coordinator tells it as it saw it, and only
//! the root, which carries out what the page and MQTT ask, knows those
//! two apart. It is stored with the zone and is no setting: nothing of it
//! is on the wire, no parent passes it down, and it is in no backup.
//!
//! The time is the noting coordinator's clock, a second or two after a
//! change made below it; none where the clock was not set.

use heatbus_control::levels::{LEVELS, Level};

/// Where a change came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum By {
    /// Nothing noted: never changed, or changed before this was kept.
    #[default]
    Unknown,
    /// The zone's room unit: a hand at the wall.
    Wall,
    /// The admin page.
    Page,
    /// MQTT: Home Assistant.
    Mqtt,
    /// The coordinator's registers: a tool, or the coordinator above.
    Bus,
}

impl By {
    /// As stored, and as the admin page's feed tells it.
    pub const fn raw(self) -> u8 {
        match self {
            By::Unknown => 0,
            By::Wall => 1,
            By::Page => 2,
            By::Mqtt => 3,
            By::Bus => 4,
        }
    }

    /// The source stored as `raw`; one this release does not know is
    /// unknown.
    pub const fn from_raw(raw: u8) -> By {
        match raw {
            1 => By::Wall,
            2 => By::Page,
            3 => By::Mqtt,
            4 => By::Bus,
            _ => By::Unknown,
        }
    }
}

/// A level's last change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Changed {
    /// Where it came from.
    pub by: By,
    /// When, in seconds since 2000-01-01 00:00 UTC; `None` where the clock
    /// was not set then.
    pub at_utc_s: Option<u32>,
}

impl Changed {
    /// Nothing noted.
    pub const NEVER: Changed = Changed { by: By::Unknown, at_utc_s: None };
}

/// The last change of each of a zone's levels, Normal's first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Changes {
    /// Each level's time, 0 for none.
    at: [u32; LEVELS],
    /// Each level's source, as [`By::raw`]. Apart from the times, so that
    /// a zone's are 40 bytes of a coordinator's RAM, not 96.
    by: [u8; LEVELS],
}

impl Changes {
    /// Nothing noted of any level.
    pub const NONE: Changes = Changes { at: [0; LEVELS], by: [0; LEVELS] };

    /// How many bytes they are stored in: a level's source, then its time,
    /// high byte first, 0 for none.
    pub const BYTES: usize = 5 * LEVELS;

    /// The last change of `level`.
    pub const fn of(&self, level: Level) -> Changed {
        let i = level.number() as usize;
        let at = self.at[i];
        Changed { by: By::from_raw(self.by[i]), at_utc_s: if at == 0 { None } else { Some(at) } }
    }

    /// Note that `level` changed.
    pub const fn note(&mut self, level: Level, changed: Changed) {
        let i = level.number() as usize;
        self.by[i] = changed.by.raw();
        self.at[i] = match changed.at_utc_s {
            Some(at) => at,
            None => 0,
        };
    }

    /// As stored.
    pub fn bytes(&self) -> [u8; Changes::BYTES] {
        let mut bytes = [0; Changes::BYTES];
        for (chunk, (by, at)) in bytes.chunks_exact_mut(5).zip(self.by.iter().zip(&self.at)) {
            chunk[0] = *by;
            chunk[1..].copy_from_slice(&at.to_be_bytes());
        }
        bytes
    }

    /// Those of [`Changes::bytes`], if they are whole.
    pub fn from_bytes(bytes: &[u8]) -> Option<Changes> {
        let bytes: &[u8; Changes::BYTES] = bytes.try_into().ok()?;
        let mut changes = Changes::NONE;
        for (chunk, (by, at)) in bytes.chunks_exact(5).zip(changes.by.iter_mut().zip(&mut changes.at)) {
            // A source this release does not know is kept as unknown.
            *by = By::from_raw(chunk[0]).raw();
            *at = u32::from_be_bytes([chunk[1], chunk[2], chunk[3], chunk[4]]);
        }
        Some(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_changes_are_stored_and_read_back() {
        let mut changes = Changes::NONE;
        assert_eq!(Changes::from_bytes(&changes.bytes()), Some(changes));
        let third = Level::new(3).unwrap();
        changes.note(Level::NORMAL, Changed { by: By::Wall, at_utc_s: Some(851_000_000) });
        changes.note(third, Changed { by: By::Mqtt, at_utc_s: None });
        let bytes = changes.bytes();
        assert_eq!(bytes[..5], [1, 0x32, 0xB9, 0x3A, 0xC0]);
        let read = Changes::from_bytes(&bytes).unwrap();
        assert_eq!(read, changes);
        assert_eq!(read.of(third), Changed { by: By::Mqtt, at_utc_s: None });
        assert_eq!(read.of(Level::new(1).unwrap()), Changed::NEVER);
        assert_eq!(Changes::from_bytes(&bytes[1..]), None, "not whole");
    }

    #[test]
    fn a_source_of_a_later_release_is_unknown() {
        for by in [By::Unknown, By::Wall, By::Page, By::Mqtt, By::Bus] {
            assert_eq!(By::from_raw(by.raw()), by);
        }
        assert_eq!(By::from_raw(200), By::Unknown);
    }
}
