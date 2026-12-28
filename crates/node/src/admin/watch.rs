//! What the live feed shows of the tree (§4.9; a proposal, 20.12.2026,
//! `docs/notes/admin-page.md`): a message for the root, one for each zone
//! in use and one for each device the root holds, each sent when the feed
//! opens and again whenever what it says changes, at most once a pass.
//!
//! - `device`: its `path` (`"root"`, `"1"`, `"3-1"`), whether it is
//!   `stale`, its `kind` (`room_unit`, `coordinator`), a coordinator's
//!   `name` (`crate::names`), empty for none, as the root keeps it for
//!   that place in the tree, and its diagnostics
//!   as MQTT gives them (§13.8: `fw_version`, `errors`, `error_count`, a room unit's `temp_mcu` and
//!   `v_supply`, and its readings: `temperature`, `humidity`, `co2`, `voc`,
//!   `nox`, `pressure`, `lux`, `sensors_ok`). The root's are its own
//!   (`wifi_rssi`, `clock`). Not its uptime or age, which change each
//!   second: the page counts from when a message came. Instead `started`,
//!   when it last started (`crate::poll::started`; `null` while that or
//!   the root's clock is not known), `last_error`, an `ErrorCode`'s name
//!   (`null` for none since its start), and `last_error_at`, when that was
//!   (`null` also where it is more than 18 h ago, as its age then counts no
//!   further). `crash`, its last crash (`crate::crash`), `null` for none
//!   known: its `kind` (a `CrashKind`'s name), the `version` that crashed,
//!   for how many seconds it had `ran`, the `starts` since, and its `place`
//!   and `line`. `failed_polls`, how many polls of it failed on the
//!   coordinator whose port it is on, since that one started; 255 is that
//!   or more, `null` unknown, as for the root, and while the device is
//!   silent, when it would rise with every poll. `restarts`, how often the
//!   root saw it start anew since the root's own start, wrapping at 65536
//!   (`null` for the root itself): known without the root's clock, and also
//!   where `started` moves too little to tell. A room unit's `fitted` and
//!   `healthy`, which sensors it has and which of them work (the low and
//!   the high byte of its `sensor_flags`), and its calibration offsets,
//!   `cal_temp` in K, `cal_rh` in %, `cal_co2` in ppm and `cal_pressure` in
//!   Pa, each added to what its sensor reads. A device that is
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
//!   `waiting` (to be fed, waiting for its turn); `next`, when the
//!   next of those waiting is fed, those tested by hand first, then the
//!   lowest, one more every 30 s after it (`null` with none, or while the
//!   root's clock is not set); and `test`, what is opened or closed by hand
//!   ([`crate::outputs`]), `null` for nothing: its `channel`, or the `zone`
//!   all of whose loops there it is, the other `null`, whether it is `open`,
//!   and `until` when (`null` while the root's clock is not set).
//! - `zone`: its number `zone`, its room unit's path `unit` (`null` for
//!   none), its limits `min` and `max` in °C, which a setpoint is kept
//!   within, its condensation guard (§10.5): `guard`, whether it runs,
//!   `guard_margin` in K and `guard_max` in °C, what a change at the wall
//!   does (§8.7): `wall_hold`, after how many seconds it goes back, 0 where
//!   it stays, and the wall's range, `wall_min` and `wall_max` in °C, `null`
//!   where it is the zone's own limit, where
//!   its loops are (§10.2): the coordinator `board` (`"root"`, `"2"`), its
//!   `channels`, 0 for none, and those of them `channels_nc` and
//!   `channels_no` that are normally closed or open whatever the house's
//!   are, masks, bit c for channel c; `lengths`, how long the loop on each
//!   is in m, the lowest channel's first, `null` for one unknown; `week`, a
//!   number that moves whenever its week changes (its `schedule_version`:
//!   the page then reads the week again, `super::feed`); `flat`, whether
//!   that week changes nothing, Normal applying all through, so that what
//!   the room heats to and its normal temperature are one (§8.7); and its
//!   state as MQTT publishes it (§13.4).
//!   A zone is in use while it has a room unit or a name.
//! - `rollout`, one a coordinator, the root's `path` `"root"`: what the
//!   rollout of the release it carries does on each of its ports (§12.7;
//!   a child's as the root's mirror of its own block holds it,
//!   [`Summary`](rollout::Summary), up to a sweep old). `version`, the
//!   image's (`null` for none); `paused`, whether it is held; `ports`, an
//!   entry a port, port 1's first: `null` where the port has no device the
//!   release is for, else `[state, progress, failed, error]`: a
//!   `RolloutState`'s name, how much of the image the device has in %
//!   (`null` but while it is sent or held), whether the device failed the
//!   image, and an `UpdateError`'s name: why it did, or `cut_off` or `on_trial` where the
//!   transfer broke off and is to be tried again; `null` for none.
//! - `board`, one a coordinator, the root's `path` `"root"`: its board's
//!   own settings (`crate::board`; a child's as the root's mirror of its own
//!   block holds them): `ports`, each port's mode by its name (`PortMode`),
//!   port 1's first; `takes`, by each mode's name but `unconfigured`, which
//!   every port takes, the ports that can take it, a mask, bit p − 1 for
//!   port p; `uplink`, the port that answers its parent, `null` for none,
//!   or for the root; and `min_open`, the least length of loops its
//!   manifold keeps open (§10.6) in m, 0 for none, `null` for a coordinator
//!   whose build does not tell, and takes no setting.
//! - `update`, the root's own (`crate::update::Standing`): `state`,
//!   `error`, the image's `version` (`null` for none), how many bytes
//!   of its `size` are `received`, and `trial`, for how many seconds it
//!   has tried the image it runs (`null` when it does not).
//! - `layout`, how the page lays the rooms out ([`feed::layout`],
//!   `crate::layout`), whole; sent also where there are no groups.
//! - `house`, what every room unit's glass shows, the actuators' type and
//!   the house's time zone ([`feed::house`]).
//! - `network`, the root's Wi-Fi and NTP server ([`feed::network`]).
//! - `mqtt`, its MQTT broker and how the link to it stands
//!   ([`feed::mqtt`]).
//! - `certificate`, what the page is served under ([`feed::certificate`]).
//! - `away`, Away in every room (§8.7, [`feed::away`]).
//! - `weeks`, the weeks that rooms share and which room follows which
//!   (§8.7, [`feed::weeks`]).
//! - A device no longer held, or a zone no longer in use: its `path` or
//!   `zone` with `"gone": true`. A coordinator's `rollout` and
//!   `board` go with it.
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

use crate::board::Shown;
use crate::config::{CHANNELS, PORTS, Ports, ZONES};
use crate::coordinator::Coordinator;
use crate::coordinator::tree::{self, Held};
use crate::crash::{self, Crash};
use crate::mqtt::json::Json;
use crate::mqtt::publish::{self, View};
use crate::outputs::{Summary, Tested, ValveTest};
use crate::poll::Port;
use crate::update::Standing;
use crate::update::rollout;

