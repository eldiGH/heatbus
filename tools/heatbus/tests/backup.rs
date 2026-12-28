//! Backups taken from and restored to the real coordinator model, served on
//! a pseudo-terminal as a firmware serves it on the bus.

#![expect(clippy::unwrap_used, reason = "a test's helpers fail the test")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use heatbus::backup::{self, Backup, BoardBackup, UnitBackup};
use heatbus::net::Network;
use heatbus::{cert, setting};
use heatbus_control::levels::Week;
use heatbus_modbus_cli::{Master, week};
use heatbus_node::config::{self, Actuators, Config, ZONES, Zone};
use heatbus_node::coordinator::{Board, Coordinator};
use heatbus_node::errors::Condition;
use heatbus_node::layout::Layout;
use heatbus_node::name::Name;
use heatbus_node::network;
use heatbus_node::poll::child::CLOCK_LEAD_MS;
use heatbus_node::safe_mode::Guarded;
use heatbus_node::shared_weeks::{SharedWeek, WEEKS};
use heatbus_node_sim::house::House;
use heatbus_protocol::path::Path;
use heatbus_protocol::pdu::Request;
use heatbus_protocol::rtu::{Direction, MAX_ADU, Receiver};
use heatbus_protocol::slave::serve;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::PortMode;
use heatbus_serial::Port;

const BOARD: Board = Board {
    fw_version: 0x0102,
    commands: &[],
    ports: &[&[PortMode::RoomUnit, PortMode::UplinkMaster], &[PortMode::RoomUnit], &[PortMode::UplinkSlave]],
    channels: 8,
};

const ROOT_CA: &[u8] = include_bytes!("../../../crates/tls/tests/data/root.der");

/// How many replies to drop, and to requests starting at which register.
#[derive(Clone, Copy, Default)]
struct Drops {
    start: u16,
    left: u32,
}

/// One step of the simulated house, ms.
const STEP_MS: u64 = 20;

/// What the pseudo-terminal leads to.
enum Served {
    /// A coordinator with nothing on its ports.
    Alone(Box<Coordinator>),
    /// The root of the simulated house, with a coordinator below it, and
    /// the house's time in ms.
    House(Box<House>, u64),
}

impl Served {
    fn coordinator(&mut self) -> &mut Coordinator {
        match self {
            Served::Alone(coordinator) => coordinator,
            Served::House(house, _) => &mut house.root,
        }
    }

    /// Run the house on by `ms`.
    fn run(&mut self, ms: u64) {
        if let Served::House(house, now) = self {
            for _ in 0..ms / STEP_MS {
                *now += STEP_MS;
                house.step(*now);
            }
        }
    }
}

/// What the test and the coordinator's thread share.
struct Shared {
    served: Mutex<Served>,
    drops: Mutex<Drops>,
    stop: AtomicBool,
    /// Whether the coordinator runs in safe mode.
    safe: AtomicBool,
}

/// A coordinator on a pseudo-terminal, until dropped.
struct Rig {
    shared: Arc<Shared>,
    server: Option<JoinHandle<()>>,
    path: PathBuf,
}

impl Rig {
    fn start() -> Rig {
        Rig::of(Served::Alone(Box::new(Coordinator::new(&BOARD, Config::DEFAULT))))
    }

    /// The simulated house, run until its root holds the coordinator below.
    fn house() -> Rig {
        // In December 2026, and the few ms past a second that let the root's
        // clock go down at one of its steps: it is written on the ms or a
        // second later, and one that never went would hold up the sweep of
        // the devices below.
        let start = 850_000_000_000 + (1_000 - CLOCK_LEAD_MS) % STEP_MS;
        let mut house = Served::House(Box::new(House::at(1, start)), 0);
        house.run(30_000);
        Rig::of(house)
    }

    fn of(what: Served) -> Rig {
        let port = Port::pty().unwrap();
        let path = port.name().to_path_buf();
        let shared = Arc::new(Shared {
            served: Mutex::new(what),
            drops: Mutex::new(Drops::default()),
            stop: AtomicBool::new(false),
            safe: AtomicBool::new(false),
        });
        let theirs = Arc::clone(&shared);
        // A coordinator is large, and a debug build copies it about.
        let server = std::thread::Builder::new().stack_size(64 << 20).spawn(move || Rig::serve(port, &theirs)).unwrap();
        Rig { shared, server: Some(server), path }
    }

