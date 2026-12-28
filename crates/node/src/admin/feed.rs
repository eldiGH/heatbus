//! The live feed's messages (§4.9; a proposal, 20.12.2026): JSON text
//! frames, each an object whose `type` says what it is, as MQTT's payloads
//! are JSON (`crate::mqtt::json`). The first is [`hello`] when the feed
//! opens; then [`clock`] each second, and the house's own
//! (`super::watch`). The page ignores a type it does not know, so more
//! may join them.
//!
//! What the page sends is read by [`incoming`]: the control frames, and
//! its own messages, each an [`Ask`]: a room's everyday control, as MQTT
//! gives it (`crate::mqtt::command`), and carried out the same way. They
//! are flat JSON objects with a `type`, the `zone`'s number from 0, and an
//! `id` of the page's choosing, which the root's `result` repeats:
//!
//! - `setpoint`: `value` in °C, what the zone heats to now: a change for
//!   good as at the wall, or, while a hold runs, that hold at this
//!   temperature;
//! - `hold`: `value` in °C for `minutes`; `end_hold` ends the hold;
//! - `normal`: `value` in °C, the zone's normal temperature, the first of
//!   its levels;
//! - `read_week`: nothing more; its result carries the zone's week as
//!   `cells` ([`WEEK_CHARS`] characters, one a half hour, Monday 00:00
//!   first: its level's number, `0` for Normal to `7`;
//!   `heatbus_control::levels`), and `levels`, the temperatures in °C of
//!   levels 1 to 7, `null` for one not in use; Normal's is the zone's
//!   normal temperature;
//! - `week`: `cells` as `read_week` gives them, and `level_1` to
//!   `level_7`, each a temperature in °C, left out or `null` for a level
//!   not in use, whose half hours then become Normal's: the zone's whole
//!   week and its levels in one message, so a week is never half another.
//!   Nothing else edits a week but a tool on the bus (§4.9; owner,
//!   20.12.2026), and one of those that rooms share, below;
//! - `follow`: the zone follows the shared week `week`, from 0, whose
//!   shape becomes its own, or, where that is `null`, none, and keeps the
//!   week it has (§8.7, `crate::shared_weeks`). With it any of `level_1` to
//!   `level_7`, the zone's temperature for that level in °C, `null` to take
//!   it out of use; a level left out stays as it is;
//! - `zone_settings`: any of the zone's settings, as the watcher's `zone`
//!   message tells them: `min` and `max`, its limits in °C, `guard`,
//!   whether its condensation guard runs (§10.5), `guard_margin` in K and
//!   `guard_max` in °C, what a change at its wall does (§8.7): `wall_hold`,
//!   after how many seconds it goes back, 0 where it stays, and the wall's
//!   range in °C, `wall_min` and `wall_max`, 0 for the zone's own limit; what opens and
//!   closes its loops, `control` (`"room_unit"` or `"duty_cycle"`), and the
//!   `share` of the time they are open without a unit, in %; its `name`, its 24 bytes, padded with 0 bytes,
//!   in base64 ([`NAME_CHARS`] characters), as a name may hold what this
//!   flat JSON cannot; and where it is (§10.2): `unit`, its room unit's
//!   path from the root (`"2-1"`), `null` for none, which leaves any other
//!   zone that has it; `board`, the coordinator whose actuator channels are
//!   its loops' (`"root"`, `"2"`), `channels`, those, and
//!   `channels_nc` and `channels_no`, those of them whose actuators are
//!   normally closed or open whatever the house's are, all masks, bit c for
//!   channel c, which leave any other zone of that board's; and `lengths`, how long the loop on each of
//!   the message's `channels` is, the lowest channel's first, in m, 0 for
//!   unknown, in a string with a space between them (`"60 55.5"`), as this
//!   flat JSON holds no list; without it a length stays with its channel. All are set or none, as by one write on the bus;
//!   what the message leaves out stays as it is. A zone out of use is taken
//!   into use so, by a `unit` or a `name`.
//!
//! Of every room at once, with no `zone` ([`crate::away`], §8.7): `away`,
//! `value` in °C for `minutes`, begins Away, or changes the one that runs;
//! `no_clock` while the root's clock is not set; `end_away` ends it. The
//! watcher's `away` message tells it ([`away`]).
//!
//! Of the weeks that rooms share (§8.7, `crate::shared_weeks`), with no
//! `zone`, told by the watcher's `weeks` message ([`weeks`]), each by its
//! place in it, `week`, from 0: `shared_week` gives it a `name`, as a
//! zone's, and its `cells`, as in `week`, which every zone that follows it
//! takes; all 0 bytes for its name, and no `cells`, take it away, and those
//! zones keep it as their own. `read_shared_week` has its `cells` in the
//! result.
//!
//! Of the house, with no `zone`: `house_settings`, any of what every room
//! unit's glass shows, each by its value's name in the register map:
//! `language`, `clock_show`, `time_format`, `date_format`, `accent`; which
//! way its actuators work, `actuator_type`; and any of its time zone's (§8.1), each its register's number: `tz_offset`,
//! `dst_save`, `dst_start`, `dst_start_time`, `dst_end`, `dst_end_time`. The
//! watcher's `house` message tells them ([`house`]).
//!
//! Of one board's own (`crate::board`), with no `zone`: `board_settings`,
//! with the coordinator's `path` from the root (`"root"`, `"2"`) and any
//! of `port_1` to `port_15`, that port's mode by its name (`PortMode`), and
//! `min_open`, the least length of loops its manifold keeps open in m, 0
//! for none; and `name`, what the coordinator is called (`crate::names`),
//! as a zone's `name`, all 0 bytes for none: kept by the root for that
//! place in the tree and passed down, so it needs no board that answers
//! there, only no room unit; the watcher's `device` message tells it. All are taken or none. The root's own are set at once; another
//! coordinator's go down to it, `unreachable` where it does not answer and
//! `busy` while too many are on their way, and the watcher's `board`
//! message tells them once it has them. With a room unit's `path` it takes
//! the unit's calibration offsets instead, each added to what its sensor
//! reads: `cal_temp` in K, `cal_rh` in %, `cal_co2` in ppm and
//! `cal_pressure` in Pa; the watcher's `device` message tells them once the
//! unit has them. `restart`, with a device's `path`, restarts it: the root
//! once the result is out, another by a command passed down once, so a
//! device that never got it is not restarted later. `valve_test` opens or
//! closes valves by hand ([`crate::outputs`]): `open`, `true` or `false`, for
//! `minutes` from now (1 to 480, up to 8 h), either one `channel`, from 0, of
//! the coordinator at `path`, or all the loops of the room `zone`; `open`
//! `null`, with a `path` alone, ends what is tested there. `no_clock` while
//! the root's clock is not set. The watcher's `device` message tells it in
//! `channels`.
//!
//! Of the root's network (`crate::network`), told by the watcher's
//! `network` message ([`network`]):
//!
//! - `ntp`: sets the NTP server to `server`, its host's bytes in base64;
//!   an empty one takes the DHCP server's again;
//! - `try_wifi`: the root tries the Wi-Fi network `ssid` with `password`
//!   (empty for an open network), both their bytes in base64, and keeps it
//!   once a page reached it there (`crate::network::trial`); `same_wifi`
//!   where it is that network already. Done means that it leaves the
//!   present one in a moment, and this feed ends.
//!
//! - `wifi_scan`: the root searches for the networks around it
//!   (`crate::network::nearby`); once it has, the `network` message's
//!   `scans` moves;
//! - `wifi_nearby`: what the last search found, the strongest first, from
//!   the one at `place` on, in the result's `networks`, as many as fit
//!   ([`NEARBY_PAGE`]), each `[name, signal in dBm, whether open]`; none
//!   past the last.
//!
//! Of its MQTT broker (§13), told by the watcher's `mqtt` message
//! ([`mqtt`]):
//!
//! - `mqtt_settings`: sets any of `host`, `user`, `password` and `prefix`,
//!   their bytes in base64, an empty one taking the default (no host turns
//!   MQTT off); `port`, `null` for MQTT's own; `tls`; `check`, whether
//!   the broker's certificate is checked; and `commands`, whether commands
//!   are taken over MQTT. All are taken or none;
//! - `mqtt_ca`: the owner's root certificate `ca`, its DER in base64, or
//!   none where it is empty.
//!
//! And of the rollout (§12.7) and the page itself, with no `zone`:
//!
//! - `rollout_pause`: `pause`, `true` to hold the rollout, `false` to let
//!   it run, as a write of the root's `rollout_pause`;
//! - `rollout_retry`: lifts a halted rollout, as a write that changes
//!   `rollout_retry`;
//! - `layout`: sets the rooms' groups and their order (`crate::layout`) to
//!   the message's `layout`, whole as the watcher's `layout` message
//!   carries it, so it is never half another;
//! - `release_stop`: drops the release being uploaded
//!   (`crate::update::upload`), `no_upload` where there is none to drop;
//! - `release_seen`: forgets why the root did not take its last image, or
//!   went back from it, so the watcher's `update` tells it no longer.
//!
//! For a backup and its restore (`docs/notes/admin-page.md`), what was set
//! and what is at its default told apart:
//!
//! - `read_house`: the result's `set` has the house's settings that were
//!   set, under `house_settings`' names;
//! - `read_zone`: the first zone from `zone` on of which anything is set:
//!   its number as `zone`, `null` where there is none; its `name`; whether
//!   it has a `week`; and in `set`, under `zone_settings`' names, what was
//!   set;
//! - `read_network`: `root`, whether it was set to be the root, `null`
//!   where that was not set, `wifi`, `ntp` and `frame`, the origins that may
//!   frame this page, empty where not set;
//! - `read_mqtt`: `host`, `user` and `prefix`, empty where not set, `port`,
//!   `tls`, `check` and `commands`, `null` where not set. No password is ever told;
//! - `read_ca`: the bytes of the owner's root certificate for the broker
//!   from `place` on, as many as fit ([`CA_PAGE`]), in `ca` in base64; none
//!   past its end.
//!
//! What takes a setting back to its default: `"default"` for any value of
//! `zone_settings`, `house_settings` and `board_settings` (`unit` and
//! `board` too, which are then taken from the coordinator below that has
//! them; for `loops` it is `null`), `null` for `mqtt_settings`' `tls`, `check` and `commands`, and an empty
//! text. `admin_frame` sets `frame`, its bytes in base64, as the others.
//!
//! What sets something may carry `"dry":true`: the root then answers
//! whether it would take the message, and changes nothing, so a restore can
//! have the whole file checked before the first change. Any other ask is
//! refused with it.
//!
//! The answer is [`carry_out`]'s `{"type":"result","id":…,"error":…}`,
//! `error` `null` where it was done, else why not, a
//! [`Refused`]'s name (`unknown_topic` for a type the root does not
//! know). Done means taken: what it changed comes with the zone's next
//! message, once the room unit has it. A message without an `id` cannot be
//! answered and is dropped.
//!
//! An [`Ask`] is kept small, as the firmware's task holds it across a
//! send: a week's cells, a layout and settings are read from the message
//! itself when it is carried out.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use heatbus_control::levels::{HALF_HOURS, LEVELS, Level, Others, Week};
use heatbus_protocol::Exception;
use heatbus_protocol::path::{MAX_HOPS, Path};
use heatbus_registers::bits::network_set;
use heatbus_registers::enums::NtpSource;
use heatbus_registers::{Kind, Reg, Release, coordinator as co, na, room_unit as ru};

use crate::baseline::ZoneCommand;
use crate::board::{self, BoardSetting};
use crate::changed::{By, Changes};
use crate::clock::UNIX_2000_S;
use crate::config::{Actuators, CHANNELS, DRIVE, House, Ports, ZONES, Zone};
use crate::coordinator::Coordinator;
use crate::layout::{self, Layout};
use crate::mqtt::command::{self, Command, Refused, field};
use crate::mqtt::json::Json;
use crate::mqtt::publish::{self, View};
use crate::name::{NAME_BYTES, Name};
use crate::network::ca::{CA_BYTES, Ca};
use crate::network::nearby::Nearby;
use crate::network::trial::Trial;
use crate::network::{
    FRAME_BYTES, MQTT_BYTES, MqttChange, NTP_BYTES, Network, PASSWORD_BYTES, PREFIX_BYTES, SSID_BYTES, Status, Switch,
    Wifi,
};
use crate::outputs::{TEST_MAX_S, Tested, ValveTest};
use crate::owed::Owed;
use crate::poll::Port;
use crate::shared_weeks::{LevelChanges, SharedWeek, WEEKS};
use crate::stored::Set;
use crate::text::Text;
use crate::update::Receiver;

use super::session::Session;
use super::websocket::{Close, Frame, Opcode};

/// The longest message the root sends: a zone with the longest name, a hold,
/// a next change and a loop on each of a board's channels is the longest (`watch`'s
/// `the_longest_zone_and_device_fit`), then a coordinator with every
/// channel a board can have, every error flag and the longest path.
pub const MAX_MESSAGE: usize = 1040;

/// The longest message the page sends: the owner's root certificate for the
/// MQTT broker, its base64 and what is around it. The platform's buffer
/// holds it with its frame's header.
pub const MAX_ASK: usize = CA_CHARS + 64;

/// The most characters of a certificate in base64.
const CA_CHARS: usize = CA_BYTES.div_ceil(3) * 4;

/// A week's characters in a message: one a half hour, its level's number.
pub const WEEK_CHARS: usize = HALF_HOURS;
/// The members of a `week` message that carry the levels beside Normal.
const LEVEL_KEYS: [&str; LEVELS - 1] = ["level_1", "level_2", "level_3", "level_4", "level_5", "level_6", "level_7"];

/// A layout's characters in a message: its bytes in base64, with no
/// padding to take.
pub const LAYOUT_CHARS: usize = layout::BYTES / 3 * 4;
const _: () = assert!(layout::BYTES.is_multiple_of(3), "a layout's base64 has no padding");

/// A name's characters in a message: its bytes in base64, with no padding
/// to take.
pub const NAME_CHARS: usize = NAME_BYTES / 3 * 4;
const _: () = assert!(NAME_BYTES.is_multiple_of(3), "a name's base64 has no padding");

/// A setting the page may change: its member in the message, and the
/// register it is.
type Setting = (&'static str, &'static Reg);

/// A zone's, in `zone_settings`; the others, which are no plain number, are
/// [`places_in`]'s.
const ZONE_SETTINGS: [Setting; 14] = [
    ("min", &co::SETPOINT_MIN),
    ("max", &co::SETPOINT_MAX),
    ("guard", &co::CONDENSATION_GUARD),
    ("guard_margin", &co::CONDENSATION_MARGIN),
    ("guard_max", &co::CONDENSATION_MAX),
    ("wall_hold", &co::OVERRIDE_DURATION),
    ("wall_min", &co::WALL_MIN),
    ("wall_max", &co::WALL_MAX),
    ("normal", &co::NORMAL_SETPOINT),
    ("control", &co::ZONE_CONTROL),
    ("share", &co::ZONE_DUTY),
    ("channels", &co::ZONE_CHANNELS),
    ("channels_nc", &co::ZONE_CHANNELS_NC),
    ("channels_no", &co::ZONE_CHANNELS_NO),
];

/// The house's, in `house_settings`.
const HOUSE_SETTINGS: [Setting; 12] = [
    ("language", &co::LANGUAGE),
    ("clock_show", &co::CLOCK_SHOW),
    ("time_format", &co::TIME_FORMAT),
    ("date_format", &co::DATE_FORMAT),
    ("accent", &co::ACCENT),
    ("actuator_type", &co::ACTUATOR_TYPE),
    ("tz_offset", &co::TZ_OFFSET),
    ("dst_save", &co::DST_SAVE),
    ("dst_start", &co::DST_START),
    ("dst_start_time", &co::DST_START_TIME),
    ("dst_end", &co::DST_END),
    ("dst_end_time", &co::DST_END_TIME),
];

/// What every room unit's glass shows (§9.5), which way the house's
/// actuators work (§6.2) and its time zone (§8.1): the message `house`, sent as the feed opens and when it changes.
pub fn house<'a>(out: &'a mut [u8], house: &House) -> Option<&'a [u8]> {
    let glass = &house.appearance;
    let mut json = Json::new(out);
    json.open().key("type").string("house");
    json.key("language").string(glass.language.name()).key("clock_show").string(glass.clock_show.name());
    json.key("time_format").string(glass.time_format.name()).key("date_format").string(glass.date_format.name());
    json.key("accent").string(glass.accent.name());
    json.key("actuator_type").string(house.actuator_type().name());
    let [offset, save, start, start_time, end, end_time] = house.time_zone_words();
    json.key("tz_offset").int(offset.cast_signed().into()).key("dst_save").int(save.into());
    json.key("dst_start").int(start.into()).key("dst_start_time").int(start_time.into());
    json.key("dst_end").int(end.into()).key("dst_end_time").int(end_time.into()).close();
    json.finish()
}

