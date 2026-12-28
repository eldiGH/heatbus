//! A room unit's own settings and its restart, as a parent sets them
//! ([`crate::board`]; a proposal, 24.12.2026): the calibration offsets,
//! which the unit stores, and `cmd` with `reboot`.
//!
//! Unlike what the coordinator keeps on a unit ([`super::writes`]), these
//! are the unit's: each is written once, after the kept groups and the
//! setpoint commands, and the block is read back in the same cycle, so the
//! mirror shows what the unit holds.
//!
//! - A setting whose reply was lost is written again in the next cycle: it
//!   says what the value is, so twice does no harm.
//! - A restart is written once. Its reply lost, it may have restarted the
//!   unit or not, and it is not sent again, so that nothing restarts twice.
//!   No block is read after it: the unit is gone until it has started.
//! - What the unit refuses is dropped ([`Event::Refused`]), and so is
//!   everything waiting when the unit turns stale: a setting that arrived
//!   hours later would be a surprise.

use heatbus_protocol::master;
use heatbus_protocol::rtu::{Adu, MAX_ADU};
use heatbus_registers::room_unit as ru;

use super::{Event, Problem, Request, RoomUnitPoller, Step, bump, problem};
use crate::board::{BoardSetting, UNIT_SETTINGS};

/// One register of the unit's own, to be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct OwnWrite {
    /// The register on the unit.
    pub addr: u16,
    /// Its raw value.
    pub value: u16,
}

impl OwnWrite {
    /// Whether it restarts the unit.
    pub const fn is_restart(self) -> bool {
        self.addr == ru::CMD.addr
    }

    /// For logs: `restart`, `own setting`.
    pub const fn name(self) -> &'static str {
        if self.is_restart() { "restart" } else { "own setting" }
    }
}

/// Those on their way to one unit, in the order they were given: each of
/// its settings once, and a restart.
#[derive(Clone, Copy, Debug)]
pub(super) struct Own([Option<OwnWrite>; UNIT_SETTINGS.len() + 1]);

impl Own {
    /// None.
    pub(super) const NONE: Own = Own([None; UNIT_SETTINGS.len() + 1]);

    /// Keep those that `keep` says, in their order.
    fn retain(&mut self, keep: impl Fn(&OwnWrite) -> bool) {
        let mut kept = Own::NONE;
        for (slot, write) in kept.0.iter_mut().zip(self.0.iter().flatten().filter(|write| keep(write))) {
            *slot = Some(*write);
        }
        *self = kept;
    }
}

impl RoomUnitPoller {
    /// Write `setting` of the unit's own to it, or restart it: after the
    /// next cycle's reads, in place of an older value of the same setting
    /// that still waits. Dropped where the unit is stale, or the setting is
    /// no room unit's. Whether it was taken.
    pub fn set_own(&mut self, setting: BoardSetting) -> bool {
        if !setting.fits(false) || self.link.is_stale() {
            return false;
        }
        let write = OwnWrite { addr: setting.addr(), value: setting.value() };
        self.own.retain(|held| held.addr != write.addr);
        // As many slots as there are registers to write.
        let free = self.own.0.iter_mut().find(|slot| slot.is_none());
        free.map(|slot| *slot = Some(write)).is_some()
    }

    /// Whether any waits to be written.
    pub const fn own_pending(&self) -> bool {
        self.own.0[0].is_some()
    }

    /// Forget those waiting: the unit went silent.
    pub(super) const fn forget_own(&mut self) {
        self.own = Own::NONE;
    }

    /// The next to write this cycle.
    pub(super) fn next_own(&self) -> Option<OwnWrite> {
        self.own.0[0].filter(|_| self.identified && self.have_image && !self.link.is_stale())
    }

    /// The request for `write`, encoded into `out`; its length.
    pub(super) fn encode_own(&self, write: OwnWrite, out: &mut [u8; MAX_ADU]) -> usize {
        master::write_single(self.unit, write.addr, write.value, out)
    }

