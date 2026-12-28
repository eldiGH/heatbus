//! A simulated house for the admin page (`docs/notes/admin-page.md`): two
//! floors, a coordinator each. The root, K1, has a room unit on each of
//! its ports 1 to 4 and the child coordinator, K2, on its port 5; K2 has a
//! room unit on each of its ports 1 to 5. Ten zones: nine rooms, and one
//! with a name and no unit yet. Each zone's loops are on a channel of its
//! floor's coordinator, the living room's two on two; the upper bathroom's
//! are on the root's, the guest room's actuators of the other type than
//! the house's, and the root's manifold has a minimum open pipe length, so
//! the page has every kind of channel to show. K2 has a name, which the
//! root keeps and passes down to it; the root has none. Every device runs the firmware's own
//! model: the coordinators `heatbus_node::coordinator`, the units [`Sim`].
//! The links are in memory, a transaction a port every step: each request
//! goes through the poller's master codec, `serve` and back, as on a wire.
//!
//! [`House::play_rollout`] plays a release's rollout on it, for the release's
//! card on Devices: the coordinators run the release already, the root still on
//! its trial, and the room units, a version behind, are sent it, hold it
//! until the root's go, try it and restart on it, the child's ten seconds
//! after the root's. It is a script, not the firmware's rollout: it tells
//! each coordinator what its ports' senders would
//! (`Coordinator::set_rollout`), and so stops while the root's rollout is
//! paused, and where one unit is to fail, halts until the root's retry.
//!
//! The contract: call [`House::step`] every few ms with the time since the
//! house started.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use heatbus_control::condensation::Guard;
use heatbus_control::levels::{self, HALF_HOURS, HALF_HOURS_PER_DAY, Level, Others};
use heatbus_node::changed::By;
use heatbus_node::clock::UNIX_2000_S;
use heatbus_node::config::{Actuators, Config, DRIVE};
use heatbus_node::coordinator::{Board, Coordinator};
use heatbus_node::crash::Crash;
use heatbus_node::name::Name;
use heatbus_node::poll::{Failure, Port};
use heatbus_node::stored::Set;
use heatbus_node::text::Text;
use heatbus_node::update::Standing;
use heatbus_node::update::rollout::View;
use heatbus_protocol::path::Path;
use heatbus_protocol::rtu::{Adu, Direction, MAX_ADU, Receiver};
use heatbus_protocol::slave::serve;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::bits::zone_flags::OPEN;
use heatbus_registers::enums::{
    Command, CrashKind, PortMode, RolloutOutcome, RolloutState, UpdateError, UpdateState, ZoneControl,
};

use crate::broker;
use crate::env::SensorState;
use crate::sim::{FW_VERSION, Sim};
use crate::wifi::{self, Air};

/// What stands in for the root's image where the page asks for the file a
/// panic named (`heatbus_node::crash::find_file`): paths as an image holds
/// them.
pub const SOURCES: &[u8] = b"crates/node/src/poll/child.rs\0crates/node/src/coordinator/mod.rs\0";
/// The file the simulated child's panic names, one of [`SOURCES`].
const CRASHED_IN: &str = "crates/node/src/poll/child.rs";

/// The simulated coordinators' board: five master ports and an uplink.
pub static BOARD: Board = Board {
    fw_version: heatbus_node::fw_version(env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR")),
    commands: &[Command::Reboot],
    ports: &[MASTER, MASTER, MASTER, MASTER, MASTER, &[PortMode::UplinkSlave]],
    channels: 8,
};

/// The same with three master ports more, which nothing is connected to
/// (`--spare-ports`): a board as a house has them, not every port used.
pub static SPARE_BOARD: Board = Board {
    fw_version: BOARD.fw_version,
    commands: BOARD.commands,
    ports: &[MASTER, MASTER, MASTER, MASTER, MASTER, MASTER, MASTER, MASTER, &[PortMode::UplinkSlave]],
    channels: BOARD.channels,
};

/// The modes a master port of the board takes.
const MASTER: &[PortMode] = &[PortMode::RoomUnit, PortMode::UplinkMaster];

/// The root's port its child coordinator is on, from 1: the one after its
/// own room units'.
const CHILD_PORT: u8 = 5;

/// What the child coordinator is called; the root has no name.
const CHILD_NAME: &str = "Upper floor";

const _: () = {
    let (mut own, mut k) = (0, 0);
    while k < ROOMS.len() {
        if ROOMS[k].unit.len() == 1 {
            own += 1;
        }
        k += 1;
    }
    assert!(own + 1 == CHILD_PORT as usize, "the child's port follows the root's own room units'");
    assert!(BOARD.ports.len() > CHILD_PORT as usize, "the board has the child's port, and one to a parent after it");
};

/// What a zone's week holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Week {
    /// Normal alone: its setpoint all week.
    Empty,
    /// 2.0 °C under Normal from 22:00 to 06:00, by the week "Nights" that
    /// rooms share.
    Night,
    /// 2.0 °C under Normal but for 06:00 to 08:00 and
    /// 17:00 to 22:00.
    Day,
}

/// A zone of the house.
struct Room {
    name: &'static str,
    /// Its unit's path from the root, none for a zone with no unit yet.
    unit: &'static [u8],
    /// Its manual setpoint, 0.1 °C.
    setpoint: i16,
    week: Week,
    /// Its room's temperature at the start, °C.
    start: f64,
    /// Whether its actuators are on the root's channels, else on the
    /// child's.
    on_root: bool,
    /// Its channels there, bit c for channel c.
    channels: u32,
    /// The length of the loop on each of them, 0.1 m, the lowest first.
    lengths_dm: &'static [u16],
    /// The share of the time its loops are open where it is meant to have no
    /// unit, %.
    duty_pct: Option<u16>,
}

/// The zone whose actuators are of the other type than the house's.
const OTHER_TYPE: &str = "Guest room";
/// The minimum open pipe length on the root's manifold, and on the child's,
/// 0.1 m.
const MIN_OPEN_DM: u16 = 300;
const CHILD_MIN_OPEN_DM: u16 = 200;

/// The place of the firmware's own shared week that is the night of
/// [`Week::Night`], which those rooms follow.
const NIGHTS: usize = 0;

/// How far below a zone's manual setpoint its night's level is, 0.1 °C.
const SETBACK: i16 = 20;
/// And its working day's level.
const DAY_SETBACK: i16 = 10;

/// The zones: the ground floor's on the root's ports, the upper floor's
/// on the child's, one with no unit yet, and one meant to have none,
/// on a duty cycle.
const ROOMS: [Room; 11] = [
    Room {
        name: "Living room",
        unit: &[1],
        setpoint: 215,
        week: Week::Night,
        start: 20.6,
        on_root: true,
        channels: 0b11,
        lengths_dm: &[650, 550],
        duty_pct: None,
    },
    Room {
        name: "Kitchen",
        unit: &[2],
        setpoint: 205,
        week: Week::Day,
        start: 20.9,
        on_root: true,
        channels: 0b100,
        lengths_dm: &[700],
        duty_pct: None,
    },
    Room {
        name: "Hall",
        unit: &[3],
        setpoint: 190,
        week: Week::Empty,
        start: 19.3,
        on_root: true,
        channels: 0b1000,
        lengths_dm: &[400],
        duty_pct: None,
    },
    Room {
        name: "Bathroom",
        unit: &[4],
        setpoint: 230,
        week: Week::Day,
        start: 22.1,
        on_root: true,
        channels: 0b1_0000,
        lengths_dm: &[350],
        duty_pct: None,
    },
    Room {
        name: "Bedroom",
        unit: &[CHILD_PORT, 1],
        setpoint: 190,
        week: Week::Empty,
        start: 19.4,
        on_root: false,
        channels: 0b1,
        lengths_dm: &[800],
        duty_pct: None,
    },
    Room {
        name: "Study",
        unit: &[CHILD_PORT, 2],
        setpoint: 210,
        week: Week::Day,
        start: 20.2,
        on_root: false,
        channels: 0b10,
        lengths_dm: &[600],
        duty_pct: None,
    },
    Room {
        name: "Children's room",
        unit: &[CHILD_PORT, 3],
        setpoint: 210,
        week: Week::Night,
        start: 21.3,
        on_root: false,
        channels: 0b100,
        lengths_dm: &[750],
        duty_pct: None,
    },
    Room {
        name: "Guest room",
        unit: &[CHILD_PORT, 4],
        setpoint: 180,
        week: Week::Empty,
        start: 17.6,
        on_root: false,
        channels: 0b1000,
        lengths_dm: &[650],
        duty_pct: None,
    },
    Room {
        name: "Upper bathroom",
        unit: &[CHILD_PORT, 5],
        setpoint: 225,
        week: Week::Night,
        start: 22.4,
        on_root: true,
        channels: 0b10_0000,
        lengths_dm: &[300],
        duty_pct: None,
    },
    Room {
        name: "Garage",
        unit: &[],
        setpoint: 120,
        week: Week::Empty,
        start: 0.0,
        on_root: true,
        channels: 0b100_0000,
        lengths_dm: &[500],
        duty_pct: None,
    },
    Room {
        name: "Landing",
        unit: &[],
        setpoint: 180,
        week: Week::Empty,
        start: 0.0,
        on_root: false,
        channels: 0b1_0000,
        lengths_dm: &[450],
        duty_pct: Some(30),
    },
];

