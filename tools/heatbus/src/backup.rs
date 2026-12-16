//! A backup of the house's configuration as the coordinator at the port
//! holds it (§4.9, owner 15.12.2026: nothing above the root holds a copy),
//! as a TOML file a person can read and edit: the house's settings, each
//! zone's settings, name, room unit and week, and the coordinator's ports'
//! modes and actuator channels.
//!
//! Only what was set is written, in the settings' friendly names and
//! values, so a restore leaves everything else at the firmware's defaults,
//! as the stored configuration does (§12.8). A restore makes the
//! coordinator hold what the file says: what it lists is written, and what
//! is set on the coordinator but not in the file is reset.
//!
//! The modes of ports below the coordinator at the port are not kept: each
//! coordinator finds them (§4.9). Nor are the channels of coordinators
//! below: no coordinator holds its children's yet.

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use heatbus_control::schedule::Grid;
use heatbus_modbus_cli::week;
use heatbus_protocol::path::Path;
use heatbus_registers::enums::PortMode;
use serde::{Deserialize, Serialize};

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
    /// The actuator channels with anything set, by number.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub channels: BTreeMap<String, BTreeMap<String, String>>,
    /// The zones with anything set, a name or a week.
    #[serde(default, rename = "zone", skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<ZoneBackup>,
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
    /// Its week, as `heatbus schedule` writes it; empty for an empty grid.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub week: String,
    /// Its settings that were set, by friendly name.
    #[serde(flatten)]
    pub settings: BTreeMap<String, String>,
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
    for page in net.channels()?.into_iter().filter(|p| p.set != 0) {
        backup.channels.insert(page.number.to_string(), set_settings(&setting::CHANNEL, &page.words, page.set));
    }
    for page in net.all_zones(progress)? {
        let grid = net.grid(page.number)?;
        if !page.is_used() && grid == Grid::EMPTY {
            continue;
        }
        backup.zones.push(ZoneBackup {
            number: page.number,
            unit: page.unit_set().then(|| unit_text(page.unit)),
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
        zones.push((z, grid, unit));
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
    let pages = net.channels()?;
    for number in backup.channels.keys() {
        let ch: usize = number.parse().with_context(|| format!("[channels.{number}]: a channel's number"))?;
        ensure!(
            ch < pages.len(),
            "[channels.{number}]: this board has channels 0 to {}",
            pages.len().saturating_sub(1)
        );
    }
    let mut channels = Vec::new();
    for page in &pages {
        let values = backup.channels.get(&page.number.to_string()).cloned().unwrap_or_default();
        let changes =
            wanted(&setting::CHANNEL, &values, page.set).with_context(|| format!("channel {}", page.number))?;
        channels.push((page.number, changes));
    }

    net.set_house(house)?;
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
        match from_file.and_then(|(.., unit)| *unit) {
            Some(unit) if !page.unit_set() || page.unit != unit => net.set_unit(k, unit)?,
            None if page.unit_set() => net.reset_unit(k)?,
            _ => {}
        }
        let grid = from_file.map_or(Grid::EMPTY, |(_, g, _)| *g);
        if net.grid(k)? != grid {
            net.set_grid(k, &grid)?;
        }
        progress(usize::from(k));
    }
    for (ch, changes) in channels.into_iter().filter(|(_, c)| !c.is_empty()) {
        net.set_channel(ch, changes)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_reads_as_plain_toml_and_back() {
        let mut backup = Backup::default();
        backup.house.insert("language".into(), "english".into());
        backup.ports.insert("1".into(), PortBackup { mode: Some("room_unit".into()) });
        let channel = [("zone".to_owned(), "0".to_owned()), ("loop".to_owned(), "42.5 m".to_owned())];
        backup.channels.insert("0".into(), channel.into());
        let mut settings = BTreeMap::new();
        settings.insert("mode".into(), "auto".into());
        settings.insert("setpoint".into(), "21.0 °C".into());
        backup.zones.push(ZoneBackup {
            number: 0,
            name: "Living room".into(),
            unit: Some(unit_text(Path::from_hops(&[2, 1]).unwrap())),
            week: "mon 06:30-08:00 21.0\n".into(),
            settings,
        });
        let text = toml::to_string(&backup).unwrap();
        assert!(text.contains("[[zone]]") && text.contains("name = \"Living room\""), "{text}");
        assert!(text.contains("setpoint = \"21.0 °C\"") && text.contains("unit = \"2,1\""), "{text}");
        assert!(text.contains("[channels.0]") && text.contains("loop = \"42.5 m\""), "{text}");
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
