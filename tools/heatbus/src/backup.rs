//! A backup of the house's configuration as the coordinator at the port
//! holds it (§4.9, owner 15.12.2026: nothing above the root holds a copy),
//! as a TOML file a person can read and edit: the house's settings, each
//! zone's settings, name, room unit, actuators and week, the
//! coordinator's ports' modes and its minimum open pipe length, the rooms'
//! groups on the admin page, the weeks that rooms share with the rooms that
//! follow each, and the root's network without the Wi-Fi's and
//! the MQTT broker's passwords, which a restore leaves as they are (a file
//! is no place for them).
//!
//! Only what was set is written, in the settings' friendly names and
//! values, so a restore leaves everything else at the firmware's defaults,
//! as the stored configuration does (§12.8). A restore makes the
//! coordinator hold what the file says: what it lists is written, and what
//! is set on the coordinator but not in the file is reset, but for the
//! modes of its ports, one of which the PC may be talking through. As so
//! much is reset, a file with anything unknown in it, or with nothing, is
//! refused as no backup, and the whole file is checked before the first
//! write.
//!
//! The modes of ports below the coordinator at the port are not kept: each
//! coordinator finds them (§4.9). What the actuator channels drive is the
//! zones', so it is kept for every board of the tree. The minimum open pipe
//! length of each coordinator below is its own, so it is read from it, 0
//! included, and a restore sets it there; one that the file does not name
//! keeps its own, and one that does not answer is told
//! ([`Taken::untold`], [`restore`]) rather than ending the backup.
//!
//! What a room unit adds to its sensors' readings is the unit's own too,
//! and kept the same way (28.12.2026): each unit is in the file, with those
//! of its offsets that are not 0, and a restore makes the others 0. They
//! belong to the sensors, not to the place: after a unit was replaced, a
//! restore gives the new one the old one's. A file without units, as one
//! from before then, leaves theirs as they are.
//!
//! The weeks that rooms share are in every backup, also those the firmware
//! brought, and an empty list where there are none: so one that was taken
//! away stays away. A file without them is from before there were any
//! (27.12.2026): the coordinator keeps those it has, and each room has the
//! file's week as its own. A room that follows one has its shape, whatever
//! the room's own `week` in the file says.
//!
//! The root's admin page writes and reads the same file
//! (`admin-page/src/lib/backup.ts`): `tests/data/house.toml` is one that
//! both are tested on.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use heatbus_control::levels::{LEVELS, Others, Week};
use heatbus_modbus_cli::week;
use heatbus_node::config::{Actuators, ZONES};
use heatbus_node::layout::{GROUPS, Layout};
use heatbus_node::name::{NAME_BYTES, Name};
use heatbus_node::network;
use heatbus_node::shared_weeks::{SharedWeek, WEEKS};
use heatbus_protocol::path::Path;
use heatbus_registers::bits::{error_flags, network_set};
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{DeviceType, PortMode};
use serde::{Deserialize, Serialize};

use crate::cert;
use crate::net::{Network, SharedWeeksPage, ZonePage};
use crate::setting::{self, Setting};

/// A backup file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    /// The house's settings that were set, by friendly name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub house: BTreeMap<String, String>,
    /// The ports with a mode, by number.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ports: BTreeMap<String, PortBackup>,
    /// What the coordinator is called, where it has a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The coordinator's minimum open pipe length (§10.6), where it holds
    /// any open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_open: Option<String>,
    /// The root's network, where anything of it was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkBackup>,
    /// The rooms' groups on the admin page, in the order it shows them.
    #[serde(default, rename = "group", skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<GroupBackup>,
    /// The weeks that rooms share (§8.7); `None` in a file from before them.
    #[serde(default, rename = "shared_week", skip_serializing_if = "Option::is_none")]
    pub shared_weeks: Option<Vec<SharedWeekBackup>>,
    /// The coordinators below, each with what is its own.
    #[serde(default, rename = "board", skip_serializing_if = "Vec::is_empty")]
    pub boards: Vec<BoardBackup>,
    /// The room units, each with what is its own.
    #[serde(default, rename = "unit", skip_serializing_if = "Vec::is_empty")]
    pub units: Vec<UnitBackup>,
    /// The zones with anything set, a name or a week.
    #[serde(default, rename = "zone", skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<ZoneBackup>,
}

/// The root's network in a backup, without the password.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkBackup {
    /// Whether the coordinator is the root, where that was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<bool>,
    /// The Wi-Fi network's name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub wifi: String,
    /// The NTP server.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ntp: String,
    /// The MQTT broker.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mqtt: String,
    /// The MQTT broker's port, where set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mqtt_port: Option<u16>,
    /// Whether to talk to the broker over TLS, where set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mqtt_tls: Option<bool>,
    /// Whether to check the broker's certificate, where set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mqtt_tls_check: Option<bool>,
    /// Whether to take commands over MQTT, where set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mqtt_commands: Option<bool>,
    /// The owner's root certificate for the broker, as PEM.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mqtt_ca: String,
    /// The MQTT user.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mqtt_user: String,
    /// The MQTT topics' prefix.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mqtt_prefix: String,
    /// The origins that may frame the admin page. The admin page's keys
    /// and its password are never in a backup: a restored root makes its
    /// own keys, and keeps its password, as with the Wi-Fi's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub admin_frame: String,
}

