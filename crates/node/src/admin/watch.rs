//! What the live feed shows of the tree (§4.9; a proposal, 20.12.2026,
//! `docs/notes/admin-page.md`): a message for the root, one for each zone
//! in use and one for each device the root holds, each sent when the feed
//! opens and again whenever what it says changes, at most once a pass.
//!
//! - `device`: its `path` (`"root"`, `"1"`, `"3-1"`), whether it is
//!   `stale`, its `kind` (`room_unit`, `coordinator`), and its diagnostics
//!   as MQTT gives them (§13.8: `fw_version`, `errors`, `error_count`, a room unit's `temp_mcu` and
//!   `v_supply`, and its readings: `temperature`, `humidity`, `co2`, `voc`,
//!   `nox`, `pressure`, `lux`, `sensors_ok`). The root's are its own
//!   (`wifi_rssi`, `clock`). Not its uptime or age, which change each
//!   second: the page counts from when a message came.
//! - `zone`: its number `zone`, its room unit's path `unit` (`null` for
//!   none), its limits `min` and `max` in °C, which a setpoint is kept
//!   within, `week`, a number that moves whenever its week changes (its
//!   `schedule_version`: the page then reads the week again,
//!   `super::feed`), and its state as MQTT publishes it (§13.4).
//!   A zone is in use while it has a room unit or a name.
//! - A device no longer held, or a zone no longer in use: its `path` or
//!   `zone` with `"gone": true`.
//!
//! What was last sent of each is kept as a hash of its bytes, so that a
//! watcher is small enough for every feed to have its own (a collision
//! costs one change unseen until the next).
//!
//! **The platform's contract:** each second, call [`Watcher::step`] until
//! it gives [`Step::Done`], sending each [`Step::Send`]; hold the
//! coordinator for one step at a time, as each does a little of the pass.
//!
//! The devices are stepped through by their place among those held, so a
//! device that goes mid-pass moves the ones after it up a place, and the
//! next of them is skipped until the next pass: a second late, or in a
//! reconnected feed's first pass, missing from the page for a second.

use crate::config::ZONES;
use crate::coordinator::Coordinator;
use crate::coordinator::tree::{self, Held};
use crate::mqtt::json::Json;
use crate::mqtt::publish::{self, View};
use crate::poll::Port;
use heatbus_protocol::path::Path;

/// How many devices the watcher follows: the root's inventory holds 63.
pub const DEVICES: usize = 64;

/// The steps of a pass: the root, the zones, the devices held, then those
/// no longer held.
const STEPS: usize = 1 + ZONES + 2 * DEVICES;
const _: () = assert!(STEPS <= u16::MAX as usize, "a step fits its counter");

/// What one step gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<'a> {
    /// A message to send.
    Send(&'a [u8]),
    /// Nothing changed here; step on.
    Quiet,
    /// The pass is over: step again at the next second.
    Done,
}

/// What a feed has sent of the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Watcher {
    /// Each hash as last sent; [`UNSENT`] for none.
    root: u32,
    zones: [u32; ZONES],
    /// The devices sent, by path; a free slot's hash is [`UNSENT`].
    devices: [(Path, u32); DEVICES],
    step: u16,
}

/// The hash of nothing sent: no message hashes to it.
const UNSENT: u32 = 0;

impl Default for Watcher {
    fn default() -> Self {
        Watcher::NEW
    }
}

/// FNV-1a of `bytes`, never [`UNSENT`].
fn hash(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811C_9DC5, |h: u32, &b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193)).max(1)
}

impl Watcher {
    /// A feed that has sent nothing: its first pass sends everything.
    pub const NEW: Watcher =
        Watcher { root: UNSENT, zones: [UNSENT; ZONES], devices: [(Path::HERE, UNSENT); DEVICES], step: 0 };

