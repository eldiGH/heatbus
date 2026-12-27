//! The weeks that rooms share (§8.7; owner, 26.12.2026): up to [`WEEKS`],
//! each a name and a shape, which level applies when, with no temperatures:
//! those stay each room's own, so a turn of the ring changes one room only.
//! A room follows one of them or none.
//!
//! They are the root's and travel nowhere (§12.8 region 6): the coordinator
//! writes a shape into the own week of every zone that follows it, which
//! goes down the tree as any zone's week does
//! ([`crate::coordinator::Coordinator::set_shared_week`]). So the boards
//! below know nothing of sharing, and no room's heating depends on it: a
//! root replaced without its backup leaves every room its week as its own.
//!
//! What holds always, kept by the coordinator: **a zone that follows a week
//! has that week's shape as its own.** A zone whose week becomes another by
//! any other way follows none any more.
//!
//! A week exists while it has a name. Two are there from the start, which
//! no room follows ([`SharedWeeks::DEFAULT`]; their names and hours are a
//! proposal, 27.12.2026). One that was taken away is stored as such, so it
//! stays away; one of the first two that a room began to follow is stored
//! as it stands, so that a release with other hours changes nobody's.
//!
//! On the bus they are served at 0x0E00–0x0EAF ([`SharedWeeks::word`],
//! [`SharedWeeks::written`]): one week at a time, chosen by `shared_week`,
//! then a register a zone. The page has them from the feed
//! (`crate::admin::feed`).

use heatbus_control::levels::{HALF_HOURS_PER_DAY, LEVELS, Level, WEEK_WORDS, Week};
use heatbus_protocol::pdu::{Exception, MAX_WRITE};
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::coordinator as co;
use heatbus_store::entries::{EntryError, Settings, Writer, read};

use crate::config::ZONES;
use crate::name::{NAME_BYTES, NAME_REGISTERS, Name};
use crate::stored::{self, Set};

/// How many weeks rooms can share. Only the root knows it, so it may grow.
pub const WEEKS: usize = 8;
const _: () = assert!(
    WEEKS <= stored::SHARED_WEEKS.end as usize - stored::SHARED_WEEKS.start as usize && WEEKS <= Set::MAX,
    "a tag and a bit a week"
);

/// Where one week's registers start: `shared_week`, which chooses it, its
/// name, then its shape.
pub const PAGE: u16 = co::SHARED_WEEK.addr;
/// The registers of the page: one request reads or writes them all.
pub const PAGE_LEN: usize = 1 + NAME_REGISTERS + WEEK_WORDS;
/// Where the zones' registers start, one a zone.
pub const FOLLOWS: u16 = PAGE + 0x80;

const _: () = assert!(
    PAGE == co::RANGE_SHARED_WEEKS.first
        && PAGE_LEN <= MAX_WRITE as usize
        && PAGE_LEN <= (FOLLOWS - PAGE) as usize
        && FOLLOWS as usize + ZONES <= co::RANGE_SHARED_WEEKS.last as usize + 1,
    "the page and the zones lie in their range, the page in one request"
);

/// The bytes of one week stored: its name, then its shape.
const STORED_BYTES: usize = NAME_BYTES + 2 * WEEK_WORDS;

/// A week that rooms may share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SharedWeek {
    /// What the page calls it; empty where there is no such week.
    pub name: Name,
    /// Which level applies when.
    pub week: Week,
}

impl SharedWeek {
    /// No week.
    pub const NONE: SharedWeek = SharedWeek { name: Name::EMPTY, week: Week::NORMAL };

    /// The night, 22:00 to 06:00, on level 1.
    const NIGHTS: SharedWeek = SharedWeek { name: Name::ascii("Nights"), week: nights() };

    /// The same nights, and Monday to Friday 08:00 to 16:00 on level 2.
    const WORKING_DAYS: SharedWeek =
        SharedWeek { name: Name::ascii("Nights and working days"), week: nights_and_working_days() };

