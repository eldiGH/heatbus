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
//! value wins). With it goes the schedule ahead ([`ahead`], §8.6), so that
//! the unit knows when the base changes next.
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
//! A baseline sent at the same moment as the unit's hold ends is dropped as
//! if the wall had changed the setpoint meanwhile ([`crate::poll::commands`]
//! cannot tell which came later), and now that a hold lasts until the next
//! change, that is the usual case: the keeper sends it again where the
//! unit's baseline has not moved since.
//!
//! The caller's contract: call [`Keeper::step`] once a second for each zone
//! with a room unit, with the zone's [`Base`], and keep [`ahead`] on the
//! unit; give the level the temperature the keeper returns
//! ([`Zone::set_level`]), and store the zone.

use heatbus_control::DeciCelsius;
use heatbus_control::levels::Level;
use heatbus_control::schedule::{self, Ahead, Source};
use heatbus_control::time::LocalTime;
use heatbus_registers::enums::{SetpointCommand, SetpointSource};
use heatbus_registers::room_unit as ru;

use crate::changed::{By, Changed};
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

/// The schedule ahead of `zone` at `now` (§8.6): the next changes of its
/// base, as its limits clamp them; none without valid time.
pub fn ahead(zone: &Zone, now: Option<LocalTime>) -> Ahead {
    now.map_or(Ahead::NONE, |now| Ahead::of(&zone.levels(), &zone.week, &zone.policy, now))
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
}

impl Keeper {
    /// None sent yet.
    pub const NEW: Keeper = Keeper { last: None, from: None, seen: None };

    /// Keep `base`, that of `level`, on `unit`. Returns the unit's
    /// baseline where a hand at the wall changed it, with the level whose
    /// base was kept there: that level's new temperature.
    pub fn step(&mut self, level: Level, base: DeciCelsius, unit: &mut RoomUnitPoller) -> Option<(Level, DeciCelsius)> {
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
        {
            self.last = Some((kept, held));
            return Some((kept, held));
        }
        if self.last != Some((level, base)) {
            let same = self.last.is_some_and(|(_, last)| last == base);
            self.last = Some((level, base));
            if same && self.from.is_none() {
                // Another level of the same temperature: nothing to send,
                // and a baseline that differs is looked at below.
                return self.taken(level, base, held, pending, unit);
            }
            self.from = (held != base).then_some(held);
            // Also where the unit holds it but an older base is still on
            // its way there: this one takes its place.
            if held != base || pending {
                unit.command(Command::Baseline(base)).ok();
            }
            return None;
        }
        self.taken(level, base, held, pending, unit)
    }

    /// With `base` of `level` kept on `unit`, which shows `held`: the
    /// change at the wall, if `held` is one.
    fn taken(
        &mut self,
        level: Level,
        base: DeciCelsius,
        held: DeciCelsius,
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
        if self.from == Some(held) {
            // Dropped, though nothing at the wall moved the baseline.
            unit.command(Command::Baseline(base)).ok();
            return None;
        }
        self.from = None;
        self.last = Some((level, held));
        Some((level, held))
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