/// The rooms' groups and their order, whole, as the page sends it back: the
/// message `layout`, sent as the feed opens and when it changes.
pub fn layout<'a>(out: &'a mut [u8], layout: &Layout) -> Option<&'a [u8]> {
    let mut text = [0; LAYOUT_CHARS];
    let n = STANDARD.encode_slice(layout.bytes(), &mut text).ok()?;
    let mut json = Json::new(out);
    json.open().key("type").string("layout").key("layout").string(core::str::from_utf8(text.get(..n)?).ok()?).close();
    json.finish()
}

/// The weeks that rooms share (§8.7, [`crate::shared_weeks`]): the message
/// `weeks`, sent as the feed opens and when it changes. In `weeks`, an entry
/// for each there can be, `null` where there is none, else its `name`, the
/// `shape`, a number that moves whenever its shape changes, which is then
/// read again (`read_shared_week`), and `rooms`, the numbers of the zones
/// that follow it.
pub fn weeks<'a>(out: &'a mut [u8], c: &Coordinator) -> Option<&'a [u8]> {
    let shared = &c.config().shared_weeks;
    let mut json = Json::new(out);
    json.open().key("type").string("weeks").key("weeks").open_array();
    for i in 0..WEEKS {
        let Some(week) = shared.get(i) else {
            json.null();
            continue;
        };
        json.open().key("name").string(week.name.as_str()).key("shape").int(c.shape_version(i).into());
        json.key("rooms").open_array();
        for k in shared.zones(i) {
            json.int(i64::try_from(k).ok()?);
        }
        json.close_array().close();
    }
    json.close_array().close();
    json.finish()
}

/// The root's network: the message `network`, sent as the feed opens and
/// when it changes. `wifi`, the network set (`null` for none), and `open`,
/// whether it has no password; `state`, a `WifiState`'s name, and the
/// `address` it gave; `ntp`, the NTP server set (`null` for none),
/// `ntp_source`, an `NtpSource`'s name, and `ntp_address`, of the last one
/// asked; `scans`, which moves with every search for the networks around;
/// `trying`, whether another network is on trial; and `tried`, the last network tried from the page since the root
/// started, its name as `wifi` and its `outcome`, else `null`. No password
/// is ever told, only that there is one.
pub fn network<'a>(
    out: &'a mut [u8],
    set: &Network,
    status: &Status,
    trial: &Trial,
    nearby: &Nearby,
) -> Option<&'a [u8]> {
    let text_or_null = |json: &mut Json<'_>, text: Option<&str>| {
        match text {
            Some(text) => json.string(text),
            None => json.null(),
        };
    };
    let address_or_null = |json: &mut Json<'_>, address: Option<[u8; 4]>| {
        text_or_null(json, address.map(publish::address_text).as_ref().and_then(|line| line.as_str()));
    };
    let wifi = set.wifi();
    let mut json = Json::new(out);
    json.open().key("type").string("network").key("wifi");
    text_or_null(&mut json, wifi.as_ref().map(|w| w.ssid.as_str()));
    json.key("open").bool(wifi.is_some_and(|w| w.password.is_empty()));
    json.key("state").string(status.wifi.name()).key("address");
    address_or_null(&mut json, status.address);
    json.key("ntp");
    text_or_null(&mut json, set.ntp_setting());
    let asked = status.ntp_server;
    json.key("ntp_source").string(asked.map_or(NtpSource::None, |(source, _)| source).name()).key("ntp_address");
    address_or_null(&mut json, asked.map(|(_, address)| address));
    json.key("scans").int(nearby.scans().into()).key("trying").bool(trial.running()).key("tried");
    match trial.last() {
        Some((ssid, outcome)) => {
            json.open().key("wifi").string(ssid.as_str()).key("outcome").string(outcome.name()).close();
        }
        None => {
            json.null();
        }
    }
    json.close();
    json.finish()
}

/// The root's MQTT broker (§13): the message `mqtt`, sent as the feed opens
/// and when it changes. `host`, the broker set (`null` for none: MQTT is
/// off); `port`, the one set (`null` for MQTT's own); `tls`; `check`,
/// whether its certificate is checked; `commands`, whether commands are
/// taken from it; `ca`, whether the owner's own root
/// is trusted too; `user` (`null` for none); `password`, whether one is
/// set, never which; `prefix`, the topics'; `state`, an `MqttState`'s name;
/// and `failed`, why the last try did not get online, kept while the next is made, else
/// `null`.
pub fn mqtt<'a>(out: &'a mut [u8], set: &Network, status: &Status) -> Option<&'a [u8]> {
    let mut json = Json::new(out);
    json.open().key("type").string("mqtt");
    for (key, text) in [("host", &set.mqtt_host), ("user", &set.mqtt_user)] {
        json.key(key);
        if text.is_empty() {
            json.null()
        } else {
            json.string(text.as_str())
        };
    }
    json.key("port").fixed_or_null((set.mqtt_port != 0).then(|| set.mqtt_port.into()), 0);
    json.key("tls").bool(set.mqtt_tls).key("check").bool(!set.mqtt_tls_insecure);
    json.key("commands").bool(!set.mqtt_no_commands);
    json.key("ca").bool(!set.mqtt_ca.is_empty()).key("password").bool(set.has_mqtt_password());
    json.key("prefix").string(set.prefix()).key("state").string(status.mqtt.name()).key("failed");
    match status.mqtt_failed {
        Some(why) => json.string(why.name()),
        None => json.null(),
    };
    json.close();
    json.finish()
}

/// Away (§8.7, [`crate::away`]) as `v` shows it: the message `away`, sent
/// as the feed opens and when it changes. `value`, the temperature in °C it
/// runs at, or last did, 15.0 before the first; `until` when it runs, `null`
/// where it does not; `rooms`, the numbers of the zones that follow it; and
/// `waiting`, of those not known to have it yet, or, where it was ended,
/// not known to be rid of it: their units do not answer, or were asked a
/// moment ago.
pub(super) fn away<'a>(out: &'a mut [u8], v: &View<'_>) -> Option<&'a [u8]> {
    let away = &v.c.config().away;
    let mut json = Json::new(out);
    json.open().key("type").string("away").key("value").fixed(away.value().0.into(), 1);
    json.key("until").time_or_null(away.until_utc_s().map(|s| u64::from(s) * 1000));
    for (key, zones) in [("rooms", v.c.away_rooms(v.ports)), ("waiting", away.owed())] {
        json.key(key).open_array();
        for k in (0..ZONES).filter(|k| zones & 1 << k != 0) {
            json.int(i64::try_from(k).ok()?);
        }
        json.close_array();
    }
    json.close();
    json.finish()
}

/// The certificate the page is served under: the message `certificate`,
/// sent as the feed opens and when it changes. `own`, whether it is the
/// owner's own (`super::certificate`) rather than the root's, self-signed;
/// then the `names` it is for, with a space between, how many `more` there
/// are, and `until` when, else `null`; `fingerprint`, its SHA-256 in hex,
/// `null` while there is none.
pub fn certificate<'a>(out: &'a mut [u8], status: &Status) -> Option<&'a [u8]> {
    let own = status.certificate;
    let mut json = Json::new(out);
    json.open().key("type").string("certificate").key("own").bool(own.is_some()).key("names");
    match &own {
        Some(own) => json.string(own.names.as_str()),
        None => json.null(),
    };
    json.key("more").int(own.map_or(0, |own| own.more).into());
    let until = own.map(|own| own.until.saturating_sub(UNIX_2000_S.cast_unsigned()).saturating_mul(1000));
    json.key("until").time_or_null(until).key("fingerprint");
    match status.fingerprint {
        Some(fingerprint) => {
            let digit = |nibble: u8| if nibble < 10 { b'0' + nibble } else { b'a' + nibble - 10 };
            let mut hex = [0; 64];
            for (pair, byte) in hex.chunks_exact_mut(2).zip(fingerprint) {
                pair.copy_from_slice(&[digit(byte >> 4), digit(byte & 0xF)]);
            }
            json.string(core::str::from_utf8(&hex).ok()?)
        }
        None => json.null(),
    };
    json.close();
    json.finish()
}

/// The first message: the firmware (`fw_version`, `major.minor`), the
/// protocol it speaks, when the session's login was, and which `page` the
/// server serves now: the paths of the scripts and styles its entry names,
/// sorted, a space between two; `None` where it serves none. A page left
/// open over an update sees by it that it is not that one any more.
pub fn hello<'a>(
    out: &'a mut [u8],
    fw_version: u16,
    protocol_version: u16,
    session: &Session,
    page: Option<&str>,
) -> Option<&'a [u8]> {
    let mut json = Json::new(out);
    let release = Release(fw_version);
    let [p_major, p_minor] = protocol_version.to_be_bytes();
    json.open().key("type").string("hello");
    json.key("firmware").open_array().int(release.major().into()).int(release.minor().into()).close_array();
    json.key("protocol").open_array().int(p_major.into()).int(p_minor.into()).close_array();
    json.key("login").time(session.login_s.saturating_sub(UNIX_2000_S.cast_unsigned()).saturating_mul(1000));
    json.key("page");
    match page {
        Some(page) => json.string(page),
        None => json.null(),
    };
    json.close();
    json.finish()
}

/// The coordinator's clock: its time in UTC, `utc_ms` since 2000-01-01
/// 00:00 as the clock keeps it, `null` while it is not set; and `down`,
/// whether something set is still on its way down the tree
/// ([`Coordinator::down_pending`]). It goes with the clock because that is
/// sent every second whatever changed: the first one after an ask's result
/// with `down` false says that the bottom of the tree holds what was asked,
/// also where that took less than a second.
pub fn clock(out: &mut [u8], utc_ms: Option<u64>, down: bool) -> Option<&[u8]> {
    let mut json = Json::new(out);
    json.open().key("type").string("clock").key("utc").time_or_null(utc_ms).key("down").bool(down).close();
    json.finish()
}

/// What to do with a frame the page sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Incoming {
    /// Nothing: a pong, or a message that cannot be answered.
    Nothing,
    /// Carry it out and send its result ([`carry_out`]).
    Ask(Ask),
    /// Send a pong with the ping's payload (the frame's).
    Pong,
    /// Send a close frame with this code and end the connection.
    Close(Close),
}

/// What to do with `frame`, its payload in `buf`.
pub fn incoming(frame: &Frame, buf: &[u8]) -> Incoming {
    let payload = buf.get(frame.payload.0..frame.payload.1).unwrap_or_default();
    match frame.opcode {
        Opcode::Ping => Incoming::Pong,
        // Answered with a close, as RFC 6455 §5.5.1 asks; any code, or none, ends it.
        Opcode::Close => Incoming::Close(Close::Normal),
        Opcode::Text if core::str::from_utf8(payload).is_err() => Incoming::Close(Close::InvalidText),
        Opcode::Text => core::str::from_utf8(payload).ok().and_then(ask).map_or(Incoming::Nothing, Incoming::Ask),
        Opcode::Pong => Incoming::Nothing,
    }
}

/// What the page asks for in one message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Ask {
    /// The page's number for it, which the result repeats.
    pub id: u32,
    /// What it asks for, or why that cannot be.
    pub asked: Result<Asked, Refused>,
    /// Whether only to say if it would be taken.
    pub dry: bool,
}

/// What a message asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Asked {
    /// A zone's everyday control, MQTT's command.
    Command(Command),
    /// Zone `k`'s week, in the result.
    ReadWeek(usize),
    /// Zone `k`'s week set to the message's `cells`.
    Week(usize),
    /// Zone `k` following the message's shared week, or none, with the
    /// levels it has.
    Follow(usize),
    /// Those of zone `k`'s levels beside Normal that the message has,
    /// whatever week the zone has.
    Levels(usize),
    /// Shared week `i`'s shape, in the result.
    ReadSharedWeek(usize),
    /// Shared week `i` set to the message's name and shape.
    SharedWeek(usize),
    /// The rollout held, or let run.
    PauseRollout(bool),
    /// A halted rollout lifted.
    RetryRollout,
    /// The release being uploaded dropped.
    StopRelease,
    /// Why the root's last image failed forgotten.
    DismissRelease,
    /// The rooms' layout set to the message's `layout`.
    Layout,
    /// Zone `k`'s settings set to those the message has.
    ZoneSettings(usize),
    /// The house's settings set to those the message has.
    HouseSettings,
    /// One board's own settings set to those the message has.
    BoardSettings,
    /// The device at the message's `path` restarted.
    Restart,
    /// Valves tested by hand: a channel's, or a room's.
    ValveTest,
    /// The NTP server set to the message's `server`.
    Ntp,
    /// The MQTT broker's settings set to those the message has.
    MqttSettings,
    /// The owner's root certificate for it set to the message's.
    MqttCa,
    /// The message's Wi-Fi network tried.
    TryWifi,
    /// The networks around searched for.
    ScanWifi,
    /// Those found, from this place on, in the result.
    Nearby(usize),
    /// The origins that may frame the page set to the message's `frame`.
    AdminFrame,
    /// What was set of the house's settings, in the result.
    ReadHouse,
    /// What was set of the first zone from this one on that has anything
    /// set, in the result.
    ReadZone(usize),
    /// What was set of the root's network, in the result.
    ReadNetwork,
    /// What was set of the MQTT broker, in the result.
    ReadMqtt,
    /// The owner's root certificate for it from this byte on, in the result.
    ReadCa(usize),
}

/// What the message `text` asks; `None` where it has no `id`.
fn ask(text: &str) -> Option<Ask> {
    let text = text.trim();
    let id = field(text, "id")?.parse().ok()?;
    let (asked, dry) = match field(text, "dry") {
        None | Some("false") => (asked(text), false),
        Some("true") => (asked(text), true),
        Some(_) => (Err(Refused::Payload), false),
    };
    Some(Ask { id, asked, dry })
}

/// The string member `key` of the flat JSON object `text`.
fn string<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    field(text, key).and_then(|v| v.strip_prefix('"')?.strip_suffix('"'))
}

/// The levels beside Normal and the week in the message `text`, white
/// space around it or not, as [`ask`] reads it: its `cells`, every one a
/// level's number, and each level given a temperature in the absolute
/// range.
fn week(text: &str) -> Option<(Others, Week)> {
    let text = text.trim();
    let week = cells_in(text)?;
    Some((levels_in(text)?.map(Option::flatten), week))
}

/// The `cells` of the message `text`.
fn cells_in(text: &str) -> Option<Week> {
    let cells = string(text, "cells").filter(|cells| cells.len() == WEEK_CHARS)?;
    let mut week = Week::NORMAL;
    for (half_hour, cell) in cells.bytes().enumerate() {
        week.set(half_hour, Level::new(cell.checked_sub(b'0')?)?);
    }
    Some(week)
}

/// The levels beside Normal that the message `text` has, each a
/// temperature, or `null` for one not in use.
fn levels_in(text: &str) -> Option<LevelChanges> {
    let mut levels = [None; LEVELS - 1];
    for (level, key) in levels.iter_mut().zip(LEVEL_KEYS) {
        *level = match field(text, key) {
            None => None,
            Some("null") => Some(None),
            Some(value) => Some(Some(command::setpoint(value).ok()?)),
        };
    }
    Some(levels)
}

/// What the `levels` message `text` asks: the levels it has, at least one.
fn some_levels_in(text: &str) -> Option<LevelChanges> {
    levels_in(text.trim()).filter(|levels| levels.iter().any(Option::is_some))
}

/// The shared week that `value` numbers, if there can be one.
fn shared_place(value: &str) -> Option<usize> {
    value.parse().ok().filter(|&i| i < WEEKS)
}

/// What the `follow` message `text` asks: the shared week, `None` for none,
/// and the zone's levels.
fn follow_in(text: &str) -> Option<(Option<usize>, LevelChanges)> {
    let text = text.trim();
    let week = match field(text, "week")? {
        "null" => None,
        value => Some(shared_place(value)?),
    };
    Some((week, levels_in(text)?))
}

/// The week in the `shared_week` message `text`: its name and its cells,
/// [`SharedWeek::NONE`] where it has neither.
fn shared_week_in(text: &str) -> Option<SharedWeek> {
    let text = text.trim();
    let name = name_of(field(text, "name")?)?;
    if name.is_empty() {
        return field(text, "cells").is_none().then_some(SharedWeek::NONE);
    }
    Some(SharedWeek { name, week: cells_in(text)? })
}

/// The layout in the message `text`, as [`week`] reads its week: every
/// name and place valid.
fn layout_in(text: &str) -> Option<Layout> {
    let mut bytes = [0; layout::BYTES];
    let chars = string(text.trim(), "layout").filter(|chars| chars.len() == LAYOUT_CHARS)?;
    let n = STANDARD.decode_slice(chars, &mut bytes).ok()?;
    (n == layout::BYTES).then(|| Layout::from_bytes(&bytes))?
}

/// A room unit's own settings in a message and on the feed, each with its
/// register there: its calibration offsets (`crate::board::UNIT_SETTINGS`).
pub(super) const UNIT_SETTINGS: [Setting; board::UNIT_SETTINGS.len()] = [
    ("cal_temp", &ru::CAL_TEMP_OFFSET),
    ("cal_rh", &ru::CAL_RH_OFFSET),
    ("cal_co2", &ru::CAL_CO2_OFFSET),
    ("cal_pressure", &ru::CAL_PRESSURE_OFFSET),
];