/// How fast a room warms while its zone is open, °C a second: 3.6 °C an
/// hour, several times a real floor's, so the page has something to show.
/// A zone stays open 15 minutes at least (§10.3).
const WARMING: f64 = 0.001;
/// How fast a room cools while its zone is shut, °C a second.
const COOLING: f64 = 0.000_5;

/// The simulated house.
pub struct House {
    /// The root.
    pub root: Coordinator,
    /// The root's ports: its room units, then the child.
    pub root_ports: Vec<Port>,
    /// The child coordinator on the root's port [`CHILD_PORT`].
    pub child: Coordinator,
    /// The child's ports: its room units.
    pub child_ports: Vec<Port>,
    /// The board both run on.
    board: &'static Board,
    /// When the child last started, or will, restarting until then: its
    /// clock counts from there.
    child_since_ms: u64,
    /// The room units, zone by zone: the root's, then the child's.
    pub units: Vec<Sim>,
    /// Their rooms' temperatures, °C.
    rooms: Vec<f64>,
    /// The units that do not answer ([`House::silence`]).
    silent: Vec<bool>,
    /// The time the house started at, in ms since 2000-01-01 00:00 UTC.
    started_utc_ms: u64,
    next_second_ms: u64,
    /// The root\'s Wi-Fi.
    pub air: Air,
    /// Its link to the MQTT broker.
    broker: broker::Link,
    /// Where the root's own update stands: on trial early in a rollout
    /// played ([`House::play_rollout`]).
    pub update: Standing,
    rollout: Option<Played>,
}

/// A rollout played on the house ([`House::play_rollout`]).
struct Played {
    /// The seconds it has run, those it was paused or halted not counted.
    s: u64,
    /// The unit that fails its trial, where one is to; `None` once it has.
    fails: Option<usize>,
    /// The unit that failed, until the root's retry, and the second it
    /// is sent the image again from.
    failed: Option<usize>,
    again: Option<(usize, u64)>,
    /// The root's `rollout_retry` when the unit failed.
    retry: u16,
    /// The units that have restarted on the release.
    on_release: Vec<bool>,
}

/// How long the child is out of reach as it restarts, ms.
const CHILD_RESTART_MS: u64 = 4_000;

/// The seconds of a played rollout: a unit is sent the image, holds it
/// until the root's go, tries it, restarts on it, and is waited for.
const SENT_S: u64 = 20;
const GO_S: u64 = 25;
const TRIED_S: u64 = 10;
const SETTLED_S: u64 = 5;
/// How long after the root's units the child's get the image.
const CHILD_LAG_S: u64 = 10;
/// The version the units run before a played rollout.
const OLD_VERSION: u16 = FW_VERSION - 1;

/// What a unit's port shows `s` seconds after its transfer began, the go
/// given at `go`: the state, the progress, and whether the unit has
/// restarted on the release.
fn phase(s: u64, go: u64) -> (RolloutState, Option<u16>, bool) {
    let tried = SENT_S.max(go) + TRIED_S;
    if s < SENT_S {
        (RolloutState::Sending, u16::try_from(s * 100 / SENT_S).ok(), false)
    } else if s < go {
        (RolloutState::Holding, Some(100), false)
    } else if s < tried {
        (RolloutState::Sending, Some(100), false)
    } else if s < tried + SETTLED_S {
        (RolloutState::Settling, None, true)
    } else {
        (RolloutState::Done, None, true)
    }
}

/// A coordinator's configuration with `modes` for its ports.
fn with_ports(mut config: Config, modes: &[PortMode]) -> Config {
    for (i, &mode) in modes.iter().enumerate().filter(|&(_, &mode)| mode != PortMode::Unconfigured) {
        config.ports.modes[i] = mode;
        config.ports.set = config.ports.set.union(Set::NONE.with(i));
    }
    config
}

/// The levels and the week of a zone whose normal temperature is
/// `normal`: level 1, [`SETBACK`] under it, from 22:00 to 06:00, and where
/// `day` says, level 2, [`DAY_SETBACK`] under it, from 08:00 to 17:00.
fn week(normal: DeciCelsius, day: bool) -> (Others, levels::Week) {
    let (night_level, day_level) = (Level::new(1).expect("a level"), Level::new(2).expect("a level"));
    let mut others = [None; levels::LEVELS - 1];
    others[0] = Some(DeciCelsius(normal.0 - SETBACK));
    others[1] = day.then_some(DeciCelsius(normal.0 - DAY_SETBACK));
    let mut week = levels::Week::NORMAL;
    for half_hour in 0..HALF_HOURS {
        let of_day = half_hour % HALF_HOURS_PER_DAY;
        if !(12..44).contains(&of_day) {
            week.set(half_hour, night_level);
        } else if day && (16..34).contains(&of_day) {
            week.set(half_hour, day_level);
        }
    }
    (others, week)
}

/// The modes of the ports of a coordinator on `board`: `units` room units,
/// then `rest`, the ports after them not set, and the last its parent's.
fn modes(board: &Board, units: usize, rest: &[PortMode]) -> Vec<PortMode> {
    let mut modes = vec![PortMode::RoomUnit; units];
    modes.extend_from_slice(rest);
    modes.resize(board.ports.len() - 1, PortMode::Unconfigured);
    modes.push(PortMode::UplinkSlave);
    modes
}

/// How many of `ports` are a room unit's.
fn room_units(ports: &[Port]) -> usize {
    ports.iter().filter(|port| matches!(port, Port::RoomUnit(_))).count()
}

/// A port's poller for each of `modes`, the line to the parent none.
fn pollers(modes: &[PortMode]) -> Vec<Port> {
    modes.iter().map(|&mode| if mode == PortMode::UplinkSlave { Port::Off } else { Port::of::<1>(mode) }).collect()
}

impl House {
    /// The house just started, at this PC's time; `seed` starts the first
    /// unit's noise, the others the next seeds.
    pub fn new(seed: u64) -> House {
        House::at(seed, utc_ms())
    }

    /// The house just started at `utc_ms` (ms since 2000-01-01 00:00 UTC):
    /// its clock runs on from there with the house's own time, so what its
    /// weeks ask for follows from the start and the steps alone. The child
    /// has the time only once a step falls on the ms the root writes it at
    /// (`heatbus_node::poll::child::CLOCK_LEAD_MS` before a second of the
    /// root's): until then its zones know no week.
    pub fn at(seed: u64, utc_ms: u64) -> House {
        House::on(&BOARD, &[], seed, utc_ms)
    }

    /// The house just started at this PC's time, with spare ports where
    /// `spare`, and the room units `no_room` (0 the first zone's) in no
    /// room: their zones are out of use, as before a new unit is given one.
    pub fn arranged(spare: bool, no_room: &[usize], seed: u64) -> House {
        House::on(if spare { &SPARE_BOARD } else { &BOARD }, no_room, seed, utc_ms())
    }

