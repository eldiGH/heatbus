//! Another Wi-Fi network tried from the admin page (§4.9; a proposal,
//! 21.12.2026). A wrong one would shut the page out for good, with nothing
//! but a cable to the bus to set it right, so the root keeps the new one
//! only once someone reached the page over it:
//!
//! 1. the page asks ([`Trial::ask`]); the root stays where it is for
//!    [`ANSWER_MS`], so that its answer still reaches the page;
//! 2. it joins the new network, and keeps the old one in its settings: a
//!    restart, or a power cut, brings that back;
//! 3. a logged-in page's feed, over a connection that began after the root
//!    was on the new network, keeps it ([`Trial::reached`]): only then is
//!    it stored;
//! 4. after [`JOIN_TRIES`] failed joins, or [`TRIAL_MS`] without such a
//!    page, the root goes back to the old one, and says why
//!    ([`Trial::last`]).
//!
//! Setting the network over the bus ends a trial: that write counts.
//!
//! **The platform's contract:** the task that joins asks for the network
//! with [`Trial::step`] before each try and at least every second while
//! joined (a search for the networks around holds it for some seconds: a
//! trial then ends that much later), and tells of each failed join and, while it has an address, of
//! the network it is on, each with the network it means: what it tells of
//! another than the one on trial counts for nothing.

use super::{SSID_BYTES, Wifi};
use crate::text::Text;
use heatbus_registers::enums::WifiState;

/// How long the root stays on the old network after it was asked, ms.
pub const ANSWER_MS: u64 = 2_000;
/// How long a page has to reach the root over the new network, ms since it
/// left the old one: time to join it with a phone, accept the certificate
/// at a new address and log in.
pub const TRIAL_MS: u64 = 5 * 60_000;
/// Failed joins before the root goes back without waiting for the rest of
/// [`TRIAL_MS`]: more than one, since a right password is sometimes
/// refused.
pub const JOIN_TRIES: u8 = 2;

/// How a trial ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Outcome {
    /// A page reached the root over it: it is the root's network now.
    Kept,
    /// No network of that name was found.
    NotFound,
    /// It did not take the password.
    WrongPassword,
    /// It could not be joined.
    Failed,
    /// It was joined, but gave no address.
    NoAddress,
    /// The root was on it, but no logged-in page reached it there.
    NotReached,
}

impl Outcome {
    /// Its name on the feed.
    pub const fn name(self) -> &'static str {
        match self {
            Outcome::Kept => "kept",
            Outcome::NotFound => "not_found",
            Outcome::WrongPassword => "wrong_password",
            Outcome::Failed => "failed",
            Outcome::NoAddress => "no_address",
            Outcome::NotReached => "not_reached",
        }
    }
}

/// A network on trial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Running {
    wifi: Wifi,
    /// When the root leaves the old network for it.
    begins_ms: u64,
    /// Since when the root has an address on it.
    online_ms: Option<u64>,
    failed: u8,
}

/// The network on trial, if any, and how the last trial ended. In RAM only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trial {
    running: Option<Running>,
    last: Option<(Text<SSID_BYTES>, Outcome)>,
    /// When the root last left one network for another in a trial.
    moved_ms: Option<u64>,
}

impl Trial {
    /// None, and none before.
    pub const NONE: Trial = Trial { running: None, last: None, moved_ms: None };

    /// Try `wifi`, asked for at `now_ms`; it replaces one on trial.
    pub const fn ask(&mut self, wifi: Wifi, now_ms: u64) {
        let running = Running { wifi, begins_ms: now_ms + ANSWER_MS, online_ms: None, failed: 0 };
        (self.running, self.last) = (Some(running), None);
    }

    /// End a trial without a word: the network was set over the bus.
    pub const fn cancel(&mut self) {
        self.running = None;
    }

    /// The network to be on at `now_ms`, `set` the one in the settings; ends
    /// a trial whose time is up.
    pub fn step(&mut self, set: Option<Wifi>, now_ms: u64) -> Option<Wifi> {
        let Some(running) = self.running.filter(|r| r.begins_ms <= now_ms) else { return set };
        if self.moved_ms.is_none_or(|at| at < running.begins_ms) {
            self.moved_ms = Some(now_ms);
        }
        if now_ms - running.begins_ms < TRIAL_MS {
            return Some(running.wifi);
        }
        self.back(if running.online_ms.is_some() { Outcome::NotReached } else { Outcome::NoAddress }, now_ms);
        set
    }

