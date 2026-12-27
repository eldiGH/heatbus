//! A safe mode for a device that keeps crashing (a proposal, 17.12.2026).
//!
//! A confirmed image that crashes every few seconds, on one stored setting
//! or one date, has no way back by itself: the old image is gone, nothing
//! clears the setting, and an update needs a device that stays up. So a
//! device counts the resets its watchdog made, and after [`CRASHES`] within
//! [`WINDOW_S`] it starts in safe mode: the firmware's defaults instead of
//! the stored settings, nothing run but the line to its parent, and only
//! what an update or a restart needs taken over it ([`Guarded`]). The stored
//! settings stay as they are, and nothing is saved.
//!
//! The window is as long as it is so that a device outside safe mode stays
//! up long enough for a whole transfer at 115200 baud: five crashes have
//! four runs between them, so one that crashes more rarely runs for five
//! minutes at a time on average, and a coordinator's image takes about three.
//!
//! The way out is a new image, whose crashes count from none, `cmd =
//! reboot`, or a loss of power. And, as what crashed the device may have
//! passed and nobody may be looking, the device tries a normal start by
//! itself after [`RETRY_MS`].
//!
//! A parent takes nothing from a device that shows `safe_mode` in its
//! `error_flags`, whose settings are only the defaults
//! (`crate::coordinator`).
//!
//! # Platform contract
//!
//! - Keep [`Crashes::words`] across a reset, not across a loss of power, at
//!   an address every release shares; make [`Crashes`] from them once, first
//!   thing at start-up, and keep the words for the time now at once and then
//!   every second.
//! - In safe mode: read no stored settings and save none, start nothing
//!   that can be left out, serve the bus through [`Guarded`], raise
//!   [`crate::errors::Condition::SafeMode`], and restart when
//!   [`retry_due`].

use heatbus_protocol::pdu::Exception;
use heatbus_protocol::slave::RegisterBank;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::UpdateState;

/// This many resets by the watchdog within [`WINDOW_S`] start safe mode.
pub const CRASHES: u8 = 5;
/// The time they fall within, in seconds of running.
pub const WINDOW_S: u32 = 1_200;
/// How long safe mode lasts before the device tries a normal start.
pub const RETRY_MS: u64 = 3_600_000;
/// An image on its way, or held for the go, puts that off until this long
/// after the start at the most.
pub const RETRY_LATEST_MS: u64 = 2 * RETRY_MS;

/// The runs between that many resets.
const RUNS: usize = CRASHES as usize - 1;
/// How many words are kept across a reset.
pub const WORDS: usize = 6;
/// Marks the words as this module's, in this layout: "crsh" in ASCII. A
/// release that lays them out otherwise takes another.
const MAGIC: u32 = 0x6372_7368;
/// The flag of safe mode in the second word, beside the count.
const SAFE: u8 = 0x80;

/// The resets the watchdog made of late, and whether the device runs in
/// safe mode for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Crashes {
    /// The running image's `fw_version`.
    version: u16,
    /// How many, at most [`CRASHES`].
    count: u8,
    /// How long the device ran before each but the first, the latest
    /// first, in seconds.
    runs: [u16; RUNS],
    safe: bool,
}

impl Crashes {
    /// At start-up of the image of `version`: from the `words` kept before
    /// it, and whether the watchdog reset the device on its own (`false`
    /// after a loss of power, a restart on command or a new image's first
    /// start). Another image's crashes are not this one's: the watchdog
    /// also returns a device from an image that failed its trial.
    pub fn at_start(words: [u32; WORDS], version: u16, by_watchdog: bool) -> Crashes {
        let none = Crashes { version, count: 0, runs: [0; RUNS], safe: false };
        let Some((before, ran)) = Crashes::from_words(words).filter(|_| by_watchdog) else {
            // The first of them, where the watchdog made it.
            return Crashes { count: u8::from(by_watchdog), ..none };
        };
        if before.version != version {
            return none;
        }
        let mut runs = before.runs;
        runs.rotate_right(1);
        runs[0] = ran;
        let count = before.count.saturating_add(1).min(CRASHES);
        let within: u32 = runs.into_iter().map(u32::from).sum();
        // One more crash in safe mode is no reason to leave it.
        let safe = before.safe || (count == CRASHES && within <= WINDOW_S);
        Crashes { version, count, runs, safe }
    }

    /// Whether the device runs in safe mode.
    pub const fn safe(&self) -> bool {
        self.safe
    }

    /// How many resets were counted, at most [`CRASHES`].
    pub const fn count(&self) -> u8 {
        self.count
    }

