//! The coordinators' names (§5.7; a proposal, 24.12.2026): what the admin
//! page, the tool and Home Assistant call a coordinator, "Downstairs" in
//! place of "Coordinator" with its path.
//!
//! A name belongs to a place in the tree, not to a board (owner,
//! 24.12.2026): each coordinator keeps its own and that of every
//! coordinator below it, by path, in its own region (§12.8 region 0), and
//! a parent writes each to the child its path leads through, without that
//! hop, when it changes and whenever the child restarts
//! (`ChildPoller::want_names`). So a board replaced gets the name of its
//! place, and any coordinator knows the names of its subtree.
//!
//! Names only go down. One taken away stays as an empty name, so that it
//! is taken away below too; with no room left, an empty one makes way, and
//! is then taken away below by the next round of all the names
//! ([`crate::poll::naming`]). A round is how a board's names are replaced
//! by its place's: between `begin` and `end` of `board_names_sync` its
//! parent writes them all, and at `end` the board forgets those below it
//! that were not written ([`Syncing`]).

use heatbus_protocol::path::Path;
use heatbus_store::entries::{Entries, EntryError, Writer};

use crate::name::{NAME_BYTES, Name};
use crate::stored;

/// How many coordinators below it a coordinator keeps the name of.
pub const BOARDS: usize = 16;

const _: () = assert!(
    BOARDS == stored::BOARD_NAMES.end as usize - stored::BOARD_NAMES.start as usize && BOARDS <= u16::BITS as usize,
    "a tag a name, and a bit in a poller's sets"
);

/// A stored name below: its path, then the name.
const ENTRY_BYTES: usize = 4 + NAME_BYTES;

/// The names of the coordinators below one, each in a place of its own
/// that it keeps while it is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Below([Option<(Path, Name)>; BOARDS]);

impl Below {
    /// No name.
    pub const NONE: Below = Below([None; BOARDS]);

    /// The name kept in place `i`, with its coordinator's path.
    pub fn get(&self, i: usize) -> Option<(Path, Name)> {
        self.0.get(i).copied().flatten()
    }

    /// Every name kept, an empty one included, with its place.
    pub fn iter(&self) -> impl Iterator<Item = (usize, Path, Name)> + '_ {
        self.0.iter().enumerate().filter_map(|(i, entry)| entry.map(|(path, name)| (i, path, name)))
    }

    /// The places in use, bit i for place i.
    pub fn places(&self) -> u16 {
        self.iter().fold(0, |places, (i, ..)| places | 1 << i)
    }

    /// The place of the name of the coordinator at `path`.
    pub fn place(&self, path: Path) -> Option<usize> {
        self.iter().find(|&(_, p, _)| p == path).map(|(i, ..)| i)
    }

    /// Give up the `places` (bit i for place i): whether any was in use.
    pub fn forget(&mut self, places: u16) -> bool {
        let before = *self;
        for (i, entry) in self.0.iter_mut().enumerate() {
            if places & 1 << i != 0 {
                *entry = None;
            }
        }
        *self != before
    }

    /// Those of them below the child on `port`, each in its place, by its
    /// path from that child: what the child is to hold.
    #[must_use]
    pub fn through(&self, port: u8) -> Below {
        Below(self.0.map(|entry| entry.filter(|(path, _)| path.first() == Some(port)).map(|(p, n)| (p.rest(), n))))
    }
}

/// There is no room for another name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Full;

/// A round of the names being written by a parent: the places below whose
/// names were there at `begin` and are not written yet. They go at `end`,
/// and make way for a name with no room meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Syncing(u16);

impl Syncing {
    /// No round: nothing goes.
    pub const NONE: Syncing = Syncing(0);

    /// A round begins over `names`.
    pub fn begin(names: &Names) -> Syncing {
        Syncing(names.below.places())
    }

    /// Call the coordinator at `path` `name` in `names`, as
    /// [`Names::set`], within this round: whether that changed anything.
    pub fn set(&mut self, names: &mut Names, path: Path, name: Name) -> Result<bool, Full> {
        let changed = match names.set(path, name) {
            // One the parent has not named makes way.
            Err(Full) if self.0 != 0 => {
                let place = 1 << self.0.trailing_zeros();
                names.below.forget(place);
                self.0 &= !place;
                names.set(path, name)?;
                true
            }
            other => other?,
        };
        if let Some(i) = names.below.place(path) {
            self.0 &= !(1 << i);
        }
        Ok(changed)
    }

