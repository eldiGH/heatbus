//! What a coordinator passes down its master ports (§12.7): the image for
//! each port's device ([`Downstream::for_port`]), whether to send it now and
//! whether the device may boot it ([`Downstream::watch`]), and the transfer
//! under way on a port ([`Transfer`]). The rules of the rollout are
//! [`super::rollout`]'s; this is how a coordinator's ports take part in it.
//!
//! A coordinator carries the room unit's image of its release for each
//! board it has one for, offered to a unit of that board only (`board`), and
//! its own, for a child coordinator. Where it holds a newer image from its parent, ready and not
//! booted, a child is sent that one first, so a release reaches every level
//! while the root tries it.
//!
//! The platform's contract, for each master port, on every pass of its task
//! and under the lock its ports and coordinator share:
//! - [`Downstream::hold`] with what the update's receiver holds ready
//!   ([`super::Receiver::ready`]), and a way to read that image from flash;
//! - [`Downstream::watch`], which also writes the port's rollout page on the
//!   coordinator and its condition;
//! - where nothing is under way and the watch offers an image, start a
//!   [`Transfer`] and call [`Downstream::started`];
//! - before each of the transfer's transactions, [`Transfer::hold`] with the
//!   watch's go, then [`Downstream::still`]: where it says no, drop the
//!   transfer; once the transfer has an outcome, [`Downstream::ended`].
//!
//! A transfer runs between the poller's transactions, which go on all the
//! while, at the transfer's line speed.

use core::fmt;

use heatbus_protocol::path::Path;
use heatbus_registers::enums::Board;
use heatbus_registers::room_unit as ru;

use super::Announced;
use super::image::Image;
use super::rollout::{self, Heard, Rollout, Sending, View};
use super::sender::{Outcome, Sender, Step};
use crate::coordinator::Coordinator;
use crate::errors::Condition;
use crate::poll;

/// What a release is passed down to: the device a port polls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Target {
    /// A room unit of this board, which gets the room unit's image of the
    /// release built for it.
    RoomUnit(Board),
    /// A child coordinator, which gets the coordinator's image.
    Coordinator,
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Target::RoomUnit(board) => write!(f, "room unit ({})", board.name()),
            Target::Coordinator => f.write_str("coordinator"),
        }
    }
}

/// The image for a port's device ([`Downstream::for_port`]).
#[derive(Clone, Copy, Debug)]
pub struct ForPort<'a> {
    /// What the device is, and the image for it: `None` for a room unit
    /// not read yet, whose board is not known; it is waited for, and
    /// offered nothing until it is read.
    pub image: Option<(Target, Image<'a>)>,
    /// The image's `fw_version`.
    pub version: u16,
    /// The `fw_version` the device runs, where it is known.
    pub running: Option<u16>,
}

/// What to send a port's device now ([`Watched::offer`]).
#[derive(Clone, Copy, Debug)]
pub struct Offer<'a> {
    /// Whom.
    pub target: Target,
    /// The image.
    pub image: Image<'a>,
    /// Its `fw_version`.
    pub version: u16,
}

/// What [`Downstream::watch`] found for one port.
#[derive(Clone, Copy, Debug)]
pub struct Watched<'a> {
    /// What to send the port's device now: only where nothing is under way
    /// on the port.
    pub offer: Option<Offer<'a>>,
    /// Whether the port's device, holding the image, may boot it.
    pub may_apply: bool,
    /// The go in effect ([`rollout::go`]): the `fw_version` that may be
    /// booted, 0 for none.
    pub go: u16,
}

/// What [`Downstream::hold`] changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Held<E> {
    /// It now holds the image of this `fw_version`, of this many bytes, to
    /// pass on.
    Image {
        /// The image's `fw_version`.
        version: u16,
        /// Its length in bytes.
        len: usize,
    },
    /// An image is ready, and could not be read.
    Unreadable(E),
    /// It holds none: a new transfer began, or failed.
    Nothing,
}

/// Why a transfer under way is dropped ([`Downstream::still`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Dropped {
    /// The image of this `fw_version` is no longer the one to send: a newer
    /// one arrived, or the one held is gone.
    Superseded(u16),
    /// The port no longer polls a device of this kind.
    Gone(Target),
}

impl fmt::Display for Dropped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Dropped::Superseded(version) => write!(f, "the image of {version:#06x} is no longer the one to send"),
            Dropped::Gone(target) => write!(f, "the port no longer polls the {target}"),
        }
    }
}

/// How many boards a room unit's firmware can be built for: one image each
/// at most.
const BOARDS: usize = Board::DEF.values.len();

// The images are kept by `board`'s value: the boards are numbered from 0,
// with no gap.
const _: () = {
    let mut i = 0;
    while i < BOARDS {
        assert!(Board::DEF.values[i].value as usize == i, "the boards are numbered 0, 1, 2…");
        i += 1;
    }
};