    /// The `fw_version` of the image that kept `words`, and how long it had
    /// run, in seconds: what ran before this start; `None` where they are
    /// not whole, as after a loss of power or a reboot that forgot them.
    pub fn ran(words: [u32; WORDS]) -> Option<(u16, u16)> {
        Crashes::from_words(words).map(|(crashes, ran)| (crashes.version, ran))
    }

    /// What to keep across a reset `uptime_s` after the start.
    pub fn words(&self, uptime_s: u64) -> [u32; WORDS] {
        let ran = u16::try_from(uptime_s).unwrap_or(u16::MAX);
        let [a, b, c, d] = self.runs;
        let pair = |high: u16, low: u16| u32::from(high) << 16 | u32::from(low);
        let count = self.count | if self.safe { SAFE } else { 0 };
        let mut words = [MAGIC, pair(self.version, count.into()), pair(a, b), pair(c, d), ran.into(), 0];
        words[WORDS - 1] = check(&words);
        words
    }

    /// From [`Self::words`]: the crashes, and how long the device had run;
    /// `None` where they are not whole, or not ours.
    fn from_words(words: [u32; WORDS]) -> Option<(Crashes, u16)> {
        if words[0] != MAGIC || words[WORDS - 1] != check(&words) {
            return None;
        }
        let halves = |word: u32| {
            let [a, b, c, d] = word.to_be_bytes();
            (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]))
        };
        let ((version, count), (a, b), (c, d)) = (halves(words[1]), halves(words[2]), halves(words[3]));
        let [_, count] = count.to_be_bytes();
        let crashes = Crashes { version, count: count & !SAFE, runs: [a, b, c, d], safe: count & SAFE != 0 };
        Some((crashes, halves(words[4]).1))
    }
}

const _: () = assert!(CRASHES < SAFE, "the count and its flag share a byte");

/// The check over every word but the last: their XOR, inverted, so that
/// neither zeros nor ones pass.
fn check(words: &[u32; WORDS]) -> u32 {
    !words[..WORDS - 1].iter().fold(0, |x, w| x ^ w)
}

/// Whether a device in safe mode is to try a normal start now, `now_ms`
/// after its own: not while its parent sends it an image, or has it hold
/// one, unless that lasts.
pub const fn retry_due(now_ms: u64, update: UpdateState) -> bool {
    let busy = matches!(update, UpdateState::Receiving | UpdateState::Ready);
    now_ms >= if busy { RETRY_LATEST_MS } else { RETRY_MS }
}

/// A device's registers as its parent sees them in safe mode: every one
/// reads as it is, and only `cmd` and the selector and window, which a
/// parent sets to read any coordinator, can be written. The rest answer
/// exception 04, so that no setting reaches what may have crashed on it, and
/// a parent that tries sees why rather than a value that is gone again after
/// the next start. The `update` block lies outside
/// ([`crate::update::WithUpdate`]).
pub struct Guarded<'a, B> {
    /// The device's own registers.
    pub device: &'a mut B,
    /// Whether the device runs in safe mode; if not, every write goes
    /// through.
    pub safe: bool,
}

/// Whether register `addr` can be written in safe mode.
fn writable(addr: u16) -> bool {
    [co::CMD, co::SELECTOR, co::WINDOW_BASE].iter().any(|r| (r.addr..r.addr + r.ty.words()).contains(&addr))
}