    /// Its register `n` past `shared_week`.
    fn word(&self, n: usize) -> u16 {
        match n.checked_sub(NAME_REGISTERS) {
            None => self.name.word(n),
            Some(i) => self.week.words().get(i).copied().unwrap_or(0),
        }
    }

    /// Its registers after `shared_week`: its name, then its shape.
    pub fn words(&self) -> [u16; PAGE_LEN - 1] {
        core::array::from_fn(|n| self.word(n))
    }

    /// The week of its registers, if its name and shape are valid;
    /// [`SharedWeek::NONE`] for one without a name.
    pub fn from_words(words: &[u16]) -> Option<SharedWeek> {
        let (name, week) = words.split_at_checked(NAME_REGISTERS)?;
        let week = Week::from_words(week.try_into().ok()?)?;
        Some(SharedWeek { name: Name::EMPTY.written(0, name)?, week }.or_none())
    }

    fn bytes(&self) -> [u8; STORED_BYTES] {
        let mut bytes = [0; STORED_BYTES];
        let (name, week) = bytes.split_at_mut(NAME_BYTES);
        name.copy_from_slice(self.name.bytes());
        for (pair, word) in week.chunks_exact_mut(2).zip(self.week.words()) {
            pair.copy_from_slice(&word.to_be_bytes());
        }
        bytes
    }

    /// The week stored as `bytes`, if it is valid; none for one without a
    /// name.
    fn from_bytes(bytes: &[u8]) -> Option<SharedWeek> {
        let bytes: &[u8; STORED_BYTES] = bytes.try_into().ok()?;
        let (name, week) = bytes.split_at(NAME_BYTES);
        let mut words = [0; WEEK_WORDS];
        for (word, pair) in words.iter_mut().zip(week.chunks_exact(2)) {
            *word = u16::from_be_bytes([pair[0], pair[1]]);
        }
        Some(SharedWeek { name: Name::from_bytes(name)?, week: Week::from_words(&words)? }.or_none())
    }

    /// Itself, but no shape without a name.
    const fn or_none(self) -> SharedWeek {
        if self.name.is_empty() { SharedWeek::NONE } else { self }
    }
}

/// Level `number` for `week` on `day`, Monday 0, from the hour `from` to the
/// hour `to`.
const fn painted(mut week: Week, day: usize, from: usize, to: usize, number: u8) -> Week {
    let Some(level) = Level::new(number) else { panic!("no such level") };
    let mut half_hour = 2 * from;
    while half_hour < 2 * to {
        week.set(day * HALF_HOURS_PER_DAY + half_hour, level);
        half_hour += 1;
    }
    week
}

const fn nights() -> Week {
    let mut week = Week::NORMAL;
    let mut day = 0;
    while day < 7 {
        week = painted(painted(week, day, 0, 6, 1), day, 22, 24, 1);
        day += 1;
    }
    week
}

const fn nights_and_working_days() -> Week {
    let mut week = nights();
    let mut day = 0;
    while day < 5 {
        week = painted(week, day, 8, 16, 2);
        day += 1;
    }
    week
}

/// The weeks that rooms share, and which zone follows which.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SharedWeeks {
    weeks: [SharedWeek; WEEKS],
    /// Those of `weeks` that were set, or are followed: only those are
    /// stored.
    set: Set,
    /// The week each zone follows, from 1; 0 for none.
    follows: [u8; ZONES],
}

/// What a write on the bus asks for ([`SharedWeeks::written`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Written {
    /// Week `of` is chosen, and becomes `is` where there is one.
    Week {
        /// Which, from 0.
        of: usize,
        /// What it becomes; [`SharedWeek::NONE`] takes it away.
        is: Option<SharedWeek>,
    },
    /// The zones from this one on follow the weeks written, one a register
    /// ([`followed`]).
    Follow(usize),
}

/// What becomes of each of a zone's levels beside Normal as it begins to
/// follow a week, level 1's first: `None` leaves it, `Some(None)` takes it
/// out of use.
pub type LevelChanges = [Option<Option<DeciCelsius>>; LEVELS - 1];