    /// The reply to `write`.
    pub(super) fn own_written(&mut self, write: OwnWrite, now_ms: u64, adu: Result<Adu<'_>, Problem>) -> Option<Event> {
        let outcome =
            adu.and_then(|adu| master::write_single_response(adu, self.unit, write.addr, write.value).map_err(problem));
        match outcome {
            Ok(()) => {
                self.link.answered();
                self.link.completed();
                bump(&mut self.link.counters.writes);
                self.own.retain(|held| *held != write);
                if write.is_restart() {
                    // Gone until it has started: nothing more this cycle,
                    // and then its uptime, which alone may tell that it did.
                    (self.step, self.refresh) = (Step::Wait, true);
                } else {
                    self.writes.confirm = true;
                    self.link.next_request();
                    self.step = Step::Writes;
                }
                None
            }
            // The unit answered: it will not take this.
            Err(p @ Problem::Exception(code)) => {
                self.link.problem(p);
                self.own.retain(|held| *held != write);
                self.link.next_request();
                self.step = Step::Writes;
                Some(Event::Refused { request: Request::Own(write), code })
            }
            Err(p) => {
                self.link.problem(p);
                if write.is_restart() {
                    // It may have taken it.
                    self.own.retain(|held| *held != write);
                    self.refresh = true;
                }
                self.failed(Request::Own(write), now_ms)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poll::tests::{Bench, Line, bench};
    use crate::room_unit::RoomUnit;
    use heatbus_protocol::path::Path;
    use heatbus_registers::enums::Command;
    use std::vec::Vec;

    fn offset(reg: &heatbus_registers::Reg, value: i16) -> BoardSetting {
        BoardSetting::of(Path::HERE, reg.addr, value.cast_unsigned()).unwrap()
    }

    /// The unit's own registers written since `from`.
    fn sent(b: &Bench<RoomUnit>, from: u64) -> Vec<OwnWrite> {
        b.reads(from).into_iter().filter_map(|r| if let Request::Own(w) = r { Some(w) } else { None }).collect()
    }

    #[test]
    fn a_calibration_offset_is_written_once_and_read_back_in_the_same_cycle() {
        let mut b = bench();
        b.run_until(1_500);
        assert!(b.poller.set_own(offset(&ru::CAL_TEMP_OFFSET, -35)));
        assert!(b.poller.set_own(offset(&ru::CAL_RH_OFFSET, 150)));
        assert!(b.poller.set_own(offset(&ru::CAL_TEMP_OFFSET, -40)), "a newer value takes the older one's place");
        assert!(b.poller.own_pending());
        b.run_until(2_500);
        let rh = OwnWrite { addr: ru::CAL_RH_OFFSET.addr, value: 150 };
        let temp = OwnWrite { addr: ru::CAL_TEMP_OFFSET.addr, value: (-40i16).cast_unsigned() };
        assert_eq!(sent(&b, 1_500), [rh, temp]);
        assert!(!b.poller.own_pending());
        assert_eq!((b.device.image().cal_temp_offset, b.device.image().cal_rh_offset), (-40, 150));
        assert_eq!(b.poller.word(ru::CAL_TEMP_OFFSET.addr), Some((-40i16).cast_unsigned()), "read back");
        b.run_until(6_000);
        assert_eq!(sent(&b, 2_500), [], "once");
    }

    #[test]
    fn a_calibration_offset_whose_reply_was_lost_is_written_again() {
        let mut b = bench();
        b.run_until(1_500);
        b.line = Line::DropWrite;
        assert!(b.poller.set_own(offset(&ru::CAL_CO2_OFFSET, 40)));
        b.run_until(2_500);
        assert!(b.poller.own_pending(), "it may not have arrived");
        b.line = Line::Good;
        b.run_until(4_500);
        assert!(!b.poller.own_pending());
        assert_eq!(b.device.image().cal_co2_offset, 40);
    }

    #[test]
    fn a_restart_is_written_once_even_where_its_reply_is_lost() {
        let mut b = bench();
        b.run_until(1_500);
        b.line = Line::DropWrite;
        assert!(b.poller.set_own(BoardSetting::restart(Path::HERE)));
        b.run_until(2_500);
        b.line = Line::Good;
        b.run_until(8_000);
        let restart = OwnWrite { addr: ru::CMD.addr, value: Command::Reboot.raw() };
        assert_eq!(sent(&b, 1_500), [restart], "never a second time");
        assert!(!b.poller.own_pending());
    }

    #[test]
    fn nothing_of_a_units_own_waits_for_a_silent_unit() {
        let mut b = bench();
        b.run_until(1_500);
        b.line = Line::Drop;
        assert!(b.poller.set_own(offset(&ru::CAL_TEMP_OFFSET, 10)));
        b.run_until(4_500);
        assert!(b.poller.is_stale() && !b.poller.own_pending(), "dropped as the unit went silent");
        assert!(!b.poller.set_own(offset(&ru::CAL_TEMP_OFFSET, 10)), "and not taken while it is");
        assert!(
            !b.poller
                .set_own(BoardSetting::of(Path::HERE, heatbus_registers::coordinator::PORT_1_MODE.addr, 1).unwrap())
        );
        b.line = Line::Good;
        b.run_until(9_000);
        assert_eq!(sent(&b, 0), []);
        assert_eq!(b.device.image().cal_temp_offset, 0);
    }
}
