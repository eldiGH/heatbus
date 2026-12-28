//! The coordinator at the port, and what it holds, in human terms: its
//! zones by number or name, their pages, the house's page, its ports, the
//! devices below it, the setpoint commands, the rollout (§5.7).
//!
//! Every write goes to the coordinator at the port (the root, when the PC
//! is plugged in there), which holds the whole house's configuration and
//! passes it down hop by hop; the devices below it are read through its
//! window. Which zone a room unit is in is the zone's: its unit's path
//! (`zone_unit`), set on the coordinator at the port whatever coordinator
//! below has the unit's port.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use heatbus_control::levels::{Others, Week};
use heatbus_modbus_cli::{Entry, Master, ZoneEntry, inventory, read, read_week, write_week, write_words, zones};
use heatbus_node::board::BoardSetting;
use heatbus_node::config::{Actuators, ZONES};
use heatbus_node::coordinator;
use heatbus_node::layout::{self, Layout};
use heatbus_node::name::{NAME_REGISTERS, Name};
use heatbus_node::network;
use heatbus_node::network::ca::{self, CA_BYTES, Ca};
use heatbus_node::outputs::ValveTest;
use heatbus_node::shared_weeks::{self, SharedWeek, WEEKS};
use heatbus_protocol::Exception;
use heatbus_protocol::master::MasterError;
use heatbus_protocol::path::Path;
use heatbus_registers::bits::{network_set, zone_actuators_set, zone_set};
use heatbus_registers::enums::{
    ActuatorType, DeviceType, Feed, HttpsState, MqttState, NtpSource, PortMode, SelectorStatus, SetpointCommand, Valve,
    WifiState,
};
use heatbus_registers::{Reg, coordinator as co, na, room_unit as ru};

use crate::setting::{self, Setting};

/// The coordinator at the port.
pub struct Network {
    master: Master,
}

/// A zone's page: its settings, name, room unit and week's version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZonePage {
    /// Its number in the house.
    pub number: u16,
    /// Its name; empty for none.
    pub name: String,
    /// Each of [`setting::ZONE`]'s words, in effect.
    pub words: [u16; setting::ZONE.len()],
    /// Which of them were set, bit n for the n-th.
    pub set: u16,
    /// Whether where its unit is was set, rather than left to be taken from
    /// below.
    pub unit_set: bool,
    /// Where its room unit is, from the coordinator at the port;
    /// [`Path::HERE`] for none.
    pub unit: Path,
    /// `schedule_version`.
    pub schedule_version: u16,
    /// Where its actuators are, from the coordinator at the port.
    pub actuators: Actuators,
    /// `zone_actuators_set`.
    pub actuators_set: u16,
}

impl ZonePage {
    /// Whether anything about the zone was set: a setting or a name.
    pub const fn is_used(&self) -> bool {
        self.set != 0 || self.unit_set || self.actuators_set != 0 || !self.name.is_empty()
    }

    /// Whether where its actuators are was set, rather than left to be
    /// taken from below.
    pub const fn actuators_given(&self) -> bool {
        self.actuators_set & zone_actuators_set::ACTUATORS != 0
    }

    /// Its name, or `zone N` without one.
    pub fn label(&self) -> String {
        if self.name.is_empty() { format!("zone {}", self.number) } else { self.name.clone() }
    }

    /// The word of the setting named `key`.
    pub fn word(&self, key: &str) -> u16 {
        let i = setting::ZONE.iter().position(|s| s.key == key).expect("a zone setting's key");
        self.words[i]
    }
}

/// The house's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HousePage {
    /// Each of [`setting::HOUSE`]'s words, in effect.
    pub words: [u16; setting::HOUSE.len()],
    /// Which of them were set (`house_set`).
    pub set: u16,
}

/// One of a coordinator's ports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortInfo {
    /// Its number, from 1.
    pub number: u16,
    /// What it does.
    pub mode: Option<PortMode>,
    /// The zone its room unit is in, as that coordinator shows it.
    pub zone: Option<u16>,
}

/// A device the coordinator holds, as its window shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Its entry in the inventory.
    pub entry: Entry,
    /// What it is.
    pub kind: Option<DeviceType>,
    /// Its `fw_version`.
    pub fw_version: u16,
    /// Its `error_flags`.
    pub error_flags: u16,
    /// A coordinator's name, as the one at the port keeps it for that
    /// place; empty for none, and for a room unit.
    pub name: Name,
}

/// What tells one run of a device from the next: read before and after a
/// restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lives {
    /// For how long it runs, as last read, in seconds.
    pub uptime_s: u32,
    /// Its bit in the `port_restarts` of the coordinator it hangs on, which
    /// turns over as it restarts; `false` for the one at the port, and from
    /// a firmware older than that.
    pub told: bool,
}

impl Lives {
    /// Whether the device restarted between `self` and `later`.
    pub const fn ended_by(self, later: Lives) -> bool {
        later.uptime_s < self.uptime_s || later.told != self.told
    }
}

/// A 32-bit register's words as its value.
fn joined(words: &[u16]) -> u32 {
    words.iter().fold(0, |value, &word| value << 16 | u32::from(word))
}

/// For how long a coordinator with no room for another board's setting is
/// asked again, and how often: each goes down in a cycle or two.
const ROOM_FOR_ONE: Duration = Duration::from_secs(30);
const BUSY_AGAIN: Duration = Duration::from_millis(500);

/// What the coordinator says of itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Own {
    /// `protocol_version`, `device_type`, `fw_version`, uptime (s),
    /// `config_version`, `uplink_port`.
    pub header: [u16; 7],
    /// `utc_time`, and `clock_status`.
    pub clock: (u32, u16),
    /// `error_flags`, `error_count`, `last_error_code`, `last_error_age`.
    pub errors: [u16; 4],
    /// The rollout page, 0x0800–0x0807.
    pub rollout: [u16; 11],
}

/// What one of this board's actuator channels drives, as it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelView {
    /// Its number on the board, from 0.
    pub number: u16,
    /// The zone whose actuators include it.
    pub zone: Option<u16>,
    /// Which way its actuators work.
    pub actuator: Option<ActuatorType>,
    /// Whether its loop is to be open (`channel_valve`).
    pub valve: Option<Valve>,
    /// Whether its actuators are fed now (`channel_feed`).
    pub feed: Option<Feed>,
}

