//! Away (§8.7; owner, 26.12.2026): a change with an end ([`crate::hold`])
//! in every room with a room unit, to one temperature, asked for at the
//! press and remembered for the next time, which each room clamps to its
//! own limits; and ended in all of them at once.
//!
//! It is no mechanism of the rooms': each has a hold like any other, kept
//! by the coordinator its unit is on, which runs and ends there whatever
//! becomes of the coordinator that asked, the root. That one keeps what
//! runs and which rooms it still **owes** ([`Away::owed`]): those whose
//! unit does not show the hold yet, or, once Away was ended before its
//! time, may still show it. So a room out of reach is told once it answers
//! again, with what is left, and a restart of the root on the way loses
//! nobody.
//!
//! The choices where §8.7 is silent are proposals (27.12.2026):
//!
//! - **A hold a room had is replaced,** as a room has one at most, and does
//!   not come back.
//! - **A room follows Away while its hold ends when Away does,** within
//!   [`SAME_END_S`], whatever its temperature: the ring changes only that.
//!   A room given another end, or whose hold was ended, left it: ending
//!   Away, or changing it while it runs, passes that room by. A change of
//!   its temperature alone that is lost on its way, as a child restarts
//!   with it, looks like a turn of the ring, and is not asked again.
//! - **A room without a unit has no hold,** so one on a duty cycle keeps
//!   its share, and a unit put into a room later is not told.
//! - **It needs the time,** to begin, and to compare the rooms' ends. Where
//!   the clock is corrected while it runs, its end moves along with the
//!   rooms' ([`Away::clock_moved`]).
//!
//! The caller's contract: [`Away::step`] for each zone once a second, and
//! at once after [`Away::start`] or [`Away::end`], with what its unit
//! shows; send what it gives; [`Away::left`] where somebody asks another
//! hold of a zone, or its end; [`Away::over`] once a second; and before
//! any of them [`Away::clock_moved`], where the clock was corrected.

use heatbus_control::setpoint::{ABS_MAX, ABS_MIN};
use heatbus_protocol::units::DeciCelsius;
use heatbus_store::entries::{EntryError, Settings, Writer, read};

use crate::baseline::ZoneCommand;
use crate::config::ZONES;
use crate::hold::Hold;
use crate::stored;

/// Two ends this close are one, s: a hold travels as a length, and waits a
/// moment at each coordinator on its way, longer where 48 rooms are told
/// over one line at 9600 baud.
pub const SAME_END_S: u32 = 120;
/// How long after a room was asked it may still show what it did before, s
/// (on the bench 2.5 s below a child).
const NEWS_S: u32 = 5;
/// How long a room that answers and does not show what it was asked is
/// waited for before it is asked again, s.
const RETRY_S: u32 = 300;
/// How many earlier ends of one changed again and again are known. Past
/// them the oldest and the latest stay: a room out of reach all the while
/// has the oldest.
const ENDS_BEFORE: usize = 4;
/// The temperature offered before any was asked for: 15.0 °C (a proposal,
/// §8.5's example).
const FIRST: DeciCelsius = DeciCelsius(150);

const _: () = assert!(ZONES < u64::BITS as usize, "a zone owed is one bit, and there are bits past the last");

/// The Away that runs, or that was ended before its time and is not gone
/// from every room yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
struct Running {
    /// When it ends, in s since 2000-01-01 00:00 UTC.
    end_utc_s: u32,
    /// The ends it had before it was changed, the oldest first, 0 for none:
    /// a room that missed a change still has one of them. Kept from when
    /// every room last had what was asked.
    before: [u32; ENDS_BEFORE],
    /// Whether it was ended: what is owed is its end.
    ended: bool,
    /// The zones owed, bit k for zone k.
    owed: u64,
}

impl Running {
    /// Whether a hold that ends at `end` is this Away's.
    fn is_its(&self, end: u32) -> bool {
        let same = |utc_s: u32| utc_s.abs_diff(end) <= SAME_END_S;
        same(self.end_utc_s) || self.before.iter().any(|&before| before != 0 && same(before))
    }

