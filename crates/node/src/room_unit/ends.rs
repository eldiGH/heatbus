//! The ends the ring offers for a change made at the wall (§8.7, §9.5; a
//! proposal, 31.12.2026): round moments by the clock, closer together the
//! nearer they are.
//!
//! - Every full hour for 12 hours, the first at least half an hour away;
//!   then 6:00, 12:00, 18:00 and midnight for a week; then each day's start
//!   for 31 days.
//! - The week's next change, at its place among them.
//! - Before them all, the ring turned back: in DURATION for good
//!   ([`Span::Always`]), in TIMER the hold's end now ([`Span::End`]).
//!
//! Without a clock the same steps count from now, as lengths.

use core::iter;

use heatbus_protocol::units::DeciCelsius;

use super::RoomUnit;

const HOUR_S: u32 = 3_600;
const DAY_S: u32 = 24 * HOUR_S;
/// The first full hour offered is at least this far away.
const SOONEST_S: u32 = HOUR_S / 2;
/// How far from now the full hours go, then the quarters of a day, then the
/// days. The quarters stop short of a week, so that a weekday names one day.
const HOURS_S: u32 = 12 * HOUR_S;
const QUARTERS_S: u32 = 7 * DAY_S - HOUR_S;
const DAYS_S: u32 = 31 * DAY_S;
/// Where the choice opens without a change of the week within [`HOURS_S`]:
/// the first stop this far away, so about two hours.
const OPENING_S: u32 = 3 * HOUR_S / 2;

/// How long a change lasts, as the wall chooses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Span {
    /// End the hold now (TIMER only).
    End,
    /// Keep the value for good: it becomes the baseline. DURATION only, and
    /// only where a change stays.
    Always,
    /// Hold until this moment, in seconds since 2000-01-01 00:00 local time:
    /// one of the ring's stops, which stays put however long it is shown.
    Until(u32),
    /// Hold for this many seconds: what a running hold has left, or a stop
    /// while the clock is not set.
    For(u32),
}

impl Span {
    /// In how many seconds from now it ends; `None` where it does not.
    pub fn seconds(self, unit: &RoomUnit) -> Option<u32> {
        match self {
            Span::End => Some(0),
            Span::Always => None,
            Span::Until(at) => Some(at.saturating_sub(unit.local_s().unwrap_or(at))),
            Span::For(seconds) => Some(seconds),
        }
    }
}

/// The stops for one value, at one moment.
pub(super) struct Ends {
    /// Now, by the local clock; 0 without one.
    now: u32,
    clock: bool,
    /// The week's next change.
    change: Option<u32>,
    /// Every stop is after this.
    after: u32,
}

impl Ends {
    /// The stops for holding `value`. The baseline is held only past the
    /// week's next change, as until then it applies anyway.
    pub(super) fn of(unit: &RoomUnit, value: DeciCelsius) -> Ends {
        let clock = unit.local_s();
        let now = clock.unwrap_or(0);
        let change = unit.next_change().map(|(in_s, _)| now.saturating_add(in_s));
        let after = change.filter(|_| value == unit.setpoint().baseline()).unwrap_or(now);
        Ends { now, clock: clock.is_some(), change, after }
    }

    /// Where the choice opens: at the week's next change where it is half an
    /// hour to 12 hours away, else about two hours away; for the baseline, at the first
    /// stop past the change.
    pub(super) fn opening(&self) -> Span {
        let soon = self.change.filter(|&c| c > self.after && (SOONEST_S..=HOURS_S).contains(&(c - self.now)));
        let from = if self.after > self.now { self.after } else { self.now.saturating_add(OPENING_S) };
        let stop = soon.or_else(|| self.stops().find(|&t| t >= from));
        stop.map_or(Span::For(OPENING_S), |t| self.span(t))
    }

    /// `from`, `detents` stops on: later where positive. Between two stops it
    /// moves to the next the way it is turned; before the first lies
    /// `lowest`, where there is one.
    pub(super) fn step(&self, from: Span, detents: i16, lowest: Option<Span>) -> Span {
        // To the minute, as the glass shows it: a clock corrected by a
        // second must not leave a stop that looks like the one before.
        let minute = |t: u32| t.saturating_add(30) / 60 * 60;
        let at = match from {
            Span::End | Span::Always => None,
            Span::Until(t) => Some(minute(t)),
            Span::For(seconds) => Some(minute(self.now.saturating_add(seconds))),
        };
        let count = usize::from(detents.unsigned_abs());
        if detents >= 0 {
            let later = self.stops().skip_while(|&t| at.is_some_and(|at| t <= at));
            return later.take(count).last().map_or(from, |t| self.span(t));
        }
        let earlier = at.map_or(0, |at| self.stops().take_while(|&t| t < at).count());
        let stop = match earlier.checked_sub(count) {
            Some(nth) => self.stops().nth(nth),
            None if lowest.is_some() => return lowest.unwrap_or(from),
            None => self.stops().next().filter(|_| earlier > 0),
        };
        stop.map_or(from, |t| self.span(t))
    }

    const fn span(&self, at: u32) -> Span {
        if self.clock { Span::Until(at) } else { Span::For(at) }
    }

    /// Every stop, in order: about sixty.
    fn stops(&self) -> impl Iterator<Item = u32> {
        iter::successors(self.next(self.after), |&t| self.next(t))
    }

