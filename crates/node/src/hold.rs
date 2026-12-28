//! A zone's hold, kept by the coordinator that regulates it (§8.7, the
//! change with an end; owner, 26.12.2026).
//!
//! A hold is a temperature and the time it ends. It runs on the zone's room
//! unit, which counts its seconds, and where a hand at the wall begins,
//! changes or ends one. A unit forgets its hold when it restarts, as every
//! unit does at every release, so the coordinator whose port the unit is on
//! keeps it as well ([`Hold`], in flash with the zone), as the temperature
//! and the UTC time it ends, and the two are kept alike by [`Keeper`]:
//!
//! - **What the unit shows is taken.** The hold it shows is stored, and
//!   where it shows none, the stored one is dropped, as it ended there or
//!   was ended. The unit holds the authority over its setpoint (§9.1), so
//!   this also takes what a command of the coordinator's own came to:
//!   clamped, refused, or dropped for a change at the wall that came before
//!   it. Looked at once after each full read of the unit, which comes with
//!   every change there and every 30 s, and tells a restart; not while a
//!   hold is on its way to the unit, nor between a change the hot block
//!   told of and its full read ([`RoomUnitPoller::is_whole`]).
//! - **A hold asked from above is stored at once,** before the unit has it
//!   ([`Keeper::ask`]), so it outlives a restart of either on its way; and
//!   it goes to the unit as a command with its end
//!   ([`crate::poll::commands`]), which waits for a unit that cannot be
//!   reached.
//! - **A unit that shows none after it restarted is given the stored one
//!   again,** with what is left of it; so is one seen for the first time,
//!   which is every unit after this coordinator's own start, and the unit
//!   on another port than the one looked at before, where the zone's unit
//!   was moved. One whose end has passed is dropped instead. A restart is
//!   told by the poller's count of them and by the unit's start having
//!   moved, which shows a second restart within seconds of the first.
//! - **Giving and taking need the time.** A coordinator without valid time
//!   (§8.1) waits for it: it gives nothing, and takes a hold the unit shows
//!   once it knows when that ends. A hold asked meanwhile still goes to the
//!   unit, and is stored with the time.
//! - **A change at the wall that goes back at the week's next change** ends
//!   an hour off where the clocks change before it, as the unit counts on
//!   the wall's clock: the coordinator gives it the right end at once
//!   ([`Hold::goes_back_in`]).
//!
//! Proposals (27.12.2026): a hold taken from the unit that ends within
//! [`SAME_END_S`] of the stored one, at its temperature, is the same hold,
//! and nothing is stored again: the unit's count and the coordinator's
//! clock are never read at the same moment. For the same reason a stored
//! hold with no more than that left is not given again, but dropped.
//!
//! **A hold ended at the wall as its coordinator restarts stays ended**
//! (28.12.2026; a proposal): a unit that shows none and says that its
//! setpoint was changed there ([`RoomUnitPoller::wall_change`]), which a
//! unit that restarted forgets with its hold, ended it.
//!
//! **A hold on its way through a coordinator is stored there too**
//! ([`Passing`]; 28.12.2026, a proposal), with its end, until the next
//! coordinator took it: a restart on the way does not lose it, one that
//! waited ends when it was to, and one whose end passed as it waited ends
//! the hold it was to replace. [`crate::coordinator`] keeps it moving.
//!
//! The caller's contract: [`Keeper::step`] once a second for each zone
//! whose room unit is on a port of this coordinator, with that port, and
//! [`Keeper::ask`] for a hold or its end asked from above; store the zone
//! where either changed its hold. A unit in safe mode takes no command:
//! start anew ([`Keeper::NEW`]) while it is.

use heatbus_control::schedule::Ahead;
use heatbus_control::setpoint::{ABS_MAX, ABS_MIN, Policy};
use heatbus_control::time::TimeZone;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::room_unit as ru;

use crate::baseline::{At, ZoneCommand};
use crate::clock::UNIX_2000_S;
use crate::poll::RoomUnitPoller;
use crate::poll::commands::Command;
use crate::poll::started::NOW_S;

/// Two ends this close are one hold's, s: a taken hold is not stored again
/// for the seconds between the unit's count and this coordinator's clock,
/// and one with no more left is not given again.
pub const SAME_END_S: u32 = 30;