use super::feed;
use heatbus_protocol::path::Path;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{ActuatorType, ErrorCode, PortMode, UpdateError, UpdateState};
use heatbus_registers::{na, room_unit as ru};

/// How many devices the watcher follows: the root's inventory holds 63.
pub const DEVICES: usize = 64;

/// The steps of a pass: the root, its rollout, its own update, the
/// rooms' layout, the house's settings, its network, its board, its MQTT broker, its certificate, Away and the weeks rooms share, the zones,
/// the devices held, the rollouts of the coordinators among them, their
/// boards, then the devices no longer held.
const STEPS: usize = OWN + ZONES + 4 * DEVICES;
/// The root's own steps, the first.
const OWN: usize = 11;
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
    /// The root's rollout, its own update, the rooms' layout, the house's
    /// settings, its network, its board, its MQTT broker, its
    /// certificate, Away, and the weeks rooms share.
    own: [u32; OWN - 1],
    zones: [u32; ZONES],
    /// The devices sent, by path; a free slot's hash is [`UNSENT`].
    devices: [(Path, u32); DEVICES],
    /// The rollout of the coordinator in the same slot of `devices`.
    rollouts: [u32; DEVICES],
    /// Its board, likewise.
    boards: [u32; DEVICES],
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
    pub const NEW: Watcher = Watcher {
        root: UNSENT,
        own: [UNSENT; OWN - 1],
        zones: [UNSENT; ZONES],
        devices: [(Path::HERE, UNSENT); DEVICES],
        rollouts: [UNSENT; DEVICES],
        boards: [UNSENT; DEVICES],
        step: 0,
    };

    /// The next step of the pass over `c` and its `ports` at `now_ms`,
    /// `update` where its own update stands, a message written into `out`
    /// (at least [`super::feed::MAX_MESSAGE`]).
    pub fn step<'b>(
        &mut self,
        c: &Coordinator,
        ports: &[Port],
        update: &Standing,
        now_ms: u64,
        out: &'b mut [u8],
    ) -> Step<'b> {
        let v = View { c, ports, now_ms };
        let step = usize::from(self.step);
        if step >= STEPS {
            self.step = 0;
            return Step::Done;
        }
        self.step += 1;
        let len = if step == 0 {
            self.root(&v, out)
        } else if step == 1 {
            self.root_rollout(&v, out)
        } else if step == 2 {
            self.update(update, now_ms, out)
        } else if step == 3 {
            feed::layout(out, &c.config().layout).and_then(|text| changed(&mut self.own[2], text))
        } else if step == 4 {
            feed::house(out, &c.config().house).and_then(|text| changed(&mut self.own[3], text))
        } else if step == 5 {
            feed::network(out, &c.config().network, c.network_status(), c.wifi_trial(), c.wifi_nearby())
                .and_then(|text| changed(&mut self.own[4], text))
        } else if step == 6 {
            self.root_board(&v, out)
        } else if step == 7 {
            feed::mqtt(out, &c.config().network, c.network_status()).and_then(|text| changed(&mut self.own[6], text))
        } else if step == 8 {
            feed::certificate(out, c.network_status()).and_then(|text| changed(&mut self.own[7], text))
        } else if step == 9 {
            feed::away(out, &v).and_then(|text| changed(&mut self.own[8], text))
        } else if step == 10 {
            feed::weeks(out, c).and_then(|text| changed(&mut self.own[9], text))
        } else if let Some(k) = step.checked_sub(OWN).filter(|&k| k < ZONES) {
            self.zone(&v, k, out)
        } else if let Some(i) = step.checked_sub(OWN + ZONES).filter(|&i| i < DEVICES) {
            v.held().nth(i).and_then(|device| self.device(&v, &device, out))
        } else if let Some(i) = step.checked_sub(OWN + ZONES + DEVICES).filter(|&i| i < DEVICES) {
            v.held().filter(|device| device.coordinator).nth(i).and_then(|device| self.rollout(&v, &device, out))
        } else if let Some(i) = step.checked_sub(OWN + ZONES + 2 * DEVICES).filter(|&i| i < DEVICES) {
            v.held().filter(|device| device.coordinator).nth(i).and_then(|device| self.board(&v, &device, out))
        } else {
            self.gone(&v, step - OWN - ZONES - 3 * DEVICES, out)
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
        j.key("kind").string("coordinator").key("name").string(v.c.config().names.own.as_str());
        publish::root_fields(&mut j, v)?;
        let [_, _, code, age] = v.c.errors().words();
        history(&mut j, v, Some(0), Some(v.c.uptime_s()), [Some(code), Some(age)]);
        last_crash(&mut j, v.c.crash().copied());
        let outputs = v.c.outputs();
        let next = outputs.next_on_s().and_then(|at| (v.utc_ms()? + u64::from(at) * 1000).checked_sub(v.now_ms));
        channels(&mut j, v, Path::HERE, v.c.board().channels, outputs.summary(), next, outputs.test());
        j.close();
        changed(&mut self.root, j.finish()?)
    }

    /// The root's rollout, where it changed.
    fn root_rollout(&mut self, v: &View<'_>, out: &mut [u8]) -> Option<usize> {
        let (c, shown) = (v.c, v.c.rollout());
        let told = Rollout {
            version: shown.version,
            paused: c.rollout_paused(),
            ports: c.board().ports.len(),
            summary: c.rollouts(),
        };
        changed(&mut self.own[0], told.write(Path::HERE, out)?)
    }

    /// The root's own update at `now_ms` since its boot, where it changed.
    fn update(&mut self, update: &Standing, now_ms: u64, out: &mut [u8]) -> Option<usize> {
        let mut j = Json::new(out);
        j.open().key("type").string("update").key("state").string(update.state.name());
        j.key("error").string(update.error.name()).key("version");
        version(&mut j, update.version);
        j.key("received").int(update.received.into()).key("size").int(update.size.into());
        // A trial began with the boot into the image.
        let trial = (update.state == UpdateState::Trial).then(|| i64::try_from(now_ms / 1000).unwrap_or(i64::MAX));
        j.key("trial").fixed_or_null(trial, 0).close();
        changed(&mut self.own[1], j.finish()?)
    }

    /// The rollout of the coordinator `device`, as the root's mirror of
    /// its own block holds it, where it changed.
    fn rollout(&mut self, v: &View<'_>, device: &Held, out: &mut [u8]) -> Option<usize> {
        let node = tree::at(v.ports, device.path)?;
        let word = |addr: u16| node.word(addr).unwrap_or(0);
        let told = Rollout {
            version: word(co::ROLLOUTS_VERSION.addr),
            paused: word(co::HOT_ROLLOUT_PAUSE.addr) != 0,
            ports: usize::from(word(co::PORT_COUNT.addr)),
            summary: rollout::Summary::read(word),
        };
        let text = told.write(device.path, out)?;
        let slot = self.slot(device.path)?;
        changed(&mut self.rollouts[slot], text)
    }

    /// The place of the device at `path`, which the pass has sent before.
    fn slot(&self, path: Path) -> Option<usize> {
        self.devices.iter().position(|&(p, h)| h != UNSENT && p == path)
    }

    /// The root's own board, where it changed.
    fn root_board(&mut self, v: &View<'_>, out: &mut [u8]) -> Option<usize> {
        let modes = v.c.config().ports.modes.map(Some);
        let ports = modes.get(..v.c.board().ports.len())?;
        changed(&mut self.own[5], board(out, Path::HERE, ports, &v.c.board_shown(), 0)?)
    }

    /// The board of the coordinator `device`, as the root's mirror of its
    /// own block holds it, where it changed.
    fn board(&mut self, v: &View<'_>, device: &Held, out: &mut [u8]) -> Option<usize> {
        let node = tree::at(v.ports, device.path)?;
        let word = |addr: u16| node.word(addr).unwrap_or(0);
        let modes = Ports::SETTINGS.map(|reg| PortMode::from_raw(word(reg.addr)));
        let ports = modes.get(..usize::from(word(co::PORT_COUNT.addr)).min(PORTS))?;
        let mut words = [0; Shown::WORDS];
        for (addr, w) in (Shown::FIRST..).zip(&mut words) {
            *w = word(addr);
        }
        let text = board(out, device.path, ports, &Shown::from_words(words), word(co::UPLINK_PORT.addr))?;
        let slot = self.slot(device.path)?;
        changed(&mut self.boards[slot], text)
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
        j.key("guard").bool(zone.condensation_guard);
        j.key("guard_margin").fixed(zone.condensation_margin.0.into(), 1);
        j.key("guard_max").fixed(zone.condensation_max.0.into(), 1);
        j.key("wall_hold").int(zone.policy.override_duration_s.into());
        for (key, end) in [("wall_min", zone.policy.wall_min), ("wall_max", zone.policy.wall_max)] {
            j.key(key);
            match end {
                Some(v) => j.fixed(v.0.into(), 1),
                None => j.null(),
            };
        }
        j.key("control").string(zone.control.name()).key("share").int(zone.duty_pct.into());
        feed::actuators(&mut j, &zone.actuators)?;
        j.key("week").int(v.c.levels_version(k).into()).key("flat").bool(zone.flat());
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
        let word = |addr: u16| node.and_then(|n| n.word(addr));
        let uptime = word(co::UPTIME.addr).zip(word(co::UPTIME.addr + 1));
        let uptime = uptime.map(|(high, low)| u32::from(high) << 16 | u32::from(low));
        let error = [word(co::LAST_ERROR_CODE.addr), word(co::LAST_ERROR_AGE.addr)];
        history(&mut j, v, node.and_then(tree::Node::started_s), uptime, error);
        let layout = if device.coordinator { &crash::Layout::COORDINATOR } else { &crash::Layout::ROOM_UNIT };
        last_crash(&mut j, Crash::read(layout, word));
        // Not of a silent device, whose count rises with every poll: its
        // message would go out each second, and it is said to be silent.
        let failed = tree::failed_polls(v.ports, device.path).filter(|_| !device.stale);
        j.key("failed_polls").fixed_or_null(failed.map(i64::from), 0);
        j.key("restarts").fixed_or_null(tree::restarts(v.ports, device.path).map(i64::from), 0);
        if device.coordinator {
            // Its place's, which the root keeps: told before the board has it.
            j.key("name").string(v.c.config().names.of(device.path).as_str());
            let word = |addr: u16| node.and_then(|n| n.word(addr)).unwrap_or(0);
            let mut words = [0; Summary::WORDS];
            for (addr, w) in (Summary::FIRST..).zip(&mut words) {
                *w = word(addr);
            }
            let summary = Summary::from_words(words);
            // From when the copy was read: the same until it is read again.
            let left = Some(word(co::CHANNELS_NEXT_ON.addr)).filter(|&s| s > 0 && !device.stale);
            let next = left.and_then(|s| (v.utc_ms()? + u64::from(s) * 1000).checked_sub(node?.age_ms(v.now_ms)?));
            let test = ValveTest::from_words([word(co::VALVE_TEST.addr), word(co::VALVE_TEST_UNTIL.addr)]).flatten();
            let count = usize::from(word(co::CHANNELS_COUNT.addr));
            channels(&mut j, v, device.path, count, summary, next, test);
        } else {
            publish::measurement_fields(&mut j, node);
            let [fitted, healthy] = word(ru::SENSOR_FLAGS.addr).unwrap_or(0).to_le_bytes();
            j.key("fitted").int(fitted.into()).key("healthy").int(healthy.into());
            for (key, reg) in feed::UNIT_SETTINGS {
                j.key(key).register(reg, [word(reg.addr), None]);
            }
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
        (self.devices[i].1, self.rollouts[i], self.boards[i]) = (UNSENT, UNSENT, UNSENT);
        let mut j = Json::new(out);
        j.open().key("type").string("device").key("path").string(publish::path_text(path).as_str()?);
        j.key("gone").bool(true).close();
        Some(j.finish()?.len())
    }
}