impl NetworkBackup {
    /// Check its texts' lengths and its certificate: the latter's DER, empty
    /// for none.
    fn checked(&self) -> Result<Vec<u8>> {
        let texts = [
            ("wifi", &self.wifi, network::SSID_BYTES),
            ("ntp", &self.ntp, network::NTP_BYTES),
            ("mqtt", &self.mqtt, network::MQTT_BYTES),
            ("mqtt_user", &self.mqtt_user, network::MQTT_BYTES),
            ("mqtt_prefix", &self.mqtt_prefix, network::PREFIX_BYTES),
            ("admin_frame", &self.admin_frame, network::FRAME_BYTES),
        ];
        for (key, text, bytes) in texts {
            anyhow::ensure!(
                text.len() <= bytes && !text.contains('\0'),
                "{key}: at most {bytes} bytes, none of them 0"
            );
        }
        if self.mqtt_ca.is_empty() {
            return Ok(Vec::new());
        }
        cert::from_pem(&self.mqtt_ca).and_then(cert::checked).context("mqtt_ca")
    }
}

/// A coordinator below the one at the port, in a backup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardBackup {
    /// Its path from the coordinator at the port: "2,1".
    pub path: String,
    /// What it is called, where it has a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its minimum open pipe length (§10.6): "30.0 m".
    pub min_open: String,
}

/// A room unit, in a backup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitBackup {
    /// Its path from the coordinator at the port: "2,1".
    pub path: String,
    /// What it adds to its sensors' readings, by friendly name
    /// ([`setting::UNIT`]), those that are not 0.
    #[serde(flatten)]
    pub offsets: BTreeMap<String, String>,
}

/// A room unit's offsets, in the order of [`setting::UNIT`].
type Offsets = [u16; setting::UNIT.len()];

impl UnitBackup {
    /// The unit at `path` with its offsets `words`, and those of them left
    /// out, in words: beyond what their registers take, as only a unit on a
    /// firmware from before those limits holds them. No restore takes them.
    fn of(path: Path, words: Offsets) -> (UnitBackup, Vec<String>) {
        let (mut set, mut beyond) = (0, Vec::new());
        for (i, (setting, &word)) in setting::UNIT.iter().zip(&words).enumerate() {
            if !setting.reg.accepts(word.into()) {
                beyond.push(format!("{} {}", setting.key, setting.show(word)));
            } else if word != 0 {
                set |= 1 << i;
            }
        }
        (UnitBackup { path: unit_text(path), offsets: set_settings(&setting::UNIT, &words, set) }, beyond)
    }
}

/// The room units of a backup, checked: where each is, none where one of
/// `boards` is, and its offsets.
fn checked_units(units: &[UnitBackup], boards: &[(Path, Name, u16)]) -> Result<Vec<(Path, Offsets)>> {
    let mut out: Vec<(Path, Offsets)> = Vec::new();
    for unit in units {
        let what = || format!("unit {:?}", unit.path);
        let path = unit.path.parse::<Path>().with_context(what)?;
        anyhow::ensure!(!path.is_here(), "{}: a room unit's path, as 1 or 2,1", what());
        anyhow::ensure!(out.iter().all(|&(p, _)| p != path), "{}: in it twice", what());
        anyhow::ensure!(boards.iter().all(|&(p, ..)| p != path), "{}: a coordinator in it too", what());
        let mut words = [0; setting::UNIT.len()];
        for (i, word) in wanted(&setting::UNIT, &unit.offsets, 0).with_context(what)? {
            words[i] = word;
        }
        out.push((path, words));
    }
    Ok(out)
}

/// The name `name` of a backup, checked; none is no name.
fn checked_name(name: Option<&str>) -> Result<Name> {
    let name = name.unwrap_or_default();
    Name::of(name).ok_or_else(|| anyhow::anyhow!("name {name:?}: up to 24 bytes of text on one line"))
}

/// The boards of a backup, checked: where each is, its name and its length.
fn checked_boards(boards: &[BoardBackup]) -> Result<Vec<(Path, Name, u16)>> {
    let mut out: Vec<(Path, Name, u16)> = Vec::new();
    for board in boards {
        let what = || format!("board {:?}", board.path);
        let path = board.path.parse::<Path>().with_context(what)?;
        anyhow::ensure!(!path.is_here(), "{}: a coordinator below, as 2,1", what());
        anyhow::ensure!(out.iter().all(|&(p, ..)| p != path), "{}: in it twice", what());
        let name = checked_name(board.name.as_deref()).with_context(what)?;
        out.push((path, name, setting::MIN_OPEN.parse(&board.min_open).with_context(what)?));
    }
    Ok(out)
}

/// A group of rooms in a backup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupBackup {
    /// Its name.
    pub name: String,
    /// Its zones' numbers, in the order the page shows them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<usize>,
}

/// The groups of `layout`, as a backup lists them.
fn groups_of(layout: &Layout) -> Vec<GroupBackup> {
    let named = (0..GROUPS).filter_map(|g| Some((g, layout.name(g)?)));
    named
        .map(|(g, name)| {
            let mut zones: Vec<usize> = (0..ZONES).filter(|&k| layout.group_of(k) == Some(g)).collect();
            zones.sort_by_key(|&k| layout.position(k));
            GroupBackup { name: name.as_str().to_owned(), zones }
        })
        .collect()
}

