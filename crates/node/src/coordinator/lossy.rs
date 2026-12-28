//! A whole house on lines that lose frames at random: a root, a coordinator
//! below it with room units and further coordinators, up to a zone for each
//! of 48 units. Each line takes its time at 9600 baud, each coordinator is
//! advanced as the firmware does, and a seed decides which frames are lost,
//! so that a run that fails can be run again.

use super::tests::{adu, bus};
use super::*;
use crate::config::Config;
use crate::poll::child::ChildPoller;
use crate::poll::tests::bench;
use crate::poll::{Failure, REPLY_TIMEOUT_MS};
use crate::room_unit::{Readings, RoomUnit};
use crate::update::rollout::View;
use heatbus_protocol::rtu::MAX_ADU;
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::RolloutState;
use std::format;
use std::string::String;
use std::vec;
use std::vec::Vec;

const DOWN: &[PortMode] = &[PortMode::RoomUnit, PortMode::UplinkMaster];
/// Fourteen ports down and the uplink: as many as a coordinator can have.
const BOARD: Board = Board {
    fw_version: 0x0102,
    commands: &[Command::Reboot],
    ports: &[
        DOWN,
        DOWN,
        DOWN,
        DOWN,
        DOWN,
        DOWN,
        DOWN,
        DOWN,
        DOWN,
        DOWN,
        DOWN,
        DOWN,
        DOWN,
        DOWN,
        &[PortMode::UplinkSlave],
    ],
    channels: 8,
};

/// xorshift64*: the same numbers for the same seed on every machine.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 16
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn per_mille(&mut self, p: u64) -> bool {
        self.below(1_000) < p
    }
}

/// How long after the last change a coordinator saves, ms, as its firmware
/// does.
const SAVE_AFTER_MS: u64 = 2_000;
/// The root's clock as the house starts, ms since 2000.
const UTC_MS: u64 = 850_000_000_000;

/// What is at the other end of a port.
#[derive(Clone, Copy)]
enum End {
    Unit(usize),
    Board(usize),
}

/// A reply on its way: when it is there, and what; none where it is lost.
type OnWire = Option<(u64, Option<Vec<u8>>)>;

struct Node {
    k: Coordinator,
    /// When it last started.
    booted: u64,
    ports: Vec<Port>,
    ends: Vec<End>,
    wires: Vec<OnWire>,
    /// What is in its flash, and when what changed since is saved.
    stored: Config,
    save_at: Option<u64>,
    /// Until when it starts, and neither asks nor answers.
    down_until: u64,
}

struct House {
    nodes: Vec<Node>,
    units: Vec<RoomUnit>,
    /// Each unit's path from the root, and its reading, 0.01 °C.
    paths: Vec<Path>,
    temps: Vec<i16>,
    dice: Dice,
    /// Frames lost, per mille: half of them requests, which the device
    /// never saw, half replies to what it did.
    lose: u64,
    /// Units whose reading moves each second, per mille.
    drift: u64,
    now: u64,
    /// The root's line: the time it carried something, when it last did,
    /// and the longest it then went without 60 ms of quiet, ms.
    busy: u64,
    quiet_from: u64,
    last_quiet: u64,
    never_quiet: u64,
    /// Replies come in no time, and a port goes on until nothing is due.
    instant: bool,
}

impl House {
    /// The root, K2 below it with `on_k2` room units, then `boards`
    /// coordinators below K2 with `each` units. Zone `k` has unit `k`, as
    /// the root alone knows.
    fn new(seed: u64, (on_k2, boards, each): (usize, usize, usize)) -> House {
        let mut paths = Vec::new();
        let mut layout = vec![vec![End::Board(1)], Vec::new()];
        for port in 0..on_k2 {
            layout[1].push(End::Unit(paths.len()));
            paths.push(vec![1, port + 1]);
        }
        for board in 0..boards {
            layout[1].push(End::Board(2 + board));
            let mut ends = Vec::new();
            for port in 0..each {
                ends.push(End::Unit(paths.len()));
                paths.push(vec![1, on_k2 + board + 1, port + 1]);
            }
            layout.push(ends);
        }
        let paths: Vec<Path> = paths
            .iter()
            .map(|hops| Path::from_hops(&hops.iter().map(|&h| u8::try_from(h).unwrap()).collect::<Vec<_>>()).unwrap())
            .collect();
        let mut config = Config::DEFAULT;
        for (k, path) in paths.iter().enumerate() {
            config.zones[k].set_unit(*path);
        }
        let nodes = layout.into_iter().enumerate().map(|(i, ends)| {
            let ports = ends.iter().map(|end| match end {
                End::Unit(_) => Port::of::<1>(PortMode::RoomUnit),
                End::Board(_) => Port::Coordinator(ChildPoller::new(1)),
            });
            let mut ports: Vec<Port> = ports.collect();
            for port in &mut ports {
                port.look(true);
            }
            let mut k = Coordinator::new(&BOARD, if i == 0 { config } else { Config::DEFAULT });
            if i == 0 {
                k.clock_mut().set_ms(0, UTC_MS);
            }
            let (stored, wires) = (*k.config(), ends.iter().map(|_| None).collect());
            Node { k, booted: 0, wires, ports, ends, stored, save_at: None, down_until: 0 }
        });
        House {
            nodes: nodes.collect(),
            units: paths.iter().map(|_| bench().device).collect(),
            temps: vec![2_100; paths.len()],
            paths,
            dice: Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            lose: 0,
            drift: 0,
            now: 0,
            busy: 0,
            quiet_from: 0,
            last_quiet: 0,
            never_quiet: 0,
            instant: false,
        }
    }

