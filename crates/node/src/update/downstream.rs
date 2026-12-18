//! What a coordinator passes down its master ports (§12.7): the image for
//! each port's device ([`Downstream::for_port`]), whether to send it now and
//! whether the device may boot it ([`Downstream::watch`]), and the transfer
//! under way on a port ([`Transfer`]). The rules of the rollout are
//! [`super::rollout`]'s; this is how a coordinator's ports take part in it.
//!
//! A coordinator carries two images: the room unit's of its release, for a
//! unit of the board that image is for, and its own, for a child
//! coordinator. Where it holds a newer image from its parent, ready and not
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
use heatbus_registers::enums;
use heatbus_registers::room_unit as ru;

use super::Announced;
use super::image::Image;
use super::rollout::{self, Rollout, Sending, View};
use super::sender::{Outcome, Sender, Step};
use crate::coordinator::Coordinator;
use crate::errors::Condition;
use crate::poll;

/// What a release is passed down to: the device a port polls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Target {
    /// A room unit, which gets the room unit's image of the release.
    RoomUnit,
    /// A child coordinator, which gets the coordinator's image.
    Coordinator,
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Target::RoomUnit => "room unit",
            Target::Coordinator => "coordinator",
        })
    }
}

/// The image for a port's device ([`Downstream::for_port`]).
#[derive(Clone, Copy, Debug)]
pub struct ForPort<'a> {
    /// What the device is.
    pub target: Target,
    /// The image for it.
    pub image: Image<'a>,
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