/// The images a coordinator passes down, and their rollout to the devices
/// on its ports.
#[derive(Clone, Copy, Debug)]
pub struct Downstream<'a> {
    /// The coordinator's release: its own `fw_version`.
    version: u16,
    /// The room unit's images of this release, by `board`, where the build
    /// carries one.
    room_units: [Option<Image<'a>>; BOARDS],
    /// Its own, for a child coordinator.
    own: Option<Image<'a>>,
    /// The image it holds from its parent, ready and not booted, and its
    /// `fw_version`: for a child coordinator before its own.
    held: Option<(Image<'a>, u16)>,
    /// The transfer `held` was made from, to see it change.
    held_from: Option<Announced>,
    /// The rollout, which every master port's offer takes part in.
    rollout: Rollout,
}

impl<'a> Downstream<'a> {
    /// A coordinator of release `version` that carries its own image,
    /// `own`, where it has it, and no room unit's yet ([`Downstream::carry`]).
    pub const fn new(version: u16, own: Option<Image<'a>>) -> Downstream<'a> {
        Downstream {
            version,
            room_units: [None; BOARDS],
            own,
            held: None,
            held_from: None,
            rollout: Rollout::new(version),
        }
    }

    /// Carry `image`, the room unit's image of this release built for
    /// `board`, in place of any carried for it before.
    #[must_use]
    pub const fn carry(mut self, board: Board, image: Image<'a>) -> Downstream<'a> {
        self.room_units[board.raw() as usize] = Some(image);
        self
    }

    /// The room unit's image carried for `board`, where there is one.
    fn room_unit(&self, board: Board) -> Option<Image<'a>> {
        self.room_units.get(usize::from(board.raw())).copied().flatten()
    }

    /// Take the image the coordinator holds from its parent, `ready`
    /// ([`super::Receiver::ready`]), reading it with `load`; drop it once it
    /// holds none. What changed, where anything did: `load` runs only then.
    pub fn hold<E>(
        &mut self,
        ready: Option<Announced>,
        load: impl FnOnce(&Announced) -> Result<Image<'a>, E>,
    ) -> Option<Held<E>> {
        if ready == self.held_from {
            return None;
        }
        self.held_from = ready;
        let Some(transfer) = ready else {
            self.held = None;
            return Some(Held::Nothing);
        };
        match load(&transfer) {
            Ok(image) => {
                self.held = Some((image, transfer.version));
                Some(Held::Image { version: transfer.version, len: image.len() })
            }
            Err(e) => {
                self.held = None;
                Some(Held::Unreadable(e))
            }
        }
    }

    /// What the device `polled` is, the image for it and its version, and
    /// the version the device runs, where it is known (§12.7). A room unit
    /// gets the room unit's image built for its `board`: a unit of a board
    /// the build carries no image for is offered nothing, no failure, and a
    /// unit not read yet, whose board is not known, is waited for where the
    /// build carries any. A child coordinator gets the image held for it,
    /// else the coordinator's own; its version is not known while it is
    /// stale.
    pub fn for_port(&self, polled: &poll::Port) -> Option<ForPort<'a>> {
        let fw = usize::from(ru::FW_VERSION.addr);
        match polled {
            poll::Port::RoomUnit(unit) => {
                let Some(mirror) = unit.mirror() else {
                    let any = self.room_units.iter().any(Option::is_some);
                    return any.then_some(ForPort { image: None, version: self.version, running: None });
                };
                let board = Board::from_raw(mirror[usize::from(ru::BOARD.addr)])?;
                let image = self.room_unit(board)?;
                let running = Some(mirror[fw]);
                Some(ForPort { image: Some((Target::RoomUnit(board), image)), version: self.version, running })
            }
            poll::Port::Coordinator(child) => {
                let running = child.own().filter(|_| !child.is_stale()).map(|own| own[fw]);
                let (image, version) = self.held.or_else(|| self.own.map(|image| (image, self.version)))?;
                Some(ForPort { image: Some((Target::Coordinator, image)), version, running })
            }
            poll::Port::Listening(_) | poll::Port::Off => None,
        }
    }

    /// Watch master port `port`, polling `polled`, at `now_ms`, the
    /// coordinator's own release `confirmed` or still on trial, and
    /// `sending` where a transfer is under way on the port: aim the rollout
    /// at the port's image, take the retry, keep the rollout on a child
    /// coordinator and halt with it, and show where it stands on
    /// `coordinator`'s rollout page and in its `update_failed`. The poller
    /// looks for changes between its cycles only while the line is its own.
    /// What to send now, and whether the device may boot the image it holds.
    pub fn watch(
        &mut self,
        coordinator: &mut Coordinator,
        polled: &mut poll::Port,
        port: u8,
        confirmed: bool,
        sending: Option<Sending>,
        now_ms: u64,
    ) -> Watched<'a> {
        polled.look(sending.is_none());
        let target = self.for_port(polled);
        if let Some(t) = target {
            self.rollout.aim(now_ms, port, t.version, t.running);
        }
        self.rollout.heard(now_ms, port, heard(polled));
        // The go: the parent's, else this coordinator's own release once it
        // has confirmed it, so the root's confirmation reaches the whole tree.
        let go = rollout::go(coordinator.rollout_go(), self.version, confirmed);
        let paused = coordinator.rollout_paused();
        if let poll::Port::Coordinator(child) = polled
            && coordinator.take_retry(child.rollout_retry())
        {
            self.rollout.took(child.rollout_retry());
        }
        self.rollout.retry(coordinator.rollout_retry());
        if let poll::Port::Coordinator(child) = polled {
            self.rollout.keep_below(port, child, self.version, paused, coordinator.rollout_retry(), go);
        }
        coordinator.set_condition(Condition::UpdateFailed, self.rollout.halted());
        let running = target.and_then(|t| t.running);
        let view = if target.is_some() || sending.is_some() {
            self.rollout.view(now_ms, port, running, paused, sending)
        } else {
            View::NONE
        };
        coordinator.set_rollout(usize::from(port), view);
        let offer = target
            .filter(|_| sending.is_none() && self.rollout.offer(now_ms, port, running, paused))
            .and_then(|t| t.image.map(|(target, image)| Offer { target, image, version: t.version }));
        Watched { offer, may_apply: self.rollout.may_apply(port, go, paused), go }
    }

    /// Whether `transfer` on the port that polls `polled` is still to be
    /// sent: the port still polls a device of its kind (a room unit of the
    /// same board, or, where the device boots the image already, one whose
    /// board is not read yet), and its image is
    /// still the one to send, unless the device boots it already. A newer
    /// image may have arrived, or the one held be gone (a new transfer from
    /// the parent writes over it).
    pub fn still(&self, polled: &poll::Port, transfer: &Transfer<'_>) -> Result<(), Dropped> {
        let booting = matches!(transfer.sender.step(), Step::Rebooting | Step::Version | Step::Trial);
        let gone = Err(Dropped::Gone(transfer.target));
        let Some(t) = self.for_port(polled) else { return gone };
        match t.image {
            Some((target, _)) if target == transfer.target && (t.version == transfer.version || booting) => Ok(()),
            Some((target, _)) if target == transfer.target => Err(Dropped::Superseded(transfer.version)),
            // A room unit whose board is not known, its mirror lost: one
            // that boots the image is waited for, so its outcome reaches
            // the rollout; one still being sent is not sent an image that
            // may not be its board's.
            None if booting && matches!(transfer.target, Target::RoomUnit(_)) => Ok(()),
            _ => gone,
        }
    }

    /// A transfer to the device on `port` starts.
    pub fn started(&mut self, port: u8) {
        if let Ok(device) = Path::from_hops(&[port]) {
            self.rollout.started(device);
        }
    }

    /// The transfer to the device on `port` ended with `outcome` at
    /// `now_ms` ([`Rollout::ended`]).
    pub fn ended(&mut self, now_ms: u64, port: u8, outcome: Outcome) {
        if let Ok(device) = Path::from_hops(&[port]) {
            self.rollout.ended(now_ms, device, outcome);
        }
    }
}