    /// [`House::at`], with both coordinators on `board`, and the units
    /// `no_room` in no room.
    fn on(board: &'static Board, no_room: &[usize], seed: u64, utc_ms: u64) -> House {
        let mut root = Config::DEFAULT;
        root.network = broker::set(root.network.with_root(1).with_wifi(wifi::network(wifi::HOME)));
        root.manifold.min_open_dm = MIN_OPEN_DM;
        let child = Path::from_hops(&[CHILD_PORT]).expect("one hop");
        // The root keeps the child's name and passes it down; its own has none.
        root.names.set(child, Name::of(CHILD_NAME).expect("a short name")).expect("room for a name");
        for (k, (zone, room)) in root.zones.iter_mut().zip(&ROOMS).enumerate() {
            if no_room.contains(&k) {
                continue;
            }
            let mut lengths = room.lengths_dm.iter().copied();
            let of = |ch: usize| if room.channels & 1 << ch == 0 { 0 } else { lengths.next().unwrap_or(0) };
            zone.set_actuators(Actuators {
                lengths_dm: core::array::from_fn(of),
                board: if room.on_root { Path::HERE } else { child },
                channels: room.channels,
                nc: if room.name == OTHER_TYPE { room.channels } else { 0 },
                no: 0,
            });
            zone.name = Text::of(room.name).expect("a short name");
            if !room.unit.is_empty() {
                zone.set_unit(Path::from_hops(room.unit).expect("a short path"));
            }
            if let Some(pct) = room.duty_pct {
                zone.take_drive([ZoneControl::DutyCycle.raw(), pct], Set::NONE.with(DRIVE).with(DRIVE + 1));
            }
            if matches!(room.week, Week::Night | Week::Day) {
                (zone.others, zone.week) = week(DeciCelsius(room.setpoint), room.week == Week::Day);
            }
        }
        let below = ROOMS.iter().filter(|room| room.unit.len() == 2).count();
        let own = ROOMS.iter().filter(|room| room.unit.len() == 1).count();
        let root_modes = modes(board, own, &[PortMode::UplinkMaster]);
        let child_modes = modes(board, below, &[]);
        let mut own_child = Config::DEFAULT;
        own_child.manifold.min_open_dm = CHILD_MIN_OPEN_DM;
        let units = own + below;
        let mut root = Coordinator::new(board, with_ports(root, &root_modes));
        for (k, room) in ROOMS.iter().enumerate() {
            if room.week == Week::Night && !no_room.contains(&k) {
                root.follow_week(k, Some(NIGHTS), &[None; levels::LEVELS - 1], By::Page);
            }
        }
        let mut house = House {
            root,
            root_ports: pollers(&root_modes),
            child: Coordinator::new(board, with_ports(own_child, &child_modes)),
            child_ports: pollers(&child_modes),
            board,
            child_since_ms: 0,
            units: (0..units).map(|k| Sim::new(1, seed + k as u64)).collect(),
            rooms: ROOMS.iter().take(units).map(|room| room.start).collect(),
            silent: vec![false; units],
            started_utc_ms: utc_ms,
            next_second_ms: 0,
            air: Air::home(),
            broker: broker::Link::NEW,
            update: Standing::IDLE,
            rollout: None,
        };
        for (k, room) in ROOMS.iter().enumerate() {
            house.root.set_normal(k, DeciCelsius(room.setpoint), By::Unknown);
        }
        for unit in &mut house.units {
            unit.verbose = false;
        }
        // Crashes to show: the child's last start followed a panic, and a
        // room unit's watchdog reset it three starts ago.
        house.child.set_crash(Some(Crash { starts: 1, ..Crash::panic(BOARD.fw_version, 41, CRASHED_IN, 1204) }));
        if let Some(unit) = house.units.get_mut(1) {
            let hang =
                Crash { kind: CrashKind::Hang, fw_version: FW_VERSION, ran_s: 7_300, starts: 3, place: 0, line: 0 };
            unit.ru.set_crash(Some(hang));
        }
        for port in house.root_ports.iter_mut().chain(&mut house.child_ports) {
            port.look(true);
        }
        want(&house.root, &mut house.root_ports);
        want(&house.child, &mut house.child_ports);
        house
    }

    /// From now on room unit `unit` (zone `unit`'s) does not answer, to
    /// see the failsafe; `false` where the house has no such unit.
    pub fn silence(&mut self, unit: usize) -> bool {
        self.silent.get_mut(unit).is_some_and(|silent| {
            *silent = true;
            true
        })
    }

    /// From now on room unit `unit` (zone `unit`'s) does not believe its
    /// room thermometer; `false` where the house has no such unit.
    pub fn doubt(&mut self, unit: usize) -> bool {
        self.units.get_mut(unit).is_some_and(|unit| {
            unit.env.sensors[0] = SensorState::Wrong;
            true
        })
    }

    /// Play a release's rollout from now on (the module's doc): the units
    /// restart a version behind; with `fails`, that unit (zone `fails`'s)
    /// fails its trial once, and the rollout halts until the root's retry.
    /// `false` where the house has no such unit.
    pub fn play_rollout(&mut self, fails: Option<usize>) -> bool {
        if fails.is_some_and(|unit| unit >= self.units.len()) {
            return false;
        }
        for unit in &mut self.units {
            unit.restart_as(OLD_VERSION);
        }
        let on_release = vec![false; self.units.len()];
        self.rollout = Some(Played { s: 0, fails, failed: None, again: None, retry: 0, on_release });
        true
    }

    /// A second of the rollout played: what each port's sender would tell
    /// its coordinator.
    fn rollout_second(&mut self) {
        let Some(played) = &mut self.rollout else { return };
        let own = room_units(&self.root_ports);
        let paused = self.root.rollout_paused();
        if played.failed.is_some() && self.root.rollout_retry() != played.retry {
            played.again = played.failed.take().map(|unit| (unit, played.s));
        }
        let halted = played.failed.is_some();
        if !paused && !halted {
            played.s += 1;
        }
        self.update =
            Standing { state: if played.s < GO_S { UpdateState::Trial } else { UpdateState::Idle }, ..Standing::IDLE };
        let mut last = [(Path::HERE, RolloutOutcome::None, UpdateError::None); 2];
        let mut views = vec![];
        for (k, unit) in self.units.iter_mut().enumerate() {
            let (board, port) = if k < own { (0, k + 1) } else { (1, k - own + 1) };
            // The child's get the image later, with the go already given.
            let lag = if board == 1 { CHILD_LAG_S } else { 0 };
            let (start, go) = match played.again {
                Some((again, at)) if again == k => (at, 0),
                _ => (lag, GO_S.saturating_sub(lag)),
            };
            let (mut state, mut progress_pct, restarted) = phase(played.s.saturating_sub(start), go);
            if played.s < start {
                (state, progress_pct) = (RolloutState::Settling, None);
            }
            let device = Path::from_hops(&[u8::try_from(port).unwrap_or(u8::MAX)]).unwrap_or(Path::HERE);
            let mut failed = played.failed == Some(k);
            if restarted && played.fails == Some(k) {
                // It did not come back on the release: the rollout halts.
                (played.fails, played.failed, played.retry) = (None, Some(k), self.root.rollout_retry());
                failed = true;
            } else if restarted && !failed && !played.on_release[k] {
                played.on_release[k] = true;
                unit.restart_as(FW_VERSION);
            }
            if failed {
                last[board] = (device, RolloutOutcome::RolledBack, UpdateError::TrialNotAnswered);
            } else if restarted && last[board].1 == RolloutOutcome::None {
                last[board] = (device, RolloutOutcome::Confirmed, UpdateError::None);
            }
            if state != RolloutState::Done || failed {
                if played.failed.is_some() {
                    (state, progress_pct) = (RolloutState::Halted, None);
                } else if paused {
                    (state, progress_pct) = (RolloutState::Paused, None);
                }
            }
            let port_error = if failed { UpdateError::TrialNotAnswered } else { UpdateError::None };
            let version = FW_VERSION;
            views.push((board, port, View { state, progress_pct, failed, port_error, version, ..View::NONE }));
        }
        for (board, port, view) in views {
            let (device, outcome, error) = last[board];
            let view = View { device, outcome, error, ..view };
            if board == 0 { &mut self.root } else { &mut self.child }.set_rollout(port, view);
        }
        // The child itself runs the release: done, or held with the rest.
        let child = if played.failed.is_some() { RolloutState::Halted } else { RolloutState::Done };
        let (device, outcome, error) = last[0];
        let view = View { state: child, version: FW_VERSION, device, outcome, error, ..View::NONE };
        self.root.set_rollout(own + 1, view);
    }