/// When a device started and what its last error was, as the members
/// `started`, `last_error` and `last_error_at` of an object open in `j`:
/// from its start `started_s` on the root's clock, its `uptime_s`, and its
/// `last_error_code` and `last_error_age`, both as the same read showed
/// them, so that the error's time does not move with the copy's age.
fn history(j: &mut Json<'_>, v: &View<'_>, started_s: Option<i32>, uptime_s: Option<u32>, error: [Option<u16>; 2]) {
    // The time `seconds` after the device's start: the root's clock at its
    // own start, then what the device began after it, or before.
    let at = |seconds: i64| {
        let boot = i64::try_from(v.utc_ms()?.checked_sub(v.now_ms)?).ok()?;
        u64::try_from(boot + (i64::from(started_s?) + seconds) * 1_000).ok()
    };
    j.key("started").time_or_null(at(0));
    let code = error[0].and_then(ErrorCode::from_raw).filter(|&code| code != ErrorCode::None);
    j.key("last_error");
    match code {
        Some(code) => j.string(code.name()),
        None => j.null(),
    };
    // An age at its limit is that or more: when is not known.
    let age = error[1].filter(|&age| age < na::U16 - 1);
    let when = code.and_then(|_| uptime_s.zip(age)).and_then(|(uptime, age)| at(i64::from(uptime) - i64::from(age)));
    j.key("last_error_at").time_or_null(when);
}

/// A device's last crash, as the member `crash` of an object open in `j`:
/// `null` for none known, else its `kind` (the `CrashKind`'s name), the
/// `version` that crashed, for how many seconds it had `ran`, how many
/// `starts` followed since, and its `place` and `line`
/// ([`crate::crash`]): a panic's file is named by `GET /place/` and the
/// `place` in hex.
fn last_crash(j: &mut Json<'_>, crash: Option<Crash>) {
    j.key("crash");
    let Some(crash) = crash else {
        j.null();
        return;
    };
    j.open().key("kind").string(crash.kind.name()).key("version");
    version(j, crash.fw_version);
    j.key("ran").int(crash.ran_s.into()).key("starts").int(crash.starts.into());
    j.key("place").int(crash.place.into()).key("line").int(crash.line.into()).close();
}