impl Network {
    /// The coordinator `master` talks to; an error if it is no coordinator
    /// of this map's major.
    pub fn new(mut master: Master) -> Result<Network> {
        master.set_retries(RETRIES);
        let [version, kind] = read(&mut master, co::PROTOCOL_VERSION.addr, 2)?[..] else {
            unreachable!("a read of 2 registers returns 2")
        };
        ensure!(
            DeviceType::from_raw(kind) == Some(DeviceType::Coordinator),
            "the device at the port is not a coordinator (device_type {kind}); use heatbus-modbus-cli for a room unit"
        );
        ensure!(
            heatbus_registers::compatible(version),
            "the coordinator speaks protocol {}.{}, this tool {}.{}",
            version >> 8,
            version & 0xFF,
            heatbus_registers::PROTOCOL_VERSION >> 8,
            heatbus_registers::PROTOCOL_VERSION & 0xFF
        );
        Ok(Network { master })
    }

    /// The Modbus master, for what this module does not cover.
    pub const fn master(&mut self) -> &mut Master {
        &mut self.master
    }

    /// What the coordinator says of itself.
    pub fn own(&mut self) -> Result<Own> {
        let m = &mut self.master;
        let header = read(m, co::PROTOCOL_VERSION.addr, 7)?.try_into().expect("7 words");
        let clock = read(m, co::UTC_TIME.addr, 3)?;
        let errors = read(m, co::ERROR_FLAGS.addr, 4)?.try_into().expect("4 words");
        let rollout = read(m, co::ROLLOUT_STATE.addr, 11)?.try_into().expect("11 words");
        Ok(Own { header, clock: (u32::from(clock[0]) << 16 | u32::from(clock[1]), clock[2]), errors, rollout })
    }

    /// Zone `k`'s page.
    pub fn zone(&mut self, k: u16) -> Result<ZonePage> {
        ensure!(usize::from(k) < ZONES, "zone {k}: the house has zones 0 to {}", ZONES - 1);
        let m = &mut self.master;
        write_words(m, co::ZONE.addr, &[k]).with_context(|| format!("selecting zone {k}"))?;
        let first = co::SETPOINT_MIN.addr;
        let words = read(m, first, co::ZONE_CHANNELS_NO.addr + 2 - first)?;
        let at = |addr: u16| words[usize::from(addr - first)];
        let long = |addr: u16| u32::from(at(addr)) << 16 | u32::from(at(addr + 1));
        let name_at = usize::from(coordinator::NAME - first);
        let bytes: Vec<u8> = words[name_at..name_at + NAME_REGISTERS].iter().flat_map(|w| w.to_be_bytes()).collect();
        let name = Name::from_bytes(&bytes).ok_or_else(|| anyhow!("zone {k}'s name is not valid"))?;
        Ok(ZonePage {
            number: k,
            name: name.as_str().to_owned(),
            words: setting::ZONE.map(|s| at(s.reg.addr)),
            set: which_set(at(co::ZONE_SET.addr)),
            unit_set: at(co::ZONE_SET.addr) & zone_set::ZONE_UNIT != 0,
            unit: Path::from_raw(u32::from(at(co::ZONE_UNIT.addr)) << 16 | u32::from(at(co::ZONE_UNIT.addr + 1)))?,
            schedule_version: at(co::SCHEDULE_VERSION.addr),
            actuators: Actuators::of(
                long(co::ZONE_BOARD.addr),
                long(co::ZONE_CHANNELS.addr),
                long(co::ZONE_CHANNELS_NC.addr),
                long(co::ZONE_CHANNELS_NO.addr),
                core::array::from_fn(|ch| words[usize::from(co::ZONE_LENGTH_0.addr - first) + ch]),
            )
            .ok_or_else(|| anyhow!("zone {k}'s actuators are not valid"))?,
            actuators_set: at(co::ZONE_ACTUATORS_SET.addr),
        })
    }

    /// Every zone's page, `progress` called after each.
    pub fn all_zones(&mut self, mut progress: impl FnMut(usize)) -> Result<Vec<ZonePage>> {
        (0..ZONES)
            .map(|k| {
                let page = self.zone(u16::try_from(k)?);
                progress(k);
                page
            })
            .collect()
    }

    /// The zones in use: those on the coordinator's ports or in its zone
    /// state (regulated here or below), then any other with a unit, a name
    /// or a setting when `all`.
    pub fn zones_in_use(&mut self, all: bool) -> Result<Vec<ZonePage>> {
        let mut numbers: Vec<u16> = self.ports()?.iter().filter_map(|p| p.zone).collect();
        numbers.extend(self.zone_state()?.iter().filter_map(|(k, _)| u16::try_from(*k).ok()));
        if all {
            let pages = self.all_zones(|_| {})?;
            return Ok(pages.into_iter().filter(|z| z.is_used() || numbers.contains(&z.number)).collect());
        }
        numbers.sort_unstable();
        numbers.dedup();
        numbers.into_iter().map(|k| self.zone(k)).collect()
    }

    /// The zone `text` names: a number, or a name matched without case,
    /// whole or by the start of exactly one name. The zones in use are
    /// looked through first, every zone only if none of them matches.
    pub fn find_zone(&mut self, text: &str) -> Result<ZonePage> {
        if let Ok(k) = text.parse::<u16>() {
            return self.zone(k);
        }
        let in_use = self.zones_in_use(false)?;
        if let Ok(page) = pick(in_use, text) {
            return Ok(page);
        }
        pick(self.all_zones(|_| {})?, text)
    }

    /// The zone state the coordinator shows: each regulated zone's number
    /// and entry.
    pub fn zone_state(&mut self) -> Result<Vec<(usize, ZoneEntry)>> {
        Ok(zones(&mut self.master)?.1)
    }

    /// Write zone `k`'s settings, `(index into setting::ZONE, word)`, in
    /// runs of adjacent registers, so new limits go in one request.
    pub fn set_zone(&mut self, k: u16, mut changes: Vec<(usize, u16)>) -> Result<()> {
        changes.sort_unstable();
        let m = &mut self.master;
        write_words(m, co::ZONE.addr, &[k]).with_context(|| format!("selecting zone {k}"))?;
        for run in runs(&setting::ZONE, &changes) {
            let start = setting::ZONE[run[0].0].reg.addr;
            let words: Vec<u16> = run.iter().map(|&(_, w)| w).collect();
            write_words(m, start, &words).with_context(|| describe(&setting::ZONE, run))?;
        }
        Ok(())
    }

    /// Name zone `k` `name`; empty clears it.
    pub fn name_zone(&mut self, k: u16, name: &str) -> Result<()> {
        heatbus_modbus_cli::write_name(&mut self.master, k, name)
    }

    /// Zone `k`'s levels beside Normal and its week.
    pub fn week(&mut self, k: u16) -> Result<(Others, Week)> {
        read_week(&mut self.master, k)
    }

