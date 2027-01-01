//! A zone's base, and how the coordinator keeps it on the zone's room unit
//! (§8.7; owner, 15.12.2026 and 26.12.2026).
//!
//! What a zone heats to, first match wins: a hold on the unit; else the
//! base ([`schedule::base`]: the temperature of the level its week names
//! for the half hour, Normal while the time is not valid); clamped to the
//! zone's limits; raised to the condensation floor ([`crate::regulate`]).
//! A zone has no modes: one that keeps one temperature has a week of one
//! level.
//!
//! The base reaches the unit as its baseline (`setpoint_baseline`), sent as
//! a command ([`crate::poll::commands`]) whenever the base changes: a new
//! half hour of another temperature, a level's new temperature, a new
//! limit, a unit seen for the first time (after a boot the coordinator's
//! value wins). Beside it the unit keeps a copy of the zone's levels and
//! week ([`plan`], §8.7), so that it knows what comes next.
//!
//! **The ring changes the level in force, for good** (§8.7; owner,
//! 26.12.2026): a baseline the unit changes on its own is the new
//! temperature of the level whose base the coordinator last kept there,
//! which the coordinator takes and stores, so that it holds in every half
//! hour of that level. A turn as a level ends is of the level in force
//! when it began: the keeper looks for a change at the wall before it
//! sends the next level's base. So is a `set` from above
//! ([`ZoneCommand::Set`]), which a coordinator carries out on its own
//! zone, wherever the unit is.
//!
//! A baseline that is another after the unit restarted is no hand at the
//! wall: the unit was replaced or lost its settings, and the base is sent
//! again.
//!
//! **A change at the wall outlives a restart of the coordinator** that had
//! not read it, or not stored it (28.12.2026; a proposal). After a start a
//! baseline other than the base says nothing by itself; the unit says that
//! it was changed there, and how long ago (`wall_change`,
//! `wall_baseline_age`, [`Turn`]), until the coordinator acknowledges the
//! change, [`STORED_MS`] after it saw it, when it is in flash. The change
//! is then of the level in force when it was made, by the clock, which a
//! coordinator just started waits for, [`TIME_WAIT_MS`] at most. The age
//! also tells which was later where the unit could not be reached: a
//! change made at the wall, or one made elsewhere to the same level, which
//! the zone notes with its time ([`crate::changed`]). The later stands.
//!
//! **Another level's temperature, given on its page of the glass** (§8.7,
//! 01.01.2027), moves no baseline: the unit tells it by itself
//! ([`RoomUnitPoller::wall_levels`]) until the same acknowledgement, and
//! [`Keeper::take_levels`] gives it to the zone, once, and again after a
//! restart that may have lost it, unless that level was changed elsewhere
//! since. One age stands
//! for all that wait, the last one's, so where several do, a change made
//! elsewhere between them within those seconds gives way to the wall's.
//!
//! A baseline sent at the same moment as the unit's hold ends is dropped as
//! if the wall had changed the setpoint meanwhile ([`crate::poll::commands`]
//! cannot tell which came later), and now that a hold lasts until the next
//! change, that is the usual case: the keeper sends it again where the
//! unit's baseline has not moved since.
//!
//! The caller's contract: call [`Keeper::step`] once a second for each zone
//! with a room unit, with the zone's [`Base`] and [`Keeper::turn`], not while
//! that is not known yet, and keep [`plan`] on the unit; give the level the
//! temperature the keeper returns ([`Zone::set_level`]), and store the zone
//! within [`STORED_MS`]; then [`Keeper::take_levels`], and last
//! [`Keeper::acknowledge`].

use heatbus_control::DeciCelsius;
use heatbus_control::levels::{self, Level};
use heatbus_control::plan::Plan;
use heatbus_control::schedule::{self, Source};
use heatbus_control::time::{LocalTime, TimeZone};
use heatbus_registers::enums::{SetpointCommand, SetpointSource};
use heatbus_registers::room_unit as ru;

use crate::changed::{By, Changed};
use crate::clock::UNIX_2000_S;
use crate::config::Zone;
use crate::hold;
use crate::poll::RoomUnitPoller;
use crate::poll::commands::Command;

/// A zone's base now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Base {
    /// The level in force: Normal while the time is not valid.
    pub level: Level,
    /// The value, clamped to the zone's limits.
    pub value: DeciCelsius,
    /// Where it comes from.
    pub source: Source,
    /// Whether the clamp changed it: the zone cannot reach what its week's
    /// level asks.
    pub clamped: bool,
}