const _: () = assert!(
    co::LAST_ERROR_CODE.addr == ru::LAST_ERROR_CODE.addr
        && co::LAST_ERROR_AGE.addr == ru::LAST_ERROR_AGE.addr
        && co::UPTIME.addr == ru::UPTIME.addr,
    "every device tells its uptime and its last error at the same places"
);

/// What the `count` actuator channels of the coordinator at `board` do, as
/// the member `channels` of an object open in `j`: each one's zone and
/// type from this coordinator's configuration, the rest from `summary`, and
/// when the `next` is switched on; and what is tested by hand, with when that
/// ends.
fn channels(
    j: &mut Json<'_>,
    v: &View<'_>,
    board: Path,
    count: usize,
    summary: Summary,
    next: Option<u64>,
    test: Option<ValveTest>,
) {
    let config = v.c.config();
    let on_board = |z: &&crate::config::Zone| z.actuators.board == board;
    let (closed, opened) =
        config.zones.iter().filter(on_board).fold((0, 0), |(nc, no), z| (nc | z.actuators.nc, no | z.actuators.no));
    let all = (0..count.min(CHANNELS)).fold(0, |all, ch| all | 1u32 << ch);
    // The channel's own type, or the house's: a channel in no zone too, which
    // can be tested by hand.
    let nc = match config.house.actuator_type() {
        ActuatorType::NormallyOpen => closed,
        ActuatorType::NormallyClosed => all & !opened,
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
    j.key("fed").int(summary.fed.into()).key("waiting").int(summary.waiting.into());
    j.key("next").time_or_null(next).key("test");
    match test {
        Some(test) => {
            let number = |k: usize| i64::try_from(k).ok();
            let (channel, zone) = match test.tested() {
                Tested::Channel(ch) => (number(ch), None),
                Tested::Zone(k) => (None, number(k)),
            };
            j.open().key("channel").fixed_or_null(channel, 0).key("zone").fixed_or_null(zone, 0);
            let until = v.utc_ms().and_then(|now| test.ends_ms(now));
            j.key("open").bool(test.is_open()).key("until").time_or_null(until).close()
        }
        None => j.null(),
    };
    j.close();
}

/// The `board` message of the coordinator at `path`, written into `out`: its
/// `ports`' modes (`None` for one this build does not know), what it shows
/// of its board's settings, and the port `uplink` that answers its parent,
/// 0 for none.
fn board<'a>(
    out: &'a mut [u8],
    path: Path,
    ports: &[Option<PortMode>],
    shown: &Shown,
    uplink: u16,
) -> Option<&'a [u8]> {
    let mut j = Json::new(out);
    j.open().key("type").string("board").key("path").string(publish::path_text(path).as_str()?);
    j.key("ports").open_array();
    for mode in ports {
        match mode {
            Some(mode) => j.string(mode.name()),
            None => j.null(),
        };
    }
    j.close_array().key("takes").open();
    for mode in Shown::MODES {
        j.key(mode.name()).int(shown.ports_of(mode).into());
    }
    j.close().key("uplink").fixed_or_null((uplink != 0).then_some(uplink.into()), 0);
    j.key("min_open").fixed_or_null(shown.is_known().then_some(shown.min_open_dm.into()), 1).close();
    j.finish()
}

/// A coordinator's rollout, as its `rollout` message tells it.
struct Rollout {
    /// The image's `fw_version`, 0 for none.
    version: u16,
    /// Whether it is held (`rollout_pause`).
    paused: bool,
    /// How many ports the coordinator has.
    ports: usize,
    /// What it does on each.
    summary: rollout::Summary,
}

impl Rollout {
    /// The message of the coordinator at `path`, written into `out`.
    fn write<'a>(&self, path: Path, out: &'a mut [u8]) -> Option<&'a [u8]> {
        let mut j = Json::new(out);
        j.open().key("type").string("rollout").key("path").string(publish::path_text(path).as_str()?);
        j.key("version");
        version(&mut j, self.version);
        j.key("paused").bool(self.paused).key("ports").open_array();
        for port in self.summary.0.iter().take(self.ports) {
            if port.state == rollout::OnPort::NONE.state && !port.failed {
                j.null();
            } else {
                j.open_array().string(port.state.name());
                j.fixed_or_null(port.progress_pct.map(i64::from), 0).bool(port.failed);
                match port.error {
                    UpdateError::None => j.null(),
                    error => j.string(error.name()),
                };
                j.close_array();
            }
        }
        j.close_array().close();
        j.finish()
    }
}