    /// Write zone `k`'s levels beside Normal and its week.
    pub fn set_week(&mut self, k: u16, (others, week): &(Others, Week)) -> Result<()> {
        write_week(&mut self.master, k, others, week)
    }

    /// What each of this board's actuator channels drives, as it shows.
    pub fn channels(&mut self) -> Result<Vec<ChannelView>> {
        let m = &mut self.master;
        let count = read(m, co::CHANNEL_COUNT.addr, 1)?[0];
        (0..count)
            .map(|ch| {
                write_words(m, co::CHANNEL.addr, &[ch]).with_context(|| format!("selecting channel {ch}"))?;
                let [zone, actuator, valve, feed] = read(m, co::CHANNEL_ZONE.addr, 4)?[..] else {
                    unreachable!("a read of 4 registers returns 4")
                };
                let zone = Some(zone).filter(|&z| z != na::U16);
                Ok(ChannelView {
                    number: ch,
                    zone,
                    actuator: ActuatorType::from_raw(actuator),
                    valve: Valve::from_raw(valve),
                    feed: Feed::from_raw(feed),
                })
            })
            .collect()
    }

    /// The board's minimum open pipe length, in 0.1 m.
    pub fn min_open_length(&mut self) -> Result<u16> {
        Ok(read(&mut self.master, co::MIN_OPEN_LENGTH.addr, 1)?[0])
    }

    /// Set the board's minimum open pipe length, `word` as
    /// `min_open_length` takes it ("not available" resets it).
    pub fn set_min_open_length(&mut self, word: u16) -> Result<()> {
        write_words(&mut self.master, co::MIN_OPEN_LENGTH.addr, &[word]).context("the minimum open pipe length")
    }

    /// The minimum open pipe length on the board of the coordinator at
    /// `coordinator` below, in 0.1 m, as this one last read it.
    pub fn min_open_length_of(&mut self, coordinator: Path) -> Result<u16> {
        self.of_coordinator(coordinator, |m, base| {
            let build = "the coordinator there does not tell it: its firmware is older than the setting";
            // An older build shows no port that takes any mode.
            let takes = read(m, base + co::PORTS_ROOM_UNIT.addr, 4)?;
            ensure!(takes.iter().any(|&ports| ports != 0), build);
            Ok(read(m, base + co::OWN_MIN_OPEN_LENGTH.addr, 1)?[0])
        })
    }

    /// What is opened or closed by hand on the coordinator at `coordinator`,
    /// as this one last read it.
    pub fn valve_test(&mut self, coordinator: Path) -> Result<Option<ValveTest>> {
        let words = if coordinator.is_here() {
            read(&mut self.master, co::VALVE_TEST.addr, 2)?
        } else {
            self.of_coordinator(coordinator, |m, base| read(m, base + co::VALVE_TEST.addr, 2))?
        };
        Ok(ValveTest::from_words([words[0], words[1]]).flatten())
    }

    /// Open or close valves of the coordinator at `coordinator` by hand, or
    /// end that, passed down to it (`valve_test_path`).
    pub fn set_valve_test(&mut self, coordinator: Path, test: Option<ValveTest>) -> Result<()> {
        let command = BoardSetting::test(coordinator, test);
        write_words(&mut self.master, command.start(), &command.registers()).with_context(|| {
            format!(
                "valves by hand on {coordinator}: it must be a coordinator that answers, with firmware that has \
                 `valve_test`, that channel or loops of that zone, and its clock set"
            )
        })
    }

    /// The clock of the coordinator at the port, s since 2000-01-01 00:00
    /// UTC; `None` while it is not set.
    pub fn utc_s(&mut self) -> Result<Option<u32>> {
        let words = read(&mut self.master, co::UTC_TIME.addr, 2)?;
        Ok(Some(u32::from(words[0]) << 16 | u32::from(words[1])).filter(|&s| s != heatbus_registers::na::U32))
    }

    /// Set `reg`, a setting of the own of the coordinator or room unit at
    /// `path`, to `word` there, passed down to it (`board_path`). Waits a
    /// while where too many are on their way already.
    pub fn set_board(&mut self, path: Path, reg: &Reg, word: u16) -> Result<()> {
        let setting = BoardSetting::of(path, reg.addr, word)
            .ok_or_else(|| anyhow!("{} cannot be {}", reg.name, reg.display(word.into())))?;
        let started = Instant::now();
        let busy = |e: &anyhow::Error| {
            e.downcast_ref::<MasterError>().and_then(MasterError::exception) == Some(Exception::ServerDeviceBusy)
        };
        loop {
            match write_words(&mut self.master, co::BOARD_PATH.addr, &setting.registers()) {
                Err(e) if busy(&e) && started.elapsed() < ROOM_FOR_ONE => std::thread::sleep(BUSY_AGAIN),
                Ok(()) => return Ok(()),
                Err(e) => {
                    return Err(e.context(format!(
                        "{} of {path}: the device there must answer, have that setting and take that value; \
                         the port that answers a coordinator's parent stays as it is",
                        reg.name
                    )));
                }
            }
        }
    }

    /// What the room unit at `path` adds to its sensors' readings, in the
    /// order of [`setting::UNIT`], as the coordinator at the port last read
    /// it.
    pub fn offsets_of(&mut self, path: Path) -> Result<[u16; setting::UNIT.len()]> {
        let words = self.of_device(path, Some(DeviceType::RoomUnit), |m, base| {
            read(m, base + setting::UNIT[0].reg.addr, u16::try_from(setting::UNIT.len())?)
        })?;
        words.try_into().map_err(|_| anyhow!("a short read"))
    }

    /// Restart the device at `path`, [`Path::HERE`] for the coordinator at
    /// the port. Sent once: whether it did, [`Network::lives`] tells.
    pub fn restart(&mut self, path: Path) -> Result<()> {
        self.set_board(path, &co::CMD, heatbus_registers::enums::Command::Reboot.raw())
            .with_context(|| format!("restarting {path}"))
    }

    /// What tells one run of the device at `path` from the next.
    pub fn lives(&mut self, path: Path) -> Result<Lives> {
        if path.is_here() {
            let uptime_s = joined(&read(&mut self.master, co::UPTIME.addr, 2)?);
            return Ok(Lives { uptime_s, told: false });
        }
        let (above, port) = split_unit(path)?;
        // At the same address on every device type.
        let uptime_s = joined(&self.of_device(path, None, |m, base| read(m, base + co::UPTIME.addr, 2))?);
        let bits = if above.is_here() {
            read(&mut self.master, co::PORT_RESTARTS.addr, 1)?
        } else {
            self.of_coordinator(above, |m, base| read(m, base + co::PORT_RESTARTS.addr, 1))?
        };
        Ok(Lives { uptime_s, told: bits[0] & 1 << (port - 1) != 0 })
    }

