//! Discovering what is on an `unconfigured` port (§4.9; owner,
//! 15.12.2026): the coordinator reads the header of whatever is on the
//! line, and a compatible room unit or coordinator that answers sets the
//! port's mode, as its parent would.
//!
//! Only a coordinator that has a parent (its uplink heard within
//! `crate::uplink::HOLD_MS`), or is the root, probes, so the tree grows
//! from the root hop by hop: a coordinator with no parent never probes,
//! and two parentless coordinators on one link cannot both take it as
//! master. A coordinator probed on a listening port hears a frame
//! addressed to it, promotes that port to its uplink (§4.8), and answers.
//!
//! The contract: while the coordinator may probe, send [`Prober::request`]
//! when it is due ([`Prober::due_ms`]), and give the outcome to
//! [`Prober::reply`]; act on what it found
//! (`crate::coordinator::Coordinator::found`).

use heatbus_protocol::master;
use heatbus_protocol::rtu::{Adu, MAX_ADU};
use heatbus_registers::enums::{DeviceType, PortMode};
use heatbus_registers::room_unit as ru;

use super::Failure;

/// How often a port with nothing found is probed: a device plugged in
/// later is found within this long.
pub const PROBE_EVERY_MS: u64 = 10_000;

const _: () = assert!(
    ru::PROTOCOL_VERSION.addr == heatbus_registers::coordinator::PROTOCOL_VERSION.addr
        && ru::DEVICE_TYPE.addr == ru::PROTOCOL_VERSION.addr + 1,
    "every device type's header in the same place"
);

/// The probe of one listening port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prober {
    unit: u8,
    next_ms: u64,
    sent: bool,
}

impl Prober {
    /// Probe the device at `unit`, at once.
    pub const fn new(unit: u8) -> Prober {
        Prober { unit, next_ms: 0, sent: false }
    }

    /// When the next probe is due; `u64::MAX` while one is awaited.
    pub const fn due_ms(&self) -> u64 {
        if self.sent { u64::MAX } else { self.next_ms }
    }

    /// The probe to send now, if one is due: encoded into `out`.
    pub fn request(&mut self, now_ms: u64, out: &mut [u8; MAX_ADU]) -> Option<usize> {
        if self.sent || now_ms < self.next_ms {
            return None;
        }
        self.sent = true;
        Some(master::read_holding(self.unit, ru::PROTOCOL_VERSION.addr, 2, out))
    }

    /// The outcome of the probe just sent: the mode the port takes for what
    /// answered, if it is a room unit or a coordinator of this map's major.
    pub fn reply(&mut self, now_ms: u64, outcome: Result<Adu<'_>, Failure>) -> Option<PortMode> {
        if !core::mem::replace(&mut self.sent, false) {
            return None;
        }
        self.next_ms = now_ms + PROBE_EVERY_MS;
        let words = master::read_response(outcome.ok()?, self.unit, 2).ok()?;
        let (protocol_version, device_type) = (words.get(0)?, words.get(1)?);
        if !heatbus_registers::compatible(protocol_version) {
            return None;
        }
        match device_type {
            t if t == DeviceType::RoomUnit.raw() => Some(PortMode::RoomUnit),
            t if t == DeviceType::Coordinator.raw() => Some(PortMode::UplinkMaster),
            _ => None,
        }
    }
}