/// A zone's hold as its coordinator keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Hold {
    /// The setpoint while it holds.
    pub value: DeciCelsius,
    /// When it ends, in seconds since 2000-01-01 00:00 UTC, as the
    /// coordinator's clock counts ([`crate::clock::Clock::utc_time`]).
    pub end_utc_s: u32,
}

impl Hold {
    /// How many bytes one is stored in.
    pub const BYTES: usize = 6;

    /// As stored: the value, then the end, high byte first.
    pub const fn bytes(&self) -> [u8; Hold::BYTES] {
        let mut bytes = [0; Hold::BYTES];
        let (value, end) = bytes.split_at_mut(2);
        value.copy_from_slice(&self.value.0.to_be_bytes());
        end.copy_from_slice(&self.end_utc_s.to_be_bytes());
        bytes
    }

    /// The hold of [`Hold::bytes`], if its value is a setpoint.
    pub fn from_bytes(bytes: &[u8]) -> Option<Hold> {
        let (value, end) = bytes.split_first_chunk()?;
        let value = DeciCelsius(i16::from_be_bytes(*value));
        let end_utc_s = u32::from_be_bytes(end.try_into().ok()?);
        (ABS_MIN..=ABS_MAX).contains(&value).then_some(Hold { value, end_utc_s })
    }

    /// A change at the wall goes back by the week's next change
    /// ([`Policy::goes_back_s`]), to which the unit counts on the wall's
    /// clock: an hour off where the clocks change on the way, which it does
    /// not know. In how many seconds from `at` this one, begun just now,
    /// goes back, `ahead` being the zone's schedule ahead and `time_zone`
    /// the house's; `None` where it is right as it is, or ends by something
    /// else. A change in the hour a clock change skips is left as the unit
    /// has it, late by less than that hour.
    pub fn goes_back_in(&self, policy: &Policy, ahead: &Ahead, at: At, time_zone: &TimeZone) -> Option<u32> {
        let utc_s = at.utc_s?;
        let (on_the_wall, _) = ahead.next(at.local?)?;
        let offset_s = |in_s: u32| time_zone.offset_min(UNIX_2000_S + i64::from(utc_s) + i64::from(in_s)) * 60;
        let shift_s = offset_s(on_the_wall) - offset_s(0);
        let next = on_the_wall.checked_add_signed(-shift_s)?;
        if shift_s == 0 || offset_s(next) != offset_s(on_the_wall) {
            return None;
        }
        let (counted, right) = (policy.goes_back_s(Some(on_the_wall))?, policy.goes_back_s(Some(next))?);
        let left = self.end_utc_s.checked_sub(utc_s)?;
        (left.abs_diff(counted) <= SAME_END_S && right.abs_diff(counted) > SAME_END_S).then_some(right)
    }

    /// Whether `other` is this hold, taken a moment apart.
    const fn same(self, other: Hold) -> bool {
        self.value.0 == other.value.0 && self.end_utc_s.abs_diff(other.end_utc_s) <= SAME_END_S
    }
}

/// A hold asked of a zone, or its end, on its way through this coordinator
/// to the zone's room unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Passing {
    /// Hold.
    Hold(Hold),
    /// End any hold.
    End,
}

impl Passing {
    /// What `command` asks, at `utc_s`; `None` for one that asks no hold,
    /// and for a hold without the time, whose end is then not known.
    pub fn of(command: ZoneCommand, utc_s: Option<u32>) -> Option<Passing> {
        match command {
            ZoneCommand::Set(_) => None,
            ZoneCommand::Hold { value, seconds } => {
                Some(Passing::Hold(Hold { value, end_utc_s: utc_s?.saturating_add(seconds) }))
            }
            ZoneCommand::EndHold => Some(Passing::End),
        }
    }

    /// The command that asks it at `utc_s`, with what is left of the hold,
    /// or its end where nothing is; `None` while the time is not known.
    pub fn command(self, utc_s: Option<u32>) -> Option<ZoneCommand> {
        let Passing::Hold(hold) = self else { return Some(ZoneCommand::EndHold) };
        let left = hold.end_utc_s.saturating_sub(utc_s?);
        Some(if left == 0 { ZoneCommand::EndHold } else { ZoneCommand::Hold { value: hold.value, seconds: left } })
    }

