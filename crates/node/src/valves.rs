//! The zones' valves across boards (§6.2, §10.1; proposals, 19.12.2026): a
//! zone is regulated by the coordinator with its room unit's port, and its
//! loops are opened and closed by the coordinator with its actuators'
//! channels (`zone_board`), which may be another.
//!
//! What a coordinator knows of a zone's loops, best first:
//! 1. its own regulation;
//! 2. the zone state of a child below which the zone is regulated;
//! 3. what its parent gave ([`Told`], `above_zones_0` to `above_open_2`),
//!    while under [`HOLD_MS`] old ([`Above`]).
//!
//! Where none of them knows the zone, its channels are open
//! ([`crate::outputs`]). A coordinator passes on to each child, for every
//! zone whose actuators are on that child or below it, what it knows of the
//! zone from anywhere but that child, so a zone's state reaches its board
//! however far apart the two are. What the parent gave is never shown in
//! this coordinator's own zone state, which goes up: a state cannot come
//! back round to where it came from.

use heatbus_protocol::Exception;
use heatbus_registers::coordinator as co;
use heatbus_registers::enums::Valve;
use heatbus_registers::na;

use crate::config::ZONES;

/// How long what the parent gave holds: past it, the zones are as if it
/// gave none, and their channels open. Three of the parent's
/// [`crate::poll::child::VALVES_REFRESH_MS`].
pub const HOLD_MS: u64 = 60_000;

/// The registers the parent writes, in one request: the zones it gives,
/// then those of them open, 16 zones a register.
pub const WORDS: usize = 6;

/// A register's zones.
const PER_WORD: usize = 16;

const _: () = assert!(ZONES == WORDS / 2 * PER_WORD, "three registers hold every zone");
const _: () = assert!(
    co::ABOVE_ZONES_1.addr == co::ABOVE_ZONES_0.addr + 1
        && co::ABOVE_ZONES_2.addr == co::ABOVE_ZONES_0.addr + 2
        && co::ABOVE_OPEN_0.addr == co::ABOVE_ZONES_0.addr + 3
        && co::ABOVE_OPEN_1.addr == co::ABOVE_ZONES_0.addr + 4
        && co::ABOVE_OPEN_2.addr == co::ABOVE_ZONES_0.addr + 5
        && co::ABOVE_AGE.addr == co::ABOVE_ZONES_0.addr + 6,
    "the zones, then those open, then the age, one after the other"
);

/// The first of the registers the parent writes.
pub const FIRST: u16 = co::ABOVE_ZONES_0.addr;

/// What a write request of `values` from `start` gives, where it touches
/// the registers the parent writes: written alone, all six in one request,
/// and none open that is not given, else 03. `None` for a write elsewhere.
pub fn written(start: u16, values: &[u16]) -> Option<Result<Told, Exception>> {
    let end = u32::from(start) + u32::try_from(values.len()).unwrap_or(u32::MAX);
    let words = u32::try_from(WORDS).unwrap_or(u32::MAX);
    if end <= u32::from(FIRST) || u32::from(start) >= u32::from(FIRST) + words {
        return None;
    }
    let told = <[u16; WORDS]>::try_from(values).ok().filter(|_| start == FIRST).and_then(Told::from_words);
    Some(told.ok_or(Exception::IllegalDataValue))
}

/// `addr`'s offset from [`FIRST`], where it is one of the registers the
/// parent writes.
fn offset(addr: u16) -> Option<usize> {
    let n = usize::from(addr.checked_sub(FIRST)?);
    (n < WORDS).then_some(n)
}

/// Which zones' loops one coordinator knows to be open or closed, as a
/// parent gives them to a child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Told {
    /// The zones known, bit k for zone k.
    zones: u64,
    /// Of them, those open.
    open: u64,
}

impl Told {
    /// No zone known.
    pub const NONE: Told = Told { zones: 0, open: 0 };

    /// Zone `k`'s loops as told: `None` where it is not.
    pub const fn valve(&self, k: usize) -> Option<Valve> {
        if k >= ZONES || self.zones & 1 << k == 0 {
            None
        } else if self.open & 1 << k != 0 {
            Some(Valve::Open)
        } else {
            Some(Valve::Closed)
        }
    }

    /// With zone `k`, as `valve` says: open unless it is closed.
    #[must_use]
    pub const fn with(self, k: usize, valve: Valve) -> Told {
        if k >= ZONES {
            return self;
        }
        let open = match valve {
            Valve::Closed => self.open & !(1 << k),
            Valve::Open | Valve::KeptOpen => self.open | 1 << k,
        };
        Told { zones: self.zones | 1 << k, open }
    }

    /// The registers, as the parent writes them: `above_zones_0` to
    /// `above_zones_2`, then `above_open_0` to `above_open_2`.
    pub fn words(&self) -> [u16; WORDS] {
        let third = WORDS / 2;
        core::array::from_fn(|i| {
            let (bits, word) = if i < third { (self.zones, i) } else { (self.open, i - third) };
            let [_, _, _, _, _, _, hi, lo] = (bits >> (word * PER_WORD)).to_be_bytes();
            u16::from_be_bytes([hi, lo])
        })
    }