    /// Run the house to `now_ms`: each second the units' rooms and both
    /// coordinators, then every request due, as the firmware does.
    pub fn step(&mut self, now_ms: u64) {
        self.air.step(&mut self.root, now_ms);
        self.broker.step(&mut self.root, now_ms);
        if now_ms >= self.next_second_ms {
            self.next_second_ms = now_ms - now_ms % 1000 + 1000;
            self.root.clock_mut().set_ms(now_ms, self.started_utc_ms + now_ms);
            for (k, (unit, room)) in self.units.iter_mut().zip(&mut self.rooms).enumerate() {
                let open = self.root.zone_entry(&self.root_ports, k).is_some_and(|[flags, ..]| flags & OPEN != 0);
                *room += if open { WARMING } else { -COOLING };
                unit.env.temp = Some(*room);
                // What a simulated unit logs goes nowhere here.
                drop(unit.tick_at(Duration::from_millis(now_ms)));
            }
            self.rollout_second();
            self.root.advance(now_ms, &mut self.root_ports);
            if let Some(now_ms) = now_ms.checked_sub(self.child_since_ms) {
                self.child.advance(now_ms, &mut self.child_ports);
            }
        }
        // The root's own units come first, then the child's, a port each: the
        // child's last port is its line to the root.
        let own = room_units(&self.root_ports);
        let (first, rest) = self.units.split_at_mut(own);
        let (silent_first, silent_rest) = self.silent.split_at(own);
        // The child's own clock; none while it restarts.
        let child_ms = now_ms.checked_sub(self.child_since_ms);
        if let Some(now_ms) = child_ms {
            for (i, ((port, unit), &silent)) in self.child_ports.iter_mut().zip(rest).zip(silent_rest).enumerate() {
                poll_unit(port, unit, self.child.config().guard(i + 1), silent, now_ms);
            }
        }
        for (i, ((port, unit), &silent)) in self.root_ports.iter_mut().zip(first).zip(silent_first).enumerate() {
            poll_unit(port, unit, self.root.config().guard(i + 1), silent, now_ms);
        }
        poll_child(&mut self.root_ports[own], &mut self.child, &self.child_ports, now_ms, child_ms);
        if self.root_ports.iter_mut().any(Port::take_news) || self.root.has_news() {
            self.root.advance(now_ms, &mut self.root_ports);
        }
        if let Some(now_ms) = child_ms
            && (self.child_ports.iter_mut().any(Port::take_news) || self.child.has_news())
        {
            self.child.advance(now_ms, &mut self.child_ports);
        }
        if self.child.take_restart() {
            self.restart_child(now_ms);
        }
        for (coordinator, ports) in [(&mut self.root, &mut self.root_ports), (&mut self.child, &mut self.child_ports)] {
            if !coordinator.take_changes().is_empty() {
                want(coordinator, ports);
            }
        }
    }
}

impl House {
    /// The child restarts with what it has stored, which is all of its
    /// configuration, and answers again in [`CHILD_RESTART_MS`].
    fn restart_child(&mut self, now_ms: u64) {
        let (config, crash) = (*self.child.config(), self.child.crash().copied());
        self.child_since_ms = now_ms + CHILD_RESTART_MS;
        self.child = Coordinator::new(self.board, config);
        self.child.set_crash(crash.map(|crash| Crash { starts: crash.starts.saturating_add(1), ..crash }));
        let modes: Vec<PortMode> = (1..=self.child_ports.len()).map(|port| config.ports.mode(port)).collect();
        self.child_ports = pollers(&modes);
        self.child_ports.iter_mut().for_each(|port| port.look(true));
        want(&self.child, &mut self.child_ports);
    }
}

/// Keep `coordinator`'s configuration on the room units on its `ports`, as
/// the firmware does after a change of it.
fn want(coordinator: &Coordinator, ports: &mut [Port]) {
    for (i, port) in ports.iter_mut().enumerate() {
        if let Some(unit) = port.room_unit_mut() {
            unit.want(coordinator.config().wanted(i + 1)).expect("a zone's policy is checked when it is written");
        }
    }
}

/// Now, in ms since 2000-01-01 00:00 UTC, as the clock keeps it.
fn utc_ms() -> u64 {
    let unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(unix.as_millis()).unwrap_or(0).saturating_sub(UNIX_2000_S.cast_unsigned() * 1000)
}

/// The request in `bytes`, as a device's receiver assembles it, given to
/// `device`: the reply's length, where it answers.
fn answer(bytes: &[u8], device: impl FnOnce(Adu<'_>) -> Option<usize>) -> Option<usize> {
    let mut rx = Receiver::new(Direction::Request);
    for &b in bytes {
        if let Some(frame) = rx.push(b) {
            return frame.ok().and_then(device);
        }
    }
    None
}

/// The reply frame `bytes` as the poller takes it: its unit and PDU.
fn reply(bytes: &[u8]) -> Result<Adu<'_>, Failure> {
    match bytes {
        [unit, pdu @ .., _, _] => Ok(Adu { unit: *unit, pdu }),
        _ => Err(Failure::Timeout),
    }
}

/// The request due on `port`'s room unit, answered by `unit` unless it is
/// `silent`: one a step, as a line takes its time. `guard` is its zone's
/// condensation guard, whose floor the unit is then kept at.
fn poll_unit(port: &mut Port, unit: &mut Sim, guard: Option<Guard>, silent: bool, now_ms: u64) {
    let Some(poller) = port.room_unit_mut() else { return };
    let (mut req, mut out) = ([0; MAX_ADU], [0; MAX_ADU]);
    if poller.due_ms() <= now_ms
        && let Some((_, n)) = poller.request(now_ms, &mut req)
    {
        let len = if silent { None } else { answer(&req[..n], |adu| unit.handle(adu, &mut out).len) };
        let _ = poller.reply(now_ms, len.map_or(Err(Failure::Timeout), |len| reply(&out[..len])));
        poller.want_floor(Some(poller.condensation_floor(guard)));
        if !silent {
            drop(unit.after_reply());
        }
    }
}