    /// One millisecond.
    fn step(&mut self) {
        let now = self.now;
        let second = now.is_multiple_of(1_000);
        if second {
            for (unit, temp) in self.units.iter_mut().zip(&mut self.temps) {
                unit.advance(u32::try_from(now / 1_000).unwrap());
                if self.dice.per_mille(self.drift) {
                    *temp += if *temp > 2_100 { -7 } else { 7 };
                }
                let readings = Readings { temp_air: Some(*temp), humidity: Some(4_550), ..Readings::default() };
                unit.update_readings(readings);
            }
        }
        // The deepest first, so that nothing goes up two levels in a step.
        for i in (0..self.nodes.len()).rev() {
            self.step_node(i, second);
        }
        self.now += 1;
    }

    /// Coordinator `i`'s millisecond: the replies that are there, what they
    /// brought, and the requests due.
    fn step_node(&mut self, i: usize, second: bool) {
        let node = &mut self.nodes[i];
        if self.now < node.down_until {
            return;
        }
        let now = self.now - node.booted;
        // As the firmware saves: a while after the last change.
        if !node.k.take_changes().is_empty() {
            node.save_at = Some(self.now + SAVE_AFTER_MS);
        }
        if node.save_at.take_if(|at| *at <= self.now).is_some() {
            node.stored = *node.k.config();
        }
        for port in 0..node.ports.len() {
            if let Some((_, reply)) = node.wires[port].take_if(|(at, _)| *at <= self.now) {
                node.answered(port, now, reply.as_deref());
            }
        }
        let news = node.ports.iter_mut().fold(false, |news, port| port.take_news() | news);
        if news || node.k.has_news() || second {
            node.k.advance(now, &mut node.ports);
        }
        for port in 0..self.nodes[i].ports.len() {
            // Only a port whose replies take no time comes round again.
            let mut requests = 0;
            while self.nodes[i].wires[port].is_none() && self.nodes[i].ports[port].due_ms() <= now {
                requests += 1;
                assert!(requests < 1_000, "a port due for ever at {now}");
                if !self.transact(i, port, now) {
                    break;
                }
            }
        }
    }

    /// Send what is due on coordinator `i`'s `port`, if there is anything.
    fn transact(&mut self, i: usize, port: usize, now: u64) -> bool {
        let (above, below) = self.nodes.split_at_mut(i + 1);
        let node = &mut above[i];
        let mut req = [0u8; MAX_ADU];
        let sent = match &mut node.ports[port] {
            Port::RoomUnit(unit) => unit.request(now, &mut req).map(|(_, n)| n),
            Port::Coordinator(child) => child.request(now, &mut req).map(|(_, n)| n),
            Port::Listening(_) | Port::Off => unreachable!(),
        };
        let Some(n) = sent else {
            assert!(node.ports[port].due_ms() > now, "due at {now}, and nothing to send");
            return false;
        };
        let lost = self.dice.per_mille(self.lose);
        let down = |end: &End| matches!(end, End::Board(b) if self.now < below[b - i - 1].down_until);
        let lost = lost || down(&node.ends[port]);
        let seen = !lost || (!down(&node.ends[port]) && self.dice.below(2) == 0);
        let reply = seen.then(|| match node.ends[port] {
            End::Unit(u) => bus(&mut self.units[u], &req[..n]),
            End::Board(b) => {
                let child = &mut below[b - i - 1];
                bus(&mut child.k.bank(&child.ports, self.now - child.booted), &req[..n])
            }
        });
        let reply = reply.filter(|_| !lost);
        if self.instant {
            node.answered(port, now, reply.as_deref());
            return true;
        }
        let bytes = n + reply.as_ref().map_or(0, Vec::len);
        let took = bytes as u64 * 1_042 / 1_000 + if lost { REPLY_TIMEOUT_MS } else { 12 };
        node.wires[port] = Some((self.now + took, reply));
        if i == 0 {
            if self.now >= self.quiet_from + 60 {
                self.last_quiet = self.now;
            }
            self.never_quiet = self.never_quiet.max(self.now - self.last_quiet);
            self.quiet_from = self.now + took;
            self.busy += took;
        }
        true
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms {
            self.step();
        }
    }

