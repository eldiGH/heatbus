//! What the root publishes, and when (§13.4, §13.6, §13.10; the topics in
//! [`super`]). A [`Publisher`] looks at the coordinator and its ports and
//! gives the next message due, one at a time, so the platform holds the
//! coordinator only while one is written; it takes the commands that come
//! back ([`Publisher::take`]).
//!
//! The contract: after the broker accepts a connection, call
//! [`Publisher::connected`]; then call [`Publisher::next`] and send what
//! it gives until it gives nothing, at least once a second; hand every
//! message received to [`Publisher::take`].
//!
//! Deadbands (§13.4, fixed for now): a zone's temperature 0.05 °C, its
//! humidity 0.5 %, its duty 2 %; anything else at any change; and each
//! zone again 30 s after it was last published.

use core::fmt::Write;

use heatbus_protocol::path::Path;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::bits::{error_flags, zone_flags};
use heatbus_registers::room_unit as ru;
use heatbus_registers::{Reg, Release, na};

use super::Line;
use super::command::{self, Command, Refused};
use super::json::{self, Json};
use crate::away::Away;
use crate::baseline::{self, Base, ZoneCommand};
use crate::changed::By;
use crate::config::{ZONES, Zone};
use crate::coordinator::Coordinator;
use crate::coordinator::tree::{self, Held, Node};
use crate::hold;
use crate::name::Name;
use crate::poll::Port;
use crate::regulate;

/// The longest topic.
pub const TOPIC_BYTES: usize = 128;
/// The largest payload: a zone's climate entity's discovery.
pub const PAYLOAD_BYTES: usize = 1536;

/// How often the heartbeat goes, and each zone's state at the latest.
pub const HEARTBEAT_MS: u64 = 30_000;
/// How often a room unit's measurements go.
pub const MEASUREMENTS_MS: u64 = 30_000;
/// How often each device's diagnostics go.
pub const DIAGNOSTICS_MS: u64 = 300_000;
/// The deadband of a zone's temperature, in 0.01 °C.
const TEMPERATURE_BAND: i64 = 5;
/// The deadband of a zone's humidity, in 0.01 %.
const HUMIDITY_BAND: i64 = 50;
/// The deadband of a zone's duty, %.
const DUTY_BAND: u16 = 2;
/// How far a hold's end may move before it counts as a change, ms: it is
/// worked out from the seconds left, which the unit counts.
const HOLD_END_BAND_MS: u64 = 60_000;
/// How many devices the events follow: the root's inventory holds 63.
const TRACKED: usize = 64;
/// How many refused commands wait to be reported.
const REFUSALS: usize = 4;

/// Where the next message is written.
pub struct Buffers {
    topic: Line<TOPIC_BYTES>,
    payload: [u8; PAYLOAD_BYTES],
}

impl Default for Buffers {
    fn default() -> Self {
        Buffers::new()
    }
}

impl Buffers {
    /// Empty.
    pub const fn new() -> Buffers {
        Buffers { topic: Line::new(), payload: [0; PAYLOAD_BYTES] }
    }
}

/// A message to publish, at QoS 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Message<'a> {
    /// Its topic.
    pub topic: &'a str,
    /// Its payload; empty clears what the broker retained.
    pub payload: &'a [u8],
    /// Whether the broker retains it.
    pub retain: bool,
}

/// What a zone's discovery says: sent again when any of it changes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Announced {
    unit: Path,
    name: Name,
    min: DeciCelsius,
    max: DeciCelsius,
    /// Whether commands are taken: without, nothing that sends one.
    commands: bool,
}

/// The discovery's messages a zone: its climate entity and the hold's
/// controls (owner, 17.12.2026), then its sensors.
const DISCOVERY: [Entity; 7] = [
    Entity::Climate,
    Entity::Normal,
    Entity::HoldUntil,
    Entity::EndHold,
    Entity::Temperature,
    Entity::Humidity,
    Entity::Co2,
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entity {
    /// The thermostat: what applies now, so a hold's temperature while one
    /// runs.
    Climate,
    /// The zone's normal temperature, the first of its levels.
    Normal,
    /// When the hold running ends.
    HoldUntil,
    /// A button that ends it.
    EndHold,
    Temperature,
    Humidity,
    Co2,
}

impl Entity {
    /// Whether all it is for is sending a command.
    const fn is_control(self) -> bool {
        matches!(self, Entity::Normal | Entity::EndHold)
    }
}

/// Away's discovery (§8.7), one device: when it ends, and a button that
/// ends it. Beginning it is a script's, whose message says for how long.
const AWAY_DISCOVERY: [AwayEntity; 2] = [AwayEntity::Until, AwayEntity::End];

#[derive(Clone, Copy, PartialEq, Eq)]
enum AwayEntity {
    Until,
    End,
}

/// What a zone's state showed when it was published, to tell a change.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shown {
    name: Name,
    normal: DeciCelsius,
    setpoint: Option<i64>,
    entry: regulate::Entry,
    hold_until_ms: Option<u64>,
    next: Option<(u64, DeciCelsius)>,
    humidity: Option<i64>,
    floor: Option<i64>,
    stale: bool,
}

impl Shown {
    /// Whether `self` differs from `last` by more than the deadbands.
    fn differs(&self, last: &Shown) -> bool {
        let [flags, target, temperature, _, switch] = self.entry;
        let [l_flags, l_target, l_temperature, _, l_switch] = last.entry;
        let (source, l_source) = (regulate::source(&self.entry), regulate::source(&last.entry));
        let (duty, l_duty) = (regulate::duty_pct(&self.entry), regulate::duty_pct(&last.entry));
        let past = |a: Option<i64>, b: Option<i64>, band: i64| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() >= band,
            (a, b) => a.is_some() != b.is_some(),
        };
        let celsius = |raw: u16| (raw != na::I16.cast_unsigned()).then(|| i64::from(raw.cast_signed()));
        let hold_moved = match (self.hold_until_ms, last.hold_until_ms) {
            (Some(a), Some(b)) => a.abs_diff(b) >= HOLD_END_BAND_MS,
            (a, b) => a.is_some() != b.is_some(),
        };
        (self.name, self.normal, self.setpoint, self.next, self.floor, self.stale)
            != (last.name, last.normal, last.setpoint, last.next, last.floor, last.stale)
            || (flags, target, source, switch) != (l_flags, l_target, l_source, l_switch)
            || duty.abs_diff(l_duty) >= DUTY_BAND
            || past(celsius(temperature), celsius(l_temperature), TEMPERATURE_BAND)
            || past(self.humidity, last.humidity, HUMIDITY_BAND)
            || hold_moved
    }
}

/// A device the events follow.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Tracked {
    path: Path,
    flags: u16,
    stale: bool,
    /// Seen in the current pass over the devices.
    seen: bool,
}

/// A sweep over the devices, every so often: where it is.
#[derive(Clone, Copy)]
struct Sweep {
    started_ms: Option<u64>,
    next: Option<usize>,
}

impl Sweep {
    const NEW: Sweep = Sweep { started_ms: None, next: None };

    /// The index of the next device to publish, starting a new sweep every
    /// `period_ms`.
    fn due(&mut self, now_ms: u64, period_ms: u64) -> Option<usize> {
        if self.started_ms.is_none_or(|at| now_ms.saturating_sub(at) >= period_ms) {
            self.started_ms = Some(now_ms);
            self.next = Some(0);
        }
        self.next
    }
}

/// A command refused, to report as an event.
#[derive(Clone, Copy)]
struct Refusal {
    topic: [u8; 96],
    len: usize,
    why: Refused,
}

/// What the root publishes, and what it already did.
pub struct Publisher {
    online_sent: bool,
    /// Each zone's discovery as last sent.
    announced: [Option<Announced>; ZONES],
    /// The discovery being sent: whose, what it says, and which of
    /// [`DISCOVERY`] is next.
    announcing: Option<(usize, Option<Announced>, usize)>,
    /// The zones the broker may hold messages of from an earlier
    /// connection, or from before the root restarted, bit k for zone k:
    /// cleared where they have no unit any more.
    old: u64,
    /// How many of such a zone's messages were cleared.
    old_step: usize,
    /// Each zone's state as last published, and when.
    shown: [Option<(Shown, u64)>; ZONES],
    heartbeat_ms: Option<u64>,
    seq: u32,
    rollout: Option<crate::update::rollout::View>,
    /// Away as last published.
    away: Option<Away>,
    /// How many of [`AWAY_DISCOVERY`] were sent on this connection.
    away_step: usize,
    tracked: [Option<Tracked>; TRACKED],
    root_flags: Option<u16>,
    measurements: Sweep,
    diagnostics: Sweep,
    refusals: [Option<Refusal>; REFUSALS],
}

impl Default for Publisher {
    fn default() -> Self {
        Publisher::new()
    }
}

/// What a message is written from.
pub(crate) struct View<'a> {
    pub(crate) c: &'a Coordinator,
    pub(crate) ports: &'a [Port],
    pub(crate) now_ms: u64,
}