/// The layout with the groups a backup lists, checked.
fn checked_groups(groups: &[GroupBackup]) -> Result<Layout> {
    anyhow::ensure!(groups.len() <= GROUPS, "[[group]]: at most {GROUPS} groups");
    let mut layout = Layout::DEFAULT;
    let mut seen = BTreeSet::new();
    for (g, group) in groups.iter().enumerate() {
        let what = || format!("group {:?}", group.name);
        let name = Name::of(&group.name)
            .filter(|name| !name.is_empty())
            .with_context(|| format!("its name: 1 to {NAME_BYTES} bytes, without control characters"))
            .with_context(what)?;
        if let Some(twice) = group.zones.iter().find(|&&k| !seen.insert(k)) {
            anyhow::bail!("{}: zone {twice} is in a group already", what());
        }
        layout
            .set_group(g, name, &group.zones)
            .with_context(|| format!("the zones are 0 to {}", ZONES - 1))
            .with_context(what)?;
    }
    Ok(layout)
}

/// A week that rooms share, in a backup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedWeekBackup {
    /// Its name.
    pub name: String,
    /// Which level applies when, as a zone's week without the levels'
    /// lines; empty for Normal all week.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub week: String,
    /// The numbers of the zones that follow it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<usize>,
}

/// The weeks of `page`, as a backup lists them.
fn shared_weeks_of(page: &SharedWeeksPage) -> Vec<SharedWeekBackup> {
    let there = page.weeks.iter().enumerate().filter_map(|(i, week)| Some((i, week.as_ref()?)));
    there
        .map(|(i, week)| SharedWeekBackup {
            name: week.name.as_str().to_owned(),
            week: week::format_shape(&week.week),
            zones: (0..ZONES).filter(|&k| page.follows[k] == Some(i)).collect(),
        })
        .collect()
}

/// The weeks a backup lists, checked: each in the place of its number in
/// the list.
fn checked_shared_weeks(weeks: &[SharedWeekBackup]) -> Result<SharedWeeksPage> {
    anyhow::ensure!(weeks.len() <= WEEKS, "[[shared_week]]: at most {WEEKS} weeks that rooms share");
    let mut page = SharedWeeksPage { weeks: [None; WEEKS], follows: [None; ZONES] };
    for (i, (week, place)) in weeks.iter().zip(&mut page.weeks).enumerate() {
        let what = || format!("shared week {:?}", week.name);
        let name = Name::of(&week.name)
            .filter(|name| !name.is_empty())
            .with_context(|| format!("its name: 1 to {NAME_BYTES} bytes, without control characters"))
            .with_context(what)?;
        *place = Some(SharedWeek { name, week: week::parse_shape(&week.week).with_context(what)? });
        for &k in &week.zones {
            let follows = page.follows.get_mut(k);
            let follows = follows.with_context(|| format!("the zones are 0 to {}", ZONES - 1)).with_context(what)?;
            anyhow::ensure!(follows.is_none(), "{}: zone {k} follows another already", what());
            *follows = Some(i);
        }
    }
    Ok(page)
}

/// `wanted`, a backup's weeks, as they are to stand on a coordinator that
/// holds `held`: in the places they have, where it holds the same ones in
/// the same order.
fn placed(wanted: SharedWeeksPage, held: &SharedWeeksPage) -> SharedWeeksPage {
    let places: Vec<usize> = (0..WEEKS).filter(|&i| held.weeks[i].is_some()).collect();
    if !held.weeks.iter().flatten().eq(wanted.weeks.iter().flatten()) {
        return wanted;
    }
    SharedWeeksPage { weeks: held.weeks, follows: wanted.follows.map(|follows| follows.map(|i| places[i])) }
}

/// A port in a backup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortBackup {
    /// Its mode, where it is not `unconfigured`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

/// A zone in a backup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneBackup {
    /// Its number in the house.
    pub number: u16,
    /// Its name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Where its room unit is, where that was set: its path ("2,1"), or
    /// "none".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Where its actuators are, where that was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actuators: Option<ActuatorsBackup>,
    /// Its levels beside Normal and its week, as `heatbus schedule` writes
    /// them; empty for Normal alone, all week.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub week: String,
    /// Its mode, in a backup from before 27.12.2026, when a zone had one:
    /// `manual` kept its `setpoint` whatever its week, so its week is read
    /// as Normal alone ([`ZoneBackup::week_now`]); `auto` says nothing.
    /// Never written.
    #[serde(default, skip_serializing)]
    pub mode: Option<String>,
    /// Whether ∞ could be chosen at its wall where a change was held, in a
    /// backup from before 27.12.2026: such a change always goes back now
    /// (§8.7), so it says nothing. Never written.
    #[serde(default, skip_serializing)]
    pub forever: Option<String>,
    /// Its settings that were set, by friendly name.
    #[serde(flatten)]
    pub settings: BTreeMap<String, String>,
}

impl ZoneBackup {
    /// Its levels beside Normal and its week, as a zone without modes holds
    /// them (§8.7): of a zone a backup names as Manual, its levels and
    /// Normal all week.
    fn week_now(&self) -> Result<(Others, Week)> {
        let (others, week) = week::parse(&self.week).context("its week")?;
        match self.mode.as_deref() {
            None | Some("auto") => Ok((others, week)),
            Some("manual") => Ok((others, Week::NORMAL)),
            Some(other) => anyhow::bail!("its mode: {other:?} is neither auto nor manual, and a zone has none now"),
        }
    }
}

/// Where a zone's actuators are, in a backup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActuatorsBackup {
    /// The board: "here", or its path from the coordinator at the port.
    pub board: String,
    /// Its channels: "0,2", or "none".
    pub channels: String,
    /// Those of them that are normally closed, whatever the house's are.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub nc: String,
    /// Those that are normally open; one in neither is as the house.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub no: String,
    /// How long the loop on each is, those known: "0: 42.5 m, 2: 20.0 m".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lengths: String,
}