/// What the device `polled` shows; `None` while it does not answer, or was
/// not read yet.
fn heard(polled: &poll::Port) -> Option<Heard> {
    let fw = usize::from(ru::FW_VERSION.addr);
    if polled.is_unreachable() {
        return None;
    }
    match polled {
        poll::Port::RoomUnit(unit) => {
            unit.mirror().map(|mirror| Heard { running: mirror[fw], safe_mode: unit.in_safe_mode() })
        }
        poll::Port::Coordinator(child) => {
            child.own().map(|own| Heard { running: own[fw], safe_mode: child.in_safe_mode() })
        }
        poll::Port::Listening(_) | poll::Port::Off => None,
    }
}

/// A transfer under way on one port: to whom, the image's version, and the
/// [`Sender`] that sends it.
#[derive(Clone, Debug)]
pub struct Transfer<'a> {
    target: Target,
    version: u16,
    sender: Sender<'a>,
}

impl<'a> Transfer<'a> {
    /// Send `offer` to the device at `unit`, on a line that runs `top` baud
    /// at most.
    pub fn new(offer: Offer<'a>, unit: u8, top: u32) -> Transfer<'a> {
        Transfer {
            target: offer.target,
            version: offer.version,
            sender: Sender::new(unit, offer.image, offer.version, top),
        }
    }

    /// To whom.
    pub const fn target(&self) -> Target {
        self.target
    }

    /// The image's `fw_version`.
    pub const fn version(&self) -> u16 {
        self.version
    }

    /// The sender.
    pub const fn sender(&self) -> &Sender<'a> {
        &self.sender
    }