    /// Write where zone `k`'s actuators are, then their loops' lengths and the normally open ones.
    pub fn set_actuators(&mut self, k: u16, actuators: Actuators) -> Result<()> {
        let m = &mut self.master;
        write_words(m, co::ZONE.addr, &[k]).with_context(|| format!("selecting zone {k}"))?;
        write_words(m, co::ZONE_BOARD.addr, &actuators.words()).with_context(|| {
            format!(
                "zone {k}'s actuators: the board must be this coordinator or one through its ports, with those channels"
            )
        })?;
        write_words(m, co::ZONE_LENGTH_0.addr, &actuators.rest())
            .with_context(|| format!("the lengths and types of zone {k}'s loops"))
    }

    /// Reset where zone `k`'s actuators are: unset, the coordinator takes
    /// them from the coordinator below that has them.
    pub fn reset_actuators(&mut self, k: u16) -> Result<()> {
        let m = &mut self.master;
        write_words(m, co::ZONE.addr, &[k]).with_context(|| format!("selecting zone {k}"))?;
        write_words(m, co::ZONE_BOARD.addr, &[na::U16, na::U16])
            .with_context(|| format!("resetting zone {k}'s actuators"))
    }

    /// The house's page.
    pub fn house(&mut self) -> Result<HousePage> {
        let first = co::LANGUAGE.addr;
        let words = read(&mut self.master, first, co::HOUSE_SET.addr - first + 1)?;
        Ok(HousePage { words: core::array::from_fn(|i| words[i]), set: words[usize::from(co::HOUSE_SET.addr - first)] })
    }

    /// Write the house's settings, `(index into setting::HOUSE, word)`.
    pub fn set_house(&mut self, mut changes: Vec<(usize, u16)>) -> Result<()> {
        changes.sort_unstable();
        for run in runs(&setting::HOUSE, &changes) {
            let start = setting::HOUSE[run[0].0].reg.addr;
            let words: Vec<u16> = run.iter().map(|&(_, w)| w).collect();
            write_words(&mut self.master, start, &words).with_context(|| describe(&setting::HOUSE, run))?;
        }
        Ok(())
    }

    /// The coordinator's ports.
    pub fn ports(&mut self) -> Result<Vec<PortInfo>> {
        Self::ports_at(&mut self.master, 0)
    }

    /// The ports of the coordinator at `coordinator`: this one's, or as
    /// this one last read one below through its window.
    pub fn ports_of(&mut self, coordinator: Path) -> Result<Vec<PortInfo>> {
        if coordinator.is_here() {
            return self.ports();
        }
        self.of_coordinator(coordinator, Self::ports_at)
    }

    /// What `read_it` reads of the coordinator at `coordinator` below, given
    /// where its block starts here: this one's window, onto it meanwhile.
    fn of_coordinator<T>(
        &mut self,
        coordinator: Path,
        read_it: impl FnOnce(&mut Master, u16) -> Result<T>,
    ) -> Result<T> {
        self.of_device(coordinator, Some(DeviceType::Coordinator), read_it)
    }

    /// The same of the device at `path` below, which has to be a `wanted`;
    /// of any kind for `None`.
    fn of_device<T>(
        &mut self,
        path: Path,
        wanted: Option<DeviceType>,
        read_it: impl FnOnce(&mut Master, u16) -> Result<T>,
    ) -> Result<T> {
        let what = match wanted {
            Some(DeviceType::Coordinator) => "coordinator",
            Some(DeviceType::RoomUnit) => "room unit",
            None => "device",
        };
        let m = &mut self.master;
        write_words(m, co::WINDOW_BASE.addr, &[0]).context("setting window_base")?;
        write_words(m, co::SELECTOR.addr, &path.to_words())?;
        let ready = read(m, co::SELECTOR_STATUS.addr, 1)?[0] == SelectorStatus::Ready.raw();
        let kind = if ready {
            DeviceType::from_raw(read(m, co::RANGE_WINDOW.first + co::DEVICE_TYPE.addr, 1)?[0])
        } else {
            None
        };
        let found = match kind {
            Some(kind) if wanted.is_none_or(|wanted| kind == wanted) => read_it(m, co::RANGE_WINDOW.first),
            _ => Err(anyhow!("no {what} at {path}: `heatbus status` lists the devices")),
        };
        write_words(m, co::SELECTOR.addr, &Path::HERE.to_words())?;
        found
    }

    /// The ports a coordinator's block shows from `base`: 0 for this
    /// one's, the window's start for the selected one's.
    fn ports_at(m: &mut Master, base: u16) -> Result<Vec<PortInfo>> {
        let count = read(m, base + co::PORT_COUNT.addr, 1)?[0];
        if count == 0 {
            return Ok(Vec::new());
        }
        let modes = read(m, base + co::PORT_1_MODE.addr, count)?;
        let zones = read(m, base + co::PORT_1_ZONE.addr, count)?;
        Ok((1..=count)
            .zip(modes.iter().zip(&zones))
            .map(|(number, (&mode, &zone))| PortInfo {
                number,
                mode: PortMode::from_raw(mode),
                zone: (zone != na::U16).then_some(zone),
            })
            .collect())
    }

    /// Say where zone `k`'s room unit is: `unit`, its path from the
    /// coordinator at the port, or none ([`Path::HERE`]). A zone that had
    /// the unit gives it up.
    pub fn set_unit(&mut self, k: u16, unit: Path) -> Result<()> {
        let m = &mut self.master;
        write_words(m, co::ZONE.addr, &[k]).with_context(|| format!("selecting zone {k}"))?;
        write_words(m, co::ZONE_UNIT.addr, &unit.to_words())
            .with_context(|| format!("zone {k}'s unit at {unit}: its first hop must be one of the coordinator's ports"))
    }

    /// Reset where zone `k`'s room unit is: unset, the coordinator takes it
    /// from the coordinator below that has it.
    pub fn reset_unit(&mut self, k: u16) -> Result<()> {
        let m = &mut self.master;
        write_words(m, co::ZONE.addr, &[k]).with_context(|| format!("selecting zone {k}"))?;
        write_words(m, co::ZONE_UNIT.addr, &[na::U16, na::U16]).with_context(|| format!("resetting zone {k}'s unit"))
    }

