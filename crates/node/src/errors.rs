//! A device's error registers (§13.7, §5.6 0x0050–0x0053): the conditions
//! active now, and a count, code and age of the last error event. The same
//! four registers on every device type, kept by the same code.
//!
//! A condition holds its `error_flags` bit while active; its rising edge is
//! an error event. A malformed frame is an event too, and holds `bus_errors`
//! for [`BUS_ERROR_HOLD_S`]. Events on MQTT (§13.7) are the parent's to
//! publish, from the registers' changes.
//!
//! # Platform contract
//!
//! Call [`Errors::advance`] with the uptime, at least once a second, and
//! [`Errors::set`] or [`Errors::bus_error`] as things happen; each returns
//! whether the registers changed, for a device that counts its changes.

use heatbus_registers::bits::error_flags;
use heatbus_registers::enums::ErrorCode;
use heatbus_registers::na;

/// How long `bus_errors` stays set after the last malformed frame, s.
pub const BUS_ERROR_HOLD_S: u32 = 60;

/// Conditions that hold an `error_flags` bit while active. Each device type
/// raises those that apply to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Condition {
    /// A room unit: a fitted sensor does not answer, or answers nonsense.
    SensorFault,
    /// NVM cannot be read or written.
    NvmFault,
    /// The supply voltage is below what the device needs.
    SupplyLow,
    /// A coordinator: a port's device is stale (§4.6).
    PortLink,
    /// A coordinator: a port's device cannot be used.
    PortIncompatible,
    /// A coordinator: a device at or below it failed a firmware update, and
    /// its rollout is halted (§12.7).
    UpdateFailed,
    /// The device kept crashing, and runs in safe mode
    /// ([`crate::safe_mode`]).
    SafeMode,
    /// A room unit: its room temperature sensor answers, and is not
    /// believed (§10.4).
    SensorWrong,
}

impl Condition {
    /// Its bit in `error_flags`.
    pub const fn bit(self) -> u16 {
        match self {
            Condition::SensorFault => error_flags::SENSOR_FAULT,
            Condition::NvmFault => error_flags::NVM_FAULT,
            Condition::SupplyLow => error_flags::SUPPLY_LOW,
            Condition::PortLink => error_flags::PORT_LINK,
            Condition::PortIncompatible => error_flags::PORT_INCOMPATIBLE,
            Condition::UpdateFailed => error_flags::UPDATE_FAILED,
            Condition::SafeMode => error_flags::SAFE_MODE,
            Condition::SensorWrong => error_flags::SENSOR_WRONG,
        }
    }

    /// The code its rising edge leaves in `last_error_code`.
    pub const fn code(self) -> ErrorCode {
        match self {
            Condition::SensorFault => ErrorCode::SensorFault,
            Condition::NvmFault => ErrorCode::NvmFault,
            Condition::SupplyLow => ErrorCode::SupplyLow,
            Condition::PortLink => ErrorCode::PortLink,
            Condition::PortIncompatible => ErrorCode::PortIncompatible,
            Condition::UpdateFailed => ErrorCode::UpdateFailed,
            Condition::SafeMode => ErrorCode::SafeMode,
            Condition::SensorWrong => ErrorCode::SensorWrong,
        }
    }
}

/// The error registers' state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Errors {
    flags: u16,
    count: u16,
    last_code: ErrorCode,
    /// Uptime of the last error event, s.
    last_at: Option<u32>,
    /// Uptime of the last malformed frame, s.
    last_bus_error_at: Option<u32>,
    /// The uptime last seen, s.
    now_s: u32,
}

impl Errors {
    /// No error since boot.
    pub const NONE: Errors =
        Errors { flags: 0, count: 0, last_code: ErrorCode::None, last_at: None, last_bus_error_at: None, now_s: 0 };