    /// Run until the root holds a copy of every unit, and 20 s on: what a unit
    /// was turned to before it was first read is not taken.
    fn settle(&mut self) {
        while self.oldest().is_none() {
            assert!(self.now < 300_000, "every unit shows at the root");
            self.run(100);
        }
        self.run(20_000);
    }

    /// Coordinator `i` loses its power and starts with what it stored, for
    /// `down_ms` not there.
    fn restart(&mut self, i: usize, down_ms: u64) {
        let node = &mut self.nodes[i];
        node.k = Coordinator::new(&BOARD, node.stored);
        (node.save_at, node.down_until) = (None, self.now + down_ms);
        for (port, wire) in node.ports.iter_mut().zip(&mut node.wires) {
            *port = match port {
                Port::Coordinator(_) => Port::Coordinator(ChildPoller::new(1)),
                _ => Port::of::<1>(PortMode::RoomUnit),
            };
            port.look(true);
            *wire = None;
        }
        // The rhythm of the seconds is each board's own; here all share it.
        node.booted = node.down_until.next_multiple_of(1_000) - 1_000;
        if i == 0 {
            let utc = UTC_MS + node.down_until;
            node.k.clock_mut().set_ms(node.down_until - node.booted, utc);
        }
    }

    /// Zone `k`'s normal temperature, as the root and its unit hold it.
    fn normal(&self, k: usize) -> [i16; 2] {
        [self.nodes[0].k.config().zones[k].normal.0, self.units[k].setpoint().baseline().0]
    }

    /// How old the root's copy of each unit is, the oldest, ms; none while
    /// one is not held.
    fn oldest(&self) -> Option<u64> {
        let now = self.now - self.nodes[0].booted;
        let ages = self.paths.iter().map(|&path| tree::at(&self.nodes[0].ports, path)?.age_ms(now));
        ages.collect::<Option<Vec<_>>>()?.into_iter().max()
    }

    /// The own block of the coordinator below the root, as the root holds it.
    fn own(&self) -> &[u16] {
        let Port::Coordinator(child) = &self.nodes[0].ports[0] else { unreachable!() };
        child.own().unwrap()
    }

    /// How long until that block is as `wanted`, ms, 20 s at the most.
    fn until_own(&mut self, wanted: impl Fn(&[u16]) -> bool) -> u64 {
        let from = self.now;
        while !wanted(self.own()) && self.now < from + 20_000 {
            self.step();
        }
        self.now - from
    }
}

impl House {
    /// Whether a change of zone `k` from above is still on its way down, or
    /// may have to go again: a turn meanwhile is undone where a coordinator
    /// restarts just then, as nobody can tell which came last
    /// (`docs/notes/regulation.md`).
    fn on_its_way(&self, k: usize) -> bool {
        self.nodes.iter().any(|node| node.k.config().zones[k].owed.any() || node.k.given[k].any())
    }

    /// Something done to zone `k`, where the root takes it.
    fn change(&mut self, k: usize) -> Option<Change> {
        let value = DeciCelsius(150 + 5 * i16::try_from(self.dice.below(20)).unwrap());
        let on_its_way = self.on_its_way(k);
        let Node { k: root, ports, .. } = &mut self.nodes[0];
        if self.units[k].setpoint().remaining_s() > 0 {
            return root.command(ports, k, ZoneCommand::EndHold).then_some(Change::EndHold);
        }
        match self.dice.below(3) {
            0 if on_its_way => None,
            0 => {
                self.units[k].keep_local(value);
                Some(Change::Wall(value.0))
            }
            1 if root.config().zones[k].normal == value => None,
            1 => root.set_normal(k, value, By::Bus).then_some(Change::Root(value.0)),
            _ => {
                let hold = ZoneCommand::Hold { value, seconds: 7_200 };
                root.command(ports, k, hold).then_some(Change::Hold(value.0))
            }
        }
    }
}