    fn serve(mut port: Port, shared: &Shared) {
        let Shared { served, drops, stop, safe } = shared;
        let started = Instant::now();
        let mut rx = Receiver::new(Direction::Request);
        let (mut buf, mut out) = ([0u8; 256], [0u8; MAX_ADU]);
        while !stop.load(Ordering::Relaxed) {
            let now = u64::try_from(started.elapsed().as_millis()).unwrap();
            let n = port.read_timeout(&mut buf, Duration::from_millis(5)).unwrap();
            // Faster than the clock on the wall, so that a test need not wait.
            served.lock().unwrap().run(200);
            for &byte in &buf[..n] {
                let Some(frame) = rx.push(byte) else { continue };
                let adu = frame.unwrap();
                let start = match Request::decode(adu.pdu).unwrap() {
                    Request::ReadHolding { start, .. } | Request::WriteMultiple { start, .. } => start,
                    Request::WriteSingle { addr, .. } => addr,
                };
                let mut held = served.lock().unwrap();
                let safe = safe.load(Ordering::Relaxed);
                held.coordinator().set_condition(Condition::SafeMode, safe);
                let mut bank = match &mut *held {
                    Served::Alone(coordinator) => coordinator.bank(&[], now),
                    Served::House(house, now) => house.root.bank(&house.root_ports, *now),
                };
                let served = serve(1, adu, &mut Guarded { device: &mut bank, safe }, &mut out);
                let mut drops = drops.lock().unwrap();
                if drops.left > 0 && drops.start == start {
                    drops.left -= 1;
                } else if let Some(len) = served.reply {
                    port.write_all(&out[..len]).unwrap();
                }
            }
        }
    }

    /// The tool's side of it. A high speed keeps the waits short.
    fn net(&self) -> Network {
        Network::new(Master::new(Port::serial(self.path.to_str().unwrap(), 115_200).unwrap(), 1, 115_200)).unwrap()
    }

    fn config(&self) -> Box<Config> {
        Box::new(*self.shared.served.lock().unwrap().coordinator().config())
    }

    fn drop_replies(&self, start: u16, left: u32) {
        *self.shared.drops.lock().unwrap() = Drops { start, left };
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
    }
}

/// `values` as changes to `settings`.
fn changes(settings: &'static [setting::Setting], values: &[(&str, &str)]) -> Vec<(usize, u16)> {
    let change = |&(key, value): &(&str, &str)| {
        let s = setting::find(settings, key).unwrap();
        (settings.iter().position(|x| x == s).unwrap(), s.parse(value).unwrap())
    };
    values.iter().map(change).collect()
}

/// Something of everything a backup holds.
fn configure(net: &mut Network) {
    net.set_house(changes(&setting::HOUSE, &[("language", "english"), ("utc-offset", "-03:30")])).unwrap();
    net.set_zone(
        0,
        changes(
            &setting::ZONE,
            &[
                ("min", "16"),
                ("max", "24"),
                ("setpoint", "21.5"),
                ("guard-max", "23"),
                ("control", "duty-cycle"),
                ("share", "45"),
            ],
        ),
    )
    .unwrap();
    net.name_zone(0, "Living room").unwrap();
    net.set_unit(0, Path::from_hops(&[1]).unwrap()).unwrap();
    let lengths_dm = core::array::from_fn(|ch| if ch == 0 { 425 } else { 0 });
    net.set_actuators(0, Actuators { channels: 0b101, nc: 0b100, lengths_dm, ..Actuators::NONE }).unwrap();
    net.set_min_open_length(300).unwrap();
    net.set_week(0, &week::parse("level 3 21.0\nmon-fri 06:30-08:00 3").unwrap()).unwrap();
    net.set_zone(47, changes(&setting::ZONE, &[("guard", "off")])).unwrap();
    net.set_network_text(network::SSID, network::SSID_BYTES, "home", "the Wi-Fi's name").unwrap();
    net.set_network_text(network::ADMIN_FRAME, network::FRAME_BYTES, "https://ha.example", "the frame").unwrap();
    net.set_mqtt_ca(ROOT_CA).unwrap();
    let mut layout = Layout::DEFAULT;
    layout.set_group(0, Name::of("Ground floor").unwrap(), &[3, 0]).unwrap();
    layout.set_group(1, Name::of("Piętro").unwrap(), &[47]).unwrap();
    net.set_layout(&layout).unwrap();
    // Those from the start in other places, one of them taken away.
    let shape = week::parse_shape("mon-fri 06:30-08:00 3\nsat,sun 22:00-06:00 7").unwrap();
    net.set_shared_week(0, &SharedWeek::NONE).unwrap();
    net.set_shared_week(4, &SharedWeek { name: Name::of("Ours").unwrap(), week: shape }).unwrap();
    for (k, i) in [(0, 4), (5, 1), (47, 4)] {
        net.follow_week(k, Some(i)).unwrap();
    }
}