impl ActuatorsBackup {
    fn of(a: &Actuators) -> ActuatorsBackup {
        let list = |mask| setting::channel_list(mask).replace(' ', "");
        ActuatorsBackup {
            board: if a.board.is_here() { "here".to_owned() } else { unit_text(a.board) },
            channels: list(a.channels),
            nc: if a.nc == 0 { String::new() } else { list(a.nc) },
            no: if a.no == 0 { String::new() } else { list(a.no) },
            lengths: setting::length_list(&a.lengths_dm),
        }
    }

    fn actuators(&self) -> Result<Actuators> {
        let board = if self.board.trim() == "here" { Path::HERE } else { self.board.parse()? };
        let channels = setting::channels(&self.channels)?;
        let (nc, no) = (setting::channels(&self.nc)?, setting::channels(&self.no)?);
        anyhow::ensure!((nc | no) & !channels == 0, "the channels of `nc` and `no` must be among the channels");
        anyhow::ensure!(nc & no == 0, "a channel is normally closed or normally open, not both");
        let mut actuators = Actuators { board, channels, nc, no, ..Actuators::NONE };
        for (ch, length) in setting::lengths(&self.lengths)? {
            anyhow::ensure!(channels & 1 << ch != 0, "the channel {ch}, with a length, must be among the channels");
            actuators.lengths_dm[ch] = length;
        }
        Ok(actuators)
    }
}

/// The settings of `set` among `settings`, by friendly name.
fn set_settings(settings: &[Setting], words: &[u16], set: u16) -> BTreeMap<String, String> {
    settings
        .iter()
        .zip(words)
        .enumerate()
        .filter(|&(i, _)| set & (1 << i) != 0)
        .map(|(_, (s, &w))| (s.key.to_owned(), s.show(w)))
        .collect()
}

/// An error where the coordinator runs in safe mode: it shows the defaults
/// rather than what it stores, and takes no settings.
fn not_in_safe_mode(net: &mut Network) -> Result<()> {
    anyhow::ensure!(
        net.own()?.errors[0] & error_flags::SAFE_MODE == 0,
        "the coordinator is in safe mode, as it kept crashing: it shows only defaults and takes no settings; \
         update or restart it first"
    );
    Ok(())
}

/// A backup as [`take`] read it.
#[derive(Debug)]
pub struct Taken {
    /// The backup.
    pub backup: Backup,
    /// The devices below whose own settings could not be read, and so are
    /// not in it, each with what is missing and why.
    pub untold: Vec<(Path, anyhow::Error)>,
}

/// The minimum open pipe length of each coordinator below, the offsets of
/// each room unit, and those that did not tell them.
fn take_devices(net: &mut Network, taken: &mut Taken) -> Result<()> {
    for device in net.devices()? {
        let path = device.entry.path;
        if path.is_here() {
            continue;
        }
        match device.kind {
            Some(DeviceType::Coordinator) => match net.min_open_length_of(path) {
                Ok(word) => {
                    let min_open = setting::MIN_OPEN.show(word);
                    let name = (!device.name.is_empty()).then(|| device.name.as_str().to_owned());
                    taken.backup.boards.push(BoardBackup { path: unit_text(path), name, min_open });
                }
                Err(why) => taken.untold.push((path, why.context("its minimum open length"))),
            },
            Some(DeviceType::RoomUnit) => match net.offsets_of(path) {
                Ok(words) => {
                    let (unit, beyond) = UnitBackup::of(path, words);
                    taken.backup.units.push(unit);
                    if !beyond.is_empty() {
                        let why = anyhow::anyhow!("more than an offset may be: set it anew");
                        taken.untold.push((path, why.context(beyond.join(", "))));
                    }
                }
                Err(why) => taken.untold.push((path, why.context("its sensors' offsets"))),
            },
            None => {
                let why = anyhow::anyhow!("it was not read yet, or is of no kind this tool knows");
                taken.untold.push((path, why.context("what is its own")));
            }
        }
    }
    Ok(())
}

/// Read the backup of the coordinator behind `net`, `progress` called
/// after each zone.
pub fn take(net: &mut Network, progress: impl FnMut(usize)) -> Result<Taken> {
    not_in_safe_mode(net)?;
    let house = net.house()?;
    let mut backup = Backup { house: set_settings(&setting::HOUSE, &house.words, house.set), ..Backup::default() };
    for port in net.ports()? {
        let mode = port.mode.filter(|&m| m != PortMode::Unconfigured);
        if let Some(mode) = mode {
            let mode = Some(co::PORT_1_MODE.display(mode.raw().into()).to_string());
            backup.ports.insert(port.number.to_string(), PortBackup { mode });
        }
    }
    // None with a firmware before names.
    let name = net.board_name(Path::HERE)?.unwrap_or(Name::EMPTY);
    backup.name = (!name.is_empty()).then(|| name.as_str().to_owned());
    let min_open = net.min_open_length()?;
    backup.min_open = (min_open != 0).then(|| setting::MIN_OPEN.show(min_open));
    let network = net.network()?;
    let root = (network.set & network_set::ROOT != 0).then_some(network.root);
    let mqtt_port = network.mqtt_port_set().then_some(network.mqtt_port);
    let mqtt_tls = network.mqtt_tls_set().then_some(network.mqtt_tls);
    let mqtt_tls_check = network.mqtt_tls_check_set().then_some(!network.mqtt_tls_insecure);
    let mqtt_commands = network.mqtt_commands_set().then_some(!network.mqtt_no_commands);
    let mqtt_ca = if network.mqtt_ca.is_empty() { String::new() } else { cert::to_pem(&network.mqtt_ca) };
    let wanted = NetworkBackup {
        root,
        wifi: network.ssid,
        ntp: network.ntp_server,
        mqtt: network.mqtt_host,
        mqtt_port,
        mqtt_tls,
        mqtt_tls_check,
        mqtt_commands,
        mqtt_ca,
        mqtt_user: network.mqtt_user,
        mqtt_prefix: network.mqtt_prefix,
        admin_frame: network.admin_frame,
    };
    if wanted != NetworkBackup::default() {
        backup.network = Some(wanted);
    }
    backup.groups = net.layout()?.as_ref().map(groups_of).unwrap_or_default();
    backup.shared_weeks = net.shared_weeks()?.as_ref().map(shared_weeks_of);
    for page in net.all_zones(progress)? {
        let (others, week) = net.week(page.number)?;
        let week = week::format(&others, &week);
        if !page.is_used() && week.is_empty() {
            continue;
        }
        backup.zones.push(ZoneBackup {
            number: page.number,
            unit: page.unit_set.then(|| unit_text(page.unit)),
            actuators: page.actuators_given().then(|| ActuatorsBackup::of(&page.actuators)),
            name: page.name,
            week,
            mode: None,
            forever: None,
            settings: set_settings(&setting::ZONE, &page.words, page.set),
        });
    }
    let mut taken = Taken { backup, untold: Vec::new() };
    take_devices(net, &mut taken)?;
    Ok(taken)
}

