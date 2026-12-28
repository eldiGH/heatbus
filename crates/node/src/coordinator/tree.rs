//! The devices a coordinator holds copies of (§4.5, §4.6): the room units
//! and coordinators on its ports, and the devices below each child, by
//! path. The bank serves them through its window and inventory; the root's
//! MQTT side publishes them (§13).

use heatbus_protocol::path::{MAX_PORT, Path};
use heatbus_registers::bits::{error_flags, inventory_status};
use heatbus_registers::coordinator as co;

use crate::board::Shown;
use crate::poll::Port;
use crate::poll::RoomUnitPoller;
use crate::poll::child::{ChildPoller, Device};

/// A device a coordinator holds.
#[derive(Clone, Copy)]
pub enum Node<'a> {
    /// The coordinator itself.
    Itself,
    /// The room unit on a port, at this index of the ports.
    Port(usize, &'a RoomUnitPoller),
    /// The coordinator on a port, at this index of the ports.
    Child(usize, &'a ChildPoller),
    /// A device below the coordinator on a port, at this index.
    Below(usize, &'a Device),
}

impl Node<'_> {
    /// The index of the port it is on, or below.
    pub const fn port(self) -> Option<usize> {
        match self {
            Node::Itself => None,
            Node::Port(i, _) | Node::Child(i, _) | Node::Below(i, _) => Some(i),
        }
    }

    /// Its register `addr`, as the copy holds it; `None` for the
    /// coordinator itself, and where the copy holds none.
    pub fn word(self, addr: u16) -> Option<u16> {
        match self {
            Node::Itself => None,
            Node::Port(_, poller) => poller.word(addr),
            Node::Child(_, poller) => poller.own().and_then(|own| own.get(usize::from(addr))).copied(),
            Node::Below(_, device) => device.word(addr),
        }
    }

    /// What a coordinator shows of its board's own settings, as the copy
    /// holds it, 0 for what the copy does not.
    pub fn shown(self) -> Shown {
        Shown::from_words(core::array::from_fn(|i| {
            self.word(Shown::FIRST + u16::try_from(i).expect("a handful of registers")).unwrap_or(0)
        }))
    }

    /// Whether it runs in safe mode ([`crate::safe_mode`]), as its
    /// `error_flags` in the copy say: what it shows are only defaults, and
    /// it takes no setting.
    pub fn is_safe(self) -> bool {
        self.word(co::ERROR_FLAGS.addr).is_some_and(|flags| flags & error_flags::SAFE_MODE != 0)
    }

    /// When it started, in seconds on this coordinator's clock, which began
    /// at its own start: negative for a device that has run for longer.
    pub fn started_s(self) -> Option<i32> {
        match self {
            Node::Itself => Some(0),
            Node::Port(_, poller) => poller.started_s(),
            Node::Child(_, poller) => poller.started_s(),
            Node::Below(_, device) => device.started_s(),
        }
    }

    /// How long ago, at `now_ms`, it last answered a read.
    pub fn age_ms(self, now_ms: u64) -> Option<u64> {
        match self {
            Node::Itself => Some(0),
            Node::Port(_, poller) => poller.age_ms(now_ms),
            Node::Child(_, poller) => poller.age_ms(now_ms),
            Node::Below(_, device) => device.age_ms(now_ms),
        }
    }
}

/// How many polls of the device at `path` failed on the coordinator whose
/// port it is on, at most 255 (`failed_polls_1_2`): this coordinator's own
/// count, or what the copy of that coordinator's own block says. `None` for
/// this coordinator itself, and where no copy tells.
pub fn failed_polls(ports: &[Port], path: Path) -> Option<u8> {
    let last = path.hops().last()?;
    if path.rest().is_here() {
        return port(ports, last)?.failed_polls();
    }
    // The coordinator it hangs on: the path without its last hop.
    let above = Path::from_raw(path.raw() & !(0xF << (4 * (path.len() - 1)))).ok()?;
    let pair = at(ports, above)?.word(co::FAILED_POLLS_1_2.addr + u16::from(last - 1) / 2)?;
    Some(pair.to_le_bytes()[usize::from(last - 1) % 2])
}

/// The port numbered `number`, from 1.
fn port(ports: &[Port], number: u8) -> Option<&Port> {
    ports.get(usize::from(number).checked_sub(1)?)
}

/// How many times this coordinator saw the device at `path` restart, or run
/// another image, since it began to poll it or to hold its copy; wraps. As
/// its own polls show it, or its copies and the coordinator above the device
/// (`port_restarts`). `None` for this coordinator itself, and for a device
/// it does not hold.
pub fn restarts(ports: &[Port], path: Path) -> Option<u16> {
    match at(ports, path)? {
        Node::Itself => None,
        Node::Port(_, poller) => Some(poller.restarts()),
        Node::Child(_, poller) => Some(poller.restarts()),
        Node::Below(_, device) => Some(device.restarts()),
    }
}

/// A coordinator's `port_restarts` for its `ports`: bit p − 1 turns over at
/// each restart seen of the device on port p.
fn port_restarts(ports: &[Port]) -> u16 {
    let odd = |port: &Port| port.restarts().is_some_and(|n| n % 2 == 1);
    ports.iter().take(MAX_PORT.into()).enumerate().fold(0, |bits, (i, port)| bits | u16::from(odd(port)) << i)
}

/// The restarts seen on all `ports` together, wrapping: moves with
/// `port_restarts`.
pub(super) fn restarts_seen(ports: &[Port]) -> u16 {
    ports.iter().filter_map(Port::restarts).fold(0, u16::wrapping_add)
}

/// Register `addr` of a coordinator's `port_restarts` or `failed_polls_1_2`
/// to `failed_polls_15`, for its `ports`; `None` for any other address.
pub fn ports_word(ports: &[Port], addr: u16) -> Option<u16> {
    if addr == co::PORT_RESTARTS.addr {
        return Some(port_restarts(ports));
    }
    let n = usize::from(addr.checked_sub(co::FAILED_POLLS_1_2.addr)?);
    (addr <= co::FAILED_POLLS_15.addr).then(|| {
        let of = |i: usize| ports.get(i).and_then(Port::failed_polls).unwrap_or(0);
        u16::from_le_bytes([of(2 * n), of(2 * n + 1)])
    })
}

const _: () = assert!(
    co::FAILED_POLLS_15.addr == co::FAILED_POLLS_1_2.addr + 7,
    "a register two ports, port 15 the last one's low byte"
);

/// The device at `path` among `ports`, if the coordinator holds it.
pub fn at(ports: &[Port], path: Path) -> Option<Node<'_>> {
    let Some(port) = path.first() else { return Some(Node::Itself) };
    let i = usize::from(port).checked_sub(1)?;
    let rest = path.rest();
    match (ports.get(i)?, rest.is_here()) {
        (Port::RoomUnit(poller), true) => poller.mirror().is_some().then_some(Node::Port(i, poller)),
        (Port::Coordinator(poller), true) => poller.own().is_some().then_some(Node::Child(i, poller)),
        (Port::Coordinator(poller), false) => poller.device(rest).map(|d| Node::Below(i, d)),
        (Port::RoomUnit(_), false) | (Port::Listening(_) | Port::Off, _) => None,
    }
}