/// The images a coordinator passes down, and their rollout to the devices
/// on its ports.
#[derive(Clone, Copy, Debug)]
pub struct Downstream<'a> {
    /// The coordinator's release: its own `fw_version`.
    version: u16,
    /// The room unit's image of this release, where the build carries one.
    room_unit: Option<Image<'a>>,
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
    /// A coordinator of release `version` that carries the room unit's image
    /// `room_unit` and its own, `own`, where it has them.
    pub const fn new(version: u16, room_unit: Option<Image<'a>>, own: Option<Image<'a>>) -> Downstream<'a> {
        Downstream { version, room_unit, own, held: None, held_from: None, rollout: Rollout::new(version) }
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
    /// the version the device runs, where it is known. The room unit's
    /// image is for a Pico 2 (`Board::Pico2`): a unit of another board is
    /// offered nothing, and a unit not read yet the image (§12.7). A child
    /// coordinator gets the image held for it, else the coordinator's own;
    /// its version is not known while it is stale.
    pub fn for_port(&self, polled: &poll::Port) -> Option<ForPort<'a>> {
        let fw = usize::from(ru::FW_VERSION.addr);
        match polled {
            poll::Port::RoomUnit(unit) => {
                let board = unit.mirror().map(|m| m[usize::from(ru::BOARD.addr)]);
                if board.is_some_and(|board| board != enums::Board::Pico2.raw()) {
                    return None;
                }
                let running = unit.mirror().map(|m| m[fw]);
                Some(ForPort { target: Target::RoomUnit, image: self.room_unit?, version: self.version, running })
            }
            poll::Port::Coordinator(child) => {
                let running = child.own().filter(|_| !child.is_stale()).map(|own| own[fw]);
                let (image, version) = self.held.or_else(|| self.own.map(|image| (image, self.version)))?;
                Some(ForPort { target: Target::Coordinator, image, version, running })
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
        // The go: the parent's, else this coordinator's own release once it
        // has confirmed it, so the root's confirmation reaches the whole tree.
        let go = rollout::go(coordinator.rollout_go(), self.version, confirmed);
        let paused = coordinator.rollout_paused();
        self.rollout.retry(coordinator.rollout_retry());
        if let poll::Port::Coordinator(child) = polled {
            self.rollout.keep_below(child, paused, coordinator.rollout_retry(), go);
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
            .map(|t| Offer { target: t.target, image: t.image, version: t.version });
        Watched { offer, may_apply: self.rollout.may_apply(port, go, paused), go }
    }

    /// Whether `transfer` on the port that polls `polled` is still to be
    /// sent: the port still polls a device of its kind, and its image is
    /// still the one to send, unless the device boots it already. A newer
    /// image may have arrived, or the one held be gone (a new transfer from
    /// the parent writes over it).
    pub fn still(&self, polled: &poll::Port, transfer: &Transfer<'_>) -> Result<(), Dropped> {
        let booting = matches!(transfer.sender.step(), Step::Rebooting | Step::Version | Step::Trial);
        match self.for_port(polled) {
            Some(t) if t.target == transfer.target && (t.version == transfer.version || booting) => Ok(()),
            Some(t) if t.target == transfer.target => Err(Dropped::Superseded(transfer.version)),
            _ => Err(Dropped::Gone(transfer.target)),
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
    use crate::poll::child::tests::online;
    use crate::poll::tests::{Bench, bench};
    use crate::room_unit::{self, Persistent, RoomUnit};
    use crate::update::rollout::UNKNOWN_MS;
    use crate::update::sender::SendError;
    use crate::update::sender::tests::image;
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

    #[test]
    fn a_unit_of_another_board_is_offered_nothing_and_one_not_read_yet_the_image() {
        let (room, own) = (image(4_000), image(5_000));
        let d = Downstream::new(RELEASE, Some(Image::new(&room).unwrap()), Some(Image::new(&own).unwrap()));
        let t = d.for_port(&unit()).unwrap();
        assert_eq!((t.target, t.version, t.running, t.image.len()), (Target::RoomUnit, RELEASE, Some(0x0001), 4_000));
        assert!(d.for_port(&unit_of(Board::Amoled175)).is_none(), "another board's");
        let unread = d.for_port(&poll::Port::RoomUnit(poll::RoomUnitPoller::new(1))).unwrap();
        assert_eq!((unread.target, unread.running), (Target::RoomUnit, None), "its board not known yet");
        assert!(d.for_port(&poll::Port::Off).is_none());
        let carries_none = Downstream::new(RELEASE, None, Some(Image::new(&own).unwrap()));
        assert!(carries_none.for_port(&unit()).is_none(), "a build without the room unit's image");
    }

    #[test]
    fn a_child_gets_the_image_held_for_it_before_the_coordinators_own() {
        let (own, newer) = (image(5_000), image(6_000));
        let mut d = Downstream::new(RELEASE, None, Some(Image::new(&own).unwrap()));
        let child = child();
        let t = d.for_port(&child).unwrap();
        assert_eq!(
            (t.target, t.version, t.running, t.image.len()),
            (Target::Coordinator, RELEASE, Some(RELEASE), 5_000)
        );

        assert_eq!(d.hold(None, |_| Err::<Image<'_>, ()>(())), None, "nothing held, nothing changed");
        let held = d.hold(Some(announced(NEWER)), |_| Ok::<_, ()>(Image::new(&newer).unwrap()));
        assert_eq!(held, Some(Held::Image { version: NEWER, len: 6_000 }));
        let loaded = d.hold(Some(announced(NEWER)), |_| -> Result<Image<'_>, ()> { panic!("read again") });
        assert_eq!(loaded, None, "the same transfer: not read again");
        let t = d.for_port(&child).unwrap();
        assert_eq!((t.version, t.image.len()), (NEWER, 6_000), "the held image first");

        assert_eq!(d.hold(Some(announced(0x0104)), |_| Err("unreadable")), Some(Held::Unreadable("unreadable")));
        assert_eq!(d.for_port(&child).unwrap().version, RELEASE, "its own again");
        d.hold(Some(announced(NEWER)), |_| Ok::<_, ()>(Image::new(&newer).unwrap()));
        assert_eq!(d.hold(None, |_| Err::<Image<'_>, ()>(())), Some(Held::Nothing), "a new transfer began");
        assert_eq!(d.for_port(&child).unwrap().version, RELEASE);
    }

    #[test]
    fn an_image_is_offered_while_nothing_is_under_way_and_the_page_shows_it() {
        let room = image(4_000);
        let mut d = Downstream::new(RELEASE, Some(Image::new(&room).unwrap()), None);
        let mut k = Coordinator::new(&BOARD, mapped());
        let mut port = unit();
        let w = d.watch(&mut k, &mut port, 1, true, None, 2_000);
        let offer = w.offer.unwrap();
        assert_eq!((offer.target, offer.version), (Target::RoomUnit, RELEASE));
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
        let mut d = Downstream::new(RELEASE, Some(Image::new(&room).unwrap()), None);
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
        let mut d = Downstream::new(RELEASE, Some(Image::new(&room).unwrap()), None);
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
        let mut d = Downstream::new(RELEASE, Some(Image::new(&room).unwrap()), Some(Image::new(&own).unwrap()));
        let mut k = Coordinator::new(&BOARD, mapped());
        let mut port = child();
        let offer = Offer { target: Target::Coordinator, image: Image::new(&own).unwrap(), version: 0x0101 };
        let old = Transfer::new(offer, 1, crate::baud::FASTEST);
        assert_eq!(d.still(&port, &old), Err(Dropped::Superseded(0x0101)), "the coordinator's own changed");

        let offer = d.watch(&mut k, &mut port, 1, true, None, 2_500).offer;
        assert!(offer.is_none(), "the child runs the release");
        let t = d.for_port(&port).unwrap();
        let offer = Offer { target: t.target, image: t.image, version: t.version };
        let mut t = Transfer::new(offer, 1, crate::baud::FASTEST);
        assert_eq!(d.still(&port, &t), Ok(()));
        assert!(!t.hold(2_500, false), "not held yet: no go to give");
        d.hold(Some(announced(NEWER)), |_| Ok::<_, ()>(Image::new(&newer).unwrap()));
        assert_eq!(d.still(&port, &t), Err(Dropped::Superseded(RELEASE)), "a newer image arrived");
        assert_eq!(d.still(&unit(), &t), Err(Dropped::Gone(Target::Coordinator)), "a unit now");
        assert_eq!(d.still(&poll::Port::Off, &t), Err(Dropped::Gone(Target::Coordinator)));
        assert_eq!(Dropped::Gone(Target::Coordinator).to_string(), "the port no longer polls the coordinator");
    }
}
