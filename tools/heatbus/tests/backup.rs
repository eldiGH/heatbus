//! Backups taken from and restored to the real coordinator model, served on
//! a pseudo-terminal as a firmware serves it on the bus.

#![expect(clippy::unwrap_used, reason = "a test's helpers fail the test")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use heatbus::backup::{self, Backup};
use heatbus::net::Network;
use heatbus::{cert, setting};
use heatbus_modbus_cli::{Master, week};
use heatbus_node::config::{Actuators, Config, House, Zone};
use heatbus_node::coordinator::{Board, Coordinator};
use heatbus_node::errors::Condition;
use heatbus_node::layout::Layout;
use heatbus_node::name::Name;
use heatbus_node::network;
use heatbus_node::poll::Port as Polled;
use heatbus_node::safe_mode::Guarded;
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

/// What the test and the coordinator's thread share.
struct Shared {
    coordinator: Mutex<Box<Coordinator>>,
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
        let port = Port::pty().unwrap();
        let path = port.name().to_path_buf();
        let shared = Arc::new(Shared {
            coordinator: Mutex::new(Box::new(Coordinator::new(&BOARD, Config::DEFAULT))),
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
        let Shared { coordinator, drops, stop, safe } = shared;
        let ports: Vec<Polled> = Vec::new();
        let started = Instant::now();
        let mut rx = Receiver::new(Direction::Request);
        let (mut buf, mut out) = ([0u8; 256], [0u8; MAX_ADU]);
        while !stop.load(Ordering::Relaxed) {
            let now = u64::try_from(started.elapsed().as_millis()).unwrap();
            let n = port.read_timeout(&mut buf, Duration::from_millis(5)).unwrap();
            for &byte in &buf[..n] {
                let Some(frame) = rx.push(byte) else { continue };
                let adu = frame.unwrap();
                let start = match Request::decode(adu.pdu).unwrap() {
                    Request::ReadHolding { start, .. } | Request::WriteMultiple { start, .. } => start,
                    Request::WriteSingle { addr, .. } => addr,
                };
                let mut coordinator = coordinator.lock().unwrap();
                let safe = safe.load(Ordering::Relaxed);
                coordinator.set_condition(Condition::SafeMode, safe);
                let served = serve(1, adu, &mut Guarded { device: &mut coordinator.bank(&ports, now), safe }, &mut out);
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
        Box::new(*self.shared.coordinator.lock().unwrap().config())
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
        changes(&setting::ZONE, &[("min", "16"), ("max", "24"), ("setpoint", "21.5"), ("guard-max", "23")]),
    )
    .unwrap();
    net.name_zone(0, "Living room").unwrap();
    net.set_unit(0, Path::from_hops(&[1]).unwrap()).unwrap();
    net.set_actuators(0, Actuators { board: Path::HERE, channels: 0b101, other: 0b100 }).unwrap();
    net.set_loop_length(0, Some(425)).unwrap();
    net.set_min_open_length(300).unwrap();
    net.set_grid(0, &week::parse("mon-fri 06:30-08:00 21.0").unwrap()).unwrap();
    net.set_zone(47, changes(&setting::ZONE, &[("guard", "off")])).unwrap();
    net.set_network_text(network::SSID, network::SSID_BYTES, "home", "the Wi-Fi's name").unwrap();
    net.set_network_text(network::ADMIN_FRAME, network::FRAME_BYTES, "https://ha.example", "the frame").unwrap();
    net.set_mqtt_ca(ROOT_CA).unwrap();
    let mut layout = Layout::DEFAULT;
    layout.set_group(0, Name::of("Ground floor").unwrap(), &[3, 0]).unwrap();
    layout.set_group(1, Name::of("Piętro").unwrap(), &[47]).unwrap();
    net.set_layout(&layout).unwrap();
}

/// A backup as a file holds it.
fn file(net: &mut Network) -> String {
    toml::to_string(&backup::take(net, |_| {}).unwrap()).unwrap()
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
    to.drop_replies(co::ZONE_UNIT.addr, 1);
    backup::restore(&mut net, &Backup::parse(&text).unwrap(), |_| {}).unwrap();
    let (from, to) = (from.config(), to.config());
    assert_eq!(from.house, to.house);
    assert_eq!(from.network, to.network);
    assert_eq!(from.layout, to.layout);
    assert_eq!(from.layout.group_of(47), Some(1));
    assert_eq!((from.manifold.min_open_dm, to.manifold.min_open_dm), (300, 300));
    for (k, (from, to)) in from.zones.iter().zip(&to.zones).enumerate() {
        assert_eq!(from, to, "zone {k}");
    }
}

#[test]
fn a_file_that_is_no_backup_is_refused() {
    let cargo = include_str!("../Cargo.toml");
    let misspelt = "[[zones]]\nnumber = 0\nname = \"Living room\"\n";
    for text in ["", "# nothing\n", cargo, misspelt, "[network]\nssid = \"home\"\n", "[ports.1]\nmodus = \"x\"\n"] {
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
        "[network]\nmqtt_ca = \"rubbish\"\n",
        "[network]\nwifi = \"a name much longer than the 32 bytes of an SSID\"\n",
        "[[group]]\nname = \"\"\n",
        "[[group]]\nname = \"Up\"\nzones = [48]\n",
        "[[group]]\nname = \"Up\"\nzones = [1]\n[[group]]\nname = \"Down\"\nzones = [2, 1]\n",
        "[ports.9]\nmode = \"room_unit\"\n",
        &long,
    ] {
        let backup = Backup::parse(text).unwrap();
        assert!(backup::restore(&mut net, &backup, |_| {}).is_err(), "{text}");
        assert_eq!(rig.config(), before, "{text}");
    }
    assert!(before.house != House::DEFAULT && before.zones[0] != Zone::DEFAULT);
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
    let backup = backup::take(&mut net, |_| {}).unwrap();
    rig.shared.safe.store(true, Ordering::Relaxed);
    let refused =
        [backup::take(&mut net, |_| {}).unwrap_err(), backup::restore(&mut net, &backup, |_| {}).unwrap_err()];
    for error in refused {
        assert!(error.to_string().contains("safe mode"), "{error:#}");
    }
}