    /// Whether `command`, waiting since a while, still asks what `now` does.
    pub fn still(command: ZoneCommand, now: ZoneCommand) -> bool {
        match (command, now) {
            (ZoneCommand::Hold { value, seconds }, ZoneCommand::Hold { value: wanted, seconds: left }) => {
                value == wanted && seconds.abs_diff(left) <= SAME_END_S
            }
            _ => command == now,
        }
    }

    /// Store it with `put`: a hold as [`Hold::bytes`], its end as one byte.
    pub fn stored<R>(self, put: impl FnOnce(&[u8]) -> R) -> R {
        match self {
            Passing::Hold(hold) => put(&hold.bytes()),
            Passing::End => put(&[0]),
        }
    }

    /// The one [`Passing::stored`] gave.
    pub fn from_bytes(bytes: &[u8]) -> Option<Passing> {
        if bytes == [0] { Some(Passing::End) } else { Hold::from_bytes(bytes).map(Passing::Hold) }
    }
}

/// The seconds left of the hold a room unit's block shows, whose register
/// `addr` is `word(addr)`: 0 for none, `None` where the block is not held.
/// `hold_remaining`, or on a unit from before it, which shows 0 there,
/// `override_remaining`.
pub fn left(word: impl Fn(u16) -> Option<u16>) -> Option<u32> {
    let short = word(ru::OVERRIDE_REMAINING.addr)?;
    let long = [word(ru::HOLD_REMAINING.addr)?, word(ru::HOLD_REMAINING.addr + 1)?];
    Some(ru::HOLD_REMAINING.bits_from_words(&long)?.max(short.into()))
}

/// A zone's unit as a look found it: what tells a unit that lost its hold
/// since, or another unit, from one that ended its hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Looked {
    /// The port the unit is on.
    port: u8,
    /// The full read that showed it ([`RoomUnitPoller::full_read_ms`]).
    read_ms: u64,
    /// The restarts its poller had seen of it by then.
    restarts: u16,
    /// When it started ([`RoomUnitPoller::started_s`]).
    started_s: Option<i32>,
}

impl Looked {
    /// Whether the unit of `now` may have lost a hold this one had: it is
    /// on another port, or it restarted since, as its poller counted or as
    /// its start tells, which also shows a restart too soon after the one
    /// before for its uptime to have gone back.
    const fn lost_by(self, now: Looked) -> bool {
        let later =
            matches!((self.started_s, now.started_s), (Some(was), Some(now)) if now > was.saturating_add(NOW_S));
        self.port != now.port || self.restarts != now.restarts || later
    }
}

/// What a zone's unit was when the stored hold was last made like its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keeper {
    /// `None` before the unit was first seen.
    looked: Option<Looked>,
}

impl Keeper {
    /// The unit not seen yet.
    pub const NEW: Keeper = Keeper { looked: None };

    /// Keep `stored` and the hold on `unit`, the zone's unit on `port`,
    /// alike, at `now_ms` on the platform's clock and `utc_s` (`None` while
    /// the time is not valid).
    pub fn step(
        &mut self,
        stored: &mut Option<Hold>,
        (port, unit): (u8, &mut RoomUnitPoller),
        now_ms: u64,
        utc_s: Option<u32>,
    ) {
        let Some(read_ms) = unit.full_read_ms() else {
            // Not read in full yet, or removed: seen anew once it is.
            *self = Keeper::NEW;
            return;
        };
        let now = Looked { port, read_ms, restarts: unit.restarts(), started_s: unit.started_s() };
        // A hold or its end on its way: what the mirror shows is from
        // before it.
        let on_its_way = unit.commands().any(|c| matches!(c, Command::Hold { .. } | Command::EndHold));
        if self.looked == Some(now) || on_its_way || !unit.is_whole() {
            return;
        }
        let lost = self.looked.is_none_or(|was| was.lost_by(now));
        match (unit.hold(), *stored) {
            (Some((value, until_ms)), before) => {
                let Some(utc_s) = utc_s else { return };
                let left = u32::try_from(until_ms.saturating_sub(now_ms) / 1_000).unwrap_or(u32::MAX);
                let taken = Hold { value, end_utc_s: utc_s.saturating_add(left) };
                if !before.is_some_and(|before| before.same(taken)) {
                    *stored = Some(taken);
                }
            }
            (None, Some(hold)) if lost && unit.wall_change(now_ms).is_none() => {
                let Some(utc_s) = utc_s else { return };
                match hold.end_utc_s.checked_sub(utc_s).filter(|&left| left > SAME_END_S) {
                    // Its value was a setpoint when it was stored.
                    Some(left) => drop(unit.command(Command::hold_for(hold.value, left, now_ms))),
                    None => *stored = None,
                }
            }
            (None, _) => *stored = None,
        }
        self.looked = Some(now);
    }