/// A backup as a file holds it.
fn file(net: &mut Network) -> String {
    toml::to_string(&backup::take(net, |_| {}).unwrap().backup).unwrap()
}

#[test]
fn a_restore_makes_another_coordinator_the_same_though_the_line_loses_replies() {
    let (from, to) = (Rig::start(), Rig::start());
    let mut net = from.net();
    configure(&mut net);
    from.drop_replies(network::ADMIN_FRAME, 1);
    let text = file(&mut net);
    assert!(text.contains("admin_frame"), "a lost reply does not leave a setting out: {text}");

    let mut net = to.net();
    net.name_zone(6, "old").unwrap();
    let mut old = Layout::DEFAULT;
    old.set_group(4, Name::of("Old").unwrap(), &[0, 9]).unwrap();
    net.set_layout(&old).unwrap();
    // Zones that follow other weeks there, one of which follows none in the file.
    net.follow_week(5, Some(0)).unwrap();
    net.follow_week(9, Some(1)).unwrap();
    to.drop_replies(co::ZONE_UNIT.addr, 1);
    backup::restore(&mut net, &Backup::parse(&text).unwrap(), |_| {}).unwrap();
    let (from, to) = (from.config(), to.config());
    assert_eq!(from.house, to.house);
    assert_eq!(from.network, to.network);
    assert_eq!(from.layout, to.layout);
    assert_eq!(from.layout.group_of(47), Some(1));
    // The weeks that rooms share are the same, though not in the same places.
    let shared = |config: &Config| {
        let weeks =
            (0..WEEKS).filter_map(|i| Some((*config.shared_weeks.get(i)?, config.shared_weeks.zones(i).collect())));
        weeks.collect::<Vec<(SharedWeek, Vec<usize>)>>()
    };
    let wanted = shared(&from);
    assert_eq!(wanted, shared(&to));
    assert_eq!(wanted.iter().map(|(_, zones)| &zones[..]).collect::<Vec<_>>(), [&[5][..], &[0, 47]]);
    assert_eq!((from.manifold.min_open_dm, to.manifold.min_open_dm), (300, 300));
    for (k, (from, to)) in from.zones.iter().zip(&to.zones).enumerate() {
        assert_eq!(from, to, "zone {k}");
    }
}

#[test]
fn a_file_that_is_no_backup_is_refused() {
    let cargo = include_str!("../Cargo.toml");
    let misspelt = "[[zones]]\nnumber = 0\nname = \"Living room\"\n";
    for text in [
        "",
        "# nothing\n",
        cargo,
        misspelt,
        "[network]\nssid = \"home\"\n",
        "[[unit]]\nco2 = \"5\"\n",
        "[ports.1]\nmodus = \"x\"\n",
    ] {
        assert!(Backup::parse(text).is_err(), "{text}");
    }
}

