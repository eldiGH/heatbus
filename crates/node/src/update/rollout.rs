//! When a coordinator offers the image it carries to a device below it
//! (§12.7): releases spread down the tree by themselves, with safeguards.
//!
//! A device is sent the image when
//! - its `fw_version` differs from the image's, older or newer, so that a
//!   root rolled back rolls the house back the same way;
//! - the coordinator has confirmed its own release;
//! - the device has not failed this image before. A failure halts the
//!   rollout (owner, 16.12.2026: halt and alert): nothing more is offered
//!   or booted below this coordinator, `update_failed` is raised, and the
//!   coordinators above, seeing it in its hot block, halt too
//!   ([`Rollout::halt`]); the root's halt travels down every branch as a
//!   pause. Until `rollout_retry` changes ([`Rollout::retry`]) or the
//!   coordinator restarts. A transfer cut off because the device stopped
//!   answering, or put off by the device's own trial, is no failure of the
//!   image: it is tried again after [`RETRY_MS`], without a halt. Each
//!   port's device is a device of its own: a room unit's image on one port,
//!   the coordinator's own on another, where a child coordinator is.
//! - [`SETTLE_MS`] have passed since the last offer ended, so the mirror
//!   shows what the device now runs; a sender that finds the device already
//!   at the version ends at once ([`Outcome::Current`]).
//!
//! - the rollout is not paused (`rollout_pause`, §12.7's pause from HA).
//!
//! It boots it ([`Rollout::may_apply`]) only once the coordinator has run
//! its release healthily for [`STABLE_MS`]: no restart, no poll of its
//! ports failed, no error condition raised ([`Rollout::watch`]); it passes
//! on only what runs well on itself. A release that resets the board, hangs
//! a task or loses its bus shows within a minute or two; longer would not
//! catch the slow faults either (owner, 15.12.2026: 3 minutes and health,
//! rather than 10 minutes of uptime). Until then the device holds the image,
//! `ready`, and runs its old one: the transfer overlaps the coordinator's
//! own minutes, so a hop costs those minutes and no more (owner, 16.12.2026).
//! A pause stops transfers starting and holds `apply` back; a transfer
//! under way goes on to its end.
//!
//! Each port runs its own [`super::sender::Sender`], so the devices of a
//! coordinator's ports are sent the image together and boot it together,
//! once [`Rollout::may_apply`] (owner, 16.12.2026); each confirms or
//! returns to its old image on its own. Where it stands is shown on
//! the coordinator's rollout page ([`View`], §5.7 0x0800), so the admin
//! panel can show what the rollout waits for. Still to come: the health
//! period between devices, which matters once a coordinator has more than
//! one device below it.

use heatbus_protocol::path::Path;
use heatbus_registers::enums::{RolloutOutcome, RolloutState, UpdateError};

use super::sender::{Outcome, SendError};

/// How long a coordinator runs its own release healthily before it passes
/// it on (§12.7's "after it has run it stably itself"; owner, 15.12.2026).
pub const STABLE_MS: u64 = 3 * 60 * 1000;

/// How long after an offer ends before the device is offered the image
/// again: the mirror's `fw_version` is the version before the update until
/// the next full read, which comes within the poller's 30 s.
pub const SETTLE_MS: u64 = 60 * 1000;

/// How long a device whose transfer was cut off (it stopped answering, or
/// ran a trial of its own) waits before it is offered the image again.
pub const RETRY_MS: u64 = 10 * 60 * 1000;

/// The ports a coordinator can have: a hop is 4 bits, and 0 ends a path.
const PORTS: usize = 16;