    /// The next step of the pass over `c` and its `ports` at `now_ms`,
    /// a message written into `out` (at least [`super::feed::MAX_MESSAGE`]).
    pub fn step<'b>(&mut self, c: &Coordinator, ports: &[Port], now_ms: u64, out: &'b mut [u8]) -> Step<'b> {
        let v = View { c, ports, now_ms };
        let step = usize::from(self.step);
        if step >= STEPS {
            self.step = 0;
            return Step::Done;
        }
        self.step += 1;
        let len = if step == 0 {
            self.root(&v, out)
        } else if let Some(k) = step.checked_sub(1).filter(|&k| k < ZONES) {
            self.zone(&v, k, out)
        } else if let Some(i) = step.checked_sub(1 + ZONES).filter(|&i| i < DEVICES) {
            v.held().nth(i).and_then(|device| self.device(&v, &device, out))
        } else {
            self.gone(&v, step - 1 - ZONES - DEVICES, out)
        };
        match len {
            Some(len) => out.get(..len).map_or(Step::Quiet, Step::Send),
            None => Step::Quiet,
        }
    }

    /// The root's message, where it changed.
    fn root(&mut self, v: &View<'_>, out: &mut [u8]) -> Option<usize> {
        let mut j = Json::new(out);
        j.open().key("type").string("device").key("path").string("root").key("stale").bool(false);
        j.key("kind").string("coordinator");
        publish::root_fields(&mut j, v)?;
        j.close();
        changed(&mut self.root, j.finish()?)
    }

    /// Zone `k`'s message, where it changed; its end, where it is no
    /// longer in use.
    fn zone(&mut self, v: &View<'_>, k: usize, out: &mut [u8]) -> Option<usize> {
        let zone = v.zone(k)?;
        let mut j = Json::new(out);
        j.open().key("type").string("zone").key("zone").int(i64::try_from(k).ok()?);
        if zone.unit.is_here() && zone.name.is_empty() {
            (core::mem::replace(&mut self.zones[k], UNSENT) != UNSENT).then_some(())?;
            j.key("gone").bool(true).close();
            return Some(j.finish()?.len());
        }
        j.key("unit");
        if zone.unit.is_here() {
            j.null();
        } else {
            j.string(publish::path_text(zone.unit).as_str()?);
        }
        j.key("min").fixed(zone.policy.min.0.into(), 1).key("max").fixed(zone.policy.max.0.into(), 1);
        j.key("week").int(v.c.schedule_version(k).into());
        publish::zone_fields(&mut j, v, k, &v.shown(k)?)?;
        j.close();
        changed(&mut self.zones[k], j.finish()?)
    }

    /// `device`'s message, where it changed.
    fn device(&mut self, v: &View<'_>, device: &Held, out: &mut [u8]) -> Option<usize> {
        let node = tree::at(v.ports, device.path);
        let mut j = Json::new(out);
        j.open().key("type").string("device").key("path").string(publish::path_text(device.path).as_str()?);
        j.key("stale").bool(device.stale).key("kind").string(publish::kind(device));
        publish::device_fields(&mut j, device, node);
        if !device.coordinator {
            publish::measurement_fields(&mut j, node);
        }
        j.close();
        let text = j.finish()?;
        let held = |&(p, h): &(Path, u32)| h != UNSENT && p == device.path;
        let slot = match self.devices.iter().position(held) {
            Some(i) => i,
            None => self.devices.iter().position(|&(_, h)| h == UNSENT)?,
        };
        self.devices[slot].0 = device.path;
        changed(&mut self.devices[slot].1, text)
    }

    /// The end of the device in slot `i`, where it is no longer held.
    fn gone(&mut self, v: &View<'_>, i: usize, out: &mut [u8]) -> Option<usize> {
        let (path, h) = *self.devices.get(i)?;
        if h == UNSENT || v.held().any(|d| d.path == path) {
            return None;
        }
        self.devices[i].1 = UNSENT;
        let mut j = Json::new(out);
        j.open().key("type").string("device").key("path").string(publish::path_text(path).as_str()?);
        j.key("gone").bool(true).close();
        Some(j.finish()?.len())
    }
}