impl View<'_> {
    pub(crate) const fn utc_ms(&self) -> Option<u64> {
        self.c.clock().utc_ms(self.now_ms)
    }

    fn prefix(&self) -> &str {
        self.c.config().network.prefix()
    }

    pub(crate) fn zone(&self, k: usize) -> Option<&Zone> {
        self.c.config().zones.get(k)
    }

    /// Zone `k`'s room unit, where one is set and held.
    fn unit(&self, k: usize) -> Option<Node<'_>> {
        let zone = self.zone(k)?;
        (!zone.unit.is_here()).then(|| tree::at(self.ports, zone.unit)).flatten()
    }

    /// What zone `k`'s discovery says, where it has a room unit.
    fn announced(&self, k: usize) -> Option<Announced> {
        let zone = self.zone(k)?;
        (!zone.unit.is_here()).then_some(Announced {
            unit: zone.unit,
            name: zone.name,
            min: zone.policy.min,
            max: zone.policy.max,
            commands: !self.c.config().network.mqtt_no_commands,
        })
    }

    pub(crate) fn held(&self) -> impl Iterator<Item = Held> + '_ {
        tree::held(self.ports, self.now_ms)
    }

    /// Zone `k`'s state as it would be published.
    pub(crate) fn shown(&self, k: usize) -> Option<Shown> {
        let zone = self.zone(k)?;
        let unit = self.unit(k);
        let local = self.c.clock().local(self.now_ms, &self.c.config().house.time_zone());
        let utc = self.utc_ms();
        let remaining = unit.and_then(|u| hold::left(|addr| u.word(addr))).filter(|&s| s > 0);
        let next = local.and_then(|l| baseline::ahead(zone, Some(l)).next(l));
        Some(Shown {
            name: zone.name,
            normal: zone.normal,
            setpoint: json::value(&ru::SETPOINT_EFFECTIVE, words(unit, &ru::SETPOINT_EFFECTIVE)),
            entry: self.c.zone_entry(self.ports, k).unwrap_or_default(),
            hold_until_ms: remaining.and_then(|s| Some(utc? + u64::from(s) * 1000)),
            // A change falls on a minute: `in_s` counts whole seconds from
            // now, so now's fraction of a second is all there is to round off.
            next: next.and_then(|(in_s, v)| Some(((utc? + u64::from(in_s) * 1000 + 30_000) / 60_000 * 60_000, v))),
            humidity: json::value(&ru::HUMIDITY, words(unit, &ru::HUMIDITY)),
            floor: json::value(&ru::CONDENSATION_FLOOR, words(unit, &ru::CONDENSATION_FLOOR)),
            stale: self.held().find(|h| h.path == zone.unit).is_none_or(|h| h.stale),
        })
    }
}

/// Carry out `command` on `c` with its `ports`, as MQTT's side and the
/// admin page's feed both do (`crate::admin::feed`); `Err` where it cannot
/// be. The thermostat's setpoint is what applies now: a hold running is
/// held on at the new temperature, to the end it had (owner, 17.12.2026);
/// a hold asked for moments ago counts as running, and one ended moments
/// ago as over, before the unit shows either ([`Coordinator::hold_asked`]).
pub(crate) fn carry_out(c: &mut Coordinator, ports: &[Port], command: Command, by: By) -> Result<(), Refused> {
    let done = |done: bool, why| if done { Ok(()) } else { Err(why) };
    match command {
        Command::Setpoint(k, command) => {
            let hold = c.hold_asked(k).unwrap_or_else(|| hold_left(c, ports, k));
            let taken = match (command, hold) {
                (ZoneCommand::Set(value), Some(seconds)) => c.command(ports, k, ZoneCommand::Hold { value, seconds }),
                // The level in force, for good, as a turn of the ring (§8.7).
                (ZoneCommand::Set(value), None) => c.set_in_force(ports, k, value, by),
                (command, _) => c.command(ports, k, command),
            };
            done(taken, Refused::NoUnit)
        }
        Command::Normal(k, value) => done(c.set_normal(k, value, by), Refused::Zone),
        Command::Away(value, seconds) => {
            let value = value.unwrap_or_else(|| c.config().away.value());
            done(c.start_away(ports, value, seconds), Refused::NoClock)
        }
        Command::EndAway => {
            c.end_away();
            Ok(())
        }
        Command::HomeAssistantOnline | Command::Nothing => Ok(()),
    }
}

/// The seconds left of the hold zone `k`'s room unit runs, as last read.
fn hold_left(c: &Coordinator, ports: &[Port], k: usize) -> Option<u32> {
    let unit = c.config().zones.get(k)?.unit;
    let node = (!unit.is_here()).then(|| tree::at(ports, unit)).flatten()?;
    hold::left(|addr| node.word(addr)).filter(|&s| s > 0)
}

/// Register `reg`'s words on `node`, as [`json::value`] takes them.
fn words(node: Option<Node<'_>>, reg: &Reg) -> [Option<u16>; 2] {
    [node.and_then(|n| n.word(reg.addr)), node.and_then(|n| n.word(reg.addr + 1))]
}

/// The device's path in a topic: its hops joined by `-`, `root` for the
/// root.
fn path_segment(line: &mut impl Write, path: Path) {
    if path.is_here() {
        let _ = line.write_str("root");
    }
    for (i, hop) in path.hops().enumerate() {
        let _ = write!(line, "{}{hop}", if i > 0 { "-" } else { "" });
    }
}

/// The device's path in a payload: `"2-1"`, `"root"`.
pub(crate) fn path_text(path: Path) -> Line<48> {
    let mut line = Line::new();
    path_segment(&mut line, path);
    line
}

/// `major.minor` of a `fw_version`.
pub(crate) fn version_text(v: u16) -> Line<8> {
    let mut line = Line::new();
    let _ = write!(line, "{}", Release(v));
    line
}

/// An IPv4 address, `192.168.1.20`.
pub(crate) fn address_text([a, b, c, d]: [u8; 4]) -> Line<16> {
    let mut line = Line::new();
    let _ = write!(line, "{a}.{b}.{c}.{d}");
    line
}

/// The topic of zone `k`'s discovery as `entity`.
fn discovery_topic(v: &View<'_>, k: usize, entity: Entity, topic: &mut Line<TOPIC_BYTES>) {
    let component = match entity {
        Entity::Climate => "climate",
        Entity::Normal => "number",
        Entity::EndHold => "button",
        Entity::HoldUntil | Entity::Temperature | Entity::Humidity | Entity::Co2 => "sensor",
    };
    let _ = write!(topic, "homeassistant/{component}/");
    // The node id is the prefix's, so a broker's ACL can allow
    // `homeassistant/+/<node>/#` alone.
    object_id(topic, v.prefix());
    let _ = write!(topic, "/zone_{k}");
    let suffix = match entity {
        Entity::Climate => "",
        Entity::Normal => "_normal",
        Entity::HoldUntil => "_hold_until",
        Entity::EndHold => "_end_hold",
        Entity::Temperature => "_temperature",
        Entity::Humidity => "_humidity",
        Entity::Co2 => "_co2",
    };
    let _ = write!(topic, "{suffix}/config");
}

/// The prefix as part of an identifier: letters, digits and `_`.
fn object_id(line: &mut impl Write, prefix: &str) {
    for c in prefix.chars() {
        let _ = line.write_char(if c.is_ascii_alphanumeric() { c } else { '_' });
    }
}

impl Publisher {
    /// Nothing published yet.
    pub const fn new() -> Publisher {
        Publisher {
            online_sent: false,
            announced: [None; ZONES],
            announcing: None,
            old: (1 << ZONES) - 1,
            old_step: 0,
            shown: [None; ZONES],
            heartbeat_ms: None,
            seq: 0,
            rollout: None,
            away: None,
            away_step: 0,
            tracked: [None; TRACKED],
            root_flags: None,
            measurements: Sweep::NEW,
            diagnostics: Sweep::NEW,
            refusals: [None; REFUSALS],
        }
    }

    /// The broker accepted a new connection: everything is published
    /// afresh, `online` first. What the events follow is kept.
    pub const fn connected(&mut self) {
        *self = Publisher {
            tracked: self.tracked,
            root_flags: self.root_flags,
            seq: self.seq,
            old: self.old,
            ..Publisher::new()
        };
    }

    /// Home Assistant (re)started: the discovery and the zones' state go
    /// again.
    pub const fn rediscover(&mut self) {
        self.announced = [None; ZONES];
        self.announcing = None;
        self.shown = [None; ZONES];
        self.away_step = 0;
        self.away = None;
    }

    /// A message from the broker, on `topic` with `payload`: the command
    /// it carries is passed on to `c`, with its `ports`, or reported as an
    /// event where it is refused. A command the broker `retained` is one:
    /// it comes again on every connection, long after it was given, and
    /// would undo what was set since.
    pub fn take(&mut self, c: &mut Coordinator, ports: &[Port], topic: &str, payload: &[u8], retained: bool) {
        let refused = match command::parse(c.config().network.prefix(), topic, payload) {
            Ok(Command::HomeAssistantOnline) => {
                self.rediscover();
                None
            }
            Ok(Command::Nothing) => None,
            Ok(_) if c.config().network.mqtt_no_commands => Some(Refused::CommandsOff),
            Ok(_) if retained => Some(Refused::Retained),
            Ok(command) => carry_out(c, ports, command, By::Mqtt).err(),
            Err(why) => Some(why),
        };
        if let Some(why) = refused
            && let Some(slot) = self.refusals.iter_mut().find(|r| r.is_none())
        {
            let mut r = Refusal { topic: [0; 96], len: 0, why };
            // A topic too long is cut at a character's boundary.
            let mut len = topic.len().min(r.topic.len());
            while !topic.is_char_boundary(len) {
                len -= 1;
            }
            r.topic[..len].copy_from_slice(&topic.as_bytes()[..len]);
            r.len = len;
            *slot = Some(r);
        }
    }