/// The rollout of one image to one device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Rollout {
    /// The image's `fw_version`.
    version: u16,
    /// The ports whose device failed the image, bit p for port p: not
    /// offered it again until a retry.
    failed: u16,
    /// When each port's device, whose transfer was cut off, is offered the
    /// image again; 0 for none waiting.
    retry_at: [u64; PORTS],
    /// Whether a device at or below this coordinator failed the image.
    halted: bool,
    /// `rollout_retry` when last taken.
    retry: u16,
    /// Why the last offer failed, where the device said.
    error: UpdateError,
    /// When the last offer ended, in ms since the coordinator's boot.
    ended_ms: Option<u64>,
    /// When the coordinator was last seen unhealthy: since then it counts
    /// as stable. 0 at boot, so a restart starts the period again.
    unhealthy_ms: u64,
    /// The ports' failed polls when last watched.
    failed_polls: Option<u32>,
    /// How the last offer ended.
    last: RolloutOutcome,
    /// The device of the last offer.
    device: Path,
}

/// An offer under way, for the rollout page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Sending {
    /// The bytes the device has.
    pub sent: u32,
    /// The image's size.
    pub size: u32,
    /// Whether the device holds the whole image until it may boot it.
    pub held: bool,
}

/// What the coordinator shows of its rollout, on its rollout page: while a
/// device holds the image, [`RolloutState::Stabilising`] at 100 %.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct View {
    /// What it does, or waits for.
    pub state: RolloutState,
    /// The image's `fw_version`; 0 where it carries none.
    pub version: u16,
    /// Seconds until it has run healthily for [`STABLE_MS`].
    pub stable_in_s: u16,
    /// How the last offer ended.
    pub outcome: RolloutOutcome,
    /// The device of the offer under way, or of the last one.
    pub device: Path,
    /// How much of the image the device has, %, while one is sent.
    pub progress_pct: Option<u16>,
    /// Why the last offer failed, where the device said.
    pub error: UpdateError,
}

impl View {
    /// A coordinator that carries no image.
    pub const NONE: View = View {
        state: RolloutState::None,
        version: 0,
        stable_in_s: 0,
        outcome: RolloutOutcome::None,
        device: Path::HERE,
        progress_pct: None,
        error: UpdateError::None,
    };
}

impl Rollout {
    /// The rollout of an image of `fw_version` `version`.
    pub const fn new(version: u16) -> Rollout {
        Rollout {
            version,
            failed: 0,
            retry_at: [0; PORTS],
            halted: false,
            retry: 0,
            error: UpdateError::None,
            ended_ms: None,
            unhealthy_ms: 0,
            failed_polls: None,
            last: RolloutOutcome::None,
            device: Path::HERE,
        }
    }

    /// The coordinator's health at `now_ms`: `failed_polls`, how many polls
    /// of its ports have failed since boot, after their retries (a retry
    /// alone, as a debugger's attach causes, is no failure), and whether a
    /// `fault` is raised (`error_flags`). A new failure or a fault starts
    /// [`STABLE_MS`] again. Call it at least once a second.
    pub const fn watch(&mut self, now_ms: u64, failed_polls: u32, fault: bool) {
        let failed = match self.failed_polls {
            Some(seen) => failed_polls != seen,
            None => false,
        };
        self.failed_polls = Some(failed_polls);
        if failed || fault {
            self.unhealthy_ms = now_ms;
        }
    }

    /// How long until the coordinator has been healthy for [`STABLE_MS`],
    /// at `now_ms`; 0 once it has.
    pub const fn stable_in_ms(&self, now_ms: u64) -> u64 {
        (self.unhealthy_ms + STABLE_MS).saturating_sub(now_ms)
    }

    /// Whether a device that holds the image may boot it, at `now_ms`, the
    /// rollout `paused` or not: once the coordinator has run its release
    /// healthily for [`STABLE_MS`].
    pub const fn may_apply(&self, now_ms: u64, paused: bool) -> bool {
        !paused && !self.halted && self.stable_in_ms(now_ms) == 0
    }

    /// Whether the rollout is halted: a device at or below this coordinator
    /// failed the image.
    pub const fn halted(&self) -> bool {
        self.halted
    }

    /// Halt the rollout: a child coordinator shows `update_failed`.
    pub const fn halt(&mut self) {
        self.halted = true;
    }

    /// Take `rollout_retry`: where it changed, lift the halt and forget
    /// which devices failed, so they are offered the image again.
    pub const fn retry(&mut self, retry: u16) {
        if retry != self.retry {
            self.retry = retry;
            self.halted = false;
            self.failed = 0;
            self.retry_at = [0; PORTS];
        }
    }