/// The words `values` stand for, and the resets of what `set` holds that
/// `values` lacks: `(index into settings, word)`.
fn wanted(settings: &'static [Setting], values: &BTreeMap<String, String>, set: u16) -> Result<Vec<(usize, u16)>> {
    let mut out = Vec::new();
    for (key, text) in values {
        let s = setting::find(settings, key)?;
        let i = settings.iter().position(|x| x == s).expect("found among them");
        out.push((i, s.parse(text)?));
    }
    for (i, s) in settings.iter().enumerate() {
        if set & (1 << i) != 0 && !out.iter().any(|&(j, _)| j == i) {
            out.push((i, s.parse("default")?));
        }
    }
    Ok(out)
}

impl Backup {
    /// The backup in a file's `text`. Anything it does not know is an
    /// error, and so is a file that sets nothing: restored, either would
    /// reset the house.
    pub fn parse(text: &str) -> Result<Backup> {
        let backup: Backup = toml::from_str(text)?;
        anyhow::ensure!(backup != Backup::default(), "nothing is set in it");
        Ok(backup)
    }
}

/// A zone of a backup, its values checked.
struct Checked<'a> {
    zone: &'a ZoneBackup,
    week: (Others, Week),
    unit: Option<Path>,
    actuators: Option<Actuators>,
}

impl Checked<'_> {
    fn of(zone: &ZoneBackup) -> Result<Checked<'_>> {
        wanted(&setting::ZONE, &zone.settings, 0)?;
        Name::of(&zone.name)
            .with_context(|| format!("its name: up to {NAME_BYTES} bytes, without control characters"))?;
        Ok(Checked {
            zone,
            week: zone.week_now()?,
            unit: zone.unit.as_deref().map(parse_unit).transpose().context("its unit")?,
            actuators: zone.actuators.as_ref().map(ActuatorsBackup::actuators).transpose().context("its actuators")?,
        })
    }

    /// An error where both zones have the same room unit or a channel of
    /// the same board: the coordinator would take it from one of them.
    fn shares_nothing_with(&self, other: &Checked<'_>) -> Result<()> {
        if let Some(unit) = self.unit.filter(|unit| !unit.is_here()) {
            anyhow::ensure!(other.unit != Some(unit), "the room unit {}", unit_text(unit));
        }
        if let (Some(mine), Some(theirs)) = (self.actuators, other.actuators) {
            let twice = if mine.board == theirs.board { mine.channels & theirs.channels } else { 0 };
            anyhow::ensure!(twice == 0, "the channels {}", setting::channel_list(twice));
        }
        Ok(())
    }
}

/// The zones of a backup by number, checked.
fn checked_zones(zones: &[ZoneBackup]) -> Result<BTreeMap<u16, Checked<'_>>> {
    let mut out = BTreeMap::new();
    for zone in zones {
        let k = zone.number;
        anyhow::ensure!(usize::from(k) < ZONES, "zone {k}: the zones are 0 to {}", ZONES - 1);
        let checked = Checked::of(zone).with_context(|| format!("zone {k}"))?;
        for (other, held) in &out {
            checked.shares_nothing_with(held).with_context(|| format!("zone {k}: zone {other} has it already"))?;
        }
        anyhow::ensure!(out.insert(k, checked).is_none(), "zone {k} is in it twice");
    }
    Ok(out)
}

/// The modes a backup gives the ports, for a coordinator that has the ports
/// `there`.
fn checked_ports(ports: &BTreeMap<String, PortBackup>, there: &[u16]) -> Result<Vec<(u16, PortMode)>> {
    let mut out = Vec::new();
    for (number, port) in ports {
        let name = format!("[ports.{number}]");
        let number: u16 = number.parse().with_context(|| format!("{name}: a port's number"))?;
        anyhow::ensure!(there.contains(&number), "{name}: the coordinator has no such port");
        if let Some(text) = &port.mode {
            let raw = co::PORT_1_MODE.parse(text).map_err(anyhow::Error::msg).with_context(|| name.clone())?;
            let mode = PortMode::from_raw(u16::try_from(raw)?).with_context(|| format!("{name}: no mode {text:?}"))?;
            out.push((number, mode));
        }
    }
    Ok(out)
}