    /// Whether a network is on trial, asked for or already left for.
    pub const fn running(&self) -> bool {
        self.running.is_some()
    }

    /// The trial of `wifi`, begun by `now_ms`.
    fn of(&mut self, wifi: &Wifi, now_ms: u64) -> Option<&mut Running> {
        self.running.as_mut().filter(|r| r.wifi == *wifi && r.begins_ms <= now_ms)
    }

    /// The root has an address on `wifi`.
    pub fn online(&mut self, wifi: &Wifi, now_ms: u64) {
        if let Some(running) = self.of(wifi, now_ms) {
            running.online_ms.get_or_insert(now_ms);
        }
    }

    /// A join of `wifi` failed, `why` as `wifi_state` shows it.
    pub fn join_failed(&mut self, wifi: &Wifi, why: WifiState, now_ms: u64) {
        let Some(running) = self.of(wifi, now_ms).filter(|r| r.online_ms.is_none()) else { return };
        running.failed += 1;
        if running.failed >= JOIN_TRIES {
            let outcome = match why {
                WifiState::NotFound => Outcome::NotFound,
                WifiState::WrongPassword => Outcome::WrongPassword,
                _ => Outcome::Failed,
            };
            self.back(outcome, now_ms);
        }
    }

    /// A logged-in page opened its feed over a connection that began at
    /// `since_ms`: the network to keep, where the root was on the one on
    /// trial by then.
    pub fn reached(&mut self, since_ms: u64) -> Option<Wifi> {
        let running = self.running.filter(|r| r.online_ms.is_some_and(|at| at <= since_ms))?;
        (self.running, self.last) = (None, Some((running.wifi.ssid, Outcome::Kept)));
        Some(running.wifi)
    }

    /// Whether the root has changed networks in a trial since `since_ms`,
    /// or only since learnt that it is on the new one: a connection from
    /// before then is cut off, or could not keep the network
    /// ([`Trial::reached`]), and its page is to open another.
    pub fn moved_since(&self, since_ms: u64) -> bool {
        let online_ms = self.running.as_ref().and_then(|r| r.online_ms);
        [self.moved_ms, online_ms].into_iter().flatten().any(|at| at > since_ms)
    }

    /// The last trial's network, by name, and how it ended.
    pub const fn last(&self) -> Option<(&Text<SSID_BYTES>, Outcome)> {
        match &self.last {
            Some((ssid, outcome)) => Some((ssid, *outcome)),
            None => None,
        }
    }

