//! Which of a coordinator's ports answers its parent (§4.2, §4.8): exactly
//! one, so the network stays a tree.
//!
//! A frame addressed to this coordinator is answered on a port that is
//! `uplink_slave`, or on an `unconfigured` one, listening, while no other
//! port has heard the parent within [`HOLD_MS`]: the listening port
//! promotes itself (§4.8 auto-promotion), and holds the uplink until the
//! parent has been silent that long. A port configured `uplink_slave`
//! holds it from boot, and likewise lets it go after that long a silence
//! (§4.8's safety valve), so a re-patched cable heals itself without a
//! change to the configuration. A port in a master mode never answers.
//! Proposal: a promotion lives in RAM, not in the configuration.
//!
//! # Platform contract
//!
//! For each frame addressed to this coordinator (or broadcast), ask
//! [`Uplink::heard`] whether to serve it on the port it came in on; drop it
//! if not, without a reply.

use heatbus_registers::enums::PortMode;

use crate::config::Ports;

/// How long the port that last heard the parent holds the uplink (§4.8:
/// 5 minutes).
pub const HOLD_MS: u64 = 5 * 60 * 1_000;

/// The port that holds the uplink.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Uplink {
    /// The port, numbered from 1, and when it last heard the parent.
    holder: Option<(usize, u64)>,
}

impl Uplink {
    /// At boot, at `now_ms`: the port configured `uplink_slave` holds the
    /// uplink, if there is one.
    pub const fn new(ports: &Ports, now_ms: u64) -> Uplink {
        let mut i = 0;
        while i < ports.modes.len() {
            if matches!(ports.modes[i], PortMode::UplinkSlave) {
                return Uplink { holder: Some((i + 1, now_ms)) };
            }
            i += 1;
        }
        Uplink::NONE
    }

    /// No port holds the uplink.
    const NONE: Uplink = Uplink { holder: None };

    /// A frame addressed to this coordinator came in on `port`, numbered
    /// from 1, at `now_ms`: whether to serve it there.
    pub fn heard(&mut self, ports: &Ports, port: usize, now_ms: u64) -> bool {
        let answers = match ports.mode(port) {
            PortMode::UplinkSlave => true,
            PortMode::Unconfigured => {
                !self.holder.is_some_and(|(p, at)| p != port && now_ms.saturating_sub(at) < HOLD_MS)
            }
            PortMode::RoomUnit | PortMode::UplinkMaster | PortMode::ActuatorOut => false,
        };
        if answers {
            self.holder = Some((port, now_ms));
        }
        answers
    }

    /// The port that holds the uplink at `now_ms`, if one heard the parent
    /// within [`HOLD_MS`].
    pub fn holder(&self, now_ms: u64) -> Option<usize> {
        self.holder.filter(|&(_, at)| now_ms.saturating_sub(at) < HOLD_MS).map(|(p, _)| p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ports(modes: &[PortMode]) -> Ports {
        let mut p = Ports::DEFAULT;
        p.modes[..modes.len()].copy_from_slice(modes);
        p
    }

    #[test]
    fn a_listening_port_promotes_itself_and_holds_the_uplink_while_the_parent_talks() {
        let ports = ports(&[PortMode::RoomUnit]);
        let mut up = Uplink::new(&ports, 0);
        assert!(!up.heard(&ports, 1, 0), "a master port never answers");
        assert!(up.heard(&ports, 2, 0), "port 2 listens, and promotes itself");
        assert!(!up.heard(&ports, 3, 1_000), "port 3 hears a master too: port 2 holds the uplink");
        assert!(up.heard(&ports, 2, HOLD_MS), "the parent talks on port 2");
        assert_eq!(up.holder(2 * HOLD_MS - 1), Some(2));
        assert!(up.heard(&ports, 3, 2 * HOLD_MS), "5 min of silence on port 2: port 3 takes it");
        assert_eq!(up.holder(2 * HOLD_MS), Some(3));
    }

    #[test]
    fn a_configured_uplink_holds_from_boot_and_lets_go_after_five_silent_minutes() {
        let ports = ports(&[PortMode::Unconfigured, PortMode::UplinkSlave]);
        let mut up = Uplink::new(&ports, 0);
        assert!(!up.heard(&ports, 1, 1_000), "a listening port does not promote beside a configured uplink");
        assert!(up.heard(&ports, 2, 2_000));
        assert!(up.heard(&ports, 1, 2_000 + HOLD_MS), "the cable moved to port 1: it promotes itself");
        assert!(up.heard(&ports, 2, 10 * HOLD_MS), "a configured uplink always answers");
    }
}
