//! When a coordinator offers the image it carries to a device below it
//! (§12.7): releases spread down the tree by themselves, with safeguards.
//!
//! A device is offered the image when
//! - its `fw_version` differs from the image's, older or newer, so that a
//!   root rolled back rolls the house back the same way;
//! - the coordinator has confirmed its own release and run it healthily
//!   for [`STABLE_MS`]: no restart, no poll of its ports failed, no error
//!   condition raised ([`Rollout::watch`]); it passes on only what runs
//!   well on itself. A release that resets the board, hangs a task or
//!   loses its bus shows within a minute or two; longer would not catch
//!   the slow faults either (owner, 15.12.2026: 3 minutes and health,
//!   rather than 10 minutes of uptime);
//! - the device has not failed this image before: one that returned to its
//!   old image, or refused it, is not offered it again until the
//!   coordinator restarts (with a new release, say).
//! - [`SETTLE_MS`] have passed since the last offer ended, so the mirror
//!   shows what the device now runs; a sender that finds the device already
//!   at the version ends at once ([`Outcome::Current`]).
//!
//! One device at a time: the caller runs one [`super::sender::Sender`]
//! at a time, and asks again once it has ended. Still to come: a pause
//! from HA (§12.7) and the health period between devices, which matter once
//! a coordinator has more than one device below it.

use super::sender::Outcome;

/// How long a coordinator runs its own release healthily before it passes
/// it on (§12.7's "after it has run it stably itself"; owner, 15.12.2026).
pub const STABLE_MS: u64 = 3 * 60 * 1000;

/// How long after an offer ends before the device is offered the image
/// again: the mirror's `fw_version` is the version before the update until
/// the next full read, which comes within the poller's 30 s.
pub const SETTLE_MS: u64 = 60 * 1000;

/// The rollout of one image to one device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Rollout {
    /// The image's `fw_version`.
    version: u16,
    /// The device failed the image: it is not offered again.
    failed: bool,
    /// When the last offer ended, in ms since the coordinator's boot.
    ended_ms: Option<u64>,
    /// When the coordinator was last seen unhealthy: since then it counts
    /// as stable. 0 at boot, so a restart starts the period again.
    unhealthy_ms: u64,
    /// The ports' failed polls when last watched.
    failed_polls: Option<u32>,
}

impl Rollout {
    /// The rollout of an image of `fw_version` `version`.
    pub const fn new(version: u16) -> Rollout {
        Rollout { version, failed: false, ended_ms: None, unhealthy_ms: 0, failed_polls: None }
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

    /// Whether to send the image now, at `now_ms` since the coordinator's
    /// boot, to a device that runs `running` (`None` while it is not
    /// known), the coordinator `confirmed` its own image.
    pub const fn offer(&self, now_ms: u64, confirmed: bool, running: Option<u16>) -> bool {
        let settled = match self.ended_ms {
            Some(ended) => now_ms >= ended + SETTLE_MS,
            None => true,
        };
        match running {
            Some(running) => {
                running != self.version && !self.failed && confirmed && self.stable_in_ms(now_ms) == 0 && settled
            }
            None => false,
        }
    }

    /// An offer ended with `outcome` at `now_ms`.
    pub const fn ended(&mut self, now_ms: u64, outcome: Outcome) {
        self.ended_ms = Some(now_ms);
        if !matches!(outcome, Outcome::Confirmed | Outcome::Current) {
            self.failed = true;
        }
    }

    /// Whether the device failed the image.
    pub const fn failed(&self) -> bool {
        self.failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::sender::SendError;

    #[test]
    fn an_image_is_offered_to_a_device_of_another_version_once_the_coordinator_is_stable() {
        let r = Rollout::new(0x0102);
        assert!(r.offer(STABLE_MS, true, Some(0x0101)), "older");
        assert!(r.offer(STABLE_MS, true, Some(0x0103)), "newer: a rollback spreads too");
        assert!(!r.offer(STABLE_MS, true, Some(0x0102)), "the same");
        assert!(!r.offer(STABLE_MS, true, None), "not known yet");
        assert!(!r.offer(STABLE_MS - 1, true, Some(0x0101)), "the coordinator not stable yet");
        assert!(!r.offer(STABLE_MS, false, Some(0x0101)), "the coordinator on trial");
    }

    #[test]
    fn a_failed_poll_or_a_fault_starts_the_stable_period_again() {
        let mut r = Rollout::new(0x0102);
        r.watch(1_000, 4, false);
        r.watch(60_000, 4, false);
        assert_eq!(r.stable_in_ms(60_000), STABLE_MS - 60_000, "failures before the first watch count for nothing");
        r.watch(90_000, 5, false);
        assert_eq!(r.stable_in_ms(90_000), STABLE_MS, "a poll failed");
        assert!(!r.offer(90_000 + STABLE_MS - 1, true, Some(0x0101)));
        assert!(r.offer(90_000 + STABLE_MS, true, Some(0x0101)));
        r.watch(400_000, 5, true);
        assert!(!r.offer(400_000 + STABLE_MS - 1, true, Some(0x0101)), "a fault raised");
        assert!(r.offer(400_000 + STABLE_MS, true, Some(0x0101)));
    }

    #[test]
    fn a_device_that_failed_the_image_is_not_offered_it_again() {
        for outcome in [Outcome::RolledBack, Outcome::Failed(SendError::NotUpdatable)] {
            let mut r = Rollout::new(0x0102);
            r.ended(STABLE_MS, outcome);
            assert!(r.failed());
            assert!(!r.offer(STABLE_MS, true, Some(0x0101)));
        }
        let mut r = Rollout::new(0x0102);
        r.ended(STABLE_MS, Outcome::Confirmed);
        assert!(!r.failed());
    }

    #[test]
    fn after_an_offer_the_mirror_is_given_time_to_show_the_new_version() {
        // The bench (15.12.2026): a unit just confirmed still read the old
        // version in the mirror, and was offered the image again at once.
        for outcome in [Outcome::Confirmed, Outcome::Current] {
            let mut r = Rollout::new(0x0102);
            r.ended(STABLE_MS, outcome);
            assert!(!r.offer(STABLE_MS + SETTLE_MS - 1, true, Some(0x0101)));
            assert!(r.offer(STABLE_MS + SETTLE_MS, true, Some(0x0101)), "{outcome:?}");
        }
    }
}