/// Make the coordinator behind `net` hold what `backup` says, `progress`
/// called after each zone. Returns the devices below that the file names
/// and that did not take their settings, each with why: they may be away, or a new root may not have found them yet, and nothing else of the
/// restore waits for them.
pub fn restore(
    net: &mut Network,
    backup: &Backup,
    mut progress: impl FnMut(usize),
) -> Result<Vec<(Path, anyhow::Error)>> {
    not_in_safe_mode(net)?;
    // Check the whole file before writing anything.
    let house_set = net.house()?.set;
    let house = wanted(&setting::HOUSE, &backup.house, house_set).context("[house]")?;
    let zones = checked_zones(&backup.zones)?;
    let there: Vec<u16> = net.ports()?.iter().map(|port| port.number).collect();
    let ports = checked_ports(&backup.ports, &there)?;
    let min_open = backup.min_open.as_deref().map(|m| setting::MIN_OPEN.parse(m)).transpose().context("min_open")?;
    let name = checked_name(backup.name.as_deref())?;
    let boards = checked_boards(&backup.boards)?;
    let units = checked_units(&backup.units, &boards)?;
    let network = backup.network.clone().unwrap_or_default();
    let ca = network.checked().context("[network]")?;
    let layout = checked_groups(&backup.groups)?;
    let laid_out = net.layout()?;
    anyhow::ensure!(
        laid_out.is_some() || backup.groups.is_empty(),
        "[[group]]: this coordinator's firmware has no groups of rooms: update it first"
    );
    let shared = backup.shared_weeks.as_deref().map(checked_shared_weeks).transpose()?;
    let held = net.shared_weeks()?;
    anyhow::ensure!(
        held.is_some() || backup.shared_weeks.as_ref().is_none_or(Vec::is_empty),
        "[[shared_week]]: this coordinator's firmware has no weeks that rooms share: update it first"
    );
    // A file from before them: those it has stay, and nobody follows one.
    let shared = held.as_ref().map(|held| match shared {
        Some(wanted) => placed(wanted, held),
        None => SharedWeeksPage { weeks: held.weeks, follows: [None; ZONES] },
    });
    let named = !name.is_empty() || boards.iter().any(|(_, name, _)| !name.is_empty());
    anyhow::ensure!(
        !named || net.board_name(Path::HERE)?.is_some(),
        "name: this coordinator's firmware has no names for coordinators: update it first"
    );

    net.set_house(house).context(STOPPED)?;
    restore_network(net, &network, &ca).context(STOPPED)?;
    if let Some((wanted, held)) = shared.as_ref().zip(held) {
        restore_shared_weeks(net, wanted, &held).context(STOPPED)?;
    }
    for page in net.all_zones(|_| {}).context(STOPPED)? {
        let shape = shared.as_ref().and_then(|shared| shared.weeks[shared.follows[usize::from(page.number)]?]);
        restore_zone(net, &page, zones.get(&page.number), shape.map(|shared| shared.week)).context(STOPPED)?;
        progress(usize::from(page.number));
    }
    // After the zones' own weeks: one written ends a zone's following.
    if let Some(wanted) = &shared {
        let now = net.shared_weeks().context(STOPPED)?.context("the weeks that rooms share are gone")?;
        for ((k, wanted), now) in (0u16..).zip(wanted.follows).zip(now.follows) {
            if wanted != now {
                net.follow_week(k, wanted).context(STOPPED)?;
            }
        }
    }
    if laid_out.is_some_and(|held| groups_of(&held) != groups_of(&layout)) {
        net.set_layout(&layout).context(STOPPED)?;
    }
    restore_name(net, Path::HERE, name).context(STOPPED)?;
    let wanted = min_open.unwrap_or(setting::NA_U16);
    if min_open.unwrap_or(0) != net.min_open_length().context(STOPPED)? {
        net.set_min_open_length(wanted).context(STOPPED)?;
    }
    for (number, mode) in ports {
        net.set_port_mode(number, mode).context(STOPPED)?;
    }
    let mut missed = Vec::new();
    for (path, name, length) in boards {
        // Its name is its place's, which this coordinator keeps: it needs
        // no answer from the board, and is set also where the length is
        // not. One refused ends no restore, as a board away does not.
        if let Err(why) = restore_name(net, path, name) {
            missed.push((path, why.context("its name")));
        }
        if let Err(why) = restore_board(net, path, length) {
            let what = "its minimum open length, which is its own: restore again once `heatbus status` shows it";
            missed.push((path, why.context(what)));
        }
    }
    for (path, offsets) in units {
        if let Err(why) = restore_unit(net, path, offsets) {
            let what = "its sensors' offsets, which are its own: restore again once `heatbus status` shows it";
            missed.push((path, why.context(what)));
        }
    }
    Ok(missed)
}

/// Make the weeks that rooms share `wanted`'s where the coordinator holds
/// `held`, the zones that are to follow none or another let go first: a week
/// that changes changes theirs no more.
fn restore_shared_weeks(net: &mut Network, wanted: &SharedWeeksPage, held: &SharedWeeksPage) -> Result<()> {
    for ((k, wanted), held) in (0u16..).zip(wanted.follows).zip(held.follows) {
        if held.is_some() && wanted != held {
            net.follow_week(k, None)?;
        }
    }
    for (i, (wanted, held)) in wanted.weeks.iter().zip(&held.weeks).enumerate() {
        if wanted != held {
            net.set_shared_week(i, wanted.as_ref().unwrap_or(&SharedWeek::NONE))?;
        }
    }
    Ok(())
}

