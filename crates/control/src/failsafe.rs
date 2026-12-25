//! The firmware rungs of the failsafe ladder (§10.4). Levels 6 and 7 (MCU
//! dead, PSU dead) are hardware and need no code; level 3 (parent
//! unreachable) needs none either, because regulation never depended on it.

/// Levels 1 and 2: how long a zone may go without a reading.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct StalenessConfig {
    /// After this, the reading is held and the zone reported stale (5 min).
    pub hold_after_s: u32,
    /// After this, the zone runs a fixed safe duty (30 min).
    pub safe_after_s: u32,
    /// The fixed duty of level 2 (~30 %).
    pub safe_duty: f32,
}

impl StalenessConfig {
    /// 5 min, 30 min, 30 % (§10.4).
    pub const DEFAULT: StalenessConfig =
        StalenessConfig { hold_after_s: 5 * 60, safe_after_s: 30 * 60, safe_duty: 0.3 };
}

/// How far down the ladder a zone's reading is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Freshness {
    /// Regulate on the reading.
    Fresh,
    /// Level 1: regulate on the last known temperature; report stale.
    Holding,
    /// Level 2: fixed safe duty.
    Lost,
}

/// `age_s`: seconds since the last valid reading, `None` if there never was one.
pub const fn freshness(cfg: &StalenessConfig, age_s: Option<u32>) -> Freshness {
    match age_s {
        Some(a) if a < cfg.hold_after_s => Freshness::Fresh,
        Some(a) if a < cfg.safe_after_s => Freshness::Holding,
        _ => Freshness::Lost,
    }
}

/// The duty a zone runs: the regulator's, unless the reading is lost.
pub const fn zone_duty(cfg: &StalenessConfig, freshness: Freshness, regulated: f32) -> f32 {
    match freshness {
        Freshness::Lost => cfg.safe_duty,
        Freshness::Fresh | Freshness::Holding => regulated,
    }
}

/// Level 5: after boot every zone is open until the first complete poll
/// cycle, then regulation takes over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct BootGate {
    released: bool,
}

impl BootGate {
    /// Closed: every zone open.
    pub const fn new() -> BootGate {
        BootGate { released: false }
    }

    /// Call when the first valid poll cycle has completed.
    pub const fn release(&mut self) {
        self.released = true;
    }

    /// Whether regulation has taken over.
    pub const fn released(&self) -> bool {
        self.released
    }

    /// Whether the zone is to be open: always before release, then as
    /// regulation says (`regulated`).
    pub const fn want_open(&self, regulated: bool) -> bool {
        !self.released || regulated
    }
}

/// Staggered switch-on (§10.4 level 5, §6.3): actuator inrush lasts up to
/// two minutes, so at most one channel is energised per interval.
/// De-energising is never delayed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SwitchOnLimiter {
    /// The shortest time between two switch-ons, seconds.
    pub interval_s: u32,
    last_on_s: Option<u32>,
}

impl SwitchOnLimiter {
    /// One channel every ~30 s.
    pub const fn new(interval_s: u32) -> SwitchOnLimiter {
        SwitchOnLimiter { interval_s, last_on_s: None }
    }

    /// From when on, in the caller's seconds, the next channel may be
    /// switched on; `None` before the first.
    pub fn next_on_s(&self) -> Option<u32> {
        self.last_on_s.map(|t| t.wrapping_add(self.interval_s))
    }

    /// Move `actual` toward `desired` (energise states per channel). Of the
    /// channels waiting to switch on, those in `first`, bit c for channel c, go
    /// before the others, the lowest index first.
    pub fn apply(&mut self, now_s: u32, desired: &[bool], actual: &mut [bool], first: u32) {
        for (a, &d) in actual.iter_mut().zip(desired) {
            if *a && !d {
                *a = false;
            }
        }
        if self.last_on_s.is_some_and(|t| now_s.wrapping_sub(t) < self.interval_s) {
            return;
        }
        let waits = |ch: &usize| desired.get(*ch) == Some(&true) && actual.get(*ch) == Some(&false);
        if let Some(ch) = (0..actual.len()).filter(waits).min_by_key(|&ch| (ch >= 32 || first & 1 << ch == 0, ch)) {
            actual[ch] = true;
            self.last_on_s = Some(now_s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(clippy::float_cmp, reason = "the duty is passed through or replaced, never computed")]
    fn ladder_levels_1_and_2() {
        let cfg = StalenessConfig::DEFAULT;
        assert_eq!(freshness(&cfg, Some(299)), Freshness::Fresh);
        assert_eq!(freshness(&cfg, Some(300)), Freshness::Holding);
        assert_eq!(freshness(&cfg, Some(1800)), Freshness::Lost);
        assert_eq!(freshness(&cfg, None), Freshness::Lost);
        assert_eq!(zone_duty(&cfg, Freshness::Holding, 0.8), 0.8);
        assert_eq!(zone_duty(&cfg, Freshness::Lost, 0.8), 0.3);
    }

    #[test]
    fn boot_gate_opens_everything_until_released() {
        let mut g = BootGate::new();
        assert!(g.want_open(false));
        g.release();
        assert!(!g.want_open(false));
        assert!(g.want_open(true));
    }

    #[test]
    fn switch_on_is_staggered_switch_off_is_not() {
        let mut l = SwitchOnLimiter::new(30);
        let mut actual = [false; 3];
        l.apply(0, &[true, true, true], &mut actual, 0);
        assert_eq!(actual, [true, false, false]);
        assert_eq!(l.next_on_s(), Some(30));
        l.apply(29, &[true, true, true], &mut actual, 0);
        assert_eq!(actual, [true, false, false]);
        l.apply(30, &[true, true, true], &mut actual, 0);
        assert_eq!(actual, [true, true, false]);
        l.apply(31, &[false, true, true], &mut actual, 0);
        assert_eq!(actual, [false, true, false], "off at once, the next on waits");
        l.apply(60, &[false, true, true], &mut actual, 0);
        assert_eq!(actual, [false, true, true]);
    }

    #[test]
    fn the_channel_asked_first_is_switched_on_before_the_lowest() {
        let mut l = SwitchOnLimiter::new(30);
        let mut actual = [false; 3];
        l.apply(0, &[true, true, true], &mut actual, 0b100);
        assert_eq!(actual, [false, false, true]);
        l.apply(29, &[true, true, true], &mut actual, 0b10);
        assert_eq!(actual, [false, false, true], "it waits its 30 s all the same");
        l.apply(30, &[true, false, true], &mut actual, 0b10);
        assert_eq!(actual, [true, false, true], "one that is not to be on takes no turn");
        l.apply(60, &[true, true, true], &mut actual, 1 << 9);
        assert_eq!(actual, [true, true, true], "no such channel: the lowest");
    }
}