    /// The first stop after `t`.
    fn next(&self, t: u32) -> Option<u32> {
        let first = |step: u32, after: u32, within: u32| {
            (after / step + 1).checked_mul(step).filter(|&s| s <= self.now.saturating_add(within))
        };
        let round = first(HOUR_S, t.max(self.now.saturating_add(SOONEST_S - 1)), HOURS_S)
            .or_else(|| first(DAY_S / 4, t, QUARTERS_S))
            .or_else(|| first(DAY_S, t, DAYS_S));
        [round, self.change.filter(|&c| c > t)].into_iter().flatten().min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 14:47:20 on day 100.
    const NOW: u32 = 100 * DAY_S + 14 * HOUR_S + 47 * 60 + 20;

    const fn ends(change: Option<u32>) -> Ends {
        Ends { now: NOW, clock: true, change, after: NOW }
    }

    /// `day` days on, at `hour`:`minute`.
    const fn at(day: u32, hour: u32, minute: u32) -> u32 {
        (100 + day) * DAY_S + hour * HOUR_S + minute * 60
    }

    #[test]
    fn the_stops_are_hours_then_quarters_of_a_day_then_days() {
        let stops: Vec<u32> = ends(None).stops().collect();
        assert_eq!(stops[..3], [at(0, 16, 0), at(0, 17, 0), at(0, 18, 0)], "15:00 is too near");
        assert_eq!(stops[10..14], [at(1, 2, 0), at(1, 6, 0), at(1, 12, 0), at(1, 18, 0)]);
        assert_eq!(stops[14], at(2, 0, 0));
        let week = stops.iter().position(|&t| t == at(7, 12, 0)).unwrap();
        assert_eq!(stops[week + 1..week + 3], [at(8, 0, 0), at(9, 0, 0)], "past a week, whole days");
        assert_eq!(*stops.last().unwrap(), at(31, 0, 0));
        assert!(stops.is_sorted_by(|a, b| a < b));
        assert_eq!(stops.len(), 11 + 26 + 24);
    }

    #[test]
    fn the_weeks_next_change_is_a_stop_at_its_place() {
        let change = at(0, 16, 30);
        let stops: Vec<u32> = ends(Some(change)).stops().take(3).collect();
        assert_eq!(stops, [at(0, 16, 0), change, at(0, 17, 0)]);
        let near = at(0, 15, 0);
        assert_eq!(ends(Some(near)).stops().next(), Some(near), "however near");
        assert_eq!(ends(Some(at(0, 22, 0))).stops().count(), 61, "once, where it is a full hour");
    }

    #[test]
    fn it_opens_at_the_next_change_or_about_two_hours_away() {
        assert_eq!(ends(Some(at(0, 22, 0))).opening(), Span::Until(at(0, 22, 0)));
        assert_eq!(ends(Some(at(3, 6, 0))).opening(), Span::Until(at(0, 17, 0)), "a change days away");
        assert_eq!(ends(None).opening(), Span::Until(at(0, 17, 0)));
        assert_eq!(ends(Some(at(0, 15, 0))).opening(), Span::Until(at(0, 17, 0)), "a change 13 minutes away");
        assert_eq!(ends(Some(NOW + SOONEST_S)).opening(), Span::Until(NOW + SOONEST_S));
        let baseline = Ends { after: at(0, 22, 0), ..ends(Some(at(0, 22, 0))) };
        assert_eq!(baseline.opening(), Span::Until(at(0, 23, 0)), "past the change");
        assert_eq!(Ends { now: 0, clock: false, change: None, after: 0 }.opening(), Span::For(2 * HOUR_S));
    }

    #[test]
    fn the_ring_steps_through_them() {
        let (e, until) = (ends(None), |d, h, m| Span::Until(at(d, h, m)));
        let always = Some(Span::Always);
        assert_eq!(e.step(Span::Always, 1, always), until(0, 16, 0));
        assert_eq!(e.step(until(0, 16, 0), -1, always), Span::Always, "turned back, for good again");
        assert_eq!(e.step(until(0, 18, 0), -2, always), until(0, 16, 0));
        assert_eq!(e.step(Span::Always, -3, always), Span::Always);
        assert_eq!(e.step(until(0, 17, 0), 200, always), until(31, 0, 0), "stops at the last");
        assert_eq!(e.step(until(31, 0, 0), 1, always), until(31, 0, 0));
        // Between two stops, and within half a minute of one.
        let left = |t: u32| Span::For(t - NOW);
        assert_eq!(e.step(left(at(0, 17, 20)), 1, None), until(0, 18, 0));
        assert_eq!(e.step(left(at(0, 17, 20)), -1, None), until(0, 17, 0));
        assert_eq!(e.step(left(at(0, 17, 0) - 1), 1, None), until(0, 18, 0), "17:00 to the eye");
        assert_eq!(e.step(left(at(0, 17, 0) + 1), -1, None), until(0, 16, 0));
        // Nothing below the first stop.
        assert_eq!(e.step(until(0, 18, 0), -30, None), until(0, 16, 0));
        assert_eq!(e.step(left(at(0, 15, 0)), -1, None), left(at(0, 15, 0)), "sooner than any stop: kept");
        assert_eq!(e.step(left(at(0, 15, 0)), -1, Some(Span::End)), Span::End);
        assert_eq!(e.step(Span::For(60 * DAY_S), 1, None), Span::For(60 * DAY_S), "later than any: kept");
        assert_eq!(e.step(Span::For(60 * DAY_S), -1, None), until(31, 0, 0));
    }

    #[test]
    fn a_clock_at_its_end_overflows_nothing() {
        let late = Ends { now: u32::MAX - 60, clock: true, change: Some(u32::MAX), after: u32::MAX - 60 };
        assert_eq!(late.stops().collect::<Vec<_>>(), [u32::MAX]);
        assert_eq!(late.step(Span::For(u32::MAX), 5, None), Span::Until(u32::MAX));
    }
}