    /// The ends a room may have once this one is changed.
    fn ends(&self) -> [u32; ENDS_BEFORE] {
        let mut ends = if self.owed == 0 { [0; ENDS_BEFORE] } else { self.before };
        if !ends.contains(&self.end_utc_s) {
            let free = ends.iter().position(|&end| end == 0).unwrap_or(ENDS_BEFORE - 1);
            ends[free] = self.end_utc_s;
        }
        ends
    }
}

/// What was last asked of a zone's unit from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asked {
    /// The end of the hold asked for, UTC s; `None` for a hold's end.
    pub end_utc_s: Option<u32>,
    /// How long ago, s.
    pub ago_s: u32,
}

/// What a zone shows of its hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Room {
    /// It has no room unit.
    NoUnit,
    /// Its unit.
    Unit {
        /// Whether a command would reach it now: it answers, and is not in
        /// safe mode.
        answers: bool,
        /// The hold it showed when it was last read.
        hold: Option<Hold>,
        /// What was last asked of it.
        asked: Option<Asked>,
    },
}

impl Room {
    /// When the hold it has ends: as asked moments ago, else as its unit
    /// shows it.
    fn end(&self) -> Option<u32> {
        let Room::Unit { hold, asked, .. } = *self else { return None };
        match asked {
            Some(asked) if asked.ago_s <= NEWS_S => asked.end_utc_s,
            _ => hold.map(|hold| hold.end_utc_s),
        }
    }

    /// The same, or as asked a while ago and not seen yet: it may still be
    /// on its way.
    fn end_or_coming(&self) -> Option<u32> {
        let Room::Unit { asked, .. } = *self else { return None };
        self.end().or_else(|| asked.filter(|asked| asked.ago_s < RETRY_S).and_then(|asked| asked.end_utc_s))
    }
}

/// Away as the root keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Away {
    /// The temperature it was last asked for.
    value: DeciCelsius,
    running: Option<Running>,
}

impl Away {
    /// None yet.
    pub const DEFAULT: Away = Away { value: FIRST, running: None };

    /// The temperature it runs at, or that it last did: what is offered
    /// for the next.
    pub const fn value(&self) -> DeciCelsius {
        self.value
    }

    /// When the one that runs ends, in s since 2000-01-01 00:00 UTC;
    /// `None` where none does.
    pub fn until_utc_s(&self) -> Option<u32> {
        self.running.filter(|running| !running.ended).map(|running| running.end_utc_s)
    }

    /// The zones not known to have what was asked, bit k for zone k: the
    /// hold of the Away that runs, or the end of one that was ended.
    pub fn owed(&self) -> u64 {
        self.running.map_or(0, |running| running.owed)
    }

    /// Whether `room` follows the Away that runs.
    pub fn follows(&self, room: &Room) -> bool {
        self.running.filter(|running| !running.ended).zip(room.end()).is_some_and(|(running, end)| running.is_its(end))
    }

    /// Begin it at `value` until `end_utc_s`, in every zone of `rooms` with
    /// a unit; or, where one runs, change it to that, in those that follow
    /// it or are still to.
    pub fn start(&mut self, value: DeciCelsius, end_utc_s: u32, rooms: impl Fn(usize) -> Room) {
        let before = self.running.filter(|running| !running.ended);
        let takes = |k: usize| {
            let room = rooms(k);
            before.is_none_or(|running| running.owed & 1 << k != 0 || self.follows(&room)) && room != Room::NoUnit
        };
        let owed = (0..ZONES).filter(|&k| takes(k)).fold(0, |owed, k| owed | 1 << k);
        let before = before.map_or([0; ENDS_BEFORE], |running| running.ends());
        *self = Away { value, running: Some(Running { end_utc_s, before, ended: false, owed }) };
    }

    /// End the one that runs, in every zone that follows it; those out of
    /// reach once they answer. `has_unit` says which zones have one: of
    /// those, the ones that do not follow it are found so once they answer.
    pub fn end(&mut self, has_unit: impl Fn(usize) -> bool) {
        if let Some(running) = &mut self.running {
            running.ended = true;
            running.owed = (0..ZONES).filter(|&k| has_unit(k)).fold(0, |owed, k| owed | 1 << k);
        }
    }

