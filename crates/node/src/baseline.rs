//! A zone's base, and how the coordinator keeps it on the zone's room unit
//! (§8.3; owner, 15.12.2026).
//!
//! What a zone heats to, first match wins: a hold on the unit; else the
//! base ([`schedule::base`]: in Manual the manual setpoint, in Auto the
//! current cell's value, or the manual setpoint where the cell is empty or
//! the time is not valid); clamped to the zone's limits; raised to the condensation
//! floor ([`crate::regulate`]).
//!
//! The base reaches the unit as its baseline (`setpoint_baseline`), sent as
//! a command ([`crate::poll::commands`]) whenever the base changes: a new
//! cell, a new mode or manual setpoint, a unit seen for the first time
//! (after a boot the coordinator's value wins). A baseline the unit changes
//! on its own, a change for good at the wall, is
//!
//! - in Manual, the new manual setpoint, which the coordinator takes and
//!   stores;
//! - in Auto, left to stand until the next change of the base. Slice 2 makes
//!   it a hold until the next scheduled change on the unit, as §8.3 decides;
//!   until then a coordinator's restart sends the schedule's value again.
//!
//! The caller's contract: call [`Keeper::step`] once a second for each zone
//! with a room unit, with the zone's [`Base`]; store the zone when it
//! returns a manual setpoint.

use heatbus_control::DeciCelsius;
use heatbus_control::schedule::{self, Source, ZoneMode};
use heatbus_control::time::LocalTime;
use heatbus_registers::enums::{SetpointCommand, SetpointSource};
use heatbus_registers::room_unit as ru;

use crate::config::Zone;
use crate::poll::RoomUnitPoller;
use crate::poll::commands::Command;

/// A zone's base now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Base {
    /// The value, clamped to the zone's limits.
    pub value: DeciCelsius,
    /// Where it comes from.
    pub source: Source,
    /// Whether the clamp changed it: the zone cannot reach what its
    /// schedule or manual setpoint asks.
    pub clamped: bool,
}

impl Base {
    /// The base of `zone` at `now` (`None` while the time is not valid).
    pub fn of(zone: &Zone, now: Option<LocalTime>) -> Base {
        let (raw, source) = schedule::base(zone.schedule_mode(), &zone.grid, zone.manual_setpoint, now);
        let (value, limit) = zone.policy.clamp(raw);
        Base { value, source, clamped: limit.is_some() }
    }

    /// What sets the zone's setpoint, as the zone state shows it: a hold on
    /// `unit` above the base.
    pub fn source(&self, unit: &RoomUnitPoller) -> SetpointSource {
        if unit.word(ru::OVERRIDE_REMAINING.addr).is_some_and(|s| s != 0) {
            return SetpointSource::Hold;
        }
        match self.source {
            Source::Manual => SetpointSource::Manual,
            Source::Schedule => SetpointSource::Schedule,
            Source::NoClock => SetpointSource::NoClock,
        }
    }
}

/// A setpoint command from the parent for one zone (`setpoint_command`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ZoneCommand {
    /// As a change for good at the wall.
    Set(DeciCelsius),
    /// Hold `value` for `seconds`.
    Hold {
        /// The setpoint while it holds.
        value: DeciCelsius,
        /// How long, at least 1 s.
        seconds: u16,
    },
    /// End the hold running.
    EndHold,
}

impl ZoneCommand {
    /// The command of `kind` with its value and length, where it takes
    /// them; `None` where one it takes is missing or a hold lasts 0 s.
    pub fn of(kind: SetpointCommand, value: Option<DeciCelsius>, seconds: Option<u16>) -> Option<ZoneCommand> {
        Some(match kind {
            SetpointCommand::Set => ZoneCommand::Set(value?),
            SetpointCommand::Hold => ZoneCommand::Hold { value: value?, seconds: seconds.filter(|&s| s > 0)? },
            SetpointCommand::EndHold => ZoneCommand::EndHold,
        })
    }

    /// Carry the command out on `zone` and its `unit`: whether it changed
    /// the zone's configuration (a manual setpoint, in Manual).
    pub fn apply(self, zone: &mut Zone, unit: &mut RoomUnitPoller) -> bool {
        let command = match (self, zone.schedule_mode()) {
            (ZoneCommand::Set(value), ZoneMode::Manual) => {
                let changed = zone.manual_setpoint != value || !zone.manual_set();
                zone.set_manual(value);
                return changed;
            }
            // Until the next change of the base (§8.3).
            (ZoneCommand::Set(value), ZoneMode::Auto) => Command::Baseline(value),
            (ZoneCommand::Hold { value, seconds }, _) => Command::Hold { value, seconds },
            (ZoneCommand::EndHold, _) => Command::EndHold,
        };
        // Its value was checked against the absolute range on the way in.
        unit.command(command).ok();
        false
    }
}

/// What a zone's base last was on its unit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keeper {
    /// The base last sent or taken, while the unit's mirror is held.
    last: Option<DeciCelsius>,
}

impl Keeper {
    /// None sent yet.
    pub const NEW: Keeper = Keeper { last: None };

    /// Keep `base` on `unit` for a zone in `mode`. Returns the unit's
    /// baseline where it changed it in Manual: the zone's new manual
    /// setpoint.
    pub fn step(&mut self, mode: ZoneMode, base: DeciCelsius, unit: &mut RoomUnitPoller) -> Option<DeciCelsius> {
        let Some(held) = unit.word(ru::SETPOINT_BASELINE.addr).map(|w| DeciCelsius(w.cast_signed())) else {
            // Not read in full yet, or removed: send the base once it is.
            self.last = None;
            return None;
        };
        if self.last != Some(base) {
            self.last = Some(base);
            if held != base {
                unit.command(Command::Baseline(base)).ok();
            }
            return None;
        }
        let sending = unit.commands().any(|c| matches!(c, Command::Baseline(_)));
        if held == base || sending {
            return None;
        }
        match mode {
            ZoneMode::Manual => {
                self.last = Some(held);
                Some(held)
            }
            ZoneMode::Auto => None,
        }
    }
}