    /// Advance to `uptime_s`, seconds since boot: clears `bus_errors` once
    /// it has been held long enough. Whether the registers changed.
    pub fn advance(&mut self, uptime_s: u32) -> bool {
        self.now_s = uptime_s.max(self.now_s);
        let expired = self.last_bus_error_at.is_some_and(|t| self.now_s.saturating_sub(t) >= BUS_ERROR_HOLD_S);
        if self.flags & error_flags::BUS_ERRORS != 0 && expired {
            self.flags &= !error_flags::BUS_ERRORS;
            return true;
        }
        false
    }

    /// Raise or clear `condition`; a rising edge is an error event. Whether
    /// the registers changed.
    pub const fn set(&mut self, condition: Condition, active: bool) -> bool {
        let was = self.flags & condition.bit() != 0;
        if active && !was {
            self.flags |= condition.bit();
            self.record(condition.code());
            true
        } else if !active && was {
            self.flags &= !condition.bit();
            true
        } else {
            false
        }
    }

    /// A malformed frame arrived: an error event, and `bus_errors` held for
    /// [`BUS_ERROR_HOLD_S`].
    pub const fn bus_error(&mut self) {
        self.flags |= error_flags::BUS_ERRORS;
        self.last_bus_error_at = Some(self.now_s);
        self.record(ErrorCode::BusFrame);
    }

    const fn record(&mut self, code: ErrorCode) {
        self.count = self.count.saturating_add(1);
        self.last_code = code;
        self.last_at = Some(self.now_s);
    }

    /// `error_flags`.
    pub const fn flags(&self) -> u16 {
        self.flags
    }

    /// Whether `condition` is active.
    pub const fn is_set(&self, condition: Condition) -> bool {
        self.flags & condition.bit() != 0
    }

    /// The four registers from 0x0050: `error_flags`, `error_count`,
    /// `last_error_code`, `last_error_age`.
    pub fn words(&self) -> [u16; 4] {
        let age = match self.last_at {
            Some(t) => u16::try_from(self.now_s.saturating_sub(t)).unwrap_or(u16::MAX).min(na::U16 - 1),
            None => na::U16,
        };
        [self.flags, self.count, self.last_code.raw(), age]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rising_edge_counts_once_and_the_age_runs_from_it() {
        let mut e = Errors::NONE;
        assert_eq!(e.words(), [0, 0, 0, 0xFFFF]);
        e.advance(10);
        assert!(e.set(Condition::PortLink, true));
        assert!(!e.set(Condition::PortLink, true), "still active: no new event");
        e.advance(25);
        assert_eq!(e.words(), [error_flags::PORT_LINK, 1, ErrorCode::PortLink.raw(), 15]);
        assert!(e.set(Condition::PortLink, false));
        assert_eq!(e.words()[..2], [0, 1], "clearing is not an event");
    }

    #[test]
    fn a_malformed_frame_holds_bus_errors_for_a_minute() {
        let mut e = Errors::NONE;
        e.advance(5);
        e.bus_error();
        assert_eq!(e.words()[..3], [error_flags::BUS_ERRORS, 1, ErrorCode::BusFrame.raw()]);
        assert!(!e.advance(5 + BUS_ERROR_HOLD_S - 1));
        assert!(e.advance(5 + BUS_ERROR_HOLD_S));
        assert_eq!(e.flags(), 0);
    }

    #[test]
    fn the_registers_lie_where_words_puts_them() {
        use heatbus_registers::{coordinator as co, room_unit as ru};
        for block in [
            [ru::ERROR_FLAGS.addr, ru::ERROR_COUNT.addr, ru::LAST_ERROR_CODE.addr, ru::LAST_ERROR_AGE.addr],
            [co::ERROR_FLAGS.addr, co::ERROR_COUNT.addr, co::LAST_ERROR_CODE.addr, co::LAST_ERROR_AGE.addr],
        ] {
            assert_eq!(block, [0x0050, 0x0051, 0x0052, 0x0053], "words() is in this order");
        }
    }
}