/// The request due on `port`'s child coordinator, answered by `child` with
/// its `ports` at `child_ms` on its own clock, or not while it restarts:
/// one a step, as [`poll_unit`]'s.
fn poll_child(port: &mut Port, child: &mut Coordinator, ports: &[Port], now_ms: u64, child_ms: Option<u64>) {
    let Port::Coordinator(poller) = port else { return };
    let (mut req, mut out) = ([0; MAX_ADU], [0; MAX_ADU]);
    if poller.due_ms() <= now_ms
        && let Some((_, n)) = poller.request(now_ms, &mut req)
    {
        let len = child_ms.and_then(|child_ms| {
            answer(&req[..n], |adu| serve(1, adu, &mut child.bank(ports, child_ms), &mut out).reply)
        });
        let _ = poller.reply(now_ms, len.map_or(Err(Failure::Timeout), |len| reply(&out[..len])));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_control::time::{DAYS_1970_TO_2000, days_from_civil};
    use heatbus_node::coordinator::tree;
    use heatbus_node::poll::child::CLOCK_LEAD_MS;
    use heatbus_node::regulate;
    use heatbus_node::update::Receiver;
    use heatbus_registers::bits::zone_flags::REGULATED;
    use heatbus_registers::enums::SetpointSource;

    /// The house after `ms` of its time.
    fn run(mut house: House, ms: u64) -> House {
        for now in (0..ms).step_by(STEP_MS) {
            house.step(now);
        }
        house
    }

    /// The tests' step, ms.
    const STEP_MS: usize = 10;

    /// Wednesday 16 December 2026 at `hour` UTC, an hour behind the house's
    /// own time, in ms since 2000; and the few ms past it that let the
    /// root's clock reach the child. A parent starts that write
    /// `CLOCK_LEAD_MS` before one of its seconds and leaves a late one to
    /// the next second, so with steps [`STEP_MS`] apart from a whole second
    /// it would never start, and the child's zones would know no week.
    fn wednesday(hour: u64) -> u64 {
        let days = days_from_civil(2026, 12, 16) - DAYS_1970_TO_2000;
        u64::try_from(days).unwrap() * 86_400_000 + hour * 3_600_000 + (1_000 - CLOCK_LEAD_MS) % STEP_MS as u64
    }

    /// What `room` heats to, 0.1 °C: its setpoint, or its week's setback.
    fn target(room: &Room, night: bool) -> i16 {
        let set_back = match room.week {
            Week::Night | Week::Day if night => SETBACK,
            // By day at noon, inside its working day's level.
            Week::Day => DAY_SETBACK,
            Week::Empty | Week::Night => 0,
        };
        room.setpoint - set_back
    }

    /// What the admin page asks on its feed reaches a room unit on the
    /// root and one below the child: a week of Normal alone, then a
    /// setpoint.
    #[test]
    fn what_the_page_asks_reaches_the_units_on_both_floors() {
        use heatbus_node::admin::feed::{self, Incoming};
        use heatbus_node::admin::websocket::{Frame, Opcode};
        let mut house = run(House::at(1, wednesday(11)), 30_000);
        let mut now = 30_000;
        let mut ask = |house: &mut House, text: String| {
            let frame = Frame { opcode: Opcode::Text, payload: (0, text.len()), len: text.len() };
            let Incoming::Ask(ask) = feed::incoming(&frame, text.as_bytes()) else { panic!("{text}") };
            let mut out = [0; feed::MAX_MESSAGE];
            let result = feed::carry_out(
                &ask,
                text.as_bytes(),
                &mut house.root,
                &house.root_ports,
                &mut Receiver::new(),
                0,
                &mut out,
            )
            .unwrap();
            assert!(result.ends_with(br#""error":null}"#), "{text}: {}", String::from_utf8_lossy(result));
            for _ in 0..500 {
                now += STEP_MS as u64;
                house.step(now);
            }
        };
        for k in [1, 7] {
            ask(&mut house, format!(r#"{{"type":"week","id":1,"zone":{k},"cells":"{}"}}"#, "0".repeat(HALF_HOURS)));
            ask(&mut house, format!(r#"{{"type":"setpoint","id":2,"zone":{k},"value":23.5}}"#));
            let [flags, heats_to, ..] = house.root.zone_entry(&house.root_ports, k).unwrap();
            assert_eq!((flags & REGULATED != 0, heats_to), (true, 235), "zone {k}");
            assert_eq!(house.root.config().zones[k].normal, DeciCelsius(235), "zone {k}");
            ask(&mut house, format!(r#"{{"type":"hold","id":3,"zone":{k},"value":17,"minutes":90}}"#));
            assert_eq!(house.root.zone_entry(&house.root_ports, k).unwrap()[1], 170, "zone {k} held");
            ask(&mut house, format!(r#"{{"type":"end_hold","id":4,"zone":{k}}}"#));
            assert_eq!(house.root.zone_entry(&house.root_ports, k).unwrap()[1], 235, "zone {k} after its hold");
        }
    }

    /// A room's limits and the house's language, set from the admin page,
    /// reach the units on the root and below the child.
    #[test]
    fn settings_the_page_changes_reach_the_units_on_both_floors() {
        use heatbus_node::admin::feed::{self, Incoming};
        use heatbus_node::admin::websocket::{Frame, Opcode};
        use heatbus_registers::room_unit as ru;
        let mut house = run(House::at(1, wednesday(11)), 30_000);
        for text in [
            r#"{"type":"zone_settings","id":1,"zone":1,"min":16.5,"max":22}"#,
            r#"{"type":"zone_settings","id":2,"zone":7,"min":16.5,"max":22,"wall_hold":7200}"#,
            r#"{"type":"house_settings","id":3,"language":"english","accent":"blue","tz_offset":120}"#,
        ] {
            let frame = Frame { opcode: Opcode::Text, payload: (0, text.len()), len: text.len() };
            let Incoming::Ask(ask) = feed::incoming(&frame, text.as_bytes()) else { panic!("{text}") };
            let mut out = [0; feed::MAX_MESSAGE];
            let House { root, root_ports, .. } = &mut house;
            let result = feed::carry_out(&ask, text.as_bytes(), root, root_ports, &mut Receiver::new(), 0, &mut out);
            assert!(result.unwrap().ends_with(br#""error":null}"#), "{text}");
            // The page takes the next clock without it for the change's arrival.
            assert_ne!(house.root.down_pending(&house.root_ports, 30_000), 0, "on its way at once: {text}");
        }
        for step in 1..=3_000 {
            house.step(30_000 + step * STEP_MS as u64);
        }
        for k in [1, 7] {
            let unit = tree::at(&house.root_ports, house.root.config().zones[k].unit).unwrap();
            let words = [&ru::SETPOINT_MIN, &ru::SETPOINT_MAX, &ru::LANGUAGE, &ru::ACCENT].map(|r| unit.word(r.addr));
            assert_eq!(words, [165, 220, 1, 1].map(Some), "zone {k}");
            let hold = if k == 7 { 7200 } else { 0 };
            assert_eq!(unit.word(ru::OVERRIDE_DURATION.addr), Some(hold), "zone {k}");
        }
        assert_eq!(house.root.down_pending(&house.root_ports, 60_000), 0, "nothing left on its way");
    }

    /// A unit and channels given to another room on the admin page: the
    /// board they are on, below the root, has them so too, the room left
    /// without a unit is regulated no more, and a room taken into use is.
    #[test]
    fn a_unit_and_channels_moved_on_the_page_move_on_the_child() {
        use heatbus_node::admin::feed::{self, Incoming};
        use heatbus_node::admin::websocket::{Frame, Opcode};
        let mut house = run(House::at(1, wednesday(11)), 30_000);
        for text in [
            // The study's unit and channel to the garage; the bedroom's unit to a zone not in use.
            r#"{"type":"zone_settings","id":1,"zone":9,"unit":"5-2","board":"5","channels":2,"channels_nc":2,"lengths":"61.5"}"#,
            r#"{"type":"zone_settings","id":2,"zone":4,"unit":null}"#,
            r#"{"type":"zone_settings","id":3,"zone":20,"unit":"5-1"}"#,
        ] {
            let frame = Frame { opcode: Opcode::Text, payload: (0, text.len()), len: text.len() };
            let Incoming::Ask(ask) = feed::incoming(&frame, text.as_bytes()) else { panic!("{text}") };
            let mut out = [0; feed::MAX_MESSAGE];
            let House { root, root_ports, .. } = &mut house;
            let result = feed::carry_out(&ask, text.as_bytes(), root, root_ports, &mut Receiver::new(), 0, &mut out);
            assert!(result.unwrap().ends_with(br#""error":null}"#), "{text}");
        }
        for step in 1..=3_000 {
            house.step(30_000 + step * STEP_MS as u64);
        }
        let below = house.child.config();
        assert_eq!([1, 2].map(|port| below.zone_on(port)), [Some(20), Some(9)]);
        assert_eq!(below.channel_zone(1), Some(9));
        assert_eq!(below.zones[5].actuators.channels, 0, "the study's");
        assert_eq!((below.zones[9].actuators.nc, below.zones[9].actuators.lengths_dm[1]), (0b10, 615));
        let regulated = |k| house.root.zone_entry(&house.root_ports, k).is_some_and(|[f, ..]| f & REGULATED != 0);
        assert_eq!([4, 5, 9, 20].map(regulated), [false, false, true, true]);
        assert_eq!(house.root.down_pending(&house.root_ports, 60_000), 0, "nothing left on its way");
    }

    /// The root keeps the child's name and writes it down, the one the
    /// house starts with and one the page sets.
    #[test]
    fn the_child_is_told_its_name_and_a_new_one_from_the_page() {
        use heatbus_node::admin::feed::{self, Incoming};
        use heatbus_node::admin::websocket::{Frame, Opcode};
        let mut house = run(House::at(1, wednesday(11)), 30_000);
        assert_eq!(house.child.config().names.own.as_str(), CHILD_NAME);
        assert!(house.root.config().names.own.is_empty());
        // "Attic", padded to a name's 24 bytes.
        let text = format!(r#"{{"type":"board_settings","id":1,"path":"5","name":"QXR0aWM{}"}}"#, "A".repeat(25));
        let frame = Frame { opcode: Opcode::Text, payload: (0, text.len()), len: text.len() };
        let Incoming::Ask(ask) = feed::incoming(&frame, text.as_bytes()) else { panic!("{text}") };
        let mut out = [0; feed::MAX_MESSAGE];
        let House { root, root_ports, .. } = &mut house;
        let result = feed::carry_out(&ask, text.as_bytes(), root, root_ports, &mut Receiver::new(), 0, &mut out);
        let result: serde_json::Value = serde_json::from_slice(result.unwrap()).unwrap();
        assert_eq!(result["error"], serde_json::Value::Null, "{result}");
        for step in 1..=1_000 {
            house.step(30_000 + step * STEP_MS as u64);
        }
        assert_eq!(house.child.config().names.own.as_str(), "Attic");
    }

    /// The page sets the child's own settings through the root, which holds
    /// what the child then shows; the port that answers the root stays.
    #[test]
    fn a_boards_settings_set_on_the_page_are_the_childs() {
        use heatbus_node::admin::feed::{self, Incoming};
        use heatbus_node::admin::websocket::{Frame, Opcode};
        let mut house = run(House::at(1, wednesday(11)), 30_000);
        let uplink = house.child_ports.len();
        let mut ask = |text: &str| {
            let frame = Frame { opcode: Opcode::Text, payload: (0, text.len()), len: text.len() };
            let Incoming::Ask(ask) = feed::incoming(&frame, text.as_bytes()) else { panic!("{text}") };
            let mut out = [0; feed::MAX_MESSAGE];
            let House { root, root_ports, .. } = &mut house;
            let result = feed::carry_out(&ask, text.as_bytes(), root, root_ports, &mut Receiver::new(), 0, &mut out);
            let result: serde_json::Value = serde_json::from_slice(result.unwrap()).unwrap();
            result["error"].as_str().map(str::to_owned)
        };
        let settings = |path: &str, rest: &str| format!(r#"{{"type":"board_settings","id":1,"path":"{path}",{rest}}}"#);
        // The simulation keeps polling the unit there all the same.
        let last = uplink - 1;
        for (path, rest, refused) in [
            ("5", format!(r#""min_open":42.5,"port_{last}":"uplink_master""#), None),
            ("root", r#""min_open":0"#.to_owned(), None),
            ("5", format!(r#""min_open":10,"port_{uplink}":"room_unit""#), Some("invalid_payload")),
            ("root", r#""min_open":1001"#.to_owned(), Some("invalid_payload")),
            ("nowhere", r#""min_open":1"#.to_owned(), Some("invalid_payload")),
            ("6", r#""min_open":1"#.to_owned(), Some("unreachable")),
            // A room unit: it is reached, and takes only its calibration.
            ("5-1", r#""min_open":1"#.to_owned(), Some("invalid_payload")),
            ("5-1", r#""cal_temp":-0.5"#.to_owned(), None),
        ] {
            assert_eq!(ask(&settings(path, &rest)).as_deref(), refused, "{path}: {rest}");
        }
        for step in 1..=1_000 {
            house.step(30_000 + step * STEP_MS as u64);
        }
        let own = house.child.config();
        assert_eq!(own.manifold.min_open_dm, 425);
        assert_eq!([uplink, last].map(|port| own.ports.mode(port)), [PortMode::UplinkSlave, PortMode::UplinkMaster]);
        assert_eq!(house.root.config().manifold.min_open_dm, 0);
        assert_eq!(house.root.down_pending(&house.root_ports, 40_000), 0, "nothing left on its way");
    }

    /// The page restarts each device below the root, and is told of each
    /// restart once: the child's says nothing of its units.
    #[test]
    fn a_restart_from_the_page_is_played_and_told() {
        use heatbus_node::admin::feed::{self, Incoming};
        use heatbus_node::admin::websocket::{Frame, Opcode};
        let mut house = run(House::at(1, wednesday(11)), 60_000);
        let mut now = 60_000;
        let restarts = |house: &House, path: &str| tree::restarts(&house.root_ports, path.parse().unwrap()).unwrap();
        for (n, path) in ["5,1", "5", "1", "5,1"].into_iter().enumerate() {
            let before = restarts(&house, path);
            let text = format!(r#"{{"type":"restart","id":1,"path":"{}"}}"#, path.replace(',', "-"));
            let frame = Frame { opcode: Opcode::Text, payload: (0, text.len()), len: text.len() };
            let Incoming::Ask(ask) = feed::incoming(&frame, text.as_bytes()) else { panic!("{text}") };
            let mut out = [0; feed::MAX_MESSAGE];
            let House { root, root_ports, .. } = &mut house;
            let result = feed::carry_out(&ask, text.as_bytes(), root, root_ports, &mut Receiver::new(), 0, &mut out);
            assert_eq!(result.unwrap(), br#"{"type":"result","id":1,"error":null}"#, "{path}");
            for _ in 0..6_000 {
                now += STEP_MS as u64;
                house.step(now);
            }
            assert_eq!(restarts(&house, path), before + 1, "{path}, the {n}th");
        }
        assert_eq!(["1", "2", "5", "5,1", "5,2"].map(|path| restarts(&house, path)), [1, 0, 1, 2, 0]);
    }

    /// A week set from the admin page is what a zone heats to, on the root
    /// and below the child, which gets it from the root.
    #[test]
    fn a_week_the_page_sets_is_what_both_floors_heat_to() {
        use heatbus_node::admin::feed::{self, Incoming};
        use heatbus_node::admin::websocket::{Frame, Opcode};
        let mut house = run(House::at(1, wednesday(11)), 30_000);
        let mut now = 30_000;
        let mut ask = |house: &mut House, text: String| {
            let frame = Frame { opcode: Opcode::Text, payload: (0, text.len()), len: text.len() };
            let Incoming::Ask(ask) = feed::incoming(&frame, text.as_bytes()) else { panic!("{text}") };
            let mut out = [0; feed::MAX_MESSAGE];
            let result = feed::carry_out(
                &ask,
                text.as_bytes(),
                &mut house.root,
                &house.root_ports,
                &mut Receiver::new(),
                0,
                &mut out,
            )
            .unwrap();
            for _ in 0..500 {
                now += STEP_MS as u64;
                house.step(now);
            }
            String::from_utf8(result.to_vec()).unwrap()
        };
        // Every half hour on level 3, at 24.0 °C.
        let cells = "3".repeat(HALF_HOURS);
        for k in [1, 7] {
            let week = format!(r#"{{"type":"week","id":2,"zone":{k},"cells":"{cells}","level_3":24}}"#);
            assert_eq!(ask(&mut house, week), r#"{"type":"result","id":2,"error":null}"#, "zone {k}");
            let entry = house.root.zone_entry(&house.root_ports, k).unwrap();
            let (heats_to, source) = (entry[1], regulate::source(&entry));
            assert_eq!((heats_to, source), (240, Some(SetpointSource::Schedule)), "zone {k}");
            let read = ask(&mut house, format!(r#"{{"type":"read_week","id":3,"zone":{k}}}"#));
            let levels = "[null,null,24,null,null,null,null]";
            let whole = format!(r#"{{"type":"result","id":3,"error":null,"cells":"{cells}","levels":{levels},"#);
            assert!(read.starts_with(&whole), "zone {k}: {read}");
            // And where the level was changed from: this page, by the house's clock.
            let changed = read.split_once(r#""changed":"#).unwrap().1;
            assert!(changed.starts_with(r#"[null,null,null,["page","20"#), "zone {k}: {changed}");
        }
    }

    /// Away, begun from the page, is held in every room whose unit answers,
    /// on both floors, a room with limits above it at its own least, and
    /// ends in all of them at once (§8.7).
    #[test]
    fn away_is_held_in_every_room_that_answers_and_ended_in_all() {
        use heatbus_node::admin::feed::{self, Incoming};
        use heatbus_node::admin::websocket::{Frame, Opcode};
        use heatbus_registers::room_unit as ru;
        let mut house = run(House::at(1, wednesday(11)), 30_000);
        let mut now = 30_000;
        let mut ask = |house: &mut House, text: &str| {
            let frame = Frame { opcode: Opcode::Text, payload: (0, text.len()), len: text.len() };
            let Incoming::Ask(ask) = feed::incoming(&frame, text.as_bytes()) else { panic!("{text}") };
            let mut out = [0; feed::MAX_MESSAGE];
            let (root, ports) = (&mut house.root, &house.root_ports);
            let result =
                feed::carry_out(&ask, text.as_bytes(), root, ports, &mut Receiver::new(), 0, &mut out).unwrap();
            assert!(result.ends_with(br#""error":null}"#), "{text}: {}", String::from_utf8_lossy(result));
            for _ in 0..1_000 {
                now += STEP_MS as u64;
                house.step(now);
            }
        };
        ask(&mut house, r#"{"type":"zone_settings","id":1,"zone":7,"min":16.5}"#);
        ask(&mut house, r#"{"type":"away","id":2,"value":15,"minutes":4320}"#);
        let away = |house: &House| house.root.away_rooms(&house.root_ports);
        let owed = house.root.config().away.owed();
        let mut held = 0;
        for (k, zone) in house.root.config().zones.iter().enumerate().filter(|(_, zone)| !zone.unit.is_here()) {
            if owed & 1 << k != 0 {
                continue;
            }
            held += 1;
            let unit = tree::at(&house.root_ports, zone.unit).unwrap();
            let expected = zone.policy.min.max(DeciCelsius(150)).0.cast_unsigned();
            assert_eq!(unit.word(ru::SETPOINT_OVERRIDE.addr), Some(expected), "zone {k}");
            assert!(away(&house) & 1 << k != 0, "zone {k} follows it");
        }
        assert!(held >= 6 && owed.count_ones() <= 1, "{held} held, owed {owed:#b}");
        assert!(away(&house) & 1 << 1 != 0 && away(&house) & 1 << 7 != 0, "one on each floor");
        ask(&mut house, r#"{"type":"end_away","id":3}"#);
        assert_eq!((away(&house), house.root.config().away.until_utc_s()), (0, None));
        for zone in house.root.config().zones.iter().filter(|zone| !zone.unit.is_here()) {
            let left = tree::at(&house.root_ports, zone.unit).and_then(|unit| unit.word(ru::HOLD_REMAINING.addr + 1));
            assert_eq!(left.unwrap_or(0), 0, "ended in the room at {:?}", zone.unit);
        }
    }

    /// A setpoint asked for a moment after a hold changes that hold, though
    /// the root has not read the hold from the unit yet; and one a moment
    /// after the hold's end is a change for good (review, 21.12.2026: it
    /// went by what the unit last showed, 1 to 2.5 s old).
    #[test]
    fn a_setpoint_right_after_a_hold_or_its_end_goes_by_what_was_asked() {
        use heatbus_node::admin::feed::{self, Incoming};
        use heatbus_node::admin::websocket::{Frame, Opcode};
        let mut house = run(House::at(1, wednesday(11)), 30_000);
        let mut now = 30_000;
        // Ask, then let `steps` of the house's time pass.
        let mut ask = |house: &mut House, text: String, steps: usize| {
            let frame = Frame { opcode: Opcode::Text, payload: (0, text.len()), len: text.len() };
            let Incoming::Ask(ask) = feed::incoming(&frame, text.as_bytes()) else { panic!("{text}") };
            let mut out = [0; feed::MAX_MESSAGE];
            let result = feed::carry_out(
                &ask,
                text.as_bytes(),
                &mut house.root,
                &house.root_ports,
                &mut Receiver::new(),
                0,
                &mut out,
            )
            .unwrap();
            assert!(result.ends_with(br#""error":null}"#), "{text}: {}", String::from_utf8_lossy(result));
            for _ in 0..steps {
                now += STEP_MS as u64;
                house.step(now);
            }
        };
        for k in [1, 7] {
            ask(
                &mut house,
                format!(r#"{{"type":"week","id":1,"zone":{k},"cells":"{}"}}"#, "0".repeat(HALF_HOURS)),
                500,
            );
            ask(&mut house, format!(r#"{{"type":"setpoint","id":2,"zone":{k},"value":21}}"#), 500);
            ask(&mut house, format!(r#"{{"type":"hold","id":3,"zone":{k},"value":17,"minutes":90}}"#), 1);
            ask(&mut house, format!(r#"{{"type":"setpoint","id":4,"zone":{k},"value":17.5}}"#), 500);
            let entry = house.root.zone_entry(&house.root_ports, k).unwrap();
            let (heats_to, source) = (entry[1], regulate::source(&entry));
            assert_eq!((heats_to, source), (175, Some(SetpointSource::Hold)), "zone {k}: the hold at the new value");
            assert_eq!(house.root.config().zones[k].normal, DeciCelsius(210), "zone {k}: its normal as it was");
            ask(&mut house, format!(r#"{{"type":"end_hold","id":5,"zone":{k}}}"#), 1);
            ask(&mut house, format!(r#"{{"type":"setpoint","id":6,"zone":{k},"value":22}}"#), 500);
            let entry = house.root.zone_entry(&house.root_ports, k).unwrap();
            let (heats_to, source) = (entry[1], regulate::source(&entry));
            assert_eq!((heats_to, source), (220, Some(SetpointSource::Normal)), "zone {k}: for good, no hold");
            assert_eq!(house.root.config().zones[k].normal, DeciCelsius(220), "zone {k}");
        }
    }

    /// The house started at `utc_ms` holds every device after half a
    /// minute, and every zone heats to what its week says then.
    fn the_house_is_regulated(utc_ms: u64, night: bool) {
        let house = run(House::at(1, utc_ms), 30_000);
        let held: Vec<_> = tree::held(&house.root_ports, 30_000).map(|h| (h.path, h.stale)).collect();
        let devices = [&[1][..], &[2], &[3], &[4], &[5], &[5, 1], &[5, 2], &[5, 3], &[5, 4], &[5, 5]];
        assert_eq!(held, devices.map(|hops| (Path::from_hops(hops).unwrap(), false)));
        // Every zone's setpoint reached its unit, below the child too, and
        // a zone left open warmed its room.
        for (k, room) in ROOMS.iter().enumerate().take(house.units.len()) {
            let [flags, heats_to, ..] = house.root.zone_entry(&house.root_ports, k).unwrap();
            assert_ne!(flags & REGULATED, 0, "zone {k}");
            assert_eq!(heats_to.cast_signed(), target(room, night), "zone {k}");
            assert_eq!(flags & OPEN != 0, house.rooms[k] > room.start, "zone {k}: {:?}", house.rooms);
        }
    }

    // Review, 20.12.2026: the house took this PC's time, so with weeks in
    // it this test asserted another house by night than by day.
    #[test]
    fn the_root_holds_every_device_and_its_zones_are_regulated_by_day() {
        the_house_is_regulated(wednesday(11), false);
    }

    #[test]
    fn the_root_holds_every_device_and_its_zones_are_regulated_by_night() {
        the_house_is_regulated(wednesday(23), true);
    }

    #[test]
    fn a_house_with_spare_ports_holds_the_same_devices() {
        let house = run(House::on(&SPARE_BOARD, &[], 1, wednesday(11)), 30_000);
        assert_eq!(tree::held(&house.root_ports, 30_000).filter(|held| !held.stale).count(), 10);
        assert_eq!((house.root_ports.len(), house.child_ports.len()), (9, 9), "each board's ports, used or not");
        assert_eq!((room_units(&house.root_ports), room_units(&house.child_ports)), (4, 5));
    }

    #[test]
    fn a_unit_in_no_room_is_held_while_its_zone_is_out_of_use() {
        let house = run(House::on(&BOARD, &[3], 1, wednesday(11)), 30_000);
        assert_eq!(tree::held(&house.root_ports, 30_000).filter(|held| !held.stale).count(), 10, "it still answers");
        let zones = &house.root.config().zones;
        assert_eq!(
            (zones[3].unit, zones[3].name),
            (Path::HERE, Config::DEFAULT.zones[3].name),
            "zone 3 was never set up"
        );
        assert_ne!(zones[2].unit, Path::HERE, "the others have their units");
    }

    #[test]
    fn the_root_holds_what_the_childs_channels_do() {
        use heatbus_node::outputs::Summary;
        use heatbus_registers::coordinator as co;
        let house = run(House::at(1, wednesday(11)), 40_000);
        // The upper floor's zones went down to the child with their channels.
        let zones: Vec<_> = (0..5).map(|ch| house.child.config().channel_zone(ch)).collect();
        assert_eq!(zones, [Some(4), Some(5), Some(6), Some(7), Some(10)]);
        let theirs = house.child.outputs().summary();
        assert_ne!(theirs.open, 0, "a room upstairs heats");
        let mirror = tree::at(&house.root_ports, Path::from_hops(&[CHILD_PORT]).unwrap()).unwrap();
        let word = |addr: u16| mirror.word(addr).unwrap();
        assert_eq!(usize::from(word(co::CHANNELS_COUNT.addr)), BOARD.channels);
        let mut words = [0; Summary::WORDS];
        for (addr, w) in (Summary::FIRST..).zip(&mut words) {
            *w = word(addr);
        }
        assert_eq!(Summary::from_words(words), theirs, "as the root's mirror of the child holds them");
        // The landing runs on its share of the time, with no unit.
        let landing = house.root.config().zones[10];
        assert_eq!(landing.duty_cycle(), Some(30));
        assert_ne!(house.child.regulator().zone(10).unwrap().flags, 0, "the child runs it");
        // The root's own: the garage, regulated nowhere, is open.
        assert_ne!(house.root.outputs().summary().open & ROOMS[9].channels, 0);
    }

    /// Every `rollout` message's ports by path, and the units' versions, as
    /// a feed just opened tells them.
    fn told(house: &House, now_ms: u64) -> (Vec<serde_json::Value>, Vec<String>) {
        use heatbus_node::admin::watch::{Step, Watcher};
        let (mut w, mut out) = (Watcher::NEW, [0; heatbus_node::admin::feed::MAX_MESSAGE]);
        let (mut rollouts, mut versions) = (vec![], vec![]);
        loop {
            match w.step(&house.root, &house.root_ports, &house.update, now_ms, &mut out) {
                Step::Send(text) => {
                    let m: serde_json::Value = serde_json::from_slice(text).unwrap();
                    if m["type"] == "rollout" {
                        rollouts.push(m);
                    } else if m["kind"] == "room_unit" {
                        versions.push(m["fw_version"].as_str().unwrap().to_owned());
                    }
                }
                Step::Quiet => {}
                Step::Done => return (rollouts, versions),
            }
        }
    }

    #[test]
    fn a_rollout_played_reaches_every_unit_and_the_page_is_told_of_both_floors() {
        let mut house = House::at(1, wednesday(12));
        assert!(house.play_rollout(None));
        let house = run(house, 12_000);
        assert_eq!(house.update.state, UpdateState::Trial, "the root still tries the release");
        let (rollouts, versions) = told(&house, 12_000);
        assert!(versions.iter().all(|v| v != "0.1"), "the units are a version behind: {versions:?}");
        let root = rollouts.iter().find(|m| m["path"] == "root").unwrap();
        assert_eq!(root["ports"][0][0], "sending");
        assert!(root["ports"][0][1].as_u64().is_some_and(|pct| (40..=60).contains(&pct)), "{root}");
        // The child's follow, as the root's mirror of it holds them.
        let mut house = run(house, 22_000);
        let (rollouts, _) = told(&house, 22_000);
        let child = rollouts.iter().find(|m| m["path"] == "5").expect("the child's rollout");
        assert_eq!(child["ports"][0][0], "sending", "{child}");
        // Held from the page, nothing moves.
        house.root.pause_rollout(true);
        let mut house = run(house, 42_000);
        let (rollouts, _) = told(&house, 42_000);
        assert!(rollouts.iter().all(|m| m["ports"][0][0] == "paused"), "{rollouts:?}");
        house.root.pause_rollout(false);
        let house = run(house, 122_000);
        let (rollouts, versions) = told(&house, 122_000);
        assert!(versions.iter().all(|v| v == "0.1"), "every unit restarted on the release: {versions:?}");
        assert!(rollouts.iter().all(|m| m["ports"][0][0] == "done"), "{rollouts:?}");
        assert_eq!(house.update.state, UpdateState::Idle);
    }

    #[test]
    fn a_unit_that_fails_a_played_rollout_halts_it_until_the_retry() {
        let mut house = House::at(1, wednesday(12));
        assert!(!house.play_rollout(Some(99)));
        assert!(house.play_rollout(Some(1)));
        let mut house = run(house, 60_000);
        let (rollouts, _) = told(&house, 60_000);
        let root = rollouts.iter().find(|m| m["path"] == "root").unwrap();
        assert_eq!(root["ports"][1], serde_json::json!(["halted", null, true, "trial_not_answered"]));
        house.root.retry_rollout();
        let house = run(house, 120_000);
        let (rollouts, versions) = told(&house, 120_000);
        assert!(versions.iter().all(|v| v == "0.1"), "{versions:?}");
        let root = rollouts.iter().find(|m| m["path"] == "root").unwrap();
        assert_eq!(root["ports"][1], serde_json::json!(["done", null, false, null]));
    }

    #[test]
    fn the_houses_clock_runs_from_its_start() {
        let house = run(House::at(1, wednesday(11)), 5_000);
        assert_eq!(house.root.clock().utc_ms(4_990), Some(wednesday(11) + 4_990));
    }

    #[test]
    fn a_silenced_unit_stops_answering() {
        let mut house = run(House::at(1, wednesday(11)), 30_000);
        assert!(house.silence(6));
        assert!(!house.silence(9), "the zone with no unit");
        for now in (30_000..60_000).step_by(STEP_MS) {
            house.step(now);
        }
        let stale: Vec<_> = tree::held(&house.root_ports, 60_000).filter(|h| h.stale).map(|h| h.path).collect();
        assert_eq!(stale, [Path::from_hops(&[5, 3]).unwrap()]);
    }

    #[test]
    fn a_doubted_thermometer_puts_its_zone_on_the_safe_duty_on_both_floors() {
        use heatbus_node::regulate;
        use heatbus_registers::bits::zone_flags;
        let mut house = run(House::at(1, wednesday(11)), 30_000);
        assert!(!house.doubt(9), "the zone with no unit");
        for k in [1, 6] {
            let [flags, ..] = house.root.zone_entry(&house.root_ports, k).unwrap();
            assert_eq!(flags & zone_flags::LOST, 0, "zone {k}");
            assert!(house.doubt(k));
        }
        for now in (30_000..60_000).step_by(STEP_MS) {
            house.step(now);
        }
        for k in [1, 6] {
            let entry = house.root.zone_entry(&house.root_ports, k).unwrap();
            assert_ne!(entry[0] & zone_flags::LOST, 0, "zone {k}: at once, not after 30 minutes");
            assert_eq!(regulate::duty_pct(&entry), 30, "zone {k}");
        }
        assert!(!tree::held(&house.root_ports, 60_000).any(|h| h.stale), "their units still answer");
    }

    #[test]
    fn a_week_sets_back_the_night_and_the_working_day() {
        let (night_levels, night) = week(DeciCelsius(210), false);
        let (day_levels, day) = week(DeciCelsius(210), true);
        assert_eq!(night_levels[..2], [Some(DeciCelsius(190)), None]);
        assert_eq!(day_levels[..2], [Some(DeciCelsius(190)), Some(DeciCelsius(200))]);
        // Monday 05:30, 06:00, 12:00, 21:30, 22:00.
        let at = |week: &levels::Week, half_hour: usize| week.level(half_hour).number();
        assert_eq!([11, 12, 24, 43, 44].map(|h| at(&night, h)), [1, 0, 0, 0, 1]);
        assert_eq!([11, 12, 15, 16, 33, 34, 44].map(|h| at(&day, h)), [1, 0, 0, 2, 2, 0, 1]);
        assert_eq!(at(&day, 6 * HALF_HOURS_PER_DAY + 24), 2, "on Sunday too");
    }
}