#[test]
fn a_mistake_anywhere_in_the_file_is_found_before_anything_is_written() {
    let rig = Rig::start();
    let mut net = rig.net();
    configure(&mut net);
    let before = rig.config();
    let long = format!("[[zone]]\nnumber = 1\nname = \"{}\"\n", "x".repeat(200));
    for text in [
        "[[zone]]\nnumber = 30\nsetpont = \"21\"\n",
        "[[zone]]\nnumber = 48\nname = \"Attic\"\n",
        "[[zone]]\nnumber = 3\nname = \"One\"\n[[zone]]\nnumber = 3\nname = \"Two\"\n",
        "[[zone]]\nnumber = 3\nunit = \"1\"\n[[zone]]\nnumber = 4\nunit = \"1\"\n",
        "[[zone]]\nnumber = 3\nactuators = { board = \"here\", channels = \"0,2\" }\n\
         [[zone]]\nnumber = 4\nactuators = { board = \"here\", channels = \"2\" }\n",
        "[network]\nmqtt_ca = \"rubbish\"\n",
        "[network]\nwifi = \"a name much longer than the 32 bytes of an SSID\"\n",
        "[[group]]\nname = \"\"\n",
        "[[group]]\nname = \"Up\"\nzones = [48]\n",
        "[[group]]\nname = \"Up\"\nzones = [1]\n[[group]]\nname = \"Down\"\nzones = [2, 1]\n",
        "[[shared_week]]\nname = \"\"\n",
        "[[shared_week]]\nname = \"Home\"\nweek = \"mon 06:00-08:00 21.0\"\n",
        "[[shared_week]]\nname = \"Home\"\nzones = [48]\n",
        "[[shared_week]]\nname = \"Home\"\nzones = [1]\n[[shared_week]]\nname = \"Away\"\nzones = [1]\n",
        "[ports.9]\nmode = \"room_unit\"\n",
        "[[board]]\npath = \"0\"\nmin_open = \"30 m\"\n",
        "[[board]]\npath = \"1\"\nmin_open = \"far\"\n",
        "[[unit]]\npath = \"0\"\n",
        "[[unit]]\npath = \"1\"\n[[board]]\npath = \"1\"\nmin_open = \"30 m\"\n",
        "[[unit]]\npath = \"1\"\ntemperature = \"5.01 °C\"\n",
        "[[unit]]\npath = \"1\"\nlight = \"5\"\n",
        "[[unit]]\npath = \"1\"\n[[unit]]\npath = \"1\"\n",
        "[[board]]\npath = \"1\"\nmin_open = \"30 m\"\n[[board]]\npath = \"1\"\nmin_open = \"20 m\"\n",
        &long,
    ] {
        let backup = Backup::parse(text).unwrap();
        assert!(backup::restore(&mut net, &backup, |_| {}).is_err(), "{text}");
        assert_eq!(rig.config(), before, "{text}");
    }
    assert!(before.house != config::House::DEFAULT && before.zones[0] != Zone::DEFAULT);
}

/// A house with no week for rooms to share is backed up as such, and a file
/// from before there were any takes none away, but each room's week is then
/// its own.
#[test]
fn a_backup_says_where_no_week_is_shared_and_an_older_one_says_nothing() {
    let rig = Rig::start();
    let mut net = rig.net();
    configure(&mut net);
    let mut backup = backup::take(&mut net, |_| {}).unwrap().backup;
    let weeks = (0..WEEKS).filter_map(|i| rig.config().shared_weeks.get(i).copied()).collect::<Vec<_>>();
    let shape = rig.config().zones[47].week;
    backup.shared_weeks = None;
    let older = Backup::parse(&toml::to_string(&backup).unwrap()).unwrap();
    assert_eq!(older.shared_weeks, None);
    backup::restore(&mut net, &older, |_| {}).unwrap();
    let held = rig.config();
    assert_eq!((0..WEEKS).filter_map(|i| held.shared_weeks.get(i).copied()).collect::<Vec<_>>(), weeks);
    assert!((0..ZONES).all(|k| held.shared_weeks.followed_by(k).is_none()));
    assert_ne!(held.zones[47].week, shape, "the file's own");
    backup.shared_weeks = Some(Vec::new());
    let none = Backup::parse(&toml::to_string(&backup).unwrap()).unwrap();
    assert_eq!(none.shared_weeks, Some(Vec::new()));
    backup::restore(&mut net, &none, |_| {}).unwrap();
    assert!((0..WEEKS).all(|i| rig.config().shared_weeks.get(i).is_none()));
    assert_eq!(backup::take(&mut net, |_| {}).unwrap().backup.shared_weeks, Some(Vec::new()));
}