    /// Of the registers, if every zone open is one known (else 03).
    pub fn from_words(words: [u16; WORDS]) -> Option<Told> {
        let third = WORDS / 2;
        let bits = |from: usize| {
            words[from..from + third]
                .iter()
                .enumerate()
                .fold(0u64, |bits, (i, &w)| bits | u64::from(w) << (i * PER_WORD))
        };
        let (zones, open) = (bits(0), bits(third));
        (open & !zones == 0).then_some(Told { zones, open })
    }
}

/// What the parent last gave, and when.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Above {
    told: Told,
    /// When it gave it, the platform's ms; `None` before it first did.
    at_ms: Option<u64>,
}

impl Above {
    /// Nothing given since boot. Not stored: a coordinator that restarts
    /// waits for its parent's next write, its channels open until then.
    pub const NONE: Above = Above { told: Told::NONE, at_ms: None };

    /// The parent gives `told` at `now_ms`.
    pub const fn give(&mut self, told: Told, now_ms: u64) {
        (self.told, self.at_ms) = (told, Some(now_ms));
    }

    /// What holds at `now_ms`: what the parent gave, under [`HOLD_MS`] ago.
    pub fn told(&self, now_ms: u64) -> Told {
        if self.age_ms(now_ms).is_some() { self.told } else { Told::NONE }
    }

    /// How long ago the parent gave what holds.
    fn age_ms(&self, now_ms: u64) -> Option<u64> {
        self.at_ms.map(|at| now_ms.saturating_sub(at)).filter(|&age| age < HOLD_MS)
    }

    /// Register `addr` of 0x04F8–0x04FE; `None` for any other.
    pub fn word(&self, addr: u16, now_ms: u64) -> Option<u16> {
        if addr == co::ABOVE_AGE.addr {
            let age_s = |ms: u64| u16::try_from(ms / 1_000).unwrap_or(u16::MAX).min(na::U16 - 1);
            return Some(self.age_ms(now_ms).map_or(na::U16, age_s));
        }
        offset(addr).map(|i| self.told(now_ms).words()[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registers_carry_each_zone_and_refuse_one_open_but_not_given() {
        let told = Told::NONE.with(0, Valve::Open).with(17, Valve::Closed).with(47, Valve::KeptOpen);
        let words = told.words();
        assert_eq!(words, [0b1, 0b10, 0x8000, 0b1, 0, 0x8000]);
        assert_eq!(Told::from_words(words), Some(told));
        assert_eq!(
            [told.valve(0), told.valve(17), told.valve(47)],
            [Some(Valve::Open), Some(Valve::Closed), Some(Valve::Open)]
        );
        assert_eq!([told.valve(1), told.valve(ZONES)], [None, None], "not given, or no such zone");
        assert_eq!(Told::from_words([0, 0, 0, 0b1, 0, 0]), None, "zone 0 open, but not given");
        assert_eq!(Told::NONE.with(ZONES, Valve::Open), Told::NONE);
    }

    #[test]
    fn what_the_parent_gave_holds_for_a_minute() {
        let mut above = Above::NONE;
        assert_eq!(above.word(co::ABOVE_AGE.addr, 0), Some(na::U16));
        let told = Told::NONE.with(3, Valve::Closed);
        above.give(told, 1_000);
        assert_eq!(above.told(1_000 + HOLD_MS - 1), told);
        assert_eq!(above.word(co::ABOVE_AGE.addr, 6_500), Some(5));
        assert_eq!(above.word(FIRST, 6_500), Some(0b1000));
        assert_eq!(above.told(1_000 + HOLD_MS), Told::NONE, "past it, as if none were given");
        assert_eq!(above.word(FIRST, 1_000 + HOLD_MS), Some(0));
        assert_eq!(above.word(co::ABOVE_AGE.addr, 1_000 + HOLD_MS), Some(na::U16));
        assert_eq!(above.word(co::ABOVE_AGE.addr + 1, 0), None);
    }

    #[test]
    fn a_write_gives_all_six_alone_or_nothing() {
        let told = Told::NONE.with(0, Valve::Open);
        assert_eq!(written(FIRST, &told.words()), Some(Ok(told)));
        assert_eq!(written(FIRST - 2, &[0, 0]), None, "elsewhere");
        assert_eq!(written(co::ABOVE_AGE.addr, &[0]), None, "not written, so not here");
        let refused = Some(Err(Exception::IllegalDataValue));
        assert_eq!(written(FIRST - 1, &[0; WORDS + 1]), refused, "with another");
        assert_eq!(written(FIRST, &[0; WORDS - 1]), refused, "five of six");
        assert_eq!(written(FIRST + 1, &[0; WORDS]), refused);
        assert_eq!(written(FIRST, &[0, 0, 0, 1, 0, 0]), refused, "open, but not given");
    }
}