/// The week that a zone's register `word` says it follows, from 0; `None`
/// for none.
pub fn followed(word: u16) -> Option<usize> {
    usize::from(word).checked_sub(1)
}

impl SharedWeeks {
    /// The two weeks there from the start, followed by none.
    pub const DEFAULT: SharedWeeks = {
        let mut weeks = [SharedWeek::NONE; WEEKS];
        weeks[0] = SharedWeek::NIGHTS;
        weeks[1] = SharedWeek::WORKING_DAYS;
        SharedWeeks { weeks, set: Set::NONE, follows: [0; ZONES] }
    };

    /// Week `i`, from 0; `None` where there is none.
    pub fn get(&self, i: usize) -> Option<&SharedWeek> {
        self.weeks.get(i).filter(|week| !week.name.is_empty())
    }

    /// The week zone `k` follows, from 0; `None` for none.
    pub fn followed_by(&self, k: usize) -> Option<usize> {
        followed(self.follows.get(k).copied()?.into()).filter(|&i| self.get(i).is_some())
    }

    /// The zones that follow week `i`, by number.
    pub fn zones(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        (0..ZONES).filter(move |&k| self.followed_by(k) == Some(i))
    }

    /// Make week `i` `week`, none where that has no name, which nobody then
    /// follows. Whether anything changed.
    pub(crate) fn set(&mut self, i: usize, week: SharedWeek) -> bool {
        let Some(held) = self.weeks.get_mut(i) else { return false };
        let week = week.or_none();
        if *held == week {
            return false;
        }
        *held = week;
        self.set = self.set.with(i);
        if week == SharedWeek::NONE {
            self.follows.iter_mut().filter(|held| followed(u16::from(**held)) == Some(i)).for_each(|held| *held = 0);
        }
        true
    }

    /// Have zone `k` follow week `i`, or none. Whether that changed; nothing
    /// does where there is no such week or zone.
    pub(crate) fn follow(&mut self, k: usize, i: Option<usize>) -> bool {
        if i.is_some_and(|i| self.get(i).is_none()) {
            return false;
        }
        let Ok(value) = u8::try_from(i.map_or(0, |i| i + 1)) else { return false };
        let Some(held) = self.follows.get_mut(k).filter(|held| **held != value) else { return false };
        *held = value;
        if let Some(i) = i {
            self.set = self.set.with(i);
        }
        true
    }

    /// Register `addr`, with week `chosen` on the page: 0 where nothing is;
    /// `None` outside the range.
    pub fn word(&self, chosen: usize, addr: u16) -> Option<u16> {
        if !co::RANGE_SHARED_WEEKS.contains(addr) {
            return None;
        }
        if let Some(k) = addr.checked_sub(FOLLOWS) {
            let week = self.followed_by(k.into()).and_then(|i| u16::try_from(i + 1).ok());
            return Some(week.unwrap_or(0));
        }
        Some(match usize::from(addr - PAGE).checked_sub(1) {
            None => u16::try_from(chosen).unwrap_or(0),
            Some(n) => self.weeks.get(chosen).map_or(0, |week| week.word(n)),
        })
    }

    /// What `values` written from `start` ask for, with week `chosen` on the
    /// page: within the page, leaving a valid name and shape, and no shape
    /// without a name, or within the zones', each a week that is there (else
    /// 02 or 03). `None` for a write elsewhere.
    pub fn written(&self, chosen: usize, start: u16, values: &[u16]) -> Option<Result<Written, Exception>> {
        co::RANGE_SHARED_WEEKS.contains(start).then(|| match start.checked_sub(FOLLOWS) {
            Some(k) => self.zones_written(k.into(), values),
            None => self.page_written(chosen, (start - PAGE).into(), values),
        })
    }

    fn zones_written(&self, k: usize, values: &[u16]) -> Result<Written, Exception> {
        if k + values.len() > ZONES {
            return Err(Exception::IllegalDataAddress);
        }
        let there = values.iter().all(|&word| followed(word).is_none_or(|i| self.get(i).is_some()));
        if there { Ok(Written::Follow(k)) } else { Err(Exception::IllegalDataValue) }
    }