    /// Whether to send the image now, at `now_ms` since the coordinator's
    /// boot, to the device on `port` that runs `running` (`None` while it
    /// is not known), the coordinator `confirmed` its own image, the
    /// rollout `paused` or not.
    pub const fn offer(&self, now_ms: u64, confirmed: bool, port: u8, running: Option<u16>, paused: bool) -> bool {
        matches!(self.waits(now_ms, confirmed, port, running, paused), RolloutState::Sending)
    }

    /// What the rollout waits for, or [`RolloutState::Sending`] where it
    /// would offer the image now.
    const fn waits(&self, now_ms: u64, confirmed: bool, port: u8, running: Option<u16>, paused: bool) -> RolloutState {
        let settled = match self.ended_ms {
            Some(ended) => now_ms >= ended + SETTLE_MS,
            None => true,
        } && (port as usize >= PORTS || now_ms >= self.retry_at[port as usize]);
        match running {
            _ if self.halted => RolloutState::Halted,
            Some(running) if running != self.version && !self.failed(port) => {
                if paused {
                    RolloutState::Paused
                } else if !confirmed {
                    RolloutState::Unconfirmed
                } else if !settled {
                    RolloutState::Settling
                } else {
                    RolloutState::Sending
                }
            }
            _ if paused => RolloutState::Paused,
            _ => RolloutState::Done,
        }
    }

    /// An offer to the device at `device` starts.
    pub const fn started(&mut self, device: Path) {
        self.device = device;
    }

    /// An offer ended with `outcome` at `now_ms`: a failure of the image
    /// halts the rollout; a transfer cut off waits [`RETRY_MS`].
    pub const fn ended(&mut self, now_ms: u64, outcome: Outcome) {
        self.ended_ms = Some(now_ms);
        let port = match self.device.first() {
            Some(port) if (port as usize) < PORTS => Some(port as usize),
            _ => None,
        };
        let cut_off = matches!(outcome, Outcome::Failed(SendError::Unreachable(_) | SendError::OnTrial));
        match (outcome, port) {
            (Outcome::Confirmed | Outcome::Current, _) => {}
            (_, Some(port)) if cut_off => self.retry_at[port] = now_ms + RETRY_MS,
            (_, port) => {
                if let Some(port) = port {
                    self.failed |= 1 << port;
                }
                self.halted = true;
            }
        }
        self.error = match outcome {
            Outcome::RolledBack(why) | Outcome::Failed(SendError::Failed(why)) => why,
            _ => UpdateError::None,
        };
        self.last = match outcome {
            Outcome::Confirmed => RolloutOutcome::Confirmed,
            Outcome::Current => RolloutOutcome::Current,
            Outcome::RolledBack(_) => RolloutOutcome::RolledBack,
            Outcome::Failed(_) => RolloutOutcome::Failed,
        };
    }

    /// Where it stands at `now_ms`, as [`Rollout::offer`] takes its
    /// arguments, with `sending` while an offer is under way.
    pub fn view(
        &self,
        now_ms: u64,
        confirmed: bool,
        port: u8,
        running: Option<u16>,
        paused: bool,
        sending: Option<Sending>,
    ) -> View {
        let progress_pct = sending.map(|s| {
            let pct = u64::from(s.sent) * 100 / u64::from(s.size.max(1));
            u16::try_from(pct.min(100)).unwrap_or(100)
        });
        View {
            state: match sending {
                Some(Sending { held: true, .. }) if self.halted => RolloutState::Halted,
                Some(Sending { held: true, .. }) if paused => RolloutState::Paused,
                Some(Sending { held: true, .. }) => RolloutState::Stabilising,
                Some(_) => RolloutState::Sending,
                None => self.waits(now_ms, confirmed, port, running, paused),
            },
            version: self.version,
            stable_in_s: u16::try_from(self.stable_in_ms(now_ms).div_ceil(1_000)).unwrap_or(u16::MAX),
            outcome: self.last,
            device: self.device,
            progress_pct,
            error: self.error,
        }
    }