/// One device the coordinator holds, as its inventory lists it (§4.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    /// Its path from this coordinator.
    pub path: Path,
    /// Whether it is a coordinator.
    pub coordinator: bool,
    /// Whether it is stale: it, or the child it is below.
    pub stale: bool,
    /// How long ago it last answered a read.
    pub age_ms: Option<u64>,
}

impl Held {
    /// Its inventory status (`InventoryStatus` bits).
    pub const fn status(&self) -> u16 {
        (if self.stale { inventory_status::STALE } else { 0 })
            | if self.coordinator { inventory_status::COORDINATOR } else { 0 }
    }
}

/// The devices among `ports`, at `now_ms`, in path order: each port's, then
/// those below it, their paths starting with the port's hop. A child's
/// devices are stale here while the child is.
pub fn held(ports: &[Port], now_ms: u64) -> impl Iterator<Item = Held> + '_ {
    (1..).zip(ports).flat_map(move |(p, port)| {
        let here = Path::from_hops(&[p]).expect("a port's number is one hop");
        let (head, child) = match port {
            Port::RoomUnit(poller) => (
                poller.mirror().map(|_| Held {
                    path: here,
                    coordinator: false,
                    stale: poller.is_stale(),
                    age_ms: poller.age_ms(now_ms),
                }),
                None,
            ),
            Port::Coordinator(poller) => (
                poller.own().map(|_| Held {
                    path: here,
                    coordinator: true,
                    stale: poller.is_stale(),
                    age_ms: poller.age_ms(now_ms),
                }),
                Some(poller),
            ),
            Port::Listening(_) | Port::Off => (None, None),
        };
        let below = child.into_iter().flat_map(move |c| {
            c.devices().filter_map(move |d| {
                Some(Held {
                    path: d.path().prepend(p).ok()?,
                    coordinator: d.is_coordinator(),
                    stale: d.is_stale() || c.is_stale(),
                    age_ms: d.age_ms(now_ms),
                })
            })
        });
        head.into_iter().chain(below)
    })
}