    /// The clock was corrected by `by_s`, forward where positive. The rooms
    /// hold for a length, so their ends moved with it, and Away's do too.
    /// Whether one runs, or is still being ended.
    pub fn clock_moved(&mut self, by_s: i32) -> bool {
        let Some(running) = &mut self.running else { return false };
        for end in running.before.iter_mut().filter(|end| **end != 0).chain([&mut running.end_utc_s]) {
            *end = end.saturating_add_signed(by_s).clamp(1, u32::MAX - 1);
        }
        true
    }

    /// Somebody asked something else of zone `k`'s hold: whether it was
    /// owed anything, and no longer is.
    pub const fn left(&mut self, k: usize) -> bool {
        match &mut self.running {
            Some(running) if k < ZONES && running.owed & 1 << k != 0 => {
                running.owed &= !(1 << k);
                true
            }
            _ => false,
        }
    }

    /// Whether it is over at `utc_s`: its time has come, which ends it in
    /// every room by itself, or it was ended and is gone from all of them.
    pub fn over(&mut self, utc_s: u32) -> bool {
        let over =
            self.running.is_some_and(|running| running.end_utc_s <= utc_s || (running.ended && running.owed == 0));
        if over {
            self.running = None;
        }
        over
    }

    /// What to send zone `k` at `utc_s`, which shows `room` and clamps
    /// Away's temperature to `value`; `told` says whether it was sent any
    /// since the last [`Away::start`] or [`Away::end`], or may have been,
    /// before a restart. A zone that shows what was asked is owed nothing
    /// from then on. Once told and given its time, its hold's end alone
    /// says so: another temperature was set in the room since, and stands.
    pub fn step(&mut self, k: usize, room: &Room, value: DeciCelsius, told: bool, utc_s: u32) -> Option<ZoneCommand> {
        let running = self.running.as_mut().filter(|running| k < ZONES && running.owed & 1 << k != 0)?;
        let done = |running: &mut Running| running.owed &= !(1 << k);
        let (hold, asked) = match *room {
            Room::NoUnit => {
                done(running);
                return None;
            }
            // Not known what it has, or it takes nothing now.
            Room::Unit { answers: false, .. } => return None,
            Room::Unit { hold, asked, .. } => (hold, asked.filter(|_| told)),
        };
        // Asked, and given its time to show it.
        let waits = |asked: Option<Asked>, s: u32| asked.is_some_and(|asked| asked.ago_s < s);
        if running.ended {
            if room.end_or_coming().is_some_and(|end| running.is_its(end)) {
                return (!waits(asked, RETRY_S)).then_some(ZoneCommand::EndHold);
            }
            if !waits(asked, NEWS_S + 1) {
                done(running);
            }
            return None;
        }
        let turned = told && !waits(asked, NEWS_S + 1);
        let shows =
            |hold: Hold| hold.end_utc_s.abs_diff(running.end_utc_s) <= SAME_END_S && (hold.value == value || turned);
        if hold.is_some_and(shows) {
            done(running);
            return None;
        }
        let seconds = running.end_utc_s.checked_sub(utc_s).filter(|&left| left > crate::hold::SAME_END_S)?;
        (!waits(asked, RETRY_S)).then_some(ZoneCommand::Hold { value, seconds })
    }

    /// How many bytes one that runs is stored in.
    const RUNNING_BYTES: usize = 4 * (1 + ENDS_BEFORE) + 1 + 8;

    /// [`Away::running`] as stored: its end, the ends it had before, 0 for
    /// none, whether it was ended, and the zones owed, high byte first.
    fn running_bytes(running: &Running) -> [u8; Away::RUNNING_BYTES] {
        let mut bytes = [0; Away::RUNNING_BYTES];
        let (ends, rest) = bytes.split_at_mut(4 * (1 + ENDS_BEFORE));
        for (to, end) in ends.chunks_exact_mut(4).zip([running.end_utc_s].iter().chain(&running.before)) {
            to.copy_from_slice(&end.to_be_bytes());
        }
        rest[0] = running.ended.into();
        rest[1..].copy_from_slice(&running.owed.to_be_bytes());
        bytes
    }

