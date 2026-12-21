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
//!   second: the page counts from when a message came. A device that is
//!   stale says `since` when, the time its copy was last read (`null` while
//!   it answers, or the root's clock is not set), once, so the page can
//!   say for how long: a child coordinator's own block, read every sweep,
//!   so up to 10 s before it went silent. A coordinator's, and the root's, carries `channels`,
//!   what its board's actuator channels do (§6.2, [`Summary`]; a child's
//!   as the root's mirror of its own block holds it): `zones`, an entry a
//!   channel, the zone whose loops it opens and closes as the root's
//!   configuration has it, `null` for none; then masks, bit c for
//!   channel c: `nc`, those whose actuators are normally closed, `open`,
//!   `kept` (held open by the minimum open pipe length alone), `fed` and
//!   `waiting` (to be fed, waiting for its turn).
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

use crate::config::{CHANNELS, ZONES};
use crate::coordinator::Coordinator;
use crate::coordinator::tree::{self, Held};
use crate::mqtt::json::Json;
use crate::mqtt::publish::{self, View};
use crate::outputs::Summary;
use crate::poll::Port;
use heatbus_protocol::path::Path;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::ActuatorType;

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
        channels(&mut j, v, Path::HERE, v.c.board().channels, v.c.outputs().summary());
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
        // When its copy was last read: the same at every pass while it is silent.
        let since = device.age_ms.filter(|_| device.stale).and_then(|age| v.utc_ms()?.checked_sub(age));
        j.key("since").time_or_null(since);
        publish::device_fields(&mut j, device, node);
        if device.coordinator {
            let word = |addr: u16| node.and_then(|n| n.word(addr)).unwrap_or(0);
            let mut words = [0; Summary::WORDS];
            for (addr, w) in (Summary::FIRST..).zip(&mut words) {
                *w = word(addr);
            }
            let summary = Summary::from_words(words);
            channels(&mut j, v, device.path, usize::from(word(co::CHANNELS_COUNT.addr)), summary);
        } else {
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

/// What the `count` actuator channels of the coordinator at `board` do, as
/// the member `channels` of an object open in `j`: each one's zone and
/// type from this coordinator's configuration, the rest from `summary`.
fn channels(j: &mut Json<'_>, v: &View<'_>, board: Path, count: usize, summary: Summary) {
    let config = v.c.config();
    let on_board = |z: &&crate::config::Zone| z.actuators.board == board;
    let (held, other) = config
        .zones
        .iter()
        .filter(on_board)
        .fold((0, 0), |(c, o), z| (c | z.actuators.channels, o | z.actuators.other));
    // The house's type, or the other where the channel's zone says so.
    let nc = match config.house.actuator_type() {
        ActuatorType::NormallyOpen => held & other,
        ActuatorType::NormallyClosed => held & !other,
    };
    j.key("channels").open().key("zones").open_array();
    for bit in (0..count.min(CHANNELS)).map(|ch| 1u32 << ch) {
        match config.zones.iter().position(|z| on_board(&z) && z.actuators.channels & bit != 0) {
            Some(k) => j.int(i64::try_from(k).unwrap_or(i64::MAX)),
            None => j.null(),
        };
    }
    j.close_array();
    j.key("nc").int(nc.into()).key("open").int(summary.open.into()).key("kept").int(summary.kept_open.into());
    j.key("fed").int(summary.fed.into()).key("waiting").int(summary.waiting.into()).close();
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
    fn a_silent_device_says_once_when_it_last_answered() {
        let mut b = bench();
        let mut c = named("Living room");
        c.clock_mut().set(0, 1_000);
        b.run_until(3_000);
        let mut w = Watcher::NEW;
        let mut ports = vec![Port::RoomUnit(b.poller)];
        let first = pass(&mut w, &c, &ports, 3_000);
        let unit = first.iter().find(|m| m["path"] == "1").unwrap();
        assert_eq!((&unit["stale"], &unit["since"]), (&false.into(), &Value::Null), "it answers");
        let Some(Port::RoomUnit(poller)) = ports.pop() else { unreachable!() };
        b.poller = poller;
        b.line = crate::poll::tests::Line::Drop;
        b.run_until(9_000);
        assert!(b.poller.is_stale());
        let ports = vec![Port::RoomUnit(b.poller)];
        let next = pass(&mut w, &c, &ports, 9_000);
        let unit = next.iter().find(|m| m["path"] == "1").expect("sent again, stale");
        assert_eq!(unit["stale"], true);
        // The root's clock was 1000 s past 2000 at 0 ms, and the unit last
        // answered within its third second.
        let since = unit["since"].as_str().expect("the time it last answered");
        assert!(since.starts_with("2000-01-01T00:16:4") && since.ends_with('Z'), "{since}");
        assert!(pass(&mut w, &c, &ports, 10_000).iter().all(|m| m["path"] != "1"), "the same a second later");
    }

    #[test]
    fn a_coordinators_message_says_what_its_channels_do() {
        use crate::config::Actuators;
        let (mut child, mut k2, mut k2_ports) = crate::poll::child::tests::online();
        // On the child's board: zone 5, regulated nowhere, on its channel 2.
        let below = Actuators { board: Path::from_hops(&[1]).unwrap(), channels: 0b100, other: 0 };
        k2.restore(|config| config.zones[5].set_actuators(Actuators { board: Path::HERE, ..below }));
        k2.advance(2_500, &mut k2_ports);
        crate::poll::child::tests::run(&mut child, &mut k2, &k2_ports, (2_500, 5_000), |_| false);
        // On the root's own: zone 7 on channels 0 and 1, the second of the
        // other type than the house's, which is normally open.
        let mut config = Config::DEFAULT;
        config.zones[7].set_actuators(Actuators { board: Path::HERE, channels: 0b11, other: 0b10 });
        config.zones[5].set_actuators(below);
        let mut c = Coordinator::new(&BOARD, config);
        let mut ports = vec![Port::Coordinator(child)];
        c.advance(5_000, &mut ports);
        let mut w = Watcher::NEW;
        let sent = pass(&mut w, &c, &ports, 5_000);
        let root = &sent.iter().find(|m| m["path"] == "root").unwrap()["channels"];
        assert_eq!(root["zones"], serde_json::json!([7, 7, null, null, null, null, null, null]));
        // Zone 7 is regulated nowhere: open, so only its NC channel is fed.
        assert_eq!((&root["nc"], &root["open"], &root["kept"]), (&0b10.into(), &0b11.into(), &0.into()));
        assert_eq!((&root["fed"], &root["waiting"]), (&0b10.into(), &0.into()));
        let child = &sent.iter().find(|m| m["path"] == "1").unwrap()["channels"];
        assert_eq!(child["zones"], serde_json::json!([null, null, 5, null, null, null, null, null]));
        assert_eq!((&child["nc"], &child["open"], &child["fed"]), (&0.into(), &0b100.into(), &0.into()));
        let unit = sent.iter().find(|m| m["path"] == "1-1").unwrap();
        assert!(unit.get("channels").is_none(), "a room unit has none");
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

    /// A coordinator's message at its longest: every channel a board can
    /// have, each in zone 47, and each mask of ten digits; every error flag
    /// raised; then the longest path and the time it went silent for the
    /// root's `"root"` and `null`, or the root's own longest signal and
    /// clock status.
    #[test]
    fn the_longest_coordinator_fits() {
        static WIDE: crate::coordinator::Board = crate::coordinator::Board { channels: CHANNELS, ..BOARD };
        let mut config = Config::DEFAULT;
        config.zones[ZONES - 1].set_actuators(crate::config::Actuators {
            board: Path::HERE,
            channels: u32::MAX,
            other: u32::MAX,
        });
        let c = Coordinator::new(&WIDE, config);
        let mut out = [0; MAX_MESSAGE];
        let mut w = Watcher::NEW;
        let Step::Send(root) = w.step(&c, &[], 0, &mut out) else { panic!("the root's is sent first") };
        let sent: Value = serde_json::from_slice(root).unwrap();
        assert_eq!(sent["channels"]["zones"].as_array().unwrap().len(), CHANNELS);
        assert_eq!(sent["channels"]["nc"], u32::MAX);
        // `open`, `kept`, `fed` and `waiting` are each a digit here.
        let masks = 4 * 9;
        let flags: usize = heatbus_registers::bits::error_flags::DEF.bits.iter().map(|b| b.name.len() + 3).sum();
        let path = "15-15-15-15-15-15-15-15".len() - "root".len();
        let since = r#","since":"2000-01-01T00:00:00Z""#.len();
        let count = r#","error_count":65535"#.len();
        let own = r#""wifi_rssi":-128,"clock":"#.len() + 24;
        let longest = root.len() + masks + flags + (path + since + count).max(own);
        assert!(longest <= MAX_MESSAGE, "a coordinator of {longest} bytes: {} here, {flags} of flags", root.len());
    }
}
