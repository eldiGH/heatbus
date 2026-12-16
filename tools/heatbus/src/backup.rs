//! A backup of the house's configuration as the coordinator at the port
//! holds it (§4.9, owner 15.12.2026: nothing above the root holds a copy),
//! as a TOML file a person can read and edit: the house's settings, each
//! zone's settings, name, room unit, actuators and week, the
//! coordinator's ports' modes, and the root's network without the Wi-Fi's
//! and the MQTT broker's passwords, which a restore leaves as they are (a
//! file is no place for them).
//!
//! Only what was set is written, in the settings' friendly names and
//! values, so a restore leaves everything else at the firmware's defaults,
//! as the stored configuration does (§12.8). A restore makes the
//! coordinator hold what the file says: what it lists is written, and what
//! is set on the coordinator but not in the file is reset.
//!
//! The modes of ports below the coordinator at the port are not kept: each
//! coordinator finds them (§4.9). What the actuator channels drive is the
//! zones', so it is kept for every board of the tree.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use heatbus_control::schedule::Grid;
use heatbus_modbus_cli::week;
use heatbus_node::config::Actuators;
use heatbus_node::network as node_network;
use heatbus_protocol::path::Path;
use heatbus_registers::bits::network_set;
use heatbus_registers::enums::PortMode;
use serde::{Deserialize, Serialize};

use crate::cert;
use crate::net::Network;
use crate::setting::{self, Setting};

/// A backup file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    /// The house's settings that were set, by friendly name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub house: BTreeMap<String, String>,
    /// The ports with a mode, by number.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ports: BTreeMap<String, PortBackup>,
    /// The root's network, where anything of it was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkBackup>,
    /// The zones with anything set, a name or a week.
    #[serde(default, rename = "zone", skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<ZoneBackup>,
}

/// The root's network in a backup, without the password.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    /// The owner's root certificate for the broker, as PEM.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mqtt_ca: String,
    /// The MQTT user.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mqtt_user: String,
    /// The MQTT topics' prefix.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mqtt_prefix: String,
    /// The origins that may frame the admin page. The admin page's key is
    /// never in a backup: a restored root makes its own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub admin_frame: String,
}

/// A port in a backup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Its loops' length, where it was set: "38.0 m".
    #[serde(default, rename = "loop", skip_serializing_if = "Option::is_none")]
    pub loop_length: Option<String>,
    /// Its week, as `heatbus schedule` writes it; empty for an empty grid.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub week: String,
    /// Its settings that were set, by friendly name.
    #[serde(flatten)]
    pub settings: BTreeMap<String, String>,
}

/// Where a zone's actuators are, in a backup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActuatorsBackup {
    /// The board: "here", or its path from the coordinator at the port.
    pub board: String,
    /// Its channels: "0,2", or "none".
    pub channels: String,
    /// Those of them of the other type than the house's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub other: String,
}

impl ActuatorsBackup {
    fn of(a: &Actuators) -> ActuatorsBackup {
        let list = |mask| setting::channel_list(mask).replace(' ', "");
        ActuatorsBackup {
            board: if a.board.is_here() { "here".to_owned() } else { unit_text(a.board) },
            channels: list(a.channels),
            other: if a.other == 0 { String::new() } else { list(a.other) },
        }
    }