    /// The zone the room unit at `unit` is in, as the coordinator that has
    /// its port shows it (through the window, for one below).
    pub fn zone_of_unit(&mut self, unit: Path) -> Result<Option<u16>> {
        let (coordinator, port) = split_unit(unit)?;
        let ports = self.ports_of(coordinator)?;
        let port =
            ports.iter().find(|p| p.number == port).ok_or_else(|| anyhow!("{coordinator} has no port {port}"))?;
        Ok(port.zone)
    }

    /// Set port `port`'s mode.
    pub fn set_port_mode(&mut self, port: u16, mode: PortMode) -> Result<()> {
        write_words(&mut self.master, co::PORT_1_MODE.addr + port - 1, &[mode.raw()])
            .with_context(|| format!("port {port} cannot be {}", co::PORT_1_MODE.display(mode.raw().into())))
    }

    /// The devices the coordinator holds, each read through its window.
    pub fn devices(&mut self) -> Result<Vec<DeviceInfo>> {
        let (_, entries) = inventory(&mut self.master)?;
        let m = &mut self.master;
        write_words(m, co::WINDOW_BASE.addr, &[0]).context("setting window_base")?;
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            write_words(m, co::SELECTOR.addr, &entry.path.to_words())?;
            let status = read(m, co::SELECTOR_STATUS.addr, 1)?[0];
            let (kind, fw_version, error_flags) = if status == SelectorStatus::Ready.raw() {
                let words = read(m, co::RANGE_WINDOW.first, 3)?;
                // At the same address on every device type.
                let flags = read(m, co::RANGE_WINDOW.first + ru::ERROR_FLAGS.addr, 1)?[0];
                (DeviceType::from_raw(words[usize::from(ru::DEVICE_TYPE.addr)]), words[2], flags)
            } else {
                (None, 0, 0)
            };
            out.push(DeviceInfo { entry, kind, fw_version, error_flags, name: Name::EMPTY });
        }
        write_words(m, co::SELECTOR.addr, &Path::HERE.to_words())?;
        for device in out.iter_mut().filter(|d| d.kind == Some(DeviceType::Coordinator)) {
            device.name = self.board_name(device.entry.path)?.unwrap_or(Name::EMPTY);
        }
        Ok(out)
    }

    /// What the coordinator at `coordinator` is called, [`Path::HERE`] for
    /// the one at the port: its name as this one keeps it for that place in
    /// the tree, empty for none. `None` where it keeps no names for that
    /// place: a firmware before names (exception 02), or a path through no
    /// port of its board (03). Any other failure stays one, so a reply lost
    /// is never read as no name.
    pub fn board_name(&mut self, coordinator: Path) -> Result<Option<Name>> {
        let m = &mut self.master;
        let chosen = write_words(m, co::BOARD_NAME_PATH.addr, &coordinator.to_words());
        if let Err(e) = &chosen
            && let Some(Exception::IllegalDataAddress | Exception::IllegalDataValue) =
                e.downcast_ref::<MasterError>().and_then(MasterError::exception)
        {
            return Ok(None);
        }
        chosen.context("choosing a coordinator's name")?;
        #[expect(clippy::cast_possible_truncation, reason = "12 registers")]
        let words = read(m, coordinator::BOARD_NAME, NAME_REGISTERS as u16)?;
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
        let name = Name::from_bytes(&bytes);
        name.map(Some).ok_or_else(|| anyhow!("the name of the coordinator at {coordinator} is no text"))
    }

    /// Call the coordinator at `coordinator` `name`, "" for none. The one
    /// at the port keeps the name for that place, and passes it down.
    pub fn set_board_name(&mut self, coordinator: Path, name: &str) -> Result<()> {
        let name = Name::of(name).ok_or_else(|| anyhow!("{name:?}: a name is up to 24 bytes of text on one line"))?;
        let words: Vec<u16> =
            coordinator.to_words().into_iter().chain((0..NAME_REGISTERS).map(|i| name.word(i))).collect();
        write_words(&mut self.master, co::BOARD_NAME_PATH.addr, &words).with_context(|| {
            format!(
                "the name of the coordinator at {coordinator}: its path must lead through a port of this one, which \
                 keeps at most 16 names of coordinators below it"
            )
        })
    }

    /// Pass a setpoint command to zone `k`'s unit, as HA does (§8.3).
    /// A hold's `length` is in seconds, both words of `command_length`.
    pub fn command(&mut self, k: u16, command: SetpointCommand, value: Option<u16>, length: Option<u32>) -> Result<()> {
        let mut words = vec![k, command.raw()];
        words.extend(value);
        words.extend(length.map(heatbus_registers::words_of).into_iter().flatten());
        write_words(&mut self.master, co::COMMAND_ZONE.addr, &words).with_context(|| {
            format!(
                "zone {k}: its room unit must be reachable from the coordinator at the port, below it or on its ports"
            )
        })
    }

    /// What the coordinator still has on its way down the tree
    /// (`down_pending`, `DownPending` bits); 0 on a coordinator built
    /// before it, where the register is a gap.
    pub fn down_pending(&mut self) -> Result<u16> {
        Ok(read(&mut self.master, co::DOWN_PENDING.addr, 1)?[0])
    }

    /// The root's network page.
    pub fn network(&mut self) -> Result<NetworkPage> {
        let m = &mut self.master;
        let head = read(m, co::ROOT.addr, 10)?;
        let ssid = read(m, network::SSID, u16::try_from(network::SSID_BYTES / 2)?)?;
        let ntp = read(m, network::NTP_SERVER, u16::try_from(network::NTP_BYTES / 2)?)?;
        let mqtt = read(m, co::MQTT_STATE.addr, 5)?;
        let mqtt_text = |m: &mut _, start, bytes: usize| -> Result<String> {
            Ok(text_of(&read(m, start, u16::try_from(bytes / 2)?)?))
        };
        let mqtt_host = mqtt_text(m, network::MQTT_HOST, network::MQTT_BYTES)?;
        let mqtt_user = mqtt_text(m, network::MQTT_USER, network::MQTT_BYTES)?;
        let mqtt_prefix = mqtt_text(m, network::MQTT_PREFIX, network::PREFIX_BYTES)?;
        let mut ca = Ca::NONE;
        for (k, chunk) in (0..CA_BYTES / 2).collect::<Vec<_>>().chunks(CA_READ).enumerate() {
            let start = ca::MQTT_CA + u16::try_from(k * CA_READ)?;
            let words = read(m, start, u16::try_from(chunk.len())?)?;
            ca = ca.written(k * CA_READ, &words).ok_or_else(|| anyhow!("the certificate's range is shorter"))?;
        }
        // The admin page's, past the block of a release before it: none.
        let https = if_there(read(m, co::HTTPS_STATE.addr, 1))?.and_then(|w| HttpsState::from_raw(w[0]));
        let fingerprint = if_there(read(m, network::FINGERPRINT, 16))?.and_then(|words| {
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
            Some(bytes).filter(|b| b.iter().any(|&x| x != 0))
        });
        let admin_frame = if_there(mqtt_text(m, network::ADMIN_FRAME, network::FRAME_BYTES))?.unwrap_or_default();
        let address = u32::from(head[4]) << 16 | u32::from(head[5]);
        Ok(NetworkPage {
            https,
            fingerprint,
            admin_frame,
            root: head[0] == 1,
            set: head[1],
            wifi: WifiState::from_raw(head[2]),
            rssi_dbm: Some(head[3].cast_signed()).filter(|&r| r != na::I16),
            address: (address != 0).then(|| std::net::Ipv4Addr::from(address)),
            ntp_age_s: Some(head[6]).filter(|&a| a != na::U16),
            ntp_used: NtpSource::from_raw(head[7])
                .filter(|&s| s != NtpSource::None)
                .map(|source| (source, std::net::Ipv4Addr::from(u32::from(head[8]) << 16 | u32::from(head[9])))),
            ssid: text_of(&ssid),
            ntp_server: text_of(&ntp),
            mqtt: MqttState::from_raw(mqtt[0]),
            mqtt_port: mqtt[1],
            mqtt_tls: mqtt[2] == 1,
            mqtt_tls_insecure: mqtt[3] == 1,
            mqtt_no_commands: mqtt[4] == 1,
            // By the length it states: it may end in a byte of 0.
            mqtt_ca: ca.der().unwrap_or_else(|| ca.stored()).to_vec(),
            mqtt_host,
            mqtt_user,
            mqtt_prefix,
        })
    }

    /// Make the coordinator the root (`Some(true)`), not (`Some(false)`), or
    /// reset that (`None`).
    pub fn set_root(&mut self, root: Option<bool>) -> Result<()> {
        let word = root.map_or(na::U16, u16::from);
        write_words(&mut self.master, co::ROOT.addr, &[word]).context("writing root")
    }

    /// Set the MQTT broker's port (`Some`), or reset it to MQTT's own
    /// (`None`).
    pub fn set_mqtt_port(&mut self, port: Option<u16>) -> Result<()> {
        write_words(&mut self.master, co::MQTT_PORT.addr, &[port.unwrap_or(na::U16)]).context("writing mqtt_port")
    }

    /// Talk to the MQTT broker over TLS (`Some(true)`), plain TCP
    /// (`Some(false)`), or reset that (`None`).
    pub fn set_mqtt_tls(&mut self, tls: Option<bool>) -> Result<()> {
        write_words(&mut self.master, co::MQTT_TLS.addr, &[tls.map_or(na::U16, u16::from)]).context("writing mqtt_tls")
    }

    /// Check the broker's certificate (`Some(true)`), take any
    /// (`Some(false)`), or reset that to checking (`None`).
    pub fn set_mqtt_tls_check(&mut self, check: Option<bool>) -> Result<()> {
        let word = check.map_or(na::U16, |check| u16::from(!check));
        write_words(&mut self.master, co::MQTT_TLS_INSECURE.addr, &[word]).context("writing mqtt_tls_insecure")
    }

    /// Take commands over MQTT (`Some(true)`), none (`Some(false)`), or
    /// reset that to taking them (`None`).
    pub fn set_mqtt_commands(&mut self, commands: Option<bool>) -> Result<()> {
        let word = commands.map_or(na::U16, |commands| u16::from(!commands));
        write_words(&mut self.master, co::MQTT_NO_COMMANDS.addr, &[word]).context("writing mqtt_no_commands")
    }

    /// Write the owner's root certificate for the broker (DER), or clear it
    /// (empty), in requests of [`CA_READ`] registers.
    pub fn set_mqtt_ca(&mut self, der: &[u8]) -> Result<()> {
        ensure!(der.len() <= CA_BYTES, "the certificate: at most {CA_BYTES} bytes, this one has {}", der.len());
        let mut padded = der.to_vec();
        padded.resize(CA_BYTES, 0);
        let words: Vec<u16> = padded.chunks(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect();
        for (k, chunk) in words.chunks(CA_READ).enumerate() {
            let start = ca::MQTT_CA + u16::try_from(k * CA_READ)?;
            write_words(&mut self.master, start, chunk).context("writing the broker's root certificate")?;
        }
        Ok(())
    }

    /// Write `text` to the network page's text at `start`, of `bytes`;
    /// empty resets it.
    pub fn set_network_text(&mut self, start: u16, bytes: usize, text: &str, what: &str) -> Result<()> {
        ensure!(text.len() <= bytes, "{what}: at most {bytes} bytes");
        ensure!(!text.contains('\0'), "{what}: no 0 bytes");
        let mut padded = text.as_bytes().to_vec();
        padded.resize(bytes, 0);
        let words: Vec<u16> = padded.chunks(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect();
        write_words(&mut self.master, start, &words).with_context(|| format!("writing {what}"))
    }

    /// How the admin page lays the rooms out; `None` where the
    /// coordinator's release has no groups.
    pub fn layout(&mut self) -> Result<Option<Layout>> {
        let mut layout = Layout::DEFAULT;
        for part in layout::parts() {
            let count = u16::try_from(part.len())?;
            let Some(words) = if_there(read(&mut self.master, part.start, count))? else { return Ok(None) };
            let read = layout.written(part.start, &words).context("the rooms' groups lie elsewhere")?;
            layout = read.map_err(|e| anyhow!("the coordinator's rooms' groups are not valid: {e}"))?;
        }
        Ok(Some(layout))
    }

    /// Lay the rooms out as `layout` says.
    pub fn set_layout(&mut self, layout: &Layout) -> Result<()> {
        for part in layout::parts() {
            let words: Vec<u16> = part.clone().filter_map(|addr| layout.word(addr)).collect();
            write_words(&mut self.master, part.start, &words).context("writing the rooms' groups")?;
        }
        Ok(())
    }

    /// The weeks that rooms share and which zone follows which (§8.7);
    /// `None` where the coordinator's release has none.
    pub fn shared_weeks(&mut self) -> Result<Option<SharedWeeksPage>> {
        let m = &mut self.master;
        if if_there(read(m, shared_weeks::PAGE, 1))?.is_none() {
            return Ok(None);
        }
        let mut page = SharedWeeksPage { weeks: [None; WEEKS], follows: [None; ZONES] };
        for (i, week) in (0u16..).zip(&mut page.weeks) {
            write_words(m, shared_weeks::PAGE, &[i]).context("choosing a week that rooms share")?;
            let words = read(m, shared_weeks::PAGE + 1, u16::try_from(shared_weeks::PAGE_LEN - 1)?)?;
            let read = SharedWeek::from_words(&words).ok_or_else(|| anyhow!("shared week {i} is not valid"))?;
            *week = Some(read).filter(|read| *read != SharedWeek::NONE);
        }
        let follows = read(m, shared_weeks::FOLLOWS, u16::try_from(ZONES)?)?;
        for (follows, &word) in page.follows.iter_mut().zip(&follows) {
            *follows = shared_weeks::followed(word);
        }
        Ok(Some(page))
    }

    /// Make shared week `i` `week`, [`SharedWeek::NONE`] to take it away:
    /// the zones that follow it take its shape.
    pub fn set_shared_week(&mut self, i: usize, week: &SharedWeek) -> Result<()> {
        let mut words = vec![u16::try_from(i)?];
        words.extend(week.words());
        write_words(&mut self.master, shared_weeks::PAGE, &words)
            .with_context(|| format!("writing the shared week {:?}", week.name.as_str()))
    }

    /// Have zone `k` follow shared week `i`, whose shape becomes its own, or
    /// none, where it keeps the week it has.
    pub fn follow_week(&mut self, k: u16, i: Option<usize>) -> Result<()> {
        let word = u16::try_from(i.map_or(0, |i| i + 1))?;
        write_words(&mut self.master, shared_weeks::FOLLOWS + k, &[word])
            .with_context(|| format!("having zone {k} follow a shared week"))
    }

    /// The name of the shared week zone `k` follows; `None` for none.
    pub fn followed_week(&mut self, k: u16) -> Result<Option<Name>> {
        let m = &mut self.master;
        let word = if_there(read(m, shared_weeks::FOLLOWS + k, 1))?.and_then(|words| shared_weeks::followed(words[0]));
        let Some(i) = word else { return Ok(None) };
        write_words(m, shared_weeks::PAGE, &[u16::try_from(i)?]).context("choosing a week that rooms share")?;
        let words = read(m, shared_weeks::PAGE + 1, u16::try_from(NAME_REGISTERS)?)?;
        Ok(Name::EMPTY.written(0, &words))
    }

    /// Drop the admin page's HTTPS key: the root makes a new key and
    /// certificate.
    pub fn renew_certificate(&mut self) -> Result<()> {
        write_words(&mut self.master, co::HTTPS_RENEW.addr, &[1]).context("writing https_renew")
    }

    /// Drop the key the admin page's sessions are signed with: everyone is
    /// logged out, and the root makes a new key.
    pub fn log_out_everywhere(&mut self) -> Result<()> {
        write_words(&mut self.master, co::ADMIN_LOGOUT.addr, &[1]).context("writing admin_logout")
    }

    /// Hold the rollout, or let it go on.
    pub fn pause_rollout(&mut self, pause: bool) -> Result<()> {
        write_words(&mut self.master, co::ROLLOUT_PAUSE.addr, &[u16::from(pause)])
    }

    /// Lift a halted rollout: add one to `rollout_retry`, so every device
    /// that failed the image is offered it again, down the whole tree.
    pub fn retry_rollout(&mut self) -> Result<()> {
        let retry = read(&mut self.master, co::ROLLOUT_RETRY.addr, 1)?[0];
        write_words(&mut self.master, co::ROLLOUT_RETRY.addr, &[retry.wrapping_add(1).max(1)])
    }
}

/// How often a request is sent again where no good reply comes. A restore
/// is several hundred requests, and one lost reply must not stop it half
/// way.
const RETRIES: u8 = 3;

/// What was read, or `None` where the coordinator's release has no such
/// registers (exception 02). Any other failure stays one.
fn if_there<T>(read: Result<T>) -> Result<Option<T>> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(e) => match e.downcast_ref::<MasterError>().and_then(MasterError::exception) {
            Some(Exception::IllegalDataAddress) => Ok(None),
            _ => Err(e),
        },
    }
}

