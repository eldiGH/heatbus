//! When the network may start after the watchdog reset the board
//! (a proposal, 17.12.2026).
//!
//! The network runs on a core of its own, which the bus and the regulation
//! do not need. Where that core dies (a panic in the Wi-Fi driver, the
//! network stack or TLS), nothing on it can be put right without a reset,
//! and no setting can be saved either, as a flash write waits for it. So
//! the platform lets the watchdog reset the board, which costs heating a
//! second or two. What killed it may come back at once, though, sent by
//! someone on the network, and a board that resets for ever does not heat:
//! the first reset is free, and after another within [`SETTLED_MS`] of the
//! network's start the board runs without its network that long first.
//!
//! The contract with the platform:
//! - it keeps one word across a reset by the watchdog (not across a loss of
//!   power), and makes [`Starts`] from it once, at start-up;
//! - it starts the network at [`Starts::at_ms`], not before;
//! - it keeps [`Starts::word`] for `now` from then on, asking at least every
//!   few seconds.

/// How long a network must run before a reset is no longer held against it,
/// and how long the board runs without it after a second one, in ms.
pub const SETTLED_MS: u64 = 3_600_000;

/// Marks the word as this module's: "net" in ASCII; its low byte counts.
const MAGIC: u32 = 0x6E65_7400;

/// The resets that the network may have caused, and when it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Starts {
    /// Resets by the watchdog, each within [`SETTLED_MS`] of the network's
    /// start, with no settled run between them.
    resets: u8,
}

impl Starts {
    /// At start-up: from the `word` kept before it, and whether the watchdog
    /// reset the board on its own (`false` after a loss of power, a restart
    /// on command or a new image's first start).
    pub const fn new(word: u32, by_watchdog: bool) -> Starts {
        let [high @ .., resets] = word.to_be_bytes();
        let [m0, m1, m2, _] = MAGIC.to_be_bytes();
        let ours = high[0] == m0 && high[1] == m1 && high[2] == m2;
        Starts { resets: if ours && by_watchdog { resets } else { 0 } }
    }

    /// When the network starts, in ms since the board's start: at once, or
    /// after [`SETTLED_MS`] without it.
    pub const fn at_ms(&self) -> u64 {
        if self.resets < 2 { 0 } else { SETTLED_MS }
    }

    /// What to keep across a reset at `now_ms` since the board's start: that
    /// a reset now is one more, or, once the network has run
    /// [`SETTLED_MS`], none. Before the network starts, the count as it is,
    /// so a reset for another reason does not start it early.
    pub const fn word(&self, now_ms: u64) -> u32 {
        if now_ms < self.at_ms() {
            MAGIC | self.resets as u32
        } else if now_ms - self.at_ms() < SETTLED_MS {
            MAGIC | self.resets.saturating_add(1) as u32
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_reset_is_free_and_the_second_costs_an_hour_without_the_network() {
        let first = Starts::new(0, false);
        assert_eq!(first.at_ms(), 0);
        // The network's core dies a minute in; the watchdog resets the board.
        let second = Starts::new(first.word(60_000), true);
        assert_eq!(second.at_ms(), 0);
        let third = Starts::new(second.word(60_000), true);
        assert_eq!(third.at_ms(), SETTLED_MS);
        // And again as soon as it starts: still one reset an hour.
        let fourth = Starts::new(third.word(SETTLED_MS + 10_000), true);
        assert_eq!(fourth.at_ms(), SETTLED_MS);
    }

    #[test]
    fn a_settled_run_wipes_the_slate() {
        let second = Starts::new(Starts::new(0, false).word(5), true);
        assert_ne!(second.word(SETTLED_MS - 1), 0);
        assert_eq!(second.word(SETTLED_MS), 0);
        assert_eq!(Starts::new(second.word(SETTLED_MS), true).at_ms(), 0);
        // After the hour without it, an hour with it.
        let waited = Starts::new(second.word(60_000), true);
        assert_ne!(waited.word(2 * SETTLED_MS - 1), 0);
        assert_eq!(waited.word(2 * SETTLED_MS), 0);
    }

    #[test]
    fn a_reset_while_the_network_waits_does_not_start_it_early() {
        let waiting = Starts::new(MAGIC | 2, true);
        assert_eq!(waiting.at_ms(), SETTLED_MS);
        assert_eq!(Starts::new(waiting.word(1_000), true), waiting);
    }

    #[test]
    fn only_the_watchdogs_own_reset_counts_and_only_a_word_of_ours() {
        assert_eq!(Starts::new(MAGIC | 7, false).at_ms(), 0);
        assert_eq!(Starts::new(0xDEAD_BE07, true).at_ms(), 0);
        assert_eq!(Starts::new(Starts { resets: u8::MAX }.word(SETTLED_MS), true).at_ms(), SETTLED_MS);
    }
}
