//! The coordinator's register block as its parent sees it (§4.4, §4.5,
//! §5.7): the header and `cmd` that every device has, its uptime, and the
//! selector with the window onto the block of the device it names, served
//! from this coordinator's mirrors, so a parent's read never waits on a
//! child (§4.5).
//!
//! A path (§4.3) is relative to this coordinator: 0 is the coordinator
//! itself, `[p]` the device on its port `p`, a deeper one a device below the
//! child coordinator there, as that child shows it. A device on a port is known once its poller has identified it
//! and read it in full, and stays known while stale, its data ageing (§4.6),
//! until the poller removes it.
//!
//! The inventory (§4.6) lists those devices, in path order, each with its
//! path, whether it is stale, and its age; `inventory_version` moves when
//! one joins, leaves, or turns stale or fresh, so a parent reads the
//! entries only then. `refresh_now` asks for a device's full block out of
//! turn (§4.6 forced refresh).
//!
//! The configuration (§12.8, [`Config`]) is read and written here too: the
//! house's settings in the identity range, and one zone's at a time in the
//! schedule range, the zone chosen by `zone`. A setting reads the value in
//! effect. A write sets it, even at the value it holds, and writing its
//! "not available" value resets it to the firmware's default; `house_set`
//! and `zone_set` show which are set. A write is checked as a whole, as
//! every write is (§5.2): a zone whose limits would cross gets exception
//! 03, and nothing changes. `config_version` moves once for each request
//! that changed the configuration.
//!
//! Proposals, where §5.7 is silent (14.12.2026): the window is read-only; a
//! read that touches it while the selector names no device gets exception
//! 0A (gateway path unavailable); a selector written with a malformed path
//! gets exception 03; `data_age` counts from the device's last answered
//! read, as [`RoomUnitPoller::age_ms`] does; the configuration's registers
//! and their reset, as above; the inventory's layout (an entry of 4
//! registers per device, from 0x0704) and `refresh_now` answering 0A for a
//! path it does not hold, 03 for a malformed one (15.12.2026); the error
//! registers (§13.7) at a room unit's addresses, with `port_link` while a
//! port's device is stale and `port_incompatible` while one cannot be used
//! (15.12.2026). The other
//! ranges of §5.7 are not itemised yet and read 0, as gaps do.
//!
//! # Platform contract
//!
//! - [`Coordinator::new`] with the configuration the NVM holds.
//! - [`Coordinator::advance`] once a second, with the uptime and the ports'
//!   pollers; [`Coordinator::set_condition`] for a save that failed, and
//!   [`Coordinator::bus_error`] for a malformed frame from the parent.
//! - Each request from the parent goes through
//!   [`heatbus_protocol::slave::serve`] with [`Coordinator::bank`], given
//!   the ports' pollers (port `p` at index `p − 1`) and the time; then
//!   [`Coordinator::take_command`], acted on after the reply is sent;
//!   [`Coordinator::take_changes`]: the house or the zones to store, and to
//!   keep on the units that show them ([`Zone::wanted`]); and
//!   [`Coordinator::take_refresh`]: the ports whose poller is to
//!   [`RoomUnitPoller::refresh`], and to wake.

use crate::network::nearby::Nearby;
use crate::network::trial::Trial;
use crate::network::{self, Network, Wifi};
use heatbus_control::levels::{self, LEVELS, Others, WEEK_WORDS, Week};
use heatbus_control::plan::Plan;
use heatbus_control::time::LocalTime;
use heatbus_protocol::Exception;
use heatbus_protocol::path::{MAX_PORT, Path};
use heatbus_protocol::slave::RegisterBank;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::bits::{down_pending, error_flags, zone_flags};
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::{
    Command, DeviceType, MqttState, NamesSync, PortMode, SelectorStatus, SetpointCommand, Valve, WifiState,
};
use heatbus_registers::{PROTOCOL_VERSION, Reg, na};

use crate::lengths::{self, Keeping};
use crate::names::Syncing;

use crate::baseline::{self, At, Base, Keeper, Turn, ZoneCommand};
use crate::board::{self, BoardSetting, Shown};
use crate::changed::{By, Changed};
use crate::clock::Clock;
use crate::config::{Config, ZONES, Zone};
use crate::crash::{self, Crash};
use crate::errors::{Condition, Errors};
use crate::hold::{self, Passing};
use crate::layout::Layout;
use crate::name::{NAME_REGISTERS, Name};
use crate::outputs::{Outputs, TestRefused, Tested, ValveTest, Valves};
use crate::owed::Owed;
use crate::poll::writes::Group;
use crate::poll::{Port, RoomUnitPoller};
use crate::regulate::{self, Drive, Reading, Regulator};
use crate::request;
use crate::shared_weeks::WEEKS;
use crate::update::rollout;
use crate::uplink::Uplink;
use crate::valves::{self, Above, Told};
use given::Given;
use settings::{Checked, Staged};

mod away;
mod given;
#[cfg(test)]
mod lossy;
#[cfg(test)]
mod restarts;
mod settings;
mod shared_weeks;
mod subtree;
pub mod tree;

use tree::{Held, Node};

/// The hot block's registers (§5.4), each a copy of another.
const HOT: [&Reg; 10] = [
    &co::HOT_CONFIG_VERSION,
    &co::HOT_INVENTORY_VERSION,
    &co::HOT_ZONE_STATE_VERSION,
    &co::HOT_ERROR_FLAGS,
    &co::HOT_CLOCK_STATUS,
    &co::HOT_DOWN_PENDING,
    &co::HOT_ROLLOUT_PAUSE,
    &co::HOT_ROLLOUT_RETRY,
    &co::HOT_ROLLOUT_GO,
    &co::HOT_OWN_VERSION,
];

/// What a coordinator's board is and can do.
#[derive(Clone, Copy, Debug)]
pub struct Board {
    /// A release's number (`heatbus_registers::Release`).
    pub fw_version: u16,
    /// The commands the platform carries out; writing any other gets
    /// exception 03.
    pub commands: &'static [Command],
    /// Its ports, port 1 first, each with the modes it can take
    /// (`port_count` is their number). A mode a port cannot take gets 03.
    pub ports: &'static [&'static [PortMode]],
    /// How many actuator channels it has (`channel_count`, at most
    /// [`CHANNELS`]).
    pub channels: usize,
}

/// The coordinator's own registers.
#[derive(Clone, Debug)]
pub struct Coordinator {
    board: &'static Board,
    uptime_s: u32,
    clock: Clock,
    selector: Path,
    /// The selected device's register the window starts at.
    window_base: u16,
    /// Which port answers the parent.
    uplink: Uplink,
    /// Its zones' regulation, and their state.
    regulator: Regulator,
    /// What its actuator channels do with it.
    outputs: Outputs,
    /// What the parent gave of the zones regulated elsewhere.
    above: Above,
    /// What each port's child showed of its zone state: its version, `None`
    /// while it shows none.
    below: [Option<u16>; MAX_PORTS],
    /// Moves when any of `below` does: added to the regulator's version, so
    /// `zone_state_version` moves with the zones below too.
    below_version: u16,
    /// `zone_changes` and `recent_zones`, the newest first.
    zone_changes: u16,
    recent_zones: [u8; 4],
    /// Each zone's unit's `setpoint_version`, as last held.
    setpoint_versions: [Option<u16>; ZONES],
    /// What each zone's base last was on its unit.
    keepers: [Keeper; ZONES],
    /// What each zone's unit last showed of its hold ([`hold`]).
    hold_keepers: [hold::Keeper; ZONES],
    /// Each zone's `schedule_version`.
    schedule_versions: [u16; ZONES],
    /// Each zone's [`Coordinator::levels_version`], less its
    /// `schedule_version`.
    levels_noted: [u16; ZONES],
    /// Each zone's setpoint command from the parent, until carried out.
    zone_commands: [Option<ZoneCommand>; ZONES],
    /// The hold last asked of each zone through [`Coordinator::command`]:
    /// its seconds, `None` for its end, and the uptime then.
    holds_asked: [Option<(Option<u32>, u32)>; ZONES],
    /// What the child each zone's unit is below just took of it.
    given: [Given; ZONES],
    /// The zones whose unit, on a port of this board, is being told that its
    /// hold ended, bit k for zone k: stored as on its way until then.
    ending: u64,
    /// The zones Away was sent to since it last began, changed or was
    /// ended, or maybe before a restart, bit k for zone k ([`crate::away`]).
    away_told: u64,
    /// The time at which the uptime was 0 by the clock, UTC s, as Away's
    /// ends count on it; `None` while there was no valid time.
    away_booted_utc_s: Option<u32>,
    /// Whether what Away still owes changed since it was last stored, and
    /// the uptime then.
    away_unsaved: bool,
    away_saved_s: u32,
    /// Settings of boards' own below, from the parent or the admin page,
    /// until the pollers have them ([`crate::board`]).
    boards: board::Queue,
    /// How far the least open pipe lengths kept for the boards below are on
    /// them ([`crate::lengths`]).
    lengths_keeping: Keeping,
    command: Option<Command>,
    config: Config,
    config_version: u16,
    zone: usize,
    /// The actuator channel the channel page shows.
    channel: usize,
    /// The coordinator whose name the name page shows, from here.
    name_path: Path,
    /// The round of all the names its parent is writing, if any.
    names_syncing: Syncing,
    /// The shared week the bus shows, and each one's shape's version
    /// ([`crate::shared_weeks`]).
    shared_week: usize,
    shapes: [u16; WEEKS],
    changes: Changes,
    /// What changed here since the last [`Coordinator::advance`]
    /// (`DownPending` bits): on its way down, though no poller knows yet.
    down_changed: u16,
    /// Each port's place in the inventory as the parent last saw it.
    listed: [Listing; MAX_PORTS],
    inventory_version: u16,
    errors: Errors,
    /// Its last crash, as the platform found it at start-up.
    crash: Option<Crash>,
    /// Ports to read out of turn, bit `i` for port `i + 1`.
    refresh: u16,
    /// Where the rollout of its release stands on each port, as the
    /// firmware last told, index `i` for port `i + 1`.
    rollouts: [rollout::View; MAX_PORTS],
    /// The least finished of `rollouts`: what the rollout page shows.
    rollout: rollout::View,
    /// How often what its own block shows of the rollout changed since
    /// boot, wrapping: a part of `hot_own_version`.
    rollouts_version: u16,
    /// `rollout_pause`.
    rollout_paused: bool,
    /// `rollout_retry`: the parent's retry counter (§12.7).
    rollout_retry: u16,
    /// `rollout_go`: the version the parent let boot, 0 for none (§12.7).
    rollout_go: u16,
    /// Where the network stands, as the firmware reports it.
    network: network::Status,
    /// Another Wi-Fi network tried from the admin page.
    wifi_trial: Trial,
    wifi_nearby: Nearby,
}

/// The most ports a coordinator has (§4.3: a hop is 4 bits, and 0 ends a
/// path). Ports past this are not served.
const MAX_PORTS: usize = MAX_PORT as usize;

/// Registers in an inventory entry: path (2), status, age.
const ENTRY_LEN: u16 = 4;
/// Where the inventory's first entry starts.
const ENTRIES: u16 = co::RANGE_INVENTORY.first + 4;
const _: () = assert!(
    co::INVENTORY_COUNT.addr == co::RANGE_INVENTORY.first
        && co::INVENTORY_VERSION.addr == co::INVENTORY_COUNT.addr + 1
        && (co::RANGE_INVENTORY.last + 1 - ENTRIES).is_multiple_of(ENTRY_LEN)
        && (co::RANGE_INVENTORY.last + 1 - ENTRIES) / ENTRY_LEN >= MAX_PORT as u16,
    "the inventory's count and version, then whole entries, one for every port at least"
);
const _: () = assert!(MAX_PORTS <= u16::BITS as usize, "a port's refresh is one bit");

/// A port's place in the inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listing {
    /// No device the selector can name.
    Absent,
    /// A device, answering; a coordinator's with the version of what its
    /// poller shows below it (`ChildPoller::shown_version`).
    Fresh(Option<u16>),
    /// A device whose polls fail, its data ageing (§4.6).
    Stale(Option<u16>),
}

impl Listing {
    fn of(port: &Port) -> Listing {
        let (held, below) = match port {
            Port::RoomUnit(poller) => (poller.mirror().is_some(), None),
            Port::Coordinator(poller) => (poller.own().is_some(), Some(poller.shown_version())),
            Port::Listening(_) | Port::Off => (false, None),
        };
        match (held, port.is_stale()) {
            (false, _) => Listing::Absent,
            (true, false) => Listing::Fresh(below),
            (true, true) => Listing::Stale(below),
        }
    }
}

/// What requests changed in the configuration since the platform last
/// took it ([`Coordinator::take_changes`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[must_use]
pub struct Changes {
    /// Which of the regions but the zones', as `Changes::OWN` to
    /// `Changes::SHARED_WEEKS`.
    regions: u8,
    zones: u64,
}

const _: () = assert!(ZONES <= u64::BITS as usize, "a zone's change is one bit");

impl Changes {
    /// Nothing changed.
    pub const NONE: Changes = Changes { regions: 0, zones: 0 };
    /// The coordinator's own settings.
    const OWN: Changes = Changes { regions: 1, zones: 0 };
    /// The house's.
    const HOUSE: Changes = Changes { regions: 1 << 1, zones: 0 };
    /// The root's network's.
    const NETWORK: Changes = Changes { regions: 1 << 2, zones: 0 };
    /// The rooms' layout.
    const LAYOUT: Changes = Changes { regions: 1 << 3, zones: 0 };
    /// Away's.
    const AWAY: Changes = Changes { regions: 1 << 4, zones: 0 };
    /// The weeks' that rooms share.
    const SHARED_WEEKS: Changes = Changes { regions: 1 << 5, zones: 0 };

    /// Zone `k`'s, one of [`ZONES`].
    const fn of_zone(k: usize) -> Changes {
        Changes { regions: 0, zones: 1 << k }
    }

    /// Whether any region of `other`'s changed.
    const fn has(self, other: Changes) -> bool {
        self.regions & other.regions != 0
    }

    /// Whether nothing changed.
    pub const fn is_empty(&self) -> bool {
        self.regions == 0 && self.zones == 0
    }

    /// Whether the root's network settings changed (§12.8 region 2).
    pub const fn network(&self) -> bool {
        self.has(Changes::NETWORK)
    }

    /// Whether the rooms' layout changed (§12.8 region 3).
    pub const fn layout(&self) -> bool {
        self.has(Changes::LAYOUT)
    }

    /// Whether Away changed (§12.8 region 5).
    pub const fn away(&self) -> bool {
        self.has(Changes::AWAY)
    }

    /// Whether the weeks rooms share changed, or which room follows which
    /// (§12.8 region 6).
    pub const fn shared_weeks(&self) -> bool {
        self.has(Changes::SHARED_WEEKS)
    }

    /// Whether the coordinator's own settings changed: its ports' modes and
    /// zones, its channels (§12.8 region 0).
    pub const fn own(&self) -> bool {
        self.has(Changes::OWN)
    }

    /// Whether the house's settings changed.
    pub const fn house(&self) -> bool {
        self.has(Changes::HOUSE)
    }

    /// Whether zone `k`'s settings changed.
    pub const fn zone(&self, k: usize) -> bool {
        k < ZONES && self.zones & (1 << k) != 0
    }

    /// Everything either changed.
    pub const fn union(self, other: Changes) -> Changes {
        Changes { regions: self.regions | other.regions, zones: self.zones | other.zones }
    }

    /// What of it goes down the tree, as `DownPending` bits.
    const fn down(self) -> u16 {
        (if self.house() { down_pending::HOUSE } else { 0 }) | (if self.zones != 0 { down_pending::ZONES } else { 0 })
    }
}

impl Coordinator {
    /// Boot on `board`, with the configuration the NVM holds.
    pub const fn new(board: &'static Board, config: Config) -> Coordinator {
        Coordinator {
            board,
            uptime_s: 0,
            clock: Clock::NEW,
            selector: Path::HERE,
            window_base: 0,
            uplink: Uplink::new(&config.ports, 0),
            regulator: Regulator::new(),
            outputs: Outputs::new(),
            above: Above::NONE,
            below: [None; MAX_PORTS],
            below_version: 0,
            zone_changes: 0,
            recent_zones: [0xFF; 4],
            setpoint_versions: [None; ZONES],
            keepers: [Keeper::NEW; ZONES],
            hold_keepers: [hold::Keeper::NEW; ZONES],
            schedule_versions: [0; ZONES],
            levels_noted: [0; ZONES],
            zone_commands: [None; ZONES],
            holds_asked: [None; ZONES],
            given: [Given::NONE; ZONES],
            ending: 0,
            // What was told before a restart is not known: taken for told.
            away_told: u64::MAX,
            away_booted_utc_s: None,
            away_unsaved: false,
            away_saved_s: 0,
            boards: board::Queue::NONE,
            lengths_keeping: Keeping::NEW,
            command: None,
            config,
            config_version: 0,
            zone: 0,
            channel: 0,
            name_path: Path::HERE,
            names_syncing: Syncing::NONE,
            shared_week: 0,
            shapes: [0; WEEKS],
            changes: Changes::NONE,
            down_changed: 0,
            listed: [Listing::Absent; MAX_PORTS],
            inventory_version: 0,
            refresh: 0,
            errors: Errors::NONE,
            crash: None,
            rollouts: [rollout::View::NONE; MAX_PORTS],
            rollout: rollout::View::NONE,
            rollouts_version: 0,
            rollout_paused: false,
            rollout_retry: 0,
            rollout_go: 0,
            network: network::Status::OFF,
            wifi_trial: Trial::NONE,
            wifi_nearby: Nearby::NONE,
        }
    }

    /// Where the network stands now (§4.9), for the network page.
    pub const fn set_network_status(&mut self, status: network::Status) {
        self.network = status;
    }

    /// Keep `key` as the HTTPS server's, which the firmware made because
    /// the configuration held none: stored with the network's settings.
    pub fn set_https_key(&mut self, key: [u8; network::KEY_BYTES]) {
        self.set_network(&self.config.network.with_https_key(Some(key)));
    }

    /// Keep `hash` as the admin page's password, the firmware's hash of
    /// `password`, the one that waited to be hashed; stored with the
    /// network's settings. A password written meanwhile waits on.
    pub fn set_admin_hash(
        &mut self,
        password: &crate::text::Text<{ crate::admin::password::MAX_BYTES }>,
        hash: crate::admin::password::PasswordHash,
    ) {
        self.set_network(&self.config.network.with_admin_hash(password, hash));
    }

    /// Keep `hash` as the admin page's password, changed on the page by a
    /// session of the key `under`, and `key` as the session key from now on:
    /// every other session ends. `false`, and nothing kept, where `under` is
    /// no longer the key: the sessions ended while the password was hashed.
    #[must_use]
    pub fn change_admin_password(
        &mut self,
        hash: crate::admin::password::PasswordHash,
        under: &[u8; crate::admin::session::KEY_BYTES],
        key: [u8; crate::admin::session::KEY_BYTES],
    ) -> bool {
        let holds = self.config.network.session_key() == Some(under);
        if holds {
            self.set_network(&self.config.network.with_admin_password_changed(hash, key));
        }
        holds
    }

    /// Keep `key` as the one that signs the admin page's sessions, which
    /// the firmware made because the configuration held none; or drop it
    /// with `None` (a logout everywhere): every session ends.
    pub fn set_session_key(&mut self, key: Option<[u8; crate::admin::session::KEY_BYTES]>) {
        self.set_network(&self.config.network.with_session_key(key));
    }

    /// Drop the HTTPS server's key where `https` (`https_renew`), and the
    /// session key where `session` (`admin_logout`): the firmware makes
    /// new ones.
    fn drop_keys(&mut self, https: bool, session: bool) {
        let mut network = self.config.network;
        if https {
            network = network.with_https_key(None);
        }
        if session {
            network = network.with_session_key(None);
        }
        if https || session {
            self.set_network(&network);
        }
    }

    /// Where the network stands, as last reported.
    pub const fn network_status(&self) -> &network::Status {
        &self.network
    }

    /// The Wi-Fi network to be on at `now_ms`: the settings', or the one on
    /// trial (`crate::network::trial`, whose contract the caller keeps).
    pub fn wifi(&mut self, now_ms: u64) -> Option<Wifi> {
        self.wifi_trial.step(self.config.network.wifi(), now_ms)
    }

    /// The networks around the root, searched for from the admin page.
    pub const fn wifi_nearby(&self) -> &Nearby {
        &self.wifi_nearby
    }

    /// [`Self::wifi_nearby`], to ask for a search or to tell of one.
    pub const fn wifi_nearby_mut(&mut self) -> &mut Nearby {
        &mut self.wifi_nearby
    }

    /// The trial of another Wi-Fi network, and how the last one ended.
    pub const fn wifi_trial(&self) -> &Trial {
        &self.wifi_trial
    }

    /// Who joins the Wi-Fi tells of `wifi` at `now_ms`: that the root has an
    /// address on it, or why a join of it failed.
    pub fn wifi_told(&mut self, wifi: &Wifi, joined: Result<(), WifiState>, now_ms: u64) {
        match joined {
            Ok(()) => self.wifi_trial.online(wifi, now_ms),
            Err(why) => self.wifi_trial.join_failed(wifi, why, now_ms),
        }
    }

    /// Try `wifi`, asked for on the admin page at `now_ms`. `false`, and
    /// nothing tried, where it is the network set already, or this is not
    /// the root.
    #[must_use]
    pub fn try_wifi(&mut self, wifi: Wifi, now_ms: u64) -> bool {
        let new = self.config.network.root && self.config.network.wifi() != Some(wifi);
        if new {
            self.wifi_trial.ask(wifi, now_ms);
        }
        new
    }

    /// A logged-in page opened its feed over a connection that began at
    /// `since_ms`: where that was over the network on trial, it is kept, as
    /// the settings' from now on. Whether it was.
    pub fn wifi_reached(&mut self, since_ms: u64) -> bool {
        let kept = self.wifi_trial.reached(since_ms);
        if let Some(wifi) = kept {
            self.set_network(&self.config.network.with_wifi(wifi));
        }
        kept.is_some()
    }

    /// Set the NTP server from the admin page; none takes the DHCP server's.
    pub fn set_ntp_server(&mut self, server: crate::text::Text<{ network::NTP_BYTES }>) {
        self.set_network(&self.config.network.with_ntp_server(server));
    }

    /// Set the MQTT broker from the admin page, all of `change` or none:
    /// whether it was.
    #[must_use]
    pub fn set_mqtt(&mut self, change: &network::MqttChange) -> bool {
        let network = self.config.network.with_mqtt(change);
        if let Some(network) = &network {
            self.set_network(network);
        }
        network.is_some()
    }

    /// Set the owner's root certificate for the MQTT broker from the admin
    /// page, or none.
    pub fn set_mqtt_ca(&mut self, ca: network::ca::Ca) {
        self.set_network(&self.config.network.with_mqtt_ca(ca));
    }

    /// Set the origins that may frame the admin page, none for the default,
    /// from the page: whether it was, as CSP must be able to take them.
    #[must_use]
    pub fn set_admin_frame(&mut self, frame: crate::text::Text<{ network::FRAME_BYTES }>) -> bool {
        let network = self.config.network.with_admin_frame(frame);
        if let Some(network) = &network {
            self.set_network(network);
        }
        network.is_some()
    }

    /// A frame addressed to this coordinator came in on `port`, numbered
    /// from 1, at `now_ms`: whether to serve it there (§4.8,
    /// [`Uplink::heard`]).
    pub fn heard(&mut self, port: usize, now_ms: u64) -> bool {
        self.uplink.heard(&self.config.ports, port, now_ms)
    }

    /// Whether port `port`, numbered from 1, may probe its line at `now_ms`
    /// ([`crate::poll::probe`], §4.9): only while the coordinator has a
    /// parent, heard within [`crate::uplink::HOLD_MS`] on another port, or
    /// is the root, which needs nobody above it. So the tree is discovered
    /// from the root down, and two coordinators with no parent never both
    /// take a link as master. The port that hears a parent, on the root a
    /// PC's, is left alone.
    pub fn may_probe(&self, port: usize, now_ms: u64) -> bool {
        self.uplink.holder(now_ms).map_or(self.config.network.root, |up| up != port)
    }

    /// Port `port`, numbered from 1, found a device that makes it `mode`
    /// (§4.9, applied at once): the mode is set, as a parent's write would
    /// set it, and stored. Nothing where the port is not listening, or
    /// cannot take the mode; whether it was set.
    pub fn found(&mut self, port: usize, mode: PortMode) -> bool {
        let i = port.wrapping_sub(1);
        let takes = self.board.ports.get(i).is_some_and(|modes| modes.contains(&mode));
        if !takes || self.config.ports.mode(port) != PortMode::Unconfigured {
            return false;
        }
        self.config.ports.modes[i] = mode;
        self.config.ports.set = self.config.ports.set.with(i);
        self.config_version = self.config_version.wrapping_add(1);
        self.changes = self.changes.union(Changes::OWN);
        true
    }

    /// Its zones' regulation (§10.3).
    pub const fn regulator(&self) -> &Regulator {
        &self.regulator
    }

    /// What its actuator channels do (§6.2): [`Outputs::fed`] is what the
    /// board drives.
    pub const fn outputs(&self) -> &Outputs {
        &self.outputs
    }

    /// Register `addr` of what every channel of its board does at once.
    fn channels_word(&self, addr: u16) -> Option<u16> {
        self.outputs.word(addr, self.board.channels)
    }

    /// Zone `k`'s entry in the zone state (§10.3), with `ports`: its own
    /// where it regulates the zone, else the first child's below which it
    /// is regulated; `None` where nobody does.
    pub fn zone_entry(&self, ports: &[Port], k: usize) -> Option<regulate::Entry> {
        if let Some(zone) = self.regulator.zone(k).filter(|z| z.flags != 0) {
            return Some(zone.words());
        }
        ports.iter().find_map(|port| match port {
            Port::Coordinator(child) => child.zone_state(k).copied(),
            _ => None,
        })
    }

    /// What zone `k`'s loops are to do, as this coordinator knows it, with
    /// `ports`, at `now_ms` ([`valves`]): its own regulation, else a child's
    /// zone state but that of the port at index `except`, else what the
    /// parent gave; `None` where none of them knows.
    pub fn valve(&self, ports: &[Port], k: usize, now_ms: u64, except: Option<usize>) -> Option<Valve> {
        let of = |flags: u16| if flags & zone_flags::OPEN != 0 { Valve::Open } else { Valve::Closed };
        if let Some(zone) = self.regulator.zone(k).filter(|z| z.flags != 0) {
            return Some(of(zone.flags));
        }
        let below = ports.iter().enumerate().filter(|&(i, _)| Some(i) != except).find_map(|(_, port)| match port {
            Port::Coordinator(child) => child.zone_state(k).map(|entry| of(entry[0])),
            _ => None,
        });
        below.or_else(|| self.above.told(now_ms).valve(k))
    }

    /// Drive its channels as its zones say, and tell each child what it
    /// cannot know of the zones whose actuators are on it or below it
    /// ([`valves`]).
    fn drive(&mut self, uptime_s: u32, now_ms: u64, ports: &mut [Port]) {
        let utc_s = self.utc_s(now_ms);
        let valves: Valves = core::array::from_fn(|k| self.valve(ports, k, now_ms, None));
        self.outputs.step(uptime_s, utc_s, self.board.channels, &self.config, &valves);
        let mut told = [Told::NONE; MAX_PORTS];
        for (i, told) in told.iter_mut().enumerate().take(ports.len()) {
            let hop = u8::try_from(i + 1).ok();
            for (k, zone) in self.config.zones.iter().enumerate() {
                if !zone.actuators.is_none()
                    && zone.actuators.board.first() == hop
                    && let Some(valve) = self.valve(ports, k, now_ms, Some(i))
                {
                    *told = told.with(k, valve);
                }
            }
        }
        for (port, told) in ports.iter_mut().zip(told) {
            if let Port::Coordinator(child) = port {
                child.want_valves(told);
            }
        }
    }

    /// Pass setpoint `command` to zone `k`'s room unit, as a parent's write
    /// of the command registers would (the root's MQTT side, §13), with
    /// `ports`: whether it was taken, the zone's unit being where a command
    /// can reach it.
    pub fn command(&mut self, ports: &[Port], k: usize, command: ZoneCommand) -> bool {
        if k >= ZONES || !reaches_unit(&self.config, ports, k) {
            return false;
        }
        // No command for the unit: this coordinator's own zone changes.
        if let ZoneCommand::Set(value) = command {
            return self.set_in_force(ports, k, value, By::Bus);
        }
        self.leave_away(k);
        self.ask_hold(k, command);
        true
    }

    /// Pass `command`, a hold or its end, on to zone `k`'s unit, which one
    /// can reach.
    fn ask_hold(&mut self, k: usize, command: ZoneCommand) {
        let seconds = match command {
            ZoneCommand::Hold { seconds, .. } => Some(seconds),
            ZoneCommand::EndHold | ZoneCommand::Set(_) => None,
        };
        self.holds_asked[k] = Some((seconds, self.uptime_s));
        self.pass_on(k, command);
    }

    /// Give zone `k`'s `command` its way to the unit, a hold or its end
    /// stored until the next coordinator, or the unit's poller, took it.
    fn pass_on(&mut self, k: usize, command: ZoneCommand) {
        let utc_s = self.utc_s(self.now_ms());
        let (Some(slot), Some(zone)) = (self.zone_commands.get_mut(k), self.config.zones.get_mut(k)) else { return };
        *slot = Some(command);
        self.down_changed |= down_pending::SETPOINT;
        if !matches!(command, ZoneCommand::Set(_)) {
            zone.passing = Passing::of(command, utc_s);
            self.changes = self.changes.union(Changes::of_zone(k));
        }
    }

    /// What a child took of a zone and lost by a restart before it stored it
    /// is owed it again ([`given`]).
    fn give_again(&mut self, ports: &mut [Port]) {
        for (k, given) in self.given.iter_mut().enumerate() {
            let zone = &mut self.config.zones[k];
            let hop = zone.unit.first().filter(|_| !zone.unit.rest().is_here());
            let port = hop.and_then(|hop| ports.get_mut(usize::from(hop).checked_sub(1)?));
            let Some(Port::Coordinator(child)) = port else {
                *given = Given::NONE;
                continue;
            };
            let Some((levels, passing)) = given.lost(child.started_s(), self.uptime_s) else { continue };
            zone.owed = zone.owed.union(levels);
            if zone.passing.is_none() && passing.is_some() {
                zone.passing = passing;
                child.forget_answer(k);
            }
            self.changes = self.changes.union(Changes::of_zone(k));
        }
    }

    /// Keep the holds on their way through here moving, at `utc_s`
    /// ([`Passing`]): one the child below took or refused is done with; one
    /// that nothing carries, after a restart or as the child was forgotten,
    /// sets out again; and one that waits is told what is left of it.
    fn pass_holds(&mut self, ports: &mut [Port], utc_s: Option<u32>) {
        for k in 0..ZONES {
            let zone = &self.config.zones[k];
            let Some(passing) = zone.passing else { continue };
            let hop = zone.unit.first().filter(|_| !zone.unit.rest().is_here());
            let child = hop.and_then(|hop| ports.get_mut(usize::from(hop).checked_sub(1)?));
            let child = if let Some(Port::Coordinator(child)) = child { Some(child) } else { None };
            let done = self.zone_commands[k].is_none() && child.as_ref().is_some_and(|child| child.hold_answered(k));
            if zone.unit.is_here() || done {
                if done {
                    self.given[k].took(Owed::NONE, Some(passing), self.uptime_s);
                }
                self.config.zones[k].passing = None;
                self.ending &= !(1 << k);
                self.changes = self.changes.union(Changes::of_zone(k));
                continue;
            }
            if self.ending & 1 << k != 0 {
                // With its unit's poller.
                continue;
            }
            let Some(command) = passing.command(utc_s) else { continue };
            if command == ZoneCommand::EndHold && passing != Passing::End {
                // Its end passed as it waited: what is asked now is that end.
                self.config.zones[k].passing = Some(Passing::End);
                self.changes = self.changes.union(Changes::of_zone(k));
            }
            // A `set` that waits goes first: the hold after it.
            let still =
                |waiting: ZoneCommand| matches!(waiting, ZoneCommand::Set(_)) || Passing::still(waiting, command);
            if let Some(waiting) = self.zone_commands[k] {
                if !still(waiting) {
                    self.zone_commands[k] = Some(command);
                }
            } else if let Some(child) = child
                && let Some(waiting) = child.waiting(k)
            {
                if !still(waiting) {
                    child.command(k, command);
                }
            } else if reaches_unit(&self.config, ports, k) {
                self.zone_commands[k] = Some(command);
            }
        }
    }

    /// Somebody asks another hold of zone `k`, or its end: Away owes it
    /// nothing any more.
    const fn leave_away(&mut self, k: usize) {
        self.away_unsaved |= self.config.away.left(k);
    }

    /// Give the level in force in zone `k` the temperature `value`, for
    /// good, as a turn of the ring at the wall does (§8.7), noted as
    /// changed from `by`: stored, and kept below, where the zone's unit
    /// gets it as its base. Whether it was taken: only for a zone with a
    /// room unit where a command can reach it, as a hold is, since a room
    /// without one has no temperature to change.
    pub fn set_in_force(&mut self, ports: &[Port], k: usize, value: DeciCelsius, by: By) -> bool {
        if !reaches_unit(&self.config, ports, k) {
            return false;
        }
        let local = self.clock.local(self.now_ms(), &self.config.house.time_zone());
        self.change_zone(k, by, |zone| {
            zone.set_level(zone.level_in_force(local), value);
        })
    }

    /// Its clock's time as of the last [`Coordinator::advance`], in ms:
    /// what a change between two of them is dated by.
    fn now_ms(&self) -> u64 {
        u64::from(self.uptime_s) * 1_000
    }

    /// The hold asked of zone `k` through [`Coordinator::command`] within
    /// the last [`HOLD_NEWS_S`]: its seconds, `Some(None)` for its end;
    /// `None` where nothing was, and what its unit last showed is the
    /// newer. A hold or its end takes a second or two to come back from the
    /// unit, below a child the longer, and what is asked meanwhile must go
    /// by what was asked before it (review, 21.12.2026).
    pub fn hold_asked(&self, k: usize) -> Option<Option<u32>> {
        let (hold, at_s) = (*self.holds_asked.get(k)?)?;
        (self.uptime_s.saturating_sub(at_s) <= HOLD_NEWS_S).then_some(hold)
    }

    /// Whether something changed here that the pollers have not seen:
    /// [`Coordinator::advance`] is to be called at once.
    pub const fn has_news(&self) -> bool {
        self.down_changed != 0
    }

    /// Set zone `k`'s normal temperature, the first of its levels, as a
    /// parent's write of `normal_setpoint` would (the root's MQTT side, §13),
    /// noted as changed from `by`: stored, and kept below; a hold running
    /// goes on. Whether there is such a zone.
    pub fn set_normal(&mut self, k: usize, value: DeciCelsius, by: By) -> bool {
        self.change_zone(k, by, |zone| zone.set_normal(value))
    }

    /// Set zone `k`'s levels beside Normal and its week, as a parent's
    /// write of them would (the admin page's editor, §4.9): the half hours
    /// of a level taken out of use become Normal's ([`Zone::set_week`]);
    /// stored, kept below, and its `schedule_version` moved where they
    /// differ, a level's new temperature noted as changed from `by`.
    /// Whether there is such a zone.
    ///
    /// A zone that follows a week rooms share, and whose week is now
    /// another, follows it no more ([`crate::shared_weeks`]).
    pub fn set_week(&mut self, k: usize, others: &Others, week: &Week, by: By) -> bool {
        let Some(mut zone) = self.config.zones.get(k).copied() else { return false };
        zone.set_week(others, week);
        self.keep_week(k, &zone.others, &zone.week, by);
        if self.shape_followed(k).is_some_and(|shape| shape != zone.week) {
            self.follow(k, None);
        }
        true
    }

    /// Zone `k`'s `schedule_version`: it moves whenever the zone's week
    /// changes, and starts at 0 with the coordinator. 0 for no such zone.
    pub fn schedule_version(&self, k: usize) -> u16 {
        self.schedule_versions.get(k).copied().unwrap_or(0)
    }

    /// A number that moves whenever zone `k`'s levels or week may have
    /// changed, or what is noted of where a level was changed from: more
    /// than `schedule_version`, which a parent reads and which a change at
    /// the wall leaves. What shows them reads them again by it (the admin
    /// page's week). 0 for no such zone.
    pub fn levels_version(&self, k: usize) -> u16 {
        self.levels_noted.get(k).map_or(0, |noted| noted.wrapping_add(self.schedule_version(k)))
    }

    /// Set the house's `settings`, each a register of the bank and its raw
    /// value (as [`request::written`] gives them), as one write request of a
    /// parent's would (the admin page's side, §4.9): checked as a whole, stored and kept below; nothing
    /// changes where one is not valid. The selected zone stays selected.
    pub fn set_house(
        &mut self,
        settings: impl IntoIterator<Item = Result<(&'static Reg, u32), Exception>>,
    ) -> Result<(), Exception> {
        self.configure(self.zone, None, settings, By::Bus)
    }

    /// Set zone `k`'s `name`, where given, and its `settings`, as
    /// [`Coordinator::set_house`] sets the house's; a level's new
    /// temperature among them is noted as changed from `by`.
    pub fn set_zone(
        &mut self,
        k: usize,
        name: Option<Name>,
        settings: impl IntoIterator<Item = Result<(&'static Reg, u32), Exception>>,
        by: By,
    ) -> Result<(), Exception> {
        self.configure(k, name, settings, by)
    }

    /// What it shows of its board's own settings (`own_set` and after).
    pub fn board_shown(&self) -> Shown {
        Shown::of(self.board.ports, &self.config.ports, &self.config.manifold)
    }

    /// The port that answers the parent at `now_ms`, 0 for none
    /// (`uplink_port`).
    pub fn uplink_port(&self, now_ms: u64) -> usize {
        self.uplink.holder(now_ms).unwrap_or(0)
    }

    /// Set `settings` of the board at `board`, each a register there and
    /// its raw value: this coordinator's own at once, all or none, as a
    /// write request would; another's passed down ([`crate::board`]) with
    /// `ports`, each checked first as far as this coordinator knows the
    /// board (the admin page's side, §4.9). 03 for a value it cannot take,
    /// 0A where no coordinator answers there, 06 where there is no room for
    /// all of them yet.
    pub fn set_board(
        &mut self,
        ports: &[Port],
        board: Path,
        settings: impl Iterator<Item = Result<(&'static Reg, u32), Exception>> + Clone,
    ) -> Result<(), Exception> {
        self.check_board(ports, board, settings.clone())?;
        if board.is_here() {
            return self.configure(self.zone, None, settings, By::Bus);
        }
        for (reg, bits) in settings.flatten() {
            if let Some(setting) = BoardSetting::of(board, reg.addr, request::low(bits)) {
                self.pass_board(setting);
            }
        }
        Ok(())
    }

    /// Whether [`Coordinator::set_board`] would take `settings`, and why not
    /// where it would not; nothing is changed.
    pub fn check_board(
        &self,
        ports: &[Port],
        board: Path,
        settings: impl Iterator<Item = Result<(&'static Reg, u32), Exception>> + Clone,
    ) -> Result<(), Exception> {
        let of = |(reg, bits): (&'static Reg, u32)| {
            BoardSetting::of(board, reg.addr, request::low(bits)).ok_or(Exception::IllegalDataValue)
        };
        if board.is_here() {
            // No uplink to keep: the page does not come by the root's ports.
            let shown = self.board_shown();
            for setting in settings.clone() {
                let setting = of(setting?)?;
                // Its own stored settings: not a room unit's.
                let allowed = setting.reg().is_some() && shown.allows(&setting, 0);
                allowed.then_some(()).ok_or(Exception::IllegalDataValue)?;
            }
            return self.check_settings(self.zone, settings);
        }
        let mut count = 0;
        for setting in settings {
            passes(ports, of(setting?)?)?;
            count += 1;
        }
        if count > self.boards.room() {
            return Err(Exception::ServerDeviceBusy);
        }
        Ok(())
    }

    /// Carry out `setting` ([`crate::board`]): this board's own at once, the
    /// test of a channel too, a restart after the reply
    /// ([`Coordinator::take_command`]), another
    /// board's passed down with `ports`. `uplink` is the port that answers
    /// the parent it came from, 0 for none, as from the admin page. 03 for
    /// what the board cannot take, 0A where none answers there, 06 where
    /// there is no room for it yet.
    pub fn board_command(&mut self, ports: &[Port], setting: BoardSetting, uplink: usize) -> Result<(), Exception> {
        if let Some(Some(test)) = setting.tests()
            && let Tested::Zone(k) = test.tested()
            && !self.config.zones.get(k).is_some_and(|zone| zone.has_loops_on(setting.board))
        {
            return Err(Exception::IllegalDataValue);
        }
        if !setting.board.is_here() {
            passes(ports, setting)?;
            return self.pass_board(setting).then_some(()).ok_or(Exception::ServerDeviceBusy);
        }
        if setting.is_restart() {
            self.command = Some(request::command(setting.value(), self.board.commands)?);
            return Ok(());
        }
        if let Some(test) = setting.tests() {
            return self.test_valves(test);
        }
        let allowed = self.board_shown().allows(&setting, uplink);
        let reg = setting.reg().filter(|_| allowed).ok_or(Exception::IllegalDataValue)?;
        self.configure(self.zone, None, [Ok((reg, setting.value().into()))], By::Bus)
    }

    /// Open or close some of this board's valves by hand, or end that
    /// ([`Outputs::set_test`]); 03 for a channel the board does not have or an
    /// end no test can have, 04 without a clock.
    fn test_valves(&mut self, test: Option<ValveTest>) -> Result<(), Exception> {
        if test.is_some_and(|test| matches!(test.tested(), Tested::Channel(ch) if ch >= self.board.channels)) {
            return Err(Exception::IllegalDataValue);
        }
        self.outputs.set_test(test).map_err(|refused| match refused {
            TestRefused::NoClock => Exception::ServerDeviceFailure,
            TestRefused::End => Exception::IllegalDataValue,
        })
    }

    /// Zone `k` and its room `unit` on a port of this board, at `at`: a
    /// command for it passed on, and its base and its hold kept on the unit
    /// ([`baseline`], [`hold`]). What the zone is regulated by, and whether
    /// its configuration changed; `None` for no zone of the house with a
    /// unit.
    fn keep_unit(&mut self, k: usize, unit: &mut RoomUnitPoller, at: At) -> Option<(Drive, bool)> {
        let time_zone = self.config.house.time_zone();
        let (zone, keeper) = (self.config.zones.get_mut(k)?, self.keepers.get_mut(k)?);
        let (hold_keeper, port) = (self.hold_keepers.get_mut(k)?, zone.unit.first()?);
        // A unit in safe mode refuses a command, which then waits for it,
        // as it does for a unit below a child in safe mode.
        let command = if unit.in_safe_mode() { None } else { self.zone_commands.get_mut(k)?.take() };
        let hold_before = zone.hold;
        let mut changed = command.is_some_and(|command| command.apply(zone, unit, at));
        match command {
            None | Some(ZoneCommand::Set(_)) => {}
            // Its unit's poller has it, which a restart would lose, and the
            // unit's hold would then be taken for one begun at the wall.
            Some(ZoneCommand::EndHold) if zone.passing.is_some() => self.ending |= 1 << k,
            // The zone's own from here on, stored as such.
            Some(_) => {
                if zone.passing.take().is_some() {
                    self.changes = self.changes.union(Changes::of_zone(k));
                }
            }
        }
        if self.ending & 1 << k != 0 && !unit.ends_hold() {
            // Done, or a newer hold took its place.
            self.ending &= !(1 << k);
            if zone.passing == Some(Passing::End) {
                zone.passing = None;
                self.changes = self.changes.union(Changes::of_zone(k));
            }
        }
        let base = Base::of(zone, at.local);
        unit.want_plan(Some(baseline::plan(zone, at.local)));
        // A unit in safe mode takes no baseline and no hold, and the
        // baseline it shows is the firmware's default, set by nobody. The
        // mirror may still show it once the unit is back, so the keepers
        // start anew: they send the base and the zone's hold, and take
        // nothing before.
        if unit.in_safe_mode() {
            (*keeper, *hold_keeper) = (Keeper::NEW, hold::Keeper::NEW);
        } else {
            if let Some(turn) = keeper.turn(zone, unit, at, &time_zone) {
                if let Some((level, value)) = keeper.step(base.level, base.value, unit, turn) {
                    // A hand at the wall: the level's temperature, for good.
                    let before = *zone;
                    changed |= zone.set_level(level, value);
                    let age_s = if let Turn::Of { age_s, .. } = turn { age_s } else { 0 };
                    let at_utc_s = at.utc_s.map(|now| now.saturating_sub(age_s));
                    zone.note_levels(&before, Changed { by: By::Wall, at_utc_s });
                }
                changed |= baseline::take_levels(zone, unit, at);
                keeper.acknowledge(unit, at.now_ms);
            }
            let held = zone.hold;
            hold_keeper.step(&mut zone.hold, (port, unit), at.now_ms, at.utc_s);
            // One begun at the wall, which knows no clock change ahead.
            if zone.hold != held
                && let Some(hold) = zone.hold
                && let next_s = baseline::next_change(zone, at.local).map(|(in_s, _)| in_s)
                && let Some(seconds) = hold.goes_back_in(&zone.policy, next_s, at, &time_zone)
            {
                hold::Keeper::ask(&mut zone.hold, unit, Some((hold.value, seconds)), at.now_ms, at.utc_s);
            }
        }
        // A hold is stored with its zone, and is no change of the
        // configuration: nothing of it is the parent's to read.
        if zone.hold != hold_before {
            self.changes = self.changes.union(Changes::of_zone(k));
        }
        Some((Drive::Unit(Reading::of(unit, at.now_ms, &base)), changed))
    }

    /// The clock at `now_ms`, s since 2000-01-01 00:00 UTC, where it is set.
    fn utc_s(&self, now_ms: u64) -> Option<u32> {
        Some(self.clock.utc_time(now_ms)).filter(|&s| s != na::U32)
    }

    /// Call the coordinator at `board` from here `name`, none where empty
    /// ([`crate::names`]): kept here, and passed down to the board with the
    /// next [`Coordinator::advance`], and again whenever a child on the way
    /// restarts. 03 for a path through no port of this board and for a
    /// name where `ports` hold a room unit, 06 with no room for another
    /// name.
    pub fn set_board_name(&mut self, ports: &[Port], board: Path, name: Name) -> Result<(), Exception> {
        self.check_board_name(ports, board, name)?;
        // Checked: it has room, so nothing is given up for a name not kept.
        let names = &mut self.config.names;
        let changed = self.names_syncing.set(names, board, name).map_err(|_| Exception::ServerDeviceBusy)?;
        self.names_changed(changed, !board.is_here());
        Ok(())
    }

    /// Where its names `changed`: stored, and, where those `below` did, on
    /// their way down.
    const fn names_changed(&mut self, changed: bool, below: bool) {
        if changed {
            self.config_version = self.config_version.wrapping_add(1);
            self.record(Changes::OWN);
            if below {
                self.down_changed |= down_pending::BOARD;
            }
        }
    }

    /// The parent begins or ends a round of all the names
    /// (`board_names_sync`, [`Syncing`]): at its end those below that it
    /// did not write are forgotten, here and, by a round of this
    /// coordinator's own, below.
    fn sync_names(&mut self, sync: NamesSync) {
        match sync {
            NamesSync::Begin => self.names_syncing = Syncing::begin(&self.config.names),
            NamesSync::End => {
                let changed = self.names_syncing.end(&mut self.config.names);
                self.names_changed(changed, true);
            }
        }
    }

    /// Whether [`Coordinator::set_board_name`] would take it, and why not
    /// where it would not; nothing is changed.
    pub fn check_board_name(&self, ports: &[Port], board: Path, name: Name) -> Result<(), Exception> {
        // A coordinator's place, wherever one may come to be: not a room
        // unit's, whose name can only be taken away.
        let unit = match tree::at(ports, board) {
            Some(Node::Port(..)) => true,
            Some(Node::Below(_, device)) => !device.is_coordinator(),
            Some(Node::Itself | Node::Child(..)) | None => false,
        };
        if board.first().is_some_and(|hop| usize::from(hop) > self.board.ports.len()) || (unit && !name.is_empty()) {
            return Err(Exception::IllegalDataValue);
        }
        let (mut names, mut syncing) = (self.config.names, self.names_syncing);
        syncing.set(&mut names, board, name).map(|_| ()).map_err(|_| Exception::ServerDeviceBusy)
    }

    /// Pass `setting` down with the next [`Coordinator::advance`]; `false`
    /// where there is no room. A board's least open pipe length is kept here
    /// too ([`crate::lengths`]), where there is room for it.
    fn pass_board(&mut self, setting: BoardSetting) -> bool {
        let length = setting.length();
        let kept = length.and_then(|l| self.lengths_keeping.give(&mut self.config.lengths, setting.board, l).ok());
        let taken = match kept {
            Some(changed) => {
                if changed {
                    self.changes = self.changes.union(Changes::OWN);
                }
                true
            }
            None => self.boards.push(setting),
        };
        if taken {
            self.down_changed |= down_pending::BOARD;
        }
        taken
    }

    /// Give the settings of boards below, those that keep a board's length
    /// among them, to the child each path leads through, but for those it has
    /// no room for yet. A path that leads through none any more is no
    /// board's.
    fn pass_boards(&mut self, ports: &mut [Port], now_ms: u64) {
        self.keep_lengths(ports, now_ms);
        self.boards.retain(|setting| {
            let port = setting.board.first().and_then(|hop| ports.get_mut(usize::from(hop).checked_sub(1)?));
            match port {
                Some(Port::Coordinator(child)) => !child.set_board(setting.one_hop_on()),
                // A room unit's own, for this coordinator to write.
                Some(Port::RoomUnit(unit)) if setting.board.rest().is_here() => {
                    unit.set_own(setting.one_hop_on());
                    false
                }
                _ => false,
            }
        });
    }

    /// Keep the least open pipe lengths of the coordinators below on them,
    /// at `now_ms`, as far as they answer ([`crate::lengths`]): those that
    /// show another are written theirs, and one only its board knows is
    /// taken.
    fn keep_lengths(&mut self, ports: &[Port], now_ms: u64) {
        for board in tree::held(ports, now_ms).filter(|held| held.coordinator && !held.stale) {
            let Some(node) = tree::at(ports, board.path) else { continue };
            let shown = node.shown();
            // A build that takes no command, or safe mode's defaults.
            if !shown.is_known() || node.is_safe() {
                continue;
            }
            match self.lengths_keeping.step(&mut self.config.lengths, board.path, shown.length(), now_ms) {
                lengths::Step::Nothing => {}
                // Nothing of it is the parent's to read here.
                lengths::Step::Taken => self.changes = self.changes.union(Changes::OWN),
                lengths::Step::Write(length) => {
                    if self.boards.push(BoardSetting::of_length(board.path, length)) {
                        self.lengths_keeping.written(&self.config.lengths, board.path, now_ms);
                    }
                }
            }
        }
    }

    /// Set `settings`, zone `k`'s among them, and its `name`, where given:
    /// all or nothing. A level's new temperature is noted as changed from
    /// `by`.
    fn configure(
        &mut self,
        k: usize,
        name: Option<Name>,
        settings: impl IntoIterator<Item = Result<(&'static Reg, u32), Exception>>,
        by: By,
    ) -> Result<(), Exception> {
        let checked = self.checked(k, settings)?;
        let (mut changes, ..) = self.keep(checked, by);
        if let Some(name) = name
            && let Some(zone) = self.config.zones.get_mut(k)
            && zone.name != name
        {
            zone.name = name;
            changes = changes.union(Changes::of_zone(k));
        }
        if !changes.is_empty() {
            self.config_version = self.config_version.wrapping_add(1);
            self.record(changes);
        }
        Ok(())
    }

    /// Keep what was `checked`, a level's new temperature noted as changed
    /// from `by`: what changed, and the zone and channel now chosen.
    fn keep(&mut self, checked: Checked, by: By) -> (Changes, usize, usize) {
        let noted = Changed { by, at_utc_s: self.utc_s(self.now_ms()) };
        let (changes, k, ch) = checked.keep(&mut self.config, noted);
        if changes.zone(k) {
            self.levels_noted[k] = self.levels_noted[k].wrapping_add(1);
        }
        (changes, k, ch)
    }

    /// `settings`, zone `k`'s among them, checked as a whole against the
    /// configuration held.
    fn checked(
        &self,
        k: usize,
        settings: impl IntoIterator<Item = Result<(&'static Reg, u32), Exception>>,
    ) -> Result<Checked, Exception> {
        let mut staged = Staged::of(&self.config, k, self.channel);
        for setting in settings {
            let (reg, bits) = setting?;
            if !reg.accepts(bits) || !staged.take(&self.config, self.board, reg, bits)? {
                return Err(Exception::IllegalDataValue);
            }
        }
        let checked = staged.check(&self.config, self.board)?;
        if k < ZONES { Ok(checked) } else { Err(Exception::IllegalDataValue) }
    }

    /// Whether [`Coordinator::set_house`], or [`Coordinator::set_zone`] for
    /// zone `k`, would take `settings`; nothing is changed.
    pub fn check_settings(
        &self,
        k: usize,
        settings: impl IntoIterator<Item = Result<(&'static Reg, u32), Exception>>,
    ) -> Result<(), Exception> {
        self.checked(k, settings).map(|_| ())
    }

    /// Change zone `k`'s settings by `change`, a level's new temperature
    /// noted as changed from `by`; whether there is such a zone.
    fn change_zone(&mut self, k: usize, by: By, change: impl FnOnce(&mut Zone)) -> bool {
        let changed = Changed { by, at_utc_s: self.utc_s(self.now_ms()) };
        let Some(zone) = self.config.zones.get_mut(k) else { return false };
        let before = *zone;
        change(zone);
        zone.note_levels(&before, changed);
        if *zone != before {
            self.levels_noted[k] = self.levels_noted[k].wrapping_add(1);
            self.config_version = self.config_version.wrapping_add(1);
            self.record(Changes::of_zone(k));
        }
        true
    }

    /// Where its rollout stands, as its rollout page shows it.
    pub const fn rollout(&self) -> &rollout::View {
        &self.rollout
    }

    /// Its own error conditions (§13.7).
    pub const fn errors(&self) -> &Errors {
        &self.errors
    }

    /// Its last crash, as the platform found it at start-up.
    pub const fn crash(&self) -> Option<&Crash> {
        self.crash.as_ref()
    }

    /// Seconds since its start, as of the last [`Coordinator::advance`]:
    /// what its errors' ages count from.
    pub const fn uptime_s(&self) -> u32 {
        self.uptime_s
    }

    /// The board it runs on, and the release.
    pub const fn board(&self) -> &'static Board {
        self.board
    }

    /// The coordinator's clock (§8.1).
    pub const fn clock(&self) -> &Clock {
        &self.clock
    }

    /// [`Self::clock`], for the platform to keep from its RTC.
    pub const fn clock_mut(&mut self) -> &mut Clock {
        &mut self.clock
    }

    /// The configuration in effect.
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// At start-up, before anything is served: fill in the configuration
    /// the NVM holds, in place. A coordinator is large (the configuration
    /// with every zone's week), and a microcontroller's stack is small, so
    /// the platform builds it with the defaults straight into its `static`
    /// and reads the stored configuration into it, rather than passing one
    /// by value through [`Coordinator::new`].
    pub fn restore(&mut self, fill: impl FnOnce(&mut Config)) {
        fill(&mut self.config);
        self.uplink = Uplink::new(&self.config.ports, 0);
        // The power may have gone between the shared weeks' save and the
        // zones': those that follow one have its shape.
        for k in 0..ZONES {
            self.take_shape(k);
        }
    }

    /// What changed in the configuration since the last call: the house or
    /// the zones to store, and to keep on their units. The platform takes it
    /// after each request it served and after each [`Coordinator::advance`],
    /// which changes it too: a setpoint turned at the wall, or taken from a
    /// child.
    pub const fn take_changes(&mut self) -> Changes {
        core::mem::replace(&mut self.changes, Changes::NONE)
    }

    /// Take `network` as the root's network settings, where they differ.
    fn set_network(&mut self, network: &Network) {
        if *network != self.config.network {
            if network.wifi() != self.config.network.wifi() {
                // Set over the bus: that counts, whatever the page tries.
                self.wifi_trial.cancel();
            }
            if network.mqtt() != self.config.network.mqtt() {
                // What was told of the last broker is not true of this one;
                // the firmware sees the change within a second.
                let mqtt = match (network.mqtt(), self.network.address) {
                    (None, _) => MqttState::Off,
                    (Some(_), None) => self.network.mqtt,
                    (Some(_), Some(_)) => MqttState::Connecting,
                };
                self.network = network::Status { mqtt_failed: None, ..self.network }.with_mqtt(mqtt);
            }
            self.config.network = *network;
            self.config_version = self.config_version.wrapping_add(1);
            self.record(Changes::NETWORK);
        }
    }

    /// Take `layout` as the rooms' layout on the admin page, where it
    /// differs: the root's, stored and sent to every page, never down.
    pub fn set_layout(&mut self, layout: &Layout) {
        if *layout != self.config.layout {
            self.config.layout = *layout;
            self.config_version = self.config_version.wrapping_add(1);
            self.record(Changes::LAYOUT);
        }
    }

    /// Record `changes` of the configuration: to store, and on their way
    /// down until the pollers have seen them.
    const fn record(&mut self, changes: Changes) {
        self.changes = self.changes.union(changes);
        self.down_changed |= changes.down();
    }

    /// What the coordinator still has on its way down (`down_pending`,
    /// §5.7) at `now_ms`, with `ports`: what changed here since the pollers
    /// last saw it, commands not yet passed on, what each child still has
    /// (its own included), and what each room unit, reachable, does not
    /// hold yet: its glass's appearance (the house), its policy and its
    /// levels and week (the zone), a setpoint command.
    pub fn down_pending(&self, ports: &[Port], now_ms: u64) -> u16 {
        // Not one that waits for a unit in safe mode, perhaps an hour.
        let waits = |k: usize| {
            let unit = tree::at(ports, self.config.zones[k].unit)
                .and_then(|unit| unit.word(heatbus_registers::room_unit::ERROR_FLAGS.addr));
            unit.is_some_and(|flags| flags & error_flags::SAFE_MODE != 0)
        };
        let commands = self.zone_commands.iter().enumerate().any(|(k, command)| command.is_some() && !waits(k));
        let commands = if commands { down_pending::SETPOINT } else { 0 };
        let boards = if self.boards.is_empty() { 0 } else { down_pending::BOARD };
        ports.iter().fold(self.down_changed | commands | boards, |bits, port| {
            bits | match port {
                Port::Coordinator(child) => child.down_pending(),
                Port::RoomUnit(unit) if unit.mirror().is_some() && !unit.is_stale() => {
                    let pending = unit.pending(now_ms);
                    let bit =
                        |groups: &[Group], bit: u16| if groups.iter().any(|g| pending.contains(*g)) { bit } else { 0 };
                    bit(&[Group::Appearance], down_pending::HOUSE)
                        | bit(&[Group::Policy, Group::Week], down_pending::ZONES)
                        | bit(&[Group::Setpoint], down_pending::SETPOINT)
                        | if unit.own_pending() { down_pending::BOARD } else { 0 }
                }
                _ => 0,
            }
        })
    }

    /// At `now_ms` since boot, once a second, and at once when a request or
    /// a command changed something ([`Coordinator::has_news`]) or a port's
    /// replies did ([`Port::take_news`]), so that changes do not wait for
    /// the second (owner, 17.12.2026); then wake the ports whose
    /// [`Port::due_ms`] has come. With the ports' pollers (port `p` at index
    /// `p − 1`): what changed is passed on, the error registers show their devices'
    /// state, and the zones are regulated on their room units' readings
    /// ([`crate::regulate`]).
    pub fn advance(&mut self, now_ms: u64, ports: &mut [Port]) {
        let uptime_s = u32::try_from(now_ms / 1_000).unwrap_or(u32::MAX);
        self.uptime_s = uptime_s;
        let local = self.clock.local(now_ms, &self.config.house.time_zone());
        let at = At { now_ms, utc_s: self.utc_s(now_ms), local };
        if let Some(utc_s) = at.utc_s {
            self.step_away(ports, utc_s);
        }
        self.give_again(ports);
        self.pass_holds(ports, at.utc_s);
        let mut drives = [None; ZONES];
        let mut zones = 0;
        self.pass_boards(ports, now_ms);
        for (i, port) in ports.iter_mut().enumerate() {
            if let Port::Coordinator(child) = port {
                // Hop by hop: each coordinator keeps its house, its clock,
                // and the zones below each child, on its children.
                child.want_house(Some(&self.config.house));
                child.want_clock(&self.clock, now_ms);
                // Commands for zones whose unit lies below it.
                for (k, zone) in self.config.zones.iter().enumerate() {
                    if zone.unit.first() == u8::try_from(i + 1).ok()
                        && !zone.unit.rest().is_here()
                        && let Some(command) = self.zone_commands[k].take()
                    {
                        child.command(k, command);
                    }
                }
                if let Ok(hop) = u8::try_from(i + 1) {
                    child.want_names(&self.config.names.below.through(hop));
                    zones |= subtree::keep(&mut self.config.zones, child, hop, now_ms, at.utc_s);
                }
            }
            let Some(k) = self.config.zone_on(i + 1) else {
                // A unit no zone regulates on has no week.
                if let Some(unit) = port.room_unit_mut() {
                    unit.want_plan(Some(Plan::FLAT));
                    // Nor is a change made there any zone's: not later
                    // either, once the unit is given one.
                    if let Some(change) = unit.wall_change(now_ms) {
                        unit.command(crate::poll::commands::Command::Seen(change.number)).ok();
                    }
                }
                continue;
            };
            if let Some(unit) = port.room_unit_mut()
                && let Some((drive, changed)) = self.keep_unit(k, unit, at)
            {
                zones |= u64::from(changed) << k;
                drives[k] = Some(drive);
            }
        }
        for (k, (zone, drive)) in self.config.zones.iter_mut().zip(&mut drives).enumerate() {
            *drive = drive.or_else(|| unread(zone, local));
            // A zone whose unit is on no port of this board has no hold
            // here: one left from before its unit was moved away is dropped.
            // Nor is what its unit was set to then kept: one given to it
            // later is seen for the first time.
            if zone.unit.len() != 1 {
                self.keepers[k] = Keeper::NEW;
                if zone.hold.take().is_some() {
                    self.changes = self.changes.union(Changes::of_zone(k));
                }
            }
            // Stored again where a mark may stand in flash, and no change of
            // the configuration, as the hold is none.
            let owed = zone.owed;
            if subtree::settle(zone, k, ports) {
                self.given[k].took(owed.without(zone.owed), None, uptime_s);
                self.changes = self.changes.union(Changes::of_zone(k));
            }
        }
        if zones != 0 {
            for (k, noted) in self.levels_noted.iter_mut().enumerate() {
                *noted = noted.wrapping_add(u16::from(zones & 1 << k != 0));
            }
            self.config_version = self.config_version.wrapping_add(1);
            self.changes = self.changes.union(Changes { regions: 0, zones });
        }
        // A port's first cycle is done once its device was read in full, or
        // found unreachable or of another kind, which it never reads in
        // full; a port with no room unit has none to wait for.
        let cycle_done = ports
            .iter()
            .all(|p| p.room_unit().is_none_or(|u| u.mirror().is_some() || p.is_unreachable() || p.is_incompatible()));
        let utc_s = self.utc_s(now_ms);
        self.regulator.step(uptime_s, utc_s, cycle_done, &drives);
        self.drive(uptime_s, now_ms, ports);
        for (seen, port) in self.below.iter_mut().zip(ports.iter()) {
            let now = match port {
                Port::Coordinator(child) => child.zone_state_version(),
                _ => None,
            };
            if core::mem::replace(seen, now) != now {
                self.below_version = self.below_version.wrapping_add(1);
            }
        }
        for k in 0..ZONES {
            let unit = self.config.zones[k].unit;
            let held = (!unit.is_here()).then(|| tree::at(ports, unit)).flatten();
            let version = held.and_then(|unit| unit.word(heatbus_registers::room_unit::SETPOINT_VERSION.addr));
            let before = core::mem::replace(&mut self.setpoint_versions[k], version);
            if zones & 1 << k != 0 || before.is_some_and(|before| version.is_some_and(|v| v != before)) {
                self.zone_changes = self.zone_changes.wrapping_add(1);
                self.recent_zones.rotate_right(1);
                self.recent_zones[0] = u8::try_from(k).expect("48 zones");
            }
        }
        // Every poller has now seen what changed, and sends it at once.
        self.down_changed = 0;
        for port in ports.iter_mut() {
            port.hurry(now_ms);
        }
        self.errors.advance(uptime_s);
        self.errors.set(Condition::PortLink, ports.iter().any(Port::is_unreachable));
        self.errors.set(Condition::PortIncompatible, ports.iter().any(Port::is_incompatible));
    }

    /// Where the rollout of the release it carries stands on `port`
    /// ([`rollout::Rollout::view`]; [`rollout::View::NONE`] where the port
    /// has no device the release is for). The rollout page (§5.7 0x0800)
    /// shows the least finished port: each port's task tells its own, so
    /// a page of the last one told would read `done` while another port
    /// still sends. A port past [`MAX_PORT`] is ignored.
    pub fn set_rollout(&mut self, port: usize, view: rollout::View) {
        let before = (self.rollouts().words(), self.rollout.version);
        let Some(slot) = port.checked_sub(1).and_then(|i| self.rollouts.get_mut(i)) else { return };
        *slot = view;
        // The states' values rise from none and done to halted: the
        // highest is the furthest from done. The first port of it wins.
        self.rollout = self
            .rollouts
            .iter()
            .fold(rollout::View::NONE, |shown, view| if view.state.raw() > shown.state.raw() { *view } else { shown });
        // What its own block shows of it changed: the parent reads it again.
        if before != (self.rollouts().words(), self.rollout.version) {
            self.rollouts_version = self.rollouts_version.wrapping_add(1);
        }
    }

    /// `hot_own_version`: moves whenever what its own block shows of its
    /// channels, of its ports' rollouts or of its `ports`' restarts does.
    fn own_version(&self, ports: &[Port]) -> u16 {
        [self.outputs.version(), self.rollouts_version, tree::restarts_seen(ports)]
            .into_iter()
            .fold(0, u16::wrapping_add)
    }

    /// What the rollout does on every port at once, as its own block shows
    /// it for the coordinator above ([`rollout::Summary`]).
    pub fn rollouts(&self) -> rollout::Summary {
        rollout::Summary::of(&self.rollouts)
    }

    /// Register `addr` of what its channels and its ports' rollouts do at
    /// once, in its own block.
    fn summary_word(&self, addr: u16) -> Option<u16> {
        self.channels_word(addr).or_else(|| self.rollouts_word(addr))
    }

    /// Register `addr` of what every port's rollout does, in its own block:
    /// the summary, and the rollout page's version again.
    fn rollouts_word(&self, addr: u16) -> Option<u16> {
        if addr == co::ROLLOUTS_VERSION.addr {
            return Some(self.rollout.version);
        }
        self.rollouts().word(addr)
    }

    /// Hold the rollout or let it run, as a write of `rollout_pause` does:
    /// the admin page's (§4.9).
    pub const fn pause_rollout(&mut self, pause: bool) {
        self.rollout_paused = pause;
    }

    /// Lift a halted rollout, as a write that changes `rollout_retry`
    /// does: the admin page's. Never to 0, which is a counter just started.
    pub const fn retry_rollout(&mut self) {
        self.rollout_retry = match self.rollout_retry.wrapping_add(1) {
            0 => 1,
            next => next,
        };
    }

    /// Whether the parent paused the rollout (`rollout_pause`, §12.7), or
    /// holds it for a halt above.
    pub const fn rollout_paused(&self) -> bool {
        self.rollout_paused
    }

    /// A register of the rollout page; 0 for a reserved one.
    fn rollout_word(&self, addr: u16) -> u16 {
        let r = &self.rollout;
        match addr {
            a if a == co::ROLLOUT_STATE.addr => r.state.raw(),
            a if a == co::ROLLOUT_VERSION.addr => r.version,
            a if a == co::ROLLOUT_OUTCOME.addr => r.outcome.raw(),
            a if a == co::ROLLOUT_DEVICE.addr => r.device.to_words()[0],
            a if a == co::ROLLOUT_DEVICE.addr + 1 => r.device.to_words()[1],
            a if a == co::ROLLOUT_PROGRESS.addr => r.progress_pct.unwrap_or(na::U16),
            a if a == co::ROLLOUT_PAUSE.addr => u16::from(self.rollout_paused),
            a if a == co::ROLLOUT_RETRY.addr => self.rollout_retry,
            a if a == co::ROLLOUT_GO.addr => self.rollout_go,
            a if a == co::ROLLOUT_ERROR.addr => r.error.raw(),
            _ => 0,
        }
    }

    /// `rollout_retry`: a change asks the rollout to forget its failures.
    pub const fn rollout_retry(&self) -> u16 {
        self.rollout_retry
    }

    /// Take `retry`, the counter a child coordinator shows, where this one
    /// has none: it restarted, and the child kept what it was given before.
    /// So the next retry, here or above, counts on from it and differs from
    /// what every device below holds. Whether it did.
    pub const fn take_retry(&mut self, retry: u16) -> bool {
        let takes = self.rollout_retry == 0 && retry != 0;
        if takes {
            self.rollout_retry = retry;
        }
        takes
    }

    /// `rollout_go`: the version the parent lets devices boot, 0 for none
    /// (§12.7, [`rollout::go`]).
    pub const fn rollout_go(&self) -> u16 {
        self.rollout_go
    }

    /// `error_flags` (§13.7): the conditions raised now.
    pub const fn error_flags(&self) -> u16 {
        self.errors.flags()
    }

    /// The coordinator's last crash, as the platform found it at start-up
    /// ([`Crash::at_start`]): what the `crash_` registers show.
    pub const fn set_crash(&mut self, crash: Option<Crash>) {
        self.crash = crash;
    }

    /// Raise or clear a condition of the coordinator's own, such as
    /// [`Condition::NvmFault`] while a save fails.
    pub const fn set_condition(&mut self, condition: Condition, active: bool) {
        self.errors.set(condition, active);
    }

    /// A malformed frame arrived from the parent.
    pub const fn bus_error(&mut self) {
        self.errors.bus_error();
    }

    /// The path the window shows.
    pub const fn selector(&self) -> Path {
        self.selector
    }

    /// A command written to `cmd`. Take it after the reply has been sent.
    pub const fn take_command(&mut self) -> Option<Command> {
        self.command.take()
    }

    /// Whether a restart was asked for, by `cmd` or by a board's command
    /// ([`Coordinator::board_command`]), and is now taken: for where no
    /// reply to the parent comes first, as from the admin page. Any other
    /// command stays for [`Coordinator::take_command`].
    pub fn take_restart(&mut self) -> bool {
        self.command.take_if(|command| *command == Command::Reboot).is_some()
    }

    /// The ports the parent asked to read out of turn since the last call,
    /// as indices into the ports given to [`Self::bank`].
    pub fn take_refresh(&mut self) -> impl Iterator<Item = usize> + use<> {
        let ports = core::mem::take(&mut self.refresh);
        (0..MAX_PORTS).filter(move |i| ports & (1 << i) != 0)
    }

    /// The block as the parent reads it at `now_ms`, the platform's clock,
    /// with the pollers of the ports: port `p` at index `p − 1`, at most
    /// [`MAX_PORT`].
    pub fn bank<'a>(&'a mut self, ports: &'a [Port], now_ms: u64) -> Bank<'a> {
        let ports = &ports[..ports.len().min(MAX_PORTS)];
        let mut moved = false;
        for (listed, port) in self.listed.iter_mut().zip(ports) {
            let now = Listing::of(port);
            moved |= *listed != now;
            *listed = now;
        }
        if moved {
            self.inventory_version = self.inventory_version.wrapping_add(1);
        }
        Bank { coordinator: self, ports, now_ms }
    }
}

/// The coordinator's block for one request ([`Coordinator::bank`]).
pub struct Bank<'a> {
    coordinator: &'a mut Coordinator,
    ports: &'a [Port],
    now_ms: u64,
}

impl Bank<'_> {
    /// The device the selector names, if this coordinator holds it.
    fn selected(&self) -> Option<Node<'_>> {
        self.at(self.coordinator.selector)
    }

    /// The device at `path`, if this coordinator holds it.
    fn at(&self, path: Path) -> Option<Node<'_>> {
        tree::at(self.ports, path)
    }

    /// The devices the inventory lists, in path order.
    fn held(&self) -> impl Iterator<Item = Held> + '_ {
        tree::held(self.ports, self.now_ms)
    }

    /// Register `n` of the inventory's entries.
    fn entry_word(&self, n: u16) -> u16 {
        let Some(entry) = self.held().nth(usize::from(n / ENTRY_LEN)) else { return 0 };
        let [path_hi, path_lo] = entry.path.to_words();
        match n % ENTRY_LEN {
            0 => path_hi,
            1 => path_lo,
            2 => entry.status(),
            _ => entry.age_ms.map_or(na::U16, age_s),
        }
    }

    /// The zone state's register at `addr` (§10.3): a zone this
    /// coordinator regulates shows its own state, any other the state of
    /// the first child below which it is regulated. The version moves with
    /// either. Past the zones, what the parent gave ([`valves`]).
    fn zone_state_word(&self, addr: u16) -> u16 {
        if let Some(word) = self.coordinator.above.word(addr, self.now_ms) {
            return word;
        }
        if addr == co::ZONE_STATE_VERSION.addr {
            return self.coordinator.regulator.version().wrapping_add(self.coordinator.below_version);
        }
        let Some(n) = addr.checked_sub(regulate::ENTRIES) else { return 0 };
        let k = usize::from(n / regulate::ENTRY_LEN);
        self.coordinator.zone_entry(self.ports, k).map_or(0, |entry| entry[usize::from(n % regulate::ENTRY_LEN)])
    }

    fn word(&self, addr: u16) -> Result<u16, Exception> {
        if co::RANGE_WINDOW.contains(addr) {
            // What this coordinator holds no copy of reads as unavailable.
            let unheld = Exception::GatewayPathUnavailable;
            let n = (addr - co::RANGE_WINDOW.first).checked_add(self.coordinator.window_base).ok_or(unheld)?;
            return match self.selected() {
                // Outside the window, so this does not recurse again.
                Some(Node::Itself) if co::BLOCK.contains(n) && !co::RANGE_WINDOW.contains(n) => self.word(n),
                Some(Node::Port(_, poller)) => poller.word(n).ok_or(unheld),
                Some(Node::Child(_, poller)) => {
                    poller.own().and_then(|own| own.get(usize::from(n))).copied().ok_or(unheld)
                }
                Some(Node::Below(_, device)) => device.word(n).ok_or(unheld),
                Some(Node::Itself) | None => Err(unheld),
            };
        }
        if addr >= ENTRIES && co::RANGE_INVENTORY.contains(addr) {
            return Ok(self.entry_word(addr - ENTRIES));
        }
        if co::RANGE_ZONE_STATE.contains(addr) {
            return Ok(self.zone_state_word(addr));
        }
        if let Some(n) = name_offset(addr) {
            let zone = self.coordinator.config.zones.get(self.coordinator.zone);
            return Ok(zone.ok_or(Exception::ServerDeviceFailure)?.name.word(n));
        }
        if let Some(n) = week_offset(addr) {
            let zone =
                self.coordinator.config.zones.get(self.coordinator.zone).ok_or(Exception::ServerDeviceFailure)?;
            return Ok(week_words(zone)[n]);
        }
        if let Some(word) = self.board_name_word(addr).or_else(|| self.root_word(addr)) {
            return Ok(word);
        }
        if !co::BLOCK.contains(addr) {
            return Err(Exception::IllegalDataAddress);
        }
        let c = &self.coordinator;
        let word = settings::word(&c.config, c.zone, c.channel, addr).or_else(|| c.summary_word(addr));
        let word = word.or_else(|| tree::ports_word(self.ports, addr));
        if let Some(word) = word.or_else(|| Shown::has(addr).then(|| c.board_shown().word(addr))?) {
            return Ok(word);
        }
        let zone = c.config.zones.get(c.zone).ok_or(Exception::ServerDeviceFailure)?;
        if let Some(original) = HOT.iter().find(|r| r.addr == addr).and_then(|r| r.alias_of) {
            return self.word(original.addr);
        }
        let [uptime_hi, uptime_lo] = split(c.uptime_s);
        let [utc_hi, utc_lo] = split(c.clock.utc_time(self.now_ms));
        let [selector_hi, selector_lo] = c.selector.to_words();
        let selected = self.selected();
        Ok(match addr {
            a if a == co::PROTOCOL_VERSION.addr => PROTOCOL_VERSION,
            a if a == co::ZONE_CHANGES.addr => c.zone_changes,
            a if a == co::RECENT_ZONES.addr => u16::from_be_bytes([c.recent_zones[3], c.recent_zones[2]]),
            a if a == co::RECENT_ZONES.addr + 1 => u16::from_be_bytes([c.recent_zones[1], c.recent_zones[0]]),
            a if a == co::DEVICE_TYPE.addr => DeviceType::Coordinator.raw(),
            a if a == co::FW_VERSION.addr => c.board.fw_version,
            a if a == co::PORT_COUNT.addr => u16::try_from(c.board.ports.len()).unwrap_or(u16::MAX),
            a if a == co::UPTIME.addr => uptime_hi,
            a if a == co::UPTIME.addr + 1 => uptime_lo,
            a if a == co::UTC_TIME.addr => utc_hi,
            a if a == co::UTC_TIME.addr + 1 => utc_lo,
            a if a == co::CLOCK_STATUS.addr => c.clock.status().raw(),
            a if a == co::CONFIG_VERSION.addr => c.config_version,
            a if a == co::DOWN_PENDING.addr => c.down_pending(self.ports, self.now_ms),
            a if a == co::UPLINK_PORT.addr => u16::try_from(c.uplink_port(self.now_ms)).unwrap_or(u16::MAX),
            a if a == co::WINDOW_BASE.addr => c.window_base,
            a if a == co::HOUSE_SET.addr => request::low(c.config.house.set.bits()),
            a if a == co::ZONE.addr => u16::try_from(c.zone).unwrap_or(na::U16),
            a if a == co::ZONE_SET.addr => request::low(zone.set.bits()),
            a if a == co::CHANNEL.addr => u16::try_from(c.channel).unwrap_or(na::U16),
            a if a == co::CHANNEL_COUNT.addr => u16::try_from(c.board.channels).unwrap_or(u16::MAX),
            a if a == co::CHANNEL_VALVE.addr => c.outputs.valve(c.channel).raw(),
            a if a == co::CHANNEL_FEED.addr => c.outputs.feed(c.channel).raw(),
            a if co::RANGE_ROLLOUT.contains(a) => c.rollout_word(a),
            a if a == co::HOT_OWN_VERSION.addr => c.own_version(self.ports),
            a if a == co::SCHEDULE_VERSION.addr => c.schedule_version(c.zone),
            a if LEVELS_SHOWN.contains(&a) => levels::others_words(&zone.others)[usize::from(a - LEVELS_SHOWN.start())],
            a if a == co::SELECTOR.addr => selector_hi,
            a if a == co::SELECTOR.addr + 1 => selector_lo,
            a if a == co::SELECTOR_STATUS.addr => {
                if selected.is_some() { SelectorStatus::Ready } else { SelectorStatus::UnknownPath }.raw()
            }
            a if a == co::DATA_AGE.addr => match selected {
                Some(Node::Itself) => 0,
                Some(Node::Port(_, poller)) => poller.age_ms(self.now_ms).map_or(na::U16, age_s),
                Some(Node::Child(_, poller)) => poller.age_ms(self.now_ms).map_or(na::U16, age_s),
                Some(Node::Below(_, device)) => device.age_ms(self.now_ms).map_or(na::U16, age_s),
                None => na::U16,
            },
            a if a == co::PENDING_FLAGS.addr => match selected {
                Some(Node::Port(_, poller)) => poller.pending(self.now_ms).bits(),
                Some(Node::Itself | Node::Child(..) | Node::Below(..)) | None => 0,
            },
            a if (co::ERROR_FLAGS.addr..=co::LAST_ERROR_AGE.addr).contains(&a) => {
                c.errors.words()[usize::from(a - co::ERROR_FLAGS.addr)]
            }
            a if a == co::INVENTORY_COUNT.addr => u16::try_from(self.held().count()).unwrap_or(u16::MAX),
            a if a == co::INVENTORY_VERSION.addr => c.inventory_version,
            // Its last crash; `cmd` and the gaps.
            a => Crash::register(c.crash.as_ref(), &crash::Layout::COORDINATOR, a).unwrap_or(0),
        })
    }
}

/// An age in whole seconds, saturating below `data_age`'s "not available".
fn age_s(ms: u64) -> u16 {
    u16::try_from(ms / 1000).unwrap_or(u16::MAX).min(na::U16 - 1)
}

/// A 32-bit value as two registers, high word first.
const fn split(value: u32) -> [u16; 2] {
    let [a, b, c, d] = value.to_be_bytes();
    [u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])]
}

impl RegisterBank for Bank<'_> {
    fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
        for (i, w) in (0..).zip(out) {
            *w = self.word(start.checked_add(i).ok_or(Exception::IllegalDataAddress)?)?;
        }
        Ok(())
    }

    fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
        let whole = self.write_text_or_week(start, values).or_else(|| self.write_above(start, values));
        let whole = whole.or_else(|| self.write_board_name(start, values));
        if let Some(written) = whole.or_else(|| self.write_board(start, values)) {
            return written;
        }
        let c = &*self.coordinator;
        let (mut selector, mut command, mut refresh, mut utc) = (None, None, 0, None);
        let mut pause = None;
        let mut retry = None;
        let mut go = None;
        // Those of `Network::WORDS`, as written.
        let mut network = [None; Network::WORDS.len()];
        let (mut https_renew, mut admin_logout) = (false, false);
        let mut window_base = None;
        // `command_zone` to `command_length`, as written.
        let mut zone_command = [None; 4];
        let mut staged = Staged::of(&c.config, c.zone, c.channel);
        for register in request::written(&co::BLOCK, start, values) {
            let (reg, bits) = register?;
            let word = request::low(bits);
            if staged.take(&c.config, c.board, reg, bits)? {
                continue;
            }
            match reg.addr {
                a if a == co::WINDOW_BASE.addr => window_base = Some(word),
                // Inside its range, which is ZONES long.
                a if (co::COMMAND_ZONE.addr..=co::COMMAND_LENGTH.addr).contains(&a) => {
                    zone_command[usize::from(a - co::COMMAND_ZONE.addr)] = Some(bits);
                }
                a if a == co::SELECTOR.addr => {
                    selector = Some(Path::from_raw(bits).map_err(|_| Exception::IllegalDataValue)?);
                }
                a if a == co::REFRESH_NOW.addr => {
                    let path = Path::from_raw(bits).map_err(|_| Exception::IllegalDataValue)?;
                    match self.at(path).map(Node::port) {
                        Some(Some(i)) => refresh |= 1 << i,
                        Some(None) => {}
                        None => return Err(Exception::GatewayPathUnavailable),
                    }
                }
                a if a == co::CMD.addr => {
                    command = Some(request::command(request::low(bits), self.coordinator.board.commands)?);
                }
                a if a == co::UTC_TIME.addr => {
                    utc = Some(bits).filter(|&b| b != na::U32).ok_or(Exception::IllegalDataValue).map(Some)?;
                }
                // Within its range, 0–1.
                a if a == co::ROLLOUT_PAUSE.addr => pause = Some(word != 0),
                a if a == co::ROLLOUT_RETRY.addr => retry = Some(word),
                a if a == co::ROLLOUT_GO.addr => go = Some(word),
                a if let Some(i) = Network::WORDS.iter().position(|reg| reg.addr == a) => network[i] = Some(bits),
                // Within their ranges: 1.
                a if a == co::HTTPS_RENEW.addr => https_renew = true,
                a if a == co::ADMIN_LOGOUT.addr => admin_logout = true,
                // A writable register in the spec that this model does not know.
                _ => return Err(Exception::ServerDeviceFailure),
            }
        }
        let checked = staged.check(&c.config, c.board)?;
        let zone_command = self.zone_command(zone_command)?;

        let c = &mut *self.coordinator;
        let (changes, k, ch) = c.keep(checked, By::Bus);
        if !changes.is_empty() {
            c.config_version = c.config_version.wrapping_add(1);
            c.record(changes);
        }
        c.channel = ch;
        c.zone = k;
        c.selector = selector.unwrap_or(c.selector);
        c.window_base = window_base.unwrap_or(c.window_base);
        c.command = command.or(c.command);
        if let Some(utc) = utc {
            c.clock.set(self.now_ms, utc);
        }
        c.refresh |= refresh;
        c.rollout_paused = pause.unwrap_or(c.rollout_paused);
        c.rollout_retry = retry.unwrap_or(c.rollout_retry);
        c.rollout_go = go.unwrap_or(c.rollout_go);
        for (reg, bits) in Network::WORDS.iter().zip(network).filter_map(|(reg, bits)| Some((reg, bits?))) {
            c.set_network(&c.config.network.with_word(reg, bits));
        }
        c.drop_keys(https_renew, admin_logout);
        if let Some((z, command)) = zone_command {
            c.pass_on(z, command);
            if !matches!(command, ZoneCommand::Set(_)) {
                c.leave_away(z);
            }
        }
        Ok(())
    }
}

/// What `zone` is regulated on here where no port reads its room unit.
fn unread(zone: &Zone, local: Option<LocalTime>) -> Option<Drive> {
    // Its unit is to be on a port of this board that reads none (its mode is
    // another, or its number past the board's): it has lost its unit, and
    // must not stay shut, so it goes down the failsafe ladder too (§10.4).
    if zone.unit.len() == 1 {
        return Some(Drive::Unit(Reading::lost(&Base::of(zone, local))));
    }
    // Meant to have no unit: its duty cycle, on the board with its actuators
    // alone.
    let here = zone.actuators.board.is_here() && !zone.actuators.is_none();
    zone.duty_cycle().filter(|_| here).map(Drive::DutyCycle)
}

/// Whether zone `k`'s room unit is where a setpoint command can reach it:
/// on a port of this coordinator's that polls it, or below a child
/// coordinator, which passes the command on.
fn reaches_unit(config: &Config, ports: &[Port], k: usize) -> bool {
    let unit = config.zones.get(k).map_or(Path::HERE, |z| z.unit);
    let port = unit.first().and_then(|hop| ports.get(usize::from(hop).checked_sub(1)?));
    match port {
        Some(Port::RoomUnit(_)) => unit.rest().is_here(),
        Some(Port::Coordinator(_)) => !unit.rest().is_here(),
        _ => false,
    }
}

/// Whether `setting` can be passed down, as far as this coordinator knows
/// the board below it through its `ports`: 0A where no device answers
/// there, or it runs in safe mode and is asked for more than a room unit's
/// restart, 03 where a board of its kind does not take it.
fn passes(ports: &[Port], setting: BoardSetting) -> Result<(), Exception> {
    let node = tree::at(ports, setting.board).ok_or(Exception::GatewayPathUnavailable)?;
    let (coordinator, stale) = match node {
        Node::Child(_, child) => (true, child.is_stale()),
        Node::Below(i, device) => (device.is_coordinator(), device.is_stale() || ports[i].is_stale()),
        Node::Port(_, unit) => (false, unit.is_stale()),
        Node::Itself => return Err(Exception::GatewayPathUnavailable),
    };
    let word = |addr: u16| node.word(addr).unwrap_or(0);
    // A device in safe mode takes no setting, and a coordinator none to pass
    // on; either takes its `cmd`, which whoever holds its port writes there.
    if stale || (node.is_safe() && !setting.is_restart()) {
        return Err(Exception::GatewayPathUnavailable);
    }
    if !setting.fits(coordinator) {
        return Err(Exception::IllegalDataValue);
    }
    if !coordinator {
        return Ok(());
    }
    let channels = usize::from(word(co::CHANNELS_COUNT.addr));
    if setting.tests().flatten().is_some_and(|test| matches!(test.tested(), Tested::Channel(ch) if ch >= channels)) {
        return Err(Exception::IllegalDataValue);
    }
    let allowed = node.shown().allows(&setting, word(co::UPLINK_PORT.addr).into());
    allowed.then_some(()).ok_or(Exception::IllegalDataValue)
}

const _: () = assert!(
    co::ERROR_FLAGS.addr == heatbus_registers::room_unit::ERROR_FLAGS.addr,
    "every device tells its errors at the same place"
);

const _: () = assert!(
    co::COMMAND_LENGTH.addr - co::COMMAND_ZONE.addr == 3,
    "`command_zone` to `command_length` are four registers in a run"
);

/// How long a hold asked for, or its end, counts over what the zone's unit
/// last showed, in seconds: on the bench it showed below a child within
/// 2.5 s.
const HOLD_NEWS_S: u32 = 5;

/// Where the selected zone's levels beside Normal start (§8.7, §5.7):
/// seven registers, level 1's first, each its temperature in 0.1 °C, or 0
/// where it is not in use.
pub const LEVEL_1: u16 = co::RANGE_SCHEDULE.first + 0x100;
/// Where the selected zone's week starts, right after its levels: 84
/// registers, four half hours each, the earliest in the most significant
/// four bits, Monday 00:00 first.
pub const WEEK: u16 = LEVEL_1 + OTHERS;
/// The registers of the levels beside Normal.
#[expect(clippy::cast_possible_truncation, reason = "7 registers")]
const OTHERS: u16 = LEVELS as u16 - 1;
/// The registers of the levels and the week together: one request reads
/// or writes them all.
#[expect(clippy::cast_possible_truncation, reason = "91 registers")]
pub const WEEK_LEN: u16 = OTHERS + WEEK_WORDS as u16;

const _: () = assert!(
    LEVEL_1 > co::ZONE_SET.addr + 1
        && LEVEL_1 + WEEK_LEN - 1 <= co::RANGE_SCHEDULE.last
        && WEEK_LEN <= heatbus_protocol::pdu::MAX_WRITE,
    "the levels and the week lie past the zone page, inside the schedule's range, and fit one request"
);

/// The registers of `zone`'s levels beside Normal and of its week, as they
/// stand from [`LEVEL_1`].
pub fn week_words(zone: &Zone) -> [u16; WEEK_LEN as usize] {
    let mut words = [0; WEEK_LEN as usize];
    let (others, week) = words.split_at_mut(usize::from(OTHERS));
    others.copy_from_slice(&levels::others_words(&zone.others));
    week.copy_from_slice(zone.week.words());
    words
}

/// The copies of the selected zone's levels beside Normal on its page
/// (`zone_level_1` and after), where a parent sees one changed at the wall.
const LEVELS_SHOWN: core::ops::RangeInclusive<u16> = co::ZONE_LEVEL_1.addr..=co::ZONE_LEVEL_7.addr;
const _: () = assert!(
    co::ZONE_LEVEL_7.addr - co::ZONE_LEVEL_1.addr + 1 == OTHERS,
    "a copy of each level beside Normal, in a run"
);

/// Where the selected zone's name starts (§5.7), at the zone page's end.
pub const NAME: u16 = co::ZONE_SET.addr - NAME_REGISTERS_U16;
#[expect(clippy::cast_possible_truncation, reason = "12 registers")]
const NAME_REGISTERS_U16: u16 = NAME_REGISTERS as u16;

const _: () = assert!(
    NAME > co::SCHEDULE_VERSION.addr + 8 && co::RANGE_SCHEDULE.contains(NAME),
    "the name lies at the zone page's end, past its settings and those reserved"
);

/// Where the name page's name starts, after its path.
pub const BOARD_NAME: u16 = co::BOARD_NAME_PATH.addr + 2;

const _: () = assert!(
    BOARD_NAME + NAME_REGISTERS_U16 <= co::RANGE_SELECTION.last + 1,
    "the name page lies in the selection's range"
);

/// The register of the name page's name `addr` is, counted from its first.
fn board_name_offset(addr: u16) -> Option<usize> {
    let n = addr.checked_sub(BOARD_NAME)?;
    (n < NAME_REGISTERS_U16).then_some(usize::from(n))
}

/// The name register `addr` is, counted from the name's first.
fn name_offset(addr: u16) -> Option<usize> {
    let n = addr.checked_sub(NAME)?;
    (n < NAME_REGISTERS_U16).then_some(usize::from(n))
}

/// The register of the levels and the week `addr` is, counted from
/// [`LEVEL_1`].
fn week_offset(addr: u16) -> Option<usize> {
    let n = addr.checked_sub(LEVEL_1)?;
    (n < WEEK_LEN).then_some(usize::from(n))
}

impl Bank<'_> {
    /// Register `addr` of the root's own pages, its network's, the rooms'
    /// layout and the weeks they share; `None` elsewhere.
    fn root_word(&self, addr: u16) -> Option<u16> {
        let c = &self.coordinator;
        if co::RANGE_NETWORK.contains(addr) || co::RANGE_MQTT_CA.contains(addr) || co::RANGE_ADMIN.contains(addr) {
            return Some(c.config.network.word(addr).or_else(|| c.network.word(addr, self.now_ms)).unwrap_or(0));
        }
        c.config.layout.word(addr).or_else(|| c.config.shared_weeks.word(c.shared_week, addr))
    }

    /// The setpoint command a write request carries, if any: `command_zone`
    /// and `setpoint_command` together (else 03), with the value and length
    /// the command takes (else 03), for a zone with a room unit (else 0A).
    fn zone_command(&self, written: [Option<u32>; 4]) -> Result<Option<(usize, ZoneCommand)>, Exception> {
        let [zone, kind, value, length] = written;
        let (zone, kind) = match (zone, kind) {
            (None, None) => return Ok(None),
            (Some(zone), Some(kind)) => {
                let kind = SetpointCommand::from_raw(request::low(kind)).ok_or(Exception::IllegalDataValue)?;
                (usize::from(request::low(zone)), kind)
            }
            _ => return Err(Exception::IllegalDataValue),
        };
        let value = value.map(|v| DeciCelsius(request::low(v).cast_signed()));
        let command = ZoneCommand::of(kind, value, length).ok_or(Exception::IllegalDataValue)?;
        // The unit on a port of this coordinator's that polls it, or below
        // a child coordinator, which passes the command on.
        if reaches_unit(&self.coordinator.config, self.ports, zone) {
            Ok(Some((zone, command)))
        } else {
            Err(Exception::GatewayPathUnavailable)
        }
    }

    /// A write of a board's own setting, or of a test of its valves
    /// ([`BoardSetting::registers`]); `None` for any other request. It is one
    /// request with nothing beside it, and what the board can take (else 03),
    /// of this board or of one below that answers (else 0A), with room for it
    /// (else 06).
    fn write_board(&mut self, start: u16, values: &[u16]) -> Option<Result<(), Exception>> {
        let (first, end) = (usize::from(start), usize::from(start) + values.len());
        let touches = |command: usize| first < command + BoardSetting::WORDS && end > command;
        [co::BOARD_PATH.addr, co::VALVE_TEST_PATH.addr].into_iter().any(|command| touches(command.into())).then(|| {
            let setting = BoardSetting::from_registers(start, values).ok_or(Exception::IllegalDataValue)?;
            self.board_command(setting)
        })
    }

    /// Register `addr` of the name page: the path chosen, then the name
    /// kept for the coordinator there; `None` elsewhere.
    fn board_name_word(&self, addr: u16) -> Option<u16> {
        let c = &self.coordinator;
        match addr.checked_sub(co::BOARD_NAME_PATH.addr)? {
            n @ 0..2 => Some(c.name_path.to_words()[usize::from(n)]),
            _ => Some(c.config.names.of(c.name_path).word(board_name_offset(addr)?)),
        }
    }

    /// A write to the name page (`board_name_path`, the name, then
    /// `board_names_sync`): `None` for a write elsewhere. It is the path
    /// alone, which chooses; the path and the whole name, which sets that
    /// coordinator's; the whole name alone, for the coordinator chosen; or
    /// `board_names_sync` alone (else 03).
    fn write_board_name(&mut self, start: u16, values: &[u16]) -> Option<Result<(), Exception>> {
        let end = usize::from(start) + values.len();
        let page = usize::from(co::BOARD_NAME_PATH.addr)..=usize::from(co::BOARD_NAMES_SYNC.addr);
        (usize::from(start) <= *page.end() && end > *page.start()).then(|| {
            let inside = usize::from(start) >= *page.start() && end <= *page.end();
            if let (&[value], true) = (values, start == co::BOARD_NAMES_SYNC.addr) {
                let sync = NamesSync::from_raw(value).ok_or(Exception::IllegalDataValue)?;
                self.coordinator.sync_names(sync);
                return Ok(());
            }
            let (path, name) = match values.len() {
                _ if !inside => return Err(Exception::IllegalDataValue),
                2 if start == co::BOARD_NAME_PATH.addr => (Some(values), None),
                n if n == 2 + NAME_REGISTERS && start == co::BOARD_NAME_PATH.addr => {
                    (Some(&values[..2]), Some(&values[2..]))
                }
                n if n == NAME_REGISTERS && start == BOARD_NAME => (None, Some(values)),
                _ => return Err(Exception::IllegalDataValue),
            };
            let c = &mut *self.coordinator;
            let path = match path {
                Some(&[high, low]) => Path::from_words([high, low]).map_err(|_| Exception::IllegalDataValue)?,
                _ => c.name_path,
            };
            if let Some(words) = name {
                let name = Name::EMPTY.written(0, words).ok_or(Exception::IllegalDataValue)?;
                c.set_board_name(self.ports, path, name)?;
            }
            c.name_path = path;
            Ok(())
        })
    }

    /// Carry out `setting`: this board's own at once, another's passed on.
    fn board_command(&mut self, setting: BoardSetting) -> Result<(), Exception> {
        let uplink = self.coordinator.uplink_port(self.now_ms);
        self.coordinator.board_command(self.ports, setting, uplink)
    }

    /// A write of what the parent gives of the zones ([`valves::written`]);
    /// `None` for a write elsewhere.
    fn write_above(&mut self, start: u16, values: &[u16]) -> Option<Result<(), Exception>> {
        let told = valves::written(start, values)?;
        Some(told.map(|told| self.coordinator.above.give(told, self.now_ms)))
    }

    /// A write to the selected zone's name, levels or week, the rooms' layout,
    /// the weeks they share or the network's texts, which take bytes rather than registers of the map;
    /// `None` for a write elsewhere.
    fn write_text_or_week(&mut self, start: u16, values: &[u16]) -> Option<Result<(), Exception>> {
        if week_offset(start).is_some() {
            Some(self.write_week(start, values))
        } else if name_offset(start).is_some() {
            Some(self.write_name(start, values))
        } else if let Some(written) = self.coordinator.config.layout.written(start, values) {
            Some(written.map(|layout| self.coordinator.set_layout(&layout)))
        } else if let Some(written) =
            self.coordinator.config.shared_weeks.written(self.coordinator.shared_week, start, values)
        {
            Some(written.map(|written| self.write_shared_weeks(written, values)))
        } else {
            let written = self.coordinator.config.network.written(start, values)?;
            Some(written.map(|network| self.coordinator.set_network(&network)))
        }
    }

    /// Write the selected zone's name from `start`: wholly inside it (else
    /// 02), leaving a valid name (else 03).
    fn write_name(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
        let n = name_offset(start).ok_or(Exception::IllegalDataAddress)?;
        if n + values.len() > NAME_REGISTERS {
            return Err(Exception::IllegalDataAddress);
        }
        let c = &mut *self.coordinator;
        let k = c.zone;
        let zone = c.config.zones.get_mut(k).ok_or(Exception::ServerDeviceFailure)?;
        let name = zone.name.written(n, values).ok_or(Exception::IllegalDataValue)?;
        if name != zone.name {
            zone.name = name;
            c.config_version = c.config_version.wrapping_add(1);
            c.record(Changes::of_zone(k));
        }
        Ok(())
    }

    /// Write the selected zone's levels beside Normal and its week from
    /// `start`: wholly inside them (else 02), every level 0 or a
    /// temperature in the absolute range and every half hour a level (else
    /// 03), stored as written but for the half hours of a level taken out
    /// of use ([`Coordinator::set_week`]).
    fn write_week(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
        let n = week_offset(start).ok_or(Exception::IllegalDataAddress)?;
        let c = &mut *self.coordinator;
        let k = c.zone;
        let mut words = week_words(c.config.zones.get(k).ok_or(Exception::ServerDeviceFailure)?);
        words.get_mut(n..n + values.len()).ok_or(Exception::IllegalDataAddress)?.copy_from_slice(values);
        let (others, week) = words.split_at(usize::from(OTHERS));
        let others = others.try_into().ok().and_then(levels::others_from_words);
        let week = week.try_into().ok().and_then(Week::from_words);
        let (Some(others), Some(week)) = (others, week) else { return Err(Exception::IllegalDataValue) };
        if c.set_week(k, &others, &week, By::Bus) { Ok(()) } else { Err(Exception::ServerDeviceFailure) }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::{Actuators, CHANNELS, House, Manifold, Ports};
    use crate::name::Name;
    use crate::poll::child::{self, ChildPoller};
    use crate::poll::tests::{Bench, bench};
    use crate::regulate;
    use crate::room_unit::RoomUnit;
    use crate::safe_mode::Guarded;
    use crate::stored::Set;
    use heatbus_control::levels::Level;
    use heatbus_protocol::master;
    use heatbus_protocol::rtu::{Adu, Direction, MAX_ADU, Receiver};
    use heatbus_protocol::slave::serve;
    use heatbus_protocol::units::DeciCelsius;
    use heatbus_registers::bits::{house_set, inventory_status, network_set, pending_flags, zone_set};
    use heatbus_registers::enums::{Accent, Language, NtpSource, SetpointSource, WifiState};
    use heatbus_registers::room_unit as ru;
    use heatbus_store::entries::{Settings, Writer};

    const COMMANDS: &[Command] = &[Command::Reboot];
    /// A board of three ports: two for room units or child coordinators,
    /// and an uplink.
    pub(crate) const BOARD: Board = Board {
        fw_version: 0x0102,
        commands: COMMANDS,
        ports: &[
            &[PortMode::RoomUnit, PortMode::UplinkMaster],
            &[PortMode::RoomUnit, PortMode::UplinkMaster],
            &[PortMode::UplinkSlave],
        ],
        channels: 8,
    };

    /// Nothing set but where zones 0 and 1's room units are: on ports 1
    /// and 2, as a parent would map them.
    pub(crate) fn mapped() -> Config {
        let mut config = Config::DEFAULT;
        for (k, port) in [(0, 1), (1, 2)] {
            config.zones[k].set_unit(Path::from_hops(&[port]).unwrap());
        }
        config
    }

    /// The room unit's poller on `port`.
    fn unit(port: &mut Port) -> &mut RoomUnitPoller {
        port.room_unit_mut().unwrap()
    }

    /// `f` given the bench's poller as the only port.
    fn with_port<R>(b: &mut Bench<RoomUnit>, f: impl FnOnce(&mut [Port]) -> R) -> R {
        let mut ports = vec![Port::RoomUnit(core::mem::replace(&mut b.poller, RoomUnitPoller::new(1)))];
        let r = f(&mut ports);
        let Some(Port::RoomUnit(poller)) = ports.into_iter().next() else { unreachable!() };
        b.poller = poller;
        r
    }

    /// Send a request through the RTU receiver and `serve`, as a firmware
    /// does; return the reply frame.
    pub(crate) fn bus(bank: &mut impl RegisterBank, request: &[u8]) -> Vec<u8> {
        let mut rx = Receiver::new(Direction::Request);
        let mut out = [0u8; MAX_ADU];
        for &b in request {
            if let Some(frame) = rx.push(b) {
                let served = serve(1, frame.unwrap(), bank, &mut out);
                return out[..served.reply.unwrap()].to_vec();
            }
        }
        panic!("incomplete request");
    }

    pub(crate) fn adu(reply: &[u8]) -> Adu<'_> {
        Adu { unit: reply[0], pdu: &reply[1..reply.len() - 2] }
    }

    fn read(bank: &mut Bank<'_>, start: u16, count: u16) -> Result<Vec<u16>, master::MasterError> {
        let mut req = [0u8; MAX_ADU];
        let n = master::read_holding(1, start, count, &mut req);
        let reply = bus(bank, &req[..n]);
        master::read_response(adu(&reply), 1, count).map(|w| w.iter().collect())
    }

    pub(crate) fn write(bank: &mut Bank<'_>, start: u16, values: &[u16]) -> Result<(), master::MasterError> {
        let mut req = [0u8; MAX_ADU];
        let n = master::write_multiple(1, start, values, &mut req).unwrap();
        let reply = bus(bank, &req[..n]);
        master::write_multiple_response(adu(&reply), 1, start, u16::try_from(values.len()).unwrap())
    }

    fn exception(r: Result<impl core::fmt::Debug, master::MasterError>) -> Exception {
        r.unwrap_err().exception().unwrap()
    }

    fn select(bank: &mut Bank<'_>, hops: &[u8]) {
        write(bank, co::SELECTOR.addr, &Path::from_hops(hops).unwrap().to_words()).unwrap();
    }

    /// The selection registers: status, age and pending flags.
    fn selection(bank: &mut Bank<'_>) -> [u16; 3] {
        let words = read(bank, co::SELECTOR_STATUS.addr, 5).unwrap();
        [words[0], words[1], words[4]]
    }

    #[test]
    fn its_last_crash_reads_through_the_wire() {
        use heatbus_registers::enums::CrashKind;
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let panic =
            Crash { kind: CrashKind::Panic, fw_version: 0x00F4, ran_s: 20, starts: 2, place: 0x7E0F_DEED, line: 692 };
        c.set_crash(Some(panic));
        // The whole block a parent mirrors: no other register lies over one.
        let block = read(&mut c.bank(&[], 0), 0, 125).unwrap();
        let word = |addr: u16| block.get(usize::from(addr)).copied();
        assert_eq!(Crash::read(&crash::Layout::COORDINATOR, word), Some(panic));
        c.set_crash(None);
        let block = read(&mut c.bank(&[], 0), 0, 125).unwrap();
        assert_eq!(Crash::read(&crash::Layout::COORDINATOR, |addr| block.get(usize::from(addr)).copied()), None);
        assert_eq!(read(&mut c.bank(&[], 0), co::CRASH_PLACE.addr, 2).unwrap(), [0, 0]);
    }

    #[test]
    fn the_header_identifies_a_coordinator() {
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        c.advance(70_000_000, &mut []);
        let mut bank = c.bank(&[], 0);
        assert_eq!(
            read(&mut bank, 0, 5).unwrap(),
            [PROTOCOL_VERSION, 1, 0x0102, 1, 4_464],
            "70,000 s: 1 · 65,536 + 4,464"
        );
        assert_eq!(read(&mut bank, co::CMD.addr, 1).unwrap(), [0], "write-only reads 0");
        let schedule = co::ZONE_ACTUATORS_SET.addr + 1;
        assert_eq!(read(&mut bank, schedule, 125).unwrap(), [0; 125], "a range not itemised yet");
        let zone_state = co::RANGE_ZONE_STATE.first;
        assert_eq!(read(&mut bank, zone_state, 125).unwrap(), [0; 125], "no zone regulated");
        assert_eq!(exception(read(&mut bank, co::LEN - 1, 2)), Exception::IllegalDataAddress, "past the block");
    }

    #[test]
    fn a_week_that_changes_its_level_says_so_while_the_clock_is_not_set() {
        use heatbus_registers::bits::zone_flags;
        let mut b = bench();
        b.run_until(1_500);
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        write(&mut bank, LEVEL_1, &[230]).unwrap();
        write(&mut bank, WEEK + 18, &[0x1000]).unwrap();
        let mut ports = vec![Port::RoomUnit(b.poller)];
        c.advance(1_500, &mut ports);
        let entry = read(&mut c.bank(&ports, 1_500), regulate::ENTRIES, 5).unwrap();
        assert_eq!(
            (entry[0] & zone_flags::NO_CLOCK, entry[1], entry[3] >> 8),
            (zone_flags::NO_CLOCK, 200, SetpointSource::NoClock.raw()),
            "Normal, as nobody knows which half hour it is"
        );
    }

    #[test]
    fn the_zone_of_the_room_unit_on_port_1_is_regulated_and_its_state_served() {
        use heatbus_registers::bits::zone_flags;
        let mut b = bench();
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut ports = vec![Port::RoomUnit(RoomUnitPoller::new(1))];
        c.advance(0, &mut ports);
        let mut bank = c.bank(&ports, 0);
        // No clock set, and none needed: a week of Normal alone.
        let booting = zone_flags::REGULATED | zone_flags::LOST | zone_flags::BOOT | zone_flags::OPEN;
        assert_eq!(read(&mut bank, regulate::ENTRIES, 5).unwrap()[0], booting, "not read yet: open");

        b.run_until(1_500);
        let mut ports = vec![Port::RoomUnit(b.poller)];
        c.advance(1_500, &mut ports);
        let mut bank = c.bank(&ports, 1_500);
        let entry = read(&mut bank, regulate::ENTRIES, 5).unwrap();
        let normal = SetpointSource::Normal.raw() << 8;
        assert_eq!(
            entry,
            [zone_flags::REGULATED, 200, 2137, normal, na::I16.cast_unsigned()],
            "21.37 °C against 20.0 °C: closed"
        );
        let hot = read(&mut bank, co::HOT_ZONE_STATE_VERSION.addr, 1).unwrap();
        assert_eq!(hot, [2], "moved twice: booting, then regulating");
    }

    #[test]
    fn a_zone_whose_units_port_reads_no_room_unit_runs_the_safe_duty() {
        use heatbus_registers::bits::zone_flags;
        for ports in [vec![Port::Off], vec![], vec![Port::of::<1>(PortMode::UplinkMaster)]] {
            let mut ports = ports;
            let mut c = Coordinator::new(&BOARD, mapped());
            let mut open = 0;
            for s in 0..3_600 {
                c.advance(s * 1_000, &mut ports);
                let zone = c.regulator().zone(0).unwrap();
                assert!(zone.flags & zone_flags::LOST != 0 && zone.duty_pct == 30, "{zone:?}");
                open += u32::from(zone.flags & zone_flags::OPEN != 0);
            }
            assert!((1_070..=1_090).contains(&open), "30 % of an hour, after the first cycle: {open} s");
            assert!(c.regulator().zone(2).is_some_and(|z| z.flags == 0), "zone 2 has no unit anywhere");
        }
    }

    #[test]
    fn the_window_starts_at_window_base_and_what_is_not_held_is_unavailable() {
        let mut b = bench();
        b.run_until(1_500);
        let mut c = Coordinator::new(&BOARD, mapped());
        let ports = vec![Port::RoomUnit(b.poller)];
        let mut bank = c.bank(&ports, 1_500);
        select(&mut bank, &[1]);
        let whole = read(&mut bank, co::RANGE_WINDOW.first, 125).unwrap();
        write(&mut bank, co::WINDOW_BASE.addr, &[ru::RANGE_HOT.first]).unwrap();
        let hot = read(&mut bank, co::RANGE_WINDOW.first, 6).unwrap();
        assert_eq!(&hot[..], &whole[usize::from(ru::RANGE_HOT.first)..][..6], "the unit's hot block");
        let past = read(&mut bank, co::RANGE_WINDOW.first, 125);
        assert_eq!(exception(past), Exception::GatewayPathUnavailable, "past the unit's block: no copy");
        // The coordinator itself, from its clock on; never the window itself.
        select(&mut bank, &[]);
        write(&mut bank, co::WINDOW_BASE.addr, &[co::UTC_TIME.addr]).unwrap();
        assert_eq!(read(&mut bank, co::RANGE_WINDOW.first, 3).unwrap(), read(&mut bank, co::UTC_TIME.addr, 3).unwrap());
        write(&mut bank, co::WINDOW_BASE.addr, &[co::RANGE_WINDOW.first]).unwrap();
        assert_eq!(exception(read(&mut bank, co::RANGE_WINDOW.first, 1)), Exception::GatewayPathUnavailable);
    }

    #[test]
    fn a_configuration_restored_in_place_works_as_one_given_at_boot() {
        let mut ports = Config::DEFAULT.ports;
        ports.modes[2] = PortMode::UplinkSlave;
        let config = Config { ports, ..mapped() };
        let given = Coordinator::new(&BOARD, config);
        let mut restored = Coordinator::new(&BOARD, Config::DEFAULT);
        restored.restore(|c| *c = config);
        assert_eq!(restored.config(), given.config());
        assert_eq!(restored.uplink, given.uplink, "the configured uplink holds from boot");
        assert!(!restored.heard(2, 1_000) && restored.heard(3, 1_000));
    }

    #[test]
    fn the_hot_block_copies_the_versions_the_flags_and_the_clock_and_shows_the_uplink() {
        use heatbus_registers::bits::error_flags;
        use heatbus_registers::enums::ClockStatus;
        let mut ports = Config::DEFAULT.ports;
        ports.modes[2] = PortMode::UplinkSlave;
        let mut c = Coordinator::new(&BOARD, Config { ports, ..Config::DEFAULT });
        assert!(!c.heard(2, 1_000) && c.heard(3, 1_000), "port 3 is the configured uplink");
        let mut bank = c.bank(&[], 1_000);
        write(&mut bank, co::LANGUAGE.addr, &[1]).unwrap();
        bank.coordinator.bus_error();
        let hot = read(&mut bank, co::HOT_CONFIG_VERSION.addr, 5).unwrap();
        assert_eq!(hot, [1, 0, 0, error_flags::BUS_ERRORS, ClockStatus::Unset.raw()]);
        assert_eq!(read(&mut bank, co::UPLINK_PORT.addr, 1).unwrap(), [3]);
    }

    #[test]
    fn the_window_shows_the_room_unit_on_a_port_as_mirrored() {
        let mut b = bench();
        b.run_until(1_500);
        let mut c = Coordinator::new(&BOARD, mapped());
        let ports = vec![Port::RoomUnit(b.poller)];
        let mut bank = c.bank(&ports, 1_500);
        select(&mut bank, &[1]);
        assert_eq!(read(&mut bank, co::SELECTOR.addr, 2).unwrap(), [0, 1]);
        assert_eq!(selection(&mut bank), [SelectorStatus::Ready.raw(), 0, 0]);
        let window = read(&mut bank, co::RANGE_WINDOW.first, 125).unwrap();
        assert_eq!(&window[..], &ports[0].room_unit().unwrap().mirror().unwrap()[..]);
        assert_eq!(window[usize::from(ru::DEVICE_TYPE.addr)], DeviceType::RoomUnit.raw());
        assert_eq!(window[usize::from(ru::TEMP_AIR.addr)], 2137);
        // The same mirror, read later: older.
        let mut bank = c.bank(&ports, 63_400);
        assert_eq!(selection(&mut bank)[1], 62, "62.x s since its last read");
    }

    #[test]
    fn the_inventory_lists_the_devices_held_in_path_order_with_their_state_and_age() {
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut ports: Vec<Port> = (0..3).map(|_| Port::RoomUnit(RoomUnitPoller::new(1))).collect();
        let mut bank = c.bank(&ports, 0);
        assert_eq!(read(&mut bank, co::INVENTORY_COUNT.addr, 2).unwrap(), [0, 0], "nothing held, version 0");

        // Room units on ports 1 and 3; port 2 has none.
        let (mut one, mut three) = (bench(), bench());
        one.run_until(1_500);
        three.run_until(1_500);
        core::mem::swap(unit(&mut ports[0]), &mut one.poller);
        core::mem::swap(unit(&mut ports[2]), &mut three.poller);
        let mut bank = c.bank(&ports, 1_500);
        let header_and_two = read(&mut bank, co::INVENTORY_COUNT.addr, 4 + 3 * 4).unwrap();
        assert_eq!(header_and_two, [2, 1, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0]);

        // Port 3's unit stops answering: stale after 3 failed polls, its age growing.
        core::mem::swap(unit(&mut ports[2]), &mut three.poller);
        three.line = crate::poll::tests::Line::Drop;
        three.run_until(5_500);
        core::mem::swap(unit(&mut ports[2]), &mut three.poller);
        let mut bank = c.bank(&ports, 5_500);
        let entry = read(&mut bank, co::INVENTORY_VERSION.addr, 1).unwrap();
        assert_eq!(entry, [2], "turning stale moves the version");
        assert_eq!(read(&mut bank, ENTRIES + ENTRY_LEN, 4).unwrap(), [0, 3, inventory_status::STALE, 4]);
        let mut bank = c.bank(&ports, 9_500);
        assert_eq!(read(&mut bank, co::INVENTORY_VERSION.addr, 1).unwrap(), [2], "ages do not move it");
        assert_eq!(read(&mut bank, ENTRIES + ENTRY_LEN + 3, 1).unwrap(), [8]);
        let last = co::RANGE_INVENTORY.last;
        assert_eq!(read(&mut bank, last, 1).unwrap(), [0], "past the count, entries read 0");
    }

    #[test]
    fn a_stale_port_raises_port_link_and_counts_one_error_event() {
        use heatbus_registers::bits::error_flags;
        use heatbus_registers::enums::ErrorCode;
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut one = bench();
        one.run_until(1_500);
        with_port(&mut one, |ports| c.advance(1_000, ports));
        let errors = |c: &mut Coordinator, ports: &[Port]| read(&mut c.bank(ports, 0), 0x0050, 4).unwrap();
        assert_eq!(errors(&mut c, &[]), [0, 0, 0, 0xFFFF], "a fresh unit: no error");

        one.line = crate::poll::tests::Line::Drop;
        one.run_until(5_500);
        with_port(&mut one, |ports| c.advance(5_000, ports));
        with_port(&mut one, |ports| c.advance(9_000, ports));
        assert_eq!(errors(&mut c, &[]), [error_flags::PORT_LINK, 1, ErrorCode::PortLink.raw(), 4]);

        one.line = crate::poll::tests::Line::Good;
        one.run_until(12_000);
        with_port(&mut one, |ports| c.advance(12_000, ports));
        assert_eq!(errors(&mut c, &[])[..2], [0, 1], "answering again clears it; the count stays");

        c.set_condition(Condition::NvmFault, true);
        c.bus_error();
        let words = errors(&mut c, &[]);
        assert_eq!(words[..3], [error_flags::NVM_FAULT | error_flags::BUS_ERRORS, 3, ErrorCode::BusFrame.raw()]);
    }

    /// Run `child`, K1's poller of K2, from `from_ms` to `to_ms`: each
    /// request served by K2's bank, or lost when K2 is `silent`.
    fn run_child(child: &mut ChildPoller, k2: &mut Coordinator, k2_ports: &[Port], span: (u64, u64), silent: bool) {
        let (mut now, to) = span;
        let mut req = [0u8; MAX_ADU];
        while child.due_ms().max(now) <= to {
            now = now.max(child.due_ms());
            let Some((_, n)) = child.request(now, &mut req) else { continue };
            now += 30;
            if silent {
                child.reply(now + 100, Err(crate::poll::Failure::Timeout));
            } else {
                let reply = bus(&mut k2.bank(k2_ports, now), &req[..n]);
                child.reply(now, Ok(adu(&reply)));
            }
        }
    }

    #[test]
    fn a_parent_mirrors_the_subtree_of_a_child_coordinator() {
        // K2 holds a room unit on its port 1; K1 has K2 on its port 2.
        let mut b = bench();
        b.run_until(1_500);
        let unit = *b.poller.mirror().unwrap();
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let k2_ports = vec![Port::RoomUnit(b.poller)];
        // Someone left K2's window elsewhere: K1, its master, sets it back.
        write(&mut k2.bank(&k2_ports, 0), co::WINDOW_BASE.addr, &[ru::RANGE_HOT.first]).unwrap();
        let mut child = ChildPoller::new(1);
        run_child(&mut child, &mut k2, &k2_ports, (0, 1_200), false);
        assert_eq!(read(&mut k2.bank(&k2_ports, 1_200), co::WINDOW_BASE.addr, 1).unwrap(), [0]);

        let mut k1 = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut k1_ports = vec![Port::RoomUnit(RoomUnitPoller::new(1)), Port::Coordinator(child)];
        let mut bank = k1.bank(&k1_ports, 1_500);
        let inventory = read(&mut bank, co::INVENTORY_COUNT.addr, 4 + 2 * 4).unwrap();
        assert_eq!(inventory[..2], [2, 1], "K2 and the unit below it");
        assert_eq!(inventory[4..7], [0, 0x02, inventory_status::COORDINATOR], "[2]: a coordinator");
        assert_eq!(inventory[8..11], [0, 0x12, 0], "[2,1]: the room unit, first hop lowest");

        select(&mut bank, &[2, 1]);
        assert_eq!(selection(&mut bank)[0], SelectorStatus::Ready.raw());
        assert_eq!(
            &read(&mut bank, co::RANGE_WINDOW.first, 125).unwrap()[..],
            &unit[..],
            "the unit, through two windows"
        );
        select(&mut bank, &[2]);
        let k2_block = read(&mut bank, co::RANGE_WINDOW.first, 125).unwrap();
        assert_eq!(k2_block[usize::from(co::DEVICE_TYPE.addr)], DeviceType::Coordinator.raw());
        select(&mut bank, &[2, 2]);
        assert_eq!(selection(&mut bank)[0], SelectorStatus::UnknownPath.raw(), "K2 has nothing on its port 2");

        // The unit's age is absolute: K2's age for it when read, plus the time since.
        let Port::Coordinator(child) = &mut k1_ports[1] else { unreachable!() };
        let at_read = child.device(Path::from_hops(&[1]).unwrap()).unwrap().age_ms(1_500).unwrap();
        let mut bank = k1.bank(&k1_ports, 31_500);
        select(&mut bank, &[2, 1]);
        assert_eq!(u64::from(selection(&mut bank)[1]), (at_read + 30_000) / 1_000);

        // K2 stops answering: after 3 failed polls, K2 and all below it are stale.
        let Port::Coordinator(child) = &mut k1_ports[1] else { unreachable!() };
        run_child(child, &mut k2, &k2_ports, (31_500, 35_500), true);
        assert!(child.is_stale());
        let mut bank = k1.bank(&k1_ports, 35_500);
        let inventory = read(&mut bank, co::INVENTORY_COUNT.addr, 4 + 2 * 4).unwrap();
        assert_eq!(inventory[1], 2, "turning stale moves the version");
        assert_eq!(inventory[6], inventory_status::COORDINATOR | inventory_status::STALE);
        assert_eq!(inventory[10], inventory_status::STALE);
    }

    /// Probe port `port` of `k` at `now_ms`, through the prober on it, the
    /// device answering through `answer` (`None`: silence); what it found.
    fn probe(
        k: &mut Coordinator,
        ports: &mut [Port],
        port: usize,
        now_ms: u64,
        answer: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
    ) -> Option<PortMode> {
        if !k.may_probe(port, now_ms) {
            return None;
        }
        let Port::Listening(prober) = &mut ports[port - 1] else { panic!("port {port} is not listening") };
        let mut req = [0u8; MAX_ADU];
        let n = prober.request(now_ms, &mut req)?;
        let reply = answer(&req[..n]);
        let outcome = reply.as_deref().map(adu).ok_or(crate::poll::Failure::Timeout);
        let mode = prober.reply(now_ms, outcome)?;
        if k.found(port, mode) {
            ports[port - 1].follow::<1>(mode);
        }
        Some(mode)
    }

    #[test]
    fn ports_are_discovered_from_the_root_down_and_set_at_once() {
        let mut unit = bench().device;
        let mut k2 = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut k2_ports = vec![Port::of::<1>(PortMode::Unconfigured), Port::of::<1>(PortMode::Unconfigured)];
        let mut k1 = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut k1_ports = vec![Port::of::<1>(PortMode::Unconfigured), Port::of::<1>(PortMode::Unconfigured)];

        // With no parent, no coordinator probes: two of them on one link
        // never both take it.
        assert!(!k1.may_probe(1, 0) && !k2.may_probe(1, 0));
        assert_eq!(probe(&mut k1, &mut k1_ports, 2, 0, |_| panic!("no probe without a parent")), None);

        // K1's parent speaks on its port 3: K1 probes ports 1 and 2.
        assert!(k1.heard(3, 1_000));
        assert!(!k1.may_probe(3, 1_000), "never the uplink's own port");
        let found = probe(&mut k1, &mut k1_ports, 1, 1_000, |req| Some(bus(&mut unit, req)));
        assert_eq!(found, Some(PortMode::RoomUnit));
        assert!(matches!(k1_ports[0], Port::RoomUnit(_)), "the room unit is polled at once");
        // K2, listening on its port 1, hears K1's probe: it promotes the port to
        // its uplink, and answers.
        let found = probe(&mut k1, &mut k1_ports, 2, 1_000, |req| {
            k2.heard(1, 1_000).then(|| bus(&mut k2.bank(&k2_ports, 1_000), req))
        });
        assert_eq!(found, Some(PortMode::UplinkMaster));
        assert!(matches!(k1_ports[1], Port::Coordinator(_)));
        let changes = k1.take_changes();
        assert!(changes.own(), "the modes are stored");
        assert_eq!(k1.config().ports.mode(1), PortMode::RoomUnit);
        assert_eq!(k1.config().ports.mode(2), PortMode::UplinkMaster);
        assert_eq!(k1.config().ports.set, Set::NONE.with(0).with(1));

        // K2 now has a parent, and probes its other port: nothing there, so it
        // stays listening, and is probed again later.
        assert!(k2.may_probe(2, 1_000) && !k2.may_probe(1, 1_000));
        assert_eq!(probe(&mut k2, &mut k2_ports, 2, 1_000, |_| None), None);
        assert_eq!(k2.config().ports.mode(2), PortMode::Unconfigured);
        let Port::Listening(prober) = &k2_ports[1] else { unreachable!() };
        assert_eq!(prober.due_ms(), 1_000 + crate::poll::probe::PROBE_EVERY_MS);
        // A mode the board's port cannot take is never set.
        assert!(!k2.found(3, PortMode::RoomUnit));
        // Once the parent has been silent 5 minutes, K2 stops probing.
        assert!(!k2.may_probe(2, 1_000 + crate::uplink::HOLD_MS));
    }

    // Until 28.12.2026 a root whose parent, a PC on the bench, was silent
    // found nothing on its ports.
    #[test]
    fn a_root_finds_what_is_on_its_ports_with_nobody_above_it() {
        let mut k1 = Coordinator::new(&BOARD, Config::DEFAULT);
        k1.config.network.root = true;
        let mut k1_ports = vec![Port::of::<1>(PortMode::Unconfigured), Port::of::<1>(PortMode::Unconfigured)];
        let mut k2 = Coordinator::new(&BOARD, Config::DEFAULT);

        // From its start, though no port of it has heard a frame.
        let found = probe(&mut k1, &mut k1_ports, 1, 0, |req| k2.heard(1, 0).then(|| bus(&mut k2.bank(&[], 0), req)));
        assert_eq!(found, Some(PortMode::UplinkMaster));
        assert_eq!(k1.config().ports.mode(1), PortMode::UplinkMaster);

        // A PC on a port of it: that one is left alone while it is used, the
        // others probed on, before and after the PC goes quiet.
        assert!(k1.heard(3, 1_000));
        assert!(!k1.may_probe(3, 1_000) && k1.may_probe(2, 1_000));
        assert!(k1.may_probe(2, 1_000 + crate::uplink::HOLD_MS));

        // No root any more, and nobody above it: it probes nothing.
        k1.config.network.root = false;
        assert!(!k1.may_probe(2, 1_000 + crate::uplink::HOLD_MS));
    }

    #[test]
    fn a_parent_keeps_its_houses_settings_on_its_child_resets_included() {
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let k2_ports = vec![Port::RoomUnit(RoomUnitPoller::new(1))];
        // Set on K2 by hand, not by its parent: its parent resets it.
        write(&mut k2.bank(&k2_ports, 0), co::ACCENT.addr, &[Accent::Blue.raw()]).unwrap();
        let mut k1 = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut bank = k1.bank(&[], 0);
        write(&mut bank, co::LANGUAGE.addr, &[Language::English.raw()]).unwrap();
        write(&mut bank, co::TZ_OFFSET.addr, &[0]).unwrap();
        let mut k1_ports = vec![Port::Coordinator(ChildPoller::new(1))];
        k1.advance(0, &mut k1_ports);
        let Port::Coordinator(child) = &mut k1_ports[0] else { unreachable!() };
        run_child(child, &mut k2, &k2_ports, (0, 1_200), false);
        assert_eq!(k2.config().house, k1.config().house, "set, and the accent reset");
        assert_eq!(k2.config().house.set, Set::NONE.with(0).with(5));
        assert_eq!(child.counters().writes, 4, "one request, after the names' three: begin, its own, end");
        let version = k2.config_version;

        // Nothing differs: nothing written, even across sweeps.
        run_child(child, &mut k2, &k2_ports, (1_200, 25_000), false);
        assert_eq!((child.counters().writes, k2.config_version), (4, version));

        // The parent resets its language: so does the child, at its next sweep.
        write(&mut k1.bank(&[], 25_000), co::LANGUAGE.addr, &[na::U16]).unwrap();
        k1.advance(25_000, &mut k1_ports);
        let Port::Coordinator(child) = &mut k1_ports[0] else { unreachable!() };
        run_child(child, &mut k2, &k2_ports, (25_000, 36_000), false);
        assert_eq!(k2.config().house, k1.config().house);
        assert_eq!(k2.config().house.set, Set::NONE.with(5));
    }

    #[test]
    fn a_parent_keeps_its_rollout_pause_retry_and_go_on_its_child_and_sees_its_halt() {
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let k2_ports = vec![Port::RoomUnit(RoomUnitPoller::new(1))];
        let mut child = ChildPoller::new(1);
        child.want_rollout(true, 3, 0x0102);
        run_child(&mut child, &mut k2, &k2_ports, (0, 2_200), false);
        assert_eq!(
            (k2.rollout_paused(), k2.rollout_retry(), k2.rollout_go()),
            (true, 3, 0x0102),
            "a pause, a retry and a go travel down"
        );
        let writes = child.counters().writes;
        run_child(&mut child, &mut k2, &k2_ports, (2_200, 5_000), false);
        assert_eq!(child.counters().writes, writes, "held: not written again");
        assert!(!child.update_failed());

        // A device below K2 failed: K2 raises it, its parent sees it.
        k2.set_condition(Condition::UpdateFailed, true);
        run_child(&mut child, &mut k2, &k2_ports, (5_000, 7_000), false);
        assert!(child.update_failed());

        // A retry: until K2 has taken it, its flag is not taken for a new
        // failure; once taken, K2 lifts it.
        child.want_rollout(false, 4, 0);
        assert!(!child.update_failed(), "the retry not yet on K2");
        run_child(&mut child, &mut k2, &k2_ports, (7_000, 9_000), false);
        assert_eq!((k2.rollout_paused(), k2.rollout_retry(), k2.rollout_go()), (false, 4, 0));
        k2.set_condition(Condition::UpdateFailed, false);
        run_child(&mut child, &mut k2, &k2_ports, (9_000, 11_000), false);
        assert!(!child.update_failed());
    }

    /// A child coordinator that answers every write starting at `at` with
    /// `refuse`, or, where that is `None`, accepts it and keeps nothing.
    struct Stubborn {
        k: core::cell::RefCell<Coordinator>,
        at: u16,
        refuse: Option<Exception>,
        writes: usize,
    }

    impl RegisterBank for Stubborn {
        fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
            self.k.borrow_mut().bank(&[], 0).read(start, out)
        }
        fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
            if start != self.at {
                return self.k.get_mut().bank(&[], 0).write(start, values);
            }
            self.writes += 1;
            self.refuse.map_or(Ok(()), Err)
        }
    }

    /// Run `child` against `k2` from `span.0` to `span.1`: its events.
    fn run_stubborn(child: &mut ChildPoller, k2: &mut Stubborn, span: (u64, u64)) -> Vec<crate::poll::Event> {
        let (mut now, to) = span;
        let mut req = [0u8; MAX_ADU];
        let mut events = Vec::new();
        while child.due_ms().max(now) <= to {
            now = now.max(child.due_ms());
            let Some((_, n)) = child.request(now, &mut req) else { continue };
            now += 30;
            let reply = bus(k2, &req[..n]);
            events.extend(child.reply(now, Ok(adu(&reply))));
        }
        events
    }

    #[test]
    fn a_child_that_refuses_the_house_is_not_asked_again_and_one_that_drops_it_is_asked_after_30_s() {
        use crate::poll::Event;
        use crate::poll::child::Kept;
        let mut house = House::DEFAULT;
        house.appearance.language = Language::English;
        house.set = Set::NONE.with(0);
        let wants = |child: &mut ChildPoller| child.want_house(Some(&house));

        let code = Exception::ServerDeviceFailure;
        let mut k2 = Stubborn {
            k: Coordinator::new(&BOARD, mapped()).into(),
            at: co::LANGUAGE.addr,
            refuse: Some(code),
            writes: 0,
        };
        let mut child = ChildPoller::new(1);
        wants(&mut child);
        let events = run_stubborn(&mut child, &mut k2, (0, 35_000));
        assert_eq!(events, [Event::Online, Event::ChildRefused { kept: Kept::House, code: code.code() }]);
        assert_eq!(k2.writes, 1, "not asked again");
        assert_eq!(child.counters().failed_polls, 0, "a definite answer, not a failed poll");

        k2.refuse = None;
        let mut child = ChildPoller::new(1);
        wants(&mut child);
        let events = run_stubborn(&mut child, &mut k2, (0, 35_000));
        let not_held = Event::ChildNotHeld(Kept::House);
        assert_eq!(events, [Event::Online, not_held, not_held]);
        assert_eq!(k2.writes, 1 + 2, "at 0 s and 30 s");
    }

    #[test]
    fn the_zones_regulated_below_a_child_show_in_the_parents_zone_state() {
        // K2 regulates zone 0 on the unit on its port 1; K1 has K2 on its port 1.
        let mut b = bench();
        b.run_until(1_500);
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let mut k2_ports = vec![Port::RoomUnit(b.poller)];
        k2.advance(1_500, &mut k2_ports);
        let entry = |bank: &mut Bank<'_>, k: u16| read(bank, regulate::ENTRIES + k * regulate::ENTRY_LEN, 5).unwrap();
        let k2_zone_0 = entry(&mut k2.bank(&k2_ports, 1_500), 0);
        assert_ne!(k2_zone_0[0], 0, "K2 regulates zone 0");

        let mut k1 = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut k1_ports = vec![Port::Coordinator(ChildPoller::new(1))];
        let before = read(&mut k1.bank(&k1_ports, 0), co::ZONE_STATE_VERSION.addr, 1).unwrap();
        let Port::Coordinator(child) = &mut k1_ports[0] else { unreachable!() };
        run_child(child, &mut k2, &k2_ports, (0, 1_200), false);
        k1.advance(1_200, &mut k1_ports);
        let mut bank = k1.bank(&k1_ports, 1_200);
        assert_eq!(entry(&mut bank, 0), k2_zone_0, "zone 0, as K2 regulates it");
        assert_eq!(entry(&mut bank, 2), [0; 5], "regulated nowhere");
        assert_ne!(read(&mut bank, co::ZONE_STATE_VERSION.addr, 1).unwrap(), before, "the version moved");
        assert_eq!(
            read(&mut bank, co::HOT_ZONE_STATE_VERSION.addr, 1).unwrap(),
            read(&mut bank, co::ZONE_STATE_VERSION.addr, 1).unwrap()
        );

        // K2 goes silent: once it is stale, K1 shows nothing for its zones.
        let Port::Coordinator(child) = &mut k1_ports[0] else { unreachable!() };
        run_child(child, &mut k2, &k2_ports, (1_200, 5_500), true);
        k1.advance(5_500, &mut k1_ports);
        assert_eq!(entry(&mut k1.bank(&k1_ports, 5_500), 0), [0; 5]);
    }

    /// Run K1, with K2 on its port 1, from `span.0` to `span.1`: both
    /// advance once a second, and K1's child poller talks to K2, which
    /// booted at `span.2` on K1's clock.
    fn run_tree(
        k1: &mut Coordinator,
        k1_ports: &mut [Port],
        k2: &mut Coordinator,
        k2_ports: &mut [Port],
        span: (u64, u64, u64),
    ) {
        let (mut now, to, k2_boot) = span;
        let mut next_second = now;
        let mut req = [0u8; MAX_ADU];
        while now <= to {
            if now >= next_second {
                k1.advance(now, k1_ports);
                k2.advance(now - k2_boot, k2_ports);
                next_second += 1_000;
            }
            let Port::Coordinator(child) = &mut k1_ports[0] else { unreachable!() };
            if child.due_ms() <= now
                && let Some((_, n)) = child.request(now, &mut req)
            {
                now += 30;
                let reply = bus(&mut k2.bank(k2_ports, now - k2_boot), &req[..n]);
                child.reply(now, Ok(adu(&reply)));
                continue;
            }
            now = child.due_ms().min(next_second).max(now + 1);
        }
    }

    /// How long [`Tree`]'s unit is silent as it starts, ms.
    const UNIT_START_MS: u64 = 1_500;

    /// K1, K2 on its port 1 and a room unit on K2's, each line with its
    /// time on the wire at 9600 baud, and each coordinator advanced as the
    /// firmware does: every second, and when something came.
    pub(crate) struct Tree {
        pub(crate) k: Vec<Coordinator>,
        pub(crate) ports: [Vec<Port>; 2],
        pub(crate) unit: RoomUnit,
        /// Each line's reply on its way: when it is there, and what; none
        /// where it is lost.
        wire: [Option<(u64, Option<Vec<u8>>)>; 2],
        pub(crate) now: u64,
        /// When K2 last started, on K1's clock.
        booted: u64,
        /// The same of the unit; it answers from then on.
        unit_booted: u64,
        /// How often it took a command to restart.
        unit_restarts: u32,
        /// Every nth reply is lost; 0 for none.
        lose: u32,
        /// The lines that carry nothing: K1's to K2, K2's to the unit.
        pub(crate) cut: [bool; 2],
        replies: u32,
        /// The line time each line used, ms.
        busy: [u64; 2],
    }

    impl Tree {
        pub(crate) fn new() -> Tree {
            let mut config = Config::DEFAULT;
            config.zones[0].set_unit(Path::from_hops(&[1, 1]).unwrap());
            let unit = bench().device;
            let mut ports = [vec![Port::Coordinator(ChildPoller::new(1))], vec![Port::of::<1>(PortMode::RoomUnit)]];
            ports.iter_mut().flatten().for_each(|port| port.look(true));
            Tree {
                k: vec![Coordinator::new(&BOARD, config), Coordinator::new(&BOARD, mapped())],
                ports,
                unit,
                wire: [None, None],
                now: 0,
                booted: 0,
                unit_booted: 0,
                unit_restarts: 0,
                lose: 0,
                cut: [false; 2],
                replies: 0,
                busy: [0; 2],
            }
        }

        /// One millisecond.
        fn step(&mut self) {
            let now = self.now;
            if now.is_multiple_of(1_000) {
                self.unit.advance(u32::try_from(now.saturating_sub(self.unit_booted) / 1_000).unwrap());
            }
            let tick = now.is_multiple_of(1_000);
            for i in [1, 0] {
                // On this board's clock.
                let now = if i == 0 { now } else { now - self.booted };
                if let Some((_, reply)) = self.wire[i].take_if(|(at, _)| *at <= now) {
                    let reply = reply.as_deref().map(adu).ok_or(crate::poll::Failure::Timeout);
                    match &mut self.ports[i][0] {
                        Port::RoomUnit(unit) => drop(unit.reply(now, reply)),
                        Port::Coordinator(child) => drop(child.reply(now, reply)),
                        _ => unreachable!(),
                    }
                }
                let news = self.ports[i][0].take_news() || self.k[i].has_news();
                if news || tick {
                    self.k[i].advance(now, &mut self.ports[i]);
                }
                if self.wire[i].is_some() || self.ports[i][0].due_ms() > now {
                    continue;
                }
                let mut req = [0u8; MAX_ADU];
                let n = match &mut self.ports[i][0] {
                    Port::RoomUnit(unit) => {
                        let k = &self.k[i];
                        unit.set_wall(now, k.clock().wall(now, &k.config().house.time_zone()));
                        unit.request(now, &mut req).map(|(_, n)| n)
                    }
                    Port::Coordinator(child) => child.request(now, &mut req).map(|(_, n)| n),
                    _ => unreachable!(),
                };
                let Some(n) = n else { continue };
                if self.cut[i] || (i == 1 && self.now < self.unit_booted) {
                    self.wire[i] = Some((now + 100, None));
                    continue;
                }
                let reply = if i == 0 {
                    let (below, bank) = (&self.ports[1], &mut self.k[1]);
                    bus(&mut bank.bank(below, now - self.booted), &req[..n])
                } else {
                    let reply = bus(&mut self.unit, &req[..n]);
                    self.unit.heard();
                    if self.unit.take_command() == Some(Command::Reboot) {
                        self.restart_unit();
                        self.unit_booted += UNIT_START_MS;
                        self.unit_restarts += 1;
                    }
                    reply
                };
                self.replies += 1;
                let lost = self.lose != 0 && self.replies.is_multiple_of(self.lose);
                let bytes = n + if lost { 0 } else { reply.len() };
                let took = bytes as u64 * 1_042 / 1_000 + if lost { 100 } else { 12 };
                self.busy[i] += took;
                self.wire[i] = Some((now + took, (!lost).then_some(reply)));
            }
            self.now += 1;
        }

        /// Run until `done`, at most 60 s: how long it took, ms.
        pub(crate) fn until(&mut self, done: impl Fn(&Tree) -> bool) -> u64 {
            let from = self.now;
            while !done(self) {
                assert!(self.now < from + 60_000, "never");
                self.step();
            }
            self.now - from
        }

        pub(crate) fn run(&mut self, ms: u64) {
            let to = self.now + ms;
            while self.now < to {
                self.step();
            }
        }

        /// The setpoint in effect on the unit, as K1 shows it.
        fn shown(&self) -> Option<u16> {
            let unit = Path::from_hops(&[1, 1]).unwrap();
            tree::at(&self.ports[0], unit).and_then(|u| u.word(ru::SETPOINT_EFFECTIVE.addr))
        }

        pub(crate) fn turn(&mut self, to: i16) {
            self.unit.keep_local(DeciCelsius(to));
        }

        /// The ring turned while a hold runs: its temperature, to its end.
        pub(crate) fn turn_held(&mut self, to: i16) {
            let left = self.unit.setpoint().remaining_s();
            assert_ne!(left, 0, "a hold runs");
            self.unit.apply_local_hold(DeciCelsius(to), left);
        }

        /// K1 restarts with what it has stored.
        pub(crate) fn restart_root(&mut self, stored: &Config) {
            self.k[0] = Coordinator::new(&BOARD, *stored);
            self.ports[0] = vec![Port::Coordinator(ChildPoller::new(1))];
            self.ports[0][0].look(true);
            self.wire[0] = None;
        }

        /// K2 restarts with what it has stored, without the time.
        pub(crate) fn restart_child(&mut self, stored: &Config) {
            self.booted = self.now;
            self.k[1] = Coordinator::new(&BOARD, *stored);
            self.ports[1] = vec![Port::of::<1>(PortMode::RoomUnit)];
            self.ports[1][0].look(true);
            self.wire[1] = None;
        }

        /// The unit restarts as it was made.
        fn restart_unit(&mut self) {
            self.unit_booted = self.now;
            self.unit = bench().device;
        }

        fn worst(&mut self, change: impl Fn(&mut Tree, i16), done: impl Fn(&Tree, i16) -> bool + Copy) -> u64 {
            (0..40i16)
                .map(|i| {
                    // At every phase of the seconds and the looks.
                    self.run(3_037);
                    let value = if i % 2 == 0 { 215 } else { 225 };
                    change(self, value);
                    self.until(|t| done(t, value))
                })
                .max()
                .unwrap()
        }
    }

    #[test]
    fn a_change_goes_down_and_up_two_levels_without_waiting_for_the_seconds() {
        let mut t = Tree::new();
        t.run(20_000);
        let on_unit = |t: &Tree, v: i16| t.unit.setpoint().effective() == DeciCelsius(v);
        let set = t.worst(|t, v| assert!(t.k[0].command(&t.ports[0], 0, ZoneCommand::Set(DeciCelsius(v)))), on_unit);
        let normal = t.worst(|t, v| assert!(t.k[0].set_normal(0, DeciCelsius(v), By::Bus)), on_unit);
        let shown = t.worst(Tree::turn, |t, v| t.shown() == Some(v.cast_unsigned()));
        let taken = t.worst(Tree::turn, |t, v| t.k[0].config().zones[0].normal == DeciCelsius(v));
        std::println!("worst: set {set}, normal {normal}, shown {shown}, taken {taken} ms");
        assert!(set <= 1_000 && normal <= 1_500, "down: {set}, {normal} ms");
        assert!(shown <= 1_800 && taken <= 1_800, "up: {shown}, {taken} ms");

        // At rest the lines stay mostly free.
        let before = t.busy;
        t.run(60_000);
        let used = [0, 1].map(|i| (t.busy[i] - before[i]) / 600);
        std::println!("the lines at rest: {used:?} %");
        assert!(used.iter().all(|&pct| pct < 35), "{used:?} %");
    }

    /// A parent that took a level from its child wrote the levels back,
    /// with the value it had just read: a second turn between its read and
    /// that write was undone on the child and on the unit.
    #[test]
    fn a_second_turn_soon_after_the_first_stands() {
        let mut undone = std::vec::Vec::new();
        for delay in (0..2_000u64).step_by(20) {
            let mut t = Tree::new();
            let level = |t: &Tree, i: usize| t.k[i].config().zones[0].others[0].map(|value| value.0);
            let mut bank = t.k[0].bank(&t.ports[0], 0);
            write(&mut bank, co::UTC_TIME.addr, &[0x32B3, 0xDA30]).unwrap();
            write(&mut bank, LEVEL_1, &[210]).unwrap();
            write(&mut bank, WEEK + 18, &[0x1000]).unwrap();
            t.run(20_000);
            t.turn(195);
            t.run(delay);
            t.turn(190);
            t.run(30_000);
            let got = (level(&t, 0), level(&t, 1), t.unit.setpoint().baseline().0);
            if got != (Some(190), Some(190), 190) {
                undone.push((delay, got));
            }
        }
        assert!(undone.is_empty(), "{undone:?}");
    }

    #[test]
    fn a_levels_temperature_goes_up_from_the_wall_and_down_from_above_and_which_levels_is_the_parents() {
        let mut t = Tree::new();
        let first = Level::new(1).unwrap();
        let level = |t: &Tree, i: usize, n: usize| t.k[i].config().zones[0].others[n].map(|value| value.0);
        let by = |t: &Tree, i: usize| t.k[i].config().zones[0].changed.of(first).by;
        // Tuesday 15.12.2026, 12:00 CET; in that half hour level 1, 21.0 °C.
        let mut bank = t.k[0].bank(&t.ports[0], 0);
        write(&mut bank, co::UTC_TIME.addr, &[0x32B3, 0xDA30]).unwrap();
        write(&mut bank, LEVEL_1, &[210]).unwrap();
        write(&mut bank, WEEK + 18, &[0x1000]).unwrap();
        t.run(20_000);
        assert_eq!(t.unit.setpoint().effective(), DeciCelsius(210), "level 1 on the unit, two hops down");

        // A turn of the ring: level 1's temperature, on both.
        t.turn(195);
        let took = t.until(|t| level(t, 0, 0) == Some(195));
        assert!(took <= 1_800, "up: {took} ms");
        assert_eq!((by(&t, 0), by(&t, 1)), (By::Wall, By::Wall), "at the wall, as each of them saw it");
        assert!(t.k[0].config().zones[0].changed.of(first).at_utc_s.is_some());
        t.run(5_000);
        assert_eq!((level(&t, 0, 0), level(&t, 1, 0)), (Some(195), Some(195)));
        assert_eq!(t.unit.setpoint().baseline(), DeciCelsius(195), "and not sent back");
        let normal = [0, 1].map(|i| t.k[i].config().zones[0].normal);
        assert_eq!(normal, [DeciCelsius(200); 2], "Normal is not touched");

        // From the admin page: the level in force, on its way down as the zone's levels.
        assert!(t.k[0].set_in_force(&t.ports[0], 0, DeciCelsius(225), By::Page));
        let took = t.until(|t| t.unit.setpoint().effective() == DeciCelsius(225));
        assert!(took <= 1_500, "down: {took} ms");
        t.run(5_000);
        assert_eq!((level(&t, 0, 0), level(&t, 1, 0)), (Some(225), Some(225)));
        assert_eq!((by(&t, 0), by(&t, 1)), (By::Page, By::Bus), "only the root knows the page from the bus");
        assert_eq!(t.unit.setpoint().baseline(), DeciCelsius(225));

        // A level only the child has is taken out of use there.
        write(&mut t.k[1].bank(&t.ports[1], t.now), LEVEL_1 + 2, &[190]).unwrap();
        t.until(|t| level(t, 1, 2).is_none());
        assert_eq!(level(&t, 0, 2), None);

        // The parent restarts, and what it stored is older than the wall's
        // last word: where both have the level, the child's is taken.
        t.turn(205);
        t.until(|t| level(t, 1, 0) == Some(205));
        let mut stale = *t.k[0].config();
        stale.zones[0].others[0] = Some(DeciCelsius(225));
        stale.zones[0].others[1] = Some(DeciCelsius(180));
        t.restart_root(&stale);
        t.until(|t| level(t, 0, 0) == Some(205) && level(t, 1, 1) == Some(180));
        t.run(5_000);
        assert_eq!([level(&t, 0, 0), level(&t, 1, 0)], [Some(205); 2], "the wall's");
        assert_eq!([level(&t, 0, 1), level(&t, 1, 1)], [Some(180); 2], "one only the parent has goes down");
        assert_eq!(t.unit.setpoint().baseline(), DeciCelsius(205));

        // A level removed above leaves below, and its half hours are Normal's.
        assert!(t.k[0].set_week(0, &Zone::DEFAULT.others, &Week::NORMAL, By::Page));
        t.until(|t| level(t, 1, 0).is_none() && t.unit.setpoint().baseline() == DeciCelsius(200));
        t.run(5_000);
        assert_eq!((level(&t, 0, 0), by(&t, 0), by(&t, 1)), (None, By::Unknown, By::Unknown), "and is not taken back");
    }

    // Bench, 20.12.2026: the root showed a zone regulated on K2 at 22.5 °C
    // while its unit read 22.2 °C: a temperature alone never went up.
    #[test]
    fn a_zones_temperature_reaches_the_root_when_only_it_changed() {
        let mut t = Tree::new();
        t.run(20_000);
        let at_root = |t: &Tree| t.k[0].zone_entry(&t.ports[0], 0).map(|e| e[2].cast_signed());
        assert_eq!(at_root(&t), Some(2137));
        let closed = t.k[1].regulator.zone(0).unwrap().flags;
        let readings = crate::room_unit::Readings { temp_air: Some(2160), humidity: Some(4550), ..Default::default() };
        t.unit.update_readings(readings);
        let took = t.until(|t| at_root(t) == Some(2160));
        std::println!("up in {took} ms");
        assert!(took <= 3_000, "{took} ms");
        assert_eq!(t.k[1].regulator.zone(0).unwrap().flags, closed, "nothing but the temperature changed");
    }

    #[test]
    fn changes_arrive_on_a_bad_line_too_and_a_dead_one_is_asked_no_more_often() {
        let mut t = Tree::new();
        t.run(20_000);
        t.lose = 7;
        let on_unit = |t: &Tree, v: i16| t.unit.setpoint().effective() == DeciCelsius(v);
        t.worst(|t, v| assert!(t.k[0].set_normal(0, DeciCelsius(v), By::Bus)), on_unit);
        t.worst(Tree::turn, |t, v| t.k[0].config().zones[0].normal == DeciCelsius(v));
        assert!(!t.ports[0][0].is_stale() && !t.ports[1][0].is_stale());

        t.lose = 1;
        let took = t.until(|t| t.ports[0][0].is_stale());
        // The first may be cut short late in its second.
        assert!((1_100..5_000).contains(&took), "stale after three polls: {took} ms");
        let before = t.replies;
        t.k[0].set_normal(0, DeciCelsius(190), By::Bus);
        t.run(10_000);
        assert!(t.replies - before <= 2 * 2 * 11, "a retry a second on each line: {}", t.replies - before);
        t.lose = 0;
        t.until(|t| t.unit.setpoint().effective() == DeciCelsius(190));
    }

    #[test]
    fn a_zones_unit_comes_up_where_the_parent_knew_nothing_and_goes_down_from_then_on() {
        let path = |hops: &[u8]| Path::from_hops(hops).unwrap();
        let unit_of = |k: &Coordinator| (k.config().zones[0].unit, k.config().zones[0].unit_set());
        // K2's zone 0 is its port 1's unit; K1, which has K2 on its port 1,
        // knows nothing yet.
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let mut k2_ports = vec![Port::of::<1>(PortMode::RoomUnit), Port::of::<1>(PortMode::RoomUnit)];
        let mut k1 = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut k1_ports = vec![Port::Coordinator(ChildPoller::new(1))];
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (0, 10_000, 0));
        assert_eq!(unit_of(&k1), (path(&[1, 1]), true), "learnt from K2, through K1's port 1");
        assert!(k1.take_changes().zone(0), "and stored");

        // The tool, on K1: zone 0's unit is K2's port 2 now.
        let [hi, lo] = path(&[1, 2]).to_words();
        write(&mut k1.bank(&[], 10_000), co::ZONE_UNIT.addr, &[hi, lo]).unwrap();
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (10_000, 20_000, 0));
        assert_eq!(unit_of(&k2), (path(&[2]), true));
        assert_eq!(k2.config().zone_on(2), Some(0), "K2 regulates zone 0 on port 2");

        // K2 replaced by a blank board: K1 restores it.
        let mut k2 = Coordinator::new(&BOARD, Config::DEFAULT);
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (20_000, 35_000, 20_000));
        assert_eq!(unit_of(&k2), (path(&[2]), true), "restored");

        // Cleared on K1, set to none: K2 lets go of it.
        write(&mut k1.bank(&[], 35_000), co::ZONE_UNIT.addr, &[0, 0]).unwrap();
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (35_000, 45_000, 20_000));
        assert_eq!(k2.config().zone_on(2), None);
        assert_eq!(unit_of(&k1), (Path::HERE, true), "and K1 does not learn it back");
    }

    /// Run a chain of coordinators, each the child on its parent's port 1,
    /// from `from` to `to`, all booted at 0.
    fn run_chain(chain: &mut [(Coordinator, Vec<Port>)], from: u64, to: u64) {
        run_chain_booted(chain, from, to, 0);
    }

    /// The same, the last of them, which has no child, booted at `booted`.
    fn run_chain_booted(chain: &mut [(Coordinator, Vec<Port>)], from: u64, to: u64, booted: u64) {
        let (mut now, mut next_second) = (from, from);
        let mut req = [0u8; MAX_ADU];
        let last = chain.len() - 1;
        while now <= to {
            if now >= next_second {
                for (i, (k, ports)) in chain.iter_mut().enumerate() {
                    k.advance(if i == last { now - booted } else { now }, ports);
                }
                next_second += 1_000;
            }
            let mut due = next_second;
            for i in 0..chain.len() - 1 {
                let (upper, lower) = chain.split_at_mut(i + 1);
                let Port::Coordinator(child) = &mut upper[i].1[0] else { unreachable!() };
                if child.due_ms() <= now
                    && let Some((_, n)) = child.request(now, &mut req)
                {
                    let (k, ports) = &mut lower[0];
                    let reply = bus(&mut k.bank(ports, now), &req[..n]);
                    child.reply(now + 30, Ok(adu(&reply)));
                }
                due = due.min(child.due_ms());
            }
            now = due.max(now + 30);
        }
    }

    #[test]
    fn a_unit_joining_two_coordinators_down_shows_at_the_root() {
        let unit = || {
            let mut b = bench();
            b.run_until(1_500);
            Port::RoomUnit(b.poller)
        };
        for joins in [0, 1] {
            let mut chain = vec![
                (Coordinator::new(&BOARD, Config::DEFAULT), vec![Port::Coordinator(ChildPoller::new(1))]),
                (Coordinator::new(&BOARD, Config::DEFAULT), vec![Port::Coordinator(ChildPoller::new(1))]),
                (
                    Coordinator::new(&BOARD, mapped()),
                    vec![Port::of::<1>(PortMode::RoomUnit), Port::of::<1>(PortMode::RoomUnit)],
                ),
            ];
            chain[2].1[1 - joins] = unit();
            run_chain(&mut chain, 0, 34_000);
            assert_eq!(tree::held(&chain[0].1, 34_000).count(), 3, "K1, K2 and its unit");
            chain[2].1[joins] = unit();
            run_chain(&mut chain, 34_000, 70_000);
            assert_eq!(tree::held(&chain[0].1, 70_000).count(), 4, "and the one that joined port {}", joins + 1);
        }
    }

    #[test]
    fn the_root_puts_a_unit_in_a_zone_two_coordinators_down_hop_by_hop() {
        let coordinator = || Coordinator::new(&BOARD, Config::DEFAULT);
        let mut chain = vec![
            (coordinator(), vec![Port::Coordinator(ChildPoller::new(1))]),
            (coordinator(), vec![Port::Coordinator(ChildPoller::new(1))]),
            (coordinator(), vec![Port::of::<1>(PortMode::RoomUnit)]),
        ];
        let unit = Path::from_hops(&[1, 1, 1]).unwrap();
        let (root, _) = &mut chain[0];
        let mut bank = root.bank(&[], 0);
        write(&mut bank, co::ZONE.addr, &[4]).unwrap();
        write(&mut bank, co::ZONE_UNIT.addr, &unit.to_words()).unwrap();
        run_chain(&mut chain, 0, 30_000);
        assert_eq!(chain[1].0.config().zones[4].unit, unit.rest(), "K2 holds it without K1's hop");
        assert_eq!(chain[2].0.config().zone_on(1), Some(4), "K3 regulates zone 4 on its port 1");
        let (k3, ports) = &mut chain[2];
        let mut bank = k3.bank(ports, 30_000);
        assert_eq!(read(&mut bank, co::PORT_1_ZONE.addr, 1).unwrap(), [4]);
    }

    #[test]
    fn the_root_puts_a_zones_actuators_on_a_board_two_coordinators_down_and_restores_a_replaced_one() {
        let coordinator = || Coordinator::new(&BOARD, Config::DEFAULT);
        let mut chain = vec![
            (coordinator(), vec![Port::Coordinator(ChildPoller::new(1))]),
            (coordinator(), vec![Port::Coordinator(ChildPoller::new(1))]),
            (coordinator(), vec![]),
        ];
        // Zone 7, a bathroom with no room unit: channels 0 and 2 of K3, 0
        // normally open and 2 normally closed, 38.0 m on 0 and 20.5 m on 2.
        let board = Path::from_hops(&[1, 1]).unwrap();
        let [hi, lo] = board.to_words();
        let (root, _) = &mut chain[0];
        let mut bank = root.bank(&[], 0);
        write(&mut bank, co::ZONE.addr, &[7]).unwrap();
        write(&mut bank, co::ZONE_BOARD.addr, &[hi, lo, 0, 0b101, 0, 0b100]).unwrap();
        write(&mut bank, co::ZONE_LENGTH_0.addr, &[380, 0, 205]).unwrap();
        write(&mut bank, co::ZONE_CHANNELS_NO.addr, &[0, 0b001]).unwrap();
        run_chain(&mut chain, 0, 30_000);
        let held = |k: &Coordinator| k.config().zones[7].actuators;
        let mut lengths_dm = [0; CHANNELS];
        (lengths_dm[0], lengths_dm[2]) = (380, 205);
        let at = |hops: &[u8]| Actuators {
            board: Path::from_hops(hops).unwrap(),
            channels: 0b101,
            nc: 0b100,
            no: 0b001,
            lengths_dm,
        };
        assert_eq!(held(&chain[1].0), at(&[1]), "K2 holds it without K1's hop");
        assert_eq!(held(&chain[2].0), at(&[]), "K3's own channels");
        assert_eq!((chain[2].0.config().channel_zone(0), chain[2].0.config().channel_zone(2)), (Some(7), Some(7)));
        assert_eq!(chain[1].0.config().channel_zone(0), None, "not K2's");

        // K3 replaced by a blank board: restored from above.
        chain[2].0 = coordinator();
        run_chain(&mut chain, 30_000, 60_000);
        assert_eq!(held(&chain[2].0), at(&[]), "restored");

        // Channel 0 made as the house's are, and normally open again:
        // nothing but `no` changes, and each goes all the way down.
        for (no, from) in [(0, 60_000), (0b001, 90_000)] {
            let (root, _) = &mut chain[0];
            write(&mut root.bank(&[], from), co::ZONE_CHANNELS_NO.addr, &[0, no]).unwrap();
            run_chain(&mut chain, from, from + 30_000);
            assert_eq!(held(&chain[2].0), Actuators { no: no.into(), ..at(&[]) });
        }

        // Moved to K2's own channel 5: K3 lets go of it.
        let [hi, lo] = Path::from_hops(&[1]).unwrap().to_words();
        let (root, _) = &mut chain[0];
        write(&mut root.bank(&[], 120_000), co::ZONE_BOARD.addr, &[hi, lo, 0, 1 << 5, 0, 0]).unwrap();
        run_chain(&mut chain, 120_000, 150_000);
        assert_eq!(chain[1].0.config().channel_zone(5), Some(7));
        assert_eq!(chain[2].0.config().zones[7].actuators, Actuators::NONE);
        assert_eq!(chain[2].0.config().channel_zone(0), None);
        assert_eq!(chain[1].0.config().zones[7].actuators.lengths_dm, [0; CHANNELS], "K3's lengths are not K2's");

        // Channel 5's length, then the channel given to zone 9: its length
        // goes with it, on K2 as on the root.
        let (root, _) = &mut chain[0];
        let mut bank = root.bank(&[], 150_000);
        write(&mut bank, co::ZONE_LENGTH_0.addr + 5, &[610]).unwrap();
        write(&mut bank, co::ZONE.addr, &[9]).unwrap();
        write(&mut bank, co::ZONE_BOARD.addr, &[hi, lo, 0, 1 << 5, 0, 0]).unwrap();
        run_chain(&mut chain, 150_000, 180_000);
        for (k, _) in &chain[..2] {
            let [had, has] = [7, 9].map(|z| k.config().zones[z].actuators);
            assert_eq!((had.channels, had.lengths_dm), (0, [0; CHANNELS]));
            assert_eq!((has.channels, has.lengths_dm[5], has.length_dm()), (1 << 5, 610, 610));
        }
        assert_eq!(chain[0].0.down_pending(&chain[0].1, 180_000), 0, "nothing left on its way");
    }

    #[test]
    fn a_child_that_knows_no_lengths_still_gets_the_rest_of_a_zone() {
        // One of a build before them: a gap, which refuses a write.
        let mut k2 = Stubborn {
            k: Coordinator::new(&BOARD, Config::DEFAULT).into(),
            at: co::ZONE_LENGTH_0.addr,
            refuse: Some(Exception::IllegalDataAddress),
            writes: 0,
        };
        let mut config = Config::DEFAULT;
        let zone = &mut config.zones[7];
        zone.name = Name::of("Bath").unwrap();
        zone.others[0] = Some(DeciCelsius(150));
        zone.week.set(5, Level::new(1).unwrap());
        let mut actuators = Actuators { board: Path::from_hops(&[1]).unwrap(), channels: 1, ..Actuators::NONE };
        actuators.lengths_dm[0] = 380;
        zone.set_actuators(actuators);
        let week = (zone.others, zone.week);
        let mut k1 = Coordinator::new(&BOARD, config);
        let mut ports = vec![Port::Coordinator(ChildPoller::new(1))];
        for second in 0..20 {
            k1.advance(second * 1_000, &mut ports);
            let Port::Coordinator(child) = &mut ports[0] else { unreachable!() };
            run_stubborn(child, &mut k2, (second * 1_000, second * 1_000 + 900));
        }
        let held = &k2.k.get_mut().config().zones[7];
        assert_eq!((held.actuators.channels, held.name.as_str(), (held.others, held.week)), (1, "Bath", week));
        assert_eq!(k2.writes, 1, "not asked again");
    }

    /// A command for `reg` of the board at `hops`, as its registers.
    fn board_command(hops: &[u8], reg: &Reg, value: u16) -> [u16; 4] {
        BoardSetting::of(Path::from_hops(hops).unwrap(), reg.addr, value).unwrap().registers()
    }

    /// Three coordinators, each on its parent's port 1; the lower two
    /// answer their parent on port 3.
    fn chain_of_boards() -> Vec<(Coordinator, Vec<Port>)> {
        let mut below = Config::DEFAULT;
        below.ports.modes[2] = PortMode::UplinkSlave;
        below.ports.set = Set::NONE.with(2);
        vec![
            (Coordinator::new(&BOARD, Config::DEFAULT), vec![Port::Coordinator(ChildPoller::new(1))]),
            (Coordinator::new(&BOARD, below), vec![Port::Coordinator(ChildPoller::new(1))]),
            (Coordinator::new(&BOARD, below), vec![]),
        ]
    }

    #[test]
    fn a_boards_own_settings_are_set_from_the_root_two_coordinators_down() {
        let mut chain = chain_of_boards();
        run_chain(&mut chain, 0, 30_000);
        let (root, ports) = &mut chain[0];
        let mut bank = root.bank(ports, 30_000);
        write(&mut bank, co::BOARD_PATH.addr, &board_command(&[1, 1], &co::MIN_OPEN_LENGTH, 305)).unwrap();
        write(&mut bank, co::BOARD_PATH.addr, &board_command(&[1, 1], &co::PORT_2_MODE, 1)).unwrap();
        write(&mut bank, co::BOARD_PATH.addr, &board_command(&[1], &co::MIN_OPEN_LENGTH, 120)).unwrap();
        let pending = |chain: &[(Coordinator, Vec<Port>)], now| chain[0].0.down_pending(&chain[0].1, now);
        assert_eq!(pending(&chain, 30_000), down_pending::BOARD);
        run_chain(&mut chain, 30_000, 45_000);
        assert_eq!(pending(&chain, 45_000), 0, "all the way down");
        let own = |i: usize| (chain[i].0.config().manifold, chain[i].0.config().ports.mode(2));
        assert_eq!(own(2), (Manifold { min_open_dm: 305, set: Set::NONE.with(0) }, PortMode::RoomUnit));
        assert_eq!(own(1).0.min_open_dm, 120);
        assert_eq!(own(0), (Manifold::DEFAULT, PortMode::Unconfigured), "the root's own as they were");
        // The root sees them, with what each port can take.
        let shown = |hops: &[u8]| {
            let node = tree::at(&chain[0].1, Path::from_hops(hops).unwrap()).unwrap();
            Shown::from_words(core::array::from_fn(|i| node.word(Shown::FIRST + u16::try_from(i).unwrap()).unwrap()))
        };
        assert_eq!(shown(&[1, 1]), chain[2].0.board_shown());
        assert_eq!((shown(&[1, 1]).min_open_dm, shown(&[1]).min_open_dm), (305, 120));
        assert_eq!(shown(&[1]).ports_of(PortMode::UplinkSlave), 0b100);

        // Reset to the default, from the page's side.
        let (root, ports) = &mut chain[0];
        let reset = [Ok((&co::MIN_OPEN_LENGTH, u32::from(na::U16)))];
        root.set_board(ports, Path::from_hops(&[1, 1]).unwrap(), reset.into_iter()).unwrap();
        run_chain(&mut chain, 45_000, 60_000);
        assert_eq!(chain[2].0.config().manifold, Manifold::DEFAULT);
    }

    /// A manifold whose least open pipe length was set to 30.5 m.
    const SET_305: Manifold = Manifold { min_open_dm: 305, set: Set::NONE.with(0) };

    fn set_length(chain: &mut [(Coordinator, Vec<Port>)], hops: &[u8], length: u16) {
        let (root, ports) = &mut chain[0];
        let settings = [Ok((&co::MIN_OPEN_LENGTH, length.into()))];
        root.set_board(ports, Path::from_hops(hops).unwrap(), settings.into_iter()).unwrap();
    }

    #[test]
    fn a_replaced_board_gets_the_least_open_length_of_its_place() {
        let mut chain = chain_of_boards();
        run_chain(&mut chain, 0, 30_000);
        set_length(&mut chain, &[1, 1], 305);
        set_length(&mut chain, &[1], 120);
        run_chain(&mut chain, 30_000, 45_000);
        assert!(chain[0].0.take_changes().own() && chain[1].0.take_changes().own(), "stored above it too");
        // K3 replaced by a blank board; the root has restarted since.
        chain[2].0 = chain_of_boards().pop().unwrap().0;
        chain[0].0 = Coordinator::new(&BOARD, *chain[0].0.config());
        run_chain_booted(&mut chain, 45_000, 75_000, 45_000);
        assert_eq!(chain[2].0.config().manifold, SET_305, "restored");
        assert_eq!(chain[0].0.down_pending(&chain[0].1, 75_000), 0);
        // K2 replaced: its own from the root, and what it is to keep for K3
        // from K3 itself.
        chain[1] = chain_of_boards().remove(1);
        run_chain_booted(&mut chain, 75_000, 120_000, 45_000);
        assert_eq!(chain[1].0.config().manifold.min_open_dm, 120);
        assert_eq!(chain[1].0.config().lengths.of(Path::from_hops(&[1]).unwrap()), Some(305));
        // Reset at the root: reset below, and not taken back from there.
        set_length(&mut chain, &[1, 1], na::U16);
        run_chain_booted(&mut chain, 120_000, 180_000, 45_000);
        assert_eq!(chain[2].0.config().manifold, Manifold::DEFAULT);
        assert!((0..3).all(|i| chain[i].0.take_changes().own()));
        run_chain_booted(&mut chain, 180_000, 260_000, 45_000);
        assert!((0..3).all(|i| !chain[i].0.take_changes().own()), "it settles");
    }

    #[test]
    fn a_root_new_to_the_house_learns_the_lengths_and_the_highest_one_wins() {
        let k3 = Path::from_hops(&[1, 1]).unwrap();
        let mut chain = chain_of_boards();
        let mut config = *chain[2].0.config();
        config.manifold = SET_305;
        chain[2].0 = Coordinator::new(&BOARD, config);
        run_chain(&mut chain, 0, 40_000);
        assert_eq!(chain[0].0.config().lengths.of(k3), Some(305));
        assert_eq!(chain[0].0.config().lengths.of(Path::from_hops(&[1]).unwrap()), None, "none set there: not known");
        // K2 comes from elsewhere, and keeps another for its port 1.
        let mut brought = *chain[1].0.config();
        brought.lengths = crate::lengths::Lengths::NONE;
        let mut keeping = Keeping::NEW;
        keeping.give(&mut brought.lengths, Path::from_hops(&[1]).unwrap(), 70).unwrap();
        chain[1].0 = Coordinator::new(&BOARD, brought);
        run_chain(&mut chain, 40_000, 160_000);
        assert_eq!(chain[2].0.config().manifold, SET_305);
        assert_eq!(chain[1].0.config().lengths.of(Path::from_hops(&[1]).unwrap()), Some(305));
        assert_eq!(chain[0].0.config().lengths.of(k3), Some(305));
    }

    /// Safe mode's defaults are nobody's settings, and it takes none.
    #[test]
    fn a_board_in_safe_mode_is_written_no_length_until_it_is_out_of_it() {
        let mut chain = chain_of_boards();
        run_chain(&mut chain, 0, 30_000);
        set_length(&mut chain, &[1, 1], 305);
        run_chain(&mut chain, 30_000, 45_000);
        let blank = || chain_of_boards().pop().unwrap().0;
        chain[2].0 = blank();
        chain[2].0.set_condition(Condition::SafeMode, true);
        run_chain_booted(&mut chain, 45_000, 120_000, 45_000);
        assert_eq!(chain[2].0.config().manifold, Manifold::DEFAULT);
        assert_eq!(chain[0].0.config().lengths.of(Path::from_hops(&[1, 1]).unwrap()), Some(305));
        chain[2].0 = blank();
        run_chain_booted(&mut chain, 120_000, 150_000, 120_000);
        assert_eq!(chain[2].0.config().manifold, SET_305);
    }

    /// A write to the name page: the coordinator at `hops`, and `name`.
    fn named(hops: &[u8], name: &str) -> Vec<u16> {
        let name = Name::of(name).unwrap();
        let path = Path::from_hops(hops).unwrap().to_words();
        path.into_iter().chain((0..NAME_REGISTERS).map(|n| name.word(n))).collect()
    }

    #[test]
    fn a_coordinators_name_is_kept_by_its_place_and_a_replaced_board_gets_it() {
        let mut chain = chain_of_boards();
        run_chain(&mut chain, 0, 30_000);
        let (root, ports) = &mut chain[0];
        let mut bank = root.bank(ports, 30_000);
        write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[], "Cellar")).unwrap();
        write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[1], "Downstairs")).unwrap();
        write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[1, 1], "Poddasze")).unwrap();
        // The page shows the one chosen.
        assert_eq!(read(&mut bank, co::BOARD_NAME_PATH.addr, 14).unwrap(), named(&[1, 1], "Poddasze"));
        write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[1], "")[..2]).unwrap();
        assert_eq!(read(&mut bank, BOARD_NAME, 12).unwrap(), named(&[1], "Downstairs")[2..]);
        let pending = |chain: &[(Coordinator, Vec<Port>)], now| chain[0].0.down_pending(&chain[0].1, now);
        assert_eq!(pending(&chain, 30_000), down_pending::BOARD);
        run_chain(&mut chain, 30_000, 45_000);
        assert_eq!(pending(&chain, 45_000), 0, "all the way down");
        let name = |i: usize, hops: &[u8]| chain[i].0.config().names.of(Path::from_hops(hops).unwrap());
        assert_eq!((name(0, &[]).as_str(), name(0, &[1, 1]).as_str()), ("Cellar", "Poddasze"));
        assert_eq!((name(1, &[]).as_str(), name(1, &[1]).as_str()), ("Downstairs", "Poddasze"));
        assert_eq!(name(2, &[]).as_str(), "Poddasze", "its own");

        // K3 replaced by a blank board, which starts then: it gets the
        // name of its place.
        chain[2].0 = chain_of_boards().pop().unwrap().0;
        run_chain_booted(&mut chain, 45_000, 75_000, 45_000);
        assert_eq!(chain[2].0.config().names.own.as_str(), "Poddasze", "restored");

        // Taken away at the root, by the name alone for the one chosen: gone
        // below too.
        let (root, ports) = &mut chain[0];
        let mut bank = root.bank(ports, 75_000);
        write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[1, 1], "")[..2]).unwrap();
        write(&mut bank, BOARD_NAME, &[0; NAME_REGISTERS]).unwrap();
        run_chain_booted(&mut chain, 75_000, 90_000, 45_000);
        assert!(chain[2].0.config().names.own.is_empty(), "K3 has none");
        assert_eq!(chain[1].0.config().names.own.as_str(), "Downstairs", "K2 keeps its own");
        assert_eq!(chain[0].0.down_pending(&chain[0].1, 90_000), 0);
    }

    /// The review of 24.12.2026: a board moved to a place without a name
    /// kept the name it brought, and passed the names below it on.
    #[test]
    fn a_board_moved_takes_the_names_of_its_new_place_and_keeps_none_it_brought() {
        let mut chain = chain_of_boards();
        let mut brought = *chain[1].0.config();
        brought.names.set(Path::HERE, Name::of("Old place").unwrap()).unwrap();
        brought.names.set(Path::from_hops(&[1]).unwrap(), Name::of("Old child").unwrap()).unwrap();
        brought.names.set(Path::from_hops(&[2, 1]).unwrap(), Name::of("Old other").unwrap()).unwrap();
        chain[1].0 = Coordinator::new(&BOARD, brought);
        let mut below = *chain[2].0.config();
        below.names.set(Path::HERE, Name::of("Old child").unwrap()).unwrap();
        chain[2].0 = Coordinator::new(&BOARD, below);
        let (root, ports) = &mut chain[0];
        write(&mut root.bank(ports, 0), co::BOARD_NAME_PATH.addr, &named(&[1, 1], "Loft")).unwrap();
        run_chain(&mut chain, 0, 30_000);
        let kept = |i: usize| chain[i].0.config().names;
        assert_eq!(kept(1), crate::names::Names { own: Name::EMPTY, ..kept(1) });
        let below: Vec<_> = kept(1).below.iter().map(|(_, path, name)| (path, name)).collect();
        assert_eq!(below, [(Path::from_hops(&[1]).unwrap(), Name::of("Loft").unwrap())]);
        assert_eq!(kept(2), crate::names::Names { own: Name::of("Loft").unwrap(), ..crate::names::Names::DEFAULT });
        assert_eq!(chain[0].0.down_pending(&chain[0].1, 30_000), 0);
        assert!(chain[1].0.take_changes().own() && chain[2].0.take_changes().own(), "stored");
        // The same names again cost no record.
        run_chain_booted(&mut chain, 30_000, 60_000, 30_000);
        assert!(!chain[1].0.take_changes().own() && !chain[2].0.take_changes().own());
    }

    /// The second review of 24.12.2026: a coordinator that forgot one name
    /// at its parent's `end` made its child forget all of them.
    #[test]
    fn a_name_forgotten_at_a_rounds_end_takes_no_other_along() {
        let mut chain = chain_of_boards();
        let (root, ports) = &mut chain[0];
        let mut bank = root.bank(ports, 0);
        write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[1, 1], "Keep")).unwrap();
        write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[1, 2], "Gone")).unwrap();
        run_chain(&mut chain, 0, 30_000);
        // The root's parent names all but one.
        let (root, ports) = &mut chain[0];
        let mut bank = root.bank(ports, 30_000);
        write(&mut bank, co::BOARD_NAMES_SYNC.addr, &[NamesSync::Begin.raw()]).unwrap();
        write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[1, 1], "Keep")).unwrap();
        write(&mut bank, co::BOARD_NAMES_SYNC.addr, &[NamesSync::End.raw()]).unwrap();
        assert_eq!(exception(write(&mut bank, co::BOARD_NAMES_SYNC.addr, &[3])), Exception::IllegalDataValue);
        run_chain(&mut chain, 30_000, 60_000);
        let below = |i: usize| chain[i].0.config().names.below.iter().map(|(_, p, n)| (p, n)).collect::<Vec<_>>();
        let keep = Name::of("Keep").unwrap();
        assert_eq!(below(0), [(Path::from_hops(&[1, 1]).unwrap(), keep)]);
        assert_eq!(below(1), [(Path::from_hops(&[1]).unwrap(), keep)]);
        assert_eq!(chain[2].0.config().names.own, keep);
        assert_eq!(chain[0].0.down_pending(&chain[0].1, 60_000), 0);
    }

    #[test]
    fn a_name_is_written_whole_for_a_place_this_board_can_have() {
        let mut k = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut bank = k.bank(&[], 0);
        let past = u8::try_from(BOARD.ports.len() + 1).unwrap();
        assert_eq!(
            exception(write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[past], "x"))),
            Exception::IllegalDataValue
        );
        assert_eq!(exception(write(&mut bank, BOARD_NAME, &[0x4142])), Exception::IllegalDataValue, "a part of it");
        assert_eq!(exception(write(&mut bank, BOARD_NAME - 1, &[0; 13])), Exception::IllegalDataValue, "half a path");
        assert_eq!(exception(write(&mut bank, co::BOARD_VALUE.addr, &[0; 3])), Exception::IllegalDataValue);
        let mut bad = named(&[1], "x");
        bad[2] = 0x0041;
        assert_eq!(exception(write(&mut bank, co::BOARD_NAME_PATH.addr, &bad)), Exception::IllegalDataValue, "no text");
        for n in 0..crate::names::BOARDS {
            let hops = [1, u8::try_from(n % 15 + 1).unwrap(), u8::try_from(n / 15 + 1).unwrap()];
            write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&hops, "x")).unwrap();
        }
        let full = write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[2], "x"));
        assert_eq!(exception(full), Exception::ServerDeviceBusy, "no room for a seventeenth");
        assert_eq!(read(&mut bank, co::BOARD_NAME_PATH.addr, 2).unwrap(), named(&[1, 1, 2], "")[..2], "as last chosen");
        assert!(k.take_changes().own(), "stored in its own region");
    }

    /// On the bench (24.12.2026, release 0.196) the root took a name for
    /// its child's room unit, and passed it down.
    #[test]
    fn a_room_units_place_takes_no_name() {
        let mut b = crate::poll::tests::bench();
        b.run_until(1_500);
        let mut k = Coordinator::new(&BOARD, Config::DEFAULT);
        with_port(&mut b, |ports| {
            let mut bank = k.bank(ports, 1_500);
            let refused = write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[1], "x"));
            assert_eq!(exception(refused), Exception::IllegalDataValue);
            write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[1], "")).unwrap();
            write(&mut bank, co::BOARD_NAME_PATH.addr, &named(&[2], "x")).unwrap();
        });
        assert!(k.config().names.of(Path::from_hops(&[1]).unwrap()).is_empty());
    }

    #[test]
    fn a_boards_setting_is_refused_where_it_cannot_be_held() {
        let mut chain = chain_of_boards();
        run_chain(&mut chain, 0, 30_000);
        let refused = |chain: &mut [(Coordinator, Vec<Port>)], i: usize, values: &[u16]| {
            let (k, ports) = &mut chain[i];
            exception(write(&mut k.bank(ports, 30_000), co::BOARD_PATH.addr, values))
        };
        let (value, path) = (Exception::IllegalDataValue, Exception::GatewayPathUnavailable);
        let min_open = board_command(&[1, 1], &co::MIN_OPEN_LENGTH, 305);
        assert_eq!(refused(&mut chain, 0, &min_open[..2]), value, "a part of a command");
        assert_eq!(refused(&mut chain, 0, &[0, 0x11, co::LANGUAGE.addr, 1]), value, "not a board's own");
        assert_eq!(refused(&mut chain, 0, &board_command(&[2], &co::MIN_OPEN_LENGTH, 305)), path);
        assert_eq!(refused(&mut chain, 0, &board_command(&[1, 1, 1], &co::MIN_OPEN_LENGTH, 305)), path);
        // The line it comes by, at the root and at the board itself.
        for (i, hops) in [(0, &[1, 1][..]), (1, &[1]), (2, &[])] {
            assert_eq!(refused(&mut chain, i, &board_command(hops, &co::PORT_3_MODE, 1)), value);
            assert_eq!(refused(&mut chain, i, &board_command(hops, &co::PORT_1_MODE, 2)), value);
        }
        assert_eq!(chain[0].0.down_pending(&chain[0].1, 30_000), 0, "nothing left on its way");
        // All of them or none.
        let (root, ports) = &mut chain[0];
        let two = [Ok((&co::MIN_OPEN_LENGTH, 100)), Ok((&co::PORT_3_MODE, 1))];
        assert_eq!(root.set_board(ports, Path::from_hops(&[1]).unwrap(), two.into_iter()), Err(value));
        assert_eq!(root.set_board(ports, Path::HERE, two.into_iter()), Err(value));
        assert_eq!((root.down_pending(ports, 30_000), root.config().manifold), (0, Manifold::DEFAULT));
        // Review, 21.12.2026: a port the root's board does not have was taken and marked as set.
        let missing = [Ok((&co::PORT_9_MODE, 0))];
        assert_eq!(root.set_board(ports, Path::HERE, missing.into_iter()), Err(value));
        assert_eq!(root.config().ports, Ports::DEFAULT);
        // Its own ports have no uplink to keep: the page does not come by them.
        root.set_board(ports, Path::HERE, [Ok((&co::PORT_3_MODE, 2))].into_iter()).unwrap();
    }

    #[test]
    fn a_room_units_calibration_goes_down_from_the_root_and_is_read_back() {
        let mut t = Tree::new();
        t.run(20_000);
        let unit = Path::from_hops(&[1, 1]).unwrap();
        let offset = BoardSetting::of(unit, ru::CAL_TEMP_OFFSET.addr, (-35i16).cast_unsigned()).unwrap();
        write(&mut t.k[0].bank(&t.ports[0], t.now), co::BOARD_PATH.addr, &offset.registers()).unwrap();
        assert_eq!(t.k[0].down_pending(&t.ports[0], t.now), down_pending::BOARD);
        let took = t.until(|t| t.unit.image().cal_temp_offset == -35);
        assert!(took <= 1_500, "{took} ms");
        t.until(|t| t.k[0].down_pending(&t.ports[0], t.now) == 0);
        // From the page's side; the root's copy shows it with K2's next sweep.
        let humidity = [Ok((&ru::CAL_RH_OFFSET, 150))];
        t.k[0].set_board(&t.ports[0], unit, humidity.into_iter()).unwrap();
        let shown = |t: &Tree, reg: &Reg| tree::at(&t.ports[0], unit).and_then(|u| u.word(reg.addr));
        t.until(|t| shown(t, &ru::CAL_RH_OFFSET) == Some(150));
        assert_eq!(shown(&t, &ru::CAL_TEMP_OFFSET), Some((-35i16).cast_unsigned()));

        // Each kind of board takes its own, and only that.
        let now = t.now;
        let mut refused =
            |values: &[u16]| exception(write(&mut t.k[0].bank(&t.ports[0], now), co::BOARD_PATH.addr, values));
        let value = Exception::IllegalDataValue;
        assert_eq!(refused(&board_command(&[1, 1], &co::PORT_1_MODE, 1)), value, "a room unit has no ports");
        assert_eq!(refused(&board_command(&[1], &ru::CAL_TEMP_OFFSET, 10)), value, "a coordinator no sensors");
        assert_eq!(refused(&board_command(&[], &ru::CAL_TEMP_OFFSET, 10)), value);
        assert_eq!(refused(&board_command(&[1, 2], &ru::CAL_TEMP_OFFSET, 10)), Exception::GatewayPathUnavailable);
        let own = [Ok((&ru::CAL_TEMP_OFFSET, 10))];
        assert_eq!(t.k[0].set_board(&t.ports[0], Path::HERE, own.into_iter()), Err(value));
        assert_eq!(t.k[0].down_pending(&t.ports[0], t.now), 0, "nothing left on its way");
    }

    #[test]
    fn valves_are_tested_from_the_root_on_the_board_that_has_them() {
        use heatbus_registers::enums::Valve;
        let mut t = Tree::new();
        let k2 = Path::from_hops(&[1]).unwrap();
        // Zone 5's loops are on K2's channels 2 and 3.
        let board = Actuators { board: k2, channels: 0b1100, ..Actuators::NONE };
        t.k[0].config.zones[5].set_actuators(board);
        let start_s = 900_000_000;
        let until = |s: u64| u64::from(start_s) + s;
        let last = ValveTest::new(Tested::Channel(BOARD.channels - 1), true, until(600));
        t.run(1_000);
        let own = BoardSetting::test(Path::HERE, ValveTest::new(Tested::Channel(0), true, until(600)));
        assert_eq!(t.k[0].board_command(&t.ports[0], own, 0), Err(Exception::ServerDeviceFailure), "no clock");
        t.k[0].clock_mut().set(t.now, start_s);
        t.run(20_000);
        // Even where every other reply is lost on the way.
        t.lose = 2;
        t.k[0].board_command(&t.ports[0], BoardSetting::test(k2, last), 0).unwrap();
        let took = t.until(|t| t.k[1].outputs().valve(BOARD.channels - 1) == Valve::Open);
        assert!(took <= 5_000, "{took} ms");
        assert_eq!(t.k[0].outputs().test(), None, "K2's channel, not the root's");
        let shown = |t: &Tree| {
            let k2 = tree::at(&t.ports[0], k2)?;
            ValveTest::from_words([k2.word(co::VALVE_TEST.addr)?, k2.word(co::VALVE_TEST_UNTIL.addr)?])?
        };
        t.lose = 0;
        let took = t.until(|t| shown(t) == last);
        assert!(took <= 3_000, "the root sees it with the child's next cycle: {took} ms");
        // A whole zone in its place.
        let zone = ValveTest::new(Tested::Zone(5), false, until(3600));
        t.k[0].board_command(&t.ports[0], BoardSetting::test(k2, zone), 0).unwrap();
        t.until(|t| [2, 3].map(|ch| t.k[1].outputs().valve(ch)) == [Valve::Closed; 2]);
        t.until(|t| shown(t) == zone);
        t.k[0].board_command(&t.ports[0], BoardSetting::test(k2, None), 0).unwrap();
        t.until(|t| t.k[1].outputs().valve(2) == Valve::Open);
        t.until(|t| shown(t).is_none());

        // The board's own, by the command's registers; none it lacks.
        let mut bank = t.k[0].bank(&t.ports[0], t.now);
        write(&mut bank, own.start(), &own.registers()).unwrap();
        assert_eq!(read(&mut bank, co::VALVE_TEST.addr, 2).unwrap()[0], 0x0101);
        assert_eq!(exception(write(&mut bank, own.start(), &own.registers()[..3])), Exception::IllegalDataValue);
        assert!(write(&mut bank, co::VALVE_TEST.addr, &[0x0101]).is_err(), "only by the command");
        let refused = |t: &mut Tree, board: Path, tested: Tested, s: u64| {
            let test = BoardSetting::test(board, ValveTest::new(tested, true, until(s)));
            t.k[0].board_command(&t.ports[0], test, 0)
        };
        for board in [Path::HERE, k2, Path::from_hops(&[1, 1]).unwrap()] {
            let missing = refused(&mut t, board, Tested::Channel(BOARD.channels), 600);
            assert_eq!(missing, Err(Exception::IllegalDataValue));
        }
        assert_eq!(refused(&mut t, Path::HERE, Tested::Zone(5), 600), Err(Exception::IllegalDataValue), "on K2");
        assert_eq!(refused(&mut t, k2, Tested::Zone(6), 600), Err(Exception::IllegalDataValue), "no loops");
        assert_eq!(refused(&mut t, Path::HERE, Tested::Channel(0), 0), Err(Exception::IllegalDataValue), "over");
    }

    #[test]
    fn a_restart_from_the_root_restarts_that_device_once() {
        let mut t = Tree::new();
        t.run(20_000);
        let restart = |hops: &[u8]| BoardSetting::restart(Path::from_hops(hops).unwrap());
        // Even where every other reply is lost on the way.
        t.lose = 2;
        t.k[0].board_command(&t.ports[0], restart(&[1, 1]), 0).unwrap();
        let mut restarts = [0; 2];
        let mut count = |t: &mut Tree, ms: u64| {
            for _ in 0..ms {
                t.step();
                let taken = [t.k[0].take_command(), t.k[1].take_command()];
                for (n, command) in restarts.iter_mut().zip(taken) {
                    *n += u32::from(command == Some(Command::Reboot));
                }
            }
            (restarts, t.unit_restarts)
        };
        assert_eq!(count(&mut t, 20_000), ([0, 0], 1), "the room unit, and nothing else");
        t.lose = 0;
        t.run(20_000);
        t.k[0].board_command(&t.ports[0], restart(&[1]), 0).unwrap();
        assert_eq!(count(&mut t, 20_000), ([0, 1], 1), "K2");
        // The root itself, from its page or from the bus.
        t.k[0].board_command(&t.ports[0], restart(&[]), 0).unwrap();
        assert_eq!(t.k[0].take_command(), Some(Command::Reboot));
        write(&mut t.k[0].bank(&t.ports[0], t.now), co::BOARD_PATH.addr, &restart(&[]).registers()).unwrap();
        assert_eq!(t.k[0].take_command(), Some(Command::Reboot));
        assert_eq!(t.k[0].down_pending(&t.ports[0], t.now), 0);
    }

    #[test]
    fn the_root_knows_when_each_device_started_and_how_many_of_its_polls_failed() {
        let mut t = Tree::new();
        t.run(25_000);
        let at = |hops: &[u8]| Path::from_hops(hops).unwrap();
        let started = |t: &Tree, hops: &[u8]| tree::at(&t.ports[0], at(hops)).and_then(Node::started_s);
        // All three began at 0; a read tells a start late, never early: the
        // unit's by up to K2's 30 s between two full reads of it.
        for (hops, late) in [(&[][..], 0), (&[1], 2), (&[1, 1], 30)] {
            assert!(started(&t, hops).is_some_and(|s| (0..=late).contains(&s)), "{hops:?}: {:?}", started(&t, hops));
        }
        let first = started(&t, &[1, 1]);
        let failed = |t: &Tree, hops: &[u8]| tree::failed_polls(&t.ports[0], at(hops));
        assert_eq!((failed(&t, &[]), failed(&t, &[1]), failed(&t, &[1, 1])), (None, Some(0), Some(0)));
        // Both lines lose everything for a while: polls fail on each.
        t.lose = 1;
        t.run(1_800);
        t.lose = 0;
        t.run(25_000);
        let (k1s, k2s) = (t.ports[0][0].failed_polls().unwrap(), t.ports[1][0].failed_polls().unwrap());
        assert!(k1s > 0 && k2s > 0, "{k1s}, {k2s}");
        assert_eq!((failed(&t, &[1]), failed(&t, &[1, 1])), (Some(k1s), Some(k2s)), "K2's own count, as K1 mirrors it");
        let word = read(&mut t.k[1].bank(&t.ports[1], t.now), co::FAILED_POLLS_1_2.addr, 8).unwrap();
        assert_eq!(word, [u16::from(k2s), 0, 0, 0, 0, 0, 0, 0], "port 1's in the low byte");
        // The same start after it all, or a nearer one: no restart was seen.
        assert!(started(&t, &[1, 1]).is_some_and(|s| s >= 0) && started(&t, &[1, 1]) <= first);
    }

    /// The review of a device's page left it open (24.12.2026): within 45 s
    /// of the start before, a restart below a child was not seen.
    #[test]
    fn every_restart_below_a_child_is_seen_once() {
        let mut t = Tree::new();
        let unit = Path::from_hops(&[1, 1]).unwrap();
        let seen = |t: &Tree| tree::restarts(&t.ports[0], unit);
        let started = |t: &Tree| tree::at(&t.ports[0], unit).and_then(Node::started_s).unwrap();
        t.run(50_000);
        assert_eq!((seen(&t), tree::restarts(&t.ports[0], Path::HERE)), (Some(0), None));
        // Young, then soon after the start before, then after minutes, then
        // after hours.
        for (n, wait_ms) in [(1, 0), (2, 6_000), (3, 13_000), (4, 200_000), (5, 7_000), (6, 4_000_000)] {
            t.run(wait_ms);
            t.restart_unit();
            let at_s = i32::try_from(t.now / 1_000).unwrap();
            let took = t.until(|t| seen(t) == Some(n));
            // K2 reads the unit in full every 30 s, and at once after it was
            // lost or its counter moved.
            assert!(took <= 34_000, "restart {n} after {took} ms");
            t.run(1_500);
            assert!((at_s - 1..=at_s + 4).contains(&started(&t)), "restart {n} at {at_s}: {}", started(&t));
        }
        t.run(120_000);
        assert_eq!(seen(&t), Some(6), "each once");
        // K2 restarts, and says nothing of its unit's before: no restart of it.
        let stored = *t.k[1].config();
        t.restart_child(&stored);
        t.run(90_000);
        assert_eq!((seen(&t), t.ports[0][0].restarts()), (Some(6), Some(1)));
        t.restart_unit();
        t.until(|t| seen(t) == Some(7));
    }

    /// The unit starts with the change counter it had, as nothing of it
    /// changed since its last start: only its uptime tells, which its
    /// coordinator reads every 30 s (bench, 0.270: 29 s).
    #[test]
    fn a_restart_asked_from_above_is_seen_within_seconds() {
        let mut t = Tree::new();
        let unit = Path::from_hops(&[1, 1]).unwrap();
        t.run(50_000);
        for (n, lose) in [(1, 0), (2, 0), (3, 0), (4, 7), (5, 7)] {
            t.lose = lose;
            let (root, ports) = (&mut t.k[0], &t.ports[0]);
            root.set_board(ports, unit, [Ok((&co::CMD, u32::from(Command::Reboot.raw())))].into_iter()).unwrap();
            let took = t.until(|t| tree::restarts(&t.ports[0], unit) == Some(n));
            assert!(took <= 8_000, "restart {n} after {took} ms");
            t.run(3_000);
        }
    }

    /// A mode that came down hours after it was asked for would be a
    /// surprise to whoever rewired the port meanwhile. The least open pipe
    /// length is the place's, and goes down once the board is back.
    #[test]
    fn a_mode_for_a_board_that_went_silent_is_dropped_and_its_length_kept() {
        let mut chain = chain_of_boards();
        run_chain(&mut chain, 0, 30_000);
        let (root, ports) = &mut chain[0];
        let settings = || [Ok((&co::MIN_OPEN_LENGTH, 305)), Ok((&co::PORT_2_MODE, 1))].into_iter();
        let board = Path::from_hops(&[1]).unwrap();
        root.set_board(ports, board, settings()).unwrap();
        // K2 does not answer: asked in vain until it counts as silent.
        let mut req = [0u8; MAX_ADU];
        let mut now = 30_000;
        while !ports[0].is_stale() {
            root.advance(now, ports);
            let Port::Coordinator(child) = &mut ports[0] else { unreachable!() };
            now = child.due_ms().max(now + 30);
            if child.request(now, &mut req).is_some() {
                child.reply(now + 200, Err(crate::poll::Failure::Timeout));
            }
        }
        assert_eq!(root.down_pending(ports, now), 0);
        assert_eq!(root.set_board(ports, board, settings()), Err(Exception::GatewayPathUnavailable));
        run_chain(&mut chain, now, now + 30_000);
        assert!(!chain[0].1[0].is_stale(), "it is back");
        assert_eq!(chain[1].0.config().ports.mode(2), PortMode::Unconfigured);
        assert_eq!(chain[1].0.config().manifold, SET_305);
    }

    #[test]
    fn the_roots_time_travels_down_landing_on_its_seconds_and_is_kept_there() {
        use crate::poll::child::{CLOCK_LEAD_MS, CLOCK_SYNC_MS};
        let coordinator = || Coordinator::new(&BOARD, Config::DEFAULT);
        let mut chain = vec![
            (coordinator(), vec![Port::Coordinator(ChildPoller::new(1))]),
            (coordinator(), vec![Port::Coordinator(ChildPoller::new(1))]),
            (coordinator(), vec![]),
        ];
        // How far each coordinator's clock is ahead of the root's at `now`.
        let ahead = |chain: &[(Coordinator, Vec<Port>)], now: u64| -> Vec<i64> {
            let root = i64::try_from(chain[0].0.clock().utc_ms(now).unwrap()).unwrap();
            chain[1..]
                .iter()
                .map(|(k, _)| k.clock().utc_ms(now).map_or(i64::MAX, |ms| i64::try_from(ms).unwrap() - root))
                .collect()
        };
        // The root's clock is set 1.4 s after its boot, as its parent would
        // set it: its seconds tick 0.4 s into the platform's.
        write(&mut chain[0].0.bank(&[], 1_400), co::UTC_TIME.addr, &[0x3000, 0x0000]).unwrap();
        run_chain(&mut chain, 1_400, 5_000);
        // The simulated wire takes no time, where the real one takes the
        // lead: each hop is ahead by the lead, which on the wire is the
        // frame's own time.
        let lead = i64::try_from(CLOCK_LEAD_MS).unwrap();
        assert_eq!(ahead(&chain, 5_000), [lead, 2 * lead], "the time lands on the parent's tick, hop by hop");

        // K2's clock wanders (its RTC drifts): corrected at the next sync.
        let utc_s = u32::try_from(chain[1].0.clock().utc_ms(5_000).unwrap() / 1_000).unwrap();
        chain[1].0.clock_mut().set(5_000, utc_s + 3);
        run_chain(&mut chain, 5_000, 60_000);
        assert!(ahead(&chain, 60_000)[0] > 1_000, "kept until the next sync");
        run_chain(&mut chain, 60_000, CLOCK_SYNC_MS + 10_000);
        assert_eq!(ahead(&chain, CLOCK_SYNC_MS + 10_000), [lead, 2 * lead]);

        // The root's clock is set anew: down at once.
        let t = CLOCK_SYNC_MS + 10_000;
        chain[0].0.clock_mut().set(t, 0x3100_0000);
        run_chain(&mut chain, t, t + 5_000);
        assert_eq!(ahead(&chain, t + 5_000), [lead, 2 * lead], "a jump goes down at once");

        // K3 loses its time (the simulation keeps its uptime, so not as a
        // restart): its hot block shows the clock unset, and it is written
        // again once the last write is 30 s old.
        let t = t + 5_000;
        chain[2].0 = coordinator();
        run_chain(&mut chain, t, t + 20_000);
        assert_eq!(ahead(&chain, t + 20_000)[1], i64::MAX);
        run_chain(&mut chain, t + 20_000, t + 30_000);
        assert_eq!(ahead(&chain, t + 30_000), [lead, 2 * lead], "a child that lost its time gets it again");
    }

    #[test]
    fn down_pending_holds_until_the_bottom_of_the_tree_holds_the_change() {
        let coordinator = || Coordinator::new(&BOARD, Config::DEFAULT);
        let mut chain = vec![
            (coordinator(), vec![Port::Coordinator(ChildPoller::new(1))]),
            (coordinator(), vec![Port::Coordinator(ChildPoller::new(1))]),
            (coordinator(), vec![Port::of::<1>(PortMode::RoomUnit)]),
        ];
        let unit = Path::from_hops(&[1, 1, 1]).unwrap();
        write(&mut chain[0].0.bank(&[], 0), co::ZONE.addr, &[4]).unwrap();
        write(&mut chain[0].0.bank(&[], 0), co::ZONE_UNIT.addr, &unit.to_words()).unwrap();
        run_chain(&mut chain, 0, 30_000);
        let pending = |chain: &mut [(Coordinator, Vec<Port>)], now| {
            let (root, ports) = &mut chain[0];
            read(&mut root.bank(ports, now), co::DOWN_PENDING.addr, 1).unwrap()[0]
        };
        assert_eq!(pending(&mut chain, 30_000), 0, "settled");

        // The house's accent and zone 4's maximum, changed at the root.
        let blue = Accent::Blue.raw();
        let (root, ports) = &mut chain[0];
        write(&mut root.bank(ports, 30_000), co::ACCENT.addr, &[blue]).unwrap();
        write(&mut root.bank(ports, 30_000), co::ZONE.addr, &[4, 50, 240]).unwrap();
        let held = |chain: &[(Coordinator, Vec<Port>)]| {
            let k3 = chain[2].0.config();
            (k3.house.appearance.accent.raw() == blue, k3.zones[4].policy.max == DeciCelsius(240))
        };
        assert_eq!(pending(&mut chain, 30_000), down_pending::HOUSE | down_pending::ZONES, "raised at once");
        let mut t = 30_000;
        while pending(&mut chain, t) != 0 {
            let bits = pending(&mut chain, t);
            let (house, zones) = held(&chain);
            assert!(bits & down_pending::HOUSE != 0 || house, "house clear at {t} ms before K3 held it");
            assert!(bits & down_pending::ZONES != 0 || zones, "zones clear at {t} ms before K3 held it");
            assert!(t < 60_000, "still pending at {t} ms: {bits:#b}");
            run_chain(&mut chain, t, t + 100);
            t += 100;
        }
        assert_eq!(held(&chain), (true, true), "clear only once K3 holds both");
    }

    #[test]
    fn a_zone_below_a_child_takes_the_parents_configuration_and_normal_flows_both_ways() {
        let mut b = bench();
        b.run_until(1_500);
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let mut k2_ports = vec![Port::RoomUnit(b.poller)];
        let normal_on = |k: &mut Coordinator| k.config().zones[0].normal.0.cast_unsigned();
        // Normal's temperature set on K2 before K1 knew it: the regulating
        // coordinator's wins.
        write(&mut k2.bank(&[], 0), co::ZONE.addr, &[0, 160, 260, 120]).unwrap();
        write(&mut k2.bank(&[], 0), co::CONDENSATION_GUARD.addr, &[1, 50]).unwrap();
        write(&mut k2.bank(&[], 0), co::NORMAL_SETPOINT.addr, &[205]).unwrap();
        let across = write(&mut k2.bank(&[], 0), co::ZONE.addr, &[0, 160, 260, 120, 0, 1, 50]);
        assert_eq!(exception(across), Exception::IllegalDataAddress, "0x0104, where ∞'s switch was, is a gap");
        let mut k1 = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut bank = k1.bank(&[], 0);
        write(&mut bank, co::ZONE.addr, &[0, 170, 240]).unwrap();
        write(&mut bank, co::WALL_MIN.addr, &[190, 220]).unwrap();
        let salon = Name::of("Salon").unwrap();
        write(&mut bank, NAME, &core::array::from_fn::<u16, NAME_REGISTERS, _>(|n| salon.word(n))).unwrap();
        // Level 1 at 21.0 °C, on Monday 10:00–10:30.
        let mut week = [0; WEEK_LEN as usize];
        (week[0], week[usize::from(OTHERS) + 5]) = (210, 0x1000);
        write(&mut bank, LEVEL_1, &week).unwrap();
        let mut k1_ports = vec![Port::Coordinator(ChildPoller::new(1))];
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (0, 8_000, 0));

        let (one, two) = (&k1.config().zones[0], &k2.config().zones[0]);
        assert_eq!(
            (two.policy, two.name, two.others, two.week),
            (one.policy, one.name, one.others, one.week),
            "K1's configuration on K2"
        );
        assert_eq!((two.others[0], two.week.level(20)), (Some(DeciCelsius(210)), Level::new(1).unwrap()));
        assert_eq!(two.set, one.set, "K2's own settings reset, as K1 has not set them");
        assert_eq!(one.normal, DeciCelsius(205), "K2's normal temperature came up");
        assert!(one.normal_set());
        let Port::Coordinator(child) = &k1_ports[0] else { unreachable!() };
        let writes = child.counters().writes;

        // Nothing differs: nothing more is written.
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (8_000, 30_000, 0));
        let Port::Coordinator(child) = &k1_ports[0] else { unreachable!() };
        assert_eq!(child.counters().writes, writes);

        // Changed on K1 (the admin panel, HA): it goes down.
        write(&mut k1.bank(&[], 30_000), co::NORMAL_SETPOINT.addr, &[215]).unwrap();
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (30_000, 35_000, 0));
        assert_eq!(normal_on(&mut k2), 215);

        // The guard's limit too, and its reset.
        for (from, word, held) in [(35_000, 240, 240), (40_000, na::I16.cast_unsigned(), 220)] {
            write(&mut k1.bank(&[], from), co::CONDENSATION_MAX.addr, &[word]).unwrap();
            run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (from, from + 5_000, 0));
            assert_eq!(k2.config().zones[0].condensation_max, DeciCelsius(held));
        }

        // Changed on K2 (at the wall, its week being of one level): it comes up.
        assert!(k2.set_normal(0, DeciCelsius(190), By::Bus));
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (45_000, 50_000, 0));
        assert_eq!(k1.config().zones[0].normal, DeciCelsius(190));
        assert_eq!(normal_on(&mut k2), 190, "and stays");

        // K2 is replaced by a fresh one: K1 restores it, its setpoint included.
        let mut k2 = Coordinator::new(&BOARD, mapped());
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (50_000, 60_000, 50_000));
        let (one, two) = (&k1.config().zones[0], &k2.config().zones[0]);
        assert_eq!(
            (two.policy, two.name, two.others, two.week, two.normal),
            (one.policy, one.name, one.others, one.week, DeciCelsius(190))
        );
    }

    #[test]
    fn the_second_of_two_quick_changes_to_a_zone_below_a_child_stands() {
        for gap_ms in (0..7_000).step_by(250) {
            let mut k2 = Coordinator::new(&BOARD, mapped());
            let mut k2_ports = vec![Port::of::<1>(PortMode::RoomUnit), Port::of::<1>(PortMode::RoomUnit)];
            let mut k1 = Coordinator::new(&BOARD, Config::DEFAULT);
            let mut k1_ports = vec![Port::Coordinator(ChildPoller::new(1))];
            let mut run = |k1: &mut Coordinator, k2: &mut Coordinator, from, to| {
                run_tree(k1, &mut k1_ports, k2, &mut k2_ports, (from, to, 0));
            };
            run(&mut k1, &mut k2, 0, 20_000);
            write(&mut k1.bank(&[], 20_000), co::NORMAL_SETPOINT.addr, &[210]).unwrap();
            let second = 20_000 + gap_ms;
            run(&mut k1, &mut k2, 20_001, second);
            write(&mut k1.bank(&[], second), co::ZONE.addr, &[0, 160]).unwrap();
            write(&mut k1.bank(&[], second), co::NORMAL_SETPOINT.addr, &[220]).unwrap();
            run(&mut k1, &mut k2, second + 1, second + 10_000);
            let (one, two) = (&k1.config().zones[0], &k2.config().zones[0]);
            assert_eq!((one.normal.0, two.normal.0), (220, 220), "{gap_ms} ms apart");
            assert_eq!(two.policy.min.0, 160, "{gap_ms} ms apart: not 30 s later");
        }
    }

    #[test]
    fn a_room_numbered_otherwise_below_takes_the_parents_number_and_settles() {
        // K2 regulates port 1's unit, with channel 0, as one zone; the
        // root has both in another.
        for (below, root) in [(3, 5), (5, 3)] {
            let (mut theirs, mut ours) = (Config::DEFAULT, Config::DEFAULT);
            let actuators = Actuators { channels: 1, ..Actuators::NONE };
            theirs.zones[below].set_unit(Path::from_hops(&[1]).unwrap());
            theirs.zones[below].set_actuators(actuators);
            ours.zones[root].set_unit(Path::from_hops(&[1, 1]).unwrap());
            ours.zones[root].set_actuators(Actuators { board: Path::from_hops(&[1]).unwrap(), ..actuators });
            let (mut k1, mut k2) = (Coordinator::new(&BOARD, ours), Coordinator::new(&BOARD, theirs));
            let mut k1_ports = vec![Port::Coordinator(ChildPoller::new(1))];
            let mut k2_ports = vec![Port::of::<1>(PortMode::RoomUnit)];
            run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (0, 60_000, 0));
            assert_eq!((k2.config().zone_on(1), k2.config().channel_zone(0)), (Some(root), Some(root)));
            assert!(k1.config().zones[below].unit.is_here(), "the root holds the unit once");
            let version = k2.config_version;
            run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (60_001, 180_000, 0));
            assert_eq!(k2.config_version, version, "and nothing is written any more");
        }
    }

    #[test]
    fn a_base_that_went_back_while_the_unit_was_silent_is_the_one_that_reaches_it() {
        use crate::poll::tests::Line;
        let mut b = bench();
        b.run_until(1_500);
        let mut c = Coordinator::new(&BOARD, mapped());
        with_port(&mut b, |ports| c.advance(1_500, ports));
        b.run_until(4_000);
        b.line = Line::Drop;
        b.run_until(9_000);
        for (t, value) in [(9_000, 230), (20_000, 200)] {
            b.run_until(t);
            with_port(&mut b, |ports| {
                let set = [0, SetpointCommand::Set.raw(), value];
                write(&mut c.bank(ports, t), co::COMMAND_ZONE.addr, &set).unwrap();
                c.advance(t, ports);
            });
        }
        b.line = Line::Good;
        for t in (21_000..40_000).step_by(1_000) {
            b.run_until(t);
            with_port(&mut b, |ports| c.advance(t, ports));
        }
        assert_eq!((setpoint(&b).0, c.config().zones[0].normal.0), (200, 200));
    }

    #[test]
    fn a_setpoint_command_for_a_zone_below_a_child_goes_down_to_the_coordinator_with_its_unit() {
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let mut k2_ports = vec![Port::of::<1>(PortMode::RoomUnit), Port::of::<1>(PortMode::RoomUnit)];
        let mut k1 = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut k1_ports = vec![Port::Coordinator(ChildPoller::new(1))];
        // Zone 5's unit is nowhere K1 knows: refused at once.
        let set = |k: u16, value: u16| [k, SetpointCommand::Set.raw(), value];
        let refused = write(&mut k1.bank(&k1_ports, 0), co::COMMAND_ZONE.addr, &set(5, 190));
        assert_eq!(exception(refused), Exception::GatewayPathUnavailable);
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (0, 10_000, 0));
        assert_eq!(k1.config().zones[0].unit, Path::from_hops(&[1, 1]).unwrap(), "learnt from K2");

        // Zone 0's unit is below K2: K1 takes the command and passes it on.
        // A set where the week is flat is Normal's temperature, kept by K2,
        // the coordinator with the unit, and come up to K1 from there.
        write(&mut k1.bank(&k1_ports, 10_000), co::COMMAND_ZONE.addr, &set(0, 190)).unwrap();
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (10_000, 20_000, 0));
        assert_eq!(k2.config().zones[0].normal, DeciCelsius(190), "carried out by K2");
        assert_eq!(k1.config().zones[0].normal, DeciCelsius(190), "and come up");
    }

    #[test]
    fn a_zones_settings_the_child_does_not_hold_are_reported_and_written_again_after_30_s() {
        use crate::poll::Event;
        use crate::poll::child::Kept;
        let mut k2 =
            Stubborn { k: Coordinator::new(&BOARD, mapped()).into(), at: child::PAGE_FIRST, refuse: None, writes: 0 };
        let mut k1 = Coordinator::new(&BOARD, Config::DEFAULT);
        write(&mut k1.bank(&[], 0), co::ZONE.addr, &[0, 170, 240]).unwrap();
        let mut ports = vec![Port::Coordinator(ChildPoller::new(1))];
        let (mut now, mut next_second, mut events) = (0, 0, Vec::new());
        let mut req = [0u8; MAX_ADU];
        while now <= 45_000 {
            if now >= next_second {
                k1.advance(now, &mut ports);
                k2.k.get_mut().advance(now, &mut []);
                next_second += 1_000;
            }
            let Port::Coordinator(child) = &mut ports[0] else { unreachable!() };
            if child.due_ms() <= now
                && let Some((_, n)) = child.request(now, &mut req)
            {
                now += 30;
                let reply = bus(&mut k2, &req[..n]);
                events.extend(child.reply(now, Ok(adu(&reply))));
                continue;
            }
            now = child.due_ms().min(next_second).max(now + 1);
        }
        let not_held = events.iter().filter(|e| **e == Event::ChildNotHeld(Kept::Zone(0))).count();
        assert_eq!((k2.writes, not_held), (2, 2), "written at once and 30 s later, each reported");
    }

    #[test]
    fn a_device_joining_below_the_child_is_listed_once_the_childs_inventory_moves() {
        let (mut one, mut two) = (bench(), bench());
        one.run_until(1_500);
        two.run_until(1_500);
        let mut k2 = Coordinator::new(&BOARD, mapped());
        let mut k2_ports = vec![
            Port::RoomUnit(core::mem::replace(&mut one.poller, RoomUnitPoller::new(1))),
            Port::RoomUnit(RoomUnitPoller::new(1)),
        ];
        let mut child = ChildPoller::new(1);
        run_child(&mut child, &mut k2, &k2_ports, (0, 1_200), false);
        assert_eq!(child.devices().count(), 1);
        let first_read = child.device(Path::from_hops(&[1]).unwrap()).unwrap().age_ms(0);

        // A unit appears on K2's port 2: K2's inventory moves within a second,
        // and K1's next sweep reads it.
        core::mem::swap(unit(&mut k2_ports[1]), &mut two.poller);
        run_child(&mut child, &mut k2, &k2_ports, (1_200, 12_500), false);
        let paths: Vec<u32> = child.devices().map(|d| d.path().raw()).collect();
        assert_eq!(paths, [0x1, 0x2], "in K2's order");
        assert_ne!(child.device(Path::from_hops(&[1]).unwrap()).unwrap().age_ms(0), first_read, "port 1's read again");
    }

    #[test]
    fn a_room_unit_on_a_coordinators_port_is_incompatible() {
        let mut b = bench();
        b.run_until(1_500);
        let mut child = ChildPoller::new(1);
        let mut req = [0u8; MAX_ADU];
        let (_, n) = child.request(0, &mut req).unwrap();
        let reply = bus(&mut b.device, &req[..n]);
        let event = child.reply(30, Ok(adu(&reply)));
        let Some(crate::poll::Event::Incompatible { device_type, .. }) = event else { panic!("{event:?}") };
        assert_eq!(device_type, DeviceType::RoomUnit.raw());
        assert!(child.is_incompatible() && child.own().is_none());
    }

    #[test]
    fn a_wrong_device_on_one_port_does_not_keep_the_others_zones_booting() {
        use heatbus_registers::bits::zone_flags;
        let mut b = bench();
        b.run_until(1_500);
        // A coordinator wired to port 2, set for a room unit.
        let mut other = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut wrong = RoomUnitPoller::new(1);
        let mut req = [0u8; MAX_ADU];
        let (_, n) = wrong.request(0, &mut req).unwrap();
        let reply = bus(&mut other.bank(&[], 0), &req[..n]);
        wrong.reply(30, Ok(adu(&reply)));
        assert!(wrong.is_incompatible());

        let mut c = Coordinator::new(&BOARD, mapped());
        let mut ports = vec![Port::RoomUnit(b.poller), Port::RoomUnit(wrong)];
        c.advance(1_500, &mut ports);
        let zone = c.regulator().zone(0).unwrap();
        assert_eq!(zone.flags & zone_flags::BOOT, 0, "zone 0 has its reading");
    }

    #[test]
    fn port_modes_are_set_where_the_board_can_take_them_and_one_uplink_at_most() {
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        assert_eq!(read(&mut bank, co::PORT_COUNT.addr, 5).unwrap(), [3, 0, 0, 0, 0], "3 ports, all listening");
        write(&mut bank, co::PORT_1_MODE.addr, &[PortMode::RoomUnit.raw()]).unwrap();
        let refused = |bank: &mut Bank<'_>, addr, mode: PortMode| exception(write(bank, addr, &[mode.raw()]));
        assert_eq!(refused(&mut bank, co::PORT_3_MODE.addr, PortMode::RoomUnit), Exception::IllegalDataValue);
        assert_eq!(
            refused(&mut bank, co::PORT_4_MODE.addr, PortMode::RoomUnit),
            Exception::IllegalDataValue,
            "no port 4"
        );
        assert_eq!(refused(&mut bank, co::PORT_2_MODE.addr, PortMode::UplinkSlave), Exception::IllegalDataValue);
        write(&mut bank, co::PORT_3_MODE.addr, &[PortMode::UplinkSlave.raw()]).unwrap();
        write(&mut bank, co::PORT_4_MODE.addr, &[PortMode::Unconfigured.raw()]).unwrap();
        assert_eq!(read(&mut bank, co::PORT_1_MODE.addr, 4).unwrap(), [1, 0, 2, 0]);
        let changes = c.take_changes();
        assert!(changes.own() && !changes.house());
        assert_eq!(c.config().ports.set, Set::NONE.with(0).with(2).with(3), "set, even to the default");
    }

    #[test]
    fn the_rollout_page_shows_what_the_rollout_waits_for_and_the_parent_can_pause_it() {
        use crate::update::rollout::View;
        use heatbus_registers::enums::{RolloutOutcome, RolloutState, UpdateError};
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut bank = c.bank(&[], 0);
        assert_eq!(read(&mut bank, co::ROLLOUT_STATE.addr, 8).unwrap(), [0, 0, 0, 0, 0, 0, na::U16, 0], "none carried");
        assert_eq!(read(&mut bank, co::ROLLOUT_GO.addr, 1).unwrap(), [0], "no go");
        let device = Path::from_hops(&[1]).unwrap();
        c.set_rollout(
            1,
            View {
                state: RolloutState::Sending,
                version: 0x0102,
                outcome: RolloutOutcome::Confirmed,
                device,
                progress_pct: Some(40),
                error: UpdateError::TrialPort,
                port_error: UpdateError::CutOff,
                failed: false,
            },
        );
        let mut bank = c.bank(&[], 0);
        let page = read(&mut bank, co::ROLLOUT_STATE.addr, 7).unwrap();
        assert_eq!(page, [RolloutState::Sending.raw(), 0x0102, 0, RolloutOutcome::Confirmed.raw(), 0, 1, 40]);
        // And in its own block, for the coordinator above: every port's.
        let own = read(&mut bank, co::ROLLOUTS_VERSION.addr, 13).unwrap();
        assert_eq!(own, [0x0102, 0, RolloutState::Sending.raw(), 0, 0, 0, 40, 0, 0, 0, 0, 0, 0]);
        assert_eq!(read(&mut bank, co::HOT_OWN_VERSION.addr, 1).unwrap(), [1], "the parent is told that it changed");
        let errors = read(&mut bank, co::ROLLOUTS_ERROR_1_8.addr, 4).unwrap();
        assert_eq!(errors, [0, UpdateError::CutOff.raw(), 0, 0]);
        write(&mut bank, co::ROLLOUT_PAUSE.addr, &[1]).unwrap();
        assert_eq!(exception(write(&mut bank, co::ROLLOUT_PAUSE.addr, &[2])), Exception::IllegalDataValue);
        assert_eq!(read(&mut bank, co::ROLLOUT_PAUSE.addr, 1).unwrap(), [1]);
        write(&mut bank, co::ROLLOUT_RETRY.addr, &[7, 0x0102]).unwrap();
        assert_eq!(read(&mut bank, co::ROLLOUT_RETRY.addr, 3).unwrap(), [7, 0x0102, UpdateError::TrialPort.raw()]);
        assert_eq!(read(&mut bank, co::HOT_ROLLOUT_PAUSE.addr, 3).unwrap(), [1, 7, 0x0102], "all in the hot block");
        assert!(c.rollout_paused());
        assert_eq!((c.rollout_retry(), c.rollout_go()), (7, 0x0102));
        assert!(c.take_changes().is_empty(), "not configuration: not stored");
    }

    #[test]
    fn the_rollout_page_shows_the_least_finished_port() {
        use crate::update::rollout::View;
        use heatbus_registers::enums::RolloutState;
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let view =
            |state, port| View { state, version: 0x0102, device: Path::from_hops(&[port]).unwrap(), ..View::NONE };
        let state = |c: &mut Coordinator| read(&mut c.bank(&[], 0), co::ROLLOUT_STATE.addr, 1).unwrap()[0];
        c.set_rollout(2, view(RolloutState::Sending, 2));
        // Port 1's task tells its own after port 2's, as each port runs.
        c.set_rollout(1, view(RolloutState::Done, 1));
        assert_eq!(state(&mut c), RolloutState::Sending.raw(), "port 2 still sends");
        assert_eq!(c.rollout().device, Path::from_hops(&[2]).unwrap());
        c.set_rollout(2, view(RolloutState::Done, 2));
        assert_eq!(state(&mut c), RolloutState::Done.raw(), "both done");
        c.set_rollout(1, View::NONE);
        assert_eq!(state(&mut c), RolloutState::Done.raw(), "a port without a device for it does not count");
        c.set_rollout(1, view(RolloutState::Halted, 1));
        c.set_rollout(2, view(RolloutState::Paused, 2));
        assert_eq!(state(&mut c), RolloutState::Halted.raw());
        c.set_rollout(99, view(RolloutState::Sending, 1));
        assert_eq!(state(&mut c), RolloutState::Halted.raw(), "no such port");
    }

    #[test]
    fn a_zones_unit_is_in_one_zone_and_each_ports_zone_is_its_view() {
        use crate::config::UNIT;
        let path = |hops: &[u8]| Path::from_hops(hops).unwrap().to_words();
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut bank = c.bank(&[], 0);
        assert_eq!(read(&mut bank, co::PORT_1_ZONE.addr, 2).unwrap(), [na::U16; 2], "none by default");
        assert_eq!(read(&mut bank, co::ZONE_UNIT.addr, 2).unwrap(), [0, 0]);
        let [hi, lo] = path(&[1]);
        write(&mut bank, co::ZONE.addr, &[4]).unwrap();
        write(&mut bank, co::ZONE_UNIT.addr, &[hi, lo]).unwrap();
        assert_eq!(read(&mut bank, co::PORT_1_ZONE.addr, 2).unwrap(), [4, na::U16], "port 1's zone, as a view");
        assert_eq!(exception(write(&mut bank, co::PORT_1_ZONE.addr, &[5])), Exception::IllegalDataAddress, "read-only");

        // Zone 9 takes the unit: zone 4 gives it up.
        let [hi, lo] = path(&[1]);
        write(&mut bank, co::ZONE.addr, &[9]).unwrap();
        write(&mut bank, co::ZONE_UNIT.addr, &[hi, lo]).unwrap();
        assert_eq!(read(&mut bank, co::PORT_1_ZONE.addr, 1).unwrap(), [9]);
        let zones = &c.config().zones;
        assert_eq!((zones[4].unit, zones[4].unit_set()), (Path::HERE, true), "none, set: it moved");
        assert_eq!(c.config().port_of(9), Some(1));
        let changes = c.take_changes();
        assert!(changes.zone(4) && changes.zone(9) && !changes.own());

        // Deeper: through port 2. Past the board's ports, or malformed: 03.
        let mut bank = c.bank(&[], 0);
        let [hi, lo] = path(&[2, 3]);
        write(&mut bank, co::ZONE_UNIT.addr, &[hi, lo]).unwrap();
        assert_eq!(read(&mut bank, co::PORT_1_ZONE.addr, 2).unwrap(), [na::U16; 2], "not on a port of its own");
        assert_eq!(c.config().port_of(9), None);
        let mut bank = c.bank(&[], 0);
        let [hi, lo] = path(&[4]);
        assert_eq!(exception(write(&mut bank, co::ZONE_UNIT.addr, &[hi, lo])), Exception::IllegalDataValue);
        assert_eq!(exception(write(&mut bank, co::ZONE_UNIT.addr, &[0, 0x0102])), Exception::IllegalDataValue);

        // A reset: none, and unset.
        write(&mut bank, co::ZONE_UNIT.addr, &[na::U16, na::U16]).unwrap();
        assert_eq!(read(&mut bank, co::ZONE_SET.addr, 1).unwrap()[0] & 1 << UNIT, 0);
        assert_eq!(c.config().zones[9].unit, Path::HERE);
    }

    #[test]
    fn a_zones_actuators_are_one_setting_checked_whole_and_its_channels_leave_other_zones() {
        use heatbus_registers::bits::zone_actuators_set;
        use heatbus_registers::enums::ActuatorType;
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::ZONE.addr, &[2]).unwrap();
        assert_eq!(read(&mut bank, co::ZONE_BOARD.addr, 40).unwrap(), [0; 40], "none, unset");

        // Channels 1 and 3 of this board, 3 the other type; 42.5 m on 3.
        write(&mut bank, co::ZONE_BOARD.addr, &[0, 0, 0, 0b1010, 0, 0b1000]).unwrap();
        let length = |ch: u16| co::ZONE_LENGTH_0.addr + ch;
        write(&mut bank, length(3), &[425]).unwrap();
        assert_eq!(read(&mut bank, length(0), 4).unwrap(), [0, 0, 0, 425]);
        for (ch, bad) in [(2, 425), (3, 10_001), (3, na::U16)] {
            assert_eq!(exception(write(&mut bank, length(ch), &[bad])), Exception::IllegalDataValue, "{ch}: {bad}");
        }
        assert_eq!(read(&mut bank, co::ZONE_ACTUATORS_SET.addr, 1).unwrap(), [zone_actuators_set::ACTUATORS]);
        write(&mut bank, co::CHANNEL.addr, &[3]).unwrap();
        assert_eq!(read(&mut bank, co::CHANNEL_ZONE.addr, 2).unwrap(), [2, ActuatorType::NormallyClosed.raw()]);
        write(&mut bank, co::CHANNEL.addr, &[0]).unwrap();
        assert_eq!(read(&mut bank, co::CHANNEL_ZONE.addr, 2).unwrap(), [na::U16, ActuatorType::NormallyOpen.raw()]);

        // Refused whole: another type outside the channels, a channel the
        // board lacks, a board through a port it lacks.
        write(&mut bank, co::ZONE.addr, &[5]).unwrap();
        let refused = [[0, 0, 0, 0b1, 0, 0b10], [0, 0, 0x0100, 0, 0, 0], [0, 4, 0, 1, 0, 0]];
        for words in refused {
            assert_eq!(
                exception(write(&mut bank, co::ZONE_BOARD.addr, &words)),
                Exception::IllegalDataValue,
                "{words:?}"
            );
        }
        // Zone 5 takes channel 3: it leaves zone 2, its type and its length
        // with it, and both are zone 5's.
        write(&mut bank, co::ZONE_CHANNELS.addr, &[0, 0b1000]).unwrap();
        assert_eq!(c.config().zones[2].actuators.channels, 0b10);
        assert_eq!([2, 5].map(|k| c.config().zones[k].actuators.lengths_dm[3]), [0, 425]);
        assert_eq!(c.config().zones[2].actuators.nc, 0);
        assert_eq!(c.config().channel_zone(3), Some(5));
        // Its type is its own, whatever the house's is: set to one, it
        // leaves the other; in neither, it is as the house.
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::ACTUATOR_TYPE.addr, &[ActuatorType::NormallyClosed.raw()]).unwrap();
        assert_eq!(c.config().channel_type(3), ActuatorType::NormallyClosed);
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::ZONE_CHANNELS_NO.addr, &[0, 0b1000]).unwrap();
        assert_eq!(read(&mut bank, co::ZONE_CHANNELS_NC.addr, 2).unwrap(), [0, 0]);
        assert_eq!(exception(write(&mut bank, co::ZONE_CHANNELS_NO.addr, &[0, 1])), Exception::IllegalDataValue);
        assert_eq!(c.config().channel_type(3), ActuatorType::NormallyOpen);
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::ZONE_CHANNELS_NO.addr, &[0, 0]).unwrap();
        assert_eq!(c.config().channel_type(3), ActuatorType::NormallyClosed, "the house's");
        // On the board at port 2, its channels are its own to check.
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::ZONE_BOARD.addr, &[0, 2, 0x8000, 0, 0, 0]).unwrap();
        assert_eq!(c.config().channel_zone(3), None);
        // A reset: none, and unset.
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::ZONE_BOARD.addr, &[na::U16, na::U16]).unwrap();
        assert_eq!(read(&mut bank, co::ZONE_ACTUATORS_SET.addr, 1).unwrap(), [0]);
        assert!(c.take_changes().zone(2));
    }

    #[test]
    fn a_channel_shows_its_valve_and_whether_it_is_fed() {
        use heatbus_registers::enums::{Feed, Valve};
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut bank = c.bank(&[], 0);
        // Zone 2, regulated nowhere here, on channel 1, an NC actuator.
        write(&mut bank, co::ZONE.addr, &[2]).unwrap();
        write(&mut bank, co::ZONE_BOARD.addr, &[0, 0, 0, 0b10, 0, 0b10]).unwrap();
        let mut b = bench();
        b.run_until(1_000);
        with_port(&mut b, |ports| c.advance(1_000, ports));
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::CHANNEL.addr, &[1]).unwrap();
        assert_eq!(
            read(&mut bank, co::CHANNEL_VALVE.addr, 2).unwrap(),
            [Valve::Open.raw(), Feed::On.raw()],
            "open, as the failsafe would leave it: an NC actuator is fed"
        );
        assert_eq!(c.outputs().fed(), 0b10);
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::CHANNEL.addr, &[0]).unwrap();
        assert_eq!(read(&mut bank, co::CHANNEL_VALVE.addr, 2).unwrap(), [Valve::Closed.raw(), Feed::Off.raw()]);
        // Every channel at once, where a parent's mirror holds it.
        let channels = u16::try_from(BOARD.channels).unwrap();
        assert_eq!(
            read(&mut bank, co::CHANNELS_VERSION.addr, 10).unwrap(),
            [1, channels, 0, 0b10, 0, 0, 0, 0b10, 0, 0],
            "its version, the count, then open, kept open, fed and waiting"
        );
        assert_eq!(read(&mut bank, co::HOT_OWN_VERSION.addr, 1).unwrap(), [1], "and in the hot block");
    }

    /// The valve of `c`'s channel `ch`.
    fn valve_of(c: &mut Coordinator, ports: &[Port], now_ms: u64, ch: u16) -> heatbus_registers::enums::Valve {
        let mut bank = c.bank(ports, now_ms);
        write(&mut bank, co::CHANNEL.addr, &[ch]).unwrap();
        heatbus_registers::enums::Valve::from_raw(read(&mut bank, co::CHANNEL_VALVE.addr, 1).unwrap()[0]).unwrap()
    }

    #[test]
    fn booting_every_regulated_zone_is_open_so_an_no_house_feeds_nothing() {
        use heatbus_registers::enums::Valve;
        let mut config = mapped();
        config.zones[0].set_actuators(Actuators { channels: 0b1, ..Actuators::NONE });
        let mut c = Coordinator::new(&BOARD, config);
        let mut b = bench();
        with_port(&mut b, |ports| c.advance(0, ports));
        assert_eq!(c.outputs().valve(0), Valve::Open, "before the first poll cycle");
        assert_eq!(c.outputs().fed(), 0);
    }

    #[test]
    fn a_zone_regulated_below_a_child_drives_the_parents_channels() {
        use heatbus_registers::enums::Valve;
        // Zone 0 is regulated on K2, its unit on K2's port; its loops are on
        // K1's channel 0.
        let mut t = Tree::new();
        t.k[0].config.zones[0].set_actuators(Actuators { channels: 0b1, ..Actuators::NONE });
        let closed = |t: &Tree| t.k[1].regulator().zone(0).is_some_and(|z| z.flags != 0 && !z.is_open());
        t.until(closed);
        t.until(|t| t.k[0].outputs().valve(0) == Valve::Closed);
        // Past the first sweep of the child's zones, which the state's read waits for.
        t.run(10_000);
        // Turned up at the wall: open on K2, then on K1's channel.
        t.turn(250);
        t.until(|t| t.k[1].regulator().zone(0).is_some_and(regulate::ZoneState::is_open));
        let took = t.until(|t| t.k[0].outputs().valve(0) == Valve::Open);
        assert!(took < 2_000, "within the next hot block and zone state read: {took} ms");
        let (now, ports) = (t.now, core::mem::take(&mut t.ports[0]));
        assert_eq!(valve_of(&mut t.k[0], &ports, now, 0), Valve::Open);
    }

    // Owner, 24.12.2026: a hallway with a loop and no room unit.
    #[test]
    fn a_duty_cycle_goes_down_to_the_board_with_the_loops_which_runs_it_alone() {
        use heatbus_registers::enums::{Valve, ZoneControl};
        // Zone 5 has no unit, and its loops are on K2's channel 2.
        let mut t = Tree::new();
        let board = Actuators { board: Path::from_hops(&[1]).unwrap(), channels: 0b100, ..Actuators::NONE };
        t.k[0].config.zones[5].set_actuators(board);
        t.until(|t| t.k[1].config().channel_zone(2) == Some(5));
        t.run(1_000);
        assert_eq!(t.k[1].outputs().valve(2), Valve::Open, "nothing regulates it: open");
        let write_root = |t: &mut Tree, words: &[u16]| {
            let (now, k1, ports) = (t.now, &mut t.k[0], &t.ports[0]);
            let mut bank = k1.bank(ports, now);
            write(&mut bank, co::ZONE.addr, &[5]).unwrap();
            write(&mut bank, co::ZONE_CONTROL.addr, words)
        };
        write_root(&mut t, &[ZoneControl::DutyCycle.raw(), 0]).unwrap();
        t.until(|t| t.k[1].outputs().valve(2) == Valve::Closed);
        assert_eq!(t.k[1].config().zones[5].duty_cycle(), Some(0));
        assert_eq!(t.k[0].regulator().zone(5).unwrap().flags, 0, "K1 has none of its loops");
        // K1's clock goes down to K2, and the hour of its next switch comes up,
        // the zone's phase being 5/48 of the cycle.
        let midnight: u32 = 9_854 * 86_400;
        t.k[0].clock_mut().set(t.now, midnight);
        write_root(&mut t, &[ZoneControl::DutyCycle.raw(), 50]).unwrap();
        let switch = |t: &Tree| {
            let utc_ms = t.k[0].clock().utc_ms(t.now)?;
            regulate::switch_ms(&t.k[0].zone_entry(&t.ports[0], 5)?, utc_ms)
        };
        t.until(|t| switch(t).is_some());
        assert_eq!(switch(&t), Some((u64::from(midnight) + 3600 - 5 * 150) * 1000));
        // K1 shows what K2 does.
        write_root(&mut t, &[ZoneControl::DutyCycle.raw(), 100]).unwrap();
        t.until(|t| t.k[1].outputs().valve(2) == Valve::Open);
        let shown = |t: &Tree| t.k[0].zone_entry(&t.ports[0], 5);
        t.until(|t| shown(t).is_some_and(|entry| regulate::duty_pct(&entry) == 100));
        let entry = shown(&t).unwrap();
        let expected = (zone_flags::REGULATED | zone_flags::OPEN, Some(SetpointSource::DutyCycle));
        assert_eq!((entry[0], regulate::source(&entry)), expected);

        assert_eq!(exception(write_root(&mut t, &[2])), Exception::IllegalDataValue);
        assert_eq!(exception(write_root(&mut t, &[1, 101])), Exception::IllegalDataValue);
        // Reset at the root: K2 resets it, and nothing regulates the zone.
        write_root(&mut t, &[na::U16, na::U16]).unwrap();
        t.until(|t| t.k[1].config().zones[5].set == t.k[0].config().zones[5].set);
        assert_eq!(t.k[1].config().zones[5].duty_cycle(), None);
        t.until(|t| t.k[1].regulator().zone(5).unwrap().flags == 0);
    }

    // Review, 24.12.2026: the child was told the zone has no unit, and ran the
    // duty cycle over the root's regulation.
    #[test]
    fn a_unit_on_another_board_wins_over_the_duty_cycle() {
        use heatbus_registers::enums::{Valve, ZoneControl};
        let mut t = Tree::new();
        let board = Actuators { board: Path::from_hops(&[1]).unwrap(), channels: 0b100, ..Actuators::NONE };
        t.k[0].config.zones[5].set_actuators(board);
        t.until(|t| t.k[1].config().channel_zone(2) == Some(5));
        let write_root = |t: &mut Tree, addr: u16, words: &[u16]| {
            let (now, k1, ports) = (t.now, &mut t.k[0], &t.ports[0]);
            let mut bank = k1.bank(ports, now);
            write(&mut bank, co::ZONE.addr, &[5]).unwrap();
            write(&mut bank, addr, words)
        };
        write_root(&mut t, co::ZONE_CONTROL.addr, &[ZoneControl::DutyCycle.raw(), 0]).unwrap();
        t.until(|t| t.k[1].outputs().valve(2) == Valve::Closed);
        // Now the room gets a unit, on the root's own port 2.
        write_root(&mut t, co::ZONE_UNIT.addr, &[0, 2]).unwrap();
        assert_eq!(t.k[0].config().zones[5].duty_cycle(), None, "the root goes by the unit");
        t.run(20_000);
        assert_eq!(t.k[1].regulator().zone(5).unwrap().flags, 0, "the child runs no duty cycle");
        assert_eq!(t.k[1].outputs().valve(2), Valve::Open, "it follows the root: lost, open");
    }

    #[test]
    fn what_the_parent_gives_of_a_zone_reaches_its_board_below_and_lapses() {
        use heatbus_registers::enums::Valve;
        // Zone 5, regulated above K1, has its loops on K2's channel 2.
        let mut t = Tree::new();
        let board = Actuators { board: Path::from_hops(&[1]).unwrap(), channels: 0b100, ..Actuators::NONE };
        t.k[0].config.zones[5].set_actuators(board);
        t.until(|t| t.k[1].config().channel_zone(2) == Some(5));
        t.run(1_000);
        assert_eq!(t.k[1].outputs().valve(2), Valve::Open, "known nowhere: open");
        // K1's parent gives it closed.
        let give = |t: &mut Tree, words: &[u16]| {
            let now = t.now;
            let (k1, ports) = (&mut t.k[0], &t.ports[0]);
            write(&mut k1.bank(ports, now), valves::FIRST, words)
        };
        give(&mut t, &[0b10_0000, 0, 0, 0, 0, 0]).unwrap();
        let took = t.until(|t| t.k[1].outputs().valve(2) == Valve::Closed);
        assert!(took < 2_000, "passed on at once: {took} ms");
        let (now, ports) = (t.now, &t.ports[1]);
        let mut bank = t.k[1].bank(ports, now);
        assert_eq!(read(&mut bank, valves::FIRST, 7).unwrap()[..6], [0b10_0000, 0, 0, 0, 0, 0], "K2 holds it");
        // Given open.
        give(&mut t, &[0b10_0000, 0, 0, 0b10_0000, 0, 0]).unwrap();
        t.until(|t| t.k[1].outputs().valve(2) == Valve::Open);
        give(&mut t, &[0b10_0000, 0, 0, 0, 0, 0]).unwrap();
        t.until(|t| t.k[1].outputs().valve(2) == Valve::Closed);
        // K1 keeps it on K2 while it holds: K2 does not let it lapse.
        t.run(valves::HOLD_MS - 5_000);
        assert_eq!(t.k[1].outputs().valve(2), Valve::Closed, "refreshed by K1");
        // K1's parent falls silent: K1's lapses, so does K2's, and the loop
        // opens.
        let took = t.until(|t| t.k[1].outputs().valve(2) == Valve::Open);
        assert!(took < 7_000, "{took} ms");
        let now = t.now;
        assert_eq!(read(&mut t.k[0].bank(&t.ports[0], now), co::ABOVE_AGE.addr, 1).unwrap(), [na::U16]);
    }

    #[test]
    fn the_zones_given_from_above_are_written_whole_and_never_shown_in_the_zone_state() {
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut bank = c.bank(&[], 1_000);
        for words in [&[0b1, 0, 0][..], &[0, 0, 0, 0b1, 0, 0]] {
            assert_eq!(exception(write(&mut bank, valves::FIRST, words)), Exception::IllegalDataValue, "{words:?}");
        }
        assert_eq!(exception(write(&mut bank, co::ABOVE_AGE.addr, &[0])), Exception::IllegalDataAddress);
        write(&mut bank, valves::FIRST, &[0b11, 0, 0x8000, 0b1, 0, 0]).unwrap();
        let mut bank = c.bank(&[], 3_500);
        assert_eq!(read(&mut bank, valves::FIRST, 7).unwrap(), [0b11, 0, 0x8000, 0b1, 0, 0, 2]);
        assert_eq!(read(&mut bank, co::RANGE_ZONE_STATE.first, 125).unwrap(), [0; 125], "not regulated here");
        assert_eq!(c.valve(&[], 47, 3_500, None), Some(heatbus_registers::enums::Valve::Closed));
        assert_eq!(c.valve(&[], 2, 3_500, None), None);
    }

    #[test]
    fn the_minimum_open_length_is_set_on_the_board_and_holds_its_longest_zone_open() {
        use heatbus_registers::enums::Valve;
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        assert_eq!(read(&mut bank, co::MIN_OPEN_LENGTH.addr, 1).unwrap(), [0]);
        assert_eq!(exception(write(&mut bank, co::MIN_OPEN_LENGTH.addr, &[10_001])), Exception::IllegalDataValue);
        write(&mut bank, co::MIN_OPEN_LENGTH.addr, &[200]).unwrap();
        assert!(c.take_changes().own(), "stored in its own region");
        // Zone 0, its unit warm, on channel 0, 28.4 m.
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::ZONE.addr, &[0]).unwrap();
        write(&mut bank, co::ZONE_BOARD.addr, &[0, 0, 0, 0b1, 0, 0]).unwrap();
        write(&mut bank, co::ZONE_LENGTH_0.addr, &[284]).unwrap();
        let mut b = bench();
        b.run_until(5_000);
        with_port(&mut b, |ports| c.advance(5_000, ports));
        assert!(c.regulator().zone(0).is_some_and(|z| z.flags != 0 && !z.is_open()), "regulation closes it");
        assert_eq!(valve_of(&mut c, &[], 5_000, 0), Valve::KeptOpen);
        // Reset: none held open.
        write(&mut c.bank(&[], 5_000), co::MIN_OPEN_LENGTH.addr, &[na::U16]).unwrap();
        with_port(&mut b, |ports| c.advance(6_000, ports));
        assert_eq!(valve_of(&mut c, &[], 6_000, 0), Valve::Closed);
    }

    #[test]
    fn a_room_unit_on_a_port_without_a_zone_is_polled_but_regulates_nothing() {
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut b = bench();
        b.run_until(5_000);
        with_port(&mut b, |ports| c.advance(5_000, ports));
        assert!(c.regulator().zone(0).is_some_and(|z| z.flags == 0), "zone 0: not regulated");
    }

    #[test]
    fn the_levels_and_the_week_are_written_and_read_through_the_zone_page() {
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::ZONE.addr, &[3]).unwrap();
        assert_eq!(read(&mut bank, LEVEL_1, WEEK_LEN).unwrap(), [0; WEEK_LEN as usize], "Normal alone, all week");
        // Tuesday 12:00 level 1, 13:00 level 2.
        write(&mut bank, LEVEL_1, &[210, 180]).unwrap();
        write(&mut bank, WEEK + 18, &[0x1020]).unwrap();
        assert_eq!(read(&mut bank, WEEK + 18, 1).unwrap(), [0x1020]);
        assert_eq!(read(&mut bank, LEVEL_1, 3).unwrap(), [210, 180, 0]);
        assert_eq!(read(&mut bank, co::SCHEDULE_VERSION.addr, 1).unwrap(), [2]);
        write(&mut bank, WEEK + 18, &[0x1020]).unwrap();
        assert_eq!(read(&mut bank, co::SCHEDULE_VERSION.addr, 1).unwrap(), [2], "the same week: no change");
        for bad in [0x8000, 0x0900, 0x000F] {
            assert_eq!(exception(write(&mut bank, WEEK, &[bad])), Exception::IllegalDataValue, "no level: {bad:#06x}");
        }
        for bad in [49, 301, 0x8000] {
            assert_eq!(exception(write(&mut bank, LEVEL_1 + 6, &[bad])), Exception::IllegalDataValue, "{bad}");
        }
        let past = write(&mut bank, LEVEL_1 + WEEK_LEN - 1, &[0, 0]);
        assert_eq!(exception(past), Exception::IllegalDataAddress, "past the week");
        assert_eq!(read(&mut bank, LEVEL_1 + WEEK_LEN, 1).unwrap(), [0], "a gap, as everywhere in the block");
        // The levels and the week in one request, as a parent writes them.
        let mut whole = read(&mut bank, LEVEL_1, WEEK_LEN).unwrap();
        whole[6] = 250;
        whole[usize::from(OTHERS)] = 0x7000;
        write(&mut bank, LEVEL_1, &whole).unwrap();
        assert_eq!(read(&mut bank, LEVEL_1, WEEK_LEN).unwrap(), whole);
        // A level taken out of use leaves its half hours Normal.
        write(&mut bank, LEVEL_1 + 1, &[0]).unwrap();
        assert_eq!(read(&mut bank, WEEK + 18, 1).unwrap(), [0x1000]);

        write(&mut bank, co::ZONE.addr, &[0]).unwrap();
        assert_eq!(read(&mut bank, WEEK + 18, 1).unwrap(), [0], "zone 0's week is its own");
        assert_eq!(read(&mut bank, co::SCHEDULE_VERSION.addr, 1).unwrap(), [0]);
        let changes = c.take_changes();
        assert!(changes.zone(3) && !changes.zone(0));
        let zone = &c.config().zones[3];
        assert_eq!((zone.week.level(72), zone.others[0]), (Level::new(1).unwrap(), Some(DeciCelsius(210))));
    }

    #[test]
    fn the_week_sets_the_units_baseline_and_a_week_of_one_level_takes_the_wall() {
        let mut b = bench();
        b.run_until(1_500);
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 1_500);
        // Tuesday 15.12.2026, 12:00 CET; in that half hour level 1, 23.0 °C.
        write(&mut bank, co::UTC_TIME.addr, &[0x32B3, 0xDA30]).unwrap();
        write(&mut bank, LEVEL_1, &[230]).unwrap();
        write(&mut bank, WEEK + 18, &[0x1000]).unwrap();
        with_port(&mut b, |ports| c.advance(1_500, ports));
        b.run_until(4_000);
        let baseline = |b: &Bench<RoomUnit>| b.poller.word(ru::SETPOINT_BASELINE.addr).unwrap();
        assert_eq!(baseline(&b), 230, "the schedule's value on the unit");
        let source = |c: &mut Coordinator, b: &mut Bench<RoomUnit>, now| {
            with_port(b, |ports| {
                c.advance(now, ports);
                read(&mut c.bank(ports, now), regulate::ENTRIES + 3, 1).unwrap()[0] >> 8
            })
        };
        assert_eq!(source(&mut c, &mut b, 4_000), SetpointSource::Schedule.raw());

        // A week of Normal alone: its 20.0 °C; then a change at the wall becomes it.
        write(&mut c.bank(&[], 4_000), WEEK + 18, &[0]).unwrap();
        assert_eq!(source(&mut c, &mut b, 4_000), SetpointSource::Normal.raw());
        b.run_until(7_000);
        assert_eq!(baseline(&b), 200);
        b.device.write(ru::SETPOINT_BASELINE.addr, &[215]).unwrap();
        b.run_until(10_000);
        let _ = c.take_changes();
        with_port(&mut b, |ports| c.advance(10_000, ports));
        assert_eq!(c.config().zones[0].normal, DeciCelsius(215), "taken from the wall");
        assert!(c.take_changes().zone(0), "and stored");
        with_port(&mut b, |ports| c.advance(11_000, ports));
        b.run_until(13_000);
        assert_eq!(baseline(&b), 215, "and not sent back");

        // The parent's commands: a hold of 25.0 °C for 10 minutes.
        with_port(&mut b, |ports| {
            let mut bank = c.bank(ports, 13_000);
            let hold = [0, SetpointCommand::Hold.raw(), 250, 0, 600];
            // The length is 32 bits, written whole.
            let half = write(&mut bank, co::COMMAND_ZONE.addr, &hold[..4]);
            assert_eq!(exception(half), Exception::IllegalDataAddress);
            assert_eq!(exception(write(&mut bank, co::COMMAND_ZONE.addr, &[0, 1])), Exception::IllegalDataValue);
            let zone_1 = write(&mut bank, co::COMMAND_ZONE.addr, &[1, 3]);
            assert_eq!(exception(zone_1), Exception::GatewayPathUnavailable, "no room unit in zone 1");
            write(&mut bank, co::COMMAND_ZONE.addr, &hold).unwrap();
            c.advance(13_000, ports);
        });
        b.run_until(16_000);
        assert_eq!(b.poller.word(ru::SETPOINT_EFFECTIVE.addr), Some(250));
        assert_eq!(source(&mut c, &mut b, 16_000), SetpointSource::Hold.raw());
        // Set, in a week of one level: Normal's temperature, sent on as the baseline.
        with_port(&mut b, |ports| {
            write(&mut c.bank(ports, 16_000), co::COMMAND_ZONE.addr, &[0, SetpointCommand::Set.raw(), 190]).unwrap();
            c.advance(16_000, ports);
        });
        assert_eq!(c.config().zones[0].normal, DeciCelsius(190));
        with_port(&mut b, |ports| c.advance(17_000, ports));
        b.run_until(20_000);
        assert_eq!(baseline(&b), 190);
    }

    /// A coordinator at Tuesday 15.12.2026 12:00 CET, its zone 0 with Normal
    /// at 20.0 °C, 21.0 °C scheduled for 12:30–13:00 only,
    /// and its unit read in full with the base and the week on it.
    fn scheduled() -> (Coordinator, Bench<RoomUnit>) {
        let mut b = bench();
        b.run_until(1_500);
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 1_500);
        write(&mut bank, co::UTC_TIME.addr, &[0x32B3, 0xDA30]).unwrap();
        write(&mut bank, LEVEL_1, &[210]).unwrap();
        write(&mut bank, WEEK + 18, &[0x0100]).unwrap();
        with_port(&mut b, |ports| c.advance(1_500, ports));
        b.run_until(4_000);
        (c, b)
    }

    /// A change at the wall goes back at the week's next change, which the
    /// unit counts to on the wall's clock: an hour off where the clocks
    /// change in between, which only the coordinator knows.
    #[test]
    fn a_change_that_goes_back_through_a_clock_change_ends_with_the_level() {
        use heatbus_control::time::{DAYS_1970_TO_2000, TimeZone, days_from_civil};
        let utc = |y, mo, d, h: i32| {
            u32::try_from((days_from_civil(y, mo, d) - DAYS_1970_TO_2000) * 86_400 + h * 3_600).unwrap()
        };
        // Level 1 from Sunday 06:00; turned the evening before, at 22:00.
        // In spring that is 7 h ahead, in autumn 9 h, on the wall always 8.
        // What goes back after less than that is not moved, but for a change
        // that comes sooner than the wall's clock says.
        let (spring, autumn) = (utc(2027, 3, 27, 21), utc(2027, 10, 30, 20));
        let cases = [
            (spring, 12 * 3_600, 7 * 3_600),
            (autumn, 12 * 3_600, 9 * 3_600),
            (autumn, 8 * 3_600, 8 * 3_600),
            (spring, 7 * 3_600 + 1_800, 7 * 3_600),
            (spring, 3_600, 3_600),
            // No clock change that night.
            (utc(2027, 5, 1, 20), 12 * 3_600, 8 * 3_600),
        ];
        for (evening, longest, lasts) in cases {
            let mut b = bench();
            b.run_until(1_500);
            let mut c = Coordinator::new(&BOARD, mapped());
            let mut bank = c.bank(&[], 1_500);
            let [high, low] = heatbus_registers::words_of(evening);
            write(&mut bank, co::UTC_TIME.addr, &[high, low]).unwrap();
            write(&mut bank, co::OVERRIDE_DURATION.addr, &[u16::try_from(longest).unwrap()]).unwrap();
            write(&mut bank, LEVEL_1, &[210]).unwrap();
            write(&mut bank, WEEK + 6 * 12 + 3, &[0x1111]).unwrap();
            let step = |c: &mut Coordinator, b: &mut Bench<RoomUnit>, to: u64| {
                for t in (b.now / 1_000 + 1..=to).map(|s| s * 1_000) {
                    b.run_until(t);
                    with_port(b, |ports| {
                        let unit = ports[0].room_unit_mut().unwrap();
                        unit.want(c.config().wanted(1)).unwrap();
                        unit.set_wall(t, c.clock().wall(t, &TimeZone::CET));
                        c.advance(t, ports);
                    });
                }
            };
            step(&mut c, &mut b, 10);
            b.device.heard();
            b.device.apply_local(DeciCelsius(230));
            let turned = c.utc_s(b.now).unwrap();
            step(&mut c, &mut b, 20);
            let hold = c.config().zones[0].hold.unwrap();
            let shown = b.device.image().hold_remaining;
            assert_eq!(hold.value, DeciCelsius(230));
            let end = if lasts == longest { turned + lasts } else { evening + lasts };
            assert!(
                hold.end_utc_s.abs_diff(end) <= 30,
                "{evening} {longest}: {} s off",
                i64::from(hold.end_utc_s) - i64::from(end)
            );
            assert!(shown.abs_diff(end - turned - 10) <= 30, "{evening} {longest}: the unit counts {shown} s");
        }
    }

    #[test]
    fn a_hold_is_stored_with_its_zone_and_outlives_a_restart_of_its_coordinator_and_unit() {
        const THREE_DAYS: u32 = 3 * 86_400;
        let (mut c, mut b) = scheduled();
        let version = read(&mut c.bank(&[], 4_000), co::CONFIG_VERSION.addr, 1).unwrap();
        let _ = c.take_changes();
        // 16.0 °C for three days, as a parent or the admin page asks it.
        with_port(&mut b, |ports| {
            let [high, low] = heatbus_registers::words_of(THREE_DAYS);
            let hold = [0, SetpointCommand::Hold.raw(), 160, high, low];
            write(&mut c.bank(ports, 4_000), co::COMMAND_ZONE.addr, &hold).unwrap();
            c.advance(4_000, ports);
        });
        let asked = c.utc_s(4_000).unwrap();
        let stored = c.config().zones[0].hold.unwrap();
        assert_eq!((stored.value, stored.end_utc_s), (DeciCelsius(160), asked + THREE_DAYS), "before the unit has it");
        assert!(c.take_changes().zone(0), "to be saved");
        assert_eq!(read(&mut c.bank(&[], 4_000), co::CONFIG_VERSION.addr, 1).unwrap(), version, "no setting");
        b.run_until(6_000);
        with_port(&mut b, |ports| c.advance(6_000, ports));
        assert_eq!(b.device.image().hold_value, 160);
        assert!((THREE_DAYS - 3..=THREE_DAYS).contains(&b.device.image().hold_remaining));
        assert!(c.take_changes().is_empty(), "the hold the unit shows is the one stored");

        // A release: both restart. The coordinator finds its zone's hold in
        // flash, and the unit has none.
        let mut flash = [0; 1024];
        let mut record = Writer::new(&mut flash).unwrap();
        c.config().zones[0].encode(&mut record).unwrap();
        let mut config = mapped();
        config.zones[0] = Zone::from_payload(record.finish());
        assert_eq!(config.zones[0].hold, Some(stored));
        let mut c = Coordinator::new(&BOARD, config);
        b.restart(bench().device);
        b.poller = RoomUnitPoller::new(1);
        // Without the time it cannot tell what is left of it.
        b.run_until(9_000);
        with_port(&mut b, |ports| c.advance(9_000, ports));
        b.run_until(12_000);
        assert_eq!(b.device.image().hold_remaining, 0);
        // An hour after the hold began the time is known.
        let time = heatbus_registers::words_of(asked + 3_600);
        write(&mut c.bank(&[], 12_000), co::UTC_TIME.addr, &time).unwrap();
        with_port(&mut b, |ports| c.advance(12_000, ports));
        b.run_until(14_000);
        assert_eq!(b.device.image().hold_value, 160);
        let left = b.device.image().hold_remaining;
        assert!((THREE_DAYS - 3_603..=THREE_DAYS - 3_600).contains(&left), "what is left of it: {left} s");
        with_port(&mut b, |ports| c.advance(14_000, ports));
        assert_eq!(c.config().zones[0].hold, Some(stored));
        assert!(!c.take_changes().zone(0), "nothing stored again");

        // Its unit moved to another board: nothing of the hold is kept here.
        let mut bank = c.bank(&[], 14_000);
        write(&mut bank, co::ZONE_UNIT.addr, &Path::from_hops(&[2, 1]).unwrap().to_words()).unwrap();
        let _ = c.take_changes();
        c.advance(15_000, &mut []);
        assert_eq!(c.config().zones[0].hold, None);
        assert!(c.take_changes().zone(0));
    }

    /// The unit's baseline, effective setpoint and hold's time left, as
    /// the mirror shows them.
    fn setpoint(b: &Bench<RoomUnit>) -> (u16, u16, u16) {
        let word = |r: &heatbus_registers::Reg| b.poller.word(r.addr).unwrap();
        (word(&ru::SETPOINT_BASELINE), word(&ru::SETPOINT_EFFECTIVE), word(&ru::OVERRIDE_REMAINING))
    }

    #[test]
    fn the_unit_is_told_the_week_and_a_set_is_the_level_in_force() {
        use heatbus_control::plan::PLAN_WORDS;
        use heatbus_registers::room_unit_week;
        let (mut c, mut b) = scheduled();
        let held = |b: &Bench<RoomUnit>| {
            let mut words = [0; PLAN_WORDS];
            b.device.read(room_unit_week::BASE, &mut words).unwrap();
            Plan::from_words(&words).unwrap()
        };
        let zone = &c.config().zones[0];
        assert_eq!(held(&b), Plan::new(zone.levels(), zone.week));
        assert!(!b.poller.pending(4_000).contains(Group::Week), "and shown to hold it");
        assert_eq!(setpoint(&b), (200, 200, 0));

        with_port(&mut b, |ports| {
            write(&mut c.bank(ports, 4_000), co::COMMAND_ZONE.addr, &[0, SetpointCommand::Set.raw(), 225]).unwrap();
            c.advance(4_000, ports);
        });
        b.run_until(6_000);
        assert_eq!(setpoint(&b), (225, 225, 0), "for good, and no hold");
        let zone = &c.config().zones[0];
        assert_eq!(
            (zone.normal, zone.others[0]),
            (DeciCelsius(225), Some(DeciCelsius(210))),
            "Normal, in force at 12:00"
        );
        let noted = zone.changed.of(Level::NORMAL);
        assert_eq!((noted.by, noted.at_utc_s), (By::Bus, c.utc_s(4_000)), "noted, with its time");
        with_port(&mut b, |ports| c.advance(6_000, ports));
        b.run_until(8_000);
        assert_eq!(held(&b).words()[..2], [225, 210], "with Normal's new 22.5 °C");

        // A room with no unit has no temperature to change.
        with_port(&mut b, |ports| {
            let set = write(&mut c.bank(ports, 8_000), co::COMMAND_ZONE.addr, &[5, SetpointCommand::Set.raw(), 225]);
            assert_eq!(exception(set), Exception::GatewayPathUnavailable);
        });
    }

    #[test]
    fn a_setting_written_leaves_where_a_level_was_changed_from() {
        let (mut c, mut b) = scheduled();
        with_port(&mut b, |ports| {
            write(&mut c.bank(ports, 4_000), co::COMMAND_ZONE.addr, &[0, SetpointCommand::Set.raw(), 225]).unwrap();
            c.advance(4_000, ports);
        });
        let noted = c.config().zones[0].changed;
        assert_eq!(noted.of(Level::NORMAL).by, By::Bus);
        write(&mut c.bank(&[], 7_000), co::ZONE.addr, &[0, 160]).unwrap();
        assert_eq!(c.config().zones[0].policy.min, DeciCelsius(160));
        assert_eq!(c.config().zones[0].changed, noted);
    }

    #[test]
    fn a_turn_of_the_ring_changes_the_level_in_force_for_good_and_is_noted() {
        let (mut c, mut b) = scheduled();
        // 12:29:57, three seconds before level 1's half hour.
        write(&mut c.bank(&[], 4_000), co::UTC_TIME.addr, &[0x32B3, 0xDA30 + 1_797]).unwrap();
        for t in [5_000, 6_000, 7_000, 8_000] {
            with_port(&mut b, |ports| c.advance(t, ports));
            b.run_until(t + 1_000);
        }
        assert_eq!(setpoint(&b), (210, 210, 0), "level 1 since 12:30");
        let _ = c.take_changes();
        b.device.write(ru::SETPOINT_BASELINE.addr, &[195]).unwrap();
        b.run_until(11_000);
        with_port(&mut b, |ports| c.advance(11_000, ports));
        let zone = &c.config().zones[0];
        let first = Level::new(1).unwrap();
        assert_eq!((zone.normal, zone.others[0]), (DeciCelsius(200), Some(DeciCelsius(195))), "level 1, not Normal");
        assert_eq!((zone.changed.of(first).by, zone.changed.of(first).at_utc_s), (By::Wall, c.utc_s(11_000)));
        assert_eq!(zone.changed.of(Level::NORMAL), Changed::NEVER, "Normal was never changed");
        assert!(c.take_changes().zone(0), "stored");
        assert_eq!(read(&mut c.bank(&[], 11_000), co::ZONE_LEVEL_1.addr, 2).unwrap(), [195, 0], "on the zone's page");
        with_port(&mut b, |ports| c.advance(12_000, ports));
        b.run_until(14_000);
        assert_eq!(setpoint(&b), (195, 195, 0), "and not sent back");
    }

    #[test]
    fn a_turn_as_a_level_ends_is_of_the_level_in_force_when_it_began() {
        let (mut c, mut b) = scheduled();
        // 12:29:57 at 4 s: level 1's half hour begins at 7 s.
        write(&mut c.bank(&[], 4_000), co::UTC_TIME.addr, &[0x32B3, 0xDA30 + 1_797]).unwrap();
        with_port(&mut b, |ports| c.advance(5_000, ports));
        b.device.write(ru::SETPOINT_BASELINE.addr, &[225]).unwrap();
        b.run_until(7_500);
        // The coordinator sees the turn only after 12:30.
        with_port(&mut b, |ports| c.advance(7_500, ports));
        let zone = &c.config().zones[0];
        assert_eq!(
            (zone.normal, zone.others[0]),
            (DeciCelsius(225), Some(DeciCelsius(210))),
            "Normal's, not level 1's"
        );
        for t in [8_500, 9_500] {
            with_port(&mut b, |ports| c.advance(t, ports));
            b.run_until(t + 1_000);
        }
        assert_eq!(setpoint(&b), (210, 210, 0), "and level 1 applies");
        assert_eq!(c.config().zones[0].others[0], Some(DeciCelsius(210)));
    }

    #[test]
    fn a_base_that_waited_while_the_units_hold_ended_is_sent_again() {
        use crate::poll::tests::Line;
        let (mut c, mut b) = scheduled();
        b.device.write(ru::SETPOINT_OVERRIDE.addr, &[230, 600]).unwrap();
        b.run_until(6_000);
        let (baseline, effective, left) = setpoint(&b);
        assert_eq!((baseline, effective), (200, 230));
        assert!((597..=599).contains(&left), "{left} s");
        // The unit cannot be reached as the base changes, and its hold ends
        // meanwhile: once it is reached, the version has moved, and the
        // command that waited is dropped, as a change at the wall would
        // drop it.
        b.line = Line::Drop;
        b.run_until(12_000);
        write(&mut c.bank(&[], 12_000), co::NORMAL_SETPOINT.addr, &[215]).unwrap();
        with_port(&mut b, |ports| c.advance(12_000, ports));
        b.device.write(ru::OVERRIDE_REMAINING.addr, &[0]).unwrap();
        b.line = Line::Good;
        b.run_until(14_000);
        let dropped = crate::poll::Event::Superseded(crate::poll::commands::Command::Baseline(DeciCelsius(215)));
        assert!(b.events().contains(&dropped), "{:?}", b.events());
        for t in [14_000, 15_000, 16_000] {
            with_port(&mut b, |ports| c.advance(t, ports));
            b.run_until(t + 1_000);
        }
        assert_eq!(
            setpoint(&b),
            (215, 215, 0),
            "the base arrives all the same: nothing at the wall moved the baseline"
        );
    }

    #[test]
    fn a_change_at_the_wall_while_the_base_waited_is_the_levels_temperature() {
        use crate::poll::tests::Line;
        let (mut c, mut b) = scheduled();
        b.line = Line::Drop;
        b.run_until(10_000);
        write(&mut c.bank(&[], 10_000), co::NORMAL_SETPOINT.addr, &[215]).unwrap();
        with_port(&mut b, |ports| c.advance(10_000, ports));
        b.device.write(ru::SETPOINT_BASELINE.addr, &[225]).unwrap();
        b.line = Line::Good;
        for t in [12_000, 13_000, 14_000, 15_000] {
            b.run_until(t);
            with_port(&mut b, |ports| c.advance(t, ports));
        }
        b.run_until(16_000);
        assert_eq!(setpoint(&b), (225, 225, 0), "the unit holds the authority: its change may have come later");
        assert_eq!(c.config().zones[0].normal, DeciCelsius(225), "and Normal, in force, takes it");
    }

    #[test]
    fn a_change_at_the_wall_is_normals_temperature_where_nothing_is_scheduled() {
        let (mut c, mut b) = scheduled();
        write(&mut c.bank(&[], 4_000), WEEK + 18, &[0]).unwrap();
        with_port(&mut b, |ports| c.advance(4_000, ports));
        b.run_until(6_000);
        b.device.write(ru::SETPOINT_BASELINE.addr, &[225]).unwrap();
        b.run_until(8_000);
        with_port(&mut b, |ports| c.advance(8_000, ports));
        assert_eq!(c.config().zones[0].normal, DeciCelsius(225), "an empty week");
    }

    #[test]
    fn a_unit_that_restarts_without_its_setpoint_gets_the_coordinators() {
        let mut b = bench();
        let mut zones = mapped();
        zones.zones[0].set_normal(DeciCelsius(230));
        let mut c = Coordinator::new(&BOARD, zones);
        let mut run = |b: &mut Bench<RoomUnit>, from: u64, to: u64| {
            for t in (from..=to).step_by(1_000) {
                b.run_until(t);
                with_port(b, |ports| c.advance(t, ports));
            }
            c.config().zones[0].normal.0
        };
        assert_eq!((run(&mut b, 1_500, 40_500), setpoint(&b).0), (230, 230));
        // Replaced, or its memory lost: the spec's 20.0 °C.
        b.restart(bench().device);
        assert_eq!((run(&mut b, 41_500, 50_500), setpoint(&b).0), (230, 230), "no one turned it at the wall");
        b.device.write(ru::SETPOINT_BASELINE.addr, &[215]).unwrap();
        assert_eq!((run(&mut b, 51_500, 55_500), setpoint(&b).0), (215, 215), "the wall still counts after it");
    }

    /// A room unit on the firmware's defaults, in safe mode or not.
    fn guarded(safe: bool) -> Guarded<'static, RoomUnit> {
        let mut device = bench().device;
        device.set_condition(Condition::SafeMode, safe);
        Guarded { device: Box::leak(Box::new(device)), safe }
    }

    #[test]
    fn a_unit_in_safe_mode_leaves_its_zones_setpoint_alone_and_gets_it_again_after() {
        let mut b = Bench::new(guarded(false), |unit, uptime_s| unit.device.advance(uptime_s));
        let mut zones = mapped();
        zones.zones[0].set_normal(DeciCelsius(230));
        zones.zones[0].policy.min = DeciCelsius(160);
        let mut ports = vec![Port::RoomUnit(core::mem::replace(&mut b.poller, RoomUnitPoller::new(1)))];
        let mut c = Coordinator::new(&BOARD, zones);
        let mut run = |b: &mut Bench<Guarded<'static, RoomUnit>>, from: u64, to: u64| {
            for t in (from..=to).step_by(1_000) {
                core::mem::swap(&mut b.poller, unit(&mut ports[0]));
                b.run_until(t);
                core::mem::swap(&mut b.poller, unit(&mut ports[0]));
                c.advance(t, &mut ports);
            }
            let baseline = unit(&mut ports[0]).word(ru::SETPOINT_BASELINE.addr).unwrap();
            (c.config().zones[0].normal.0, baseline, unit(&mut ports[0]).counters().exceptions)
        };
        assert_eq!(run(&mut b, 1_500, 40_500), (230, 230, 0));
        b.restart(guarded(true));
        let (normal, baseline, refused) = run(&mut b, 41_500, 100_500);
        assert_eq!((normal, baseline), (230, 200), "the default is nobody's setpoint");
        assert!(refused <= 4, "each write is refused once, not every second: {refused}");
        // Back to a normal start, its settings as they were or not.
        b.restart(guarded(false));
        let (normal, baseline, _) = run(&mut b, 101_500, 110_500);
        assert_eq!((normal, baseline), (230, 230));
    }

    #[test]
    fn a_child_in_safe_mode_changes_nothing_above_it_and_stays_reachable() {
        let mut config = Config::DEFAULT;
        config.zones[0].set_unit(Path::from_hops(&[1, 1]).unwrap());
        config.zones[0].set_normal(DeciCelsius(230));
        config.zones[0].name = Name::of("Salon").unwrap();
        let mut k1 = Coordinator::new(&BOARD, config);
        let mut k1_ports = vec![Port::Coordinator(ChildPoller::new(1))];
        let mut b = bench();
        b.run_until(1_500);
        let (mut k2, mut k2_ports) = (Coordinator::new(&BOARD, mapped()), vec![Port::RoomUnit(b.poller)]);
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (0, 12_000, 0));
        assert_eq!(k2.config().zones[0].normal, DeciCelsius(230));
        let before = *k1.config();

        // K2 crashes until it starts in safe mode, K1 asking on throughout.
        let Port::Coordinator(child) = &mut k1_ports[0] else { unreachable!() };
        let failed = child.counters().failed_polls;
        let safe = run_safe(&mut k1, &mut k1_ports, 12_000, 120_000);
        assert_eq!(k1.config(), &before, "nothing taken from its defaults");
        assert_eq!(safe.config(), &Config::DEFAULT, "nothing written to it");
        let Port::Coordinator(child) = &mut k1_ports[0] else { unreachable!() };
        assert!(child.in_safe_mode() && !child.is_stale());
        assert!(child.counters().failed_polls <= failed + 1, "it can still be sent an image");

        // It starts normally again, without its settings even: K1's go down.
        let mut b = bench();
        b.run_until(1_500);
        let (mut k2, mut k2_ports) = (Coordinator::new(&BOARD, mapped()), vec![Port::RoomUnit(b.poller)]);
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (120_000, 140_000, 120_000));
        let (one, two) = (&k1.config().zones[0], &k2.config().zones[0]);
        assert_eq!((two.normal, two.name), (one.normal, one.name));
        assert_eq!(one.normal, DeciCelsius(230));
    }

    #[test]
    fn a_setpoint_changed_during_a_units_safe_mode_reaches_it_after() {
        let mut b = Bench::new(guarded(false), |unit, uptime_s| unit.device.advance(uptime_s));
        let mut zones = mapped();
        zones.zones[0].set_normal(DeciCelsius(230));
        let mut ports = vec![Port::RoomUnit(core::mem::replace(&mut b.poller, RoomUnitPoller::new(1)))];
        let mut c = Coordinator::new(&BOARD, zones);
        let run = |c: &mut Coordinator, b: &mut Bench<Guarded<'static, RoomUnit>>, ports: &mut [Port], from, to| {
            for t in (from..=to).step_by(1_000) {
                core::mem::swap(&mut b.poller, unit(&mut ports[0]));
                b.run_until(t);
                core::mem::swap(&mut b.poller, unit(&mut ports[0]));
                c.advance(t, ports);
            }
            (c.config().zones[0].normal.0, unit(&mut ports[0]).word(ru::SETPOINT_BASELINE.addr))
        };
        assert_eq!(run(&mut c, &mut b, &mut ports, 1_500, 40_500), (230, Some(230)));
        b.restart(guarded(true));
        run(&mut c, &mut b, &mut ports, 41_500, 60_500);
        assert!(c.set_normal(0, DeciCelsius(180), By::Bus));
        run(&mut c, &mut b, &mut ports, 61_500, 80_500);
        // Back with its own settings, the old setpoint among them.
        let back = guarded(false);
        back.device.write(ru::SETPOINT_BASELINE.addr, &[230]).unwrap();
        b.restart(back);
        assert_eq!(run(&mut c, &mut b, &mut ports, 81_500, 110_500), (180, Some(180)));
    }

    #[test]
    fn a_units_default_setpoint_is_not_taken_as_it_leaves_safe_mode() {
        // At every phase of the polls against the coordinator's seconds.
        for phase in (0..1_000).step_by(50) {
            let with_setpoint = |safe: bool| {
                let unit = guarded(safe);
                if !safe {
                    unit.device.write(ru::SETPOINT_BASELINE.addr, &[230]).unwrap();
                }
                unit
            };
            let mut b = Bench::new(with_setpoint(false), |unit, uptime_s| unit.device.advance(uptime_s));
            let mut zones = mapped();
            zones.zones[0].set_normal(DeciCelsius(230));
            let mut ports = vec![Port::RoomUnit(core::mem::replace(&mut b.poller, RoomUnitPoller::new(1)))];
            let mut c = Coordinator::new(&BOARD, zones);
            let mut now = 1_500;
            // The coordinator steps right after each hot read too, so between
            // it and the full one.
            let mut run = |b: &mut Bench<Guarded<'static, RoomUnit>>, ms: u64| {
                let to = now + ms;
                while now < to {
                    now += 20;
                    let sent = b.log.len();
                    core::mem::swap(&mut b.poller, unit(&mut ports[0]));
                    b.run_until(now);
                    core::mem::swap(&mut b.poller, unit(&mut ports[0]));
                    if b.log.len() != sent || now % 1_000 < 20 {
                        c.advance(now, &mut ports);
                    }
                }
                c.config().zones[0].normal.0
            };
            run(&mut b, 40_000 + phase);
            for _ in 0..4 {
                b.restart(with_setpoint(false));
                run(&mut b, 5_000);
            }
            b.restart(with_setpoint(true));
            assert_eq!(run(&mut b, 40_000), 230);
            b.restart(with_setpoint(false));
            assert_eq!(run(&mut b, 40_000), 230, "phase {phase}");
        }
    }

    /// The zone's coordinator, its unit on port 1, and the unit's bench, the
    /// coordinator stepping as the firmware does; with `run`, which polls
    /// and steps for `ms`.
    fn unit_rig(min: Option<i16>) -> (Coordinator, Vec<Port>, Bench<Guarded<'static, RoomUnit>>) {
        let mut b = Bench::new(guarded(false), |unit, uptime_s| unit.device.advance(uptime_s));
        let mut zones = mapped();
        zones.zones[0].set_normal(DeciCelsius(230));
        if let Some(min) = min {
            zones.zones[0].policy.min = DeciCelsius(min);
        }
        let mut ports = vec![Port::RoomUnit(core::mem::replace(&mut b.poller, RoomUnitPoller::new(1)))];
        let c = Coordinator::new(&BOARD, zones);
        // As the firmware keeps it there.
        unit(&mut ports[0]).want(c.config().wanted(1)).unwrap();
        (c, ports, b)
    }

    fn run_unit(
        c: &mut Coordinator,
        ports: &mut [Port],
        b: &mut Bench<Guarded<'static, RoomUnit>>,
        from: u64,
        to: u64,
    ) {
        for t in (from..=to).step_by(1_000) {
            core::mem::swap(&mut b.poller, unit(&mut ports[0]));
            b.run_until(t);
            core::mem::swap(&mut b.poller, unit(&mut ports[0]));
            c.advance(t, ports);
        }
    }

    #[test]
    fn a_hold_given_while_the_unit_is_in_safe_mode_reaches_it_after_and_waits_unseen() {
        let (mut c, mut ports, mut b) = unit_rig(None);
        run_unit(&mut c, &mut ports, &mut b, 1_500, 40_500);
        b.restart(guarded(true));
        run_unit(&mut c, &mut ports, &mut b, 41_500, 60_500);
        let hold = ZoneCommand::Hold { value: DeciCelsius(210), seconds: 7_200 };
        assert!(c.command(&ports, 0, hold));
        run_unit(&mut c, &mut ports, &mut b, 61_500, 90_500);
        assert_eq!(c.down_pending(&ports, 90_500), 0, "nothing the tool can wait for");
        b.restart(guarded(false));
        run_unit(&mut c, &mut ports, &mut b, 91_500, 130_500);
        let remaining = unit(&mut ports[0]).word(ru::OVERRIDE_REMAINING.addr).unwrap();
        assert!(remaining > 7_000, "held for {remaining} s");
        assert_eq!(unit(&mut ports[0]).word(ru::SETPOINT_EFFECTIVE.addr), Some(210));
    }

    #[test]
    fn a_unit_back_from_a_short_safe_mode_gets_its_limits_again() {
        for stay in [2_000, 5_000, 12_000, 25_000] {
            let (mut c, mut ports, mut b) = unit_rig(Some(160));
            run_unit(&mut c, &mut ports, &mut b, 1_500, 40_500);
            assert_eq!(unit(&mut ports[0]).word(ru::SETPOINT_MIN.addr), Some(160), "before");
            b.restart(guarded(true));
            run_unit(&mut c, &mut ports, &mut b, 41_500, 41_500 + stay);
            b.restart(guarded(false));
            let from = 42_500 + stay;
            run_unit(&mut c, &mut ports, &mut b, from, from + 120_000);
            assert_eq!(unit(&mut ports[0]).word(ru::SETPOINT_MIN.addr), Some(160), "after {stay} ms in safe mode");
        }
    }

    /// K1 over a child on its port 1 that runs in safe mode from `from` to
    /// `to`: the child, as it is then.
    fn run_safe(k1: &mut Coordinator, k1_ports: &mut [Port], from: u64, to: u64) -> Coordinator {
        let mut safe = Coordinator::new(&BOARD, Config::DEFAULT);
        safe.set_condition(Condition::SafeMode, true);
        let mut req = [0u8; MAX_ADU];
        for now in (from..to).step_by(20) {
            if (now - from).is_multiple_of(1_000) {
                k1.advance(now, k1_ports);
                safe.advance(now - from, &mut []);
            }
            let Port::Coordinator(child) = &mut k1_ports[0] else { unreachable!() };
            if let Some((_, n)) = (child.due_ms() <= now).then(|| child.request(now, &mut req)).flatten() {
                let reply = bus(&mut Guarded { device: &mut safe.bank(&[], now - from), safe: true }, &req[..n]);
                child.reply(now + 20, Ok(adu(&reply)));
            }
        }
        safe
    }

    /// K1 and K2, zone 0's unit on K2's port 1, both agreed on 23.0 °C by
    /// 12 s.
    fn agreed_tree() -> (Coordinator, Vec<Port>, Coordinator, Vec<Port>) {
        let mut config = Config::DEFAULT;
        config.zones[0].set_unit(Path::from_hops(&[1, 1]).unwrap());
        config.zones[0].set_normal(DeciCelsius(230));
        let mut k1 = Coordinator::new(&BOARD, config);
        let mut k1_ports = vec![Port::Coordinator(ChildPoller::new(1))];
        let mut b = bench();
        b.run_until(1_500);
        let (mut k2, mut k2_ports) = (Coordinator::new(&BOARD, mapped()), vec![Port::RoomUnit(b.poller)]);
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (0, 12_000, 0));
        assert_eq!(k2.config().zones[0].normal, DeciCelsius(230));
        (k1, k1_ports, k2, k2_ports)
    }

    fn child(ports: &mut [Port]) -> &mut ChildPoller {
        let Port::Coordinator(child) = &mut ports[0] else { unreachable!() };
        child
    }

    #[test]
    fn a_child_in_safe_mode_is_restarted_from_above_and_takes_nothing_else() {
        let (mut k1, mut k1_ports, ..) = agreed_tree();
        run_safe(&mut k1, &mut k1_ports, 12_000, 60_000);
        assert!(child(&mut k1_ports).in_safe_mode());
        let k2 = Path::from_hops(&[1]).unwrap();
        // A restart is a way out of safe mode: its `cmd` is written there.
        k1.board_command(&k1_ports, BoardSetting::restart(k2), 0).unwrap();
        let mut safe = run_safe(&mut k1, &mut k1_ports, 60_000, 70_000);
        assert_eq!(safe.take_command(), Some(Command::Reboot));
        assert_eq!(k1.down_pending(&k1_ports, 70_000) & down_pending::BOARD, 0, "sent, and done with");
        let length = BoardSetting::of(k2, co::MIN_OPEN_LENGTH.addr, 100).unwrap();
        assert_eq!(k1.board_command(&k1_ports, length, 0), Err(Exception::GatewayPathUnavailable));
    }

    #[test]
    fn a_zone_write_waiting_as_a_child_enters_safe_mode_does_not_make_it_stale() {
        let (mut k1, mut k1_ports, _, _) = agreed_tree();
        let mut job = crate::poll::child::Job::new(0);
        job.push(co::NORMAL_SETPOINT.addr, &[215]);
        child(&mut k1_ports).write(job);
        let failed = child(&mut k1_ports).counters().failed_polls;
        run_safe(&mut k1, &mut k1_ports, 12_000, 60_000);
        let child = child(&mut k1_ports);
        assert!(child.in_safe_mode() && !child.is_stale(), "it can be sent an image");
        assert!(child.counters().failed_polls <= failed + 1);
        assert_eq!(child.down_pending(), 0, "nothing waits for it");
    }

    #[test]
    fn a_setpoint_changed_above_during_a_childs_safe_mode_goes_down_after() {
        let (mut k1, mut k1_ports, k2, mut k2_ports) = agreed_tree();
        run_safe(&mut k1, &mut k1_ports, 12_000, 40_000);
        assert!(k1.set_normal(0, DeciCelsius(180), By::Bus));
        run_safe(&mut k1, &mut k1_ports, 40_000, 70_000);
        // Back with its own settings, the old setpoint among them.
        let mut back = Coordinator::new(&BOARD, *k2.config());
        run_tree(&mut k1, &mut k1_ports, &mut back, &mut k2_ports, (70_000, 100_000, 70_000));
        let normal = |c: &Coordinator| c.config().zones[0].normal;
        assert_eq!((normal(&k1), normal(&back)), (DeciCelsius(180), DeciCelsius(180)));
    }

    #[test]
    fn a_parent_that_restarts_during_a_childs_safe_mode_still_sends_its_change_down() {
        // As for a new release, which the parent boots first. A parent with
        // no setpoint of its own takes the child's, as ever.
        for (set, after) in [(Some(180), 180), (None, 230)] {
            let (mut k1, mut k1_ports, k2, mut k2_ports) = agreed_tree();
            run_safe(&mut k1, &mut k1_ports, 12_000, 40_000);
            let mut config = Config::DEFAULT;
            config.zones[0].set_unit(Path::from_hops(&[1, 1]).unwrap());
            if let Some(value) = set {
                assert!(k1.set_normal(0, DeciCelsius(value), By::Page));
                config = stored_and_read(k1.config());
            }
            let mut k1 = Coordinator::new(&BOARD, config);
            let mut k1_ports = vec![Port::Coordinator(ChildPoller::new(1))];
            run_safe(&mut k1, &mut k1_ports, 40_000, 70_000);
            let mut back = Coordinator::new(&BOARD, *k2.config());
            run_tree(&mut k1, &mut k1_ports, &mut back, &mut k2_ports, (70_000, 100_000, 70_000));
            let normal = |c: &Coordinator| c.config().zones[0].normal.0;
            assert_eq!((normal(&k1), normal(&back)), (after, after));
        }
    }

    #[test]
    fn actuators_moved_off_a_child_during_its_safe_mode_are_cleared_on_it_after() {
        let (mut k1, mut k1_ports, mut k2, mut k2_ports) = agreed_tree();
        let on = |port: u8| Actuators { board: Path::from_hops(&[port]).unwrap(), channels: 1, ..Actuators::NONE };
        assert!(k1.change_zone(7, By::Bus, |zone| zone.set_actuators(on(1))));
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (13_000, 40_000, 0));
        assert_eq!(k2.config().zones[7].actuators.channels, 1);
        run_safe(&mut k1, &mut k1_ports, 40_000, 60_000);
        assert!(k1.change_zone(7, By::Bus, |zone| zone.set_actuators(on(2))));
        run_safe(&mut k1, &mut k1_ports, 60_000, 80_000);
        let mut back = Coordinator::new(&BOARD, *k2.config());
        run_tree(&mut k1, &mut k1_ports, &mut back, &mut k2_ports, (80_000, 120_000, 80_000));
        assert!(back.config().zones[7].actuators.is_none(), "the channel is the other board's now");
    }

    #[test]
    fn a_command_waits_for_a_child_that_comes_back_stale_in_safe_mode() {
        // The child is silent for this long: stale, or failing only once.
        for silent in [10_000, 1_500, 100] {
            let (mut k1, mut k1_ports, k2, mut k2_ports) = agreed_tree();
            let mut req = [0u8; MAX_ADU];
            for now in (12_000..12_000 + silent).step_by(20) {
                let child = child(&mut k1_ports);
                if (child.due_ms() <= now).then(|| child.request(now, &mut req)).flatten().is_some() {
                    child.reply(now + 20, Err(crate::poll::Failure::Timeout));
                }
            }
            assert!(k1.command(&k1_ports, 0, ZoneCommand::Set(DeciCelsius(195))));
            let from = 12_000 + silent;
            run_safe(&mut k1, &mut k1_ports, from, from + 30_000);
            let mut back = Coordinator::new(&BOARD, *k2.config());
            let from = from + 30_000;
            run_tree(&mut k1, &mut k1_ports, &mut back, &mut k2_ports, (from, from + 30_000, from));
            assert_eq!(back.config().zones[0].normal, DeciCelsius(195), "silent for {silent} ms");
        }
    }

    #[test]
    fn a_zone_set_up_on_a_child_long_after_its_safe_mode_keeps_its_own_setpoint() {
        let (mut k1, mut k1_ports, k2, mut k2_ports) = agreed_tree();
        assert!(k1.set_normal(9, DeciCelsius(180), By::Bus));
        run_safe(&mut k1, &mut k1_ports, 12_000, 40_000);
        let mut back = Coordinator::new(&BOARD, *k2.config());
        run_tree(&mut k1, &mut k1_ports, &mut back, &mut k2_ports, (40_000, 70_000, 40_000));
        // On the child itself: zone 9 is the unit on its port 2, until now
        // zone 1's.
        assert!(back.change_zone(1, By::Bus, |zone| zone.set_unit(Path::HERE)));
        assert!(back.change_zone(9, By::Bus, |zone| {
            zone.set_unit(Path::from_hops(&[2]).unwrap());
            zone.set_normal(DeciCelsius(210));
        }));
        k2_ports.push(Port::of::<1>(PortMode::RoomUnit));
        run_tree(&mut k1, &mut k1_ports, &mut back, &mut k2_ports, (71_000, 110_000, 40_000));
        let normal = |c: &Coordinator| c.config().zones[9].normal.0;
        assert_eq!((normal(&k1), normal(&back)), (210, 210));
    }

    #[test]
    fn a_command_waiting_for_a_child_in_safe_mode_is_not_waited_for() {
        let (mut k1, mut k1_ports, _, _) = agreed_tree();
        run_safe(&mut k1, &mut k1_ports, 12_000, 30_000);
        assert!(k1.command(&k1_ports, 0, ZoneCommand::Set(DeciCelsius(195))));
        run_safe(&mut k1, &mut k1_ports, 30_000, 60_000);
        assert_eq!(k1.down_pending(&k1_ports, 60_000), 0);
    }

    #[test]
    fn a_child_that_restarts_with_a_zone_moved_away_gives_none_of_its_setpoint() {
        let (mut k1, mut k1_ports, k2, mut k2_ports) = agreed_tree();
        assert!(k1.change_zone(7, By::Bus, |zone| {
            zone.set_unit(Path::from_hops(&[1, 2]).unwrap());
            zone.set_normal(DeciCelsius(220));
        }));
        let mut k2 = Coordinator::new(&BOARD, *k2.config());
        assert!(k2.change_zone(1, By::Bus, |zone| zone.set_unit(Path::HERE)));
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (13_000, 40_000, 0));
        assert_eq!(k2.config().zones[7].normal.0, 220);
        assert!(k1.change_zone(7, By::Bus, |zone| zone.set_unit(Path::from_hops(&[2]).unwrap())));
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (41_000, 60_000, 0));
        // Swapped for a board that holds another setpoint for the zone.
        let mut config = *k2.config();
        config.zones[7].set_normal(DeciCelsius(170));
        let mut other = Coordinator::new(&BOARD, config);
        run_tree(&mut k1, &mut k1_ports, &mut other, &mut k2_ports, (61_000, 100_000, 61_000));
        assert_eq!(k1.config().zones[7].normal.0, 220);
    }

    #[test]
    fn a_setpoint_on_its_way_as_the_child_crashes_goes_down_after() {
        let (mut k1, mut k1_ports, k2, mut k2_ports) = agreed_tree();
        // The job is made, and the child is gone before it takes it.
        assert!(k1.set_normal(0, DeciCelsius(180), By::Bus));
        let mut away = Coordinator::new(&BOARD, *k2.config());
        let mut req = [0u8; MAX_ADU];
        for now in (12_000..20_000).step_by(20) {
            if now % 1_000 == 0 {
                k1.advance(now, &mut k1_ports);
            }
            let child = child(&mut k1_ports);
            let Some((request, n)) = (child.due_ms() <= now).then(|| child.request(now, &mut req)).flatten() else {
                continue;
            };
            if matches!(request, crate::poll::child::Request::ZoneWrite(..)) {
                child.reply(now + 20, Err(crate::poll::Failure::Timeout));
                break;
            }
            let reply = bus(&mut away.bank(&k2_ports, now), &req[..n]);
            child.reply(now + 20, Ok(adu(&reply)));
        }
        run_safe(&mut k1, &mut k1_ports, 20_000, 50_000);
        let mut back = Coordinator::new(&BOARD, *k2.config());
        run_tree(&mut k1, &mut k1_ports, &mut back, &mut k2_ports, (50_000, 80_000, 50_000));
        let normal = |c: &Coordinator| c.config().zones[0].normal;
        assert_eq!((normal(&k1), normal(&back)), (DeciCelsius(180), DeciCelsius(180)));
    }

    /// The stored form of `config`'s zone 0, as K1 reads it at its start.
    pub(crate) fn stored_and_read(config: &Config) -> Config {
        let mut buf = [0; 1024];
        let mut w = heatbus_store::entries::Writer::new(&mut buf).unwrap();
        heatbus_store::entries::Settings::encode(&config.zones[0], &mut w).unwrap();
        let mut read = *config;
        read.zones[0] = heatbus_store::entries::Settings::from_payload(w.finish());
        read
    }

    /// Zone 0's Normal and level 1 on K1 and on K2.
    fn temperatures(t: &Tree) -> [(i16, Option<i16>); 2] {
        [0, 1].map(|i| {
            let zone = &t.k[i].config().zones[0];
            (zone.normal.0, zone.others[0].map(|value| value.0))
        })
    }

    /// A tree whose zone 0 has a level beside Normal, 21.0 °C, both
    /// temperatures agreed on.
    fn tree_with_a_level() -> Tree {
        let mut t = Tree::new();
        let mut bank = t.k[0].bank(&t.ports[0], 0);
        write(&mut bank, co::NORMAL_SETPOINT.addr, &[180]).unwrap();
        write(&mut bank, LEVEL_1, &[210]).unwrap();
        t.run(20_000);
        assert_eq!(temperatures(&t), [(180, Some(210)); 2]);
        assert!(!t.k[0].config().zones[0].owed.any(), "the child holds both");
        t
    }

    fn change_both(t: &mut Tree) {
        let mut bank = t.k[0].bank(&t.ports[0], t.now);
        write(&mut bank, co::NORMAL_SETPOINT.addr, &[195]).unwrap();
        write(&mut bank, LEVEL_1, &[225]).unwrap();
        let changed = t.k[0].config().zones[0].changed;
        assert_eq!([Level::NORMAL, Level::new(1).unwrap()].map(|level| changed.of(level).by), [By::Bus; 2]);
    }

    // Bench, 17.12.2026: K1, changed 0.2 s before `cmd = reboot`, took K2's
    // older temperature ten seconds after it was back.
    #[test]
    fn a_change_made_just_before_the_parent_restarts_goes_down_after() {
        // Whatever of it was on its way, or already there.
        for delay in (100..2_000).step_by(100) {
            let mut t = tree_with_a_level();
            change_both(&mut t);
            t.run(delay);
            let stored = stored_and_read(t.k[0].config());
            t.restart_root(&stored);
            t.run(20_000);
            assert_eq!(temperatures(&t), [(195, Some(225)); 2], "restarted after {delay} ms");
        }
        let mut t = tree_with_a_level();
        change_both(&mut t);
        let stored = stored_and_read(t.k[0].config());
        t.restart_root(&stored);
        t.run(20_000);
        assert_eq!(temperatures(&t), [(195, Some(225)); 2]);
        // Held below: what K1 stores next owes nothing, so after another
        // restart a turn made at the wall meanwhile wins.
        assert!(t.k[0].take_changes().zone(0), "stored without what was owed");
        let stored = stored_and_read(t.k[0].config());
        t.turn(170);
        t.until(|t| temperatures(t)[1].0 == 170);
        t.restart_root(&stored);
        t.run(20_000);
        assert_eq!(temperatures(&t), [(170, Some(225)); 2]);
    }

    #[test]
    fn a_change_made_while_the_child_is_out_of_reach_goes_down_once_it_is_back() {
        // Removed after two minutes or so; the parent restarted or not.
        for restarted in [false, true] {
            let mut t = tree_with_a_level();
            t.cut[0] = true;
            t.run(200_000);
            change_both(&mut t);
            t.run(5_000);
            if restarted {
                let stored = stored_and_read(t.k[0].config());
                t.restart_root(&stored);
                t.run(5_000);
            }
            t.cut[0] = false;
            t.run(40_000);
            assert_eq!(temperatures(&t), [(195, Some(225)); 2], "restarted: {restarted}");
        }
    }

    /// The child refuses the write before the levels': the parent had marked
    /// them as agreed as it handed the job over, and took the child's older
    /// ones as a change at the wall.
    #[test]
    fn a_change_whose_write_was_refused_is_not_taken_back_from_the_child() {
        let (mut k1, mut k1_ports, mut k2, mut k2_ports) = agreed_tree();
        let normals = |k1: &Coordinator, k2: &Coordinator| [k1, k2].map(|k| k.config().zones[0].normal.0);
        assert!(k1.change_zone(0, By::Bus, |zone| {
            zone.condensation_max = DeciCelsius(230);
            zone.set = zone.set.with(crate::config::GUARD_MAX);
            zone.set_normal(DeciCelsius(180));
        }));
        let mut req = [0u8; MAX_ADU];
        let mut refused = false;
        for now in (12_000..20_000).step_by(20) {
            if now % 1_000 == 0 {
                k1.advance(now, &mut k1_ports);
            }
            let child = child(&mut k1_ports);
            let Some((request, n)) = (child.due_ms() <= now).then(|| child.request(now, &mut req)).flatten() else {
                continue;
            };
            if matches!(request, crate::poll::child::Request::ZoneWrite(_, 0)) {
                child.reply(now + 20, Ok(adu(&[1, 0x90, 3, 0, 0])));
                refused = true;
                break;
            }
            let reply = bus(&mut k2.bank(&k2_ports, now), &req[..n]);
            child.reply(now + 20, Ok(adu(&reply)));
        }
        assert!(refused);
        // Something else moves on the child, so its zones are looked at again.
        assert!(k2.change_zone(5, By::Bus, |zone| zone.set_normal(DeciCelsius(200))));
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (20_000, 60_000, 0));
        assert_eq!(normals(&k1, &k2)[0], 180, "the parent's stands");
        // A change made below after it is newer, and is taken.
        assert!(k2.change_zone(0, By::Wall, |zone| zone.set_normal(DeciCelsius(210))));
        run_tree(&mut k1, &mut k1_ports, &mut k2, &mut k2_ports, (60_000, 90_000, 0));
        assert_eq!(normals(&k1, &k2), [210, 210]);
    }

    #[test]
    fn a_setpoint_changed_below_before_a_child_restarts_still_goes_up() {
        let (mut k1, mut k1_ports, k2, mut k2_ports) = agreed_tree();
        let mut config = *k2.config();
        config.zones[0].set_normal(DeciCelsius(210));
        let mut back = Coordinator::new(&BOARD, config);
        run_tree(&mut k1, &mut k1_ports, &mut back, &mut k2_ports, (12_000, 40_000, 12_000));
        let normal = |c: &Coordinator| c.config().zones[0].normal;
        assert_eq!((normal(&k1), normal(&back)), (DeciCelsius(210), DeciCelsius(210)));
    }

    #[test]
    fn a_child_back_from_safe_mode_takes_the_rollouts_pause_and_retry_and_a_waiting_command() {
        let (mut k1, mut k1_ports, k2, mut k2_ports) = agreed_tree();
        run_safe(&mut k1, &mut k1_ports, 12_000, 30_000);
        child(&mut k1_ports).want_rollout(true, 4, 0);
        assert!(k1.command(&k1_ports, 0, ZoneCommand::Set(DeciCelsius(195))));
        run_safe(&mut k1, &mut k1_ports, 30_000, 60_000);
        let mut back = Coordinator::new(&BOARD, *k2.config());
        run_tree(&mut k1, &mut k1_ports, &mut back, &mut k2_ports, (60_000, 90_000, 60_000));
        let mut rollout = [0; 2];
        back.bank(&k2_ports, 30_000).read(co::ROLLOUT_PAUSE.addr, &mut rollout).unwrap();
        assert_eq!(rollout, [1, 4]);
        assert_eq!(back.config().zones[0].normal, DeciCelsius(195), "the command waited, and went down");
    }

    #[test]
    fn a_change_at_the_wall_that_stands_in_auto_outlives_the_units_restart() {
        let (mut c, mut b) = scheduled();
        b.run_until(38_000);
        with_port(&mut b, |ports| c.advance(38_000, ports));
        b.device.write(ru::SETPOINT_BASELINE.addr, &[225]).unwrap();
        for t in (39_000..=42_000).step_by(1_000) {
            b.run_until(t);
            with_port(&mut b, |ports| c.advance(t, ports));
        }
        assert_eq!(setpoint(&b).0, 225);
        b.restart(bench().device);
        b.device.write(ru::SETPOINT_BASELINE.addr, &[225]).unwrap();
        for t in (43_000..=50_000).step_by(1_000) {
            b.run_until(t);
            with_port(&mut b, |ports| c.advance(t, ports));
        }
        assert_eq!(setpoint(&b).0, 225, "the unit kept it, and no base changed since");
    }

    #[test]
    fn the_parent_sets_the_clock_through_utc_time() {
        use heatbus_registers::enums::ClockStatus;
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 10_000);
        assert_eq!(read(&mut bank, co::UTC_TIME.addr, 3).unwrap(), [0xFFFF, 0xFFFF, ClockStatus::Unset.raw()]);
        assert_eq!(exception(write(&mut bank, co::UTC_TIME.addr, &[0xFFFF, 0xFFFF])), Exception::IllegalDataValue);
        write(&mut bank, co::UTC_TIME.addr, &[0x3000, 0x0000]).unwrap();
        let mut bank = c.bank(&[], 12_500);
        assert_eq!(read(&mut bank, co::UTC_TIME.addr, 3).unwrap(), [0x3000, 0x0002, ClockStatus::Memory.raw()]);
        assert!(c.clock().rtc_write(12_500).is_some(), "the RTC follows, once one answers");
    }

    #[test]
    fn a_port_whose_device_was_never_found_raises_port_link() {
        use heatbus_registers::bits::error_flags;
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut b = bench();
        b.line = crate::poll::tests::Line::Drop;
        b.run_until(3_500);
        with_port(&mut b, |ports| c.advance(3_000, ports));
        let mut bank = c.bank(&[], 0);
        assert_eq!(read(&mut bank, co::ERROR_FLAGS.addr, 1).unwrap(), [error_flags::PORT_LINK]);
        assert_eq!(read(&mut bank, co::INVENTORY_COUNT.addr, 1).unwrap(), [0], "and it is in no inventory");
    }

    #[test]
    fn refresh_now_takes_a_path_it_holds_and_refuses_one_it_does_not() {
        let mut b = bench();
        b.run_until(1_500);
        let mut c = Coordinator::new(&BOARD, mapped());
        let ports = vec![Port::RoomUnit(b.poller), Port::RoomUnit(RoomUnitPoller::new(1))];
        let mut bank = c.bank(&ports, 1_500);
        let words = |hops: &[u8]| Path::from_hops(hops).unwrap().to_words();
        write(&mut bank, co::REFRESH_NOW.addr, &words(&[1])).unwrap();
        write(&mut bank, co::REFRESH_NOW.addr, &words(&[])).unwrap();
        for hops in [&[2][..], &[1, 1]] {
            let e = exception(write(&mut bank, co::REFRESH_NOW.addr, &words(hops)));
            assert_eq!(e, Exception::GatewayPathUnavailable, "{hops:?}");
        }
        let e = exception(write(&mut bank, co::REFRESH_NOW.addr, &[0, 0x0010]));
        assert_eq!(e, Exception::IllegalDataValue);
        assert_eq!(read(&mut bank, co::REFRESH_NOW.addr, 2).unwrap(), [0, 0], "write-only");
        assert_eq!(c.take_refresh().collect::<Vec<_>>(), [0], "port 1, once");
        assert_eq!(c.take_refresh().count(), 0);
    }

    #[test]
    fn a_path_it_does_not_hold_is_unknown_and_the_window_answers_0a() {
        let mut b = bench();
        b.run_until(1_500);
        let mut c = Coordinator::new(&BOARD, mapped());
        let ports = vec![Port::RoomUnit(b.poller), Port::RoomUnit(RoomUnitPoller::new(1))];
        let mut bank = c.bank(&ports, 1_500);
        let unknown = [SelectorStatus::UnknownPath.raw(), na::U16, 0];
        for hops in [&[2][..], &[3], &[1, 1]] {
            select(&mut bank, hops);
            assert_eq!(selection(&mut bank), unknown, "{hops:?}");
            let e = exception(read(&mut bank, co::RANGE_WINDOW.last, 1));
            assert_eq!(e, Exception::GatewayPathUnavailable, "{hops:?}");
        }
        assert_eq!(read(&mut bank, co::RANGE_WINDOW.first - 1, 1).unwrap(), [0], "next to the window");
        // A malformed path is refused, and the selector keeps its value.
        assert_eq!(exception(write(&mut bank, co::SELECTOR.addr, &[0, 0x0010])), Exception::IllegalDataValue);
        assert_eq!(exception(write(&mut bank, co::SELECTOR.addr + 1, &[1])), Exception::IllegalDataAddress);
        assert_eq!(bank.coordinator.selector(), Path::from_hops(&[1, 1]).unwrap());
    }

    #[test]
    fn the_coordinator_itself_is_the_empty_path() {
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        assert_eq!(selection(&mut bank), [SelectorStatus::Ready.raw(), 0, 0]);
        let window = read(&mut bank, co::RANGE_WINDOW.first, 3).unwrap();
        assert_eq!(window, read(&mut bank, 0, 3).unwrap());
    }

    #[test]
    fn the_rooms_layout_is_written_over_the_bus_and_goes_nowhere_else() {
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut wanted = Layout::DEFAULT;
        wanted.set_group(0, Name::of("Ground floor").unwrap(), &[1, 0]).unwrap();
        let before = c.config_version;
        for part in crate::layout::parts() {
            let words: Vec<u16> = part.clone().filter_map(|addr| wanted.word(addr)).collect();
            c.bank(&[], 0).write(part.start, &words).unwrap();
        }
        assert_eq!(c.config().layout, wanted);
        assert_eq!(c.config_version, before.wrapping_add(2), "a name, and the places");
        assert_eq!(c.down_changed, 0, "nothing on its way down");
        assert_eq!(c.take_changes(), Changes::LAYOUT);
        let mut words = [0; crate::layout::REGISTERS];
        c.bank(&[], 0).read(co::RANGE_LAYOUT.first, &mut words).unwrap();
        assert_eq!(words[0], u16::from_be_bytes(*b"Gr"));
        assert_eq!(words[96..98], [0x0101, 0x0100]);
        assert_eq!(c.bank(&[], 0).write(co::RANGE_LAYOUT.first, &[0x0901]), Err(Exception::IllegalDataValue));
        assert_eq!(c.config().layout, wanted);
    }

    #[test]
    fn writes_pending_on_the_selected_unit_show_in_its_flags() {
        use crate::poll::writes::Wanted;
        use crate::room_unit::Persistent;
        use heatbus_registers::enums::Accent;
        let mut b = bench();
        b.run_until(1_500);
        let mut appearance = Persistent::DEFAULT.appearance;
        appearance.accent = Accent::Blue;
        b.poller.want(Wanted { appearance: Some(appearance), ..Wanted::default() }).unwrap();
        let mut c = Coordinator::new(&BOARD, mapped());
        let ports = vec![Port::RoomUnit(b.poller)];
        let mut bank = c.bank(&ports, 1_500);
        select(&mut bank, &[1]);
        assert_eq!(selection(&mut bank)[2], pending_flags::APPEARANCE);
    }

    #[test]
    fn a_command_is_taken_once_and_an_unsupported_one_refused() {
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::CMD.addr, &[Command::Reboot.raw()]).unwrap();
        assert_eq!(
            exception(write(&mut bank, co::CMD.addr, &[Command::Bootloader.raw()])),
            Exception::IllegalDataValue
        );
        assert_eq!(exception(write(&mut bank, co::UPTIME.addr, &[0, 0])), Exception::IllegalDataAddress, "read only");
        assert_eq!(c.take_command(), Some(Command::Reboot));
        assert_eq!(c.take_command(), None);
    }

    /// `text` as `len` registers, padded with 0 bytes.
    fn text_words(text: &str, len: usize) -> Vec<u16> {
        let mut bytes = text.as_bytes().to_vec();
        bytes.resize(2 * len, 0);
        bytes.chunks(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect()
    }

    #[test]
    fn the_admin_page_shows_the_certificate_and_a_renewal_drops_its_key() {
        use heatbus_registers::enums::HttpsState;
        let mut c = Coordinator::new(&BOARD, mapped());
        c.set_https_key([9; network::KEY_BYTES]);
        assert!(c.take_changes().network(), "stored");
        let mut fingerprint = [0; 32];
        fingerprint[0] = 0xAB;
        fingerprint[31] = 0xCD;
        c.set_network_status(network::Status {
            https: HttpsState::Serving,
            fingerprint: Some(fingerprint),
            ..network::Status::OFF
        });
        let mut bank = c.bank(&[], 0);
        assert_eq!(read(&mut bank, co::HTTPS_STATE.addr, 2).unwrap(), [HttpsState::Serving.raw(), 0]);
        let shown = read(&mut bank, network::FINGERPRINT, 16).unwrap();
        assert_eq!((shown[0], shown[15]), (0xAB00, 0x00CD));
        assert_eq!(exception(write(&mut bank, network::FINGERPRINT, &[1])), Exception::IllegalDataAddress, "read only");
        assert_eq!(exception(write(&mut bank, co::HTTPS_RENEW.addr, &[2])), Exception::IllegalDataValue);
        write(&mut bank, co::HTTPS_RENEW.addr, &[1]).unwrap();
        assert_eq!(c.config().network.https_key(), None);
        assert!(c.take_changes().network(), "the key's entry goes");
    }

    #[test]
    fn the_admin_password_is_written_hashed_by_the_firmware_and_a_logout_drops_the_session_key() {
        use crate::admin::password::{PasswordHash, SALT_BYTES};
        let mut c = Coordinator::new(&BOARD, mapped());
        c.set_session_key(Some([4; crate::admin::session::KEY_BYTES]));
        let mut bank = c.bank(&[], 0);
        let words = text_words("correct horse", 32);
        assert_eq!(
            exception(write(&mut bank, network::ADMIN_PASSWORD, &words)),
            Exception::IllegalDataValue,
            "not the root"
        );
        write(&mut bank, co::ROOT.addr, &[1]).unwrap();
        write(&mut bank, network::ADMIN_PASSWORD, &words).unwrap();
        assert_eq!(read(&mut bank, network::ADMIN_PASSWORD, 32).unwrap(), [0; 32], "write-only");
        let set = read(&mut bank, co::NETWORK_SET.addr, 1).unwrap()[0];
        assert_eq!(set & network_set::ADMIN_PASSWORD, network_set::ADMIN_PASSWORD);
        let short = text_words("short", 32);
        assert_eq!(exception(write(&mut bank, network::ADMIN_PASSWORD, &short)), Exception::IllegalDataValue);
        let pending = *c.config().network.admin_password_pending().unwrap();
        c.set_admin_hash(&pending, PasswordHash::new(pending.as_str().as_bytes(), [1; SALT_BYTES], 10));
        assert!(c.config().network.admin_hash().unwrap().verify(b"correct horse"));
        assert_eq!(c.config().network.session_key(), None, "a new password logs everyone out");
        assert!(c.take_changes().network(), "the hash is stored");

        c.set_session_key(Some([5; crate::admin::session::KEY_BYTES]));
        let mut bank = c.bank(&[], 0);
        assert_eq!(exception(write(&mut bank, co::ADMIN_LOGOUT.addr, &[2])), Exception::IllegalDataValue);
        write(&mut bank, co::ADMIN_LOGOUT.addr, &[1]).unwrap();
        assert_eq!(c.config().network.session_key(), None);
        assert!(c.config().network.admin_hash().is_some(), "the password stays");
    }

    #[test]
    fn a_password_changed_on_the_page_takes_a_new_session_key_and_only_from_a_session_that_holds() {
        use crate::admin::password::{PasswordHash, SALT_BYTES};
        const KEY: usize = crate::admin::session::KEY_BYTES;
        let hash = |password: &str| PasswordHash::new(password.as_bytes(), [1; SALT_BYTES], 10);
        let mut c = Coordinator::new(&BOARD, mapped());
        write(&mut c.bank(&[], 0), co::ROOT.addr, &[1]).unwrap();
        c.set_session_key(Some([4; KEY]));
        let _ = c.take_changes();
        assert!(c.change_admin_password(hash("battery staple"), &[4; KEY], [5; KEY]));
        assert!(c.config().network.admin_hash().unwrap().verify(b"battery staple"));
        assert_eq!(c.config().network.session_key(), Some(&[5; KEY]));
        assert!(c.take_changes().network(), "stored");

        assert!(!c.change_admin_password(hash("too late"), &[4; KEY], [6; KEY]), "its session ended meanwhile");
        assert!(c.config().network.admin_hash().unwrap().verify(b"battery staple"));
        assert_eq!(c.config().network.session_key(), Some(&[5; KEY]));
    }

    #[test]
    fn a_wifi_on_trial_is_stored_only_once_a_page_came_over_it() {
        use crate::text::Text;
        let wifi = |ssid: &str| Wifi::of(Text::of(ssid).unwrap(), Text::of("correct horse").unwrap()).unwrap();
        let mut config = Config::DEFAULT;
        config.network = config.network.with_root(1).with_wifi(wifi("old"));
        let mut c = Coordinator::new(&BOARD, config);
        assert!(!c.try_wifi(wifi("old"), 0), "it is there already");
        assert!(c.try_wifi(wifi("new"), 0));
        assert_eq!(c.wifi(2_000), Some(wifi("new")));
        c.wifi_told(&wifi("new"), Ok(()), 5_000);
        assert_eq!(c.config().network.wifi(), Some(wifi("old")), "a restart is back on it");
        assert!(c.take_changes().is_empty());
        assert!(!c.wifi_reached(4_000) && c.wifi_reached(6_000));
        assert_eq!(c.config().network.wifi(), Some(wifi("new")));
        assert!(c.take_changes().network(), "stored");
        assert_eq!(c.wifi(7_000), Some(wifi("new")));

        // A write over the bus ends a trial; another setting's does not.
        assert!(c.try_wifi(wifi("third"), 10_000));
        c.set_ntp_server(Text::of("ntp.example").unwrap());
        assert!(c.wifi_trial().running());
        write(&mut c.bank(&[], 13_000), network::SSID, &text_words("cable", 16)).unwrap();
        assert_eq!(c.wifi(14_000), Some(wifi("cable")));
        assert!(!c.wifi_trial().running());
        // Off the root there is nothing to join.
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        assert!(!c.try_wifi(wifi("new"), 0));
    }

    #[test]
    fn the_network_page_sets_the_root_and_its_wifi_and_never_reads_the_password_back() {
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        let version = read(&mut bank, co::CONFIG_VERSION.addr, 1).unwrap()[0];
        write(&mut bank, co::ROOT.addr, &[1]).unwrap();
        write(&mut bank, network::SSID, &text_words("home", 16)).unwrap();
        write(&mut bank, network::PASSWORD, &text_words("correct horse", 32)).unwrap();
        assert_eq!(read(&mut bank, network::SSID, 2).unwrap(), text_words("home", 2));
        assert_eq!(read(&mut bank, network::PASSWORD, 32).unwrap(), [0; 32], "write-only");
        let set = network_set::ROOT | network_set::WIFI_SSID | network_set::WIFI_PASSWORD;
        assert_eq!(read(&mut bank, co::ROOT.addr, 2).unwrap(), [1, set]);
        assert_eq!(read(&mut bank, co::CONFIG_VERSION.addr, 1).unwrap()[0], version.wrapping_add(3));
        assert_eq!(
            exception(write(&mut bank, network::PASSWORD, &text_words("short", 32))),
            Exception::IllegalDataValue
        );
        assert_eq!(exception(write(&mut bank, co::ROOT.addr, &[2])), Exception::IllegalDataValue, "out of range");
        assert_eq!(exception(write(&mut bank, co::WIFI_STATE.addr, &[0])), Exception::IllegalDataAddress, "read only");
        assert_eq!(
            c.config().network.wifi().map(|w| w.ssid.as_str().to_owned() + w.password.as_str()),
            Some("homecorrect horse".to_owned())
        );
        assert!(c.take_changes().network());

        // What the firmware reports.
        c.set_network_status(network::Status {
            wifi: WifiState::Online,
            rssi_dbm: Some(-58),
            address: Some([10, 0, 0, 7]),
            ntp_synced_ms: Some(0),
            ntp_server: Some((NtpSource::Dhcp, [10, 0, 0, 1])),
            mqtt: heatbus_registers::enums::MqttState::Online,
            ..network::Status::OFF
        });
        let mut bank = c.bank(&[], 30_000);
        let status = read(&mut bank, co::WIFI_STATE.addr, 8).unwrap();
        let dhcp = NtpSource::Dhcp.raw();
        assert_eq!(
            status,
            [WifiState::Online.raw(), (-58i16).cast_unsigned(), 0x0A00, 0x0007, 30, dhcp, 0x0A00, 0x0001]
        );

        // A reset.
        write(&mut bank, co::ROOT.addr, &[na::U16]).unwrap();
        assert_eq!(
            read(&mut bank, co::ROOT.addr, 2).unwrap(),
            [0, network_set::WIFI_SSID | network_set::WIFI_PASSWORD]
        );
    }

    /// The house's settings and `house_set`.
    fn house(bank: &mut Bank<'_>) -> Vec<u16> {
        let mut words = read(bank, co::LANGUAGE.addr, 5).unwrap();
        words.extend(read(bank, co::HOUSE_SET.addr, 1).unwrap());
        words
    }

    /// `zone`, the selected zone's settings and `zone_set`.
    fn zone(bank: &mut Bank<'_>) -> Vec<u16> {
        let mut words = read(bank, co::ZONE.addr, 7).unwrap();
        words.extend(read(bank, co::ZONE_SET.addr, 1).unwrap());
        words
    }

    #[test]
    fn the_configuration_reads_the_values_in_effect_and_none_set() {
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        assert_eq!(house(&mut bank), [0, 0, 0, 0, 0, 0], "Polish, the rest the language's, amber");
        let unit = zone_set::ZONE_UNIT;
        assert_eq!(zone(&mut bank), [0, 50, 300, 0, 0, 1, 50, unit], "zone 0: 5.0–30.0 °C, for good, guarded at 5.0 K");
        assert_eq!(read(&mut bank, co::CONFIG_VERSION.addr, 1).unwrap(), [0]);
    }

    #[test]
    fn a_write_sets_a_setting_even_at_its_value_and_not_available_resets_it() {
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::LANGUAGE.addr, &[Language::English.raw()]).unwrap();
        write(&mut bank, co::ACCENT.addr, &[Accent::Amber.raw()]).unwrap();
        let set = house_set::LANGUAGE | house_set::ACCENT;
        assert_eq!(house(&mut bank), [1, 0, 0, 0, 0, set], "amber, the default's value, set");
        write(&mut bank, co::ACCENT.addr, &[Accent::Amber.raw()]).unwrap();
        assert_eq!(read(&mut bank, co::CONFIG_VERSION.addr, 1).unwrap(), [2], "the same again changes nothing");
        write(&mut bank, co::LANGUAGE.addr, &[na::U16]).unwrap();
        assert_eq!(house(&mut bank), [0, 0, 0, 0, 0, house_set::ACCENT], "reset to Polish");
        assert_eq!(read(&mut bank, co::CONFIG_VERSION.addr, 1).unwrap(), [3]);
        assert_eq!(exception(write(&mut bank, co::ACCENT.addr, &[99])), Exception::IllegalDataValue);
        assert_eq!(exception(write(&mut bank, co::HOUSE_SET.addr, &[0])), Exception::IllegalDataAddress, "read-only");

        let changes = c.take_changes();
        assert!(changes.house() && !changes.zone(0));
        assert_eq!(c.config().house.appearance.accent, Accent::Amber);
        assert!(c.take_changes().is_empty(), "taken once");
    }

    #[test]
    fn the_time_zone_is_set_as_a_whole_and_local_time_follows_it() {
        use heatbus_control::time::{DAYS_1970_TO_2000, LocalTime, days_from_civil};
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        // 2026-12-15 12:00 UTC, seconds since 2000.
        let days = (days_from_civil(2026, 12, 15) - DAYS_1970_TO_2000).cast_unsigned();
        let utc = days * 86_400 + 12 * 3_600;
        write(&mut bank, co::UTC_TIME.addr, &split(utc)).unwrap();
        assert_eq!(
            exception(write(&mut bank, co::DST_START.addr, &[360])),
            Exception::IllegalDataValue,
            "a sixth week"
        );
        // Sydney: summer time in December, +11:00.
        write(&mut bank, co::TZ_OFFSET.addr, &[600, 60, 1010, 120, 410, 180]).unwrap();
        let tz = house_set::TZ_OFFSET | house_set::DST_SAVE | house_set::DST_START;
        let set = tz | house_set::DST_START_TIME | house_set::DST_END | house_set::DST_END_TIME;
        assert_eq!(read(&mut bank, co::HOUSE_SET.addr, 1).unwrap(), [set]);
        let local = c.clock().local(0, &c.config().house.time_zone()).unwrap();
        assert_eq!(local, LocalTime::new(1, 23, 0), "Tuesday 23:00 AEDT");
        assert!(c.take_changes().house());
    }

    #[test]
    fn a_zones_name_is_written_and_read_on_its_page_and_kept_valid() {
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        let salon = Name::of("Łazienka").unwrap();
        let words: Vec<u16> = (0..NAME_REGISTERS).map(|i| salon.word(i)).collect();
        write(&mut bank, co::ZONE.addr, &[2]).unwrap();
        write(&mut bank, NAME, &words).unwrap();
        assert_eq!(read(&mut bank, NAME, 12).unwrap(), words);
        assert_eq!(read(&mut bank, co::CONFIG_VERSION.addr, 1).unwrap(), [1], "choosing a zone changes nothing");
        write(&mut bank, co::ZONE.addr, &[3]).unwrap();
        assert_eq!(read(&mut bank, NAME, 12).unwrap(), [0; 12], "another zone: none");
        write(&mut bank, co::ZONE.addr, &[2]).unwrap();
        let cut = u16::from_be_bytes([0xC5, 0x41]);
        assert_eq!(exception(write(&mut bank, NAME, &[cut])), Exception::IllegalDataValue, "not UTF-8");
        assert_eq!(exception(write(&mut bank, NAME + 11, &[0, 0])), Exception::IllegalDataAddress, "past it");
        write(&mut bank, NAME + 2, &[0; 10]).unwrap();
        assert_eq!(c.config().zones[2].name.as_str(), "Łaz", "its first 2 registers");
        assert!(c.take_changes().zone(2));
    }

    #[test]
    fn a_zone_is_chosen_and_set_in_one_request() {
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::ZONE.addr, &[3, 160, 240, 7_200]).unwrap();
        let set = zone_set::SETPOINT_MIN | zone_set::SETPOINT_MAX | zone_set::OVERRIDE_DURATION;
        assert_eq!(zone(&mut bank), [3, 160, 240, 7_200, 0, 1, 50, set]);
        write(&mut bank, co::CONDENSATION_GUARD.addr, &[0, 30]).unwrap();
        write(&mut bank, co::SETPOINT_MIN.addr, &[na::I16.cast_unsigned()]).unwrap();
        let set = (set - zone_set::SETPOINT_MIN) | zone_set::CONDENSATION_GUARD | zone_set::CONDENSATION_MARGIN;
        assert_eq!(zone(&mut bank), [3, 50, 240, 7_200, 0, 0, 30, set], "the minimum reset to 5.0 °C");
        write(&mut bank, co::ZONE.addr, &[0]).unwrap();
        assert_eq!(zone(&mut bank), [0, 50, 300, 0, 0, 1, 50, zone_set::ZONE_UNIT], "zone 0 untouched");
        assert_eq!(exception(write(&mut bank, co::ZONE.addr, &[48])), Exception::IllegalDataValue, "48 zones");

        // The guard's limit, a place of its own on the page.
        write(&mut bank, co::ZONE.addr, &[3]).unwrap();
        assert_eq!(read(&mut bank, co::CONDENSATION_MAX.addr, 1).unwrap(), [220]);
        write(&mut bank, co::CONDENSATION_MAX.addr, &[240]).unwrap();
        assert_eq!(read(&mut bank, co::CONDENSATION_MAX.addr, 1).unwrap(), [240]);
        assert_eq!(read(&mut bank, co::ZONE_SET.addr, 1).unwrap(), [set | zone_set::CONDENSATION_MAX]);
        assert_eq!(exception(write(&mut bank, co::CONDENSATION_MAX.addr, &[301])), Exception::IllegalDataValue);

        let changes = c.take_changes();
        assert_eq!(c.config().zones[3].condensation_max, DeciCelsius(240));
        assert!(changes.zone(3) && !changes.zone(0) && !changes.house());
        let three = c.config().zones[3];
        assert_eq!((three.policy.min, three.policy.max, three.guard()), (DeciCelsius(50), DeciCelsius(240), None));
    }

    #[test]
    fn limits_that_would_cross_are_refused_and_nothing_changes() {
        let mut c = Coordinator::new(&BOARD, mapped());
        let mut bank = c.bank(&[], 0);
        write(&mut bank, co::ZONE.addr, &[3, 160, 240]).unwrap();
        assert_eq!(exception(write(&mut bank, co::SETPOINT_MIN.addr, &[250])), Exception::IllegalDataValue);
        assert_eq!(exception(write(&mut bank, co::ZONE.addr, &[5, 250, 240])), Exception::IllegalDataValue);
        assert_eq!(zone(&mut bank)[..3], [3, 160, 240], "zone 3 still chosen, as it was");
        // Both limits in one request may move past each other.
        write(&mut bank, co::SETPOINT_MIN.addr, &[250, 280]).unwrap();
        assert_eq!(zone(&mut bank)[..3], [3, 250, 280]);
        assert_eq!(read(&mut bank, co::CONFIG_VERSION.addr, 1).unwrap(), [2]);
    }
}