/// One board's own settings in a message, each with its register there: a
/// coordinator's, then a room unit's.
const BOARD_SETTINGS: [Setting; board::SETTINGS + UNIT_SETTINGS.len()] = {
    let mut all = [("min_open", &co::MIN_OPEN_LENGTH); board::SETTINGS + UNIT_SETTINGS.len()];
    let mut u = 0;
    while u < UNIT_SETTINGS.len() {
        all[board::SETTINGS + u] = UNIT_SETTINGS[u];
        u += 1;
    }
    let names = [
        "port_1", "port_2", "port_3", "port_4", "port_5", "port_6", "port_7", "port_8", "port_9", "port_10", "port_11",
        "port_12", "port_13", "port_14", "port_15",
    ];
    let mut i = 0;
    while i < names.len() {
        all[i] = (names[i], Ports::SETTINGS[i]);
        i += 1;
    }
    all
};

/// A value that takes a setting back to its default.
const DEFAULT: &str = "\"default\"";

/// The registers that the message `text` sets of `settings`, each with its
/// raw bits; an error for one whose value its register has not. A value is
/// read as `Reg::parse` reads it, so an enum's number is taken as its name is,
/// `true` and `false` are 1 and 0 for any register, and `"default"` is the
/// "not available" value, which takes the setting back to its default.
fn settings_in<'a>(
    text: &'a str,
    settings: &'a [Setting],
) -> impl Iterator<Item = Result<(&'static Reg, u32), Exception>> + Clone + 'a {
    let text = text.trim();
    settings.iter().filter_map(move |&(key, reg)| {
        let value = field(text, key)?;
        let bits = match value {
            "true" => Some(1),
            "false" => Some(0),
            DEFAULT => return Some(reg.na.map(|bits| (reg, bits)).ok_or(Exception::IllegalDataValue)),
            _ => reg.parse(value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value)).ok(),
        };
        // "Not available" would reset the setting, which only `DEFAULT` asks for.
        Some(bits.filter(|&bits| reg.na != Some(bits)).map(|bits| (reg, bits)).ok_or(Exception::IllegalDataValue))
    })
}

/// The path from the root that the JSON string `value` writes as the feed
/// does: `"root"`, `"2-1"`.
fn path_of(value: &str) -> Option<Path> {
    let text = value.strip_prefix('"')?.strip_suffix('"')?;
    if text == "root" {
        return Some(Path::HERE);
    }
    let mut hops = [0; MAX_HOPS];
    let mut n = 0;
    for hop in text.split('-') {
        // `parse` would take "+1" and "01" too.
        if !hop.starts_with(|first| matches!(first, '1'..='9')) {
            return None;
        }
        *hops.get_mut(n)? = hop.parse().ok()?;
        n += 1;
    }
    Path::from_hops(hops.get(..n)?).ok()
}

/// Where the message `text` puts a zone, as [`settings_in`] gives its
/// settings: its `unit`, its `board` and its loops' `lengths`.
fn places_in(text: &str) -> impl Iterator<Item = Result<(&'static Reg, u32), Exception>> {
    let text = text.trim();
    // A path of eight hops 15 is `zone_unit`'s and `zone_board`'s "not available" value, a reset.
    let raw = |path: Path| Some(path.raw()).filter(|&bits| bits != na::U32);
    // `None` for a member the message has not; its bits where they are valid.
    let unit = field(text, "unit").map(|value| match value {
        DEFAULT => Some(na::U32),
        "null" => Some(Path::HERE.raw()),
        _ => path_of(value).filter(|unit| !unit.is_here()).and_then(raw),
    });
    let board = field(text, "board").map(|value| match value {
        DEFAULT => Some(na::U32),
        _ => path_of(value).and_then(raw),
    });
    let invalid = Exception::IllegalDataValue;
    let lengths = match field(text, "lengths").map(|value| lengths_of(text, value)) {
        Some(Some(lengths)) => lengths.map(|length| length.map(Ok)),
        Some(None) => core::array::from_fn(|ch| (ch == 0).then_some(Err(invalid))),
        None => [None; CHANNELS],
    };
    [(&co::ZONE_UNIT, unit), (&co::ZONE_BOARD, board)]
        .into_iter()
        .filter_map(move |(reg, bits)| Some(bits?.map(|bits| (reg, bits)).ok_or(invalid)))
        .chain(lengths.into_iter().flatten())
}

/// The lengths that `value`, the `lengths` of the message `text`, gives its
/// `channels`, as many as those, each with its register.
fn lengths_of(text: &str, value: &str) -> Option<[Option<(&'static Reg, u32)>; CHANNELS]> {
    let channels = co::ZONE_CHANNELS.parse(field(text, "channels")?).ok()?;
    let mut lengths = value.strip_prefix('"')?.strip_suffix('"')?.split(' ').filter(|length| !length.is_empty());
    let mut all = [None; CHANNELS];
    for (addr, length) in (co::ZONE_LENGTH_0.addr..).zip(&mut all).enumerate().filter_map(|(ch, entry)| {
        // Those of the message's channels alone.
        (channels & 1 << ch != 0).then_some(entry)
    }) {
        let reg = co::BLOCK.at(addr)?;
        *length = Some((reg, reg.parse(lengths.next()?).ok()?));
    }
    lengths.next().is_none().then_some(all)
}

/// `actuators` as a zone's messages carry them, members of the object open
/// in `json`: `board`, `channels`, `channels_nc`, `channels_no`, and `lengths`, in m by
/// channel, the lowest first, `null` for one unknown.
pub(super) fn actuators(json: &mut Json<'_>, actuators: &Actuators) -> Option<()> {
    json.key("board").string(publish::path_text(actuators.board).as_str()?);
    json.key("channels").int(actuators.channels.into());
    json.key("channels_nc").int(actuators.nc.into()).key("channels_no").int(actuators.no.into());
    json.key("lengths").open_array();
    for (ch, &length) in actuators.lengths_dm.iter().enumerate() {
        if actuators.channels & 1 << ch != 0 {
            json.fixed_or_null((length > 0).then_some(length.into()), 1);
        }
    }
    json.close_array();
    Some(())
}

/// The name written as `chars`, a JSON string, in a message.
fn name_of(chars: &str) -> Option<Name> {
    let mut bytes = [0; NAME_BYTES];
    let chars = chars.strip_prefix('"')?.strip_suffix('"').filter(|chars| chars.len() == NAME_CHARS)?;
    let n = STANDARD.decode_slice(chars, &mut bytes).ok()?;
    (n == NAME_BYTES).then(|| Name::from_bytes(&bytes))?
}

/// The text of the member `key` of `message`, its bytes in base64.
fn text_in<const N: usize>(message: &[u8], key: &str) -> Option<Text<N>> {
    let chars = string(core::str::from_utf8(message).ok()?.trim(), key)?;
    // The decoder wants room for whole groups of three.
    let mut bytes = [0; TEXT_BYTES + 2];
    let n = STANDARD.decode_slice(chars, &mut bytes).ok()?;
    let text = bytes.get(..N).filter(|_| n <= N)?;
    Text::from_bytes(text)
}

/// The most networks one result carries: with the longest names it still
/// fits [`MAX_MESSAGE`].
const NEARBY_PAGE: usize = 6;

/// What a result carries where the ask was done.
enum Answer {
    /// Nothing more.
    Done,
    /// Zone `k`'s week.
    Week(usize),
    /// Shared week `i`'s shape.
    SharedWeek(usize),
    /// Networks around the root, from this place on.
    Nearby(usize),
    /// What was set of the house's settings.
    House,
    /// What was set of the first zone from this one on that has any.
    Zone(usize),
    /// What was set of the root's network.
    Network,
    /// What was set of the MQTT broker.
    Mqtt,
    /// The certificate for it, from this byte on.
    Ca(usize),
}

/// The most bytes of a certificate one result carries, a whole number of
/// base64's groups: with the rest of the result they fit [`MAX_MESSAGE`].
const CA_PAGE: usize = 480;
const _: () = assert!(CA_PAGE.is_multiple_of(3) && CA_PAGE / 3 * 4 + 64 <= MAX_MESSAGE, "a page of a certificate fits");

/// Those of `settings` that `set` has, each under its name in the page's
/// messages with its value in `words`: a number in its unit, an enum's
/// value by its name. `regs` are the registers `words` are of and `set`
/// counts.
fn what_was_set(json: &mut Json<'_>, settings: &[Setting], regs: &[&Reg], words: &[u16], set: Set) {
    for &(key, reg) in settings {
        let place = regs.iter().position(|r| r.addr == reg.addr).filter(|&i| set.contains(i));
        let Some(&word) = place.and_then(|i| words.get(i)) else { continue };
        json.key(key);
        match reg.kind {
            Kind::Enum(def) if let Some(name) = def.name_of(word) => json.string(name),
            _ => json.register(reg, [Some(word), None]),
        };
    }
}

/// What was set of `zone`, zone `k`, as members of an object open in
/// `json`.
fn zone_set(json: &mut Json<'_>, k: usize, zone: &Zone) -> Option<()> {
    json.key("zone").int(i64::try_from(k).ok()?).key("name").string(zone.name.as_str());
    let week = zone.week != Week::NORMAL || zone.others != Zone::DEFAULT.others;
    json.key("week").bool(week).key("set").open();
    what_was_set(json, &ZONE_SETTINGS, &Zone::SETTINGS, &zone.words(), zone.set);
    let drive_set = Set::from_bits(zone.set.bits() >> DRIVE);
    what_was_set(json, &ZONE_SETTINGS, &Zone::DRIVE, &zone.drive_words(), drive_set);
    if zone.unit_set() {
        json.key("unit");
        if zone.unit.is_here() {
            json.null();
        } else {
            json.string(publish::path_text(zone.unit).as_str()?);
        }
    }
    if zone.actuators_set() {
        actuators(json, &zone.actuators)?;
    }
    json.close();
    Some(())
}

/// Where a level was changed from, as the page is told; `None` for
/// nothing noted.
const fn by_name(by: By) -> Option<&'static str> {
    match by {
        By::Unknown => None,
        By::Wall => Some("wall"),
        By::Page => Some("page"),
        By::Mqtt => Some("mqtt"),
        By::Bus => Some("bus"),
    }
}

/// `week` as `cells`, a member of the object open in `json`.
fn week_cells(json: &mut Json<'_>, week: &Week) -> Option<()> {
    let text: [u8; WEEK_CHARS] = core::array::from_fn(|half_hour| b'0' + week.level(half_hour).number());
    json.key("cells").string(core::str::from_utf8(&text).ok()?);
    Some(())
}

/// What `answer` carries of `c`, as members of the result open in `json`.
fn answered(json: &mut Json<'_>, answer: &Answer, c: &Coordinator) -> Option<()> {
    let network = &c.config().network;
    let was_set = |mask: u16| network.set.bits() & u32::from(mask) != 0;
    match *answer {
        Answer::Done => {}
        Answer::Week(k) => {
            let zone = c.config().zones.get(k)?;
            week_cells(json, &zone.week)?;
            json.key("levels").open_array();
            for level in zone.others {
                json.fixed_or_null(level.map(|value| value.0.into()), 1);
            }
            json.close_array();
            // Where each level was last changed from, and when: Normal's
            // first; `null` where nothing is noted.
            json.key("changed").open_array();
            for level in Level::all() {
                let changed = zone.changed.of(level);
                match by_name(changed.by) {
                    Some(by) => {
                        let at = changed.at_utc_s.map(|s| u64::from(s) * 1000);
                        json.open_array().string(by).time_or_null(at).close_array();
                    }
                    None => {
                        json.null();
                    }
                }
            }
            json.close_array();
        }
        Answer::SharedWeek(i) => week_cells(json, &c.config().shared_weeks.get(i)?.week)?,
        Answer::Nearby(place) => {
            json.key("networks").open_array();
            for f in c.wifi_nearby().list().iter().skip(place).take(NEARBY_PAGE) {
                json.open_array().string(f.ssid.as_str()).int(f.rssi_dbm.into()).bool(f.open).close_array();
            }
            json.close_array();
        }
        Answer::House => {
            let house = &c.config().house;
            json.key("set").open();
            what_was_set(json, &HOUSE_SETTINGS, &House::SETTINGS, &house.words(), house.set);
            json.close();
        }
        Answer::Zone(from) => {
            // Where a level was changed from, and which are owed below, are
            // no settings, and in no backup.
            let is_set = |zone: &Zone| Zone { changed: Changes::NONE, owed: Owed::NONE, ..*zone } != Zone::DEFAULT;
            let held = c.config().zones.iter().enumerate().skip(from).find(|(_, zone)| is_set(zone));
            match held {
                Some((k, zone)) => zone_set(json, k, zone)?,
                None => {
                    json.key("zone").null();
                }
            }
        }
        Answer::Network => {
            json.key("root").bool_or_null(was_set(network_set::ROOT).then_some(network.root));
            json.key("wifi").string(network.ssid.as_str()).key("ntp").string(network.ntp_server.as_str());
            json.key("frame").string(network.admin_frame.as_str());
        }
        Answer::Mqtt => {
            json.key("host").string(network.mqtt_host.as_str()).key("user").string(network.mqtt_user.as_str());
            json.key("prefix").string(network.mqtt_prefix.as_str());
            json.key("port").fixed_or_null((network.mqtt_port != 0).then(|| network.mqtt_port.into()), 0);
            json.key("tls").bool_or_null(was_set(network_set::MQTT_TLS).then_some(network.mqtt_tls));
            let check = was_set(network_set::MQTT_TLS_INSECURE).then_some(!network.mqtt_tls_insecure);
            json.key("check").bool_or_null(check);
            let commands = was_set(network_set::MQTT_NO_COMMANDS).then_some(!network.mqtt_no_commands);
            json.key("commands").bool_or_null(commands);
        }
        Answer::Ca(place) => {
            let rest = network.mqtt_ca.der().and_then(|der| der.get(place..)).unwrap_or_default();
            let mut text = [0; CA_PAGE / 3 * 4];
            let n = STANDARD.encode_slice(rest.get(..CA_PAGE).unwrap_or(rest), &mut text).ok()?;
            json.key("ca").string(core::str::from_utf8(text.get(..n)?).ok()?);
        }
    }
    Some(())
}

/// The longest text taken in base64 by [`text_in`].
const TEXT_BYTES: usize = FRAME_BYTES;
const _: () = assert!(SSID_BYTES <= TEXT_BYTES && PASSWORD_BYTES <= TEXT_BYTES && NTP_BYTES <= TEXT_BYTES);
const _: () = assert!(MQTT_BYTES <= TEXT_BYTES && PREFIX_BYTES <= TEXT_BYTES);

/// The change of the MQTT broker's settings in `message`; refused where a
/// value is not one.
fn mqtt_change(message: &[u8]) -> Result<MqttChange, Refused> {
    /// The text `key`, where the message has it.
    fn text<const N: usize>(json: &str, key: &str) -> Result<Option<Text<N>>, Refused> {
        field(json, key).map(|_| text_in(json.as_bytes(), key).ok_or(Refused::Payload)).transpose()
    }
    let json = core::str::from_utf8(message).map_err(|_| Refused::Payload)?.trim();
    let switch = |key| match field(json, key) {
        None => Ok(None),
        Some("null") => Ok(Some(Switch::Default)),
        Some("true") => Ok(Some(Switch::On)),
        Some("false") => Ok(Some(Switch::Off)),
        Some(_) => Err(Refused::Payload),
    };
    let port = match field(json, "port") {
        None => None,
        Some("null") => Some(0),
        Some(port) => Some(port.parse().ok().filter(|&port| port != 0).ok_or(Refused::Payload)?),
    };
    Ok(MqttChange {
        host: text(json, "host")?,
        port,
        tls: switch("tls")?,
        insecure: switch("check")?.map(Switch::inverted),
        no_commands: switch("commands")?.map(Switch::inverted),
        user: text(json, "user")?,
        password: text(json, "password")?,
        prefix: text(json, "prefix")?,
    })
}

/// The certificate in `message`, or none where it is empty.
fn ca_in(message: &[u8]) -> Option<Ca> {
    let chars = string(core::str::from_utf8(message).ok()?.trim(), "ca")?;
    if chars.is_empty() {
        return Some(Ca::NONE);
    }
    // The decoder wants room for whole groups of three.
    let mut der = [0; CA_BYTES + 2];
    let n = STANDARD.decode_slice(chars, &mut der).ok()?;
    Ca::of(der.get(..n)?)
}

/// Set what `message` has of zone `k`'s settings on `c`, or, `dry`, only
/// check it.
fn set_zone(c: &mut Coordinator, k: usize, message: &[u8], dry: bool) -> Option<()> {
    let text = core::str::from_utf8(message).ok()?;
    let name = match field(text.trim(), "name") {
        Some(chars) => Some(name_of(chars)?),
        None => None,
    };
    let settings = settings_in(text, &ZONE_SETTINGS).chain(places_in(text));
    if dry { c.check_settings(k, settings) } else { c.set_zone(k, name, settings, By::Page) }.ok()
}