    /// The round ends: `names` lose those not written in it. Whether any
    /// went.
    pub fn end(&mut self, names: &mut Names) -> bool {
        names.below.forget(core::mem::take(&mut self.0))
    }
}

/// A coordinator's name, and those of the coordinators below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Names {
    /// Its own; empty for none.
    pub own: Name,
    /// Those below it.
    pub below: Below,
}

impl Names {
    /// No name.
    pub const DEFAULT: Names = Names { own: Name::EMPTY, below: Below::NONE };

    /// The name of the coordinator at `path` from here; empty for none.
    pub fn of(&self, path: Path) -> Name {
        if path.is_here() {
            return self.own;
        }
        self.below.iter().find(|&(_, p, _)| p == path).map_or(Name::EMPTY, |(_, _, name)| name)
    }

    /// Call the coordinator at `path` `name`, empty for none: whether that
    /// changed anything.
    pub fn set(&mut self, path: Path, name: Name) -> Result<bool, Full> {
        if path.is_here() {
            return Ok(core::mem::replace(&mut self.own, name) != name);
        }
        let entries = &mut self.below.0;
        if let Some(entry) = entries.iter_mut().flatten().find(|(p, _)| *p == path) {
            return Ok(core::mem::replace(&mut entry.1, name) != name);
        }
        if name.is_empty() {
            return Ok(false);
        }
        // A free place, else one whose name was taken away.
        let free = entries.iter().position(Option::is_none);
        let i = free.or_else(|| entries.iter().position(|e| e.is_some_and(|(_, n)| n.is_empty()))).ok_or(Full)?;
        entries[i] = Some((path, name));
        Ok(true)
    }

    /// Store what was set.
    pub(crate) fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        if !self.own.is_empty() {
            w.put(stored::BOARD_NAME, self.own.bytes())?;
        }
        for (tag, entry) in stored::BOARD_NAMES.zip(&self.below.0) {
            if let Some((path, name)) = entry {
                let mut value = [0; ENTRY_BYTES];
                value[..4].copy_from_slice(&path.raw().to_be_bytes());
                value[4..].copy_from_slice(name.bytes());
                w.put(tag, &value)?;
            }
        }
        Ok(())
    }

    /// The names `entries` hold.
    pub(crate) fn from_entries(entries: Entries<'_>) -> Names {
        let mut names = Names::DEFAULT;
        names.own = entries.get(stored::BOARD_NAME).and_then(Name::from_bytes).unwrap_or(Name::EMPTY);
        for (tag, entry) in stored::BOARD_NAMES.zip(&mut names.below.0) {
            *entry = entries.get(tag).and_then(below);
        }
        names
    }

    /// Whether [`Names::from_entries`] takes `value` under `tag`.
    pub(crate) fn takes(tag: u16, value: &[u8]) -> bool {
        if tag == stored::BOARD_NAME {
            Name::from_bytes(value).is_some()
        } else {
            stored::BOARD_NAMES.contains(&tag) && below(value).is_some()
        }
    }
}