    fn page_written(&self, chosen: usize, n: usize, values: &[u16]) -> Result<Written, Exception> {
        if n + values.len() > PAGE_LEN {
            return Err(Exception::IllegalDataAddress);
        }
        let (of, n, values) = match (n.checked_sub(1), values) {
            (Some(n), values) => (chosen, n, values),
            (None, &[of, ref rest @ ..]) => (usize::from(of), 0, rest),
            (None, []) => return Err(Exception::IllegalDataValue),
        };
        let held = self.weeks.get(of).ok_or(Exception::IllegalDataValue)?;
        if values.is_empty() {
            return Ok(Written::Week { of, is: None });
        }
        let mut words = held.words();
        words.get_mut(n..n + values.len()).ok_or(Exception::IllegalDataAddress)?.copy_from_slice(values);
        let week = SharedWeek::from_words(&words).ok_or(Exception::IllegalDataValue)?;
        // What takes a name away may leave the shape there was, not bring one.
        let shape = &values[NAME_REGISTERS.saturating_sub(n).min(values.len())..];
        if week == SharedWeek::NONE && shape.iter().any(|&word| word != 0) {
            return Err(Exception::IllegalDataValue);
        }
        Ok(Written::Week { of, is: Some(week) })
    }
}

/// The week, from 0, that the tag `tag` holds.
fn week_of_tag(tag: u16) -> Option<usize> {
    let i = usize::from(tag.checked_sub(stored::SHARED_WEEKS.start)?);
    (i < WEEKS).then_some(i)
}

/// The weeks the zones follow in `bytes`, if they are all there and ones
/// there can be.
fn follows_of(bytes: &[u8]) -> Option<[u8; ZONES]> {
    let follows: [u8; ZONES] = bytes.try_into().ok()?;
    follows.iter().all(|&week| usize::from(week) <= WEEKS).then_some(follows)
}