/// Set what `message` has of the house's settings on `c`, or, `dry`, only
/// check it.
fn set_house(c: &mut Coordinator, message: &[u8], dry: bool) -> Option<()> {
    let text = core::str::from_utf8(message).ok()?;
    let settings = settings_in(text, &HOUSE_SETTINGS);
    if dry { c.check_settings(0, settings) } else { c.set_house(settings) }.ok()
}

/// Set what `message` has of one board's own settings, through `c`, or,
/// `dry`, only check it.
fn set_board(c: &mut Coordinator, ports: &[Port], message: &[u8], dry: bool) -> Result<(), Refused> {
    let text = core::str::from_utf8(message).map_err(|_| Refused::Payload)?;
    let path = field(text.trim(), "path").and_then(path_of).ok_or(Refused::Payload)?;
    let settings = settings_in(text, &BOARD_SETTINGS);
    let name = match field(text.trim(), "name") {
        Some(chars) => Some(name_of(chars).ok_or(Refused::Payload)?),
        None => None,
    };
    if let Some(name) = name {
        c.check_board_name(ports, path, name).map_err(refusal)?;
    }
    c.check_board(ports, path, settings.clone()).map_err(refusal)?;
    if !dry {
        c.set_board(ports, path, settings).map_err(refusal)?;
        if let Some(name) = name {
            c.set_board_name(ports, path, name).map_err(refusal)?;
        }
    }
    Ok(())
}

/// Restart the device at `message`'s `path`, through `c`: the root itself
/// once the result is out ([`Coordinator::take_command`]), another by a
/// command passed down ([`crate::board`]).
fn restart(c: &mut Coordinator, ports: &[Port], message: &[u8]) -> Result<(), Refused> {
    let text = core::str::from_utf8(message).map_err(|_| Refused::Payload)?;
    let path = field(text.trim(), "path").and_then(path_of).ok_or(Refused::Payload)?;
    c.board_command(ports, BoardSetting::restart(path), 0).map_err(refusal)
}

/// Open or close by hand, through `c`, the valves `message` names, for as long
/// as it says, or end that ([`crate::outputs`]).
fn test_valves(c: &mut Coordinator, ports: &[Port], message: &[u8], now_ms: u64) -> Result<(), Refused> {
    let text = core::str::from_utf8(message).map_err(|_| Refused::Payload)?.trim();
    let path = field(text, "path").map(|path| path_of(path).ok_or(Refused::Payload)).transpose()?;
    let number = |key| field(text, key).map(|n| n.parse::<usize>().map_err(|_| Refused::Payload)).transpose();
    let (board, tested) = match (path, number("channel")?, number("zone")?) {
        (Some(path), None, None) => (path, None),
        (Some(path), Some(channel), None) => (path, Some(Tested::Channel(channel))),
        (None, None, Some(k)) => {
            let zone = c.config().zones.get(k).ok_or(Refused::Zone)?;
            (zone.actuators.board, Some(Tested::Zone(k)))
        }
        _ => return Err(Refused::Payload),
    };
    let asked = match (field(text, "open"), tested) {
        (Some("null"), None) => None,
        (Some(open @ ("true" | "false")), Some(tested)) => {
            let minutes = number("minutes")?.and_then(|minutes| u32::try_from(minutes).ok());
            let minutes = minutes.filter(|minutes| (1..=TEST_MAX_S / 60).contains(minutes)).ok_or(Refused::Payload)?;
            let utc_s = c.clock().utc_ms(now_ms).ok_or(Refused::NoClock)? / 1000;
            let until_s = utc_s + u64::from(minutes) * 60;
            Some(ValveTest::new(tested, open == "true", until_s).ok_or(Refused::Payload)?)
        }
        _ => return Err(Refused::Payload),
    };
    c.board_command(ports, BoardSetting::test(board, asked), 0).map_err(refusal)
}

/// Why a board's command was not taken, as the page is told.
const fn refusal(why: Exception) -> Refused {
    match why {
        Exception::GatewayPathUnavailable => Refused::Unreachable,
        Exception::ServerDeviceBusy => Refused::Busy,
        Exception::ServerDeviceFailure => Refused::NoClock,
        _ => Refused::Payload,
    }
}

/// Whether `message`, which asks for `asked`, would be taken; `c` is not
/// changed. [`Refused::Payload`] for an ask that sets nothing a restore
/// does.
fn check(asked: Asked, message: &[u8], c: &mut Coordinator, ports: &[Port]) -> Result<Answer, Refused> {
    let text = core::str::from_utf8(message).map_err(|_| Refused::Payload)?;
    let network = |c: &Coordinator| c.config().network;
    let taken = match asked {
        Asked::ZoneSettings(k) => set_zone(c, k, message, true).is_some(),
        Asked::HouseSettings => set_house(c, message, true).is_some(),
        Asked::BoardSettings => return set_board(c, ports, message, true).map(|()| Answer::Done),
        Asked::Week(_) => week(text).is_some(),
        // The week may be one that the restore brings first.
        Asked::Follow(_) => follow_in(text).is_some(),
        Asked::Levels(_) => some_levels_in(text).is_some(),
        Asked::SharedWeek(_) => shared_week_in(text).is_some(),
        Asked::Layout => layout_in(text).is_some(),
        Asked::Ntp => text_in::<NTP_BYTES>(message, "server").is_some(),
        Asked::AdminFrame => text_in(message, "frame").and_then(|frame| network(c).with_admin_frame(frame)).is_some(),
        Asked::MqttSettings => network(c).with_mqtt(&mqtt_change(message)?).is_some(),
        Asked::MqttCa => ca_in(message).is_some(),
        _ => false,
    };
    if taken { Ok(Answer::Done) } else { Err(Refused::Payload) }
}

/// What the message `text` asks for.
fn asked(text: &str) -> Result<Asked, Refused> {
    let string = |key| string(text, key);
    let kind = string("type").ok_or(Refused::Topic)?;
    let place = || field(text, "place").and_then(|place| place.parse().ok()).ok_or(Refused::Payload);
    let shared = || field(text, "week").and_then(shared_place).ok_or(Refused::Payload);
    match kind {
        "layout" => return Ok(Asked::Layout),
        "shared_week" => return shared().map(Asked::SharedWeek),
        "read_shared_week" => return shared().map(Asked::ReadSharedWeek),
        "away" => {
            let value = command::setpoint(field(text, "value").ok_or(Refused::Payload)?)?;
            let seconds = command::hold_seconds(field(text, "minutes"))?;
            return Ok(Asked::Command(Command::Away(Some(value), seconds)));
        }
        "end_away" => return Ok(Asked::Command(Command::EndAway)),
        "house_settings" => return Ok(Asked::HouseSettings),
        "board_settings" => return Ok(Asked::BoardSettings),
        "restart" => return Ok(Asked::Restart),
        "valve_test" => return Ok(Asked::ValveTest),
        "ntp" => return Ok(Asked::Ntp),
        "mqtt_settings" => return Ok(Asked::MqttSettings),
        "mqtt_ca" => return Ok(Asked::MqttCa),
        "admin_frame" => return Ok(Asked::AdminFrame),
        "read_house" => return Ok(Asked::ReadHouse),
        "read_network" => return Ok(Asked::ReadNetwork),
        "read_mqtt" => return Ok(Asked::ReadMqtt),
        "read_ca" => return place().map(Asked::ReadCa),
        "try_wifi" => return Ok(Asked::TryWifi),
        "wifi_scan" => return Ok(Asked::ScanWifi),
        "wifi_nearby" => return place().map(Asked::Nearby),
        "release_stop" => return Ok(Asked::StopRelease),
        "release_seen" => return Ok(Asked::DismissRelease),
        "rollout_retry" => return Ok(Asked::RetryRollout),
        "rollout_pause" => {
            return match field(text, "pause") {
                Some("true") => Ok(Asked::PauseRollout(true)),
                Some("false") => Ok(Asked::PauseRollout(false)),
                _ => Err(Refused::Payload),
            };
        }
        "setpoint" | "hold" | "end_hold" | "normal" | "read_week" | "week" | "follow" | "levels" | "read_zone"
        | "zone_settings" => {}
        _ => return Err(Refused::Topic),
    }
    let k = field(text, "zone").and_then(|z| z.parse::<usize>().ok()).filter(|&k| k < ZONES).ok_or(Refused::Zone)?;
    let value = || command::setpoint(field(text, "value").ok_or(Refused::Payload)?);
    Ok(Asked::Command(match kind {
        "read_week" => return Ok(Asked::ReadWeek(k)),
        "week" => return Ok(Asked::Week(k)),
        "follow" => return Ok(Asked::Follow(k)),
        "levels" => return Ok(Asked::Levels(k)),
        "read_zone" => return Ok(Asked::ReadZone(k)),
        "zone_settings" => return Ok(Asked::ZoneSettings(k)),
        "setpoint" => Command::Setpoint(k, ZoneCommand::Set(value()?)),
        "hold" => {
            let seconds = command::hold_seconds(field(text, "minutes"))?;
            Command::Setpoint(k, ZoneCommand::Hold { value: value()?, seconds })
        }
        "end_hold" => Command::Setpoint(k, ZoneCommand::EndHold),
        _ => Command::Normal(k, value()?),
    }))
}

