//! When a device on trial checks whether it may confirm its new image
//! (§12.7). It confirms only while the line to its parent is quiet, as the
//! boot ROM stalls the chip meanwhile, and it looks once a second. Its
//! parent polls it once a second too: a check that falls on a poll falls on
//! the next one as well, and for a device started at the wrong moment on
//! every one until the trial is over, so that it returned to its old image
//! though nothing was wrong with the new one (bench, 17.12.2026). A check
//! due on a busy line is therefore put off until the line is quiet.

use heatbus_registers::enums::{HttpsState, WifiState};

use crate::network;

/// Whether a coordinator on trial has shown that the next image can reach
/// it, which it confirms the new one for: its parent `asked` it something,
/// or it serves the admin page on its Wi-Fi now, as `network` says. The root
/// has no parent, and a PC on that line only now and then: a release
/// uploaded from the page went back each time none asked (bench,
/// 22.12.2026). Only the root's network is ever online.
pub fn in_reach(asked: bool, network: &network::Status) -> bool {
    asked || (network.wifi == WifiState::Online && network.https == HttpsState::Serving)
}

/// The longest a check is put off: short of a second, so that checks keep
/// coming, and the watchdog is fed, on a line that is never quiet.
pub const PUT_OFF_MS: u64 = 950;

/// When the check due at `due_ms` runs, the line having been quiet long
/// enough at `quiet_ms` if nothing more comes: ask again after each byte.
pub const fn check_at(due_ms: u64, quiet_ms: u64) -> u64 {
    if quiet_ms <= due_ms {
        due_ms
    } else if quiet_ms < due_ms + PUT_OFF_MS {
        quiet_ms
    } else {
        due_ms + PUT_OFF_MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_root_nobody_asks_is_in_reach_through_its_page() {
        let network = |wifi, https| network::Status { wifi, https, ..network::Status::OFF };
        assert!(in_reach(false, &network(WifiState::Online, HttpsState::Serving)));
        assert!(!in_reach(false, &network(WifiState::Online, HttpsState::Failed)), "no page");
        assert!(!in_reach(false, &network(WifiState::Joining, HttpsState::Serving)), "no Wi-Fi");
        // One below, or a root on a cable alone.
        assert!(!in_reach(false, &network::Status::OFF));
        assert!(in_reach(true, &network::Status::OFF));
    }

    /// Whether one of `checks` checks, a second apart from `first_ms`, finds
    /// a line quiet for 200 ms that its parent keeps busy for the first
    /// `busy_ms` of every second, each run where `at` says.
    fn finds_quiet(first_ms: u64, busy_ms: u64, checks: u64, at: fn(u64, u64) -> u64) -> bool {
        // The last byte on the line up to `now`.
        let last = |now: u64| if now % 1_000 < busy_ms { now } else { now - now % 1_000 + busy_ms };
        (0..checks).any(|i| {
            let due = first_ms + i * 1_000;
            // As a main loop does: it waits, and asks again as bytes come.
            let ran = (due..due + 1_000).find(|&now| now >= at(due, last(now) + 200)).unwrap();
            ran >= last(ran) + 200
        })
    }

    #[test]
    fn a_check_finds_the_line_quiet_whatever_its_phase_to_the_polls() {
        // A hot block at 9600 baud, to a cycle with two devices of a sweep.
        for busy_ms in [40, 100, 400, 740] {
            for phase in 0..1_000 {
                assert!(finds_quiet(45_000 + phase, busy_ms, 2, check_at), "busy {busy_ms} ms, phase {phase} ms");
            }
        }
        // Never put off, as it was: the trial's last 15 checks all miss.
        assert!(!finds_quiet(45_000, 40, 15, |due, _| due));
    }

    #[test]
    fn a_line_never_quiet_puts_a_check_off_by_less_than_a_second() {
        assert_eq!(check_at(5_000, 4_000), 5_000);
        assert_eq!(check_at(5_000, 5_150), 5_150);
        assert_eq!(check_at(5_000, 9_000), 5_950);
    }
}
