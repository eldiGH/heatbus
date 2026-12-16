//! The line's speed during a firmware transfer (§5.5): a device's end.
//!
//! Every link runs at [`SLOW`], 9600 baud, for its noise margin (§5.1). A
//! firmware transfer is attended, retried and checked chunk by chunk, so
//! its sender may ask for [`FAST`], 115200 baud, with `cmd` =
//! `baud_115200`: the device answers at the old speed, then switches once
//! its reply is out. It returns to [`SLOW`] on `baud_9600`, on a restart
//! (an image applied included), and by itself once [`FALLBACK_MS`] pass
//! without a request it answers at the higher speed, so a sender that gave
//! up or lost the switch's reply never strands it (§5.5: "the timeout
//! restores 9600 by itself"). The sender's end is
//! [`crate::update::sender`].
//!
//! Sans-I/O: the platform reports each request the device answered
//! ([`Speed::heard`]) and each command once its reply is out
//! ([`Speed::command`]), asks [`Speed::tick`] by [`Speed::fallback_ms`],
//! and sets its line to the speed either returns.

use heatbus_registers::enums::Command;

/// Every link's speed (§5.1), and where a device starts.
pub const SLOW: u32 = 9_600;
/// A firmware transfer's speed (§5.5).
pub const FAST: u32 = 115_200;
/// How long a device stays at [`FAST`] without a request it answers.
/// A sender asks once a second at least while it sends (between chunks the
/// poller's own requests come too); proposal.
pub const FALLBACK_MS: u64 = 10_000;
/// How long a sender waits after the reply to `baud_115200` before talking
/// at the new speed: the device switches as soon as its reply is out, and
/// this leaves room for the switch and the adapter's buffers.
pub const SWITCH_MS: u64 = 20;

/// A device's line speed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Speed {
    /// While at [`FAST`]: when it last answered a request, in ms.
    fast_since_ms: Option<u64>,
}

impl Speed {
    /// At [`SLOW`], as every device starts.
    pub const fn new() -> Speed {
        Speed { fast_since_ms: None }
    }

    /// The line's speed now.
    pub const fn baud(&self) -> u32 {
        if self.fast_since_ms.is_some() { FAST } else { SLOW }
    }

    /// The device answered a request at `now_ms`.
    pub const fn heard(&mut self, now_ms: u64) {
        if self.fast_since_ms.is_some() {
            self.fast_since_ms = Some(now_ms);
        }
    }

    /// `cmd` was accepted and its reply is out, at `now_ms`: the speed to
    /// set the line to, where it changes.
    pub const fn command(&mut self, cmd: Command, now_ms: u64) -> Option<u32> {
        let was = self.baud();
        match cmd {
            Command::Baud115200 => self.fast_since_ms = Some(now_ms),
            Command::Baud9600 => self.fast_since_ms = None,
            _ => return None,
        }
        if self.baud() == was { None } else { Some(self.baud()) }
    }

    /// When [`Speed::tick`] next has something to do, in ms: never at
    /// [`SLOW`].
    pub const fn fallback_ms(&self) -> Option<u64> {
        match self.fast_since_ms {
            Some(since) => Some(since + FALLBACK_MS),
            None => None,
        }
    }

    /// At `now_ms`: [`SLOW`] once the line has been at [`FAST`] for
    /// [`FALLBACK_MS`] without a request, the line to be set to it.
    pub const fn tick(&mut self, now_ms: u64) -> Option<u32> {
        match self.fallback_ms() {
            Some(at) if now_ms >= at => {
                self.fast_since_ms = None;
                Some(SLOW)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_goes_fast_when_told_and_back_when_told_or_left_alone() {
        let mut speed = Speed::new();
        assert_eq!(speed.baud(), SLOW);
        assert_eq!(speed.fallback_ms(), None);
        assert_eq!(speed.command(Command::Reboot, 0), None, "other commands leave the speed");
        assert_eq!(speed.command(Command::Baud9600, 0), None, "already slow");
        assert_eq!(speed.command(Command::Baud115200, 1_000), Some(FAST));
        assert_eq!(speed.command(Command::Baud115200, 1_000), None, "already fast");
        // Requests keep it fast.
        speed.heard(9_000);
        assert_eq!(speed.tick(10_999), None);
        assert_eq!(speed.fallback_ms(), Some(19_000));
        assert_eq!(speed.tick(18_999), None);
        assert_eq!(speed.tick(19_000), Some(SLOW), "silence brings it back");
        assert_eq!(speed.baud(), SLOW);
        assert_eq!(speed.tick(30_000), None);
        speed.heard(30_000);
        assert_eq!(speed.baud(), SLOW, "a request at the slow speed changes nothing");
        assert_eq!(speed.command(Command::Baud115200, 40_000), Some(FAST));
        assert_eq!(speed.command(Command::Baud9600, 40_100), Some(SLOW));
        assert_eq!(speed.fallback_ms(), None);
    }
}