/// The `fw_version` `v` as a JSON value: `"1.2"`, `null` for none.
fn version(j: &mut Json<'_>, v: u16) {
    match publish::version_text(v).as_str().filter(|_| v != 0) {
        Some(text) => j.string(text),
        None => j.null(),
    };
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
    use crate::changed::By;
    use crate::config::Config;
    use crate::coordinator::tests::BOARD;
    use crate::poll::tests::bench;
    use crate::text::Text;
    use heatbus_protocol::units::DeciCelsius;
    use heatbus_registers::enums::{PortMode, RolloutState};
    use serde_json::Value;

    /// Every message of one pass.
    fn pass(w: &mut Watcher, c: &Coordinator, ports: &[Port], now: u64) -> Vec<Value> {
        let mut out = [0; MAX_MESSAGE];
        let mut sent = vec![];
        loop {
            match w.step(c, ports, &Standing::IDLE, now, &mut out) {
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
        let ports = vec![Port::of::<1>(PortMode::RoomUnit), Port::Off];
        let mut w = Watcher::NEW;
        let first = pass(&mut w, &c, &ports, 1_000);
        let types: Vec<_> = first.iter().map(|m| (m["type"].as_str().unwrap(), m["zone"].as_i64())).collect();
        let all = [
            ("device", None),
            ("rollout", None),
            ("update", None),
            ("layout", None),
            ("house", None),
            ("network", None),
            ("board", None),
            ("mqtt", None),
            ("certificate", None),
            ("away", None),
            ("weeks", None),
            ("zone", Some(0)),
            ("zone", Some(3)),
        ];
        assert_eq!(types, all);
        assert_eq!(first[0]["path"], "root");
        let first = &first[10..];
        assert_eq!(first[1]["name"], "Living room");
        assert_eq!(first[1]["unit"], "1");
        assert_eq!((&first[1]["min"], &first[1]["max"]), (&5.into(), &30.into()));
        assert_eq!((&first[1]["week"], &first[1]["flat"], first[1].get("mode")), (&0.into(), &true.into(), None));
        let loops = ["board", "channels", "channels_nc", "channels_no", "lengths"].map(|key| first[1][key].clone());
        assert_eq!(serde_json::json!(loops), serde_json::json!(["root", 0, 0, 0, []]));
        let guard = ["guard", "guard_margin", "guard_max"].map(|key| first[1][key].clone());
        assert_eq!(serde_json::json!(guard), serde_json::json!([true, 5, 22]));
        assert_eq!(first[2]["name"], "Attic");
        assert_eq!(first[2]["unit"], Value::Null);
        assert_eq!(first[2]["stale"], true);
        assert!(pass(&mut w, &c, &ports, 2_000).is_empty(), "nothing changed");
    }

    #[test]
    fn the_layout_is_sent_again_when_it_changes() {
        let mut c = named("Living room");
        let ports = vec![Port::Off];
        let mut w = Watcher::NEW;
        pass(&mut w, &c, &ports, 1_000);
        let mut layout = c.config().layout;
        layout.set_group(0, Text::of("Ground floor").unwrap(), &[3, 0]).unwrap();
        c.set_layout(&layout);
        let next = pass(&mut w, &c, &ports, 2_000);
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0]["type"], "layout");
        assert!(pass(&mut w, &c, &ports, 3_000).is_empty());
    }

    #[test]
    fn a_room_that_begins_to_follow_a_week_is_told_with_that_weeks_rooms() {
        let mut c = named("Living room");
        let ports = vec![Port::Off];
        let mut w = Watcher::NEW;
        pass(&mut w, &c, &ports, 1_000);
        assert!(c.follow_week(3, Some(0), &[None; 7], By::Page));
        let next = pass(&mut w, &c, &ports, 2_000);
        let types: Vec<_> = next.iter().map(|m| m["type"].as_str().unwrap()).collect();
        assert_eq!(types, ["weeks", "zone"], "its week changed too");
        assert_eq!((&next[0]["weeks"][0]["rooms"], &next[1]["zone"]), (&serde_json::json!([3]), &3.into()));
        assert!(pass(&mut w, &c, &ports, 3_000).is_empty());
    }

    #[test]
    fn the_houses_settings_are_sent_again_when_they_change() {
        let mut c = named("Living room");
        let ports = vec![Port::Off];
        let mut w = Watcher::NEW;
        pass(&mut w, &c, &ports, 1_000);
        c.set_house([Ok((&co::ACCENT, 1))]).unwrap();
        let next = pass(&mut w, &c, &ports, 2_000);
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!((&next[0]["type"], &next[0]["accent"]), (&"house".into(), &"blue".into()));
        assert!(pass(&mut w, &c, &ports, 3_000).is_empty());
    }

    #[test]
    fn a_zone_whose_week_changed_says_so() {
        let mut c = named("Living room");
        let ports = vec![Port::Off];
        let mut w = Watcher::NEW;
        pass(&mut w, &c, &ports, 1_000);
        let mut week = heatbus_control::levels::Week::NORMAL;
        week.set(0, heatbus_control::levels::Level::new(1).unwrap());
        assert!(c.set_week(3, &[Some(DeciCelsius(150)), None, None, None, None, None, None], &week, By::Page));
        let next = pass(&mut w, &c, &ports, 2_000);
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!((&next[0]["zone"], &next[0]["week"]), (&3.into(), &2.into()), "its week, and what is noted");
        // And where a level's temperature was changed, which leaves `schedule_version`.
        assert!(c.set_normal(3, DeciCelsius(215), By::Mqtt));
        let next = pass(&mut w, &c, &ports, 3_000);
        assert_eq!((c.schedule_version(3), &next[0]["week"]), (1, &3.into()));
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
    fn a_device_says_its_last_crash() {
        use heatbus_registers::enums::CrashKind;
        let mut b = bench();
        let mut c = named("Living room");
        let panic =
            Crash { kind: CrashKind::Panic, fw_version: 0x00F4, ran_s: 20, starts: 1, place: 0x9C3A_12F0, line: 512 };
        b.device.set_crash(Some(panic));
        c.set_crash(Some(Crash {
            kind: CrashKind::Hang,
            fw_version: 0x00F3,
            ran_s: 300,
            starts: 2,
            place: 0,
            line: 0,
        }));
        b.run_until(3_000);
        let ports = vec![Port::RoomUnit(b.poller)];
        let mut w = Watcher::NEW;
        let first = pass(&mut w, &c, &ports, 3_000);
        let unit = first.iter().find(|m| m["path"] == "1").expect("the unit is sent");
        let told = serde_json::json!({
            "kind": "panic", "version": "0.244", "ran": 20, "starts": 1, "place": 0x9C3A_12F0u32, "line": 512
        });
        assert_eq!(unit["crash"], told);
        let root = first.iter().find(|m| m["path"] == "root").expect("the root is sent");
        assert_eq!(
            root["crash"],
            serde_json::json!({"kind": "hang", "version": "0.243", "ran": 300, "starts": 2, "place": 0, "line": 0})
        );
        // None known: `null`.
        let mut b = bench();
        b.run_until(3_000);
        let mut w = Watcher::NEW;
        let ports = vec![Port::RoomUnit(b.poller)];
        let first = pass(&mut w, &named("Living room"), &ports, 3_000);
        assert!(first.iter().all(|m| m["type"] != "device" || m["crash"] == Value::Null), "{first:?}");
    }

    #[test]
    fn a_device_says_when_it_started_its_last_error_its_sensors_and_its_link() {
        let mut b = bench();
        let mut c = named("Living room");
        // The root's clock was 1000 s past 2000 as it started.
        c.clock_mut().set(0, 1_000);
        b.run_until(3_000);
        let mut w = Watcher::NEW;
        let mut ports = vec![Port::RoomUnit(b.poller)];
        let first = pass(&mut w, &c, &ports, 3_000);
        let unit = first.iter().find(|m| m["path"] == "1").unwrap().clone();
        assert_eq!(unit["started"], "2000-01-01T00:16:40Z", "with the root");
        assert_eq!((&unit["last_error"], &unit["last_error_at"]), (&Value::Null, &Value::Null));
        assert_eq!(
            (&unit["failed_polls"], unit["cal_temp"].as_f64(), &unit["cal_co2"]),
            (&0.into(), Some(0.0), &0.into())
        );
        let root = first.iter().find(|m| m["path"] == "root").unwrap();
        assert_eq!((&root["started"], &root["last_error"]), (&"2000-01-01T00:16:40Z".into(), &Value::Null));
        assert!(root.get("failed_polls").is_none() && root.get("fitted").is_none());

        assert_eq!((&unit["restarts"], &root["restarts"]), (&0.into(), &Value::Null));

        // A sensor fails 40 s on, and the unit is given an offset.
        let Some(Port::RoomUnit(poller)) = ports.pop() else { unreachable!() };
        b.poller = poller;
        b.run_until(40_000);
        b.device.set_sensor_flags(0x0103);
        let offset = crate::board::BoardSetting::of(Path::HERE, ru::CAL_TEMP_OFFSET.addr, (-35i16).cast_unsigned());
        assert!(b.poller.set_own(offset.unwrap()));
        b.run_until(75_000);
        let ports = vec![Port::RoomUnit(b.poller)];
        let next = pass(&mut w, &c, &ports, 75_000);
        let unit = next.iter().find(|m| m["path"] == "1").expect("sent again");
        assert_eq!(unit["started"], "2000-01-01T00:16:40Z", "the same start");
        assert_eq!((&unit["fitted"], &unit["healthy"], &unit["sensors_ok"]), (&3.into(), &1.into(), &false.into()));
        assert_eq!(unit["cal_temp"], -0.35);
        assert_eq!(unit["last_error"], "sensor_fault");
        let at = unit["last_error_at"].as_str().expect("when it failed");
        assert!(at.starts_with("2000-01-01T00:17:2"), "{at}");
        // The error's time stays where it was as its age grows.
        let Some(Port::RoomUnit(poller)) = { ports }.pop() else { unreachable!() };
        b.poller = poller;
        b.run_until(140_000);
        let ports = vec![Port::RoomUnit(b.poller)];
        let later = pass(&mut w, &c, &ports, 140_000);
        assert!(later.iter().all(|m| m["path"] != "1" || m["last_error_at"] == at), "{later:?}");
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
        // Its polls go on failing, and their count rising: no news of it.
        let mut ports = ports;
        let Some(Port::RoomUnit(poller)) = ports.pop() else { unreachable!() };
        let failed = poller.counters().failed_polls;
        b.poller = poller;
        b.run_until(20_000);
        assert!(b.poller.counters().failed_polls > failed);
        let ports = vec![Port::RoomUnit(b.poller)];
        assert!(pass(&mut w, &c, &ports, 20_000).iter().all(|m| m["path"] != "1"), "said once");
    }

    #[test]
    fn a_coordinators_message_says_what_its_channels_do() {
        use crate::config::Actuators;
        let (mut child, mut k2, mut k2_ports) = crate::poll::child::tests::online();
        // On the child's board: zone 5, regulated nowhere, on its channel 2.
        let below = Actuators { board: Path::from_hops(&[1]).unwrap(), channels: 0b100, ..Actuators::NONE };
        let own = Actuators { board: Path::HERE, ..below };
        k2.restore(|config| config.zones[5].set_actuators(own));
        k2.advance(2_500, &mut k2_ports);
        crate::poll::child::tests::run(&mut child, &mut k2, &k2_ports, (2_500, 5_000), |_| false);
        // On the root's own: zone 7 on channels 0 and 1, the second of the
        // other type than the house's, which is normally open.
        let mut config = Config::DEFAULT;
        config.zones[7].set_actuators(Actuators { channels: 0b11, nc: 0b10, ..Actuators::NONE });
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
    fn when_the_next_channel_is_switched_on_is_said_once_the_roots_and_a_childs() {
        use crate::config::Actuators;
        // A zone regulated nowhere is open: its three NC channels are all to
        // be fed, on the child's board as on the root's.
        let three = Actuators { board: Path::HERE, channels: 0b111, nc: 0b111, ..Actuators::NONE };
        let (mut child, mut k2, mut k2_ports) = crate::poll::child::tests::online();
        k2.restore(|config| config.zones[5].set_actuators(three));
        k2.advance(3_000, &mut k2_ports);
        crate::poll::child::tests::run(&mut child, &mut k2, &k2_ports, (3_000, 5_000), |_| false);
        let mut config = Config::DEFAULT;
        config.zones[7].set_actuators(three);
        config.zones[5].set_actuators(Actuators { board: Path::from_hops(&[1]).unwrap(), ..three });
        let mut c = Coordinator::new(&BOARD, config);
        c.clock_mut().set(0, 1_000);
        let mut ports = vec![Port::Coordinator(child)];
        c.advance(5_000, &mut ports);
        let mut w = Watcher::NEW;
        let sent = pass(&mut w, &c, &ports, 5_000);
        let of = |path: &str| &sent.iter().find(|m| m["path"] == path && m["type"] == "device").unwrap()["channels"];
        // 2000-01-01 00:16:40 was at 0 ms; the root's first is on at 5 s.
        assert_eq!((&of("root")["waiting"], &of("root")["next"]), (&0b110.into(), &"2000-01-01T00:17:15Z".into()));
        let next = of("1")["next"].as_str().expect("the child's");
        assert_eq!(of("1")["waiting"], 0b110);
        assert!(("2000-01-01T00:17:11Z"..="2000-01-01T00:17:15Z").contains(&next), "on at 3 s, read since: {next}");
        c.advance(5_900, &mut ports);
        let again = pass(&mut w, &c, &ports, 5_900);
        assert!(!again.iter().any(|m| m["type"] == "device"), "it counts down unsaid: {again:?}");
    }

    #[test]
    fn what_is_tested_by_hand_is_said_with_when_that_ends() {
        use crate::board::BoardSetting;
        use crate::config::Actuators;
        // 2000-01-01 00:16:40 at 0 ms, on both.
        let until = |s: u64| 1_000 + s;
        let (mut child, mut k2, mut k2_ports) = crate::poll::child::tests::online();
        k2.clock_mut().set(0, 1_000);
        k2.advance(2_000, &mut k2_ports);
        let opened = BoardSetting::test(Path::HERE, ValveTest::new(Tested::Channel(3), true, until(600)));
        k2.board_command(&k2_ports, opened, 0).unwrap();
        k2.advance(3_000, &mut k2_ports);
        crate::poll::child::tests::run(&mut child, &mut k2, &k2_ports, (3_000, 5_000), |_| false);
        let mut config = Config::DEFAULT;
        config.zones[7].set_actuators(Actuators { channels: 0b11, ..Actuators::NONE });
        let mut c = Coordinator::new(&BOARD, config);
        c.clock_mut().set(0, 1_000);
        let mut ports = vec![Port::Coordinator(child)];
        c.advance(5_000, &mut ports);
        let closed = BoardSetting::test(Path::HERE, ValveTest::new(Tested::Zone(7), false, until(3_605)));
        c.board_command(&ports, closed, 0).unwrap();
        c.advance(6_000, &mut ports);
        let mut w = Watcher::NEW;
        let sent = pass(&mut w, &c, &ports, 6_000);
        let of = |path: &str| &sent.iter().find(|m| m["path"] == path && m["type"] == "device").unwrap()["channels"];
        let test = |channel: Option<u8>, zone: Option<u8>, open: bool, until: &str| serde_json::json!({"channel": channel, "zone": zone, "open": open, "until": until});
        assert_eq!(of("root")["test"], test(None, Some(7), false, "2000-01-01T01:16:45Z"));
        assert_eq!(of("1")["test"], test(Some(3), None, true, "2000-01-01T00:26:40Z"));
        assert_eq!(of("1")["open"], 0b1000);
        c.advance(6_900, &mut ports);
        let again = pass(&mut w, &c, &ports, 6_900);
        assert!(!again.iter().any(|m| m["type"] == "device"), "it runs on unsaid: {again:?}");
    }

    #[test]
    fn a_channel_in_no_zone_is_of_the_houses_type() {
        use crate::config::{Actuators, House};
        use crate::stored::Set;
        let mut words = House::DEFAULT.words();
        *words.last_mut().unwrap() = ActuatorType::NormallyClosed.raw();
        let mut config = Config::DEFAULT;
        config.house = House::from_words(words, Set::NONE).unwrap();
        config.zones[7].set_actuators(Actuators { channels: 0b11, no: 0b10, ..Actuators::NONE });
        let mut c = Coordinator::new(&BOARD, config);
        c.advance(1_000, &mut []);
        let mut w = Watcher::NEW;
        let sent = pass(&mut w, &c, &[], 1_000);
        let root = &sent.iter().find(|m| m["path"] == "root").unwrap()["channels"];
        // All 8 but zone 7's channel 1, normally open.
        assert_eq!(root["nc"], 0b1111_1101);
    }

    fn view(state: RolloutState, port: u8, progress_pct: Option<u16>) -> rollout::View {
        let device = Path::from_hops(&[port]).unwrap();
        rollout::View { state, version: 0x007D, device, progress_pct, ..rollout::View::NONE }
    }

    #[test]
    fn the_roots_rollout_and_its_own_update_are_told_as_they_change() {
        let mut c = named("Living room");
        let ports = vec![Port::Off];
        let mut w = Watcher::NEW;
        let mut out = [0; MAX_MESSAGE];
        let mut pass = |c: &Coordinator, update: &Standing| {
            let mut sent: Vec<Value> = vec![];
            loop {
                match w.step(c, &ports, update, 1_000, &mut out) {
                    Step::Send(text) => sent.push(serde_json::from_slice(text).unwrap()),
                    Step::Quiet => {}
                    Step::Done => return sent,
                }
            }
        };
        let first = pass(&c, &Standing::IDLE);
        let none = serde_json::json!({
            "type": "rollout", "path": "root", "version": null, "paused": false, "ports": [null, null, null],
        });
        assert_eq!(first[1], none);
        let idle = serde_json::json!(
            { "type": "update", "state": "idle", "error": "none", "version": null, "received": 0, "size": 0, "trial": null }
        );
        assert_eq!(first[2], idle);
        // The root takes an image, then sends its port 2's device one.
        let taking = Standing {
            state: UpdateState::Receiving,
            error: UpdateError::None,
            received: 4_096,
            size: 1_500_000,
            version: 0x007D,
        };
        let next = pass(&c, &taking);
        let told = serde_json::json!(
            { "type": "update", "state": "receiving", "error": "none", "version": "0.125", "received": 4096, "size": 1_500_000,
              "trial": null }
        );
        assert_eq!(next, [told]);
        c.set_rollout(2, view(RolloutState::Sending, 2, Some(40)));
        c.pause_rollout(true);
        let next = pass(&c, &taking);
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!((&next[0]["version"], &next[0]["paused"]), (&"0.125".into(), &true.into()));
        assert_eq!(next[0]["ports"], serde_json::json!([null, ["sending", 40, false, null], null]));
        // It failed the image: said of its port, with why.
        let failed =
            rollout::View { port_error: UpdateError::TrialPort, failed: true, ..view(RolloutState::Halted, 2, None) };
        c.set_rollout(2, failed);
        let next = pass(&c, &taking);
        assert_eq!(next[0]["ports"], serde_json::json!([null, ["halted", null, true, "trial_port"], null]));
        assert!(pass(&c, &taking).is_empty(), "nothing changed");
        // On trial, it says for how long: the pass is 1 s after the boot.
        let trying = pass(&c, &Standing { state: UpdateState::Trial, ..Standing::IDLE });
        assert_eq!((&trying[0]["state"], &trying[0]["trial"]), (&"trial".into(), &1.into()));
    }

    #[test]
    fn a_child_coordinators_rollout_is_told_from_the_roots_mirror_of_it() {
        let (mut child, mut k2, mut k2_ports) = crate::poll::child::tests::online();
        k2.set_rollout(1, view(RolloutState::Sending, 1, Some(64)));
        // Two units of the same coordinator, each with its own reason.
        let failed = |port, port_error| {
            let halted = view(RolloutState::Halted, port, None);
            rollout::View { failed: true, port_error, ..halted }
        };
        k2.set_rollout(2, failed(2, UpdateError::TrialReset));
        k2.set_rollout(3, failed(3, UpdateError::Silent));
        k2.advance(2_500, &mut k2_ports);
        // The child's hot block says that it changed: its own block is
        // read again within the cycle, not at the next sweep.
        crate::poll::child::tests::run(&mut child, &mut k2, &k2_ports, (2_500, 4_500), |_| false);
        let c = named("Living room");
        let ports = vec![Port::Coordinator(child)];
        let mut w = Watcher::NEW;
        let sent = pass(&mut w, &c, &ports, 4_500);
        let told = sent.iter().find(|m| m["type"] == "rollout" && m["path"] == "1").expect("the child's rollout");
        assert_eq!(told["version"], "0.125");
        assert_eq!(told["ports"][0], serde_json::json!(["sending", 64, false, null]));
        assert_eq!(told["ports"][1], serde_json::json!(["halted", null, true, "trial_reset"]));
        assert_eq!(told["ports"][2], serde_json::json!(["halted", null, true, "silent"]));
        assert!(sent.iter().all(|m| m["type"] != "rollout" || m["path"] != "1-1"), "a room unit has none");
        assert!(pass(&mut w, &c, &ports, 31_000).iter().all(|m| m["type"] != "rollout"), "the same a second later");
        // Gone with its device, and told anew when it is back.
        let off = vec![Port::Off];
        let gone = pass(&mut w, &c, &off, 32_000);
        assert!(gone.iter().any(|m| m["path"] == "1" && m["gone"] == true), "{gone:?}");
        let back = pass(&mut w, &c, &ports, 33_000);
        assert!(back.iter().any(|m| m["type"] == "rollout" && m["path"] == "1"), "{back:?}");
    }

    #[test]
    fn a_boards_own_settings_are_told_as_they_change() {
        let mut config = Config::DEFAULT;
        config.ports.modes[1] = PortMode::UplinkMaster;
        config.manifold.min_open_dm = 305;
        let mut c = Coordinator::new(&BOARD, config);
        let (child, _, _) = crate::poll::child::tests::online();
        let ports = vec![Port::Off, Port::Coordinator(child)];
        let mut w = Watcher::NEW;
        let boards = |sent: Vec<Value>| sent.into_iter().filter(|m| m["type"] == "board").collect::<Vec<_>>();
        let sent = boards(pass(&mut w, &c, &ports, 2_500));
        let takes = serde_json::json!({ "room_unit": 3, "uplink_slave": 4, "uplink_master": 3, "actuator_out": 0 });
        assert_eq!(
            sent[0],
            serde_json::json!({
                "type": "board", "path": "root", "ports": ["unconfigured", "uplink_master", "unconfigured"],
                "takes": takes, "uplink": null, "min_open": 30.5,
            })
        );
        assert_eq!((sent.len(), &sent[1]["path"], &sent[1]["takes"]), (2, &"2".into(), &takes));
        assert_eq!(sent[1]["min_open"].as_f64(), Some(0.0));
        assert!(boards(pass(&mut w, &c, &ports, 3_500)).is_empty());
        c.restore(|config| config.manifold.min_open_dm = 0);
        let sent = boards(pass(&mut w, &c, &ports, 4_500));
        assert_eq!((sent.len(), sent[0]["min_open"].as_f64()), (1, Some(0.0)));
        // A name is its place's, as the root keeps it: the child's is told
        // though the child does not have it yet.
        let name = |text| crate::name::Name::of(text).unwrap();
        c.set_board_name(&[], Path::HERE, name("Piwnica")).unwrap();
        c.set_board_name(&[], Path::from_hops(&[2]).unwrap(), name("Parter")).unwrap();
        let sent = pass(&mut w, &c, &ports, 5_500);
        let named =
            |path: &str| sent.iter().find(|m| m["type"] == "device" && m["path"] == path).unwrap()["name"].clone();
        assert_eq!((named("root"), named("2"), sent.len()), ("Piwnica".into(), "Parter".into(), 2));
    }

    #[test]
    fn the_longest_board_fits() {
        let longest = PortMode::DEF.values.iter().map(|v| v.name.len()).max().unwrap();
        assert_eq!(longest, PortMode::UplinkMaster.name().len());
        let shown = Shown::from_words([u16::MAX; Shown::WORDS]);
        let mut out = [0; MAX_MESSAGE];
        let path = Path::from_hops(&[15; 8]).unwrap();
        let text = board(&mut out, path, &[Some(PortMode::UplinkMaster); PORTS], &shown, 15).expect("it fits");
        assert_eq!(serde_json::from_slice::<Value>(text).unwrap()["min_open"], 6553.5);
        // A coordinator of an older build.
        let mut out = [0; MAX_MESSAGE];
        let text = board(&mut out, path, &[None], &Shown::from_words([0; Shown::WORDS]), 0).unwrap();
        let sent: Value = serde_json::from_slice(text).unwrap();
        assert!(sent["min_open"].is_null() && sent["ports"][0].is_null() && sent["uplink"].is_null());
    }

    /// A rollout's message at its longest: every port a coordinator can
    /// have, each settling and failed with the longest error, the longest
    /// version and the longest path.
    #[test]
    fn the_longest_rollout_fits() {
        let told = Rollout {
            version: 0xFFFE,
            paused: false,
            ports: rollout::Summary::PORTS,
            summary: rollout::Summary(
                [rollout::OnPort {
                    state: RolloutState::Settling,
                    failed: false,
                    error: UpdateError::TrialNotAnswered,
                    progress_pct: None,
                }; rollout::Summary::PORTS],
            ),
        };
        let longest = |names: &[heatbus_registers::EnumValue]| names.iter().map(|v| v.name.len()).max().unwrap();
        assert_eq!(longest(RolloutState::DEF.values), "settling".len());
        assert_eq!(longest(UpdateError::DEF.values), "trial_not_answered".len());
        let mut out = [0; MAX_MESSAGE];
        let path = Path::from_hops(&[15; 7]).unwrap();
        let text = told.write(path, &mut out).expect("it fits");
        let sent: Value = serde_json::from_slice(text).unwrap();
        assert_eq!(sent["ports"].as_array().unwrap().len(), rollout::Summary::PORTS);
        // A port that sends says its progress in a digit less than `null`.
        assert!(text.len() <= MAX_MESSAGE, "a rollout of {} bytes", text.len());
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
    /// at its longest, `65535` for `0`, four more, and `false` for `flat`'s
    /// `true`, one; `false` for the guard's
    /// `true`, and its limits and margin a digit and a tenth each, `22.5`
    /// for `22` and `10` for `5`, at most eleven more; `wall_hold` at its
    /// longest, `65534` for `0`, four more; the paths of its unit and its
    /// loops' board at theirs for `1` and `root`, the board's channels, three
    /// masks of ten digits for `0`, and the length of the loop on each, `999.9`;
    /// `duty_cycle` for `room_unit`, its share a digit more, and a time for
    /// its switch's `null`, 18; and a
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
            match w.step(&c, &ports, &Standing::IDLE, 3_000, &mut out) {
                Step::Send(text) if text.starts_with(br#"{"type":"zone""#) => longest.0 = longest.0.max(text.len()),
                Step::Send(text) => longest.1 = longest.1.max(text.len()),
                Step::Quiet => {}
                Step::Done => break,
            }
        }
        let path = "15-15-15-15-15-15-15-15".len();
        let loops = (path - "1".len()) + (path - "root".len()) + 3 * 9 + CHANNELS * "999.9,".len();
        assert!(
            longest.0 + 2 * 60 + 2 * 3 + 4 + 1 + 11 + 4 + 1 + 2 + 18 + loops <= MAX_MESSAGE,
            "a zone of {} bytes",
            longest.0
        );
        let flags: usize = heatbus_registers::bits::error_flags::DEF.bits.iter().map(|b| b.name.len() + 3).sum();
        // Its sensors' masks at two digits more, its link's count and its
        // offsets at their longest: `-327.68` for `0.00`, `-32768` for `0`.
        let unit = 2 + 2 + 2 * 3 + 2 * 5;
        let device = longest.1 + 12 * 3 + flags + history_room() + unit;
        assert!(device <= MAX_MESSAGE, "a device of {device} bytes: {} here, {flags} of flags", longest.1);
    }

    /// How much longer a device's start and last error are at their longest
    /// than as `null`.
    fn history_room() -> usize {
        let time = r#""2000-01-01T00:00:00Z""#.len() - "null".len();
        let code = heatbus_registers::enums::ErrorCode::DEF.values.iter().map(|v| v.name.len()).max().unwrap();
        2 * time + code + 2 - "null".len()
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
            nc: u32::MAX,
            ..crate::config::Actuators::NONE
        });
        let c = Coordinator::new(&WIDE, config);
        let mut out = [0; MAX_MESSAGE];
        let mut w = Watcher::NEW;
        let Step::Send(root) = w.step(&c, &[], &Standing::IDLE, 0, &mut out) else {
            panic!("the root's is sent first")
        };
        let sent: Value = serde_json::from_slice(root).unwrap();
        assert_eq!(sent["channels"]["zones"].as_array().unwrap().len(), CHANNELS);
        assert_eq!(sent["channels"]["nc"], u32::MAX);
        // `open`, `kept`, `fed` and `waiting` are each a digit here.
        let masks = 4 * 9;
        let next = r#""2000-01-01T00:00:00Z""#.len() - "null".len();
        let flags: usize = heatbus_registers::bits::error_flags::DEF.bits.iter().map(|b| b.name.len() + 3).sum();
        let path = "15-15-15-15-15-15-15-15".len() - "root".len();
        let since = r#","since":"2000-01-01T00:00:00Z""#.len();
        let count = r#","error_count":65535"#.len();
        let own = r#""wifi_rssi":-128,"clock":"#.len() + 24;
        let failed = r#","failed_polls":255,"restarts":65535"#.len();
        // A name of 24 bytes, each a quote, which JSON writes as two.
        let name = 2 * crate::name::NAME_BYTES;
        let rest = (path + since + count + failed).max(own);
        let test = r#"{"channel":null,"zone":47,"open":false,"until":"2000-01-01T00:00:00Z"}"#.len() - "null".len();
        let longest = root.len() + masks + next + test + flags + history_room() + name + rest;
        assert!(longest <= MAX_MESSAGE, "a coordinator of {longest} bytes: {} here, {flags} of flags", root.len());
    }
}
