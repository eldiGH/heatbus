//! The Wi-Fi networks around the root, searched for when the admin page
//! asks (§4.9; a proposal, 21.12.2026), so that a new one is picked rather
//! than typed. In RAM only.
//!
//! **The platform's contract:** the task that drives the Wi-Fi asks
//! [`Nearby::due`] between its joins; told `true`, it searches, adds every
//! access point heard to a [`List`], and gives that to [`Nearby::found`],
//! also where the search failed, with what it has.

use super::SSID_BYTES;
use crate::text::Text;

/// The most networks kept, the strongest.
pub const NEARBY: usize = 18;

/// A network heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    /// Its name.
    pub ssid: Text<SSID_BYTES>,
    /// The signal of its strongest access point, dBm.
    pub rssi_dbm: i16,
    /// Whether that one asks for no password.
    pub open: bool,
}

impl Found {
    const NONE: Found = Found { ssid: Text::EMPTY, rssi_dbm: i16::MIN, open: false };
}

/// The networks heard in one search, the strongest first, each name once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct List {
    found: [Found; NEARBY],
    len: usize,
}

impl List {
    /// None heard.
    pub const EMPTY: List = List { found: [Found::NONE; NEARBY], len: 0 };

    /// The networks.
    pub fn as_slice(&self) -> &[Found] {
        self.found.get(..self.len).unwrap_or_default()
    }

    /// An access point was heard: its name's bytes, its signal, and whether
    /// it asks for no password. One that hides its name, or has one the
    /// settings could not hold, is left out.
    pub fn add(&mut self, ssid: &[u8], rssi_dbm: i16, open: bool) {
        let Some(ssid) = core::str::from_utf8(ssid).ok().and_then(Text::of).filter(|ssid| !ssid.is_empty()) else {
            return;
        };
        if let Some(i) = self.as_slice().iter().position(|f| f.ssid == ssid) {
            if self.found[i].rssi_dbm >= rssi_dbm {
                return;
            }
            self.found.copy_within(i + 1..self.len, i);
            self.len -= 1;
        }
        let at = self.as_slice().partition_point(|f| f.rssi_dbm >= rssi_dbm);
        if at == NEARBY {
            return;
        }
        let kept = self.len.min(NEARBY - 1);
        self.found.copy_within(at..kept, at + 1);
        self.found[at] = Found { ssid, rssi_dbm, open };
        self.len = kept + 1;
    }
}

/// The last search, and whether another is wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nearby {
    wanted: bool,
    list: List,
    scans: u8,
}

impl Nearby {
    /// Not searched yet.
    pub const NONE: Nearby = Nearby { wanted: false, list: List::EMPTY, scans: 0 };

    /// Search: at the platform's next chance.
    pub const fn ask(&mut self) {
        self.wanted = true;
    }

    /// Whether to search now: said once for each ask.
    pub const fn due(&mut self) -> bool {
        core::mem::replace(&mut self.wanted, false)
    }

    /// A search ended with `list`.
    pub const fn found(&mut self, list: List) {
        (self.list, self.scans) = (list, self.scans.wrapping_add(1));
    }

    /// The networks the last search found.
    pub fn list(&self) -> &[Found] {
        self.list.as_slice()
    }

    /// Moves with every search that ended.
    pub const fn scans(&self) -> u8 {
        self.scans
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &List) -> Vec<(&str, i16)> {
        list.as_slice().iter().map(|f| (f.ssid.as_str(), f.rssi_dbm)).collect()
    }

    #[test]
    fn each_name_once_the_strongest_first() {
        let mut list = List::EMPTY;
        for (ssid, rssi) in [("far", -85), ("home", -70), ("near", -40), ("home", -55), ("home", -90), ("far", -84)] {
            list.add(ssid.as_bytes(), rssi, false);
        }
        assert_eq!(names(&list), [("near", -40), ("home", -55), ("far", -84)]);
        list.add(b"near", -30, true);
        assert!(list.as_slice()[0].open && list.as_slice().len() == 3, "as its strongest access point is");
    }

    #[test]
    fn a_name_the_settings_cannot_hold_is_left_out() {
        let mut list = List::EMPTY;
        for ssid in [&b""[..], &[0; 8], b"a\tb", &[0xFF, 0xFE], &[b'x'; 33]] {
            list.add(ssid, -40, false);
        }
        assert_eq!(list, List::EMPTY);
        list.add(&[b'x'; SSID_BYTES], -40, false);
        assert_eq!(list.as_slice().len(), 1);
    }

    #[test]
    fn a_crowd_leaves_the_strongest() {
        let mut list = List::EMPTY;
        for i in 0..40_i16 {
            // Out of order: 7 and 40 share no factor.
            let rssi = -99 + (i * 7) % 40;
            list.add(format!("n{rssi}").as_bytes(), rssi, false);
        }
        let kept: Vec<i16> = list.as_slice().iter().map(|f| f.rssi_dbm).collect();
        assert_eq!(kept, (0..NEARBY).map(|i| -60 - i16::try_from(i).unwrap()).collect::<Vec<_>>());
    }

    #[test]
    fn a_search_is_due_once_for_an_ask() {
        let mut nearby = Nearby::NONE;
        assert!(!nearby.due());
        nearby.ask();
        assert!(nearby.due() && !nearby.due());
        nearby.found(List::EMPTY);
        assert_eq!(nearby.scans(), 1);
    }
}