/// Call the coordinator at `path` `name`, unless it is. Where no name is
/// kept for that place ([`Network::board_name`]) and the file has none
/// for it, there is nothing to do.
fn restore_name(net: &mut Network, path: Path, name: Name) -> Result<()> {
    if net.board_name(path)?.unwrap_or(Name::EMPTY) != name {
        net.set_board_name(path, name.as_str())?;
    }
    Ok(())
}

/// Make the coordinator at `path` below keep `length` open, unless it does.
fn restore_board(net: &mut Network, path: Path, length: u16) -> Result<()> {
    if net.min_open_length_of(path)? != length {
        net.set_board(path, &co::MIN_OPEN_LENGTH, length)?;
    }
    Ok(())
}

/// Make the room unit at `path` add `offsets` to its readings, unless it
/// does.
fn restore_unit(net: &mut Network, path: Path, offsets: Offsets) -> Result<()> {
    let held = net.offsets_of(path)?;
    for ((setting, word), held) in setting::UNIT.iter().zip(offsets).zip(held) {
        if word != held {
            net.set_board(path, setting.reg, word)?;
        }
    }
    Ok(())
}

/// What a person is told where writing fails.
const STOPPED: &str = "the restore stopped part way: some settings are the file's, others not yet; run it again";

/// Make the zone that `page` shows hold what the file says of it, or
/// nothing where it says nothing; its week `shape` where it follows one
/// that rooms share.
fn restore_zone(
    net: &mut Network,
    page: &ZonePage,
    from_file: Option<&Checked<'_>>,
    shape: Option<Week>,
) -> Result<()> {
    let k = page.number;
    let empty = BTreeMap::new();
    let changes = wanted(&setting::ZONE, from_file.map_or(&empty, |z| &z.zone.settings), page.set)?;
    if !changes.is_empty() {
        net.set_zone(k, changes)?;
    }
    let name = from_file.map_or("", |z| z.zone.name.as_str());
    if page.name != name {
        net.name_zone(k, name)?;
    }
    // A unit another zone held moves to this one.
    match from_file.and_then(|z| z.unit) {
        Some(unit) if !page.unit_set || page.unit != unit => net.set_unit(k, unit)?,
        None if page.unit_set => net.reset_unit(k)?,
        _ => {}
    }
    match from_file.and_then(|z| z.actuators) {
        Some(a) if !page.actuators_given() || page.actuators != a => net.set_actuators(k, a)?,
        None if page.actuators_given() => net.reset_actuators(k)?,
        _ => {}
    }
    let (others, week) = from_file.map_or(([None; LEVELS - 1], Week::NORMAL), |z| z.week);
    let week = (others, shape.unwrap_or(week));
    if net.week(k)? != week {
        net.set_week(k, &week)?;
    }
    Ok(())
}

/// A unit's path as a backup writes it: "2,1", or "none".
fn unit_text(unit: Path) -> String {
    if unit.is_here() { "none".to_owned() } else { unit.hops().map(|h| h.to_string()).collect::<Vec<_>>().join(",") }
}

/// A unit's path as a backup writes it.
fn parse_unit(text: &str) -> Result<Path> {
    if text.trim() == "none" { Ok(Path::HERE) } else { Ok(text.parse()?) }
}