impl Node {
    /// The reply on `port`, or none.
    fn answered(&mut self, port: usize, now: u64, reply: Option<&[u8]>) {
        let reply = reply.map(adu).ok_or(Failure::Timeout);
        match &mut self.ports[port] {
            Port::RoomUnit(unit) => drop(unit.reply(now, reply)),
            Port::Coordinator(child) => drop(child.reply(now, reply)),
            Port::Listening(_) | Port::Off => unreachable!(),
        }
    }
}

/// What was done to a zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    /// The ring turned, for good.
    Wall(i16),
    /// The normal temperature set at the root.
    Root(i16),
    /// A hold begun at the root, and ended.
    Hold(i16),
    EndHold,
}

impl Change {
    /// Whether zone `k` of `h` is as it left it, at the root and on the unit.
    fn stands(self, h: &House, k: usize) -> bool {
        let unit = h.units[k].setpoint();
        match self {
            Change::Wall(value) | Change::Root(value) => h.normal(k) == [value; 2],
            Change::Hold(value) => unit.remaining_s() > 0 && unit.effective().0 == value,
            Change::EndHold => unit.remaining_s() == 0,
        }
    }
}

/// Changes at random for `minutes`, each zone then left alone for `alone`
/// ms: those that did not stand at the end of that. With `restarts` a
/// coordinator restarts every 20 s, at any moment of a change's way, but
/// for what the root was asked and had not stored: nobody else knows of it.
fn changes(h: &mut House, minutes: u64, alone: u64, restarts: bool) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut made: Vec<Option<(u64, Change)>> = vec![None; h.units.len()];
    let from = h.now;
    let mut restart_at = from + 30_000;
    while h.now < from + minutes * 60_000 {
        for (k, slot) in made.iter_mut().enumerate() {
            if let Some((at, change)) = slot.take_if(|(at, _)| h.now - *at > alone)
                && !change.stands(h, k)
            {
                let unit = h.units[k].setpoint();
                let shown = (h.normal(k), unit.effective().0, unit.remaining_s());
                wrong.push(format!("{} at {at} ms: {change:?}, now {shown:?}", h.paths[k]));
            }
        }
        let k = usize::try_from(h.dice.below(h.units.len() as u64)).unwrap();
        if made[k].is_none() {
            made[k] = h.change(k).map(|change| (h.now, change));
        }
        let wait = 200 + h.dice.below(2_000);
        h.run(wait);
        if restarts && h.now >= restart_at {
            let i = usize::try_from(h.dice.below(h.nodes.len() as u64)).unwrap();
            let down_ms = 200 + h.dice.below(4_000);
            h.restart(i, down_ms);
            if i == 0 {
                // What was asked of the root itself and not stored yet.
                let unstored = |&mut (at, change): &mut (u64, Change)| {
                    !matches!(change, Change::Wall(_)) && h.now - at < SAVE_AFTER_MS + 2_000
                };
                for slot in &mut made {
                    let _ = slot.take_if(unstored);
                }
                h.run(down_ms);
            }
            restart_at = h.now + 20_000;
        }
    }
    wrong
}

#[test]
fn every_change_arrives_and_stands_on_lines_that_lose_frames() {
    for (seed, shape, lose, minutes) in [(1, (4, 0, 0), 250, 5), (2, (4, 1, 4), 250, 5), (3, (8, 2, 6), 100, 5)] {
        let mut h = House::new(seed, shape);
        h.settle();
        (h.lose, h.drift) = (lose, 20);
        let wrong = changes(&mut h, minutes, 60_000, false);
        assert!(wrong.is_empty(), "{shape:?}, {lose} of 1,000 frames lost: {wrong:#?}");
    }
}

#[test]
fn every_change_stands_though_the_coordinators_restart_on_such_lines() {
    // Rare moments, so many houses, each on its own; more of them where
    // `HEATBUS_HOUSES` says so.
    let houses = std::env::var("HEATBUS_HOUSES").ok().and_then(|n| n.parse().ok()).unwrap_or(24);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8)) as u64;
    let house = |seed: u64| {
        let (shape, lose) = ((3, 1, 3), [0, 50, 150][usize::try_from(seed % 3).unwrap()]);
        let mut h = House::new(seed, shape);
        h.settle();
        (h.lose, h.drift) = (lose, 20);
        let wrong = changes(&mut h, 8, 90_000, true);
        assert!(wrong.is_empty(), "house {seed}, {lose} of 1,000 frames lost: {wrong:#?}");
    };
    std::thread::scope(|scope| {
        for first in 1..=threads {
            let step = usize::try_from(threads).unwrap();
            scope.spawn(move || (first..=houses).step_by(step).for_each(house));
        }
    });
}