/// Weeks that change places, and a level taken out of use in a room that
/// follows one before and after: the rooms end on the file's.
#[test]
fn weeks_that_change_places_are_restored_with_their_rooms() {
    let rig = Rig::start();
    let mut net = rig.net();
    let levels = |text: &str| week::parse(text).unwrap();
    net.set_week(2, &levels("level 1 18.0")).unwrap();
    net.set_week(3, &levels("level 1 17.0\nlevel 2 21.0")).unwrap();
    net.follow_week(2, Some(1)).unwrap();
    net.follow_week(3, Some(0)).unwrap();
    let wanted = Backup::parse(&file(&mut net)).unwrap();
    let nights = rig.config().shared_weeks.get(0).copied().unwrap();
    let working = rig.config().shared_weeks.get(1).copied().unwrap();
    net.set_shared_week(0, &working).unwrap();
    net.set_shared_week(1, &nights).unwrap();
    net.set_week(2, &(levels("level 1 18.0\nlevel 2 19.0").0, nights.week)).unwrap();
    net.follow_week(4, Some(1)).unwrap();
    backup::restore(&mut net, &wanted, |_| {}).unwrap();
    let held = rig.config();
    assert_eq!([2, 3, 4].map(|k| held.shared_weeks.followed_by(k)), [Some(1), Some(0), None]);
    assert_eq!([2, 3, 4].map(|k| held.zones[k].week), [working.week, nights.week, Week::NORMAL]);
    assert_eq!([2, 3].map(|k| held.zones[k].others[1].map(|level| level.0)), [None, Some(210)]);
    assert_eq!(backup::take(&mut net, |_| {}).unwrap().backup, wanted);
}

#[test]
fn a_room_whose_shared_week_changes_place_has_no_other_week_meanwhile() {
    let rig = Rig::start();
    let mut net = rig.net();
    net.follow_week(3, Some(1)).unwrap();
    let wanted = Backup::parse(&file(&mut net)).unwrap();
    let [nights, working] = [0, 1].map(|i| rig.config().shared_weeks.get(i).copied().unwrap());
    net.set_shared_week(0, &working).unwrap();
    net.follow_week(3, Some(0)).unwrap();
    net.set_shared_week(1, &nights).unwrap();
    let mut had = Vec::new();
    backup::restore(&mut net, &wanted, |_| had.push(rig.config().zones[3].week)).unwrap();
    assert!(had.iter().all(|&week| week == working.week), "it has the same days before and after");
    assert_eq!(rig.config().shared_weeks.followed_by(3), Some(1));
}

#[test]
fn a_certificate_that_ends_in_a_zero_byte_is_backed_up_whole() {
    let rig = Rig::start();
    let mut net = rig.net();
    let mut der = ROOT_CA.to_vec();
    *der.last_mut().unwrap() = 0;
    net.set_mqtt_ca(&der).unwrap();
    let backup = Backup::parse(&file(&mut net)).unwrap();
    assert_eq!(cert::from_pem(&backup.network.unwrap().mqtt_ca).unwrap(), der);
}

#[test]
fn a_coordinator_in_safe_mode_is_neither_backed_up_nor_restored() {
    let rig = Rig::start();
    let mut net = rig.net();
    configure(&mut net);
    let backup = backup::take(&mut net, |_| {}).unwrap().backup;
    rig.shared.safe.store(true, Ordering::Relaxed);
    let taken = backup::take(&mut net, |_| {}).unwrap_err();
    let restored = backup::restore(&mut net, &backup, |_| {}).unwrap_err();
    for error in [taken, restored] {
        assert!(error.to_string().contains("safe mode"), "{error:#}");
    }
}

#[test]
fn a_coordinator_below_has_its_own_length_kept() {
    let rig = Rig::house();
    let mut net = rig.net();
    let taken = backup::take(&mut net, |_| {}).unwrap();
    assert!(taken.untold.is_empty(), "{:?}", taken.untold);
    let mut backup = taken.backup;
    let [board] = &mut backup.boards[..] else { panic!("one coordinator below: {:?}", backup.boards) };
    let path: Path = board.path.parse().unwrap();
    assert_ne!(net.min_open_length_of(path).unwrap(), 123);
    board.min_open = "12.3 m".to_owned();
    board.name = Some("Loft".to_owned());
    // One that nothing answers for ends no restore, nor does a name the
    // coordinator refuses: for no port of its board, and for a room unit's
    // place. (The review of 24.12.2026: such a name stopped it part way.)
    let away =
        |path: &str| BoardBackup { path: path.to_owned(), name: Some("x".to_owned()), min_open: "5 m".to_owned() };
    backup.units.clear();
    backup.boards.insert(0, away("9"));
    backup.boards.insert(1, away("1"));
    let missed = backup::restore(&mut net, &backup, |_| {}).unwrap();
    assert_eq!(missed.iter().map(|(path, _)| path.to_string()).collect::<Vec<_>>(), ["[9]", "[9]", "[1]", "[1]"]);
    assert!(missed.iter().step_by(2).all(|(_, why)| why.to_string() == "its name"), "{missed:?}");
    assert_eq!(net.board_name(path).unwrap().unwrap().as_str(), "Loft", "the board after them has its name");
    let started = Instant::now();
    while net.min_open_length_of(path).unwrap() != 123 {
        assert!(started.elapsed() < Duration::from_secs(20), "it never held it");
        std::thread::sleep(Duration::from_millis(50));
    }
    // A file that does not name it leaves it.
    backup.boards.clear();
    assert!(backup::restore(&mut net, &backup, |_| {}).unwrap().is_empty());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(net.min_open_length_of(path).unwrap(), 123);
}