    /// The next message due at `now_ms`, written into `buf`, from `c` and
    /// its `ports`; `None` while nothing is due.
    pub fn next<'b>(
        &mut self,
        c: &Coordinator,
        ports: &[Port],
        now_ms: u64,
        buf: &'b mut Buffers,
    ) -> Option<Message<'b>> {
        let view = View { c, ports, now_ms };
        buf.topic.clear();
        let (len, retain) = self.write(&view, &mut buf.topic, &mut buf.payload)?;
        Some(Message { topic: buf.topic.as_str()?, payload: &buf.payload[..len], retain })
    }

    /// The next message due: its payload's length, and whether it is
    /// retained.
    fn write(&mut self, v: &View<'_>, topic: &mut Line<TOPIC_BYTES>, payload: &mut [u8]) -> Option<(usize, bool)> {
        let p = v.prefix();
        if !self.online_sent {
            self.online_sent = true;
            let _ = write!(topic, "{p}/status");
            payload[..6].copy_from_slice(b"online");
            return Some((6, true));
        }
        if let Some(r) = self.refusals.iter_mut().find_map(Option::take) {
            let _ = write!(topic, "{p}/events");
            let mut j = Json::new(payload);
            j.open().key("ts").time_or_null(v.utc_ms()).key("severity").string("warning");
            j.key("event").string("command_refused");
            j.key("topic").string(core::str::from_utf8(&r.topic[..r.len]).unwrap_or(""));
            j.key("reason").string(r.why.name()).close();
            return Some((j.finish()?.len(), false));
        }
        for k in 0..ZONES {
            if let Some(written) = self.discovery(v, k, topic, payload) {
                return Some(written);
            }
        }
        for k in 0..ZONES {
            if let Some(written) = self.zone_state(v, k, topic, payload) {
                return Some(written);
            }
        }
        if self.heartbeat_ms.is_none_or(|at| v.now_ms.saturating_sub(at) >= HEARTBEAT_MS) {
            self.heartbeat_ms = Some(v.now_ms);
            self.seq = self.seq.wrapping_add(1);
            return self.heartbeat(v, topic, payload);
        }
        if self.rollout != Some(*v.c.rollout()) {
            self.rollout = Some(*v.c.rollout());
            return rollout(v, topic, payload);
        }
        if let Some(&entity) = AWAY_DISCOVERY.get(self.away_step) {
            self.away_step += 1;
            return away_discovery(v, entity, topic, payload);
        }
        if self.away != Some(v.c.config().away) {
            self.away = Some(v.c.config().away);
            return away(v, topic, payload);
        }
        if let Some(written) = self.event(v, topic, payload) {
            return Some(written);
        }
        if let Some(i) = self.measurements.due(v.now_ms, MEASUREMENTS_MS) {
            match v.held().filter(|h| !h.coordinator && !h.stale).nth(i) {
                Some(device) => {
                    self.measurements.next = Some(i + 1);
                    return measurements(v, device.path, topic, payload);
                }
                None => self.measurements.next = None,
            }
        }
        if let Some(i) = self.diagnostics.due(v.now_ms, DIAGNOSTICS_MS) {
            self.diagnostics.next = Some(i + 1);
            if i == 0 {
                return root_diagnostics(v, topic, payload);
            }
            match v.held().nth(i - 1) {
                Some(device) => return diagnostics(v, &device, topic, payload),
                None => self.diagnostics.next = None,
            }
        }
        self.clear_old(v, topic)
    }

    /// The next message that clears what the broker may still hold of a
    /// zone without a room unit, after everything else is out: its
    /// discovery, then its state.
    fn clear_old(&mut self, v: &View<'_>, topic: &mut Line<TOPIC_BYTES>) -> Option<(usize, bool)> {
        let k = (0..ZONES).find(|&k| self.old & 1 << k != 0 && v.announced(k).is_none())?;
        if let Some(&entity) = DISCOVERY.get(self.old_step) {
            self.old_step += 1;
            discovery_topic(v, k, entity, topic);
        } else {
            self.old_step = 0;
            self.old &= !(1 << k);
            let _ = write!(topic, "{}/zone/{k}/state", v.prefix());
        }
        Some((0, true))
    }

    /// Zone `k`'s next discovery message, where its discovery changed:
    /// each entity's config, or an empty one that removes it where the
    /// zone has no room unit any more.
    fn discovery(
        &mut self,
        v: &View<'_>,
        k: usize,
        topic: &mut Line<TOPIC_BYTES>,
        payload: &mut [u8],
    ) -> Option<(usize, bool)> {
        let want = v.announced(k);
        if want == self.announced[k] {
            return None;
        }
        // From the first again where it changed since: each entity says the
        // same of the zone.
        let step = match self.announcing {
            Some((zone, said, step)) if zone == k && said == want => step,
            _ => 0,
        };
        let entity = DISCOVERY[step];
        if step + 1 == DISCOVERY.len() {
            self.announced[k] = want;
            self.announcing = None;
        } else {
            self.announcing = Some((k, want, step + 1));
        }
        if want.is_some() {
            self.old |= 1 << k;
        } else if step + 1 == DISCOVERY.len() && self.shown[k].is_none() {
            self.old &= !(1 << k);
        }
        discovery_topic(v, k, entity, topic);
        let Some(want) = want.filter(|want| want.commands || !entity.is_control()) else { return Some((0, true)) };
        Some((discovery_payload(v, k, &want, entity, payload)?, true))
    }

    /// Zone `k`'s state, where it changed past its deadbands or was last
    /// published 30 s ago; an empty one, clearing it, where the zone lost
    /// its room unit.
    fn zone_state(
        &mut self,
        v: &View<'_>,
        k: usize,
        topic: &mut Line<TOPIC_BYTES>,
        payload: &mut [u8],
    ) -> Option<(usize, bool)> {
        let p = v.prefix();
        if v.announced(k).is_none() {
            self.shown[k].take()?;
            self.old &= !(1 << k);
            let _ = write!(topic, "{p}/zone/{k}/state");
            return Some((0, true));
        }
        // Not before its discovery is out.
        if self.announced[k] != v.announced(k) {
            return None;
        }
        let shown = v.shown(k)?;
        if let Some((last, at)) = self.shown[k]
            && !shown.differs(&last)
            && v.now_ms.saturating_sub(at) < HEARTBEAT_MS
        {
            return None;
        }
        self.shown[k] = Some((shown, v.now_ms));
        let _ = write!(topic, "{p}/zone/{k}/state");
        Some((zone_payload(v, k, &shown, payload)?, true))
    }

    /// The heartbeat (§13.6): the time, its sequence number, how many
    /// devices the root holds, how many of them answer, how many show an
    /// error.
    fn heartbeat(&self, v: &View<'_>, topic: &mut Line<TOPIC_BYTES>, payload: &mut [u8]) -> Option<(usize, bool)> {
        let _ = write!(topic, "{}/heartbeat", v.prefix());
        let (mut nodes, mut healthy, mut errors) = (0, 0, i64::from(v.c.errors().flags() != 0));
        for device in v.held() {
            nodes += 1;
            healthy += i64::from(!device.stale);
            let flags = tree::at(v.ports, device.path).and_then(|n| n.word(ru::ERROR_FLAGS.addr));
            errors += i64::from(flags.is_some_and(|f| f != 0));
        }
        let mut j = Json::new(payload);
        j.open().key("ts").time_or_null(v.utc_ms()).key("seq").int(i64::from(self.seq));
        j.key("nodes").int(nodes).key("healthy").int(healthy).key("errors").int(errors).close();
        Some((j.finish()?.len(), false))
    }

    /// The next event: an error raised or cleared, a device lost or back,
    /// on the root or a device it holds. Each device's first sight raises
    /// nothing: what was already so shows in its diagnostics.
    fn event(&mut self, v: &View<'_>, topic: &mut Line<TOPIC_BYTES>, payload: &mut [u8]) -> Option<(usize, bool)> {
        let root = v.c.errors().flags();
        let (path, was, now, stale_change) = match self.root_flags {
            Some(was) if was != root => (Path::HERE, was, root, None),
            Some(_) => self.device_change(v)?,
            None => {
                self.root_flags = Some(root);
                self.device_change(v)?
            }
        };
        if path.is_here() {
            self.root_flags = Some(was ^ first_bit(was ^ now));
        }
        let _ = write!(topic, "{}/events", v.prefix());
        let mut j = Json::new(payload);
        j.open().key("ts").time_or_null(v.utc_ms());
        if let Some(stale) = stale_change {
            j.key("severity").string(if stale { "error" } else { "info" });
            j.key("event").string(if stale { "device_lost" } else { "device_back" });
            j.key("device").string(path_text(path).as_str().unwrap_or(""));
        } else {
            let bit = first_bit(was ^ now);
            let raised = now & bit != 0;
            j.key("severity").string(if raised { "error" } else { "info" });
            j.key("event").string(if raised { "error_raised" } else { "error_cleared" });
            j.key("device").string(path_text(path).as_str().unwrap_or(""));
            j.key("error").string(flag_name(bit));
        }
        j.close();
        Some((j.finish()?.len(), false))
    }

    /// The first change of a device the events follow, taken as seen:
    /// its path, its flags before and now (one bit apart at most), or
    /// whether it turned stale. Devices first seen join silently.
    fn device_change(&mut self, v: &View<'_>) -> Option<(Path, u16, u16, Option<bool>)> {
        for t in self.tracked.iter_mut().flatten() {
            t.seen = false;
        }
        let mut change = None;
        for device in v.held() {
            let flags = tree::at(v.ports, device.path).and_then(|n| n.word(ru::ERROR_FLAGS.addr)).unwrap_or(0);
            if let Some(t) = self.tracked.iter_mut().flatten().find(|t| t.path == device.path) {
                t.seen = true;
                if change.is_some() {
                    continue;
                }
                if t.stale != device.stale {
                    t.stale = device.stale;
                    change = Some((device.path, t.flags, t.flags, Some(device.stale)));
                } else if t.flags != flags && !device.stale {
                    let was = t.flags;
                    t.flags ^= first_bit(was ^ flags);
                    change = Some((device.path, was, flags, None));
                }
            } else if let Some(slot) = self.tracked.iter_mut().find(|t| t.is_none()) {
                *slot = Some(Tracked { path: device.path, flags, stale: device.stale, seen: true });
            }
        }
        // Devices no longer held are forgotten.
        for slot in &mut self.tracked {
            if slot.is_some_and(|t| !t.seen) {
                *slot = None;
            }
        }
        change
    }
}