    /// Back to the network in the settings.
    const fn back(&mut self, outcome: Outcome, now_ms: u64) {
        if let Some(running) = self.running.take() {
            (self.last, self.moved_ms) = (Some((running.wifi.ssid, outcome)), Some(now_ms));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wifi(ssid: &str) -> Wifi {
        Wifi { ssid: Text::of(ssid).unwrap(), password: Text::of("correct horse").unwrap() }
    }

    /// A trial of "new" asked at 1 s, the root on it since 10 s.
    fn on_new() -> Trial {
        let mut t = Trial::NONE;
        t.ask(wifi("new"), 1_000);
        assert_eq!(t.step(Some(wifi("old")), 3_000), Some(wifi("new")));
        t.online(&wifi("new"), 10_000);
        t
    }

    fn outcome(t: &Trial) -> Option<Outcome> {
        t.last().map(|(ssid, outcome)| {
            assert_eq!(ssid.as_str(), "new");
            outcome
        })
    }

    #[test]
    fn the_root_leaves_once_its_answer_is_out() {
        let (old, new) = (Some(wifi("old")), Some(wifi("new")));
        let mut t = Trial::NONE;
        assert_eq!(t.step(old, 0), old);
        t.ask(wifi("new"), 1_000);
        assert_eq!(t.step(old, 2_999), old);
        assert!(!t.moved_since(0) && t.running());
        assert_eq!(t.step(old, 3_000), new);
        assert!(t.moved_since(2_999) && !t.moved_since(3_000));
        assert_eq!(t.step(old, 4_000), new);
        assert!(!t.moved_since(3_500), "it moved once");
    }

    #[test]
    fn a_page_over_the_new_network_keeps_it() {
        let mut t = on_new();
        assert_eq!(t.reached(9_999), None, "a connection from before the root was on it");
        assert_eq!(t.reached(10_000), Some(wifi("new")));
        assert_eq!((outcome(&t), t.running()), (Some(Outcome::Kept), false));
        assert_eq!(t.reached(20_000), None, "kept once");
        // Now in the settings: nothing moves.
        assert_eq!(t.step(Some(wifi("new")), 400_000), Some(wifi("new")));
        assert!(!t.moved_since(3_000));
    }

    /// The address comes a moment before the platform tells of it: a
    /// connection from in between is cut off, so that the page's next one
    /// keeps the network.
    #[test]
    fn a_connection_from_before_the_root_knew_of_its_address_is_cut_off() {
        let mut t = Trial::NONE;
        t.ask(wifi("new"), 1_000);
        t.step(Some(wifi("old")), 3_000);
        assert_eq!(t.reached(9_500), None);
        assert!(!t.moved_since(9_500), "not known yet");
        t.online(&wifi("new"), 10_000);
        assert!(t.moved_since(9_500) && !t.moved_since(10_000));
        assert_eq!(t.reached(10_000), Some(wifi("new")));
    }

    #[test]
    fn a_page_still_on_the_old_network_keeps_nothing() {
        let mut t = Trial::NONE;
        t.ask(wifi("new"), 1_000);
        t.online(&wifi("old"), 1_500);
        assert_eq!(t.reached(1_600), None);
        // Told late of the old one, after the trial began.
        t.step(Some(wifi("old")), 3_000);
        t.online(&wifi("old"), 3_001);
        assert_eq!(t.reached(3_100), None);
    }

    #[test]
    fn nobody_there_in_time_and_the_old_one_is_back() {
        let old = Some(wifi("old"));
        let mut t = on_new();
        assert_eq!(t.step(old, 3_000 + TRIAL_MS - 1), Some(wifi("new")));
        assert_eq!(t.step(old, 3_000 + TRIAL_MS), old);
        assert_eq!(outcome(&t), Some(Outcome::NotReached));
        assert!(t.moved_since(3_000 + TRIAL_MS - 1));
        assert_eq!(t.reached(400_000), None, "too late");
        // Joined, but with no address.
        let mut t = Trial::NONE;
        t.ask(wifi("new"), 0);
        assert_eq!(t.step(old, ANSWER_MS + TRIAL_MS), old);
        assert_eq!(outcome(&t), Some(Outcome::NoAddress));
    }

    #[test]
    fn a_network_that_cannot_be_joined_is_given_up_early() {
        for (why, told) in [
            (WifiState::WrongPassword, Outcome::WrongPassword),
            (WifiState::NotFound, Outcome::NotFound),
            (WifiState::Failed, Outcome::Failed),
        ] {
            let old = Some(wifi("old"));
            let mut t = Trial::NONE;
            t.ask(wifi("new"), 0);
            t.step(old, 2_000);
            t.join_failed(&wifi("old"), why, 2_100);
            t.join_failed(&wifi("new"), why, 5_000);
            assert_eq!(t.step(old, 6_000), Some(wifi("new")), "tried again");
            t.join_failed(&wifi("new"), why, 40_000);
            assert_eq!((t.step(old, 40_000), outcome(&t)), (old, Some(told)));
        }
    }

    #[test]
    fn a_link_lost_after_the_join_has_the_rest_of_the_time() {
        let mut t = on_new();
        for at in [20_000, 50_000, 80_000] {
            t.join_failed(&wifi("new"), WifiState::Failed, at);
        }
        assert_eq!(t.step(None, 90_000), Some(wifi("new")));
        t.online(&wifi("new"), 100_000);
        assert_eq!(t.reached(110_000), Some(wifi("new")));
    }

    #[test]
    fn another_ask_begins_anew() {
        let mut t = on_new();
        t.ask(wifi("third"), 20_000);
        assert_eq!(t.reached(20_500), None, "the one before is given up");
        assert_eq!(t.step(None, 22_000), Some(wifi("third")));
        assert!(t.moved_since(21_000), "it moved again");
    }
}