/// A name below as stored, if it is one.
fn below(value: &[u8]) -> Option<(Path, Name)> {
    let (path, name) = value.split_first_chunk::<4>()?;
    let path = Path::from_raw(u32::from_be_bytes(*path)).ok().filter(|path| !path.is_here())?;
    Some((path, Name::from_bytes(name)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_store::entries::read;

    #[test]
    fn a_round_replaces_the_names_below_and_those_not_written_make_way() {
        let mut names = Names::DEFAULT;
        names.set(Path::HERE, name("Old place")).unwrap();
        for i in 1..=15 {
            names.set(path(&[1, i]), name("brought along")).unwrap();
        }
        names.set(path(&[2]), name("Loft")).unwrap();
        let mut round = Syncing::begin(&names);
        assert_eq!(round.set(&mut names, Path::HERE, Name::EMPTY), Ok(true));
        assert_eq!(round.set(&mut names, path(&[2]), name("Loft")), Ok(false), "as it was: nothing to store");
        assert_eq!(round.set(&mut names, path(&[3]), name("Shed")), Ok(true), "one not written yet made way");
        assert!(round.end(&mut names));
        let kept: Vec<_> = names.below.iter().map(|(_, p, n)| (p, n)).collect();
        assert_eq!(kept, [(path(&[3]), name("Shed")), (path(&[2]), name("Loft"))]);
        assert!(names.own.is_empty());
        assert!(!round.end(&mut names), "an end without a begin forgets nothing");
        assert_eq!(round.set(&mut names, path(&[4]), name("x")), Ok(true), "outside a round, as ever");
    }

    fn path(hops: &[u8]) -> Path {
        Path::from_hops(hops).unwrap()
    }

    fn name(text: &str) -> Name {
        Name::of(text).unwrap()
    }

    #[test]
    fn a_name_is_kept_by_path_and_goes_down_without_the_childs_hop() {
        let mut names = Names::DEFAULT;
        assert_eq!(names.set(Path::HERE, name("Cellar")), Ok(true));
        assert_eq!(names.set(path(&[3]), name("Downstairs")), Ok(true));
        assert_eq!(names.set(path(&[3, 2]), name("Attic")), Ok(true));
        assert_eq!(names.set(path(&[4]), name("Garage")), Ok(true));
        assert_eq!(names.set(path(&[4]), name("Garage")), Ok(false), "as it was");
        assert_eq!(names.of(Path::HERE).as_str(), "Cellar");
        assert_eq!(names.of(path(&[3, 2])).as_str(), "Attic");
        assert!(names.of(path(&[5])).is_empty());
        let through = names.below.through(3);
        assert_eq!(through.get(0), Some((Path::HERE, name("Downstairs"))), "the child's own");
        assert_eq!(through.get(1), Some((path(&[2]), name("Attic"))));
        assert_eq!(through.get(2), None, "another child's");
    }

    #[test]
    fn a_name_taken_away_stays_empty_until_its_place_is_needed() {
        let mut names = Names::DEFAULT;
        for port in 1..=15 {
            assert_eq!(names.set(path(&[port]), name("x")), Ok(true));
        }
        assert_eq!(names.set(path(&[1, 1]), name("x")), Ok(true));
        assert_eq!(names.set(path(&[1, 2]), name("y")), Err(Full));
        assert_eq!(names.set(path(&[1, 2]), Name::EMPTY), Ok(false), "none, as before");
        assert_eq!(names.set(path(&[7]), Name::EMPTY), Ok(true));
        assert_eq!(names.below.through(7).get(6), Some((Path::HERE, Name::EMPTY)), "to be taken away below too");
        assert_eq!(names.set(path(&[1, 2]), name("y")), Ok(true), "in the empty one's place");
        assert_eq!(names.below.get(6), Some((path(&[1, 2]), name("y"))));
    }

    #[test]
    fn names_are_read_back_as_stored_and_only_valid_ones_are_taken() {
        let mut names = Names::DEFAULT;
        names.set(Path::HERE, name("Piwnica")).unwrap();
        names.set(path(&[3]), name("Parter")).unwrap();
        names.set(path(&[3, 1]), name("Piętro")).unwrap();
        names.set(path(&[3]), Name::EMPTY).unwrap();
        let mut buf = [0; 1024];
        let mut w = Writer::new(&mut buf).unwrap();
        names.encode(&mut w).unwrap();
        let payload = w.finish();
        assert_eq!(Names::from_entries(read(payload).entries().unwrap()), names);
        let mut value = [0; ENTRY_BYTES];
        assert!(!Names::takes(stored::BOARD_NAMES.start, &value), "no path");
        value[3] = 3;
        assert!(Names::takes(stored::BOARD_NAMES.start, &value));
        assert!(!Names::takes(stored::BOARD_NAMES.start, &value[..10]), "another length is a newer firmware's");
        assert!(!Names::takes(stored::BOARD_NAMES.end, &value), "a name of a newer firmware");
        assert!(Names::takes(stored::BOARD_NAME, &[0; NAME_BYTES]));
    }
}