/// Make the root's network, its passwords aside, as `wanted` says, `ca` its
/// certificate as DER.
fn restore_network(net: &mut Network, wanted: &NetworkBackup, ca: &[u8]) -> Result<()> {
    let network = net.network()?;
    if wanted.root != (network.set & network_set::ROOT != 0).then_some(network.root) {
        net.set_root(wanted.root)?;
    }
    if wanted.wifi != network.ssid {
        net.set_network_text(network::SSID, network::SSID_BYTES, &wanted.wifi, "the Wi-Fi's name")?;
    }
    if wanted.ntp != network.ntp_server {
        net.set_network_text(network::NTP_SERVER, network::NTP_BYTES, &wanted.ntp, "the NTP server")?;
    }
    let texts = [
        (&wanted.mqtt, &network.mqtt_host, network::MQTT_HOST, network::MQTT_BYTES, "the MQTT broker"),
        (&wanted.mqtt_user, &network.mqtt_user, network::MQTT_USER, network::MQTT_BYTES, "the MQTT user"),
        (&wanted.mqtt_prefix, &network.mqtt_prefix, network::MQTT_PREFIX, network::PREFIX_BYTES, "the MQTT prefix"),
        (
            &wanted.admin_frame,
            &network.admin_frame,
            network::ADMIN_FRAME,
            network::FRAME_BYTES,
            "who may frame the admin page",
        ),
    ];
    for (want, have, start, bytes, what) in texts {
        if want != have {
            net.set_network_text(start, bytes, want, what)?;
        }
    }
    if wanted.mqtt_port != network.mqtt_port_set().then_some(network.mqtt_port) {
        net.set_mqtt_port(wanted.mqtt_port)?;
    }
    if wanted.mqtt_tls != network.mqtt_tls_set().then_some(network.mqtt_tls) {
        net.set_mqtt_tls(wanted.mqtt_tls)?;
    }
    if wanted.mqtt_tls_check != network.mqtt_tls_check_set().then_some(!network.mqtt_tls_insecure) {
        net.set_mqtt_tls_check(wanted.mqtt_tls_check)?;
    }
    if wanted.mqtt_commands != network.mqtt_commands_set().then_some(!network.mqtt_no_commands) {
        net.set_mqtt_commands(wanted.mqtt_commands)?;
    }
    if ca != network.mqtt_ca {
        net.set_mqtt_ca(ca)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offset_beyond_its_range_is_left_out_so_that_the_file_restores() {
        let path: Path = "2,1".parse().unwrap();
        let (unit, beyond) = UnitBackup::of(path, [700, 150, 0, (-5_001i16).cast_unsigned()]);
        assert_eq!(beyond, ["temperature 7.00 °C", "pressure -50.01 hPa"]);
        assert_eq!(checked_units(&[unit], &[]).unwrap(), [(path, [0, 150, 0, 0])]);
    }

    #[test]
    fn a_backup_reads_as_plain_toml_and_back() {
        let mut backup = Backup::default();
        backup.house.insert("language".into(), "english".into());
        backup.ports.insert("1".into(), PortBackup { mode: Some("room_unit".into()) });
        backup.min_open = Some("30.0 m".into());
        backup.network = Some(NetworkBackup { root: Some(true), wifi: "home".into(), ..NetworkBackup::default() });
        backup.groups.push(GroupBackup { name: "Upstairs".into(), zones: vec![5, 4] });
        let mut settings = BTreeMap::new();
        settings.insert("setpoint".into(), "21.0 °C".into());
        backup.zones.push(ZoneBackup {
            number: 0,
            name: "Living room".into(),
            unit: Some(unit_text(Path::from_hops(&[2, 1]).unwrap())),
            week: "mon 06:30-08:00 21.0\n".into(),
            actuators: Some(ActuatorsBackup::of(&Actuators {
                board: Path::from_hops(&[1]).unwrap(),
                channels: 0b101,
                nc: 0b100,
                no: 0,
                lengths_dm: core::array::from_fn(|ch| if ch == 2 { 425 } else { 0 }),
            })),
            mode: None,
            forever: None,
            settings,
        });
        let text = toml::to_string(&backup).unwrap();
        assert!(text.contains("[[zone]]") && text.contains("name = \"Living room\""), "{text}");
        assert!(text.contains("setpoint = \"21.0 °C\"") && text.contains("unit = \"2,1\""), "{text}");
        assert!(text.contains("lengths = \"2: 42.5 m\"") && text.contains("channels = \"0,2\""), "{text}");
        assert!(text.contains("[network]\nroot = true\nwifi = \"home\"\n"), "{text}");
        assert!(text.contains("min_open = \"30.0 m\""), "{text}");
        assert!(text.contains("[[group]]\nname = \"Upstairs\"\nzones = [5, 4]"), "{text}");
        let a = backup.zones[0].actuators.as_ref().unwrap().actuators().unwrap();
        assert_eq!((a.board, a.channels, a.nc), (Path::from_hops(&[1]).unwrap(), 0b101, 0b100));
        assert_eq!((a.lengths_dm[2], a.length_dm()), (425, 425));
        let elsewhere = ActuatorsBackup { lengths: "1: 20 m".into(), ..backup.zones[0].actuators.clone().unwrap() };
        assert!(elsewhere.actuators().is_err(), "a length of a channel not among its");
        assert_eq!(parse_unit("2,1").unwrap(), Path::from_hops(&[2, 1]).unwrap());
        assert_eq!(parse_unit("none").unwrap(), Path::HERE);
        assert_eq!(toml::from_str::<Backup>(&text).unwrap(), backup);
    }

    #[test]
    fn a_zone_that_an_older_backup_names_as_manual_keeps_normal_all_week() {
        let file = |mode: &str| {
            let text = format!(
                "[[zone]]\nnumber = 3\nweek = \"level 1 18.0\\nmon 06:30-08:00 1\\n\"\n{mode}setpoint = \"21.0 °C\"\n"
            );
            toml::from_str::<Backup>(&text).unwrap()
        };
        let week = |backup: &Backup| Checked::of(&backup.zones[0]).map(|zone| zone.week);
        let (others, painted) = week(&file("")).unwrap();
        assert!(others[0].is_some_and(|level| level.0 == 180) && painted != Week::NORMAL);
        assert_eq!(week(&file("mode = \"auto\"\n")).unwrap(), (others, painted), "as without it");
        assert_eq!(week(&file("mode = \"manual\"\n")).unwrap(), (others, Week::NORMAL), "its levels are kept");
        assert!(week(&file("mode = \"off\"\n")).is_err());
        let again = toml::to_string(&file("mode = \"manual\"\n")).unwrap();
        assert!(!again.contains("mode"), "never written: {again}");
    }

    #[test]
    fn an_older_backups_say_on_infinity_is_read_past() {
        let backup = Backup::parse("[[zone]]\nnumber = 3\nhold = \"2h\"\nforever = \"on\"\n").unwrap();
        assert!(Checked::of(&backup.zones[0]).is_ok());
        assert_eq!(backup.zones[0].settings.keys().collect::<Vec<_>>(), ["hold"]);
        assert!(!toml::to_string(&backup).unwrap().contains("forever"), "never written");
    }

    #[test]
    fn what_is_set_but_not_in_the_file_is_reset() {
        let mut values = BTreeMap::new();
        values.insert("setpoint".to_owned(), "20.5".to_owned());
        // min (bit 0) and setpoint (bit 7) were set on the coordinator.
        let out = wanted(&setting::ZONE, &values, 1 | 1 << 7).unwrap();
        let reset = setting::ZONE[0].parse("default").unwrap();
        assert_eq!(out, [(7, 205), (0, reset)]);
        assert!(wanted(&setting::ZONE, &[("colour".to_owned(), "red".to_owned())].into(), 0).is_err());
    }
}
