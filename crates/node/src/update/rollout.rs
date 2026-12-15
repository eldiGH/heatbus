//! When a coordinator offers the image it carries to a device below it
//! (§12.7): releases spread down the tree by themselves, with safeguards.
//!
//! A device is offered the image when
//! - its `fw_version` differs from the image's, older or newer, so that a
//!   root rolled back rolls the house back the same way;
//! - the coordinator has run its own release for [`STABLE_MS`] and
//!   confirmed it: it passes on only what runs well on itself;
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

/// How long a coordinator runs its own release before it passes it on: a
/// proposal (15.12.2026), §12.7's "after it has run it stably itself".
pub const STABLE_MS: u64 = 10 * 60 * 1000;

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
}

impl Rollout {
    /// The rollout of an image of `fw_version` `version`.
    pub const fn new(version: u16) -> Rollout {
        Rollout { version, failed: false, ended_ms: None }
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
            Some(running) => running != self.version && !self.failed && confirmed && now_ms >= STABLE_MS && settled,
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