/// The lowest bit set in `bits`.
const fn first_bit(bits: u16) -> u16 {
    bits & bits.wrapping_neg()
}

/// An error flag's name, as the spec gives it.
fn flag_name(bit: u16) -> &'static str {
    error_flags::DEF.bits.iter().find(|b| 1 << b.bit == bit).map_or("unknown", |b| b.name)
}

/// The names of the flags set in `flags`, as a JSON array.
fn flag_names(j: &mut Json<'_>, flags: u16) {
    j.open_array();
    for b in error_flags::DEF.bits {
        if flags & (1 << b.bit) != 0 {
            j.string(b.name);
        }
    }
    j.close_array();
}

/// Zone `k`'s state as JSON.
fn zone_payload(v: &View<'_>, k: usize, shown: &Shown, payload: &mut [u8]) -> Option<usize> {
    let mut j = Json::new(payload);
    j.open();
    zone_fields(&mut j, v, k, shown)?;
    j.close();
    Some(j.finish()?.len())
}

/// Zone `k`'s state, as the members of an object open in `j`: the state's
/// topic carries them, and the admin page's feed (`crate::admin::watch`).
pub(crate) fn zone_fields(j: &mut Json<'_>, v: &View<'_>, k: usize, shown: &Shown) -> Option<()> {
    let zone = v.zone(k)?;
    let [flags, _, temperature, ..] = shown.entry;
    let regulated = flags & zone_flags::REGULATED != 0;
    j.key("name");
    if zone.name.is_empty() {
        j.null();
    } else {
        j.string(zone.name.as_str());
    }
    j.key("normal").fixed(i64::from(shown.normal.0), 1);
    j.key("setpoint").fixed_or_null(shown.setpoint, ru::SETPOINT_EFFECTIVE.decimals);
    let target = regulate::target(&shown.entry).filter(|_| regulated).map(|t| i64::from(t.0));
    j.key("target").fixed_or_null(target, 1);
    let source = regulate::source(&shown.entry).filter(|_| regulated);
    j.key("source");
    match source {
        Some(source) => j.string(source.name()),
        None => j.null(),
    };
    j.key("hold");
    match shown.hold_until_ms {
        Some(until) => {
            // By the week at its end, which may be days ahead: past what the
            // list of the next changes says.
            let left_ms = until.saturating_sub(v.utc_ms().unwrap_or(until));
            let end = v.c.clock().local(v.now_ms.saturating_add(left_ms), &v.c.config().house.time_zone());
            let then = Base::of(zone, end).value;
            j.open().key("until").time(until).key("then").fixed(i64::from(then.0), 1).close();
        }
        None => {
            j.null();
        }
    }
    j.key("next");
    match shown.next {
        Some((at, value)) => {
            j.open().key("at").time(at).key("setpoint").fixed(i64::from(value.0), 1).close();
        }
        None => {
            j.null();
        }
    }
    let current = (regulated && temperature != na::I16.cast_unsigned()).then(|| i64::from(temperature.cast_signed()));
    j.key("current").fixed_or_null(current, 2);
    j.key("humidity").fixed_or_null(shown.humidity, ru::HUMIDITY.decimals);
    j.key("duty").fixed(regulate::duty_pct(&shown.entry).into(), 2);
    j.key("open").bool(flags & zone_flags::OPEN != 0);
    j.key("action").string(if flags & zone_flags::OPEN != 0 { "heating" } else { "idle" });
    j.key("switch_at").time_or_null(v.utc_ms().and_then(|now| regulate::switch_ms(&shown.entry, now)));
    j.key("regulation");
    if !regulated {
        j.null();
    } else if flags & zone_flags::BOOT != 0 {
        j.string("boot");
    } else if flags & zone_flags::LOST != 0 {
        j.string("lost");
    } else if flags & zone_flags::HOLDING != 0 {
        j.string("holding");
    } else {
        j.string("ok");
    }
    j.key("condensation_floor").fixed_or_null(shown.floor, ru::CONDENSATION_FLOOR.decimals);
    j.key("condensation_capped").bool(flags & zone_flags::CONDENSATION_CAPPED != 0);
    j.key("clamped").bool(flags & zone_flags::CLAMPED != 0);
    j.key("stale").bool(shown.stale);
    Some(())
}

/// One discovery message of zone `k` (§13.10): a climate entity, Heat its
/// one mode, as a zone has none (§8.7), or one of its sensors; one Home Assistant
/// device a zone. Available while the root is online and the zone's unit
/// answers.
fn discovery_payload(
    v: &View<'_>,
    k: usize,
    announced: &Announced,
    entity: Entity,
    payload: &mut [u8],
) -> Option<usize> {
    let prefix = v.prefix();
    let mut base = Line::<TOPIC_BYTES>::new();
    write!(base, "{prefix}/zone/{k}").ok()?;
    let mut id = Line::<64>::new();
    object_id(&mut id, prefix);
    write!(id, "_zone_{k}").ok()?;
    let mut status = Line::<TOPIC_BYTES>::new();
    write!(status, "{prefix}/status").ok()?;
    let mut name = Line::<40>::new();
    if announced.name.is_empty() {
        write!(name, "Zone {k}").ok()?;
    } else {
        name.write_str(announced.name.as_str()).ok()?;
    }

    let mut j = Json::new(payload);
    j.open().key("~").string(base.as_str()?);
    j.key("availability").open_array();
    j.open().key("topic").string(status.as_str()?).close();
    j.open().key("topic").string("~/state");
    j.key("value_template").string("{{ 'offline' if value_json.stale else 'online' }}").close();
    j.close_array().key("availability_mode").string("all");
    j.key("device").open().key("identifiers").open_array().string(id.as_str()?).close_array();
    j.key("name").string(name.as_str()?).key("manufacturer").string("heatbus").key("model").string("Zone");
    let version = version_text(v.c.board().fw_version);
    j.key("sw_version").string(version.as_str()?).close();
    let mut unique = Line::<72>::new();
    unique.write_str(id.as_str()?).ok()?;
    match entity {
        Entity::Climate => {
            j.key("name").null().key("unique_id").string(unique.as_str()?);
            climate(&mut j, announced);
        }
        Entity::Normal => {
            unique.write_str("_normal").ok()?;
            j.key("name").string("Normal temperature").key("unique_id").string(unique.as_str()?);
            j.key("state_topic").string("~/state").key("value_template").string("{{ value_json.normal }}");
            j.key("command_topic").string("~/normal/set");
            j.key("min").fixed(i64::from(announced.min.0), 1).key("max").fixed(i64::from(announced.max.0), 1);
            j.key("step").fixed(5, 1).key("mode").string("box");
            j.key("device_class").string("temperature").key("unit_of_measurement").string("°C");
        }
        Entity::HoldUntil => {
            unique.write_str("_hold_until").ok()?;
            j.key("name").string("Hold until").key("unique_id").string(unique.as_str()?);
            j.key("state_topic").string("~/state");
            // `None` is Home Assistant's for a sensor with no value now.
            j.key("value_template").string("{{ value_json.hold.until if value_json.hold else None }}");
            j.key("device_class").string("timestamp");
        }
        Entity::EndHold => {
            unique.write_str("_end_hold").ok()?;
            j.key("name").string("End hold").key("unique_id").string(unique.as_str()?);
            j.key("command_topic").string("~/hold/set").key("payload_press").string("end");
            j.key("icon").string("mdi:timer-off-outline");
        }
        Entity::Temperature | Entity::Humidity => {
            let (what, class, unit, field) = if entity == Entity::Temperature {
                ("temperature", "temperature", "°C", "current")
            } else {
                ("humidity", "humidity", "%", "humidity")
            };
            write!(unique, "_{what}").ok()?;
            j.key("name").string(if entity == Entity::Temperature { "Temperature" } else { "Humidity" });
            j.key("unique_id").string(unique.as_str()?);
            j.key("state_topic").string("~/state");
            let mut template = Line::<48>::new();
            write!(template, "{{{{ value_json.{field} }}}}").ok()?;
            j.key("value_template").string(template.as_str()?);
            j.key("device_class").string(class).key("unit_of_measurement").string(unit);
            j.key("state_class").string("measurement");
        }
        Entity::Co2 => {
            unique.write_str("_co2").ok()?;
            let mut state = Line::<TOPIC_BYTES>::new();
            write!(state, "{prefix}/node/").ok()?;
            path_segment(&mut state, announced.unit);
            state.write_str("/measurements").ok()?;
            j.key("name").string("CO₂").key("unique_id").string(unique.as_str()?);
            j.key("state_topic").string(state.as_str()?);
            j.key("value_template").string("{{ value_json.co2 }}");
            j.key("device_class").string("carbon_dioxide").key("unit_of_measurement").string("ppm");
            j.key("state_class").string("measurement");
        }
    }
    j.close();
    Some(j.finish()?.len())
}