/// Registers a request of the owner's certificate takes: within a read's
/// and a write's most (125, 123).
const CA_READ: usize = 120;

/// The weeks that rooms share, as the root holds them (§8.7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedWeeksPage {
    /// Each by its place; `None` where there is none.
    pub weeks: [Option<SharedWeek>; WEEKS],
    /// The place of the one each zone follows.
    pub follows: [Option<usize>; ZONES],
}

/// The root's network settings and where its network stands (§4.9).
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "each is a register of its own")]
pub struct NetworkPage {
    /// Whether the coordinator is the root.
    pub root: bool,
    /// The Wi-Fi network's name; empty for none.
    pub ssid: String,
    /// The NTP server; empty for the firmware's default.
    pub ntp_server: String,
    /// `network_set`'s bits.
    pub set: u16,
    /// `wifi_state`.
    pub wifi: Option<WifiState>,
    /// The signal, in dBm.
    pub rssi_dbm: Option<i16>,
    /// The address its DHCP server gave.
    pub address: Option<std::net::Ipv4Addr>,
    /// Seconds since NTP last set the clock.
    pub ntp_age_s: Option<u16>,
    /// The NTP server last asked: where it came from, and its address.
    pub ntp_used: Option<(NtpSource, std::net::Ipv4Addr)>,
    /// `mqtt_state`.
    pub mqtt: Option<MqttState>,
    /// `mqtt_port`: 0 for MQTT's own.
    pub mqtt_port: u16,
    /// `mqtt_tls`.
    pub mqtt_tls: bool,
    /// `mqtt_tls_insecure`: the broker's certificate unchecked.
    pub mqtt_tls_insecure: bool,
    /// `mqtt_no_commands`: the root only publishes.
    pub mqtt_no_commands: bool,
    /// The owner's root certificate for the broker, as stored (DER, its
    /// trailing 0 bytes left out); empty for none.
    pub mqtt_ca: Vec<u8>,
    /// The MQTT broker's host; empty for none, MQTT off.
    pub mqtt_host: String,
    /// The MQTT user; empty for none.
    pub mqtt_user: String,
    /// The topics' prefix; empty for the firmware's default.
    pub mqtt_prefix: String,
    /// `https_state`; none on a release without the admin page.
    pub https: Option<HttpsState>,
    /// The admin page's certificate's SHA-256, while it has one.
    pub fingerprint: Option<Vec<u8>>,
    /// The origins that may frame the admin page; empty for the default.
    pub admin_frame: String,
}