    /// The sender, for its transactions.
    pub const fn sender_mut(&mut self) -> &mut Sender<'a> {
        &mut self.sender
    }

    /// Where it stands, for the rollout page ([`Downstream::watch`]).
    pub const fn sending(&self) -> Sending {
        Sending { sent: self.sender.offset(), size: self.sender.size(), held: self.sender.held() }
    }

    /// Hold the device's boot back at `now_ms` unless it `may_apply`
    /// ([`Watched::may_apply`]). Whether that let it go just now: the go.
    pub const fn hold(&mut self, now_ms: u64, may_apply: bool) -> bool {
        let was = self.sender.held();
        self.sender.set_hold(now_ms, !may_apply);
        was && !self.sender.held()
    }

    /// How it ended, once it has.
    pub const fn outcome(&self) -> Option<Outcome> {
        self.sender.outcome()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coordinator::tests::{BOARD, adu, bus, mapped};
    use crate::poll::child::tests::{online, run};
    use crate::poll::tests::{Bench, bench};
    use crate::room_unit::{self, Persistent, RoomUnit};
    use crate::update::rollout::UNKNOWN_MS;
    use crate::update::sender::SendError;
    use crate::update::sender::tests::{booting, image};
    use heatbus_protocol::master;
    use heatbus_protocol::rtu::MAX_ADU;
    use heatbus_registers::bits::error_flags;
    use heatbus_registers::coordinator as co;
    use heatbus_registers::enums::{Board, Command, RolloutState, UpdateError};

    /// The release the coordinator runs; the room units of [`unit`] run 0x0001.
    const RELEASE: u16 = BOARD.fw_version;
    /// A newer one, held from the parent.
    const NEWER: u16 = 0x0103;

    /// A room unit of `board`, read whole.
    fn unit_of(board: Board) -> poll::Port {
        let config = room_unit::Config { fw_version: 0x0001, commands: &[Command::Reboot], board };
        let mut b = Bench::new(RoomUnit::new(config, Persistent::DEFAULT), RoomUnit::advance);
        b.run_until(1_500);
        poll::Port::RoomUnit(b.poller)
    }

    fn unit() -> poll::Port {
        let mut b = bench();
        b.run_until(1_500);
        poll::Port::RoomUnit(b.poller)
    }

    /// A child coordinator that runs [`RELEASE`], read whole.
    fn child() -> poll::Port {
        poll::Port::Coordinator(online().0)
    }

    fn announced(version: u16) -> Announced {
        Announced { size: 5_000, version, sha256: [version.to_be_bytes()[1]; 32] }
    }

    /// Write `values` from `addr` into `k`'s bank, as its parent would.
    fn write(k: &mut Coordinator, addr: u16, values: &[u16]) {
        let mut req = [0u8; MAX_ADU];
        let n = master::write_multiple(1, addr, values, &mut req).unwrap();
        let reply = bus(&mut k.bank(&[], 0), &req[..n]);
        master::write_multiple_response(adu(&reply), 1, addr, u16::try_from(values.len()).unwrap()).unwrap();
    }

    /// The target and the image's length `t` names.
    fn named(t: &ForPort<'_>) -> Option<(Target, usize)> {
        t.image.map(|(target, image)| (target, image.len()))
    }

    #[test]
    fn a_unit_gets_the_image_for_its_board_and_one_not_read_yet_is_waited_for() {
        let (pico, amoled, own) = (image(4_000), image(7_000), image(5_000));
        let d = Downstream::new(RELEASE, Some(Image::new(&own).unwrap()))
            .carry(Board::Pico2, Image::new(&pico).unwrap())
            .carry(Board::Amoled175, Image::new(&amoled).unwrap());
        let t = d.for_port(&unit()).unwrap();
        assert_eq!(
            (named(&t), t.version, t.running),
            (Some((Target::RoomUnit(Board::Pico2), 4_000)), RELEASE, Some(0x0001))
        );
        let t = d.for_port(&unit_of(Board::Amoled175)).unwrap();
        assert_eq!(named(&t), Some((Target::RoomUnit(Board::Amoled175), 7_000)), "the AMOLED unit's own");
        let unread = d.for_port(&poll::Port::RoomUnit(poll::RoomUnitPoller::new(1))).unwrap();
        assert_eq!((named(&unread), unread.running), (None, None), "its board not known yet: waited for");
        assert!(d.for_port(&poll::Port::Off).is_none());

        let pico_only = Downstream::new(RELEASE, None).carry(Board::Pico2, Image::new(&pico).unwrap());
        assert!(pico_only.for_port(&unit_of(Board::Amoled175)).is_none(), "a board it carries no image for");
        assert!(pico_only.for_port(&unit()).is_some());
        let carries_none = Downstream::new(RELEASE, Some(Image::new(&own).unwrap()));
        assert!(carries_none.for_port(&unit()).is_none(), "a build without a room unit's image");
        let unread = poll::Port::RoomUnit(poll::RoomUnitPoller::new(1));
        assert!(carries_none.for_port(&unread).is_none(), "nothing to wait for");
        assert_eq!(Target::RoomUnit(Board::Amoled175).to_string(), "room unit (amoled_175)");
    }

    #[test]
    fn a_transfer_to_a_unit_is_dropped_once_the_port_polls_a_unit_of_another_board() {
        let (pico, amoled) = (image(4_000), image(7_000));
        let mut d = Downstream::new(RELEASE, None)
            .carry(Board::Pico2, Image::new(&pico).unwrap())
            .carry(Board::Amoled175, Image::new(&amoled).unwrap());
        let mut k = Coordinator::new(&BOARD, mapped());
        let mut port = unit_of(Board::Amoled175);
        let offer = d.watch(&mut k, &mut port, 1, true, None, 2_000).offer.unwrap();
        assert_eq!((offer.target, offer.image.len()), (Target::RoomUnit(Board::Amoled175), 7_000));
        let t = Transfer::new(offer, 1, crate::baud::FASTEST);
        assert_eq!(d.still(&port, &t), Ok(()));
        assert_eq!(d.still(&unit(), &t), Err(Dropped::Gone(Target::RoomUnit(Board::Amoled175))), "a Pico 2 unit now");
        let unread = poll::Port::RoomUnit(poll::RoomUnitPoller::new(1));
        assert_eq!(d.still(&unread, &t), Err(Dropped::Gone(Target::RoomUnit(Board::Amoled175))), "its board not known");
    }

    #[test]
    fn a_transfer_to_a_unit_that_boots_the_image_goes_on_while_its_board_is_not_known() {
        let amoled = image(7_000);
        let mut d = Downstream::new(RELEASE, None).carry(Board::Amoled175, Image::new(&amoled).unwrap());
        let mut k = Coordinator::new(&BOARD, mapped());
        let offer = d.watch(&mut k, &mut unit_of(Board::Amoled175), 1, true, None, 2_000).offer.unwrap();
        let mut t = Transfer::new(offer, 1, crate::baud::FASTEST);
        booting(t.sender_mut());
        let unread = poll::Port::RoomUnit(poll::RoomUnitPoller::new(1));
        assert_eq!(d.still(&unread, &t), Ok(()), "its mirror lost while it boots: the outcome is still to be heard");
        assert_eq!(d.still(&unit_of(Board::Amoled175), &t), Ok(()));
        let gone = Err(Dropped::Gone(Target::RoomUnit(Board::Amoled175)));
        assert_eq!(d.still(&unit(), &t), gone, "a unit of another board read");
        assert_eq!(d.still(&child(), &t), gone, "a coordinator now");
        assert_eq!(d.still(&poll::Port::Off, &t), gone);
    }

    #[test]
    fn a_child_gets_the_image_held_for_it_before_the_coordinators_own() {
        let (own, newer) = (image(5_000), image(6_000));
        let mut d = Downstream::new(RELEASE, Some(Image::new(&own).unwrap()));
        let child = child();
        let t = d.for_port(&child).unwrap();
        assert_eq!((named(&t), t.version, t.running), (Some((Target::Coordinator, 5_000)), RELEASE, Some(RELEASE)));

        assert_eq!(d.hold(None, |_| Err::<Image<'_>, ()>(())), None, "nothing held, nothing changed");
        let held = d.hold(Some(announced(NEWER)), |_| Ok::<_, ()>(Image::new(&newer).unwrap()));
        assert_eq!(held, Some(Held::Image { version: NEWER, len: 6_000 }));
        let loaded = d.hold(Some(announced(NEWER)), |_| -> Result<Image<'_>, ()> { panic!("read again") });
        assert_eq!(loaded, None, "the same transfer: not read again");
        let t = d.for_port(&child).unwrap();
        assert_eq!((t.version, named(&t)), (NEWER, Some((Target::Coordinator, 6_000))), "the held image first");

        assert_eq!(d.hold(Some(announced(0x0104)), |_| Err("unreadable")), Some(Held::Unreadable("unreadable")));
        assert_eq!(d.for_port(&child).unwrap().version, RELEASE, "its own again");
        d.hold(Some(announced(NEWER)), |_| Ok::<_, ()>(Image::new(&newer).unwrap()));
        assert_eq!(d.hold(None, |_| Err::<Image<'_>, ()>(())), Some(Held::Nothing), "a new transfer began");
        assert_eq!(d.for_port(&child).unwrap().version, RELEASE);
    }

    #[test]
    fn an_image_is_offered_while_nothing_is_under_way_and_the_page_shows_it() {
        let room = image(4_000);
        let mut d = Downstream::new(RELEASE, None).carry(Board::Pico2, Image::new(&room).unwrap());
        let mut k = Coordinator::new(&BOARD, mapped());
        let mut port = unit();
        let w = d.watch(&mut k, &mut port, 1, true, None, 2_000);
        let offer = w.offer.unwrap();
        assert_eq!((offer.target, offer.version), (Target::RoomUnit(Board::Pico2), RELEASE));
        assert_eq!(k.rollout().state, RolloutState::Sending, "would send now");

        let sending = Sending { sent: 1_000, size: 4_000, held: false };
        let w = d.watch(&mut k, &mut port, 1, true, Some(sending), 2_100);
        assert!(w.offer.is_none(), "one transfer a port at a time");
        assert_eq!((k.rollout().state, k.rollout().progress_pct), (RolloutState::Sending, Some(25)));

        let w = d.watch(&mut k, &mut port, 1, true, None, 2_200);
        assert!(w.offer.is_some());
        let w = d.watch(&mut k, &mut poll::Port::Off, 2, true, None, 2_200);
        assert!(w.offer.is_none());
        assert_eq!(k.rollout().state, RolloutState::Sending, "an idle port does not hide another's transfer");
        let w = d.watch(&mut k, &mut port, 1, true, None, 2_200);
        assert!(w.offer.is_some());
        d.watch(&mut k, &mut poll::Port::RoomUnit(poll::RoomUnitPoller::new(1)), 1, true, None, 2_300);
        assert_eq!(k.rollout().state, RolloutState::Settling, "a unit not read yet is waited for");
        let w =
            d.watch(&mut k, &mut poll::Port::RoomUnit(poll::RoomUnitPoller::new(1)), 1, true, None, 2_300 + UNKNOWN_MS);
        assert!(w.offer.is_none());
        assert_eq!(k.rollout().state, RolloutState::Done, "a unit that never answers does not hold the page");
    }

    #[test]
    fn a_held_image_boots_on_the_go_the_roots_once_it_confirmed_its_release() {
        let room = image(4_000);
        let mut d = Downstream::new(RELEASE, None).carry(Board::Pico2, Image::new(&room).unwrap());
        let mut k = Coordinator::new(&BOARD, mapped());
        let mut port = unit();
        let w = d.watch(&mut k, &mut port, 1, false, None, 2_000);
        assert_eq!((w.go, w.may_apply), (0, false), "a root on trial: no go");
        let w = d.watch(&mut k, &mut port, 1, true, None, 2_000);
        assert_eq!((w.go, w.may_apply), (RELEASE, true), "a root that confirmed it");
        write(&mut k, co::ROLLOUT_GO.addr, &[NEWER]);
        let w = d.watch(&mut k, &mut port, 1, false, None, 2_000);
        assert_eq!((w.go, w.may_apply), (NEWER, false), "the parent's go, for another image");
        write(&mut k, co::ROLLOUT_GO.addr, &[RELEASE]);
        write(&mut k, co::ROLLOUT_PAUSE.addr, &[1]);
        let w = d.watch(&mut k, &mut port, 1, false, None, 2_000);
        assert_eq!((w.go, w.may_apply), (RELEASE, false), "paused");
        assert!(w.offer.is_none(), "nor does a transfer start");
        assert_eq!(k.rollout().state, RolloutState::Paused);
    }

    #[test]
    fn a_device_that_failed_the_image_halts_the_rollout_and_raises_update_failed() {
        let room = image(4_000);
        let mut d = Downstream::new(RELEASE, None).carry(Board::Pico2, Image::new(&room).unwrap());
        let mut k = Coordinator::new(&BOARD, mapped());
        let mut port = unit();
        d.watch(&mut k, &mut port, 1, true, None, 2_000);
        d.started(1);
        d.ended(3_000, 1, Outcome::RolledBack(UpdateError::TrialReset));
        let w = d.watch(&mut k, &mut port, 1, true, None, 3_000);
        assert!(w.offer.is_none() && !w.may_apply);
        assert_ne!(k.error_flags() & error_flags::UPDATE_FAILED, 0);
        assert_eq!(k.rollout().state, RolloutState::Halted);

        write(&mut k, co::ROLLOUT_RETRY.addr, &[1]);
        let w = d.watch(&mut k, &mut port, 1, true, None, 3_000 + rollout::SETTLE_MS);
        assert!(w.offer.is_some() && w.may_apply, "a retry");
        assert_eq!(k.error_flags() & error_flags::UPDATE_FAILED, 0);

        d.ended(4_000, 1, Outcome::Failed(SendError::Busy));
        d.watch(&mut k, &mut port, 1, true, None, 4_000);
        assert_eq!(k.error_flags() & error_flags::UPDATE_FAILED, 0, "a busy device is no failure of the image");
    }

    #[test]
    fn a_transfer_is_dropped_once_its_image_is_not_the_one_to_send_or_the_port_polls_another_device() {
        let (room, own, newer) = (image(4_000), image(5_000), image(6_000));
        let mut d =
            Downstream::new(RELEASE, Some(Image::new(&own).unwrap())).carry(Board::Pico2, Image::new(&room).unwrap());
        let mut k = Coordinator::new(&BOARD, mapped());
        let mut port = child();
        let offer = Offer { target: Target::Coordinator, image: Image::new(&own).unwrap(), version: 0x0101 };
        let old = Transfer::new(offer, 1, crate::baud::FASTEST);
        assert_eq!(d.still(&port, &old), Err(Dropped::Superseded(0x0101)), "the coordinator's own changed");

        let offer = d.watch(&mut k, &mut port, 1, true, None, 2_500).offer;
        assert!(offer.is_none(), "the child runs the release");
        let t = d.for_port(&port).unwrap();
        let (target, image) = t.image.unwrap();
        let offer = Offer { target, image, version: t.version };
        let mut t = Transfer::new(offer, 1, crate::baud::FASTEST);
        assert_eq!(d.still(&port, &t), Ok(()));
        assert!(!t.hold(2_500, false), "not held yet: no go to give");
        d.hold(Some(announced(NEWER)), |_| Ok::<_, ()>(Image::new(&newer).unwrap()));
        assert_eq!(d.still(&port, &t), Err(Dropped::Superseded(RELEASE)), "a newer image arrived");
        assert_eq!(d.still(&unit(), &t), Err(Dropped::Gone(Target::Coordinator)), "a unit now");
        assert_eq!(d.still(&poll::Port::Off, &t), Err(Dropped::Gone(Target::Coordinator)));
        assert_eq!(Dropped::Gone(Target::Coordinator).to_string(), "the port no longer polls the coordinator");
    }

    /// A coordinator with what it passes down, on trial of nothing; its
    /// ports from port 1.
    struct Level<'a> {
        coordinator: Coordinator,
        downstream: Downstream<'a>,
        ports: Vec<poll::Port>,
    }

    impl<'a> Level<'a> {
        /// It starts, nothing known of the rollout, as after a restart.
        fn new(room: &'a [u8], ports: Vec<poll::Port>) -> Level<'a> {
            let downstream = Downstream::new(RELEASE, None).carry(Board::Pico2, Image::new(room).unwrap());
            Level { coordinator: Coordinator::new(&BOARD, mapped()), downstream, ports }
        }

        fn halted(&self) -> bool {
            self.coordinator.error_flags() & error_flags::UPDATE_FAILED != 0
        }

        fn ended(&mut self, now_ms: u64, port: u8, outcome: Outcome) {
            self.downstream.started(port);
            self.downstream.ended(now_ms, port, outcome);
        }
    }

    /// Three coordinators, the root first, each the one before's port 1; the
    /// last's port 1 polls a room unit on an older release, its port 2 one
    /// on `RELEASE`.
    struct Tree<'a> {
        room: &'a [u8],
        levels: Vec<Level<'a>>,
        /// Whether the root's requests get through to its child.
        root_link: bool,
        now_ms: u64,
    }

    /// A child coordinator's port, nothing read yet.
    fn child_port() -> poll::Port {
        poll::Port::Coordinator(poll::child::ChildPoller::new(1))
    }

    /// A room unit that runs [`RELEASE`].
    fn unit_on_release() -> poll::Port {
        let config = room_unit::Config { fw_version: RELEASE, commands: &[Command::Reboot], board: Board::Pico2 };
        let mut b = Bench::new(RoomUnit::new(config, Persistent::DEFAULT), RoomUnit::advance);
        b.run_until(1_500);
        poll::Port::RoomUnit(b.poller)
    }

    impl<'a> Tree<'a> {
        fn new(room: &'a [u8]) -> Tree<'a> {
            let last = Level::new(room, vec![unit(), unit_on_release()]);
            let levels = vec![Level::new(room, vec![child_port()]), Level::new(room, vec![child_port()]), last];
            let mut tree = Tree { room, levels, root_link: true, now_ms: 0 };
            tree.run(5_000);
            tree
        }

        /// The coordinator at `level`, which has a child, loses what it kept
        /// in RAM.
        fn restart(&mut self, level: usize) {
            self.levels[level] = Level::new(self.room, vec![child_port()]);
        }

        /// `ms` on, every port watched and every link polled each 100 ms.
        fn run(&mut self, ms: u64) {
            let end = self.now_ms + ms;
            while self.now_ms < end {
                for Level { coordinator, downstream, ports } in &mut self.levels {
                    for (port, polled) in (1..).zip(ports) {
                        downstream.watch(coordinator, polled, port, true, None, self.now_ms);
                    }
                }
                for i in 1..self.levels.len() {
                    let (above, below) = self.levels.split_at_mut(i);
                    let poll::Port::Coordinator(child) = &mut above[i - 1].ports[0] else { unreachable!() };
                    let span = (self.now_ms, self.now_ms + 99);
                    run(child, &mut below[0].coordinator, &below[0].ports, span, |_| i == 1 && !self.root_link);
                }
                self.now_ms += 100;
            }
        }

        fn halted(&self) -> [bool; 3] {
            [0, 1, 2].map(|i| self.levels[i].halted())
        }

        fn retries(&self) -> [u16; 3] {
            [0, 1, 2].map(|i| self.levels[i].coordinator.rollout_retry())
        }

        fn paused(&self) -> [bool; 3] {
            [0, 1, 2].map(|i| self.levels[i].coordinator.rollout_paused())
        }
    }

    const FAILED: Outcome = Outcome::RolledBack(UpdateError::TrialReset);

    #[test]
    fn a_unit_given_up_on_that_took_the_release_ends_the_halt_of_the_whole_tree() {
        let room = image(4_000);
        let mut tree = Tree::new(&room);
        tree.levels[2].ended(tree.now_ms, 1, Outcome::Failed(SendError::Unconfirmed));
        tree.run(5_000);
        assert_eq!((tree.halted(), tree.paused()), ([true; 3], [false, true, true]));
        tree.run(3 * rollout::STEADY_MS);
        assert_eq!(tree.halted(), [true; 3], "it answers on its old release");
        tree.levels[2].ports[0] = poll::Port::RoomUnit(poll::RoomUnitPoller::new(1));
        tree.run(10_000);
        tree.levels[2].ports[0] = unit_on_release();
        tree.run(rollout::STEADY_MS - 1_000);
        assert_eq!(tree.halted(), [true; 3]);
        tree.run(6_000);
        assert_eq!((tree.halted(), tree.paused()), ([false; 3], [false; 3]), "with no retry");
        assert_eq!(tree.retries(), [0; 3]);
    }

    #[test]
    fn a_coordinator_between_that_restarts_makes_no_retry_of_the_counter_it_lost() {
        let room = image(4_000);
        // The root reaches it at once, or only after it has polled its own
        // child for a while.
        for late_ms in [0, 500, 3_000] {
            let mut tree = Tree::new(&room);
            tree.levels[0].coordinator.retry_rollout();
            tree.run(5_000);
            assert_eq!(tree.retries(), [1; 3]);
            tree.levels[2].ended(tree.now_ms, 1, FAILED);
            tree.run(5_000);
            assert_eq!(tree.halted(), [true; 3]);

            tree.restart(1);
            tree.root_link = false;
            for t in (0..15_000).step_by(100) {
                tree.root_link |= t >= late_ms;
                tree.run(100);
                assert_eq!(tree.levels[2].coordinator.rollout_retry(), 1, "{late_ms} ms late, at {t}");
                assert!(tree.levels[2].halted(), "the unit offered again, {late_ms} ms late, at {t}");
            }
            assert_eq!((tree.halted(), tree.retries()), ([true; 3], [1; 3]));

            tree.levels[0].coordinator.retry_rollout();
            tree.run(5_000);
            assert_eq!((tree.halted(), tree.retries()), ([false; 3], [2; 3]), "a retry that is one");
        }
    }

    #[test]
    fn a_root_that_restarts_counts_on_from_what_its_children_hold() {
        let room = image(4_000);
        let mut tree = Tree::new(&room);
        tree.levels[0].coordinator.retry_rollout();
        tree.run(5_000);
        tree.levels[2].ended(tree.now_ms, 1, FAILED);
        tree.run(5_000);
        // The one between with it, as after a power cut; then the root alone.
        tree.restart(0);
        tree.restart(1);
        tree.run(10_000);
        assert_eq!((tree.halted(), tree.retries()), ([true; 3], [1; 3]));
        tree.restart(0);
        tree.run(10_000);
        assert_eq!((tree.halted(), tree.retries()), ([true; 3], [1; 3]));
        tree.levels[0].coordinator.retry_rollout();
        tree.run(10_000);
        assert_eq!((tree.halted(), tree.retries()), ([false; 3], [2; 3]), "the first retry after it is one");
    }

    #[test]
    fn a_counter_taken_from_a_child_lifts_no_halt() {
        let room = image(4_000);
        let mut tree = Tree::new(&room);
        tree.levels[0].coordinator.retry_rollout();
        tree.run(5_000);
        // The root restarted, and its own unit failed before its child's
        // link came up.
        tree.restart(0);
        tree.levels[0].ports.push(unit());
        tree.levels[0].ended(tree.now_ms, 2, FAILED);
        tree.run(10_000);
        assert_eq!((tree.halted(), tree.retries()), ([true, false, false], [1; 3]));
    }

    #[test]
    fn a_child_that_restarts_and_forgets_its_failure_leaves_its_parents_halt() {
        let room = image(4_000);
        let mut tree = Tree::new(&room);
        // What failed is the one between's own unit.
        tree.levels[1].ports.push(unit());
        tree.levels[1].ended(tree.now_ms, 2, FAILED);
        tree.run(5_000);
        assert_eq!(tree.halted(), [true, true, false]);
        tree.restart(1);
        tree.levels[1].ports.push(unit());
        tree.run(3 * rollout::STEADY_MS);
        assert_eq!((tree.halted(), tree.paused()), ([true, false, false], [false, true, true]), "until a retry");
        tree.levels[0].coordinator.retry_rollout();
        tree.run(10_000);
        assert_eq!((tree.halted(), tree.paused()), ([false; 3], [false; 3]));
    }
}