/// With a job waiting, a poller that saw a zone change below read the hot
/// block again and again until its coordinator came, which hung node-sim's
/// house (20.12.2026).
#[test]
fn a_port_answered_in_no_time_comes_to_an_end() {
    for lose in [0, 100] {
        let mut h = House::new(1, (4, 1, 4));
        h.instant = true;
        h.settle();
        h.lose = lose;
        let wrong = changes(&mut h, 5, 60_000, false);
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}

/// A cycle with the zone state or a zone's page in it was too long for the
/// sweep, which with a temperature moving somewhere each second read no
/// device at all.
#[test]
fn every_device_is_read_in_its_turn_whatever_moves() {
    for (shape, drift, limit_ms) in [((12, 0, 0), 1_000, 20_000), ((9, 3, 13), 0, 40_000), ((9, 3, 13), 1_000, 90_000)]
    {
        let mut h = House::new(1, shape);
        h.settle();
        h.drift = drift;
        // What the start left to compare first.
        h.run(60_000);
        let (from, busy) = (h.now, h.busy);
        (h.last_quiet, h.never_quiet) = (from, 0);
        let mut oldest = 0;
        for _ in 0..100 {
            h.run(1_000);
            oldest = oldest.max(h.oldest().unwrap());
        }
        let busy = (h.busy - busy) * 100 / (h.now - from);
        assert!(oldest < limit_ms, "{shape:?}, {drift}: a copy {oldest} ms old");
        assert!(busy < 85, "{shape:?}, {drift}: the line {busy} % busy");
        assert!(h.never_quiet < 3_000, "a flash save waits {} ms for a quiet line", h.never_quiet);
    }
}

/// The polls and the clock's write both keep the rhythm of the second: at
/// some of its moments the write was late every second, for good, with
/// nothing lost.
#[test]
fn the_clock_goes_down_whatever_part_of_the_second_it_ticks_in() {
    for drift in [0, 20, 1_000] {
        let mut h = House::new(1, (12, 0, 0));
        h.settle();
        h.drift = drift;
        h.run(30_000);
        for i in 1..=50 {
            // Another day and 20 ms on in the second.
            let (from, utc) = (h.now, UTC_MS + h.now + i * 86_400_020);
            h.nodes[0].k.clock_mut().set_ms(from, utc);
            let told = |h: &mut House| {
                let now = h.now;
                h.nodes[1].k.clock_mut().utc_ms(now).is_some_and(|ms| ms.abs_diff(utc + now - from) < 20)
            };
            while !told(&mut h) {
                assert!(h.now < from + 3_000, "the clock {} ms on, with drift {drift}, not told", i * 20);
                h.run(50);
            }
            h.run(1_000);
        }
    }
}

/// Review, 28.12.2026: with the zone state read in every cycle, what the
/// child's own block had to show waited for the next sweep.
#[test]
fn what_changes_on_the_child_itself_shows_soon_whatever_moves() {
    for shape in [(3, 0, 0), (8, 0, 0)] {
        let mut h = House::new(1, shape);
        h.settle();
        h.drift = 1_000;
        h.run(30_000);
        for i in 1..=20 {
            // Its configuration, then how far an image it sends has come,
            // which it shows as it does what its channels do.
            let length = 100 + i;
            let setting = BoardSetting::of(Path::HERE, co::MIN_OPEN_LENGTH.addr, length).unwrap();
            let Node { k: k2, ports, .. } = &mut h.nodes[1];
            k2.board_command(ports, setting, 0).unwrap();
            let took = h.until_own(|own| own[usize::from(co::OWN_MIN_OPEN_LENGTH.addr)] == length);
            assert!(took < 2_500, "{shape:?}: its configuration after {took} ms");
            // The sweep that comes with it ends.
            h.run(5_370);
            let progress = |own: &[u16]| own[usize::from(co::ROLLOUTS_PROGRESS_1_4.addr)..][..2].to_vec();
            let before = progress(h.own());
            let sending = View { state: RolloutState::Sending, progress_pct: Some(2 * i), ..View::NONE };
            h.nodes[1].k.set_rollout(1, sending);
            let took = h.until_own(|own| progress(own) != before);
            assert!(took < 2_500, "{shape:?}: its image's progress after {took} ms");
            h.run(1_370);
        }
    }
}