impl NetworkPage {
    /// Whether a password is set.
    pub const fn has_password(&self) -> bool {
        self.set & network_set::WIFI_PASSWORD != 0
    }

    /// Whether an MQTT password is set.
    pub const fn has_mqtt_password(&self) -> bool {
        self.set & network_set::MQTT_PASSWORD != 0
    }

    /// Whether the admin page has a password.
    pub const fn has_admin_password(&self) -> bool {
        self.set & network_set::ADMIN_PASSWORD != 0
    }

    /// Whether the MQTT port was set.
    pub const fn mqtt_port_set(&self) -> bool {
        self.set & network_set::MQTT_PORT != 0
    }

    /// Whether TLS to the broker was set, on or off.
    pub const fn mqtt_tls_set(&self) -> bool {
        self.set & network_set::MQTT_TLS != 0
    }

    /// Whether checking the broker's certificate was set, on or off.
    pub const fn mqtt_tls_check_set(&self) -> bool {
        self.set & network_set::MQTT_TLS_INSECURE != 0
    }

    /// Whether taking commands over MQTT was set, on or off.
    pub const fn mqtt_commands_set(&self) -> bool {
        self.set & network_set::MQTT_NO_COMMANDS != 0
    }

    /// The broker's port: the one set, or MQTT's own for TCP or TLS.
    pub const fn mqtt_port_in_use(&self) -> u16 {
        match (self.mqtt_port, self.mqtt_tls) {
            (0, false) => network::DEFAULT_MQTT_PORT,
            (0, true) => network::DEFAULT_MQTT_TLS_PORT,
            (port, _) => port,
        }
    }
}