impl Base {
    /// The base of `zone` at `now` (`None` while the time is not valid).
    pub fn of(zone: &Zone, now: Option<LocalTime>) -> Base {
        let (level, raw, source) = schedule::base(&zone.levels(), &zone.week, now);
        let (value, limit) = zone.policy.clamp(raw);
        Base { level, value, source, clamped: limit.is_some() }
    }

    /// What sets the zone's setpoint, as the zone state shows it: a hold on
    /// `unit` above the base.
    pub fn source(&self, unit: &RoomUnitPoller) -> SetpointSource {
        if unit.word(ru::OVERRIDE_REMAINING.addr).is_some_and(|s| s != 0) {
            return SetpointSource::Hold;
        }
        self.own_source()
    }

    /// The same without a unit to hold anything.
    pub const fn own_source(&self) -> SetpointSource {
        match self.source {
            Source::Normal => SetpointSource::Normal,
            Source::Schedule => SetpointSource::Schedule,
            Source::NoClock => SetpointSource::NoClock,
        }
    }
}

/// How far ahead [`next_change`] looks, in seconds: 24 h (§8.6).
const HORIZON_S: u32 = 86_400;

/// The next change of the base of `zone` after `now`, within a day: in how
/// many seconds of the local clock, and to what, as its limits clamp it.
/// None without valid time.
pub fn next_change(zone: &Zone, now: Option<LocalTime>) -> Option<(u32, DeciCelsius)> {
    let levels = zone.levels();
    let change = levels::changes(&levels, &zone.week, &zone.policy, now?).next()?;
    (change.in_s <= HORIZON_S).then_some((change.in_s, change.value))
}

/// What the unit of `zone` is to know of its week: its levels and its week,
/// or while the time is not valid and the week cannot run, Normal alone.
pub fn plan(zone: &Zone, now: Option<LocalTime>) -> Plan {
    now.map_or(Plan::FLAT, |_| Plan::new(zone.levels(), zone.week))
}

/// A setpoint command from the parent for one zone (`setpoint_command`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ZoneCommand {
    /// The temperature of the level in force, for good, as a turn of the
    /// ring at the wall (§8.7).
    Set(DeciCelsius),
    /// Hold `value` for `seconds`.
    Hold {
        /// The setpoint while it holds.
        value: DeciCelsius,
        /// How long, at least 1 s; days where asked (§8.7).
        seconds: u32,
    },
    /// End the hold running.
    EndHold,
}

/// When a command is carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct At {
    /// In ms on the platform's clock.
    pub now_ms: u64,
    /// In seconds since 2000-01-01 00:00 UTC; `None` while the time is not
    /// valid.
    pub utc_s: Option<u32>,
    /// The house's local time; `None` while the time is not valid.
    pub local: Option<LocalTime>,
}

impl ZoneCommand {
    /// The command of `kind` with its value and length, where it takes
    /// them; `None` where one it takes is missing or a hold lasts 0 s.
    pub fn of(kind: SetpointCommand, value: Option<DeciCelsius>, seconds: Option<u32>) -> Option<ZoneCommand> {
        Some(match kind {
            SetpointCommand::Set => ZoneCommand::Set(value?),
            SetpointCommand::Hold => ZoneCommand::Hold { value: value?, seconds: seconds.filter(|&s| s > 0)? },
            SetpointCommand::EndHold => ZoneCommand::EndHold,
        })
    }

    /// How many registers a command takes at most: `command_zone` to
    /// `command_length`, whose two words are the last.
    pub const WORDS: usize = 5;

    /// The command as `command_zone` to `command_length` carry it, for
    /// zone `k`: as many of the registers as it takes.
    pub fn registers(self, k: u8) -> ([u16; ZoneCommand::WORDS], usize) {
        match self {
            ZoneCommand::Set(value) => ([k.into(), SetpointCommand::Set.raw(), value.0.cast_unsigned(), 0, 0], 3),
            ZoneCommand::Hold { value, seconds } => {
                let [high, low] = heatbus_registers::words_of(seconds);
                ([k.into(), SetpointCommand::Hold.raw(), value.0.cast_unsigned(), high, low], 5)
            }
            ZoneCommand::EndHold => ([k.into(), SetpointCommand::EndHold.raw(), 0, 0, 0], 2),
        }
    }

