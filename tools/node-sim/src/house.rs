//! A simulated house for the admin page (`docs/notes/admin-page.md`): a
//! root coordinator, K1, with a room unit on its port 1 and a child
//! coordinator, K2, on its port 2, which has a room unit on each of its
//! ports 1 and 2. Every device runs the firmware's own model: the
//! coordinators `heatbus_node::coordinator`, the units [`Sim`]. The links
//! are in memory, a transaction a port every step: each request goes through the
//! poller's master codec, `serve` and back, as on a wire.
//!
//! The contract: call [`House::step`] every few ms with the time since the
//! house started.

use std::time::{SystemTime, UNIX_EPOCH};

use heatbus_node::clock::UNIX_2000_S;
use heatbus_node::config::Config;
use heatbus_node::coordinator::{Board, Coordinator};
use heatbus_node::poll::{Failure, Port};
use heatbus_node::stored::Set;
use heatbus_node::text::Text;
use heatbus_protocol::path::Path;
use heatbus_protocol::rtu::{Adu, Direction, MAX_ADU, Receiver};
use heatbus_protocol::slave::serve;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::bits::zone_flags::OPEN;
use heatbus_registers::enums::{Command, PortMode, ZoneMode};

use crate::sim::Sim;

/// The simulated coordinators' board: two master ports and an uplink, as
/// the bench's.
pub static BOARD: Board = Board {
    fw_version: heatbus_node::fw_version(env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR")),
    commands: &[Command::Reboot],
    ports: &[
        &[PortMode::RoomUnit, PortMode::UplinkMaster],
        &[PortMode::RoomUnit, PortMode::UplinkMaster],
        &[PortMode::UplinkSlave],
    ],
    channels: 8,
};

/// The zones: their names, their units' paths from the root (the last has
/// no unit yet), their manual setpoints, and their rooms' temperatures at
/// the start, °C.
const ZONES: [(&str, &[u8], i16, f64); 4] = [
    ("Living room", &[1], 215, 20.6),
    ("Bedroom", &[2, 1], 190, 19.4),
    ("Bathroom", &[2, 2], 230, 22.1),
    ("Hall", &[], 180, 18.0),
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
    /// The root's ports: a room unit, the child.
    pub root_ports: Vec<Port>,
    /// The child coordinator on the root's port 2.
    pub child: Coordinator,
    /// The child's ports: two room units.
    pub child_ports: Vec<Port>,
    /// The room units: the root's port 1's, then the child's ports 1 and
    /// 2's, which are zones 0, 1 and 2's.
    pub units: [Sim; 3],
    /// Their rooms' temperatures, °C.
    rooms: [f64; 3],
    next_second_ms: u64,
}

/// A coordinator's configuration with `modes` for its ports.
fn with_ports(mut config: Config, modes: &[PortMode]) -> Config {
    for (i, &mode) in modes.iter().enumerate() {
        config.ports.modes[i] = mode;
        config.ports.set = config.ports.set.union(Set::NONE.with(i));
    }
    config
}

impl House {
    /// The house just started; `seed` starts the first unit's noise, the
    /// others the next seeds.
    pub fn new(seed: u64) -> House {
        let mut root = Config::DEFAULT;
        root.network = root.network.with_root(1);
        for (k, (name, unit, ..)) in ZONES.iter().enumerate() {
            let zone = &mut root.zones[k];
            zone.name = Text::of(name).expect("a short name");
            if !unit.is_empty() {
                zone.set_unit(Path::from_hops(unit).expect("a short path"));
            }
            zone.set_mode(if k == 1 { ZoneMode::Manual } else { ZoneMode::Auto });
        }
        let modes = [PortMode::RoomUnit, PortMode::UplinkMaster, PortMode::UplinkSlave];
        let root = with_ports(root, &modes);
        let child = with_ports(Config::DEFAULT, &[PortMode::RoomUnit, PortMode::RoomUnit, PortMode::UplinkSlave]);
        let mut house = House {
            root: Coordinator::new(&BOARD, root),
            root_ports: vec![Port::of(PortMode::RoomUnit, 1), Port::of(PortMode::UplinkMaster, 1), Port::Off],
            child: Coordinator::new(&BOARD, child),
            child_ports: vec![Port::of(PortMode::RoomUnit, 1), Port::of(PortMode::RoomUnit, 1), Port::Off],
            units: [Sim::new(1, seed), Sim::new(1, seed + 1), Sim::new(1, seed + 2)],
            rooms: [ZONES[0].3, ZONES[1].3, ZONES[2].3],
            next_second_ms: 0,
        };
        for (k, (.., setpoint, _)) in ZONES.iter().enumerate() {
            house.root.set_manual(k, DeciCelsius(*setpoint));
        }
        for unit in &mut house.units {
            unit.verbose = false;
        }
        for port in house.root_ports.iter_mut().chain(&mut house.child_ports) {
            port.look(true);
        }
        house
    }

    /// Run the house to `now_ms`: each second the units' rooms and both
    /// coordinators, then every request due, as the firmware does.
    pub fn step(&mut self, now_ms: u64) {
        if now_ms >= self.next_second_ms {
            self.next_second_ms = now_ms - now_ms % 1000 + 1000;
            self.root.clock_mut().set_ms(now_ms, utc_ms());
            for (k, (unit, room)) in self.units.iter_mut().zip(&mut self.rooms).enumerate() {
                let open = self.root.zone_entry(&self.root_ports, k).is_some_and(|[flags, ..]| flags & OPEN != 0);
                *room += if open { WARMING } else { -COOLING };
                unit.env.temp = Some(*room);
                // What a simulated unit logs goes nowhere here.
                drop(unit.tick());
            }
            self.root.advance(now_ms, &mut self.root_ports);
            self.child.advance(now_ms, &mut self.child_ports);
        }
        let [first, rest @ ..] = &mut self.units;
        for (port, unit) in self.child_ports.iter_mut().zip(rest) {
            poll_unit(port, unit, now_ms);
        }
        poll_unit(&mut self.root_ports[0], first, now_ms);
        poll_child(&mut self.root_ports[1], &mut self.child, &self.child_ports, now_ms);
        if self.root_ports.iter_mut().any(Port::take_news) || self.root.has_news() {
            self.root.advance(now_ms, &mut self.root_ports);
        }
        if self.child_ports.iter_mut().any(Port::take_news) || self.child.has_news() {
            self.child.advance(now_ms, &mut self.child_ports);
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

/// The request due on `port`'s room unit, answered by `unit`: one a step,
/// as a line takes its time, where answered at once a poller may be due
/// again at the same ms.
fn poll_unit(port: &mut Port, unit: &mut Sim, now_ms: u64) {
    let Some(poller) = port.room_unit_mut() else { return };
    let (mut req, mut out) = ([0; MAX_ADU], [0; MAX_ADU]);
    if poller.due_ms() <= now_ms
        && let Some((_, n)) = poller.request(now_ms, &mut req)
    {
        let len = answer(&req[..n], |adu| unit.handle(adu, &mut out).len);
        let _ = poller.reply(now_ms, len.map_or(Err(Failure::Timeout), |len| reply(&out[..len])));
        drop(unit.after_reply());
    }
}

/// The request due on `port`'s child coordinator, answered by `child` with
/// its `ports`: one a step, as [`poll_unit`]'s.
fn poll_child(port: &mut Port, child: &mut Coordinator, ports: &[Port], now_ms: u64) {
    let Port::Coordinator(poller) = port else { return };
    let (mut req, mut out) = ([0; MAX_ADU], [0; MAX_ADU]);
    if poller.due_ms() <= now_ms
        && let Some((_, n)) = poller.request(now_ms, &mut req)
    {
        let len = answer(&req[..n], |adu| serve(1, adu, &mut child.bank(ports, now_ms), &mut out).reply);
        let _ = poller.reply(now_ms, len.map_or(Err(Failure::Timeout), |len| reply(&out[..len])));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_node::coordinator::tree;

    #[test]
    fn the_root_holds_every_device_and_its_zones_are_regulated() {
        let mut house = House::new(1);
        for now in (0..20_000).step_by(10) {
            house.step(now);
        }
        let held: Vec<_> = tree::held(&house.root_ports, 20_000).map(|h| (h.path, h.stale)).collect();
        let path = |hops: &[u8]| Path::from_hops(hops).unwrap();
        assert_eq!(held, [(path(&[1]), false), (path(&[2]), false), (path(&[2, 1]), false), (path(&[2, 2]), false)]);
        for k in 0..3 {
            let [flags, ..] = house.root.zone_entry(&house.root_ports, k).unwrap();
            assert_ne!(flags & heatbus_registers::bits::zone_flags::REGULATED, 0, "zone {k}");
        }
        // Every zone's setpoint reached its unit, below the child too, and
        // a zone left open warmed its room.
        for (k, (.., setpoint, start)) in ZONES.iter().take(3).enumerate() {
            let [flags, target, ..] = house.root.zone_entry(&house.root_ports, k).unwrap();
            assert_eq!(target.cast_signed(), *setpoint, "zone {k}");
            assert_eq!(flags & OPEN != 0, house.rooms[k] > *start, "zone {k}: {:?}", house.rooms);
        }
    }
}
