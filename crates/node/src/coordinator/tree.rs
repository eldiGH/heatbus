//! The devices a coordinator holds copies of (§4.5, §4.6): the room units
//! and coordinators on its ports, and the devices below each child, by
//! path. The bank serves them through its window and inventory; the root's
//! MQTT side publishes them (§13).

use heatbus_protocol::path::Path;
use heatbus_registers::bits::inventory_status;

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