    /// Whether the device on `port` failed the image.
    pub const fn failed(&self, port: u8) -> bool {
        (port as usize) < PORTS && self.failed & (1 << port) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::sender::SendError;

    fn port(p: u8) -> Path {
        Path::from_hops(&[p]).unwrap()
    }

    #[test]
    fn an_image_is_sent_once_the_coordinator_confirmed_it_and_booted_once_it_is_stable() {
        let r = Rollout::new(0x0102);
        assert!(r.offer(0, true, 1, Some(0x0101), false), "older, while the coordinator is not stable yet");
        assert!(r.offer(0, true, 1, Some(0x0103), false), "newer: a rollback spreads too");
        assert!(!r.offer(0, true, 1, Some(0x0102), false), "the same");
        assert!(!r.offer(0, true, 1, None, false), "not known yet");
        assert!(!r.offer(STABLE_MS, false, 1, Some(0x0101), false), "the coordinator on trial");
        assert!(!r.may_apply(STABLE_MS - 1, false), "booted only once the coordinator is stable");
        assert!(r.may_apply(STABLE_MS, false));
        assert!(!r.may_apply(STABLE_MS, true), "nor while paused");
    }

    #[test]
    fn a_failed_poll_or_a_fault_starts_the_stable_period_again() {
        let mut r = Rollout::new(0x0102);
        r.watch(1_000, 4, false);
        r.watch(60_000, 4, false);
        assert_eq!(r.stable_in_ms(60_000), STABLE_MS - 60_000, "failures before the first watch count for nothing");
        r.watch(90_000, 5, false);
        assert_eq!(r.stable_in_ms(90_000), STABLE_MS, "a poll failed");
        assert!(!r.may_apply(90_000 + STABLE_MS - 1, false));
        assert!(r.may_apply(90_000 + STABLE_MS, false));
        r.watch(400_000, 5, true);
        assert!(!r.may_apply(400_000 + STABLE_MS - 1, false), "a fault raised");
        assert!(r.may_apply(400_000 + STABLE_MS, false));
    }

    #[test]
    fn a_device_that_failed_the_image_halts_the_rollout_until_a_retry() {
        let after = STABLE_MS + SETTLE_MS;
        for outcome in [Outcome::RolledBack(UpdateError::TrialPort), Outcome::Failed(SendError::NotUpdatable)] {
            let mut r = Rollout::new(0x0102);
            r.started(port(1));
            r.ended(STABLE_MS, outcome);
            assert!(r.failed(1) && !r.failed(2) && r.halted());
            assert!(!r.offer(after, true, 2, Some(0x0101), false), "halted: no other port's either");
            assert!(!r.may_apply(after, false), "nor does a held image boot");
            assert_eq!(r.view(after, true, 2, Some(0x0101), false, None).state, RolloutState::Halted);
            r.retry(0);
            assert!(r.halted(), "the counter as it was: nothing changes");
            r.retry(1);
            assert!(!r.halted() && !r.failed(1));
            assert!(r.offer(after, true, 1, Some(0x0101), false), "offered again");
        }
        let mut r = Rollout::new(0x0102);
        r.ended(STABLE_MS, Outcome::Confirmed);
        assert!(!r.failed(1) && !r.halted());
    }

    #[test]
    fn a_rollback_keeps_why_the_device_said_it_failed() {
        let mut r = Rollout::new(0x0102);
        r.started(port(1));
        r.ended(STABLE_MS, Outcome::RolledBack(UpdateError::TrialNotAnswered));
        let view = r.view(STABLE_MS, true, 1, Some(0x0101), false, None);
        assert_eq!((view.outcome, view.error), (RolloutOutcome::RolledBack, UpdateError::TrialNotAnswered));
    }

    #[test]
    fn a_transfer_cut_off_is_tried_again_later_without_a_halt() {
        let failure = crate::poll::Failure::Timeout;
        for outcome in [Outcome::Failed(SendError::Unreachable(failure)), Outcome::Failed(SendError::OnTrial)] {
            let mut r = Rollout::new(0x0102);
            r.started(port(1));
            r.ended(STABLE_MS, outcome);
            assert!(!r.halted() && !r.failed(1));
            assert!(!r.offer(STABLE_MS + RETRY_MS - 1, true, 1, Some(0x0101), false), "not before {RETRY_MS} ms");
            assert!(r.offer(STABLE_MS + RETRY_MS, true, 1, Some(0x0101), false));
            assert!(r.offer(STABLE_MS + SETTLE_MS, true, 2, Some(0x0101), false), "another port goes on");
        }
    }

    #[test]
    fn a_failure_below_a_child_halts_its_parent_too() {
        let mut r = Rollout::new(0x0102);
        r.halt();
        assert!(r.halted());
        assert!(!r.offer(STABLE_MS, true, 1, Some(0x0101), false));
        let held = Some(Sending { sent: 10, size: 10, held: true });
        assert_eq!(r.view(STABLE_MS, true, 1, Some(0x0101), false, held).state, RolloutState::Halted);
        r.retry(5);
        assert!(!r.halted());
    }

    #[test]
    fn after_an_offer_the_mirror_is_given_time_to_show_the_new_version() {
        // The bench (15.12.2026): a unit just confirmed still read the old
        // version in the mirror, and was offered the image again at once.
        for outcome in [Outcome::Confirmed, Outcome::Current] {
            let mut r = Rollout::new(0x0102);
            r.ended(STABLE_MS, outcome);
            assert!(!r.offer(STABLE_MS + SETTLE_MS - 1, true, 1, Some(0x0101), false));
            assert!(r.offer(STABLE_MS + SETTLE_MS, true, 1, Some(0x0101), false), "{outcome:?}");
        }
    }

    #[test]
    fn the_view_says_what_the_rollout_waits_for_and_a_pause_holds_it() {
        let mut r = Rollout::new(0x0102);
        let state =
            |r: &Rollout, now, confirmed, running, paused| r.view(now, confirmed, 1, running, paused, None).state;
        assert_eq!(state(&r, 0, false, Some(0x0101), false), RolloutState::Unconfirmed);
        let held = Some(Sending { sent: 60_000, size: 60_000, held: true });
        let view = r.view(60_000, true, 1, Some(0x0101), false, held);
        assert_eq!(
            (view.state, view.stable_in_s, view.version, view.progress_pct),
            (RolloutState::Stabilising, 120, 0x0102, Some(100)),
            "sent, held until the coordinator is stable"
        );
        assert_eq!(r.view(60_000, true, 1, Some(0x0101), true, held).state, RolloutState::Paused);
        assert_eq!(state(&r, STABLE_MS, true, Some(0x0101), true), RolloutState::Paused);
        assert!(!r.offer(STABLE_MS, true, 1, Some(0x0101), true), "paused: nothing starts");
        assert_eq!(state(&r, STABLE_MS, true, Some(0x0102), false), RolloutState::Done, "the device runs it");

        let unit = Path::from_hops(&[1]).unwrap();
        r.started(unit);
        let view =
            r.view(STABLE_MS, true, 1, Some(0x0101), true, Some(Sending { sent: 30_000, size: 60_000, held: false }));
        assert_eq!((view.state, view.progress_pct, view.device), (RolloutState::Sending, Some(50), unit), "under way");
        r.ended(STABLE_MS + 80_000, Outcome::RolledBack(UpdateError::None));
        let view = r.view(STABLE_MS + 80_000, true, 1, Some(0x0101), false, None);
        assert_eq!(
            (view.state, view.outcome, view.progress_pct),
            (RolloutState::Halted, RolloutOutcome::RolledBack, None)
        );
        r.retry(1);
        assert_eq!(state(&r, STABLE_MS + 30_000, true, Some(0x0102), false), RolloutState::Done);
        let mut r = Rollout::new(0x0102);
        r.ended(STABLE_MS, Outcome::Confirmed);
        assert_eq!(state(&r, STABLE_MS + 1, true, Some(0x0101), false), RolloutState::Settling);
    }
}