    fn actuators(&self) -> Result<Actuators> {
        let board = if self.board.trim() == "here" { Path::HERE } else { self.board.parse()? };
        let channels = setting::channels(&self.channels)?;
        let other = setting::channels(&self.other)?;
        anyhow::ensure!(other & !channels == 0, "the other type's channels must be among the channels");
        Ok(Actuators { board, channels, other })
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

/// Read the backup of the coordinator behind `net`, `progress` called
/// after each zone.
pub fn take(net: &mut Network, progress: impl FnMut(usize)) -> Result<Backup> {
    let house = net.house()?;
    let mut backup = Backup { house: set_settings(&setting::HOUSE, &house.words, house.set), ..Backup::default() };
    for port in net.ports()? {
        let mode = port.mode.filter(|&m| m != PortMode::Unconfigured);
        if let Some(mode) = mode {
            let mode = Some(heatbus_registers::coordinator::PORT_1_MODE.display(mode.raw().into()).to_string());
            backup.ports.insert(port.number.to_string(), PortBackup { mode });
        }
    }
    let network = net.network()?;
    let root = (network.set & network_set::ROOT != 0).then_some(network.root);
    let mqtt_port = network.mqtt_port_set().then_some(network.mqtt_port);
    let mqtt_tls = network.mqtt_tls_set().then_some(network.mqtt_tls);
    let mqtt_tls_check = network.mqtt_tls_check_set().then_some(!network.mqtt_tls_insecure);
    let mqtt_ca = if network.mqtt_ca.is_empty() { String::new() } else { cert::to_pem(&network.mqtt_ca) };
    let wanted = NetworkBackup {
        root,
        wifi: network.ssid,
        ntp: network.ntp_server,
        mqtt: network.mqtt_host,
        mqtt_port,
        mqtt_tls,
        mqtt_tls_check,
        mqtt_ca,
        mqtt_user: network.mqtt_user,
        mqtt_prefix: network.mqtt_prefix,
        admin_frame: network.admin_frame,
    };
    if wanted != NetworkBackup::default() {
        backup.network = Some(wanted);
    }
    for page in net.all_zones(progress)? {
        let grid = net.grid(page.number)?;
        if !page.is_used() && grid == Grid::EMPTY {
            continue;
        }
        backup.zones.push(ZoneBackup {
            number: page.number,
            unit: page.unit_set().then(|| unit_text(page.unit)),
            actuators: page.actuators_given().then(|| ActuatorsBackup::of(&page.actuators)),
            loop_length: page.loop_length.map(|l| setting::LOOP.show(l)),
            name: page.name,
            week: if grid == Grid::EMPTY { String::new() } else { week::format(&grid) },
            settings: set_settings(&setting::ZONE, &page.words, page.set),
        });
    }
    Ok(backup)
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

/// Make the coordinator behind `net` hold what `backup` says, `progress`
/// called after each zone.
pub fn restore(net: &mut Network, backup: &Backup, mut progress: impl FnMut(usize)) -> Result<()> {
    // Check the whole file before writing anything.
    let house_set = net.house()?.set;
    let house = wanted(&setting::HOUSE, &backup.house, house_set).context("[house]")?;
    let mut zones = Vec::new();
    for z in &backup.zones {
        let grid = week::parse(&z.week).with_context(|| format!("zone {}'s week", z.number))?;
        let unit =
            z.unit.as_deref().map(parse_unit).transpose().with_context(|| format!("zone {}'s unit", z.number))?;
        let actuators = z
            .actuators
            .as_ref()
            .map(ActuatorsBackup::actuators)
            .transpose()
            .with_context(|| format!("zone {}'s actuators", z.number))?;
        let length = z
            .loop_length
            .as_deref()
            .map(|l| setting::LOOP.parse(l))
            .transpose()
            .with_context(|| format!("zone {}'s loop", z.number))?;
        zones.push((z, grid, unit, actuators, length));
    }
    let mut ports = Vec::new();
    for (number, p) in &backup.ports {
        let number: u16 = number.parse().with_context(|| format!("[ports.{number}]: a port's number"))?;
        let mode = p
            .mode
            .as_deref()
            .map(|m| {
                PortMode::from_raw(u16::try_from(
                    heatbus_registers::coordinator::PORT_1_MODE.parse(m).map_err(anyhow::Error::msg)?,
                )?)
                .with_context(|| format!("[ports.{number}]: no mode {m:?}"))
            })
            .transpose()?;
        ports.push((number, mode));
    }

    net.set_house(house)?;
    restore_network(net, &backup.network.clone().unwrap_or_default())?;
    for page in net.all_zones(|_| {})? {
        let k = page.number;
        let from_file = zones.iter().find(|(z, ..)| z.number == k);
        let empty = BTreeMap::new();
        let values = from_file.map_or(&empty, |(z, ..)| &z.settings);
        let changes = wanted(&setting::ZONE, values, page.set).with_context(|| format!("zone {k}"))?;
        if !changes.is_empty() {
            net.set_zone(k, changes)?;
        }
        let name = from_file.map_or("", |(z, ..)| z.name.as_str());
        if page.name != name {
            net.name_zone(k, name)?;
        }
        // A unit another zone held moves to this one.
        match from_file.and_then(|(_, _, unit, ..)| *unit) {
            Some(unit) if !page.unit_set() || page.unit != unit => net.set_unit(k, unit)?,
            None if page.unit_set() => net.reset_unit(k)?,
            _ => {}
        }
        match from_file.and_then(|(.., a, _)| *a) {
            Some(a) if !page.actuators_given() || page.actuators != a => net.set_actuators(k, a)?,
            None if page.actuators_given() => net.reset_actuators(k)?,
            _ => {}
        }
        let length = from_file.and_then(|(.., l)| *l);
        if page.loop_length != length {
            net.set_loop_length(k, length)?;
        }
        let grid = from_file.map_or(Grid::EMPTY, |(_, g, ..)| *g);
        if net.grid(k)? != grid {
            net.set_grid(k, &grid)?;
        }
        progress(usize::from(k));
    }
    for (number, mode) in ports {
        if let Some(mode) = mode {
            net.set_port_mode(number, mode)?;
        }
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

/// Make the root's network, its passwords aside, as `wanted` says.
fn restore_network(net: &mut Network, wanted: &NetworkBackup) -> Result<()> {
    let network = net.network()?;
    if wanted.root != (network.set & network_set::ROOT != 0).then_some(network.root) {
        net.set_root(wanted.root)?;
    }
    if wanted.wifi != network.ssid {
        net.set_network_text(node_network::SSID, node_network::SSID_BYTES, &wanted.wifi, "the Wi-Fi's name")?;
    }
    if wanted.ntp != network.ntp_server {
        net.set_network_text(node_network::NTP_SERVER, node_network::NTP_BYTES, &wanted.ntp, "the NTP server")?;
    }
    let texts = [
        (&wanted.mqtt, &network.mqtt_host, node_network::MQTT_HOST, node_network::MQTT_BYTES, "the MQTT broker"),
        (&wanted.mqtt_user, &network.mqtt_user, node_network::MQTT_USER, node_network::MQTT_BYTES, "the MQTT user"),
        (
            &wanted.mqtt_prefix,
            &network.mqtt_prefix,
            node_network::MQTT_PREFIX,
            node_network::PREFIX_BYTES,
            "the MQTT prefix",
        ),
        (
            &wanted.admin_frame,
            &network.admin_frame,
            node_network::ADMIN_FRAME,
            node_network::FRAME_BYTES,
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
    let ca = if wanted.mqtt_ca.is_empty() {
        Vec::new()
    } else {
        cert::checked(cert::from_pem(&wanted.mqtt_ca)?).context("the backup's mqtt_ca")?
    };
    if ca != network.mqtt_ca {
        net.set_mqtt_ca(&ca)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_reads_as_plain_toml_and_back() {
        let mut backup = Backup::default();
        backup.house.insert("language".into(), "english".into());
        backup.ports.insert("1".into(), PortBackup { mode: Some("room_unit".into()) });
        backup.network = Some(NetworkBackup { root: Some(true), wifi: "home".into(), ..NetworkBackup::default() });
        let mut settings = BTreeMap::new();
        settings.insert("mode".into(), "auto".into());
        settings.insert("setpoint".into(), "21.0 °C".into());
        backup.zones.push(ZoneBackup {
            number: 0,
            name: "Living room".into(),
            unit: Some(unit_text(Path::from_hops(&[2, 1]).unwrap())),
            week: "mon 06:30-08:00 21.0\n".into(),
            actuators: Some(ActuatorsBackup::of(&Actuators {
                board: Path::from_hops(&[1]).unwrap(),
                channels: 0b101,
                other: 0b100,
            })),
            loop_length: Some("42.5 m".into()),
            settings,
        });
        let text = toml::to_string(&backup).unwrap();
        assert!(text.contains("[[zone]]") && text.contains("name = \"Living room\""), "{text}");
        assert!(text.contains("setpoint = \"21.0 °C\"") && text.contains("unit = \"2,1\""), "{text}");
        assert!(text.contains("loop = \"42.5 m\"") && text.contains("channels = \"0,2\""), "{text}");
        assert!(text.contains("[network]\nroot = true\nwifi = \"home\"\n"), "{text}");
        let a = backup.zones[0].actuators.as_ref().unwrap().actuators().unwrap();
        assert_eq!((a.board, a.channels, a.other), (Path::from_hops(&[1]).unwrap(), 0b101, 0b100));
        assert_eq!(parse_unit("2,1").unwrap(), Path::from_hops(&[2, 1]).unwrap());
        assert_eq!(parse_unit("none").unwrap(), Path::HERE);
        assert_eq!(toml::from_str::<Backup>(&text).unwrap(), backup);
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