    /// A hold of `value` for `seconds` asked from above for the zone of
    /// `unit`, or with `None` its end: stored, and on its way to the unit.
    /// Without valid time (`utc_s` `None`) the hold only goes to the unit,
    /// and [`Keeper::step`] stores it with the time.
    pub fn ask(
        stored: &mut Option<Hold>,
        unit: &mut RoomUnitPoller,
        asked: Option<(DeciCelsius, u32)>,
        now_ms: u64,
        utc_s: Option<u32>,
    ) {
        // A value was checked against the absolute range on the way in.
        let command = asked.map_or(Command::EndHold, |(value, seconds)| Command::hold_for(value, seconds, now_ms));
        unit.command(command).ok();
        let end = |seconds: u32| Some(utc_s?.saturating_add(seconds));
        *stored = asked.and_then(|(value, seconds)| Some(Hold { value, end_utc_s: end(seconds)? }));
    }
}

#[cfg(test)]
mod tests {
    use heatbus_protocol::Exception;
    use heatbus_protocol::slave::RegisterBank;
    use heatbus_registers::enums::Board;

    use super::*;
    use crate::poll::Event;
    use crate::poll::tests::{Bench, bench};
    use crate::room_unit::{Config, RoomUnit};

    const fn d(v: i16) -> DeciCelsius {
        DeciCelsius(v)
    }

    /// The coordinator's clock at the bench's start: UTC seconds.
    const T0: u32 = 850_000_000;
    const THREE_DAYS: u32 = 3 * 86_400;

    /// A room unit, its poller and its zone's keeper, stepped four times a
    /// second as the coordinator's looks do.
    struct Kept {
        b: Bench<RoomUnit>,
        keeper: Keeper,
        stored: Option<Hold>,
        /// Whether the coordinator has valid time.
        clock: bool,
        /// How often the stored hold changed: the saves to flash.
        saves: u32,
    }

    impl Kept {
        fn new() -> Kept {
            Kept { b: bench(), keeper: Keeper::NEW, stored: None, clock: true, saves: 0 }
        }

        fn utc(&self) -> Option<u32> {
            self.clock.then(|| T0 + u32::try_from(self.b.now / 1_000).unwrap())
        }

        fn run_until(&mut self, until: u64) {
            while self.b.now < until {
                self.b.run_until((self.b.now + 250).min(until));
                let (utc, before) = (self.utc(), self.stored);
                self.keeper.step(&mut self.stored, (1, &mut self.b.poller), self.b.now, utc);
                self.saves += u32::from(self.stored != before);
            }
        }

        fn run_for(&mut self, ms: u64) {
            self.run_until(self.b.now + ms);
        }

        fn ask(&mut self, asked: Option<(DeciCelsius, u32)>) {
            let (utc, before) = (self.utc(), self.stored);
            Keeper::ask(&mut self.stored, &mut self.b.poller, asked, self.b.now, utc);
            self.saves += u32::from(self.stored != before);
        }

        /// The unit restarts with nothing but its stored settings.
        fn restart_unit(&mut self) {
            let persistent = self.b.device.persistent();
            let config = Config { fw_version: 0x0001, commands: &[], board: Board::Pico2 };
            self.b.restart(RoomUnit::new(config, persistent));
        }