/// Carry out what `ask` asks at `now_ms` on `c` with its `ports` and its `update`, and write its
/// `result` into `out` (at least [`MAX_MESSAGE`]). `message` is the
/// frame's payload the ask was read from ([`incoming`]). The caller then
/// has [`Coordinator::advance`] called where the coordinator
/// [`Coordinator::has_news`].
pub fn carry_out<'a>(
    ask: &Ask,
    message: &[u8],
    c: &mut Coordinator,
    ports: &[Port],
    update: &mut Receiver,
    now_ms: u64,
    out: &'a mut [u8],
) -> Option<&'a [u8]> {
    let done = |done: bool, why| if done { Ok(Answer::Done) } else { Err(why) };
    let answer = ask.asked.and_then(|asked| match asked {
        asked if ask.dry => check(asked, message, c, ports),
        Asked::Command(command) => publish::carry_out(c, ports, command, By::Page).map(|()| Answer::Done),
        Asked::ReadWeek(k) => Ok(Answer::Week(k)),
        Asked::ReadHouse => Ok(Answer::House),
        Asked::ReadZone(k) => Ok(Answer::Zone(k)),
        Asked::ReadNetwork => Ok(Answer::Network),
        Asked::ReadMqtt => Ok(Answer::Mqtt),
        Asked::ReadCa(place) => Ok(Answer::Ca(place)),
        Asked::Week(k) => {
            let (others, week) = core::str::from_utf8(message).ok().and_then(week).ok_or(Refused::Payload)?;
            done(c.set_week(k, &others, &week, By::Page), Refused::Zone)
        }
        Asked::Follow(k) => {
            let (week, levels) = core::str::from_utf8(message).ok().and_then(follow_in).ok_or(Refused::Payload)?;
            done(c.follow_week(k, week, &levels, By::Page), Refused::Payload)
        }
        Asked::Levels(k) => {
            let levels = core::str::from_utf8(message).ok().and_then(some_levels_in).ok_or(Refused::Payload)?;
            done(c.set_levels(k, &levels, By::Page), Refused::Zone)
        }
        Asked::ReadSharedWeek(i) => {
            c.config().shared_weeks.get(i).map(|_| Answer::SharedWeek(i)).ok_or(Refused::Payload)
        }
        Asked::SharedWeek(i) => {
            let week = core::str::from_utf8(message).ok().and_then(shared_week_in).ok_or(Refused::Payload)?;
            done(c.set_shared_week(i, week), Refused::Payload)
        }
        Asked::PauseRollout(pause) => {
            c.pause_rollout(pause);
            Ok(Answer::Done)
        }
        Asked::RetryRollout => {
            c.retry_rollout();
            Ok(Answer::Done)
        }
        Asked::Layout => {
            let layout = core::str::from_utf8(message).ok().and_then(layout_in).ok_or(Refused::Payload)?;
            c.set_layout(&layout);
            Ok(Answer::Done)
        }
        Asked::ZoneSettings(k) => done(set_zone(c, k, message, false).is_some(), Refused::Payload),
        Asked::BoardSettings => set_board(c, ports, message, false).map(|()| Answer::Done),
        Asked::Restart => restart(c, ports, message).map(|()| Answer::Done),
        Asked::ValveTest => test_valves(c, ports, message, now_ms).map(|()| Answer::Done),
        Asked::HouseSettings => done(set_house(c, message, false).is_some(), Refused::Payload),
        Asked::Ntp => {
            c.set_ntp_server(text_in(message, "server").ok_or(Refused::Payload)?);
            Ok(Answer::Done)
        }
        Asked::AdminFrame => {
            done(c.set_admin_frame(text_in(message, "frame").ok_or(Refused::Payload)?), Refused::Payload)
        }
        Asked::MqttSettings => done(c.set_mqtt(&mqtt_change(message)?), Refused::Payload),
        Asked::MqttCa => {
            c.set_mqtt_ca(ca_in(message).ok_or(Refused::Payload)?);
            Ok(Answer::Done)
        }
        Asked::TryWifi => {
            let wifi = text_in(message, "ssid").zip(text_in(message, "password"));
            let wifi = wifi.and_then(|(ssid, password)| Wifi::of(ssid, password)).ok_or(Refused::Payload)?;
            done(c.try_wifi(wifi, now_ms), Refused::SameWifi)
        }
        Asked::ScanWifi => {
            c.wifi_nearby_mut().ask();
            Ok(Answer::Done)
        }
        Asked::Nearby(place) => Ok(Answer::Nearby(place)),
        Asked::StopRelease => done(update.stop_upload(), Refused::NoUpload),
        // Another page may have been first: nothing left to forget is done.
        Asked::DismissRelease => {
            update.dismiss();
            Ok(Answer::Done)
        }
    });
    let mut json = Json::new(out);
    json.open().key("type").string("result").key("id").int(ask.id.into()).key("error");
    match answer {
        Err(why) => {
            json.string(why.name());
        }
        Ok(answer) => {
            json.null();
            answered(&mut json, &answer, c)?;
        }
    }
    json.close();
    json.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_protocol::units::DeciCelsius;

    #[test]
    fn the_certificate_says_whose_it_is_and_for_how_long() {
        use crate::admin::certificate::Served;
        let mut out = [0; MAX_MESSAGE];
        let text = certificate(&mut out, &Status::OFF).unwrap();
        let own = r#"{"type":"certificate","own":false,"names":null,"more":0,"until":null,"fingerprint":null}"#;
        assert_eq!(core::str::from_utf8(text).unwrap(), own);
        // The longest there is.
        let names = ["x".repeat(crate::admin::certificate::NAMES_BYTES)];
        let served = Served { more: u16::MAX, ..Served::new(names.iter(), 1_800_000_000) };
        let status = Status { certificate: Some(served), fingerprint: Some([0xA7; 32]), ..Status::OFF };
        let text = core::str::from_utf8(certificate(&mut out, &status).unwrap()).unwrap();
        assert!(text.contains(r#""until":"2027-01-15T08:00:00"#), "{text}");
        assert!(text.contains(&format!(r#""fingerprint":"{}""#, "a7".repeat(32))), "{text}");
    }

    #[test]
    fn hello_says_what_answers_and_since_when() {
        let mut out = [0; MAX_MESSAGE];
        let session = Session { login_s: 1_800_000_000, issued_s: 1_800_000_000 };
        let text = hello(&mut out, 0x006B, 0x0101, &session, Some("/assets/a.css /assets/b.js")).unwrap();
        let value: serde_json::Value = serde_json::from_slice(text).unwrap();
        assert_eq!(value["type"], "hello");
        assert_eq!(value["firmware"], serde_json::json!([0, 107]));
        assert_eq!(value["protocol"], serde_json::json!([1, 1]));
        assert_eq!(value["login"], "2027-01-15T08:00:00Z");
        assert_eq!(value["page"], "/assets/a.css /assets/b.js");
        // A release's number: 4 bits of major, 12 of minor.
        let text = hello(&mut out, 0x0100, 0x0101, &session, None).unwrap();
        let value: serde_json::Value = serde_json::from_slice(text).unwrap();
        assert_eq!(value["firmware"], serde_json::json!([0, 256]));
        assert_eq!(value["protocol"], serde_json::json!([1, 1]));
        let text = hello(&mut out, 0x006B, 0x0101, &session, None).unwrap();
        let value: serde_json::Value = serde_json::from_slice(text).unwrap();
        assert!(value["page"].is_null());
    }

    #[test]
    fn the_clock_is_null_while_unset() {
        let mut out = [0; MAX_MESSAGE];
        let value: serde_json::Value = serde_json::from_slice(clock(&mut out, None, false).unwrap()).unwrap();
        assert_eq!(value, serde_json::json!({ "type": "clock", "utc": null, "down": false }));
        let value: serde_json::Value = serde_json::from_slice(clock(&mut out, Some(0), true).unwrap()).unwrap();
        assert_eq!((&value["utc"], &value["down"]), (&"2000-01-01T00:00:00Z".into(), &true.into()));
    }

    #[test]
    fn pings_are_answered_and_a_close_ends_it() {
        let frame = |opcode| Frame { opcode, payload: (0, 2), len: 2 };
        assert_eq!(incoming(&frame(Opcode::Ping), b"hi"), Incoming::Pong);
        assert_eq!(incoming(&frame(Opcode::Pong), b"hi"), Incoming::Nothing);
        assert_eq!(incoming(&frame(Opcode::Close), &[3, 232]), Incoming::Close(Close::Normal));
        assert_eq!(incoming(&frame(Opcode::Text), b"{}"), Incoming::Nothing, "no id to answer");
        assert_eq!(incoming(&frame(Opcode::Text), &[0xC5, 0x41]), Incoming::Close(Close::InvalidText));
    }

    /// What the page's text message asks.
    fn asks(text: &str) -> Incoming {
        incoming(&Frame { opcode: Opcode::Text, payload: (0, text.len()), len: text.len() }, text.as_bytes())
    }

    #[test]
    fn the_pages_messages_are_a_zones_commands() {
        use heatbus_protocol::units::DeciCelsius;
        let command = |text| match asks(text) {
            Incoming::Ask(ask) => (ask.id, ask.asked),
            other => panic!("{text}: {other:?}"),
        };
        assert_eq!(
            command(r#"{"type":"setpoint","id":1,"zone":3,"value":21.5}"#),
            (1, Ok(Asked::Command(Command::Setpoint(3, ZoneCommand::Set(DeciCelsius(215))))))
        );
        assert_eq!(
            command(r#"{ "type": "hold", "id": 2, "zone": 0, "value": 19, "minutes": 120 }"#),
            (2, Ok(Asked::Command(Command::Setpoint(0, ZoneCommand::Hold { value: DeciCelsius(190), seconds: 7200 }))))
        );
        assert_eq!(
            command(r#"{"type":"end_hold","id":3,"zone":47}"#),
            (3, Ok(Asked::Command(Command::Setpoint(47, ZoneCommand::EndHold))))
        );
        assert_eq!(
            command(r#"{"type":"normal","id":4,"zone":2,"value":20}"#),
            (4, Ok(Asked::Command(Command::Normal(2, DeciCelsius(200)))))
        );
        assert_eq!(
            command(r#"{"type":"normal","id":4294967295,"zone":2,"value":5}"#),
            (u32::MAX, Ok(Asked::Command(Command::Normal(2, DeciCelsius(50)))))
        );
    }

    #[test]
    fn what_the_page_cannot_ask_is_refused_by_name_or_dropped() {
        let refused = |text| match asks(text) {
            Incoming::Ask(Ask { asked: Err(why), .. }) => why,
            other => panic!("{text}: {other:?}"),
        };
        assert_eq!(refused(r#"{"type":"reboot","id":1,"zone":3}"#), Refused::Topic);
        assert_eq!(refused(r#"{"id":1,"zone":3}"#), Refused::Topic);
        assert_eq!(refused(r#"{"type":"setpoint","id":1,"zone":48,"value":21}"#), Refused::Zone);
        assert_eq!(refused(r#"{"type":"setpoint","id":1,"value":21}"#), Refused::Zone);
        assert_eq!(refused(r#"{"type":"setpoint","id":1,"zone":3,"value":30.1}"#), Refused::Payload);
        assert_eq!(refused(r#"{"type":"setpoint","id":1,"zone":3}"#), Refused::Payload);
        assert_eq!(refused(r#"{"type":"hold","id":1,"zone":3,"value":21,"minutes":0}"#), Refused::Payload);
        assert_eq!(refused(r#"{"type":"hold","id":1,"zone":3,"value":21,"minutes":71582789}"#), Refused::Payload);
        assert_eq!(refused(r#"{"type":"mode","id":1,"zone":3,"mode":"manual"}"#), Refused::Topic, "no modes (§8.7)");
        for dropped in [r#"{"type":"setpoint","zone":3,"value":21}"#, r#"{"type":"mode","id":-1}"#, "[1]", ""] {
            assert_eq!(asks(dropped), Incoming::Nothing, "{dropped}");
        }
    }

    #[test]
    fn a_command_carried_out_is_answered_and_changes_the_zone() {
        use crate::config::Config;
        use crate::coordinator::tests::BOARD;
        use heatbus_protocol::units::DeciCelsius;
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let mut answer = |c: &mut Coordinator, text: &str| -> serde_json::Value {
            let Incoming::Ask(ask) = asks(text) else { panic!("{text}") };
            serde_json::from_slice(carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 0, &mut out).unwrap())
                .unwrap()
        };
        let done = answer(&mut c, r#"{"type":"normal","id":7,"zone":2,"value":19.5}"#);
        assert_eq!(done, serde_json::json!({ "type": "result", "id": 7, "error": null }));
        assert_eq!(c.config().zones[2].normal, DeciCelsius(195));
        // No room unit to take a setpoint, and what was not understood.
        let refused = answer(&mut c, r#"{"type":"setpoint","id":9,"zone":2,"value":21}"#);
        assert_eq!(refused, serde_json::json!({ "type": "result", "id": 9, "error": "no_unit" }));
        assert_eq!(answer(&mut c, r#"{"type":"setpoint","id":10,"zone":2}"#)["error"], "invalid_payload");
    }

    #[test]
    fn an_upload_is_stopped_from_the_feed_and_none_is_refused() {
        use crate::config::Config;
        use crate::coordinator::tests::BOARD;
        let (mut c, mut update) = (Coordinator::new(&BOARD, Config::DEFAULT), Receiver::new());
        let mut out = [0; MAX_MESSAGE];
        let text = r#"{"type":"release_stop","id":4}"#;
        let Incoming::Ask(ask) = asks(text) else { panic!("{text}") };
        assert_eq!(ask.asked, Ok(Asked::StopRelease));
        let result = carry_out(&ask, text.as_bytes(), &mut c, &[], &mut update, 0, &mut out).unwrap();
        assert_eq!(result, br#"{"type":"result","id":4,"error":"no_upload"}"#);
    }

    #[test]
    fn why_the_root_went_back_is_forgotten_once_seen() {
        use crate::config::Config;
        use crate::coordinator::tests::BOARD;
        use crate::update::Standing;
        use heatbus_registers::enums::UpdateError;
        let (mut c, mut update) = (Coordinator::new(&BOARD, Config::DEFAULT), Receiver::new());
        update.trial_failed(0x0103, UpdateError::TrialReset);
        assert_eq!(update.standing(), Standing { error: UpdateError::TrialReset, version: 0x0103, ..Standing::IDLE });
        let text = r#"{"type":"release_seen","id":5}"#;
        let Incoming::Ask(ask) = asks(text) else { panic!("{text}") };
        for _ in 0..2 {
            let mut out = [0; MAX_MESSAGE];
            let result = carry_out(&ask, text.as_bytes(), &mut c, &[], &mut update, 0, &mut out).unwrap();
            assert_eq!(result, br#"{"type":"result","id":5,"error":null}"#);
            assert_eq!(update.standing(), Standing::IDLE);
        }
    }

    /// A week as the page sends it.
    fn cells(week: &Week) -> String {
        (0..HALF_HOURS).map(|half_hour| char::from(b'0' + week.level(half_hour).number())).collect()
    }

    #[test]
    fn a_week_is_set_whole_and_read_back() {
        use crate::config::Config;
        use crate::coordinator::tests::BOARD;
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let mut answer = |c: &mut Coordinator, text: &str| -> serde_json::Value {
            let Incoming::Ask(ask) = asks(text) else { panic!("{text}") };
            serde_json::from_slice(carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 0, &mut out).unwrap())
                .unwrap()
        };
        let empty = answer(&mut c, r#"{"type":"read_week","id":1,"zone":2}"#);
        let none = serde_json::json!([null, null, null, null, null, null, null]);
        let never = serde_json::json!([null, null, null, null, null, null, null, null]);
        assert_eq!(
            empty,
            serde_json::json!({ "type": "result", "id": 1, "error": null, "cells": "0".repeat(336), "levels": none, "changed": never })
        );
        // Tuesday 06:00 to 07:00 on level 1, at 21.0 °C, and its last half hour on level 7, at 16.5 °C.
        let (one, seven) = (Level::new(1).unwrap(), Level::new(7).unwrap());
        let mut week = Week::NORMAL;
        (60..62).for_each(|half_hour| week.set(half_hour, one));
        week.set(95, seven);
        let others = [Some(DeciCelsius(210)), None, None, None, None, None, Some(DeciCelsius(165))];
        let levels = r#""level_1":21,"level_2":null,"level_7":16.5"#;
        let set = format!(r#"{{"type":"week","id":2,"zone":2,"cells":"{}",{levels}}}"#, cells(&week));
        assert_eq!(answer(&mut c, &set), serde_json::json!({ "type": "result", "id": 2, "error": null }));
        let held = |c: &Coordinator, k: usize| (c.config().zones[k].others, c.config().zones[k].week);
        assert_eq!((held(&c, 2), c.schedule_version(2)), ((others, week), 1));
        assert_eq!(held(&c, 1), (Zone::DEFAULT.others, Week::NORMAL), "the other zones' weeks are their own");
        assert_eq!(answer(&mut c, &set)["error"], serde_json::Value::Null);
        assert_eq!(c.schedule_version(2), 1, "the same week is no change");
        let read = answer(&mut c, r#"{"type":"read_week","id":4294967295,"zone":2}"#);
        assert_eq!(read["cells"], cells(&week));
        // Where each level was changed from: the page, with no time while the clock is not set.
        let page = serde_json::json!(["page", null]);
        assert_eq!(read["changed"], serde_json::json!([null, page, null, null, null, null, null, page]));
        assert_eq!(read["levels"], serde_json::json!([21, null, null, null, null, null, 16.5]));
        // White space around a message counts for nothing, as for every other ask (review, 21.12.2026).
        let padded = format!(" {{\"type\":\"week\",\"id\":5,\"zone\":1,{levels},\"cells\":\"{}\"}}\n", cells(&week));
        assert_eq!(answer(&mut c, &padded)["error"], serde_json::Value::Null);
        assert_eq!(held(&c, 1), (others, week));
        // A level left out is taken out of use, and its half hours are Normal's (§8.7).
        let less = format!(r#"{{"type":"week","id":6,"zone":1,"level_1":21,"cells":"{}"}}"#, cells(&week));
        assert_eq!(answer(&mut c, &less)["error"], serde_json::Value::Null);
        let (others, week) = held(&c, 1);
        assert_eq!((others[6], week.level(95), week.level(60)), (None, Level::NORMAL, one));
    }

    #[test]
    fn a_week_that_is_not_one_is_refused_and_nothing_changes() {
        use crate::config::Config;
        use crate::coordinator::tests::BOARD;
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let whole = cells(&Week::NORMAL);
        let cells_alone = |cells: &str| format!(r#""cells":"{cells}""#);
        let bad = [
            cells_alone(&format!("8{}", &whole[1..])),
            cells_alone(&whole[4..]),
            cells_alone(&format!("{whole}0000")),
            cells_alone(&whole.replace('0', "/")),
            cells_alone(""),
            format!(r#""cells":"{whole}","level_3":4.9"#),
            format!(r#""cells":"{whole}","level_3":"21""#),
        ];
        for bad in bad {
            let text = format!(r#"{{"type":"week","id":3,"zone":0,{bad}}}"#);
            let Incoming::Ask(ask) = asks(&text) else { panic!("{text}") };
            let result: serde_json::Value = serde_json::from_slice(
                carry_out(&ask, text.as_bytes(), &mut c, &[], &mut Receiver::new(), 0, &mut out).unwrap(),
            )
            .unwrap();
            assert_eq!(result["error"], "invalid_payload", "{bad}");
        }
        let Incoming::Ask(ask) = asks(r#"{"type":"week","id":3,"zone":0}"#) else { panic!() };
        assert_eq!(ask.asked, Ok(Asked::Week(0)));
        assert_eq!((c.schedule_version(0), c.config().zones[0]), (0, Zone::DEFAULT));
        let Incoming::Ask(ask) = asks(r#"{"type":"read_week","id":3,"zone":48}"#) else { panic!() };
        assert_eq!(ask.asked, Err(Refused::Zone));
    }

    #[test]
    fn the_layout_is_set_whole_and_told_as_it_was_sent() {
        use crate::config::Config;
        use crate::name::Name;
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, Config::DEFAULT);
        let mut told = [0; MAX_MESSAGE];
        let mut wanted = Layout::DEFAULT;
        wanted.set_group(0, Name::of("Parter \"A\", {dół}").unwrap(), &[3, 1]).unwrap();
        let told: serde_json::Value = serde_json::from_slice(layout(&mut told, &wanted).unwrap()).unwrap();
        assert_eq!(told["type"], "layout");
        let mut out = [0; MAX_MESSAGE];
        let mut answer = |c: &mut Coordinator, text: &str| -> serde_json::Value {
            let ask = ask(text).unwrap();
            serde_json::from_slice(carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 0, &mut out).unwrap())
                .unwrap()
        };
        let chars = told["layout"].as_str().unwrap();
        // The longest `id`: the page's longest message the root takes.
        let text = format!(r#"{{"type":"layout","layout":"{chars}","id":4294967295}}"#);
        assert!(text.len() <= MAX_MESSAGE);
        assert_eq!(answer(&mut c, &text)["error"], serde_json::Value::Null);
        assert_eq!(c.config().layout, wanted);
        let changes = c.take_changes();
        assert!(changes.layout() && !changes.network() && !changes.own() && !changes.house());
        answer(&mut c, &text);
        assert!(c.take_changes().is_empty(), "the same again is no change");
        // Its last three bytes with zone 47 in a ninth group.
        let ninth = format!("{}AAkA", &chars[..LAYOUT_CHARS - 4]);
        for bad in [&chars[4..], &ninth, &chars.replace('A', "!"), ""] {
            let text = format!(r#"{{"type":"layout","id":1,"layout":"{bad}"}}"#);
            assert_eq!(answer(&mut c, &text)["error"], "invalid_payload", "{bad}");
        }
        assert_eq!(answer(&mut c, r#"{"type":"layout","id":1}"#)["error"], "invalid_payload");
        assert_eq!(c.config().layout, wanted);
    }

    #[test]
    fn a_shared_week_is_set_told_followed_and_taken_away() {
        use crate::config::Config;
        use serde_json::{Value, json};
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, Config::DEFAULT);
        let told_weeks = |c: &Coordinator| -> Value {
            let mut out = [0; MAX_MESSAGE];
            serde_json::from_slice::<Value>(weeks(&mut out, c).unwrap()).unwrap()["weeks"].clone()
        };
        let first = json!([
            { "name": "Nights", "shape": 0, "rooms": [] },
            { "name": "Nights and working days", "shape": 0, "rooms": [] },
            null, null, null, null, null, null
        ]);
        assert_eq!(told_weeks(&c), first);
        let mut week = Week::NORMAL;
        week.set(7, Level::new(2).unwrap());
        let name = base64_of(Name::of("Home, \"ours\"").unwrap().bytes());
        let set = format!(r#"{{"type":"shared_week","id":1,"week":2,"name":"{name}","cells":"{}"}}"#, cells(&week));
        assert_eq!(sent(&mut c, &set), Value::Null);
        let read = told(&mut c, r#"{"type":"read_shared_week","id":2,"week":2}"#);
        assert_eq!(read, json!({ "type": "result", "id": 2, "error": null, "cells": cells(&week) }));
        // Two rooms follow it, one with a temperature of its own for its level.
        assert_eq!(sent(&mut c, r#"{"type":"follow","id":3,"zone":4,"week":2,"level_2":18.5}"#), Value::Null);
        assert_eq!(sent(&mut c, r#"{"type":"follow","id":3,"zone":1,"week":2}"#), Value::Null);
        assert_eq!(told_weeks(&c)[2], json!({ "name": "Home, \"ours\"", "shape": 1, "rooms": [1, 4] }));
        let zone = c.config().zones[4];
        assert_eq!((zone.week, zone.others[1]), (week, Some(DeciCelsius(185))));
        assert_eq!(sent(&mut c, r#"{"type":"follow","id":4,"zone":1,"week":null}"#), Value::Null);
        assert_eq!(told_weeks(&c)[2]["rooms"], json!([4]));
        // A level's temperature leaves a room on the week it has, a shared one or its own.
        for k in [1, 4] {
            let set = format!(r#"{{"type":"levels","id":4,"zone":{k},"level_2":19.5}}"#);
            assert_eq!(sent(&mut c, &set), Value::Null);
            assert_eq!((c.config().zones[k].week, c.config().zones[k].others[1]), (week, Some(DeciCelsius(195))));
        }
        assert_eq!(told_weeks(&c)[2]["rooms"], json!([4]));
        let zone = c.config().zones[4];
        let nameless = base64_of(&[0; NAME_BYTES]);
        for bad in [
            r#""type":"follow","zone":4"#.to_owned(),
            r#""type":"follow","zone":4,"week":8"#.to_owned(),
            r#""type":"follow","zone":4,"week":5"#.to_owned(),
            r#""type":"follow","zone":4,"week":2,"level_1":4.9"#.to_owned(),
            r#""type":"levels","zone":4"#.to_owned(),
            r#""type":"levels","zone":4,"level_1":4.9"#.to_owned(),
            r#""type":"read_shared_week","week":5"#.to_owned(),
            r#""type":"shared_week","week":8"#.to_owned(),
            format!(r#""type":"shared_week","week":2,"name":"{name}""#),
            format!(r#""type":"shared_week","week":2,"name":"{name}","cells":"9""#),
            format!(r#""type":"shared_week","week":2,"name":"{nameless}","cells":"{}""#, cells(&week)),
        ] {
            assert_eq!(sent(&mut c, &format!("{{{bad},\"id\":5}}")), "invalid_payload", "{bad}");
        }
        assert_eq!(sent(&mut c, r#"{"type":"follow","id":5,"zone":48,"week":2}"#), "unknown_zone");
        assert_eq!(c.config().zones[4], zone);
        let away = format!(r#"{{"type":"shared_week","id":6,"week":2,"name":"{nameless}"}}"#);
        assert_eq!(sent(&mut c, &away), Value::Null);
        assert_eq!(told_weeks(&c), first);
        assert_eq!(c.config().zones[4].week, week, "the room keeps it as its own");
    }

    #[test]
    fn the_longest_weeks_that_rooms_share_fit() {
        use crate::config::Config;
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, Config::DEFAULT);
        let name = Name::of(&"\"".repeat(NAME_BYTES)).unwrap();
        for i in 0..WEEKS {
            for half_hour in 0..HALF_HOURS {
                let mut week = Week::NORMAL;
                week.set(half_hour, Level::new(7).unwrap());
                assert!(c.set_shared_week(i, SharedWeek { name, week }));
            }
        }
        for k in 0..ZONES {
            assert!(c.follow_week(k, Some(k % WEEKS), &[None; LEVELS - 1], By::Page));
        }
        // A shape's version may grow by two digits yet.
        assert!(weeks(&mut [0; MAX_MESSAGE - 2 * WEEKS], &c).is_some());
    }

    #[test]
    fn a_zones_settings_are_set_all_or_none_and_the_rest_stay() {
        use crate::config::Config;
        use heatbus_control::setpoint::Policy;
        use heatbus_protocol::units::DeciCelsius;
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let mut answer = |c: &mut Coordinator, members: &str| -> serde_json::Value {
            let text = format!(r#"{{"type":"zone_settings",{members},"id":1}}"#);
            let ask = ask(&text).unwrap();
            serde_json::from_slice(carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 0, &mut out).unwrap())
                .unwrap()
        };
        let base64 = |name: &str| {
            let mut bytes = [0; NAME_BYTES];
            bytes[..name.len()].copy_from_slice(name.as_bytes());
            let mut text = [0; NAME_CHARS];
            STANDARD.encode_slice(bytes, &mut text).unwrap();
            String::from_utf8(text.to_vec()).unwrap()
        };
        let name = base64("Kuchnia, \"dół\"");
        let done = answer(&mut c, &format!(r#""zone":2,"name":"{name}","min":16,"max":23.5,"guard":false"#));
        assert_eq!(done["error"], serde_json::Value::Null);
        let zone = c.config().zones[2];
        assert_eq!(zone.name.as_str(), "Kuchnia, \"dół\"");
        assert_eq!((zone.policy.min, zone.policy.max), (DeciCelsius(160), DeciCelsius(235)));
        assert!(!zone.condensation_guard);
        assert!(c.has_news() && c.take_changes().zone(2), "stored, and on its way down");
        // What is left out stays, and is not marked as set.
        assert_eq!(zone.condensation_margin, DeciCelsius(50));
        assert_eq!(zone.set.bits().count_ones(), 3);
        let done = answer(&mut c, r#""zone":2,"guard":true,"guard_margin":3.5,"guard_max":21"#);
        assert_eq!(done["error"], serde_json::Value::Null);
        let zone = c.config().zones[2];
        assert_eq!((zone.condensation_margin, zone.condensation_max), (DeciCelsius(35), DeciCelsius(210)));
        assert_eq!((zone.condensation_guard, zone.policy.max), (true, DeciCelsius(235)));
        let done = answer(&mut c, r#""zone":2,"wall_hold":7200,"wall_min":18,"wall_max":0"#);
        assert_eq!(done["error"], serde_json::Value::Null);
        let done = answer(&mut c, r#""zone":2,"control":"duty_cycle","share":45,"unit":null"#);
        assert_eq!(done["error"], serde_json::Value::Null);
        assert_eq!(c.config().zones[2].duty_cycle(), Some(45));
        let zone = c.config().zones[2];
        assert_eq!((zone.policy.override_duration_s, zone.policy.wall()), (7200, (DeciCelsius(180), DeciCelsius(235))));
        // One wrong member, and none is taken.
        let _ = c.take_changes();
        for bad in [
            r#""min":24"#,
            r#""guard_margin":10.5"#,
            r#""max":30.5"#,
            r#""max":21.25"#,
            r#""max":null"#,
            r#""max":"n/a""#,
            r#""guard":2"#,
            r#""wall_hold":65535"#,
            r#""wall_hold":-1"#,
            r#""wall_min":4.5"#,
            r#""wall_max":17.5"#,
            r#""control":"clock""#,
            r#""share":101"#,
            r#""name":"Kuchnia""#,
            r#""name":null"#,
        ] {
            let refused = answer(&mut c, &format!(r#""zone":2,"guard_max":20,{bad}"#));
            assert_eq!(refused["error"], "invalid_payload", "{bad}");
        }
        assert_eq!(c.config().zones[2], zone);
        assert!(c.take_changes().is_empty());
        assert_eq!(answer(&mut c, r#""zone":48,"min":16"#)["error"], "unknown_zone");
        // A name is cleared as it is set; every other zone is as it was.
        answer(&mut c, &format!(r#""zone":2,"name":"{}""#, base64("")));
        assert!(c.config().zones[2].name.is_empty());
        assert_eq!(c.config().zones[3].policy, Policy::DEFAULT);
    }

    #[test]
    fn where_a_zone_is_is_set_from_the_page_and_leaves_the_zone_that_had_it() {
        use crate::config::Config;
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let mut answer = |c: &mut Coordinator, members: &str| -> serde_json::Value {
            let text = format!(r#"{{"type":"zone_settings",{members},"id":1}}"#);
            let ask = ask(&text).unwrap();
            let result = carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 0, &mut out).unwrap();
            serde_json::from_slice::<serde_json::Value>(result).unwrap()["error"].clone()
        };
        let path = |hops: &[u8]| Path::from_hops(hops).unwrap();
        let whole = r#""zone":2,"unit":"1-2","board":"1","channels":6,"channels_nc":4,"lengths":"80.5 0""#;
        assert_eq!(answer(&mut c, whole), serde_json::Value::Null);
        let zone = c.config().zones[2];
        assert_eq!(zone.unit, path(&[1, 2]));
        let on = Actuators { board: path(&[1]), channels: 0b110, nc: 0b100, ..Actuators::NONE };
        let mut lengths_dm = [0; CHANNELS];
        lengths_dm[1] = 805;
        assert_eq!(zone.actuators, Actuators { lengths_dm, ..on });
        assert!(c.has_news() && c.take_changes().zone(2));
        // Another zone takes its unit and one of its channels.
        assert_eq!(answer(&mut c, r#""zone":3,"unit":"1-2","board":"1","channels":4"#), serde_json::Value::Null);
        let [had, has] = [2, 3].map(|k| c.config().zones[k]);
        assert_eq!((had.unit, has.unit), (Path::HERE, path(&[1, 2])));
        assert_eq!((had.actuators.channels, had.actuators.nc, has.actuators.channels), (0b10, 0, 0b100));
        let changes = c.take_changes();
        assert!(changes.zone(2) && changes.zone(3));
        for bad in [
            r#""unit":"root""#,
            r#""unit":"""#,
            r#""unit":"16""#,
            r#""unit":"0""#,
            r#""unit":"1-""#,
            r#""unit":"+1-2""#,
            r#""unit":"01""#,
            r#""unit":7"#,
            r#""unit":"9-1""#,
            r#""unit":"15-15-15-15-15-15-15-15""#,
            r#""unit":"1-1-1-1-1-1-1-1-1""#,
            r#""board":null"#,
            r#""board":"9""#,
            r#""board":"15-15-15-15-15-15-15-15""#,
            r#""board":"root","channels":1073741824"#,
            r#""channels":-1"#,
            r#""channels":4294967296"#,
            r#""channels_nc":1"#,
            r#""channels_no":1"#,
            r#""channels":2,"channels_nc":2,"channels_no":2"#,
            r#""channels":2,"lengths":"1000.1""#,
            r#""channels":2,"lengths":"far""#,
            r#""channels":2,"lengths":"-1""#,
            r#""channels":2,"lengths":80.5"#,
            r#""channels":2,"lengths":"80.5 70""#,
            r#""channels":6,"lengths":"80.5""#,
            r#""lengths":"80.5""#,
        ] {
            assert_eq!(answer(&mut c, &format!(r#""zone":3,"min":16,{bad}"#)), "invalid_payload", "{bad}");
        }
        assert_eq!(c.config().zones[3], has);
        // None of each, which is set: a child that still holds one gives it up.
        let none = r#""zone":3,"unit":null,"board":"root","channels":0,"lengths":"""#;
        assert_eq!(answer(&mut c, none), serde_json::Value::Null);
        let zone = c.config().zones[3];
        assert!(zone.unit.is_here() && zone.unit_set() && zone.actuators_set());
        assert_eq!(zone.actuators, Actuators::NONE);
    }

    #[test]
    fn the_houses_settings_are_told_and_set_by_name() {
        use crate::config::Config;
        use heatbus_registers::enums::{Accent, DateFormat, Language};
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let mut answer = |c: &mut Coordinator, text: &str| -> serde_json::Value {
            let ask = ask(text).unwrap();
            serde_json::from_slice(carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 0, &mut out).unwrap())
                .unwrap()
        };
        let text = r#"{"type":"house_settings","id":1,"language":"english","date_format":"iso"}"#;
        assert_eq!(answer(&mut c, text)["error"], serde_json::Value::Null);
        let glass = c.config().house.appearance;
        assert_eq!(
            (glass.language, glass.date_format, glass.accent),
            (Language::English, DateFormat::Iso, Accent::Amber)
        );
        let changes = c.take_changes();
        assert!(changes.house() && c.has_news());
        assert_eq!(c.config().house.set.bits().count_ones(), 2, "only what the message has is set");
        for bad in [r#""language":"klingon""#, r#""accent":9"#, r#""time_format":null"#] {
            let text = format!(r#"{{"type":"house_settings","id":1,"clock_show":"time",{bad}}}"#);
            assert_eq!(answer(&mut c, &text)["error"], "invalid_payload", "{bad}");
        }
        assert_eq!(c.config().house.appearance, glass);
        let mut told = [0; MAX_MESSAGE];
        let told: serde_json::Value = serde_json::from_slice(house(&mut told, &c.config().house).unwrap()).unwrap();
        let wanted = serde_json::json!({
            "type": "house", "language": "english", "clock_show": "date_and_time", "time_format": "by_language",
            "date_format": "iso", "accent": "amber", "actuator_type": "normally_open", "tz_offset": 60, "dst_save": 60,
            "dst_start": 350, "dst_start_time": 120, "dst_end": 1050, "dst_end_time": 180,
        });
        assert_eq!(told, wanted);
    }

    #[test]
    fn the_time_zone_is_set_whole_and_only_where_it_is_one() {
        use crate::config::Config;
        use heatbus_control::time::{Dst, TimeZone, Transition};
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let mut answer = |c: &mut Coordinator, members: &str| -> serde_json::Value {
            let text = format!(r#"{{"type":"house_settings",{members},"id":1}}"#);
            let ask = ask(&text).unwrap();
            let result = carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 0, &mut out).unwrap();
            serde_json::from_slice::<serde_json::Value>(result).unwrap()["error"].clone()
        };
        let new_york = r#""tz_offset":-300,"dst_start":320,"dst_end":1110,"dst_end_time":120"#;
        assert_eq!(answer(&mut c, new_york), serde_json::Value::Null);
        let at_two = |month, week| Transition { month, week, weekday: 0, minute: 120 };
        let wanted =
            TimeZone { std_offset_min: -300, dst: Some(Dst { save_min: 60, start: at_two(3, 2), end: at_two(11, 1) }) };
        assert_eq!(c.config().house.time_zone(), wanted);
        assert!(c.take_changes().house() && c.has_news());
        for bad in [r#""dst_start":360"#, r#""dst_end":1057"#, r#""tz_offset":900"#, r#""tz_offset":-32768"#] {
            assert_eq!(answer(&mut c, &format!(r#""dst_save":30,{bad}"#)), "invalid_payload", "{bad}");
        }
        assert_eq!(c.config().house.time_zone(), wanted);
        // The daylight saving's days wait while it is off.
        assert_eq!(answer(&mut c, r#""dst_save":0"#), serde_json::Value::Null);
        assert_eq!(c.config().house.time_zone(), TimeZone { std_offset_min: -300, dst: None });
        assert_eq!(c.config().house.time_zone_words()[2], 320);
    }

    /// `text` in base64, as the page sends it.
    fn base64(text: &str) -> String {
        base64_of(text.as_bytes())
    }

    /// [`base64`] of any bytes.
    fn base64_of(bytes: &[u8]) -> String {
        let mut out = vec![0; bytes.len().div_ceil(3) * 4];
        let n = STANDARD.encode_slice(bytes, &mut out).unwrap();
        out.truncate(n);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_wifi_is_tried_and_a_time_server_set_from_the_page() {
        use crate::config::Config;
        use crate::network::trial::Outcome;
        let mut config = Config::DEFAULT;
        let home = Wifi::of(Text::of("home").unwrap(), Text::of("correct horse").unwrap()).unwrap();
        config.network = config.network.with_root(1).with_wifi(home);
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, config);
        let mut out = [0; MAX_MESSAGE];
        let mut answer = |c: &mut Coordinator, text: &str| -> serde_json::Value {
            let ask = ask(text).unwrap();
            let result = carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 1_000, &mut out).unwrap();
            serde_json::from_slice::<serde_json::Value>(result).unwrap()["error"].clone()
        };
        let mut wifi = |c: &mut Coordinator, ssid: &str, password: &str| {
            let (ssid, password) = (base64(ssid), base64(password));
            answer(c, &format!(r#"{{"type":"try_wifi","ssid":"{ssid}","password":"{password}","id":1}}"#))
        };
        assert_eq!(wifi(&mut c, "home", "correct horse"), "same_wifi");
        for (ssid, password) in [("", "correct horse"), ("new", "short"), (&*"x".repeat(33), "correct horse")] {
            assert_eq!(wifi(&mut c, ssid, password), "invalid_payload", "{ssid}");
        }
        assert!(!c.wifi_trial().running());
        // The longest of each, a comma and quotes among them.
        let longest = format!("a,\"{}", "ł".repeat(14)) + "x";
        assert_eq!(longest.len(), SSID_BYTES);
        assert_eq!(wifi(&mut c, &longest, &"a".repeat(64)), serde_json::Value::Null);
        let tried = c.wifi(3_000).unwrap();
        assert_eq!((tried.ssid.as_str(), tried.password.as_str()), (&*longest, &*"a".repeat(64)));
        assert_eq!(wifi(&mut c, "open", ""), serde_json::Value::Null, "an open network");
        assert_eq!(answer(&mut c, r#"{"type":"try_wifi","ssid":"b3Blbg==","id":1}"#), "invalid_payload");

        let ntp = format!(r#"{{"type":"ntp","server":"{}","id":1}}"#, base64("ntp.example"));
        assert_eq!(answer(&mut c, &ntp), serde_json::Value::Null);
        assert_eq!(c.config().network.ntp_setting(), Some("ntp.example"));
        assert!(c.take_changes().network());
        assert_eq!(answer(&mut c, r#"{"type":"ntp","id":1}"#), "invalid_payload");

        // Told, without a password.
        let told = |c: &Coordinator| -> serde_json::Value {
            let mut out = [0; MAX_MESSAGE];
            let text =
                network(&mut out, &c.config().network, c.network_status(), c.wifi_trial(), c.wifi_nearby()).unwrap();
            serde_json::from_slice(text).unwrap()
        };
        let before = serde_json::json!({
            "type": "network", "wifi": "home", "open": false, "state": "off", "address": null, "ntp": "ntp.example",
            "ntp_source": "none", "ntp_address": null, "scans": 0, "trying": true, "tried": null,
        });
        assert_eq!(told(&c), before);
        c.wifi(3_000);
        c.wifi_told(&Wifi::of(Text::of("open").unwrap(), Text::EMPTY).unwrap(), Ok(()), 4_000);
        assert!(c.wifi_reached(5_000));
        c.set_network_status(Status { address: Some([192, 168, 1, 20]), ..Status::OFF });
        let after = told(&c);
        assert_eq!((&after["wifi"], &after["open"]), (&"open".into(), &true.into()));
        assert_eq!((&after["address"], &after["trying"]), (&"192.168.1.20".into(), &false.into()));
        assert_eq!(after["tried"], serde_json::json!({ "wifi": "open", "outcome": Outcome::Kept.name() }));
        assert_eq!(answer(&mut c, r#"{"type":"ntp","server":"","id":1}"#), serde_json::Value::Null);
        assert_eq!(told(&c)["ntp"], serde_json::Value::Null);
    }

    #[test]
    fn the_broker_is_set_from_the_page_and_told_without_its_password() {
        use crate::config::Config;
        use heatbus_registers::enums::MqttState;
        let mut config = Config::DEFAULT;
        config.network = config.network.with_root(1);
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, config);
        c.set_network_status(Status { address: Some([192, 0, 2, 20]), ..Status::OFF });
        let told = |c: &Coordinator| -> serde_json::Value {
            let mut out = [0; MAX_MESSAGE];
            serde_json::from_slice(mqtt(&mut out, &c.config().network, c.network_status()).unwrap()).unwrap()
        };
        assert_eq!(
            told(&c),
            serde_json::json!({
                "type": "mqtt", "host": null, "user": null, "port": null, "tls": false, "check": true, "commands": true, "ca": false,
                "password": false, "prefix": "heatbus", "state": "off", "failed": null,
            })
        );
        let send = |c: &mut Coordinator, text: &str| -> serde_json::Value {
            let mut out = [0; MAX_MESSAGE];
            assert!(text.len() <= MAX_ASK, "{} bytes", text.len());
            let ask = ask(text).unwrap();
            let result = carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 0, &mut out).unwrap();
            serde_json::from_slice::<serde_json::Value>(result).unwrap()["error"].clone()
        };
        let set =
            |c: &mut Coordinator, members: &str| send(c, &format!(r#"{{"type":"mqtt_settings",{members},"id":1}}"#));
        let null = serde_json::Value::Null;
        let (host, user, password) = (base64("broker.lan"), base64("heatbus"), base64("s3,\"cret"));
        let all = format!(
            r#""host":"{host}","user":"{user}","password":"{password}","port":9883,"tls":true,"check":false,"commands":false,"prefix":"{}""#,
            base64("home/heating")
        );
        assert_eq!(set(&mut c, &all), null);
        assert!(c.take_changes().network());
        assert_eq!(c.config().network.mqtt().unwrap().password, "s3,\"cret");
        assert_eq!(
            told(&c),
            serde_json::json!({
                "type": "mqtt", "host": "broker.lan", "user": "heatbus", "port": 9883, "tls": true, "check": false, "commands": false,
                "ca": false, "password": true, "prefix": "home/heating", "state": "connecting", "failed": null,
            })
        );
        // What another setting's change leaves alone, and what a failure
        // told of the old settings is worth after it.
        c.set_network_status(c.network_status().with_mqtt(MqttState::Refused));
        assert_eq!(told(&c)["failed"], "refused");
        assert_eq!(set(&mut c, r#""port":null,"check":true"#), null);
        let now = told(&c);
        assert_eq!((&now["port"], &now["check"], &now["password"]), (&null, &true.into(), &true.into()));
        assert_eq!((&now["state"], &now["failed"]), (&"connecting".into(), &null));
        // All or nothing.
        let long = base64(&"x".repeat(MQTT_BYTES + 1));
        for bad in [
            r#""port":0"#.into(),
            r#""port":65535"#.into(),
            r#""port":70000"#.into(),
            r#""tls":1"#.into(),
            r#""host":"broker.lan""#.into(),
            format!(r#""host":"{long}""#),
            format!(r#""prefix":"{}""#, base64("a/#")),
        ] {
            let with_user = format!(r#""user":"{}",{bad}"#, base64("other"));
            assert_eq!(set(&mut c, &with_user), "invalid_payload", "{bad}");
            assert_eq!(told(&c), now, "{bad}");
        }

        // The longest certificate, and none.
        let mut der = [0xAA; CA_BYTES];
        der[..4].copy_from_slice(&[0x30, 0x82, 0x03, 0xFC]);
        let ca = |der: &[u8]| format!(r#"{{"type":"mqtt_ca","ca":"{}","id":4294967295}}"#, base64_of(der));
        assert_eq!(send(&mut c, &ca(&der)), null);
        assert_eq!(c.config().network.mqtt().unwrap().ca, Some(&der[..]));
        assert_eq!(told(&c)["ca"], true);
        assert_eq!(send(&mut c, &ca(&der[..1000])), "invalid_payload", "cut short");
        assert_eq!(send(&mut c, r#"{"type":"mqtt_ca","id":1}"#), "invalid_payload");
        assert_eq!(told(&c)["ca"], true, "a refused one changes nothing");
        assert_eq!(send(&mut c, &ca(&[])), null);
        assert_eq!(told(&c)["ca"], false);

        assert_eq!(set(&mut c, r#""host":"""#), null);
        assert_eq!((told(&c)["host"].clone(), told(&c)["state"].clone()), (null, "off".into()));
    }

    /// As [`the_longest_network_fits`].
    #[test]
    fn the_longest_broker_fits() {
        use heatbus_registers::enums::MqttState;
        let text = Text::of(&"\"".repeat(MQTT_BYTES));
        let prefix = Text::of(&"\"".repeat(PREFIX_BYTES));
        let change =
            MqttChange { host: text, user: text, password: text, prefix, port: Some(65534), ..MqttChange::default() };
        let set = Network::DEFAULT.with_root(1).with_mqtt(&change).unwrap();
        let status = Status::OFF.with_mqtt(MqttState::Unreachable).with_mqtt(MqttState::Connecting);
        assert!(mqtt(&mut [0; MAX_MESSAGE], &set, &status).is_some());
    }

    #[test]
    fn the_networks_around_are_searched_for_and_read_in_pages() {
        use crate::network::nearby::{List, NEARBY};
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, crate::config::Config::DEFAULT);
        let answer = |c: &mut Coordinator, text: &str| {
            let mut out = [0; MAX_MESSAGE];
            let ask = ask(text).unwrap();
            let result = carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 0, &mut out).expect("it fits");
            serde_json::from_slice::<serde_json::Value>(result).unwrap()
        };
        assert_eq!(answer(&mut c, r#"{"type":"wifi_nearby","place":0,"id":1}"#)["networks"], serde_json::json!([]));
        assert_eq!(answer(&mut c, r#"{"type":"wifi_scan","id":1}"#)["error"], serde_json::Value::Null);
        assert!(c.wifi_nearby_mut().due());
        // Every name as long as it can be, and each byte two in JSON.
        let mut list = List::EMPTY;
        for i in 0..NEARBY {
            let name = format!("{:\"<30}{i:02}", "");
            list.add(name.as_bytes(), -100 - i16::try_from(i).unwrap(), false);
        }
        c.wifi_nearby_mut().found(list);
        let mut read = Vec::new();
        loop {
            let text = format!(r#"{{"type":"wifi_nearby","place":{},"id":4294967295}}"#, read.len());
            let page = answer(&mut c, &text)["networks"].as_array().unwrap().clone();
            if page.is_empty() {
                break;
            }
            read.extend(page);
        }
        assert_eq!(read.len(), NEARBY);
        assert_eq!(read[17], serde_json::json!([format!("{:\"<30}17", ""), -117, false]));
        assert_eq!(answer(&mut c, r#"{"type":"wifi_nearby","id":1}"#)["error"], "invalid_payload");
    }

    /// Every text at its longest, and each byte a quote, which JSON writes
    /// as two.
    #[test]
    fn the_longest_network_fits() {
        use crate::network::trial::Outcome;
        let wifi = Wifi::of(Text::of(&"\"".repeat(SSID_BYTES)).unwrap(), Text::EMPTY).unwrap();
        let ntp = Text::of(&"\"".repeat(NTP_BYTES)).unwrap();
        let set = Network::DEFAULT.with_root(1).with_wifi(wifi).with_ntp_server(ntp);
        let mut trial = Trial::NONE;
        trial.ask(wifi, 0);
        trial.step(None, 2_000);
        trial.online(&wifi, 2_000);
        trial.reached(3_000).unwrap();
        let mut nearby = Nearby::NONE;
        for _ in 0..u8::MAX {
            nearby.found(crate::network::nearby::List::EMPTY);
        }
        let address = [255; 4];
        let status = Status { address: Some(address), ntp_server: Some((NtpSource::Default, address)), ..Status::OFF };
        let mut out = [0; MAX_MESSAGE];
        let text = network(&mut out, &set, &status, &trial, &nearby).unwrap();
        let more = "wrong_password".len() + "wrong_password".len();
        assert_eq!(Outcome::WrongPassword.name(), "wrong_password", "the longest outcome, and state");
        assert!(text.len() + more <= MAX_MESSAGE, "{} bytes", text.len());
    }

    #[test]
    fn the_rollout_is_held_let_run_and_tried_again_from_the_page() {
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, crate::config::Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let mut send = |c: &mut Coordinator, text: &str| -> serde_json::Value {
            let ask = ask(text).unwrap();
            serde_json::from_slice(carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 0, &mut out).unwrap())
                .unwrap()
        };
        let done = serde_json::json!({ "type": "result", "id": 1, "error": null });
        assert_eq!(send(&mut c, r#"{"type":"rollout_pause","pause":true,"id":1}"#), done);
        assert!(c.rollout_paused());
        assert_eq!(send(&mut c, r#"{"type":"rollout_pause","pause":false,"id":1}"#), done);
        assert!(!c.rollout_paused());
        assert_eq!(send(&mut c, r#"{"type":"rollout_pause","id":1}"#)["error"], "invalid_payload");
        assert_eq!(send(&mut c, r#"{"type":"rollout_pause","pause":1,"id":1}"#)["error"], "invalid_payload");
        let before = c.rollout_retry();
        assert_eq!(send(&mut c, r#"{"type":"rollout_retry","id":1}"#), done);
        assert_eq!(c.rollout_retry(), before.wrapping_add(1), "a change of the counter lifts a halt");
    }

    /// The longest result: a week read under the longest `id`.
    #[test]
    fn a_week_read_fits_a_message() {
        use crate::config::Config;
        use crate::coordinator::tests::BOARD;
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let ask = Ask { id: u32::MAX, asked: Ok(Asked::ReadWeek(47)), dry: false };
        let text = carry_out(&ask, b"", &mut c, &[], &mut Receiver::new(), 0, &mut out).expect("it fits");
        assert!(text.len() <= MAX_MESSAGE && text.len() > WEEK_CHARS);
    }

    /// The root's answer to the message `text`, which is one the page may send.
    fn told(c: &mut Coordinator, text: &str) -> serde_json::Value {
        let mut out = [0; MAX_MESSAGE];
        assert!(text.len() <= MAX_ASK, "{} bytes", text.len());
        let ask = ask(text).unwrap();
        let result = carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 0, &mut out).expect("it fits");
        serde_json::from_slice(result).unwrap()
    }

    /// [`told`], where it only sets something: its error.
    fn sent(c: &mut Coordinator, text: &str) -> serde_json::Value {
        told(c, text)["error"].clone()
    }

    #[test]
    fn away_is_begun_and_ended_and_told() {
        use serde_json::{Value, json};
        let mut config = crate::config::Config::DEFAULT;
        for (k, zone) in config.zones.iter_mut().enumerate() {
            let hop = u8::try_from(k % 15 + 1).unwrap();
            zone.set_unit(Path::from_hops(&[1, hop, u8::try_from(k / 15 + 1).unwrap()]).unwrap());
        }
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, config);
        let shown = |c: &Coordinator| -> Value {
            let mut out = [0; MAX_MESSAGE];
            serde_json::from_slice(away(&mut out, &View { c, ports: &[], now_ms: 0 }).expect("it fits")).unwrap()
        };
        let none = json!({ "type": "away", "value": 15, "until": null, "rooms": [], "waiting": [] });
        assert_eq!(shown(&c), none);
        let begin = r#"{"type":"away","value":12.5,"minutes":1440,"id":1}"#;
        assert_eq!(sent(&mut c, begin), "no_clock");
        c.clock_mut().set(0, 0);
        for bad in [r#""value":12.5"#, r#""minutes":60"#, r#""value":31,"minutes":60"#, r#""value":12,"minutes":0"#] {
            assert_eq!(sent(&mut c, &format!(r#"{{"type":"away",{bad},"id":1}}"#)), "invalid_payload", "{bad}");
        }
        assert_eq!(sent(&mut c, begin), Value::Null);
        // Every room there is, none of which answers: the longest there is.
        let told = shown(&c);
        assert_eq!((&told["value"], &told["until"]), (&json!(12.5), &json!("2000-01-02T00:00:00Z")));
        assert_eq!((told["waiting"].as_array().unwrap().len(), &told["rooms"]), (ZONES, &json!([])));
        assert_eq!(sent(&mut c, r#"{"type":"end_away","id":2}"#), Value::Null);
        assert_eq!(shown(&c)["until"], Value::Null);
        assert_eq!(shown(&c)["value"], 12.5, "remembered");
    }

    #[test]
    fn what_was_set_is_told_apart_from_the_defaults() {
        use serde_json::{Value, json};
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, crate::config::Config::DEFAULT);
        let read = |c: &mut Coordinator, kind: &str| told(c, &format!(r#"{{"type":"{kind}","id":1}}"#));
        let zone = |c: &mut Coordinator, k: usize| told(c, &format!(r#"{{"type":"read_zone","zone":{k},"id":1}}"#));
        assert_eq!(read(&mut c, "read_house"), json!({ "type": "result", "id": 1, "error": null, "set": {} }));
        assert_eq!(zone(&mut c, 0), json!({ "type": "result", "id": 1, "error": null, "zone": null }));
        // At the default's value too: it was set.
        let house = r#"{"type":"house_settings","accent":"amber","tz_offset":-210,"id":1}"#;
        assert_eq!(sent(&mut c, house), Value::Null);
        assert_eq!(read(&mut c, "read_house")["set"], json!({ "accent": "amber", "tz_offset": -210 }));
        let settings = format!(
            r#"{{"type":"zone_settings","zone":5,"name":"{}","min":16.5,"guard":false,"mode":"manual","normal":21,"unit":null,"board":"1","channels":3,"channels_nc":2,"lengths":"42.5 0","id":1}}"#,
            base64_of(Name::of("Dół \"A\"").unwrap().bytes())
        );
        assert_eq!(sent(&mut c, &settings), Value::Null);
        let first = zone(&mut c, 0);
        // The mode, which a backup from before 27.12.2026 still names, counts for nothing.
        let set = json!({
            "min": 16.5, "guard": 0, "normal": 21, "unit": null, "board": "1", "channels": 3,
            "channels_nc": 2, "channels_no": 0, "lengths": [42.5, null],
        });
        assert_eq!(
            (&first["zone"], &first["name"], &first["week"], &first["set"]),
            (&json!(5), &json!("Dół \"A\""), &json!(false), &set)
        );
        // A week alone counts too.
        let mut week = Week::NORMAL;
        week.set(3, Level::new(1).unwrap());
        assert!(c.set_week(9, &[Some(DeciCelsius(150)), None, None, None, None, None, None], &week, By::Page));
        let next = zone(&mut c, 6);
        assert_eq!((&next["zone"], &next["week"], &next["set"]), (&json!(9), &json!(true), &json!({})));
        assert_eq!(zone(&mut c, 10)["zone"], Value::Null);
        assert_eq!(told(&mut c, r#"{"type":"read_zone","zone":48,"id":1}"#)["error"], "unknown_zone");

        let none =
            json!({ "type": "result", "id": 1, "error": null, "root": null, "wifi": "", "ntp": "", "frame": "" });
        assert_eq!(read(&mut c, "read_network"), none);
        let mqtt = json!({
            "type": "result", "id": 1, "error": null, "host": "", "user": "", "prefix": "", "port": null, "tls": null,
            "check": null,
            "commands": null,
        });
        assert_eq!(read(&mut c, "read_mqtt"), mqtt);
        let frame = |frame: &str| format!(r#"{{"type":"admin_frame","frame":"{}","id":1}}"#, base64(frame));
        assert_eq!(sent(&mut c, &frame("https://ha.example")), Value::Null);
        assert_eq!(sent(&mut c, &frame("a; script-src *")), "invalid_payload", "it would end the directive");
        assert_eq!(read(&mut c, "read_network")["frame"], "https://ha.example");
        assert_eq!(sent(&mut c, &frame("")), Value::Null);
        assert_eq!(read(&mut c, "read_network"), none);
        let broker = format!(
            r#"{{"type":"mqtt_settings","host":"{}","password":"{}","tls":false,"check":true,"commands":true,"id":1}}"#,
            base64("broker.lan"),
            base64("secret")
        );
        assert_eq!(sent(&mut c, &broker), Value::Null);
        let told = read(&mut c, "read_mqtt");
        assert_eq!((&told["host"], &told["tls"], &told["check"]), (&json!("broker.lan"), &json!(false), &json!(true)));
        assert_eq!(told["commands"], true, "set, though the default");
        assert!(!told.to_string().contains("secret"));
        assert_eq!(
            sent(&mut c, r#"{"type":"mqtt_settings","tls":null,"check":null,"commands":null,"id":1}"#),
            Value::Null
        );
        let told = read(&mut c, "read_mqtt");
        assert_eq!((&told["tls"], &told["check"], &told["commands"]), (&Value::Null, &Value::Null, &Value::Null));
    }

    #[test]
    fn a_restart_and_a_units_calibration_are_asked_by_the_devices_path() {
        use crate::config::Config;
        use heatbus_registers::enums::Command;
        use serde_json::Value;
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, Config::DEFAULT);
        let mut b = crate::poll::tests::bench();
        b.run_until(3_000);
        let ports = vec![Port::RoomUnit(b.poller)];
        let ask_with = |c: &mut Coordinator, ports: &[Port], text: &str| -> Value {
            let mut out = [0; MAX_MESSAGE];
            let ask = ask(text).unwrap();
            let result = carry_out(&ask, text.as_bytes(), c, ports, &mut Receiver::new(), 3_000, &mut out).unwrap();
            serde_json::from_slice::<Value>(result).unwrap()["error"].clone()
        };
        let offsets = r#"{"type":"board_settings","path":"1","cal_temp":-0.35,"cal_rh":1.5,"id":1}"#;
        assert_eq!(ask_with(&mut c, &ports, offsets), Value::Null);
        assert_eq!(c.down_pending(&ports, 3_000) & heatbus_registers::bits::down_pending::BOARD, 1 << 3);
        for (text, why) in [
            (r#"{"type":"board_settings","path":"1","port_1":"room_unit","id":1}"#, "invalid_payload"),
            (r#"{"type":"board_settings","path":"root","cal_temp":1,"id":1}"#, "invalid_payload"),
            (r#"{"type":"board_settings","path":"1","cal_temp":10,"id":1}"#, "invalid_payload"),
            (r#"{"type":"board_settings","path":"2","cal_temp":1,"id":1}"#, "unreachable"),
            (r#"{"type":"restart","path":"2","id":1}"#, "unreachable"),
            (r#"{"type":"restart","id":1}"#, "invalid_payload"),
            // No restore restarts anything.
            (r#"{"type":"restart","path":"root","dry":true,"id":1}"#, "invalid_payload"),
        ] {
            assert_eq!(ask_with(&mut c, &ports, text), why, "{text}");
        }
        assert_eq!(c.take_command(), None);
        // A coordinator's name: the root's own, and one for a place where
        // no board answers yet; never a room unit's.
        let name = |name: &str| {
            let mut bytes = [0; NAME_BYTES];
            bytes[..name.len()].copy_from_slice(name.as_bytes());
            base64_of(&bytes)
        };
        let named = |path: &str, text: &str, more: &str| {
            format!(r#"{{"type":"board_settings","path":"{path}","name":"{}"{more},"id":1}}"#, name(text))
        };
        assert_eq!(ask_with(&mut c, &ports, &named("root", "Piwnica", r#","min_open":30"#)), Value::Null);
        assert_eq!(ask_with(&mut c, &ports, &named("2", "Parter", "")), Value::Null);
        assert_eq!(ask_with(&mut c, &ports, &named("2-1", "Piętro", r#","dry":true"#)), Value::Null);
        let kept = c.config().names;
        let at = |hops: &[u8]| kept.of(Path::from_hops(hops).unwrap());
        assert_eq!((kept.own.as_str(), at(&[2]).as_str(), at(&[2, 1]).as_str()), ("Piwnica", "Parter", ""));
        assert_eq!(c.config().manifold.min_open_dm, 300, "with the rest of the message");
        for (text, why) in [
            (named("1", "x", ""), "invalid_payload"),
            (named("9", "x", ""), "invalid_payload"),
            (named("root", "x", r#","min_open":-1"#), "invalid_payload"),
            (r#"{"type":"board_settings","path":"root","name":"x","id":1}"#.to_owned(), "invalid_payload"),
        ] {
            assert_eq!(ask_with(&mut c, &ports, &text), why, "{text}");
        }
        assert_eq!(c.config().names, kept, "all or none");
        assert_eq!(ask_with(&mut c, &ports, &named("2", "", "")), Value::Null);
        assert!(c.config().names.of(Path::from_hops(&[2]).unwrap()).is_empty(), "taken away");
        assert_eq!(ask_with(&mut c, &ports, r#"{"type":"restart","path":"1","id":1}"#), Value::Null);
        assert_eq!(c.take_command(), None, "the unit's, not the root's");
        assert_eq!(ask_with(&mut c, &ports, r#"{"type":"restart","path":"root","id":1}"#), Value::Null);
        assert_eq!(c.take_command(), Some(Command::Reboot));
    }

    #[test]
    fn valves_are_tested_by_a_boards_channel_or_by_a_room() {
        use crate::config::{Actuators, Config};
        use serde_json::Value;
        let mut config = Config::DEFAULT;
        config.zones[5].set_actuators(Actuators { channels: 0b110, ..Actuators::NONE });
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, config);
        let ask_with = |c: &mut Coordinator, text: &str| -> (Value, Option<ValveTest>) {
            let mut out = [0; MAX_MESSAGE];
            let text = format!(r#"{{"type":"valve_test",{text},"id":1}}"#);
            let ask = ask(&text).unwrap();
            let result = carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), 1_000, &mut out).unwrap();
            let error = serde_json::from_slice::<Value>(result).unwrap()["error"].clone();
            (error, c.outputs().test())
        };
        let opened = r#""path":"root","channel":2,"open":true,"minutes":10"#;
        assert_eq!(ask_with(&mut c, opened), ("no_clock".into(), None));
        c.clock_mut().set(0, 900_000_000);
        c.advance(1_000, &mut []);
        let test = |tested, open, minutes: u64| ValveTest::new(tested, open, 900_000_001 + minutes * 60);
        let ten = test(Tested::Channel(2), true, 10);
        assert_eq!(ask_with(&mut c, opened), (Value::Null, ten));
        for (text, why) in [
            (r#""path":"root","channel":31,"open":true,"minutes":10"#, "invalid_payload"),
            (r#""path":"root","channel":32,"open":true,"minutes":10"#, "invalid_payload"),
            (r#""path":"root","channel":-1,"open":true,"minutes":10"#, "invalid_payload"),
            (r#""path":"root","channel":2,"open":true"#, "invalid_payload"),
            (r#""path":"root","channel":2,"open":true,"minutes":0"#, "invalid_payload"),
            (r#""path":"root","channel":2,"open":true,"minutes":481"#, "invalid_payload"),
            (r#""path":"root","channel":2,"minutes":10"#, "invalid_payload"),
            (r#""path":"root","open":false,"minutes":10"#, "invalid_payload"),
            (r#""channel":2,"open":false,"minutes":10"#, "invalid_payload"),
            (r#""path":"root","zone":5,"open":false,"minutes":10"#, "invalid_payload"),
            (r#""zone":6,"open":false,"minutes":10"#, "invalid_payload"),
            (r#""zone":48,"open":false,"minutes":10"#, "unknown_zone"),
            (r#""path":"root","channel":2,"open":false,"minutes":10,"dry":true"#, "invalid_payload"),
            (r#""path":"1","channel":2,"open":false,"minutes":10"#, "unreachable"),
        ] {
            assert_eq!(ask_with(&mut c, text), (why.into(), ten), "{text}");
        }
        let room = ask_with(&mut c, r#""zone":5,"open":false,"minutes":480"#);
        assert_eq!(room, (Value::Null, test(Tested::Zone(5), false, 480)));
        assert_eq!(ask_with(&mut c, r#""path":"root","open":null"#), (Value::Null, None));
    }

    #[test]
    fn default_takes_a_setting_back() {
        use crate::config::{Config, House};
        use serde_json::Value;
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, Config::DEFAULT);
        let set = [
            r#"{"type":"house_settings","accent":"blue","tz_offset":-300,"id":1}"#,
            r#"{"type":"zone_settings","zone":2,"min":16,"guard":false,"normal":21,"unit":"1","board":"root","channels":1,"lengths":"10","id":1}"#,
            r#"{"type":"board_settings","path":"root","min_open":30,"id":1}"#,
        ];
        for text in set {
            assert_eq!(sent(&mut c, text), Value::Null, "{text}");
        }
        assert!(c.config().house != House::DEFAULT && c.config().manifold.min_open_dm == 300);
        let back = [
            r#"{"type":"house_settings","accent":"default","tz_offset":"default","id":1}"#,
            r#"{"type":"zone_settings","zone":2,"min":"default","guard":"default","normal":"default","unit":"default","board":"default","id":1}"#,
            r#"{"type":"board_settings","path":"root","min_open":"default","id":1}"#,
        ];
        for text in back {
            assert_eq!(sent(&mut c, text), Value::Null, "{text}");
        }
        // Where it was changed from, and that it is owed below until the
        // next step, are no settings.
        let zone = Zone { changed: Changes::NONE, owed: Owed::NONE, ..c.config().zones[2] };
        assert_eq!((c.config().house, zone), (House::DEFAULT, Zone::DEFAULT));
        let normal = c.config().zones[2].changed.of(Level::NORMAL);
        assert_eq!(normal.by, By::Page, "Normal's temperature went back to its default, from the page");
        assert_eq!(c.config().manifold, crate::config::Manifold::DEFAULT);
        let read = told(&mut c, r#"{"type":"read_zone","zone":0,"id":1}"#);
        assert_eq!(read["zone"], Value::Null, "a backup lists no zone");
        // A port's mode has no default but `unconfigured`.
        let port = r#"{"type":"board_settings","path":"root","port_1":"default","id":1}"#;
        assert_eq!(sent(&mut c, port), "invalid_payload");
    }

    #[test]
    fn a_dry_ask_is_answered_as_it_would_be_and_changes_nothing() {
        use crate::config::Config;
        use serde_json::Value;
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, Config::DEFAULT);
        let (server, name) = (base64("ntp.example"), base64(&"\0".repeat(NAME_BYTES)));
        let (week, layout) =
            (cells(&Week::NORMAL), STANDARD.encode_slice(Layout::DEFAULT.bytes(), &mut [0; LAYOUT_CHARS]));
        assert_eq!(layout, Ok(LAYOUT_CHARS));
        let taken = [
            r#""type":"house_settings","accent":"blue""#.to_owned(),
            format!(r#""type":"zone_settings","zone":2,"min":16,"unit":"1","name":"{name}""#),
            r#""type":"board_settings","path":"root","min_open":30,"port_1":"room_unit""#.to_owned(),
            format!(r#""type":"week","zone":2,"cells":"{week}""#),
            format!(r#""type":"shared_week","week":5,"name":"{}","cells":"{week}""#, base64_of(&[b'x'; NAME_BYTES])),
            // One that the message before it would have brought.
            r#""type":"follow","zone":2,"week":5,"level_1":18"#.to_owned(),
            format!(r#""type":"ntp","server":"{server}""#),
            format!(r#""type":"admin_frame","frame":"{server}""#),
            format!(r#""type":"mqtt_settings","host":"{server}","tls":true"#),
            format!(r#""type":"mqtt_ca","ca":"{}""#, base64_of(&[0x30, 1, 0])),
        ];
        for members in &taken {
            let ask = format!(r#"{{{members},"dry":true,"id":1}}"#);
            assert_eq!(
                told(&mut c, &ask),
                serde_json::json!({ "type": "result", "id": 1, "error": null }),
                "{members}"
            );
        }
        assert!(*c.config() == Config::DEFAULT && c.take_changes().is_empty() && !c.has_news());
        for (members, why) in [
            (r#""type":"house_settings","accent":"mauve""#, "invalid_payload"),
            (r#""type":"zone_settings","zone":2,"min":20,"max":18"#, "invalid_payload"),
            (r#""type":"zone_settings","zone":2,"name":"x""#, "invalid_payload"),
            (r#""type":"board_settings","path":"root","port_1":"actuator_out""#, "invalid_payload"),
            (r#""type":"board_settings","path":"2","min_open":30"#, "unreachable"),
            (r#""type":"week","zone":2,"cells":"AAAA""#, "invalid_payload"),
            (r#""type":"mqtt_ca","ca":"AAAA""#, "invalid_payload"),
            // What no restore sends is never carried out by mistake.
            (r#""type":"rollout_pause","pause":true"#, "invalid_payload"),
            (r#""type":"normal","zone":2,"value":20"#, "invalid_payload"),
        ] {
            assert_eq!(sent(&mut c, &format!(r#"{{{members},"dry":true,"id":1}}"#)), why, "{members}");
        }
        assert!(!c.rollout_paused() && *c.config() == Config::DEFAULT);
        let odd = r#"{"type":"house_settings","accent":"blue","dry":1,"id":1}"#;
        assert_eq!(sent(&mut c, odd), "invalid_payload");
        assert_eq!(sent(&mut c, r#"{"type":"house_settings","accent":"blue","dry":false,"id":1}"#), Value::Null);
        assert_eq!(c.config().house.set.bits().count_ones(), 1);
    }

    #[test]
    fn a_certificate_is_read_back_in_pages() {
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, crate::config::Config::DEFAULT);
        let mut der = [0xAA; CA_BYTES];
        der[..4].copy_from_slice(&[0x30, 0x82, 0x03, 0xFC]);
        assert!(sent(&mut c, &format!(r#"{{"type":"mqtt_ca","ca":"{}","id":1}}"#, base64_of(&der))).is_null());
        let mut read = Vec::new();
        loop {
            let text = format!(r#"{{"type":"read_ca","place":{},"id":4294967295}}"#, read.len());
            let mut page = [0; CA_PAGE];
            let n = STANDARD.decode_slice(told(&mut c, &text)["ca"].as_str().unwrap(), &mut page).unwrap();
            if n == 0 {
                break;
            }
            read.extend_from_slice(&page[..n]);
        }
        assert_eq!(read, der);
        assert_eq!(sent(&mut c, r#"{"type":"read_ca","id":1}"#), "invalid_payload");
    }

    /// Every text at its longest, and each byte a quote, which JSON writes
    /// as two.
    #[test]
    fn the_longest_of_what_was_set_fits() {
        use crate::config::Config;
        let mut config = Config::DEFAULT;
        let quotes = |n: usize| "\"".repeat(n);
        let far = Path::from_hops(&[15, 15, 15, 15, 15, 15, 15, 14]).unwrap();
        let zone = &mut config.zones[47];
        zone.name = Name::of(&quotes(NAME_BYTES)).unwrap();
        zone.week.set(0, Level::new(1).unwrap());
        zone.others = [Some(DeciCelsius(300)); LEVELS - 1];
        zone.set = Set::first(Zone::SETTINGS.len());
        zone.set_unit(far);
        zone.set_actuators(Actuators {
            board: far,
            channels: u32::MAX,
            nc: 0x5555_5555,
            no: 0xAAAA_AAAA,
            lengths_dm: [9_999; CHANNELS],
        });
        zone.policy.override_duration_s = 65_534;
        config.house.set = Set::first(House::SETTINGS.len());
        let change = MqttChange {
            host: Text::of(&quotes(MQTT_BYTES)),
            user: Text::of(&quotes(MQTT_BYTES)),
            prefix: Text::of(&quotes(PREFIX_BYTES)),
            port: Some(65_534),
            tls: Some(Switch::Off),
            insecure: Some(Switch::On),
            ..MqttChange::default()
        };
        let wifi = Wifi::of(Text::of(&quotes(SSID_BYTES)).unwrap(), Text::EMPTY).unwrap();
        config.network = Network::DEFAULT.with_root(1).with_wifi(wifi).with_mqtt(&change).unwrap();
        config.network = config.network.with_ntp_server(Text::of(&quotes(NTP_BYTES)).unwrap());
        config.network = config.network.with_admin_frame(Text::of(&quotes(FRAME_BYTES)).unwrap()).unwrap();
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, config);
        let room = |told: serde_json::Value| MAX_MESSAGE - told.to_string().len();
        let zone = told(&mut c, r#"{"type":"read_zone","zone":0,"id":4294967295}"#);
        assert_eq!(zone["set"].as_object().unwrap().len(), Zone::SETTINGS.len() + 6);
        // Its six numbers at their defaults here may each be two characters longer, `30.5` for `30`.
        assert!(room(zone) >= 6 * 2);
        let house = told(&mut c, r#"{"type":"read_house","id":4294967295}"#);
        assert_eq!(house["set"].as_object().unwrap().len(), House::SETTINGS.len());
        assert!(room(house) >= 200, "the longest names are longer than the defaults'");
        for kind in ["read_network", "read_mqtt"] {
            told(&mut c, &format!(r#"{{"type":"{kind}","id":4294967295}}"#));
        }
    }
}