    /// The one of [`Away::running_bytes`].
    fn running_of(bytes: &[u8]) -> Option<Running> {
        let (end, mut rest) = bytes.split_first_chunk()?;
        let mut before = [0; ENDS_BEFORE];
        for to in &mut before {
            let (end, after) = rest.split_first_chunk()?;
            (*to, rest) = (u32::from_be_bytes(*end), after);
        }
        let (&ended, owed) = rest.split_first()?;
        let owed = u64::from_be_bytes(owed.try_into().ok()?);
        (ended <= 1 && owed >> ZONES == 0).then_some(Running {
            end_utc_s: u32::from_be_bytes(*end),
            before,
            ended: ended == 1,
            owed,
        })
    }

    /// The temperature stored in `bytes`, where it is one.
    fn value_of(bytes: &[u8]) -> Option<DeciCelsius> {
        let value = DeciCelsius(i16::from_be_bytes(bytes.try_into().ok()?));
        (ABS_MIN..=ABS_MAX).contains(&value).then_some(value)
    }
}

/// The root's region for it (§12.8): the temperature once one was asked
/// for, and what runs while it does.
impl Settings for Away {
    fn encode(&self, w: &mut Writer<'_>) -> Result<(), EntryError> {
        if self.value != FIRST {
            w.put(stored::AWAY_VALUE, &self.value.0.to_be_bytes())?;
        }
        match &self.running {
            Some(running) => w.put(stored::AWAY_RUNNING, &Away::running_bytes(running)),
            None => Ok(()),
        }
    }

    fn from_payload(payload: &[u8]) -> Away {
        let Some(entries) = read(payload).entries() else { return Away::DEFAULT };
        Away {
            value: entries.get(stored::AWAY_VALUE).and_then(Away::value_of).unwrap_or(FIRST),
            running: entries.get(stored::AWAY_RUNNING).and_then(Away::running_of),
        }
    }