        /// The coordinator restarts: its poller and keeper anew, the stored
        /// hold from flash.
        fn restart_coordinator(&mut self) {
            self.b.poller = RoomUnitPoller::new(1);
            self.keeper = Keeper::NEW;
        }

        /// The hold on the unit: its value and seconds left.
        fn on_unit(&self) -> Option<(i16, u32)> {
            let image = self.b.device.image();
            (image.hold_remaining > 0).then_some((image.hold_value, image.hold_remaining))
        }

        /// The stored hold: its value and its end in seconds from now.
        fn kept(&self) -> Option<(i16, i64)> {
            let now = i64::from(self.utc().expect("a clock"));
            self.stored.map(|hold| (hold.value.0, i64::from(hold.end_utc_s) - now))
        }
    }

    /// `left` is within a few seconds of `of`: a command reaches the unit
    /// a moment after it was asked, in whole seconds rounded up.
    fn about(left: impl Into<i64>, of: impl Into<i64>) -> bool {
        let (left, of) = (left.into(), of.into());
        (of - 5..=of + 3).contains(&left)
    }

    #[test]
    fn a_hold_is_stored_as_its_value_and_end_and_read_back() {
        let hold = Hold { value: d(165), end_utc_s: 0x3344_5566 };
        assert_eq!(hold.bytes(), [0x00, 0xA5, 0x33, 0x44, 0x55, 0x66]);
        assert_eq!(Hold::from_bytes(&hold.bytes()), Some(hold));
        assert_eq!(Hold::from_bytes(&hold.bytes()[..5]), None, "another length");
        assert_eq!(Hold::from_bytes(&[0x01, 0x90, 0, 0, 0, 1]), None, "40.0 °C is no setpoint");
    }

    #[test]
    fn a_hold_asked_from_above_is_stored_at_once_and_reaches_the_unit() {
        let mut k = Kept::new();
        k.run_until(2_000);
        k.ask(Some((d(160), THREE_DAYS)));
        assert_eq!(k.kept(), Some((160, i64::from(THREE_DAYS))), "before the unit has it");
        k.run_for(3_000);
        let (value, left) = k.on_unit().unwrap();
        assert!(value == 160 && about(left, THREE_DAYS), "{value} {left}");
        assert_eq!(k.saves, 1, "what the unit then shows is the same hold");
        // Its end asked.
        k.ask(None);
        assert_eq!(k.stored, None);
        k.run_for(3_000);
        assert_eq!((k.on_unit(), k.stored, k.saves), (None, None, 2));
    }

    #[test]
    fn a_hold_from_the_wall_is_taken_and_its_change_and_its_end_too() {
        let mut k = Kept::new();
        k.run_until(2_000);
        k.b.device.apply_local_hold(d(230), 7_200);
        k.run_for(2_000);
        let (value, left) = k.kept().unwrap();
        assert!(value == 230 && about(left, 7_200), "{value} {left}");
        // The timer turned to four hours, then the ring to 22.5 °C.
        assert!(k.b.device.set_hold_remaining(14_400));
        k.run_for(2_000);
        assert!(about(k.kept().unwrap().1, 14_400), "{:?}", k.kept());
        k.b.device.apply_local_hold(d(225), 14_390);
        k.run_for(2_000);
        assert_eq!(k.kept().unwrap().0, 225);
        // Ended at the wall.
        assert!(k.b.device.cancel_hold());
        k.run_for(2_000);
        assert_eq!((k.stored, k.saves), (None, 4));
    }

    #[test]
    fn a_hold_that_runs_out_on_the_unit_is_dropped() {
        let mut k = Kept::new();
        k.run_until(2_000);
        k.ask(Some((d(230), 60)));
        k.run_for(58_000);
        assert!(k.stored.is_some() && k.on_unit().is_some());
        k.run_for(5_000);
        assert_eq!((k.on_unit(), k.stored), (None, None));
    }