    /// Carry the command out on `zone` at `at`, noting a level it changes
    /// as changed from `by`: whether it changed the zone's configuration,
    /// which a `set` does and a hold does not. A `set` needs no unit: the
    /// level's new temperature reaches it as every base does.
    pub fn set(value: DeciCelsius, zone: &mut Zone, by: By, at: At) -> bool {
        let before = *zone;
        let changed = zone.set_level(zone.level_in_force(at.local), value);
        zone.note_levels(&before, Changed { by, at_utc_s: at.utc_s });
        changed
    }

    /// Carry the command out on `zone` and its `unit` at `at`: whether it
    /// changed the zone's configuration ([`ZoneCommand::set`], here as
    /// one that came over the bus). A hold it asks for or ends is the
    /// zone's from then on ([`hold::Keeper::ask`]), and no configuration.
    pub fn apply(self, zone: &mut Zone, unit: &mut RoomUnitPoller, at: At) -> bool {
        let asked = match self {
            ZoneCommand::Set(value) => return ZoneCommand::set(value, zone, By::Bus, at),
            ZoneCommand::Hold { value, seconds } => Some((value, seconds)),
            ZoneCommand::EndHold => None,
        };
        hold::Keeper::ask(&mut zone.hold, unit, asked, at.now_ms, at.utc_s);
        false
    }
}

/// How long after a change made at the unit was first seen it is
/// acknowledged, ms: what it came to is in flash by then, which takes 2 s
/// after the last change, 4 s where they do not pause, and up to 3 s more
/// for a busy line to go quiet.
pub const STORED_MS: u64 = 10_000;
/// How long a coordinator just started waits for the time, ms, before it
/// takes a change made at the unit for Normal's, as without a clock: a child
/// has it from its parent within seconds.
pub const TIME_WAIT_MS: u64 = 60_000;
/// A change elsewhere is later than one at the wall by more than this, s:
/// both times are whole seconds, read a moment apart.
const LATER_S: u32 = 2;
/// A change at the wall no older than this, s, is of the level whose base was
/// kept on the unit, which the glass showed, rather than of the clock's.
const JUST_NOW_S: u32 = 30;

/// What a room unit says of its baseline ([`RoomUnitPoller::wall_change`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// Nothing: not changed there since the last change acknowledged, or
    /// the unit is of a release before it could say so.
    Untold,
    /// Changed there `age_s` ago, with `level` in force by the clock.
    Of {
        /// The level in force then.
        level: Level,
        /// How long ago, s.
        age_s: u32,
    },
    /// Changed there, and that level elsewhere since: the zone's stands.
    Earlier,
}

impl Turn {
    /// What `unit` says of the baseline of `zone`, at `at` in `time_zone`;
    /// `None` where only the time, which is not known, would tell the level.
    fn of(zone: &Zone, unit: &RoomUnitPoller, at: At, time_zone: &TimeZone) -> Option<Turn> {
        let Some(age_s) = unit.wall_change(at.now_ms).and_then(|change| change.baseline_age_s) else {
            return Some(Turn::Untold);
        };
        let Some(utc_s) = at.utc_s else {
            return zone.flat().then_some(Turn::Of { level: Level::NORMAL, age_s });
        };
        let then_s = utc_s.saturating_sub(age_s);
        let level = zone.level_in_force(Some(time_zone.local(UNIX_2000_S + i64::from(then_s))));
        Some(if changed_since(zone, level, Some(then_s)) { Turn::Earlier } else { Turn::Of { level, age_s } })
    }

    /// The level a change found with `kept`'s base on the unit is of.
    const fn level(self, kept: Level) -> Level {
        match self {
            Turn::Of { level, age_s } if age_s > JUST_NOW_S => level,
            _ => kept,
        }
    }
}

/// Whether `level` of `zone` was changed elsewhere than at the wall after
/// `then_s`, UTC, as far as the time is known. One noted as the wall's was
/// read from the unit, so is no later.
fn changed_since(zone: &Zone, level: Level, then_s: Option<u32>) -> bool {
    let noted = zone.changed.of(level);
    noted.by != By::Wall && noted.at_utc_s.zip(then_s).is_some_and(|(at, then_s)| at > then_s.saturating_add(LATER_S))
}