/// The thermostat's own members of its discovery, in the object open in `j`.
fn climate(j: &mut Json<'_>, announced: &Announced) {
    j.key("current_temperature_topic").string("~/state");
    j.key("current_temperature_template").string("{{ value_json.current }}");
    j.key("current_humidity_topic").string("~/state");
    j.key("current_humidity_template").string("{{ value_json.humidity }}");
    j.key("temperature_state_topic").string("~/state");
    j.key("temperature_state_template").string("{{ value_json.setpoint }}");
    if announced.commands {
        j.key("temperature_command_topic").string("~/setpoint/set");
    }
    // Home Assistant wants a mode: the one there is, never changed.
    j.key("mode_state_topic").string("~/state");
    j.key("mode_state_template").string("heat");
    j.key("modes").open_array().string("heat").close_array();
    j.key("action_topic").string("~/state");
    j.key("action_template").string("{{ value_json.action }}");
    j.key("min_temp").fixed(i64::from(announced.min.0), 1).key("max_temp").fixed(i64::from(announced.max.0), 1);
    j.key("temp_step").fixed(5, 1).key("precision").fixed(1, 1).key("temperature_unit").string("C");
}

/// The registers a room unit's measurements carry, and their names.
const MEASURED: [(&str, &Reg); 7] = [
    ("temperature", &ru::TEMP_AIR),
    ("humidity", &ru::HUMIDITY),
    ("co2", &ru::CO2),
    ("voc", &ru::VOC_INDEX),
    ("nox", &ru::NOX_INDEX),
    ("pressure", &ru::PRESSURE),
    ("lux", &ru::ILLUMINANCE),
];

/// A room unit's readings.
fn measurements(v: &View<'_>, path: Path, topic: &mut Line<TOPIC_BYTES>, payload: &mut [u8]) -> Option<(usize, bool)> {
    let node = tree::at(v.ports, path);
    let _ = write!(topic, "{}/node/", v.prefix());
    path_segment(topic, path);
    let _ = topic.write_str("/measurements");
    let mut j = Json::new(payload);
    j.open().key("ts").time_or_null(v.utc_ms());
    measurement_fields(&mut j, node);
    j.close();
    Some((j.finish()?.len(), false))
}

/// A room unit's readings, as the members of an object open in `j`.
pub(crate) fn measurement_fields(j: &mut Json<'_>, node: Option<Node<'_>>) {
    for (name, reg) in MEASURED {
        j.key(name).register(reg, words(node, reg));
    }
    let sensors = node.and_then(|n| Some((n.word(ru::SENSOR_FLAGS.addr)?, n.word(ru::ERROR_FLAGS.addr)?)));
    j.key("sensors_ok");
    match sensors {
        // Low byte: fitted; high byte: healthy. A sensor not fitted is no
        // fault; one that answers and is not believed is.
        Some((flags, errors)) => j.bool(flags >> 8 == flags & 0x00FF && errors & error_flags::SENSOR_WRONG == 0),
        None => j.null(),
    };
}

/// A device's diagnostics (§13.8): its version, uptime, errors and how
/// old its copy is; a room unit's die temperature and supply too, a
/// coordinator's name where it has one.
fn diagnostics(
    v: &View<'_>,
    device: &Held,
    topic: &mut Line<TOPIC_BYTES>,
    payload: &mut [u8],
) -> Option<(usize, bool)> {
    let node = tree::at(v.ports, device.path);
    let _ = write!(topic, "{}/node/", v.prefix());
    path_segment(topic, device.path);
    let _ = topic.write_str("/diagnostics");
    let mut j = Json::new(payload);
    j.open().key("ts").time_or_null(v.utc_ms());
    j.key("type").string(kind(device));
    if device.coordinator {
        name(&mut j, v.c.config().names.of(device.path));
    }
    device_fields(&mut j, device, node);
    j.key("uptime").register(&ru::UPTIME, words(node, &ru::UPTIME));
    j.key("age").fixed_or_null(device.age_ms.map(|ms| i64::try_from(ms / 1000).unwrap_or(i64::MAX)), 0);
    j.key("stale").bool(device.stale).close();
    Some((j.finish()?.len(), false))
}

/// A coordinator's `name` as a member of an object open in `j`; none
/// where it has no name.
fn name(j: &mut Json<'_>, name: Name) {
    if !name.is_empty() {
        j.key("name").string(name.as_str());
    }
}

/// What kind of device `device` is, as its diagnostics name it.
pub(crate) const fn kind(device: &Held) -> &'static str {
    if device.coordinator { "coordinator" } else { "room_unit" }
}

/// A device's diagnostics but its kind, uptime, age and staleness (the
/// last three change as time goes), as the members of an object open in
/// `j`.
pub(crate) fn device_fields(j: &mut Json<'_>, device: &Held, node: Option<Node<'_>>) {
    let word = |reg: &Reg| node.and_then(|n| n.word(reg.addr));
    j.key("fw_version");
    match word(&ru::FW_VERSION) {
        Some(fw) => j.string(version_text(fw).as_str().unwrap_or("")),
        None => j.null(),
    };
    j.key("errors");
    flag_names(j, word(&ru::ERROR_FLAGS).unwrap_or(0));
    j.key("error_count").register(&ru::ERROR_COUNT, words(node, &ru::ERROR_COUNT));
    if !device.coordinator {
        j.key("temp_mcu").register(&ru::TEMP_MCU, words(node, &ru::TEMP_MCU));
        j.key("v_supply").register(&ru::V_SUPPLY, words(node, &ru::V_SUPPLY));
    }
}

/// The root's own diagnostics.
fn root_diagnostics(v: &View<'_>, topic: &mut Line<TOPIC_BYTES>, payload: &mut [u8]) -> Option<(usize, bool)> {
    let _ = write!(topic, "{}/node/root/diagnostics", v.prefix());
    let mut j = Json::new(payload);
    j.open().key("ts").time_or_null(v.utc_ms());
    j.key("type").string("coordinator");
    name(&mut j, v.c.config().names.own);
    root_fields(&mut j, v)?;
    j.key("uptime").int(i64::try_from(v.now_ms / 1000).unwrap_or(i64::MAX)).close();
    Some((j.finish()?.len(), false))
}

/// The root's own diagnostics but its kind and uptime, as the members of
/// an object open in `j`.
pub(crate) fn root_fields(j: &mut Json<'_>, v: &View<'_>) -> Option<()> {
    let status = v.c.network_status();
    j.key("fw_version").string(version_text(v.c.board().fw_version).as_str()?);
    j.key("errors");
    flag_names(j, v.c.errors().flags());
    j.key("wifi_rssi").fixed_or_null(status.rssi_dbm.map(i64::from), 0);
    j.key("clock").string(v.c.clock().status().name());
    Some(())
}

/// Away (§8.7): whether it runs, the temperature it has or last had, when
/// it ends, and how many rooms are still to be told, or to be told that it
/// was ended.
fn away(v: &View<'_>, topic: &mut Line<TOPIC_BYTES>, payload: &mut [u8]) -> Option<(usize, bool)> {
    let away = &v.c.config().away;
    let _ = write!(topic, "{}/away", v.prefix());
    let mut j = Json::new(payload);
    j.open().key("active").bool(away.until_utc_s().is_some());
    j.key("setpoint").fixed(away.value().0.into(), 1);
    j.key("until").time_or_null(away.until_utc_s().map(|s| u64::from(s) * 1000));
    j.key("waiting").int(away.owed().count_ones().into()).close();
    Some((j.finish()?.len(), true))
}

/// One discovery message of Away's; an empty one, which removes it, for the
/// button while no commands are taken.
fn away_discovery(
    v: &View<'_>,
    entity: AwayEntity,
    topic: &mut Line<TOPIC_BYTES>,
    payload: &mut [u8],
) -> Option<(usize, bool)> {
    let prefix = v.prefix();
    let mut id = Line::<64>::new();
    object_id(&mut id, prefix);
    id.write_str("_away").ok()?;
    let (component, suffix, name) = match entity {
        AwayEntity::Until => ("sensor", "until", "Away until"),
        AwayEntity::End => ("button", "end", "End away"),
    };
    let _ = write!(topic, "homeassistant/{component}/");
    object_id(topic, prefix);
    let _ = write!(topic, "/away_{suffix}/config");
    if entity == AwayEntity::End && v.c.config().network.mqtt_no_commands {
        return Some((0, true));
    }
    let mut base = Line::<TOPIC_BYTES>::new();
    write!(base, "{prefix}/away").ok()?;
    let mut status = Line::<TOPIC_BYTES>::new();
    write!(status, "{prefix}/status").ok()?;
    let mut unique = Line::<72>::new();
    write!(unique, "{}_{suffix}", id.as_str()?).ok()?;
    let mut j = Json::new(payload);
    j.open().key("~").string(base.as_str()?);
    j.key("availability_topic").string(status.as_str()?);
    j.key("device").open().key("identifiers").open_array().string(id.as_str()?).close_array();
    j.key("name").string("Away").key("manufacturer").string("heatbus").key("model").string("Away").close();
    j.key("name").string(name).key("unique_id").string(unique.as_str()?);
    match entity {
        AwayEntity::Until => {
            j.key("state_topic").string("~").key("device_class").string("timestamp");
            j.key("value_template").string("{{ value_json.until if value_json.active else None }}");
            j.key("json_attributes_topic").string("~");
        }
        AwayEntity::End => {
            j.key("command_topic").string("~/set").key("payload_press").string("end");
            j.key("icon").string("mdi:home-import-outline");
        }
    }
    j.close();
    Some((j.finish()?.len(), true))
}