/// `text`'s length where its hash differs from `last`, which then holds it.
fn changed(last: &mut u32, text: &[u8]) -> Option<usize> {
    let h = hash(text);
    (*last != h).then(|| {
        *last = h;
        text.len()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::feed::MAX_MESSAGE;
    use crate::config::Config;
    use crate::coordinator::tests::BOARD;
    use crate::poll::tests::bench;
    use crate::text::Text;
    use heatbus_registers::enums::PortMode;
    use serde_json::Value;

    /// Every message of one pass.
    fn pass(w: &mut Watcher, c: &Coordinator, ports: &[Port], now: u64) -> Vec<Value> {
        let mut out = [0; MAX_MESSAGE];
        let mut sent = vec![];
        loop {
            match w.step(c, ports, now, &mut out) {
                Step::Send(text) => sent.push(serde_json::from_slice(text).unwrap()),
                Step::Quiet => {}
                Step::Done => return sent,
            }
        }
    }

    fn named(name: &str) -> Coordinator {
        let mut config = Config::DEFAULT;
        config.zones[0].set_unit(Path::from_hops(&[1]).unwrap());
        config.zones[0].name = Text::of(name).unwrap();
        config.zones[3].name = Text::of("Attic").unwrap();
        Coordinator::new(&BOARD, config)
    }

    #[test]
    fn the_first_pass_sends_everything_and_the_next_only_what_changed() {
        let c = named("Living room");
        let ports = vec![Port::of(PortMode::RoomUnit, 1), Port::Off];
        let mut w = Watcher::NEW;
        let first = pass(&mut w, &c, &ports, 1_000);
        let types: Vec<_> = first.iter().map(|m| (m["type"].as_str().unwrap(), m["zone"].as_i64())).collect();
        assert_eq!(types, [("device", None), ("zone", Some(0)), ("zone", Some(3))]);
        assert_eq!(first[0]["path"], "root");
        assert_eq!(first[1]["name"], "Living room");
        assert_eq!(first[1]["unit"], "1");
        assert_eq!((&first[1]["min"], &first[1]["max"]), (&5.into(), &30.into()));
        assert_eq!(first[1]["week"], 0);
        assert_eq!(first[2]["name"], "Attic");
        assert_eq!(first[2]["unit"], Value::Null);
        assert_eq!(first[2]["stale"], true);
        assert!(pass(&mut w, &c, &ports, 2_000).is_empty(), "nothing changed");
    }

    #[test]
    fn a_zone_whose_week_changed_says_so() {
        let mut c = named("Living room");
        let ports = vec![Port::Off];
        let mut w = Watcher::NEW;
        pass(&mut w, &c, &ports, 1_000);
        let mut grid = heatbus_control::schedule::Grid::EMPTY;
        grid.0[0] = 100;
        assert!(c.set_week(3, &grid));
        let next = pass(&mut w, &c, &ports, 2_000);
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!((&next[0]["zone"], &next[0]["week"]), (&3.into(), &1.into()));
    }

    #[test]
    fn a_device_held_is_sent_with_its_readings_and_its_end_when_it_goes() {
        let mut b = bench();
        let c = named("Living room");
        b.run_until(3_000);
        let mut ports = vec![Port::RoomUnit(b.poller)];
        let mut w = Watcher::NEW;
        let first = pass(&mut w, &c, &ports, 3_000);
        let unit = first.iter().find(|m| m["path"] == "1").expect("the unit is sent");
        assert_eq!((&unit["type"], &unit["kind"]), (&"device".into(), &"room_unit".into()));
        assert_eq!(unit["stale"], false);
        assert!(unit.get("temperature").is_some() && unit.get("uptime").is_none());
        ports[0] = Port::Off;
        let next = pass(&mut w, &c, &ports, 4_000);
        assert!(next.iter().any(|m| m["path"] == "1" && m["gone"] == true), "{next:?}");
        assert!(pass(&mut w, &c, &ports, 5_000).iter().all(|m| m["path"] != "1"));
    }

    #[test]
    fn a_zone_out_of_use_is_sent_gone_once() {
        let mut c = named("Living room");
        let ports = vec![Port::Off];
        let mut w = Watcher::NEW;
        pass(&mut w, &c, &ports, 1_000);
        c.restore(|config| config.zones[3].name = Text::EMPTY);
        let next = pass(&mut w, &c, &ports, 2_000);
        assert_eq!(next, [serde_json::json!({ "type": "zone", "zone": 3, "gone": true })]);
        assert!(pass(&mut w, &c, &ports, 3_000).is_empty());
    }

    /// The longest name: every byte a quote, which JSON writes as two
    /// (a name holds no control character). A hold and a next change each write up to 60 bytes
    /// more than the `null`s here (`{"until":"…Z","then":-3276.8}`), and
    /// every reading at its longest, `-3276.8` for `null`, three more; `week`
    /// at its longest, `65535` for `0`, four more; and a
    /// device with every error flag raised, each name quoted with a comma
    /// (review, 20.12.2026: a message that does not fit is never sent).
    #[test]
    fn the_longest_zone_and_device_fit() {
        let c = named(&"\"".repeat(crate::name::NAME_BYTES));
        let mut b = bench();
        b.run_until(3_000);
        let ports = vec![Port::RoomUnit(b.poller)];
        let mut w = Watcher::NEW;
        let mut out = [0; MAX_MESSAGE];
        let mut longest = (0, 0);
        loop {
            match w.step(&c, &ports, 3_000, &mut out) {
                Step::Send(text) if text.starts_with(br#"{"type":"zone""#) => longest.0 = longest.0.max(text.len()),
                Step::Send(text) => longest.1 = longest.1.max(text.len()),
                Step::Quiet => {}
                Step::Done => break,
            }
        }
        assert!(longest.0 + 2 * 60 + 2 * 3 + 4 <= MAX_MESSAGE, "a zone of {} bytes", longest.0);
        let flags: usize = heatbus_registers::bits::error_flags::DEF.bits.iter().map(|b| b.name.len() + 3).sum();
        assert!(longest.1 + 12 * 3 + flags <= MAX_MESSAGE, "a device of {} bytes, {flags} of flags", longest.1);
    }
}
