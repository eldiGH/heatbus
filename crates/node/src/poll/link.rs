//! The health of one master's link to one device, the same for every kind
//! of port (§4.6, §12.4, §13.8): the retry of a failed request, failed
//! polls, staleness and removal, and the counters.
//!
//! # Contract
//!
//! The poller calls [`Link::start_cycle`] as a cycle begins; for each reply
//! either [`Link::answered`] or [`Link::problem`] and then [`Link::failed`];
//! [`Link::completed`] once a poll has all its replies;
//! [`Link::next_request`] as it goes over to another request, never for a
//! retry, which would then be retried for ever; and [`Link::online`] for
//! each good read of the device's block, the one that ends staleness.

use super::{Counters, Event, Problem, REMOVE_AFTER_MS, RETRIES, STALE_AFTER, bump};

/// What to do after a request failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Next {
    /// Send it again at once: a retry, counted.
    Retry,
    /// Give up on this cycle, a failed poll. The device turned stale, or was
    /// removed, if an event says so: then the poller drops what it no
    /// longer trusts.
    GiveUp(Option<Event>),
}

/// One link's health.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Link {
    /// Retries of the request under way.
    attempt: u8,
    failed_in_row: u8,
    stale_since_ms: Option<u64>,
    /// Reported online and not removed since.
    online: bool,
    pub(crate) counters: Counters,
    last_problem: Option<Problem>,
}

impl Link {
    /// A device not seen yet.
    pub(crate) const NEW: Link = Link {
        attempt: 0,
        failed_in_row: 0,
        stale_since_ms: None,
        online: false,
        counters: Counters::ZERO,
        last_problem: None,
    };

    /// A cycle begins: a poll, counted.
    pub(crate) const fn start_cycle(&mut self) {
        bump(&mut self.counters.polls);
        self.attempt = 0;
    }

    /// The next request is another, with retries of its own.
    pub(crate) const fn next_request(&mut self) {
        self.attempt = 0;
    }

    /// The request got a good reply.
    pub(crate) const fn answered(&mut self) {
        self.last_problem = None;
    }

    /// Everything the poll asked for was answered: it did not fail.
    pub(crate) const fn completed(&mut self) {
        self.failed_in_row = 0;
    }

    /// The request got no good reply: counted.
    pub(crate) const fn problem(&mut self, problem: Problem) {
        self.last_problem = Some(problem);
        let c = &mut self.counters;
        bump(match problem {
            Problem::Timeout => &mut c.timeouts,
            Problem::Crc => &mut c.crc_errors,
            Problem::Malformed => &mut c.malformed,
            Problem::Exception(_) => &mut c.exceptions,
            Problem::Mismatch => &mut c.mismatches,
        });
    }

    /// After [`Self::problem`]: retry, or give up on the cycle.
    pub(crate) const fn failed(&mut self, now_ms: u64) -> Next {
        if self.attempt < RETRIES {
            self.attempt += 1;
            bump(&mut self.counters.retries);
            return Next::Retry;
        }
        bump(&mut self.counters.failed_polls);
        self.failed_in_row = self.failed_in_row.saturating_add(1);
        Next::GiveUp(match self.stale_since_ms {
            None if self.online && self.failed_in_row >= STALE_AFTER => {
                self.stale_since_ms = Some(now_ms);
                Some(Event::Stale)
            }
            Some(since) if now_ms - since >= REMOVE_AFTER_MS => {
                self.stale_since_ms = None;
                self.online = false;
                Some(Event::Removed)
            }
            _ => None,
        })
    }

    /// A good read of the device's block: online, and no longer stale.
    /// [`Event::Online`] the first time, and after staleness or removal.
    pub(crate) const fn online(&mut self) -> Option<Event> {
        let event = if !self.online || self.stale_since_ms.is_some() { Some(Event::Online) } else { None };
        self.online = true;
        self.stale_since_ms = None;
        event
    }

    /// The device cannot be used: neither online nor stale.
    pub(crate) const fn forget(&mut self) {
        self.online = false;
        self.stale_since_ms = None;
    }

    /// Whether [`STALE_AFTER`] polls in a row failed, and no good read of
    /// the block came since.
    pub(crate) const fn is_stale(&self) -> bool {
        self.stale_since_ms.is_some()
    }

    /// Whether the last poll failed, and none was completed since.
    pub(crate) const fn is_failing(&self) -> bool {
        self.failed_in_row > 0
    }

    /// Whether the device does not answer: [`STALE_AFTER`] polls in a row
    /// failed, whether it was ever seen or not, or it is stale.
    pub(crate) const fn is_unreachable(&self) -> bool {
        self.failed_in_row >= STALE_AFTER || self.stale_since_ms.is_some()
    }

    /// What went wrong with the last request; `None` if its reply was good.
    pub(crate) const fn last_problem(&self) -> Option<Problem> {
        self.last_problem
    }
}