/// What a zone's base last was on its unit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keeper {
    /// The base last sent or taken, and the level it was of, while the
    /// unit's mirror is held.
    last: Option<(Level, DeciCelsius)>,
    /// The unit's baseline when the base was last sent, until the unit
    /// shows it: while the unit still holds this, a change at the wall did
    /// not drop the command, and it is sent again.
    from: Option<DeciCelsius>,
    /// The unit's baseline at the last step, and the restarts seen of it.
    seen: Option<(DeciCelsius, u16)>,
    /// Since when only the time is missing to tell what the unit says of its
    /// baseline, ms.
    untimed: Option<u64>,
    /// The change made at the unit that is to be acknowledged, by its
    /// number, and when it was first seen, ms.
    unstored: Option<(u16, u64)>,
}

impl Keeper {
    /// None sent yet.
    pub const NEW: Keeper = Keeper { last: None, from: None, seen: None, untimed: None, unstored: None };

    /// What `unit` says of the baseline of `zone`, at `at` in `time_zone`;
    /// `None` while the time that tells the level is awaited, at most
    /// [`TIME_WAIT_MS`]: nothing is to be taken or sent until then.
    pub fn turn(&mut self, zone: &Zone, unit: &RoomUnitPoller, at: At, time_zone: &TimeZone) -> Option<Turn> {
        let turn = Turn::of(zone, unit, at, time_zone);
        if turn.is_some() {
            self.untimed = None;
            return turn;
        }
        let since = *self.untimed.get_or_insert(at.now_ms);
        let age_s = unit.wall_change(at.now_ms)?.baseline_age_s?;
        (at.now_ms.saturating_sub(since) >= TIME_WAIT_MS).then_some(Turn::Of { level: Level::NORMAL, age_s })
    }

    /// Keep `base`, that of `level`, on `unit`, which says `turn` of its
    /// baseline. Returns the unit's baseline where a hand at the wall
    /// changed it, with the level it is of: that level's new temperature.
    pub fn step(
        &mut self,
        level: Level,
        base: DeciCelsius,
        unit: &mut RoomUnitPoller,
        turn: Turn,
    ) -> Option<(Level, DeciCelsius)> {
        let Some(held) = unit.word(ru::SETPOINT_BASELINE.addr).map(|w| DeciCelsius(w.cast_signed())) else {
            // Not read in full yet, or removed: send the base once it is.
            *self = Keeper::NEW;
            return None;
        };
        let now = (held, unit.restarts());
        if self.seen.replace(now).is_some_and(|was| was.0 != now.0 && was.1 != now.1) {
            // Not a hand at the wall: replaced, or its settings lost.
            self.last = None;
        }
        if let (None, Turn::Of { level, .. }) = (self.last, turn) {
            // Seen for the first time since this coordinator's start, or the
            // unit's: only the unit can tell a hand at the wall. The base
            // goes out at the next step, where it is another.
            (self.last, self.from) = (Some((level, held)), None);
            return Some((level, held));
        }
        let pending = unit.commands().any(|c| matches!(c, Command::Baseline(_)));
        // A turn as the level ends, or as its temperature is changed from
        // above: the baseline moved away from the one kept, while nothing
        // was on its way there. It is of the level kept until now, and the
        // new base goes out at the next step.
        if let Some((kept, last)) = self.last
            && (kept, last) != (level, base)
            && held != last
            && held != base
            && self.from.is_none()
            && !pending
            && turn != Turn::Earlier
        {
            self.last = Some((kept, held));
            return Some((turn.level(kept), held));
        }
        if self.last != Some((level, base)) {
            let same = self.last.is_some_and(|(_, last)| last == base);
            self.last = Some((level, base));
            if same && self.from.is_none() {
                // Another level of the same temperature: nothing to send,
                // and a baseline that differs is looked at below.
                return self.taken(level, base, (held, turn), pending, unit);
            }
            self.from = (held != base).then_some(held);
            // Also where the unit holds it but an older base is still on
            // its way there: this one takes its place.
            if held != base || pending {
                unit.command(Command::Baseline(base)).ok();
            }
            return None;
        }
        self.taken(level, base, (held, turn), pending, unit)
    }