    #[test]
    fn a_unit_that_restarts_gets_its_hold_again_with_what_is_left_of_it() {
        let mut k = Kept::new();
        k.run_until(2_000);
        k.ask(Some((d(160), THREE_DAYS)));
        k.run_for(3_600_000);
        k.restart_unit();
        assert_eq!(k.on_unit(), None, "a unit forgets its hold");
        // Its next full read shows the restart.
        k.run_for(40_000);
        let (value, left) = k.on_unit().unwrap();
        assert!(value == 160 && about(left, THREE_DAYS - 3_642), "{value} {left}");
        assert!(about(k.kept().unwrap().1, THREE_DAYS - 3_642));
        assert_eq!(k.saves, 1, "the same hold: nothing stored again");
    }

    #[test]
    fn a_unit_that_restarted_twice_gets_its_hold_again_though_its_uptime_does_not_show_the_second() {
        use crate::poll::tests::Line;
        let mut k = Kept::new();
        k.run_until(2_000);
        k.ask(Some((d(160), THREE_DAYS)));
        k.run_for(60_000);
        k.restart_unit();
        k.run_for(2_000);
        assert!(k.on_unit().is_some(), "given again after the first");
        // The second, five seconds on, and no read of the unit until its
        // uptime is past what the last full read showed.
        k.run_for(3_000);
        k.restart_unit();
        k.b.line = Line::Drop;
        k.run_for(10_000);
        k.b.line = Line::Good;
        k.run_for(40_000);
        let (value, left) = k.on_unit().unwrap();
        assert!(value == 160 && about(left, THREE_DAYS - 115), "{value} {left}");
        assert_eq!(k.saves, 1);
    }

    #[test]
    fn a_zone_whose_unit_is_now_on_another_port_has_its_hold_given_there() {
        let mut k = Kept::new();
        k.run_until(2_000);
        k.ask(Some((d(160), THREE_DAYS)));
        k.run_for(60_000);
        // The unit on port 2, read all along, becomes the zone's: it runs
        // since before the first one did, and never restarted.
        let mut other = bench();
        other.device.advance(3_600);
        other.run_until(k.b.now);
        assert_eq!(other.device.image().hold_remaining, 0);
        for _ in 0..20 {
            other.run_until(other.now + 250);
            let utc = Some(T0 + u32::try_from(other.now / 1_000).unwrap());
            k.keeper.step(&mut k.stored, (2, &mut other.poller), other.now, utc);
        }
        let image = other.device.image();
        assert!(image.hold_value == 160 && about(image.hold_remaining, THREE_DAYS - 62), "{image:?}");
        assert!(k.stored.is_some());
    }

    #[test]
    fn a_coordinator_that_restarts_finds_its_units_hold_or_gives_it_again() {
        let mut k = Kept::new();
        k.run_until(2_000);
        k.ask(Some((d(160), THREE_DAYS)));
        k.run_for(10_000);
        // The coordinator alone: the unit's hold runs on, and is its own.
        k.restart_coordinator();
        k.run_for(5_000);
        assert!(about(k.on_unit().unwrap().1, THREE_DAYS - 15));
        assert!(!k.b.reads(12_000).iter().any(|r| matches!(r, crate::poll::Request::Command(_))), "nothing sent");
        assert_eq!(k.saves, 1);
        // Both, as at a release: given again once the unit is read.
        k.restart_coordinator();
        k.restart_unit();
        k.run_for(5_000);
        let (value, left) = k.on_unit().unwrap();
        assert!(value == 160 && about(left, THREE_DAYS - 20), "{value} {left}");
        assert_eq!(k.saves, 1);
    }

    #[test]
    fn a_coordinator_without_the_time_waits_for_it_before_it_gives_a_hold_again() {
        let mut k = Kept::new();
        k.run_until(2_000);
        k.ask(Some((d(160), THREE_DAYS)));
        k.run_for(10_000);
        k.restart_coordinator();
        k.restart_unit();
        k.clock = false;
        k.run_for(60_000);
        assert_eq!(k.on_unit(), None, "it cannot tell what is left");
        assert!(k.stored.is_some(), "and keeps it");
        k.clock = true;
        k.run_for(3_000);
        let (value, left) = k.on_unit().unwrap();
        assert!(value == 160 && about(left, THREE_DAYS - 73), "{value} {left}");
    }

