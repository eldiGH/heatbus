//! The root's MQTT side (§13; owner, 16.12.2026): what the root publishes
//! for Home Assistant and anything else on the broker, and the everyday
//! control it takes back. Only the root talks to MQTT, and heating never
//! depends on it: a command goes down as one from the parent would.
//!
//! Topics, under a prefix that is a setting (`heatbus` by default):
//!
//! | Topic | What | When | Retained |
//! |---|---|---|---|
//! | `status` | `online`, the last will `offline` | on connecting | yes |
//! | `heartbeat` | `ts`, `seq`, `nodes`, `healthy`, `errors` | 30 s | no |
//! | `zone/<k>/state` | the zone, below | on a change past its deadband, 30 s | yes |
//! | `node/<path>/measurements` | a room unit's readings | 30 s | no |
//! | `node/<path>/diagnostics` | a device's version, uptime, errors, age | 5 min | no |
//! | `events` | errors raised and cleared, devices lost and back, commands refused | as they come | no |
//! | `rollout` | the rollout page | on a change | yes |
//! | `away` | Away (§8.7): `active`, its `setpoint`, `until` when, how many rooms are `waiting` to be told | on a change | yes |
//!
//! `<path>` is the device's path from the root, its hops joined by `-`
//! (`2-1`), `root` for the root itself. Payloads are JSON, times ISO 8601
//! UTC, what is not known `null`, the spec's enum names in lowercase. The
//! zone's state is retained, a departure from §13.6, so a client that
//! starts sees every zone at once (a proposal, 16.12.2026). Commands:
//! [`command`]. Home Assistant finds the zones by its MQTT discovery: a
//! climate entity a zone with a room unit, and its temperature, humidity
//! and CO₂ as sensors, one device a zone ([`publish`]), at
//! `homeassistant/<component>/<node>/zone_<k>[_<sensor>]/config`, the node
//! the prefix as an identifier, so a broker's ACL needs only
//! `homeassistant/status` to read and `homeassistant/+/<node>/#` to write.
//! Away is a device of its own there, with when it ends and a button that
//! ends it.
//!
//! With commands over MQTT switched off (`mqtt_no_commands`, §8.7) the root
//! subscribes to no command topic, refuses what comes all the same, and
//! Home Assistant keeps only what shows a value.
//!
//! Proposals (16.12.2026): the codec is our own ([`packet`]: MQTT 3.1.1,
//! QoS 0, no heap), where §12.3 named `rust-mqtt` or `minimq`, as the root
//! needs a small part of it, written as the rest of `crates/` is, without
//! I/O; plain TCP or TLS 1.3 (`heatbus_tls`) with a user and password; the deadbands of
//! §13.4 fixed, not registers yet.

pub mod command;
pub mod json;
pub mod packet;
pub mod publish;

use core::fmt::{self, Write};

/// A topic or a short text written into a fixed buffer.
pub struct Line<const N: usize> {
    buf: [u8; N],
    len: usize,
    full: bool,
}

impl<const N: usize> Default for Line<N> {
    fn default() -> Self {
        Line::new()
    }
}

impl<const N: usize> Line<N> {
    /// Empty.
    pub const fn new() -> Line<N> {
        Line { buf: [0; N], len: 0, full: false }
    }

    /// Empty again.
    pub const fn clear(&mut self) {
        self.len = 0;
        self.full = false;
    }

    /// The text, or `None` where it did not fit.
    pub fn as_str(&self) -> Option<&str> {
        if self.full { None } else { core::str::from_utf8(&self.buf[..self.len]).ok() }
    }
}

impl<const N: usize> Write for Line<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        match self.buf.get_mut(self.len..self.len + s.len()) {
            Some(dst) if !self.full => {
                dst.copy_from_slice(s.as_bytes());
                self.len += s.len();
                Ok(())
            }
            _ => {
                self.full = true;
                Err(fmt::Error)
            }
        }
    }
}

/// The topic `<prefix>/status`: `online` while connected, retained, and
/// the last will's `offline`.
pub fn status_topic(prefix: &str) -> Line<{ publish::TOPIC_BYTES }> {
    let mut line = Line::new();
    let _ = write!(line, "{prefix}/status");
    line
}

/// The SUBSCRIBE of the command topics under `prefix`, where `commands`
/// are taken, and Home Assistant's status, as packet `id`, into `out`: its
/// length.
pub fn subscribe(prefix: &str, commands: bool, id: u16, out: &mut [u8]) -> Option<usize> {
    if !commands {
        return packet::subscribe(id, &[command::HA_STATUS], out);
    }
    let mut lines = [const { Line::<{ publish::TOPIC_BYTES }>::new() }; 4];
    for (line, what) in lines.iter_mut().zip(["zone/+/setpoint", "zone/+/normal", "zone/+/hold", "away"]) {
        write!(line, "{prefix}/{what}/set").ok()?;
    }
    let [a, b, c, d] = &lines;
    packet::subscribe(id, &[a.as_str()?, b.as_str()?, c.as_str()?, d.as_str()?, command::HA_STATUS], out)
}

/// A client identifier for the broker: `heatbus-` and the prefix, its
/// characters other than letters and digits as `-`.
pub fn client_id(prefix: &str) -> Line<48> {
    let mut line = Line::new();
    let _ = line.write_str("heatbus");
    if prefix != crate::network::DEFAULT_PREFIX {
        let _ = line.write_char('-');
        for c in prefix.chars() {
            let _ = line.write_char(if c.is_ascii_alphanumeric() { c } else { '-' });
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_topic_subscriptions_and_client_id_follow_the_prefix() {
        assert_eq!(status_topic("home/heat").as_str(), Some("home/heat/status"));
        let mut out = [0u8; 200];
        let n = subscribe("hb", true, 1, &mut out).unwrap();
        let text = String::from_utf8_lossy(&out[..n]);
        let zone = ["hb/zone/+/setpoint/set", "hb/zone/+/normal/set", "hb/zone/+/hold/set"];
        let n_off = subscribe("hb", false, 1, &mut [0u8; 200]).unwrap();
        assert_eq!(n_off, 2 + 2 + 2 + "homeassistant/status".len() + 1, "no command taken: its status alone");
        for filter in zone.into_iter().chain(["hb/away/set", "homeassistant/status"]) {
            assert!(text.contains(filter), "{filter}");
        }
        assert_eq!(client_id("heatbus").as_str(), Some("heatbus"));
        assert_eq!(client_id("home/heat").as_str(), Some("heatbus-home-heat"));
        let mut line = Line::<4>::new();
        assert!(line.write_str("12345").is_err());
        assert_eq!(line.as_str(), None);
    }
}