/// The text `words` hold, up to its first 0 byte.
fn text_of(words: &[u16]) -> String {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).take_while(|&b| b != 0).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The room unit at `unit`: its coordinator's path, and its port there.
pub fn split_unit(unit: Path) -> Result<(Path, u16)> {
    let hops: Vec<u8> = unit.hops().collect();
    let (&port, coordinator) = hops.split_last().ok_or_else(|| anyhow!("a room unit's path, as 1 or 2,1"))?;
    Ok((Path::from_hops(coordinator)?, u16::from(port)))
}

/// The zone of `pages` that `text` names: the one whose name it is,
/// without case, or else the one whose name it starts.
fn pick(pages: Vec<ZonePage>, text: &str) -> Result<ZonePage> {
    let wanted = text.to_lowercase();
    let (exact, starts): (Vec<_>, Vec<_>) = pages
        .into_iter()
        .filter(|p| p.name.to_lowercase().starts_with(&wanted) && !p.name.is_empty())
        .partition(|p| p.name.to_lowercase() == wanted);
    if let Some(page) = exact.into_iter().next() {
        return Ok(page);
    }
    match <[ZonePage; 1]>::try_from(starts) {
        Ok([page]) => Ok(page),
        Err(starts) if starts.is_empty() => bail!("no zone is named {text:?}; `heatbus zones --all` lists them"),
        Err(starts) => {
            let names: Vec<_> = starts.iter().map(|p| p.name.as_str()).collect();
            bail!("{text:?} could be any of {}", names.join(", "))
        }
    }
}

/// `changes` of `settings`, sorted, split into runs of adjacent registers.
fn runs<'a>(settings: &[Setting], changes: &'a [(usize, u16)]) -> Vec<&'a [(usize, u16)]> {
    let addr = |i: usize| settings[changes[i].0].reg.addr;
    let mut out = Vec::new();
    let mut start = 0;
    for i in 1..=changes.len() {
        if i == changes.len() || addr(i) != addr(i - 1) + 1 {
            out.push(&changes[start..i]);
            start = i;
        }
    }
    out
}

/// Which of [`setting::ZONE`] `zone_set` says were set, bit n for the n-th:
/// a setting's own bit is the one of its register's name.
fn which_set(zone_set: u16) -> u16 {
    let was_set = |s: &Setting| zone_set::DEF.bits.iter().any(|b| b.name == s.reg.name && zone_set & 1 << b.bit != 0);
    setting::ZONE.iter().enumerate().filter(|(_, s)| was_set(s)).fold(0, |set, (i, _)| set | 1 << i)
}

/// What a write of `run` was, for its error.
fn describe(settings: &[Setting], run: &[(usize, u16)]) -> String {
    let parts: Vec<_> = run.iter().map(|&(i, w)| format!("{}={}", settings[i].key, settings[i].show(w))).collect();
    format!("writing {} (refused: out of range, or limits that would cross?)", parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_zone_setting_has_its_bit_of_zone_set() {
        assert_eq!(which_set(u16::MAX), (1 << setting::ZONE.len()) - 1);
        assert_eq!(which_set(zone_set::ZONE_UNIT), 0, "the unit is none of them");
        assert_eq!(which_set(zone_set::ZONE_DUTY | zone_set::SETPOINT_MIN), 1 << 10 | 1);
    }

    #[test]
    fn writes_go_in_runs_of_adjacent_registers() {
        let changes = [(0, 1), (1, 2), (3, 4), (4, 5), (6, 7), (7, 8), (8, 9), (9, 10)];
        let runs: Vec<Vec<usize>> =
            runs(&setting::ZONE, &changes).iter().map(|r| r.iter().map(|c| c.0).collect()).collect();
        // The wall's range stands apart, and so does the setpoint, and the
        // guard's limit, with what opens the loops after it.
        assert_eq!(runs, [vec![0, 1], vec![3, 4], vec![6], vec![7], vec![8, 9]]);
        assert!(super::runs(&setting::ZONE, &[]).is_empty());
    }

    fn page(number: u16, name: &str) -> ZonePage {
        ZonePage {
            number,
            name: name.to_owned(),
            words: [0; setting::ZONE.len()],
            set: 0,
            unit_set: false,
            unit: Path::HERE,
            schedule_version: 0,
            actuators: Actuators::NONE,
            actuators_set: 0,
        }
    }

    #[test]
    fn a_zone_is_found_by_its_name_or_the_start_of_one() {
        let pages = || vec![page(0, "Living room"), page(1, "Bath"), page(2, "Bathroom"), page(3, "")];
        assert_eq!(pick(pages(), "living").unwrap().number, 0);
        assert_eq!(pick(pages(), "BATH").unwrap().number, 1, "a whole name wins over the start of another");
        assert_eq!(pick(pages(), "bathr").unwrap().number, 2);
        assert!(pick(pages(), "ba").unwrap_err().to_string().contains("Bath, Bathroom"));
        assert!(pick(pages(), "kitchen").is_err());
        assert!(pick(pages(), "").is_err(), "an empty name names nothing");
    }
}