impl<B: RegisterBank> RegisterBank for Guarded<'_, B> {
    fn read(&self, start: u16, out: &mut [u16]) -> Result<(), Exception> {
        self.device.read(start, out)
    }

    fn write(&mut self, start: u16, values: &[u16]) -> Result<(), Exception> {
        if self.safe && !(start..).zip(values).all(|(addr, _)| writable(addr)) {
            return Err(Exception::ServerDeviceFailure);
        }
        self.device.write(start, values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_registers::room_unit as ru;

    const V: u16 = 0x0041;

    /// A device of version `V` that crashes after each of `runs`, seconds,
    /// from a start after a loss of power.
    fn crashed(runs: &[u64]) -> Crashes {
        let first = Crashes::at_start([0xDEAD_BEEF; WORDS], V, false);
        runs.iter().fold(first, |crashes, &ran| Crashes::at_start(crashes.words(ran), V, true))
    }

    #[test]
    fn five_crashes_within_twenty_minutes_start_safe_mode() {
        assert!(!crashed(&[3, 3, 3, 3]).safe());
        assert!(crashed(&[3, 3, 3, 3, 3]).safe());
        // The run before the first crash is not between two of them.
        assert!(crashed(&[90_000, 300, 300, 300, 300]).safe());
        assert!(!crashed(&[0, 300, 300, 300, 301]).safe());
    }

    #[test]
    fn crashes_now_and_then_never_do_and_five_after_a_long_run_do() {
        assert!(!crashed(&[301; 50]).safe());
        let mut runs = vec![100_000; 20];
        assert!(!crashed(&runs).safe());
        runs.extend([5; 3]);
        assert!(!crashed(&runs).safe(), "four in a row");
        runs.push(5);
        assert!(crashed(&runs).safe());
    }

    #[test]
    fn safe_mode_outlasts_its_own_crash_and_ends_with_any_other_start() {
        let safe = crashed(&[3; 5]);
        assert!(Crashes::at_start(safe.words(3_000), V, true).safe());
        for left in [Crashes::at_start(safe.words(9), V, false), Crashes::at_start(safe.words(9), V + 1, false)] {
            assert_eq!((left.safe(), left.count()), (false, 0));
        }
    }

    #[test]
    fn what_ran_before_is_told_from_whole_words_only() {
        let words = Crashes::at_start([0; WORDS], V, false).words(77);
        assert_eq!(Crashes::ran(words), Some((V, 77)));
        assert_eq!(Crashes::ran([0; WORDS]), None);
    }

    #[test]
    fn another_images_crashes_do_not_count() {
        // The watchdog ended image V + 1's trial, and V runs again.
        let trial = Crashes::at_start(crashed(&[3; 4]).words(3), V + 1, false);
        let back = Crashes::at_start(trial.words(60), V, true);
        assert_eq!((back.safe(), back.count()), (false, 0));
    }

    #[test]
    fn words_come_back_as_they_were_and_damaged_ones_do_not() {
        for crashes in [crashed(&[]), crashed(&[1, 70_000, 3, 4]), crashed(&[1, 2, 3, 4, 5])] {
            let words = crashes.words(77);
            assert_eq!(Crashes::from_words(words), Some((crashes, 77)));
            for i in 0..WORDS {
                let mut damaged = words;
                damaged[i] ^= 0x0001_0000;
                assert_eq!(Crashes::from_words(damaged), None);
            }
        }
        assert_eq!(Crashes::from_words([0; WORDS]), None);
        assert_eq!(Crashes::from_words([u32::MAX; WORDS]), None);
    }

    #[test]
    fn the_retry_waits_for_an_image_under_way_but_not_for_ever() {
        assert!(!retry_due(RETRY_MS - 1, UpdateState::Idle));
        assert!(retry_due(RETRY_MS, UpdateState::Idle) && retry_due(RETRY_MS, UpdateState::Failed));
        for busy in [UpdateState::Receiving, UpdateState::Ready] {
            assert!(!retry_due(RETRY_LATEST_MS - 1, busy));
            assert!(retry_due(RETRY_LATEST_MS, busy));
        }
    }

    /// A bank that takes every write.
    struct Takes(usize);

    impl RegisterBank for Takes {
        fn read(&self, _: u16, out: &mut [u16]) -> Result<(), Exception> {
            out.fill(7);
            Ok(())
        }
        fn write(&mut self, _: u16, _: &[u16]) -> Result<(), Exception> {
            self.0 += 1;
            Ok(())
        }
    }

    #[test]
    fn in_safe_mode_only_the_command_and_the_window_are_written() {
        let mut device = Takes(0);
        let mut bank = Guarded { device: &mut device, safe: true };
        let mut word = [0];
        assert_eq!((bank.read(ru::LANGUAGE.addr, &mut word), word), (Ok(()), [7]));
        for (addr, n) in [(co::CMD.addr, 1), (co::SELECTOR.addr, 2), (co::WINDOW_BASE.addr, 1)] {
            assert_eq!(bank.write(addr, &vec![0; n]), Ok(()));
        }
        let refused = Err(Exception::ServerDeviceFailure);
        for (addr, n) in [(ru::LANGUAGE.addr, 1), (co::ZONE.addr, 1), (co::UTC_TIME.addr, 2), (co::CMD.addr, 2)] {
            assert_eq!(bank.write(addr, &vec![0; n]), refused);
        }
        bank.safe = false;
        assert_eq!(bank.write(co::ZONE.addr, &[0]), Ok(()));
        assert_eq!(device.0, 4);
        assert_eq!(co::CMD.addr, ru::CMD.addr, "one place on every device");
    }
}