/// The rollout page (§12.7).
fn rollout(v: &View<'_>, topic: &mut Line<TOPIC_BYTES>, payload: &mut [u8]) -> Option<(usize, bool)> {
    let r = v.c.rollout();
    let _ = write!(topic, "{}/rollout", v.prefix());
    let mut j = Json::new(payload);
    j.open().key("state").string(r.state.name()).key("version");
    if r.version == 0 {
        j.null();
    } else {
        j.string(version_text(r.version).as_str()?);
    }
    j.key("outcome").string(r.outcome.name()).key("device").string(path_text(r.device).as_str()?);
    j.key("progress").fixed_or_null(r.progress_pct.map(i64::from), 0);
    j.key("error").string(r.error.name()).close();
    Some((j.finish()?.len(), true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::coordinator::Board;
    use crate::errors::Condition;
    use crate::network::{MqttChange, Switch};
    use crate::poll::tests::{Line as Wire, bench};
    use crate::text::Text;
    use heatbus_control::levels;
    use heatbus_control::levels::Level;
    use heatbus_control::time::{DAYS_1970_TO_2000, days_from_civil};
    use heatbus_protocol::units::DeciCelsius;
    use heatbus_registers::enums::{Command as Cmd, PortMode};
    use serde_json::Value;

    const BOARD: Board = Board {
        fw_version: 0x001F,
        commands: &[Cmd::Reboot],
        ports: &[&[PortMode::RoomUnit], &[PortMode::UplinkSlave]],
        channels: 8,
    };

    /// Seconds since 2000 of 2026-12-16 14:00:00 UTC.
    fn utc_s() -> u32 {
        u32::try_from(days_from_civil(2026, 12, 16) - DAYS_1970_TO_2000).unwrap() * 86_400 + 14 * 3600
    }

    /// The root, zone 0's unit on port 1 and named, with a broker.
    fn root() -> Coordinator {
        let mut config = Config::DEFAULT;
        config.zones[0].set_unit(Path::from_hops(&[1]).unwrap());
        config.zones[0].name = Text::of("Salon").unwrap();
        config.network = config.network.with_root(1);
        config.network.mqtt_host = Text::of("broker").unwrap();
        Coordinator::new(&BOARD, config)
    }

    /// Everything due at `now`: topic, payload as JSON (`Null` for an
    /// empty one), retained.
    fn drain(p: &mut Publisher, c: &Coordinator, ports: &[Port], now: u64) -> Vec<(String, Value, bool)> {
        let mut buf = Buffers::new();
        let mut out = vec![];
        while let Some(m) = p.next(c, ports, now, &mut buf) {
            let payload = if m.payload.is_empty() || m.topic.ends_with("/status") {
                Value::String(String::from_utf8(m.payload.to_vec()).unwrap())
            } else {
                serde_json::from_slice(m.payload).unwrap_or_else(|e| panic!("{}: {e}", m.topic))
            };
            out.push((m.topic.to_string(), payload, m.retain));
            assert!(out.len() < 400, "it ends");
        }
        out
    }

    fn find<'a>(msgs: &'a [(String, Value, bool)], topic: &str) -> &'a (String, Value, bool) {
        msgs.iter().find(|(t, ..)| t == topic).unwrap_or_else(|| panic!("no {topic} in {msgs:?}"))
    }

    /// The admin page showed a change of 06:00 as "05:59" (20.12.2026):
    /// the seconds to the change, counted from now, were added to now
    /// with its seconds cut off.
    #[test]
    fn the_next_change_is_on_its_minute_whatever_the_second() {
        let mut b = bench();
        let mut config = *root().config();
        // Wednesday 16:00 to 16:30, local: 15:00 UTC in the default zone.
        config.zones[0].others[0] = Some(DeciCelsius(210));
        config.zones[0].week.set(2 * levels::HALF_HOURS_PER_DAY + 32, levels::Level::new(1).unwrap());
        let mut c = Coordinator::new(&BOARD, config);
        b.run_until(1_500);
        let mut ports = vec![Port::RoomUnit(b.poller)];
        for second in [0, 1, 40, 59] {
            c.clock_mut().set(1_500, utc_s() + second);
            c.advance(1_500, &mut ports);
            let mut p = Publisher::new();
            p.connected();
            let msgs = drain(&mut p, &c, &ports, 1_500);
            let (_, state, _) = find(&msgs, "heatbus/zone/0/state");
            assert_eq!(state["next"]["at"], "2026-12-16T15:00:00Z", "at 14:00:{second:02} UTC");
            assert_eq!(state["next"]["setpoint"].as_f64(), Some(21.0));
        }
    }

    #[test]
    fn on_connecting_the_root_announces_its_zones_and_publishes_everything_once() {
        let mut b = bench();
        let mut c = root();
        b.run_until(1_500);
        let mut ports = vec![Port::RoomUnit(b.poller)];
        c.clock_mut().set(1_500, utc_s());
        c.advance(1_500, &mut ports);

        let mut p = Publisher::new();
        p.connected();
        let msgs = drain(&mut p, &c, &ports, 1_500);
        assert_eq!(msgs[0], ("heatbus/status".into(), Value::String("online".into()), true), "online first");
        let topics: Vec<_> = msgs.iter().map(|(t, ..)| t.as_str()).collect();
        assert_eq!(
            topics[1..8],
            [
                "homeassistant/climate/heatbus/zone_0/config",
                "homeassistant/number/heatbus/zone_0_normal/config",
                "homeassistant/sensor/heatbus/zone_0_hold_until/config",
                "homeassistant/button/heatbus/zone_0_end_hold/config",
                "homeassistant/sensor/heatbus/zone_0_temperature/config",
                "homeassistant/sensor/heatbus/zone_0_humidity/config",
                "homeassistant/sensor/heatbus/zone_0_co2/config",
            ],
            "the discovery before the states"
        );
        let (_, climate, retained) = find(&msgs, "homeassistant/climate/heatbus/zone_0/config");
        assert!(retained);
        assert_eq!(climate["~"], "heatbus/zone/0");
        assert_eq!(climate["device"]["name"], "Salon");
        assert_eq!(climate["temperature_command_topic"], "~/setpoint/set");
        assert_eq!((&climate["modes"], climate.get("mode_command_topic")), (&serde_json::json!(["heat"]), None));
        assert_eq!((climate["min_temp"].as_f64(), climate["max_temp"].as_f64()), (Some(5.0), Some(30.0)));
        let (_, co2, _) = find(&msgs, "homeassistant/sensor/heatbus/zone_0_co2/config");
        assert_eq!(co2["state_topic"], "heatbus/node/1/measurements");

        let (_, state, retained) = find(&msgs, "heatbus/zone/0/state");
        assert!(retained);
        assert_eq!(state["name"], "Salon");
        assert_eq!(state.get("mode"), None, "a zone has no modes");
        assert_eq!(state["setpoint"].as_f64(), Some(20.0));
        assert_eq!(state["current"].as_f64(), Some(21.37));
        assert_eq!(state["humidity"].as_f64(), Some(45.5));
        assert_eq!((state["action"].as_str(), state["open"].as_bool()), (Some("idle"), Some(false)));
        assert_eq!((state["regulation"].as_str(), state["stale"].as_bool()), (Some("ok"), Some(false)));
        assert_eq!((state["hold"].is_null(), state["next"].is_null()), (true, true), "no hold, an empty week");
        assert!(
            msgs.iter().filter(|(t, ..)| t.contains("zone_1/") || t.contains("zone/1/")).all(|(_, v, _)| v == ""),
            "zone 1 has no unit: only cleared, where an earlier run left it"
        );

        let (_, heartbeat, retained) = find(&msgs, "heatbus/heartbeat");
        assert!(!retained);
        assert_eq!(heartbeat["ts"], "2026-12-16T14:00:00Z");
        assert_eq!((heartbeat["nodes"].as_i64(), heartbeat["healthy"].as_i64()), (Some(1), Some(1)));
        assert_eq!(find(&msgs, "heatbus/rollout").1["state"], "none");
        let (_, measured, _) = find(&msgs, "heatbus/node/1/measurements");
        assert_eq!((measured["temperature"].as_f64(), measured["co2"].is_null()), (Some(21.37), true));
        assert_eq!(find(&msgs, "heatbus/node/root/diagnostics").1["fw_version"], "0.31");
        assert_eq!(find(&msgs, "heatbus/node/1/diagnostics").1["type"], "room_unit");
        assert_eq!(find(&msgs, "heatbus/node/root/diagnostics").1.get("name"), None, "it has no name yet");

        assert_eq!(drain(&mut p, &c, &ports, 2_000), vec![], "nothing changed: nothing due");
        let later: Vec<_> = drain(&mut p, &c, &ports, 31_500).into_iter().map(|(t, ..)| t).collect();
        assert_eq!(
            later,
            ["heatbus/zone/0/state", "heatbus/heartbeat", "heatbus/node/1/measurements"],
            "30 s on: the state again, the heartbeat, the measurements"
        );
        p.rediscover();
        assert_eq!(drain(&mut p, &c, &ports, 32_000).len(), 11, "Home Assistant back: discovery and state, Away's too");
    }

    // 23.12.2026: `sensors_ok` was true only where no sensor was healthy.
    #[test]
    fn a_units_sensors_are_ok_where_every_one_it_has_is_healthy() {
        let measured_wrong = |flags: u16, wrong: bool| {
            let mut b = bench();
            b.device.set_sensor_flags(flags);
            b.device.set_condition(Condition::SensorWrong, wrong);
            let mut c = root();
            b.run_until(1_500);
            let mut ports = vec![Port::RoomUnit(b.poller)];
            c.advance(1_500, &mut ports);
            let mut p = Publisher::new();
            p.connected();
            let msgs = drain(&mut p, &c, &ports, 1_500);
            find(&msgs, "heatbus/node/1/measurements").1["sensors_ok"].as_bool()
        };
        let measured = |flags| measured_wrong(flags, false);
        assert_eq!(measured_wrong(0x0303, true), Some(false), "both answer, and one is not believed");
        assert_eq!(measured(0x0303), Some(true), "two fitted, both healthy");
        assert_eq!(measured(0x0103), Some(false), "the second fitted and not healthy");
        assert_eq!(measured(0x0003), Some(false), "none healthy");
        assert_eq!(measured(0x0000), Some(true), "none fitted: a reduced unit, no fault");
    }

    #[test]
    fn a_named_coordinators_diagnostics_say_its_name() {
        let mut b = bench();
        let mut c = root();
        c.set_board_name(&[], Path::HERE, Name::of("Cellar \"A\"").unwrap()).unwrap();
        b.run_until(1_500);
        let mut ports = vec![Port::RoomUnit(b.poller)];
        c.advance(1_500, &mut ports);
        let mut p = Publisher::new();
        p.connected();
        let msgs = drain(&mut p, &c, &ports, 1_500);
        assert_eq!(find(&msgs, "heatbus/node/root/diagnostics").1["name"], "Cellar \"A\"");
        assert_eq!(find(&msgs, "heatbus/node/1/diagnostics").1.get("name"), None, "a room unit has none");
    }

    #[test]
    fn commands_pass_to_the_coordinator_and_refusals_are_events() {
        let mut b = bench();
        let mut c = root();
        b.run_until(1_500);
        let mut ports = vec![Port::RoomUnit(b.poller)];
        c.advance(1_500, &mut ports);
        let mut p = Publisher::new();
        p.connected();
        drain(&mut p, &c, &ports, 1_500);

        // The thermostat's setpoint is the level in force, for good (§8.7).
        p.take(&mut c, &ports, "heatbus/zone/0/setpoint/set", b"22.5", false);
        let zone = &c.config().zones[0];
        assert_eq!(zone.normal, DeciCelsius(225));
        assert_eq!(zone.changed.of(Level::NORMAL).by, By::Mqtt);
        c.advance(2_000, &mut ports);
        assert_eq!(
            ports[0].room_unit_mut().unwrap().pending(2_000).bits() & heatbus_registers::bits::pending_flags::SETPOINT,
            heatbus_registers::bits::pending_flags::SETPOINT,
            "the unit's poller carries it"
        );
        p.take(&mut c, &ports, "heatbus/zone/0/normal/set", b"21", false);
        assert_eq!(c.config().zones[0].normal, DeciCelsius(210));
        p.take(&mut c, &ports, "heatbus/zone/5/setpoint/set", b"21", false);
        p.take(&mut c, &ports, "heatbus/zone/0/setpoint/set", b"warm", false);
        // As the broker sends it after a reconnection: not a new command.
        p.take(&mut c, &ports, "heatbus/zone/0/normal/set", b"18", true);
        assert_eq!(c.config().zones[0].normal, DeciCelsius(210), "what was set since stands");
        let msgs = drain(&mut p, &c, &ports, 2_000);
        let events: Vec<_> = msgs.iter().filter(|(t, ..)| t == "heatbus/events").map(|(_, v, _)| v).collect();
        assert_eq!(events.len(), 3);
        assert_eq!(events[2]["reason"], "retained");
        assert_eq!(
            (events[0]["reason"].as_str(), events[0]["topic"].as_str()),
            (Some("no_unit"), Some("heatbus/zone/5/setpoint/set"))
        );
        assert_eq!(events[1]["reason"], "invalid_payload");
        let (_, state, _) = find(&msgs, "heatbus/zone/0/state");
        assert_eq!((state["normal"].as_f64(), state.get("mode")), (Some(21.0), None), "at once; a zone has no mode");
    }

    #[test]
    fn what_follows_a_hold_of_days_is_what_the_week_has_at_its_end() {
        use crate::poll::commands::Command as UnitCommand;
        let mut b = bench();
        let mut c = root();
        // Saturday, 13:00 to 13:30; "now" is a Wednesday at 15:00 there.
        c.restore(|config| {
            let zone = &mut config.zones[0];
            zone.others[0] = Some(DeciCelsius(175));
            zone.week.set(5 * levels::HALF_HOURS_PER_DAY + 26, Level::new(1).unwrap());
        });
        b.run_until(1_500);
        let days = 3 * 86_400 - 2 * 3_600;
        b.poller.command(UnitCommand::hold_for(DeciCelsius(150), days + 600, 1_500)).unwrap();
        b.run_until(4_500);
        let mut ports = vec![Port::RoomUnit(b.poller)];
        c.clock_mut().set(4_500, utc_s());
        c.advance(4_500, &mut ports);
        let mut p = Publisher::new();
        p.connected();
        let msgs = drain(&mut p, &c, &ports, 4_500);
        let (_, state, _) = find(&msgs, "heatbus/zone/0/state");
        assert_eq!(state["hold"]["then"].as_f64(), Some(17.5), "{state}");
    }

    #[test]
    fn during_a_hold_the_thermostat_sets_the_hold_and_the_normal_temperature_is_its_own() {
        use crate::poll::commands::Command as UnitCommand;
        let mut b = bench();
        let mut c = root();
        b.run_until(1_500);
        b.poller.command(UnitCommand::hold_for(DeciCelsius(240), 3_600, 1_500)).unwrap();
        b.run_until(4_500);
        let mut ports = vec![Port::RoomUnit(b.poller)];
        c.clock_mut().set(4_500, utc_s());
        c.advance(4_500, &mut ports);
        let mut p = Publisher::new();
        p.connected();
        let msgs = drain(&mut p, &c, &ports, 4_500);
        let (_, state, _) = find(&msgs, "heatbus/zone/0/state");
        assert_eq!((state["setpoint"].as_f64(), state["normal"].as_f64()), (Some(24.0), Some(20.0)));
        assert_eq!(state["hold"]["then"].as_f64(), Some(20.0));
        let (_, normal, _) = find(&msgs, "homeassistant/number/heatbus/zone_0_normal/config");
        assert_eq!((normal["command_topic"].as_str(), normal["max"].as_f64()), (Some("~/normal/set"), Some(30.0)));
        let (_, end, _) = find(&msgs, "homeassistant/button/heatbus/zone_0_end_hold/config");
        assert_eq!((end["command_topic"].as_str(), end["payload_press"].as_str()), (Some("~/hold/set"), Some("end")));

        let unit = ports[0].room_unit_mut().unwrap();
        let left = hold::left(|addr| unit.word(addr)).unwrap();
        p.take(&mut c, &ports, "heatbus/zone/0/setpoint/set", b"23", false);
        c.advance(5_000, &mut ports);
        let carried: Vec<_> = ports[0].room_unit_mut().unwrap().commands().collect();
        assert_eq!(carried, [UnitCommand::hold_for(DeciCelsius(230), left, 5_000)], "to the end it had");
        assert_eq!(c.config().zones[0].normal, DeciCelsius(200), "the normal temperature stays");

        p.take(&mut c, &ports, "heatbus/zone/0/normal/set", b"21.5", false);
        assert_eq!(c.config().zones[0].normal, DeciCelsius(215));
        let msgs = drain(&mut p, &c, &ports, 5_000);
        assert_eq!(find(&msgs, "heatbus/zone/0/state").1["normal"].as_f64(), Some(21.5), "it shows at once");
        p.take(&mut c, &ports, "heatbus/zone/0/normal/set", b"18", true);
        assert_eq!(c.config().zones[0].normal, DeciCelsius(215), "retained: refused");
    }

    #[test]
    fn away_is_begun_changed_and_ended_on_a_topic_of_its_own_and_shown() {
        let mut b = bench();
        let mut c = root();
        b.run_until(1_500);
        let mut ports = vec![Port::RoomUnit(b.poller)];
        c.advance(1_500, &mut ports);
        let mut p = Publisher::new();
        p.connected();
        let msgs = drain(&mut p, &c, &ports, 1_500);
        let (_, off, retained) = find(&msgs, "heatbus/away");
        assert_eq!(*off, serde_json::json!({ "active": false, "setpoint": 15, "until": null, "waiting": 0 }));
        assert!(retained);
        let until = &find(&msgs, "homeassistant/sensor/heatbus/away_until/config").1;
        assert_eq!((&until["~"], &until["state_topic"]), (&"heatbus/away".into(), &"~".into()));
        let end = &find(&msgs, "homeassistant/button/heatbus/away_end/config").1;
        assert_eq!((&end["command_topic"], &end["payload_press"]), (&"~/set".into(), &"end".into()));

        let begin = br#"{"setpoint": 14.5, "minutes": 1440}"#;
        p.take(&mut c, &ports, "heatbus/away/set", begin, false);
        let msgs = drain(&mut p, &c, &ports, 1_500);
        assert_eq!(find(&msgs, "heatbus/events").1["reason"], "no_clock");
        c.clock_mut().set(1_500, utc_s());
        c.advance(1_500, &mut ports);
        p.take(&mut c, &ports, "heatbus/away/set", begin, true);
        assert_eq!(c.config().away.until_utc_s(), None, "retained: refused");
        p.take(&mut c, &ports, "heatbus/away/set", begin, false);
        c.advance(2_000, &mut ports);
        let commands = ports[0].room_unit_mut().unwrap().commands().count();
        assert_eq!(commands, 1, "on its way to the room");
        let msgs = drain(&mut p, &c, &ports, 2_000);
        let shown = serde_json::json!({
            "active": true, "setpoint": 14.5, "until": "2026-12-17T14:00:00Z", "waiting": 1
        });
        assert_eq!(find(&msgs, "heatbus/away").1, shown);
        // Without a temperature: the one it last had.
        p.take(&mut c, &ports, "heatbus/away/set", br#"{"minutes": 60}"#, false);
        assert_eq!((c.config().away.value(), c.config().away.until_utc_s()), (DeciCelsius(145), Some(utc_s() + 3_600)));
        p.take(&mut c, &ports, "heatbus/away/set", b"end", false);
        assert_eq!(c.config().away.until_utc_s(), None);
        assert_eq!(find(&drain(&mut p, &c, &ports, 2_000), "heatbus/away").1["active"], false);
    }

    #[test]
    fn with_commands_switched_off_none_is_taken_and_home_assistant_has_no_control() {
        let mut b = bench();
        let mut c = root();
        let off = MqttChange { no_commands: Some(Switch::On), ..MqttChange::default() };
        assert!(c.set_mqtt(&off));
        b.run_until(1_500);
        let ports = vec![Port::RoomUnit(b.poller)];
        c.clock_mut().set(1_500, utc_s());
        let mut p = Publisher::new();
        p.connected();
        let msgs = drain(&mut p, &c, &ports, 1_500);
        let (_, climate, _) = find(&msgs, "homeassistant/climate/heatbus/zone_0/config");
        assert_eq!(climate.get("temperature_command_topic"), None);
        assert_eq!(climate["temperature_state_topic"], "~/state");
        for control in ["number/heatbus/zone_0_normal", "button/heatbus/zone_0_end_hold", "button/heatbus/away_end"] {
            assert_eq!(find(&msgs, &format!("homeassistant/{control}/config")).1, "", "withdrawn: {control}");
        }
        assert_ne!(find(&msgs, "homeassistant/sensor/heatbus/zone_0_hold_until/config").1, "");
        // One that comes all the same.
        for (topic, payload) in [("zone/0/normal", "18"), ("zone/0/setpoint", "18"), ("away", r#"{"minutes": 60}"#)] {
            p.take(&mut c, &ports, &format!("heatbus/{topic}/set"), payload.as_bytes(), false);
            let msgs = drain(&mut p, &c, &ports, 1_500);
            assert_eq!(find(&msgs, "heatbus/events").1["reason"], "commands_off", "{topic}");
        }
        assert_eq!((c.config().zones[0].normal, c.config().away.until_utc_s()), (DeciCelsius(200), None));
        p.take(&mut c, &ports, command::HA_STATUS, b"online", false);
        assert!(!drain(&mut p, &c, &ports, 1_500).is_empty(), "Home Assistant back is no command");
    }

    #[test]
    fn a_unit_lost_is_an_event_and_a_zone_without_a_unit_is_withdrawn() {
        let mut b = bench();
        let mut c = root();
        b.run_until(1_500);
        let mut p = Publisher::new();
        p.connected();
        let ports = vec![Port::RoomUnit(b.poller)];
        drain(&mut p, &c, &ports, 1_500);
        let Some(Port::RoomUnit(poller)) = ports.into_iter().next() else { unreachable!() };
        b.poller = poller;

        b.line = Wire::Drop;
        b.run_until(20_000);
        let mut ports = vec![Port::RoomUnit(b.poller)];
        c.advance(20_000, &mut ports);
        let msgs = drain(&mut p, &c, &ports, 20_000);
        let events: Vec<_> = msgs
            .iter()
            .filter(|(t, ..)| t == "heatbus/events")
            .map(|(_, v, _)| (v["event"].as_str().unwrap(), v["device"].as_str().unwrap(), v["error"].as_str()))
            .collect();
        assert_eq!(
            events,
            [("error_raised", "root", Some("port_link")), ("device_lost", "1", None)],
            "the root's port without its unit, and the unit"
        );
        assert_eq!(find(&msgs, "heatbus/zone/0/state").1["stale"], true);

        let mut config = *c.config();
        config.zones[0].set_unit(Path::HERE);
        let c = Coordinator::new(&BOARD, config);
        let msgs = drain(&mut p, &c, &ports, 21_000);
        let cleared: Vec<_> = msgs.iter().filter(|(_, v, _)| v == "").map(|(t, ..)| t.as_str()).collect();
        assert_eq!(
            cleared,
            [
                "homeassistant/climate/heatbus/zone_0/config",
                "homeassistant/number/heatbus/zone_0_normal/config",
                "homeassistant/sensor/heatbus/zone_0_hold_until/config",
                "homeassistant/button/heatbus/zone_0_end_hold/config",
                "homeassistant/sensor/heatbus/zone_0_temperature/config",
                "homeassistant/sensor/heatbus/zone_0_humidity/config",
                "homeassistant/sensor/heatbus/zone_0_co2/config",
                "heatbus/zone/0/state",
            ]
        );
    }

    #[test]
    fn a_zone_that_lost_its_unit_while_the_broker_was_away_is_withdrawn() {
        let with_unit = root();
        let mut config = *with_unit.config();
        config.zones[0].set_unit(Path::HERE);
        let without = Coordinator::new(&BOARD, config);
        let withdrawn = |p: &mut Publisher| {
            p.connected();
            let msgs = drain(p, &without, &[], 1_000);
            let cleared = |t: &str| msgs.iter().any(|(topic, v, retained)| topic == t && v == "" && *retained);
            cleared("homeassistant/climate/heatbus/zone_0/config") && cleared("heatbus/zone/0/state")
        };
        // Since the last connection, and since the root last ran.
        let mut p = Publisher::new();
        p.connected();
        drain(&mut p, &with_unit, &[], 0);
        assert!(withdrawn(&mut p), "reconnected");
        assert!(!withdrawn(&mut p), "once");
        assert!(withdrawn(&mut Publisher::new()), "restarted");
    }

    #[test]
    fn a_zone_renamed_while_it_is_announced_is_announced_whole_by_its_new_name() {
        let mut c = root();
        let mut p = Publisher::new();
        p.connected();
        let mut buf = Buffers::new();
        let next = |p: &mut Publisher, c: &Coordinator, buf: &mut Buffers| p.next(c, &[], 0, buf).is_some();
        assert!(next(&mut p, &c, &mut buf) && next(&mut p, &c, &mut buf), "online, and the climate entity");
        c.restore(|config| config.zones[0].name = Text::of("Kuchnia").unwrap());
        let msgs = drain(&mut p, &c, &[], 0);
        let (_, climate, _) = find(&msgs, "homeassistant/climate/heatbus/zone_0/config");
        assert!(climate.to_string().contains("Kuchnia"), "{climate}");
    }

    #[test]
    fn the_longest_prefix_and_name_fit() {
        let mut config = *root().config();
        config.network.mqtt_prefix = Text::of("home-automation/heating/heatbus1").unwrap();
        config.zones[47].set_unit(Path::from_hops(&[1, 15, 15, 15, 15, 15, 15]).unwrap());
        config.zones[47].name = Text::of("Ąęłńóśźż Ąęł").unwrap();
        let c = Coordinator::new(&BOARD, config);
        let mut p = Publisher::new();
        p.connected();
        let mut buf = Buffers::new();
        let mut longest = 0;
        while let Some(m) = p.next(&c, &[], 0, &mut buf) {
            longest = longest.max(m.payload.len());
            assert!(!m.topic.is_empty());
        }
        assert!(p.announced[47].is_some(), "every message of the discovery went");
        assert!(longest > 1_000 && longest < PAYLOAD_BYTES, "{longest}");
    }

    #[test]
    fn a_change_within_its_deadband_waits_for_the_heartbeat() {
        let entry = |temperature: i16, duty: u16| [1, 200, temperature.cast_unsigned(), duty, 0];
        let shown = Shown {
            name: Name::EMPTY,
            normal: DeciCelsius(200),
            setpoint: Some(200),
            entry: entry(2137, 30),
            hold_until_ms: Some(600_000),
            next: None,
            humidity: Some(4550),
            floor: None,
            stale: false,
        };
        let within = Shown { entry: entry(2141, 31), humidity: Some(4590), hold_until_ms: Some(630_000), ..shown };
        assert!(!within.differs(&shown));
        for past in [
            Shown { entry: entry(2142, 30), ..shown },
            Shown { entry: entry(2137, 32), ..shown },
            Shown { humidity: Some(4600), ..shown },
            Shown { setpoint: Some(205), ..shown },
            Shown { normal: DeciCelsius(205), ..shown },
            Shown { hold_until_ms: None, ..shown },
            Shown { next: Some((0, DeciCelsius(180))), ..shown },
            Shown { stale: true, ..shown },
        ] {
            assert!(past.differs(&shown));
        }
    }
}