/// A week is stored once it was set, taken away or followed, and what the
/// zones follow where one follows any.
impl Settings for SharedWeeks {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        for (i, (tag, week)) in stored::SHARED_WEEKS.zip(&self.weeks).enumerate() {
            if self.set.contains(i) {
                w.put(tag, &week.bytes())?;
            }
        }
        if self.follows == SharedWeeks::DEFAULT.follows {
            return Ok(());
        }
        w.put(stored::ZONE_SHARED_WEEKS, &self.follows)
    }

    fn from_payload(payload: &[u8]) -> SharedWeeks {
        let mut shared = SharedWeeks::DEFAULT;
        let Some(entries) = read(payload).entries() else { return shared };
        for (i, (tag, held)) in stored::SHARED_WEEKS.zip(&mut shared.weeks).enumerate() {
            if let Some(week) = entries.get(tag).and_then(SharedWeek::from_bytes) {
                *held = week;
                shared.set = shared.set.with(i);
            }
        }
        let follows = entries.get(stored::ZONE_SHARED_WEEKS).and_then(follows_of).unwrap_or(shared.follows);
        // One followed by none that is there is none.
        shared.follows = core::array::from_fn(|k| {
            let there = followed(follows[k].into()).is_some_and(|i| shared.get(i).is_some());
            if there { follows[k] } else { 0 }
        });
        shared
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        match tag {
            stored::ZONE_SHARED_WEEKS => follows_of(value).is_some(),
            tag => week_of_tag(tag).is_some() && SharedWeek::from_bytes(value).is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn week(name: &str, half_hour: usize, level: u8) -> SharedWeek {
        let mut week = Week::NORMAL;
        week.set(half_hour, Level::new(level).unwrap());
        SharedWeek { name: Name::of(name).unwrap(), week }
    }

    fn payload(shared: &SharedWeeks) -> Vec<u8> {
        // As much as the firmware's slot holds of a payload, and a little.
        let mut buf = [0; 2000];
        let mut w = Writer::new(&mut buf).unwrap();
        shared.encode(&mut w).unwrap();
        w.finish().to_vec()
    }

    #[test]
    fn two_weeks_are_there_from_the_start_and_nobody_follows_them() {
        let shared = SharedWeeks::DEFAULT;
        let names: Vec<_> =
            (0..WEEKS).filter_map(|i| shared.get(i)).map(|week| week.name.as_str().to_owned()).collect();
        assert_eq!(names, ["Nights", "Nights and working days"]);
        assert!((0..ZONES).all(|k| shared.followed_by(k).is_none()));
        let level = |i: usize, day: usize, hour: usize| {
            shared.get(i).unwrap().week.level(day * HALF_HOURS_PER_DAY + 2 * hour).number()
        };
        // Tuesday, then Saturday.
        assert_eq!([0, 5, 6, 8, 15, 16, 21, 22].map(|hour| level(0, 1, hour)), [1, 1, 0, 0, 0, 0, 0, 1]);
        assert_eq!([0, 5, 6, 8, 15, 16, 21, 22].map(|hour| level(1, 1, hour)), [1, 1, 0, 2, 2, 0, 0, 1]);
        assert_eq!([0, 5, 6, 8, 15, 16, 21, 22].map(|hour| level(1, 5, hour)), [1, 1, 0, 0, 0, 0, 0, 1]);
    }

    #[test]
    fn a_week_taken_away_leaves_nobody_following_it_and_stays_away() {
        let mut shared = SharedWeeks::DEFAULT;
        assert!(shared.follow(4, Some(0)) && shared.follow(5, Some(1)) && !shared.follow(5, Some(1)));
        assert!(!shared.follow(6, Some(2)) && !shared.follow(ZONES, Some(0)), "no such week, no such zone");
        assert_eq!(shared.zones(0).collect::<Vec<_>>(), [4]);
        assert!(shared.set(0, SharedWeek { week: week("x", 3, 1).week, name: Name::EMPTY }));
        assert_eq!((shared.get(0), shared.followed_by(4), shared.followed_by(5)), (None, None, Some(1)));
        let back = SharedWeeks::from_payload(&payload(&shared));
        assert_eq!(back, shared);
        assert_eq!(back.get(0), None, "not there again after a restart");
        assert!(shared.set(0, week("Again", 3, 1)));
        assert_eq!(shared.followed_by(4), None, "a new week in its place is another");
    }

    #[test]
    fn they_are_stored_where_set_or_followed_and_read_back() {
        assert_eq!(payload(&SharedWeeks::DEFAULT).len(), 1, "the format alone");
        assert_eq!(SharedWeeks::from_payload(&[]), SharedWeeks::DEFAULT);
        let mut shared = SharedWeeks::DEFAULT;
        shared.follow(7, Some(1));
        let stored = payload(&shared);
        assert_eq!(stored.len(), 1 + 4 + STORED_BYTES + 4 + ZONES, "the week followed, as it stands, and who does");
        assert_eq!(SharedWeeks::from_payload(&stored), shared);
        // Every week there can be, every zone following one.
        let mut full = SharedWeeks::DEFAULT;
        for i in 0..WEEKS {
            full.set(i, week(&"x".repeat(NAME_BYTES), i, 7));
        }
        for k in 0..ZONES {
            full.follow(k, Some(k % WEEKS));
        }
        assert_eq!(SharedWeeks::from_payload(&payload(&full)), full);
        assert!(SharedWeeks::takes(stored::SHARED_WEEKS.start, &[0; STORED_BYTES]));
        assert!(!SharedWeeks::takes(stored::SHARED_WEEKS.start, &[0; 3]), "another length is a newer firmware's");
        assert!(!SharedWeeks::takes(stored::SHARED_WEEKS.end - 1, &[0; STORED_BYTES]), "a newer firmware's week");
        assert!(!SharedWeeks::takes(stored::ZONE_SHARED_WEEKS, &[9; ZONES]), "a newer firmware's week");
        assert!(!SharedWeeks::takes(stored::NAME, &[0; NAME_BYTES]));
    }

    #[test]
    fn a_zone_stored_as_following_a_week_that_is_not_there_follows_none() {
        let mut buf = [0; 100];
        let mut w = Writer::new(&mut buf).unwrap();
        w.put(stored::ZONE_SHARED_WEEKS, &core::array::from_fn::<u8, ZONES, _>(|k| if k == 3 { 5 } else { 0 }))
            .unwrap();
        assert_eq!(SharedWeeks::from_payload(w.finish()), SharedWeeks::DEFAULT);
    }

    #[test]
    fn a_week_is_written_as_registers_whole_or_in_part() {
        let shared = SharedWeeks::DEFAULT;
        let new = week("Weekend", 0, 3);
        let mut words = vec![4];
        words.extend((0..PAGE_LEN - 1).map(|n| new.word(n)));
        let wrote = |start: u16, values: &[u16]| shared.written(1, start, values);
        assert_eq!(wrote(PAGE, &words), Some(Ok(Written::Week { of: 4, is: Some(new) })));
        assert_eq!(wrote(PAGE, &[4]), Some(Ok(Written::Week { of: 4, is: None })), "chosen alone");
        let held = shared.get(1).unwrap();
        assert_eq!(
            wrote(PAGE + 1, &words[1..=NAME_REGISTERS]),
            Some(Ok(Written::Week { of: 1, is: Some(SharedWeek { name: new.name, week: held.week }) })),
            "the chosen one's name alone"
        );
        let shape = PAGE + 1 + u16::try_from(NAME_REGISTERS).unwrap();
        assert_eq!(
            wrote(shape, &words[1 + NAME_REGISTERS..]),
            Some(Ok(Written::Week { of: 1, is: Some(SharedWeek { name: held.name, week: new.week }) })),
            "its shape alone"
        );
        assert_eq!(
            wrote(PAGE + 1, &[0; NAME_REGISTERS]),
            Some(Ok(Written::Week { of: 1, is: Some(SharedWeek::NONE) })),
            "taken away"
        );
        let address = Some(Err(Exception::IllegalDataAddress));
        let value = Some(Err(Exception::IllegalDataValue));
        assert_eq!(wrote(PAGE, &[8]), value, "no ninth week");
        assert_eq!(wrote(PAGE + 1, &[0x0941]), value, "a control character");
        assert_eq!(wrote(shape, &[0x8000]), value, "no ninth level");
        assert_eq!(shared.written(5, shape, &[0x1000]), value, "a shape without a name");
        assert_eq!(wrote(shape, &[0; WEEK_WORDS + 1]), address, "past the page");
        assert_eq!(wrote(PAGE - 1, &[0]), None, "not theirs");
    }

    #[test]
    fn the_registers_show_the_week_chosen_and_whom_each_zone_follows() {
        let mut shared = SharedWeeks::DEFAULT;
        shared.follow(2, Some(1));
        let word = |addr| shared.word(1, addr).unwrap();
        assert_eq!((word(PAGE), word(PAGE + 1)), (1, u16::from_be_bytes(*b"Ni")));
        assert_eq!(word(PAGE + 13), 0x1111, "Monday 00:00 to 02:00");
        assert_eq!((word(PAGE + 0x61), word(FOLLOWS), word(FOLLOWS + 2), word(FOLLOWS + 48)), (0, 0, 2, 0));
        assert_eq!((shared.word(0, PAGE - 1), shared.word(0, PAGE + 0x100)), (None, None));
        assert_eq!(shared.written(0, FOLLOWS + 47, &[1]), Some(Ok(Written::Follow(47))));
        assert_eq!(shared.written(0, FOLLOWS + 47, &[1, 0]), Some(Err(Exception::IllegalDataAddress)));
        assert_eq!(shared.written(0, FOLLOWS, &[0, 3]), Some(Err(Exception::IllegalDataValue)), "none is there");
    }
}