/// Wait until `done`, at most 20 s.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(20), "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// More offsets than the root has room for at once, on units on both
/// floors, and a unit that is not there.
#[test]
fn the_room_units_offsets_are_backed_up_and_restored_and_one_away_is_told() {
    let rig = Rig::house();
    let mut net = rig.net();
    let taken = backup::take(&mut net, |_| {}).unwrap();
    assert!(taken.untold.is_empty(), "{:?}", taken.untold);
    let none = taken.backup;
    assert!(none.units.len() > 4 && none.units.iter().all(|unit| unit.offsets.is_empty()), "{:?}", none.units);
    let mut wanted = none.clone();
    let offsets = [("temperature", "-0.35 °C"), ("humidity", "1.50 %"), ("co2", "-40 ppm"), ("pressure", "0.50 hPa")];
    for unit in &mut wanted.units {
        unit.offsets = offsets.map(|(key, value)| (key.to_owned(), value.to_owned())).into();
    }
    let mut file = wanted.clone();
    file.units.insert(0, UnitBackup { path: "9".to_owned(), ..wanted.units[0].clone() });
    let missed = backup::restore(&mut net, &file, |_| {}).unwrap();
    assert_eq!(missed.iter().map(|(path, _)| path.to_string()).collect::<Vec<_>>(), ["[9]"], "{missed:?}");
    until("the units hold them", || backup::take(&mut net, |_| {}).unwrap().backup == wanted);
    // A file from before them leaves them; one that names the units without any ends them.
    backup::restore(&mut net, &Backup { units: Vec::new(), ..none.clone() }, |_| {}).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(backup::take(&mut net, |_| {}).unwrap().backup, wanted);
    backup::restore(&mut net, &none, |_| {}).unwrap();
    until("the units have none", || backup::take(&mut net, |_| {}).unwrap().backup == none);
}

/// Any device below is restarted by its path, also twice at once, and is
/// seen to run anew.
#[test]
fn a_device_below_is_restarted_by_its_path() {
    let rig = Rig::house();
    let mut net = rig.net();
    for path in ["1", "5", "5,1", "5,1"].map(|path| path.parse::<Path>().unwrap()) {
        let before = net.lives(path).unwrap();
        net.restart(path).unwrap();
        until("it runs anew", || net.lives(path).is_ok_and(|now| before.ended_by(now)));
    }
    for (path, why) in [("9", "[9]"), ("1,1", "[1,1]")] {
        let refused = net.lives(path.parse().unwrap()).unwrap_err();
        assert!(refused.to_string().contains(why), "{refused:#}");
        assert!(net.restart(path.parse().unwrap()).is_err());
    }
}

/// The file that the admin page's tests read and write too
/// (`admin-page/src/lib/backup.test.ts`): what this tool makes of it, word
/// for word, is what the page must make of the same house.
#[test]
fn the_shared_file_is_restored_and_written_back_word_for_word() {
    let shared = include_str!("data/house.toml");
    let rig = Rig::start();
    let mut net = rig.net();
    let backup = Backup::parse(shared).unwrap();
    let missed = backup::restore(&mut net, &backup, |_| {}).unwrap();
    assert_eq!(missed.len(), backup.boards.len() + backup.units.len(), "nothing is on its ports");
    let mut taken = backup::take(&mut net, |_| {}).unwrap().backup;
    taken.boards.clone_from(&backup.boards);
    taken.units.clone_from(&backup.units);
    let written = toml::to_string(&taken).unwrap();
    assert_eq!(written, shared, "the tool writes:\n{written}");
}