    fn takes(tag: u16, value: &[u8]) -> bool {
        match tag {
            stored::AWAY_VALUE => Away::value_of(value).is_some(),
            stored::AWAY_RUNNING => Away::running_of(value).is_some(),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u32 = 850_000_000;
    const END: u32 = NOW + 3 * 86_400;
    const V: DeciCelsius = DeciCelsius(150);

    const fn unit(hold: Option<(i16, u32)>, asked: Option<(Option<u32>, u32)>) -> Room {
        let hold = match hold {
            Some((value, end_utc_s)) => Some(Hold { value: DeciCelsius(value), end_utc_s }),
            None => None,
        };
        let asked = match asked {
            Some((end_utc_s, ago_s)) => Some(Asked { end_utc_s, ago_s }),
            None => None,
        };
        Room::Unit { answers: true, hold, asked }
    }

    fn silent(room: Room) -> Room {
        match room {
            Room::NoUnit => room,
            Room::Unit { hold, asked, .. } => Room::Unit { answers: false, hold, asked },
        }
    }

    /// Zones 0 to 2 have a unit, the others none.
    fn three(k: usize) -> Room {
        if k < 3 { unit(None, None) } else { Room::NoUnit }
    }

    fn started() -> Away {
        let mut away = Away::DEFAULT;
        away.start(V, END, three);
        away
    }

    /// Away with zones 0 to 2 seen to have it.
    fn seen() -> Away {
        let mut away = started();
        for k in 0..3 {
            assert_eq!(away.step(k, &unit(Some((150, END)), None), V, true, NOW), None);
        }
        assert_eq!(away.owed(), 0);
        away
    }

    #[test]
    fn every_zone_with_a_unit_is_owed_it_until_its_unit_shows_it() {
        let mut away = started();
        assert_eq!((away.owed(), away.until_utc_s(), away.value()), (0b111, Some(END), V));
        let hold = Some(ZoneCommand::Hold { value: V, seconds: 3 * 86_400 });
        // One that holds something else is told at once all the same.
        assert_eq!(away.step(0, &unit(Some((230, NOW + 60)), Some((Some(NOW + 60), 1))), V, false, NOW), hold);
        // Told: it is given its time, then asked again.
        assert_eq!(away.step(0, &unit(None, Some((Some(END), 2))), V, true, NOW), None);
        assert_eq!(away.step(0, &unit(None, Some((Some(END), RETRY_S))), V, true, NOW), hold);
        assert_eq!(away.owed(), 0b111);
        assert_eq!(away.step(0, &unit(Some((150, END + 20)), Some((Some(END), 3))), V, true, NOW), None);
        assert_eq!(away.owed(), 0b110);
        // Out of reach: nothing until it answers, then with what is left.
        let late = unit(None, None);
        assert_eq!(away.step(1, &silent(late), V, false, NOW), None);
        let left = Some(ZoneCommand::Hold { value: V, seconds: 86_400 });
        assert_eq!(away.step(1, &late, V, false, END - 86_400), left);
        // Its unit taken out of the room meanwhile.
        assert_eq!((away.step(2, &Room::NoUnit, V, false, NOW), away.owed()), (None, 0b010));
    }

    #[test]
    fn a_room_whose_limits_clamp_it_shows_it_at_its_own_temperature() {
        let mut away = started();
        let own = DeciCelsius(180);
        assert_eq!(
            away.step(0, &three(0), own, false, NOW),
            Some(ZoneCommand::Hold { value: own, seconds: 3 * 86_400 })
        );
        away.step(0, &unit(Some((180, END)), None), own, true, NOW);
        assert_eq!(away.owed(), 0b110);
    }

    #[test]
    fn a_room_follows_it_by_its_end_whatever_its_temperature() {
        let away = seen();
        assert!(away.follows(&unit(Some((210, END - 60)), None)), "turned at the wall");
        assert!(!away.follows(&unit(Some((150, END + 3_600)), None)), "an end of its own");
        assert!(!away.follows(&unit(None, None)), "ended there");
        assert!(away.follows(&silent(unit(Some((150, END)), None))), "silent, as it last was");
        // What was asked moments ago counts over what is shown.
        assert!(away.follows(&unit(None, Some((Some(END), 1)))));
        assert!(!away.follows(&unit(Some((150, END)), Some((None, 1)))));
        assert!(!Away::DEFAULT.follows(&unit(Some((150, END)), None)));
    }

    #[test]
    fn ended_it_ends_in_the_rooms_that_follow_it_and_in_no_other() {
        let mut away = seen();
        away.end(|k| k < 3);
        assert_eq!((away.until_utc_s(), away.value()), (None, V));
        let follows = unit(Some((150, END)), None);
        assert_eq!(away.step(0, &follows, V, false, NOW), Some(ZoneCommand::EndHold));
        assert_eq!(away.step(1, &unit(Some((210, NOW + 7_200)), None), V, false, NOW), None, "its own end");
        // Silent: told once it answers.
        assert_eq!(away.step(2, &silent(follows), V, false, NOW), None);
        assert_eq!(away.owed(), 0b101);
        // Zone 0 still shows it a moment after it was asked, then no more.
        assert_eq!(away.step(0, &unit(Some((150, END)), Some((None, 2))), V, true, NOW), None);
        assert_eq!(away.owed(), 0b101);
        assert_eq!(away.step(0, &unit(None, Some((None, NEWS_S + 1))), V, true, NOW), None);
        assert_eq!((away.owed(), away.over(NOW)), (0b100, false));
        assert_eq!(away.step(2, &follows, V, false, NOW), Some(ZoneCommand::EndHold));
        assert_eq!(away.step(2, &unit(None, Some((None, 60))), V, true, NOW), None);
        assert!(away.over(NOW));
        assert_eq!(away, Away { value: V, running: None });
    }

    #[test]
    fn ended_before_a_room_shows_it_that_room_is_told_the_end_too() {
        let mut away = started();
        away.end(|k| k < 3);
        // Its hold is on its way, and its unit shows none yet.
        for ago in [1, 60] {
            let room = unit(None, Some((Some(END), ago)));
            assert_eq!(away.step(0, &room, V, false, NOW), Some(ZoneCommand::EndHold), "{ago}");
        }
        // An end that did not come through is asked again.
        let lost = unit(Some((150, END)), Some((None, RETRY_S)));
        assert_eq!(away.step(0, &lost, V, true, NOW), Some(ZoneCommand::EndHold));
        // One that got a hold of its own a while after Away's keeps it.
        let own = unit(Some((210, NOW + 7_200)), Some((Some(END), 60)));
        assert_eq!((away.step(1, &own, V, false, NOW), away.owed() & 0b10), (None, 0));
    }

    #[test]
    fn changed_while_it_runs_it_changes_in_the_rooms_that_follow_it() {
        let mut away = seen();
        let rooms = |k: usize| match k {
            0 => unit(Some((150, END)), None),
            1 => unit(Some((210, NOW + 7_200)), None),
            2 => silent(unit(Some((150, END)), None)),
            _ => Room::NoUnit,
        };
        let later = END + 86_400;
        away.start(DeciCelsius(160), later, rooms);
        assert_eq!((away.owed(), away.until_utc_s()), (0b101, Some(later)), "zone 1 left it");
        // Ended before zone 2 heard of the change: it has the end before.
        away.end(|k| k < 3);
        assert_eq!(away.step(2, &unit(Some((150, END)), None), V, false, NOW), Some(ZoneCommand::EndHold));
        // Changed twice while a room is out of reach.
        let mut away = seen();
        away.start(V, later, rooms);
        away.start(V, later + 86_400, rooms);
        assert_eq!(away.owed(), 0b101);
        away.end(|k| k < 3);
        assert_eq!(away.step(2, &unit(Some((150, END)), None), V, false, NOW), Some(ZoneCommand::EndHold));
    }

    /// A room that took one change and was out of reach for the next holds
    /// an end between the first and the last.
    #[test]
    fn changed_twice_it_ends_in_a_room_that_missed_only_the_last() {
        let mut away = seen();
        let later = END + 86_400;
        let has = |end| move |k: usize| if k < 3 { unit(Some((150, end)), None) } else { Room::NoUnit };
        away.start(V, later, has(END));
        away.step(0, &unit(Some((150, later)), None), V, true, NOW);
        assert_eq!(away.owed(), 0b110);
        away.start(V, later + 86_400, |k| if k == 0 { has(later)(k) } else { silent(has(END)(k)) });
        away.end(|k| k < 3);
        for (k, end) in [(0, later), (1, END), (2, later + 86_400)] {
            let room = unit(Some((150, end)), None);
            assert_eq!(away.step(k, &room, V, false, NOW), Some(ZoneCommand::EndHold), "zone {k}");
        }
    }

    #[test]
    fn one_begun_after_another_was_ended_is_for_every_room_again() {
        let mut away = seen();
        away.end(|k| k < 3);
        away.start(V, END, three);
        assert_eq!((away.owed(), away.until_utc_s()), (0b111, Some(END)));
    }

    #[test]
    fn a_room_asked_something_else_is_owed_nothing() {
        let mut away = started();
        assert!(away.left(1));
        assert!(!away.left(1) && !away.left(ZONES));
        assert_eq!((away.owed(), away.step(1, &three(1), V, false, NOW)), (0b101, None));
    }

    #[test]
    fn it_is_over_at_its_end() {
        let mut away = started();
        assert!(!away.over(END - 1));
        // With seconds left a room that comes back is told nothing.
        assert_eq!(away.step(0, &three(0), V, false, END - 20), None);
        assert!(away.over(END));
        assert_eq!((away.owed(), away.until_utc_s(), away.over(END)), (0, None, false));
    }

    #[test]
    fn it_is_stored_and_read_back() {
        let payload = |away: &Away| {
            let mut buf = [0; 100];
            let mut w = Writer::new(&mut buf).unwrap();
            away.encode(&mut w).unwrap();
            w.finish().to_vec()
        };
        assert_eq!(payload(&Away::DEFAULT).len(), 1, "the format alone");
        let mut away = started();
        away.start(DeciCelsius(125), END + 7_200, three);
        assert_eq!(Away::from_payload(&payload(&away)), away);
        away.end(|k| k < 3);
        assert_eq!(Away::from_payload(&payload(&away)), away);
        assert_eq!(Away::from_payload(&[]), Away::DEFAULT);
        assert!(!Away::takes(stored::AWAY_VALUE, &[0x01, 0x90]), "40.0 °C is no setpoint");
        let bytes = [0xFF; Away::RUNNING_BYTES];
        assert!(!Away::takes(stored::AWAY_RUNNING, &bytes[1..]), "another length is another firmware's");
        assert!(!Away::takes(stored::AWAY_RUNNING, &bytes), "no 49th zone");
    }
}