    /// Gives `zone` the levels' temperatures that a hand gave on their pages
    /// of its `unit`'s glass, noted as the wall's, at `at`: whether anything
    /// changed. Once for each change made there, before
    /// [`Keeper::acknowledge`] counts it as seen. One changed elsewhere since
    /// stands, and one the zone does not have any more is dropped.
    pub fn take_levels(&self, zone: &mut Zone, unit: &RoomUnitPoller, at: At) -> bool {
        let Some((given, age_s)) = unit.wall_levels(at.now_ms) else {
            return false;
        };
        let number = unit.wall_change(at.now_ms).map(|change| change.number);
        if number == self.unstored.map(|(seen, _)| seen) {
            return false;
        }
        let then_s = at.utc_s.map(|now| now.saturating_sub(age_s));
        let before = *zone;
        let mut changed = false;
        for (level, value) in Level::all().zip(given) {
            if let Some(value) = value
                && zone.levels().get(level).is_some_and(|held| held != value)
                && !changed_since(zone, level, then_s)
            {
                changed |= zone.set_level(level, value);
            }
        }
        if changed {
            zone.note_levels(&before, Changed { by: By::Wall, at_utc_s: then_s });
        }
        changed
    }

    /// Tell `unit` at `now_ms` that the change last made there is stored,
    /// once it is.
    pub fn acknowledge(&mut self, unit: &mut RoomUnitPoller, now_ms: u64) {
        if !unit.is_whole() {
            // The change's number is among the registers read first, a
            // level's temperature is not: it may not have been taken yet.
            return;
        }
        let Some(number) = unit.wall_change(now_ms).map(|change| change.number).filter(|_| self.last.is_some()) else {
            self.unstored = None;
            return;
        };
        match self.unstored {
            Some((seen, since)) if seen == number => {
                if now_ms.saturating_sub(since) >= STORED_MS {
                    unit.command(Command::Seen(number)).ok();
                }
            }
            _ => self.unstored = Some((number, now_ms)),
        }
    }

    /// With `base` of `level` kept on `unit`, which shows `held` and says
    /// `turn` of it: the change at the wall, if `held` is one.
    fn taken(
        &mut self,
        level: Level,
        base: DeciCelsius,
        (held, turn): (DeciCelsius, Turn),
        pending: bool,
        unit: &mut RoomUnitPoller,
    ) -> Option<(Level, DeciCelsius)> {
        if held == base {
            self.from = None;
            return None;
        }
        if pending {
            return None;
        }
        if self.from == Some(held) || turn == Turn::Earlier {
            // Dropped, though nothing at the wall moved the baseline, or
            // not since the base was set.
            self.from = Some(held);
            unit.command(Command::Baseline(base)).ok();
            return None;
        }
        self.from = None;
        self.last = Some((level, held));
        Some((turn.level(level), held))
    }
}

#[cfg(test)]
mod tests {
    use heatbus_registers::coordinator as co;

    use super::*;

    #[test]
    fn a_commands_registers_are_the_ones_it_takes_and_read_back_as_the_command() {
        let commands = [
            ZoneCommand::Set(DeciCelsius(215)),
            ZoneCommand::Hold { value: DeciCelsius(180), seconds: 7_200 },
            ZoneCommand::Hold { value: DeciCelsius(160), seconds: 3 * 86_400 },
            ZoneCommand::EndHold,
        ];
        for command in commands {
            let (registers, n) = command.registers(7);
            assert_eq!(registers[0], 7);
            let written = |i: usize| (i < n).then_some(registers[i]);
            let kind = SetpointCommand::from_raw(registers[1]).unwrap();
            let value = written(2).map(|v| DeciCelsius(v.cast_signed()));
            let length =
                written(3).zip(written(4)).and_then(|(high, low)| co::COMMAND_LENGTH.bits_from_words(&[high, low]));
            assert_eq!(ZoneCommand::of(kind, value, length), Some(command));
            // Each written value within its register's range.
            for (i, reg) in [co::COMMAND_ZONE, co::SETPOINT_COMMAND, co::COMMAND_VALUE].iter().enumerate().take(n) {
                assert!(reg.accepts(registers[i].into()), "{command:?}: {}", reg.name);
            }
        }
        assert_eq!(
            (co::COMMAND_ZONE.addr + 3, co::COMMAND_LENGTH.words(), co::COMMAND_LENGTH.last() - co::COMMAND_ZONE.addr),
            (co::COMMAND_LENGTH.addr, 2, 4),
            "the four in a run, the length's two words last"
        );
    }
}