    #[test]
    fn a_hold_whose_end_passed_while_its_unit_was_away_is_dropped() {
        let mut k = Kept::new();
        k.run_until(2_000);
        k.ask(Some((d(230), 600)));
        k.run_for(3_000);
        // Both off for an hour: the hold in flash is over when they start.
        k.restart_coordinator();
        k.restart_unit();
        k.b.advance_to(k.b.now + 3_600_000);
        k.restart_unit();
        k.run_for(5_000);
        assert_eq!((k.on_unit(), k.stored, k.saves), (None, None, 2));
    }

    #[test]
    fn without_the_time_a_hold_goes_to_the_unit_and_is_stored_once_the_time_is_known() {
        let mut k = Kept::new();
        k.clock = false;
        k.run_until(2_000);
        k.ask(Some((d(230), 7_200)));
        k.run_for(60_000);
        assert!(about(k.on_unit().unwrap().1, 7_140), "the unit counts by itself");
        assert_eq!(k.stored, None, "no end to store");
        k.clock = true;
        k.run_for(1_000);
        let (value, left) = k.kept().unwrap();
        assert!(value == 230 && about(left, 7_139), "{value} {left}");
    }

    #[test]
    fn a_hold_ended_at_the_wall_while_the_unit_could_not_be_reached_is_dropped() {
        use crate::poll::tests::Line;
        let mut k = Kept::new();
        k.run_until(2_000);
        k.ask(Some((d(230), 7_200)));
        k.run_for(3_000);
        k.b.line = Line::Drop;
        k.run_for(10_000);
        assert!(k.b.device.cancel_hold());
        k.b.line = Line::Good;
        k.run_for(40_000);
        assert_eq!((k.on_unit(), k.stored), (None, None), "it did not restart: it ended there");
    }

    /// A room unit of a release before `hold_value`: no such register to
    /// write.
    struct Before(RoomUnit);

    impl RegisterBank for Before {
        fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
            self.0.read(start, out)
        }
        fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
            if start == ru::HOLD_VALUE.addr {
                return Err(Exception::IllegalDataAddress);
            }
            self.0.write(start, values)
        }
    }

    #[test]
    fn a_hold_its_unit_refused_is_not_kept() {
        let mut b = Bench::new(Before(bench().device), |device, s| device.0.advance(s));
        let (mut keeper, mut stored) = (Keeper::NEW, None);
        let mut run = |b: &mut Bench<Before>, stored: &mut Option<Hold>, until: u64| {
            while b.now < until {
                b.run_until((b.now + 250).min(until));
                keeper.step(stored, (1, &mut b.poller), b.now, Some(T0));
            }
        };
        run(&mut b, &mut stored, 2_000);
        Keeper::ask(&mut stored, &mut b.poller, Some((d(230), 7_200)), b.now, Some(T0));
        assert!(stored.is_some());
        run(&mut b, &mut stored, 5_000);
        assert!(b.events().iter().any(|e| matches!(e, Event::Refused { .. })), "{:?}", b.events());
        // By the unit's next full read.
        run(&mut b, &mut stored, 35_000);
        assert_eq!(stored, None, "else it would begin when the unit next restarts");
    }

    #[test]
    fn a_hold_that_ran_out_while_its_unit_could_not_be_reached_is_stored_no_more_than_once() {
        use crate::poll::tests::Line;
        let mut k = Kept::new();
        k.run_until(2_000);
        k.ask(Some((d(230), 120)));
        k.run_for(3_000);
        // The mirror keeps showing the hold as it last was, past its end.
        k.b.line = Line::Drop;
        k.run_for(600_000);
        assert_eq!(k.saves, 1, "nothing is taken from a mirror that is not read");
        k.b.line = Line::Good;
        k.run_for(40_000);
        assert_eq!((k.on_unit(), k.stored, k.saves), (None, None, 2));
    }

    #[test]
    fn a_change_of_the_baseline_leaves_a_hold_as_it_is() {
        let mut k = Kept::new();
        k.run_until(2_000);
        k.ask(Some((d(230), 7_200)));
        k.run_for(3_000);
        k.b.poller.command(Command::Baseline(d(190))).unwrap();
        k.run_for(3_000);
        assert_eq!(k.b.device.image().setpoint_baseline, 190);
        assert!(k.stored.is_some() && k.on_unit().is_some());
        assert_eq!(k.saves, 1);
    }
}
