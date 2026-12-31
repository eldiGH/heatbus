//! Setpoint authority and policy (§9): a baseline set by HA or the schedule,
//! an optional expiring hold, both clamped to the room's limits. The
//! effective setpoint is the hold while it lasts, else the baseline.
//!
//! A room has two ranges (§8.7; owner, 26.12.2026): its limits bound
//! everything, whoever sets it, and the wall's range, inside them, is what
//! a hand can set at the room unit. So a value from elsewhere may lie
//! outside the wall's range; it stands as it is, and a hand moves it only
//! into the range ([`Policy::turned`]).

use core::fmt;

use crate::DeciCelsius;

/// Lowest value any setpoint or policy limit may take.
pub const ABS_MIN: DeciCelsius = DeciCelsius(50);
/// Highest value any setpoint or policy limit may take.
pub const ABS_MAX: DeciCelsius = DeciCelsius(300);

/// Per-zone policy (§9.3, §9.4), held in NVM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Policy {
    /// The lowest setpoint the zone takes, from the wall or from elsewhere.
    pub min: DeciCelsius,
    /// The highest setpoint the zone takes.
    pub max: DeciCelsius,
    /// What a change confirmed at the knob does, and a change the bus
    /// writes through the knob's path: 0, it stays; else it goes back after
    /// this long, or at the week's next change where that is sooner
    /// ([`Policy::goes_back_s`]).
    pub override_duration_s: u16,
    /// The lowest setpoint a hand can set at the room unit; `None` for as
    /// low as [`Policy::min`]. In effect as [`Policy::wall`] has it.
    pub wall_min: Option<DeciCelsius>,
    /// The highest, as [`Policy::wall_min`].
    pub wall_max: Option<DeciCelsius>,
}

/// Why a policy is not valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PolicyError {
    /// A limit outside [`ABS_MIN`]..=[`ABS_MAX`].
    OutOfRange,
    /// min > max.
    Inverted,
    /// The wall's range inverted: `wall_min` > `wall_max`.
    WallInverted,
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PolicyError::OutOfRange => write!(f, "a limit outside {ABS_MIN}–{ABS_MAX}"),
            PolicyError::Inverted => f.write_str("the minimum is above the maximum"),
            PolicyError::WallInverted => f.write_str("the wall's minimum is above its maximum"),
        }
    }
}

impl core::error::Error for PolicyError {}

impl Policy {
    /// Safe defaults (§12.3): 5–30 °C, at the wall too, where a change
    /// stays.
    pub const DEFAULT: Policy =
        Policy { min: ABS_MIN, max: ABS_MAX, override_duration_s: 0, wall_min: None, wall_max: None };

    /// A validated policy whose wall's range is its limits.
    pub fn new(min: DeciCelsius, max: DeciCelsius, override_duration_s: u16) -> Result<Policy, PolicyError> {
        let p = Policy { min, max, override_duration_s, ..Policy::DEFAULT };
        p.validate().map(|()| p)
    }

    /// Whether every limit lies in the absolute range, and each pair is in
    /// order. The wall's range may lie outside the room's limits:
    /// [`Policy::wall`] brings it inside.
    pub fn validate(&self) -> Result<(), PolicyError> {
        let in_abs = |v: DeciCelsius| (ABS_MIN..=ABS_MAX).contains(&v);
        if ![Some(self.min), Some(self.max), self.wall_min, self.wall_max].into_iter().flatten().all(in_abs) {
            Err(PolicyError::OutOfRange)
        } else if self.min > self.max {
            Err(PolicyError::Inverted)
        } else if self.wall_min.zip(self.wall_max).is_some_and(|(min, max)| min > max) {
            Err(PolicyError::WallInverted)
        } else {
            Ok(())
        }
    }

    /// The wall's range in effect, its lowest and highest setpoint: what
    /// was set, inside the room's limits, and those where nothing was.
    pub fn wall(&self) -> (DeciCelsius, DeciCelsius) {
        let inside = |v: Option<DeciCelsius>, else_: DeciCelsius| v.map_or(else_, |v| self.clamp(v).0);
        (inside(self.wall_min, self.min), inside(self.wall_max, self.max))
    }

    /// `v` limited to the wall's range, and which end stopped it, if one
    /// did.
    pub fn clamp_wall(&self, v: DeciCelsius) -> (DeciCelsius, Option<Limit>) {
        limited(v, self.wall())
    }

    /// `from`, the setpoint as it stands, turned at the wall by `by`: into
    /// the wall's range where that is the way there, and no further out
    /// where `from` lies outside it already (§8.7: shown as it is, and
    /// moved only into the range).
    #[must_use]
    pub fn turned(&self, from: DeciCelsius, by: DeciCelsius) -> DeciCelsius {
        let (low, high) = self.wall();
        let outward = (from < low && by.0 <= 0) || (from > high && by.0 >= 0);
        if outward { from } else { self.clamp_wall(DeciCelsius(from.0.saturating_add(by.0))).0 }
    }

    /// How long a change at the wall lasts where the week next changes in
    /// `next_change_s` seconds, `None` where it is not known to; `None` for
    /// a change that stays. Where it goes back, it does so by the week's
    /// next change (§8.7).
    pub fn goes_back_s(&self, next_change_s: Option<u32>) -> Option<u32> {
        let longest = u32::from(self.override_duration_s);
        (longest != 0).then(|| next_change_s.map_or(longest, |s| s.clamp(1, longest)))
    }

    /// `v` limited to the policy, and which limit stopped it, if one did.
    pub fn clamp(&self, v: DeciCelsius) -> (DeciCelsius, Option<Limit>) {
        limited(v, (self.min, self.max))
    }
}

/// `v` inside the range from `min` to `max`, and which end stopped it, if
/// one did.
fn limited(v: DeciCelsius, (min, max): (DeciCelsius, DeciCelsius)) -> (DeciCelsius, Option<Limit>) {
    if v < min {
        (min, Some(Limit::Min))
    } else if v > max {
        (max, Some(Limit::Max))
    } else {
        (v, None)
    }
}

/// Which end of a range a request hit. The UI shows it (§9.6:
/// "22.0 MAX") rather than refusing silently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Limit {
    /// The lowest.
    Min,
    /// The highest.
    Max,
}

/// What a local (knob) change did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Applied {
    /// The value set, after clamping.
    pub value: DeciCelsius,
    /// The limit that clamped it, if one did.
    pub limit: Option<Limit>,
    /// `true` if it became a hold, `false` if it became the baseline.
    pub hold: bool,
}

/// The setpoint state of one zone, as a room unit holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Setpoint {
    policy: Policy,
    baseline: DeciCelsius,
    hold: DeciCelsius,
    /// In 32 bits: a hold may last days (§8.7).
    remaining_s: u32,
}

impl Setpoint {
    /// Boot state: `baseline` from NVM (clamped), no hold. The hold value
    /// starts equal to the baseline.
    pub fn new(policy: Policy, baseline: DeciCelsius) -> Setpoint {
        let baseline = policy.clamp(baseline).0;
        Setpoint { policy, baseline, hold: baseline, remaining_s: 0 }
    }

    /// The policy over the setpoint.
    pub const fn policy(&self) -> Policy {
        self.policy
    }

    /// The setpoint while no hold runs.
    pub const fn baseline(&self) -> DeciCelsius {
        self.baseline
    }

    /// The hold value, active or not.
    pub const fn hold(&self) -> DeciCelsius {
        self.hold
    }

    /// Seconds left of the hold; 0 when none runs.
    pub const fn remaining_s(&self) -> u32 {
        self.remaining_s
    }

    /// Whether a hold runs.
    pub const fn hold_active(&self) -> bool {
        self.remaining_s > 0
    }

    /// What the zone regulates to: the hold while it runs, else the
    /// baseline.
    pub const fn effective(&self) -> DeciCelsius {
        if self.hold_active() { self.hold } else { self.baseline }
    }

    /// What a hand at the wall may set of `v`: inside the wall's range, but
    /// for the setpoint as it stands, which may lie outside it and which a
    /// hand may leave there.
    fn by_hand(&self, v: DeciCelsius) -> (DeciCelsius, Option<Limit>) {
        if v == self.effective() || v == self.baseline { (v, None) } else { self.policy.clamp_wall(v) }
    }

    /// The knob (§12.3), the week's next change being `next_change_s` away,
    /// if known: a change that stays, or one that goes back
    /// ([`Policy::goes_back_s`]).
    pub fn apply_local(&mut self, requested: DeciCelsius, next_change_s: Option<u32>) -> Applied {
        let (value, limit) = self.by_hand(requested);
        let back = self.policy.goes_back_s(next_change_s);
        if let Some(seconds) = back {
            self.hold = value;
            self.remaining_s = seconds;
        } else {
            self.baseline = value;
        }
        Applied { value, limit, hold: back.is_some() }
    }

    /// The knob with an end chosen: `requested`, inside the wall's range,
    /// held for `seconds`; 0 stores the value without holding.
    pub fn hold_local(&mut self, requested: DeciCelsius, seconds: u32) -> Applied {
        let (value, limit) = self.by_hand(requested);
        self.hold = value;
        self.remaining_s = seconds;
        Applied { value, limit, hold: seconds != 0 }
    }

    /// A hand at the wall gives the level in force `requested`, inside the
    /// wall's range: the baseline, any hold going on as it is.
    pub fn base_local(&mut self, requested: DeciCelsius) {
        self.baseline = self.policy.clamp_wall(requested).0;
    }

    /// HA or the schedule: a new baseline, clamped like everything else
    /// (protects against a typo in an automation, §12.3).
    pub fn set_baseline(&mut self, v: DeciCelsius) -> Option<Limit> {
        let (v, limit) = self.policy.clamp(v);
        self.baseline = v;
        limit
    }

    /// ∞ chosen at the wall (§9.5): `requested`, inside the wall's range,
    /// becomes the baseline, and a hold ends. Whether ∞ is offered is the
    /// caller's business.
    pub fn keep_local(&mut self, requested: DeciCelsius) -> Applied {
        let (value, limit) =
            if requested == self.baseline { (requested, None) } else { self.policy.clamp_wall(requested) };
        self.baseline = value;
        self.hold = value;
        self.remaining_s = 0;
        Applied { value, limit, hold: false }
    }

    /// From elsewhere than the wall: hold `v`, inside the room's limits, for
    /// `seconds`; 0 stores the value without holding.
    pub fn set_hold(&mut self, v: DeciCelsius, seconds: u32) -> Option<Limit> {
        let (v, limit) = self.policy.clamp(v);
        self.hold = v;
        self.remaining_s = seconds;
        limit
    }

    /// Set the time left of the hold; 0 cancels it (the 2-second long press, §9.5).
    pub const fn set_remaining(&mut self, seconds: u32) {
        self.remaining_s = seconds;
    }

    /// New policy. The baseline and the hold value are clamped to the room's
    /// limits at once: policy is enforced at the edge (§9.1). A narrower
    /// wall's range moves neither.
    pub fn set_policy(&mut self, policy: Policy) -> Result<(), PolicyError> {
        policy.validate()?;
        self.policy = policy;
        self.baseline = policy.clamp(self.baseline).0;
        self.hold = policy.clamp(self.hold).0;
        Ok(())
    }

    /// Advance the hold countdown. Returns `true` if the hold expired now.
    pub const fn tick(&mut self, elapsed_s: u32) -> bool {
        if self.remaining_s == 0 {
            return false;
        }
        self.remaining_s = self.remaining_s.saturating_sub(elapsed_s);
        self.remaining_s == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn d(v: i16) -> DeciCelsius {
        DeciCelsius(v)
    }

    fn kids_room() -> Policy {
        Policy::new(d(180), d(220), 3 * 3600).unwrap()
    }

    #[test]
    fn defaults_are_the_safe_ones() {
        let sp = Setpoint::new(Policy::DEFAULT, d(200));
        assert_eq!(sp.effective(), d(200));
        assert!(!sp.hold_active());
    }

    #[test]
    fn knob_without_holds_moves_the_baseline() {
        let mut sp = Setpoint::new(Policy::DEFAULT, d(200));
        let a = sp.apply_local(d(215), Some(60));
        assert_eq!(a, Applied { value: d(215), limit: None, hold: false });
        assert_eq!(sp.baseline(), d(215));
        assert_eq!(sp.effective(), d(215));
    }

    #[test]
    fn knob_with_holds_expires_back_to_the_baseline() {
        // A child sets 22; it is a three-hour hold; it expires; 20 returns (§9.4).
        let mut sp = Setpoint::new(kids_room(), d(200));
        let a = sp.apply_local(d(280), None);
        assert_eq!(a, Applied { value: d(220), limit: Some(Limit::Max), hold: true });
        assert_eq!(sp.effective(), d(220));
        assert_eq!(sp.baseline(), d(200));
        assert!(!sp.tick(3 * 3600 - 1));
        assert_eq!(sp.effective(), d(220));
        assert!(sp.tick(5));
        assert_eq!(sp.effective(), d(200));
        assert!(!sp.tick(1), "expiry is reported once");
    }

    #[test]
    fn a_hold_of_days_counts_down_to_its_end() {
        // Three days, past the 18 h 12 min that 16 bits of seconds hold.
        let three_days = 3 * 86_400;
        let mut sp = Setpoint::new(Policy::DEFAULT, d(200));
        sp.set_hold(d(160), three_days);
        assert!(!sp.tick(86_400));
        assert_eq!((sp.effective(), sp.remaining_s()), (d(160), 2 * 86_400));
        assert!(!sp.tick(2 * 86_400 - 1));
        assert!(sp.tick(1));
        assert_eq!(sp.effective(), d(200));
    }

    #[test]
    fn baseline_writes_are_clamped() {
        let mut sp = Setpoint::new(kids_room(), d(200));
        assert_eq!(sp.set_baseline(d(150)), Some(Limit::Min));
        assert_eq!(sp.baseline(), d(180));
    }

    #[test]
    fn narrowing_the_policy_clamps_baseline_and_hold() {
        let mut sp = Setpoint::new(Policy::DEFAULT, d(250));
        sp.set_hold(d(260), 600);
        sp.set_policy(kids_room()).unwrap();
        assert_eq!(sp.baseline(), d(220));
        assert_eq!(sp.effective(), d(220));
        assert_eq!(sp.remaining_s(), 600, "an active hold keeps running");
    }

    #[test]
    fn invalid_policies_are_refused() {
        assert_eq!(Policy::new(d(230), d(220), 0), Err(PolicyError::Inverted));
        assert_eq!(Policy::new(d(40), d(220), 0), Err(PolicyError::OutOfRange));
        let mut sp = Setpoint::new(Policy::DEFAULT, d(200));
        assert!(sp.set_policy(Policy { min: d(250), max: d(200), ..Policy::DEFAULT }).is_err());
        assert_eq!(sp.policy(), Policy::DEFAULT);
    }

    #[test]
    fn cancel_returns_to_the_baseline() {
        let mut sp = Setpoint::new(kids_room(), d(200));
        sp.apply_local(d(210), None);
        sp.set_remaining(0);
        assert_eq!(sp.effective(), d(200));
        assert_eq!(sp.hold(), d(210), "the hold value stays readable");
    }

    #[test]
    fn keeping_makes_the_baseline_and_ends_the_hold() {
        let mut sp = Setpoint::new(kids_room(), d(200));
        sp.apply_local(d(210), None);
        assert_eq!(sp.keep_local(d(215)), Applied { value: d(215), limit: None, hold: false });
        assert_eq!((sp.baseline(), sp.effective(), sp.hold_active()), (d(215), d(215), false));
        assert_eq!(sp.keep_local(d(250)).limit, Some(Limit::Max), "clamped like every other way in");
        assert_eq!(sp.baseline(), d(220));
    }

    /// 5 to 30 °C, 18 to 22 °C at the wall, where a change stays.
    fn narrow_wall() -> Policy {
        Policy { wall_min: Some(d(180)), wall_max: Some(d(220)), ..Policy::DEFAULT }
    }

    #[test]
    fn a_change_goes_back_by_the_weeks_next_change() {
        let mut sp = Setpoint::new(kids_room(), d(200));
        sp.apply_local(d(210), Some(3600));
        assert_eq!(sp.remaining_s(), 3600, "an hour before the week changes, not three");
        sp.apply_local(d(210), Some(5 * 3600));
        assert_eq!(sp.remaining_s(), 3 * 3600);
        sp.apply_local(d(210), Some(0));
        assert_eq!(sp.remaining_s(), 1, "a change that goes back never stays");
        assert_eq!(Policy::DEFAULT.goes_back_s(Some(3600)), None);
    }

    #[test]
    fn the_walls_range_lies_inside_the_limits() {
        assert_eq!(Policy::DEFAULT.wall(), (ABS_MIN, ABS_MAX), "the limits, until it is set");
        assert_eq!(narrow_wall().wall(), (d(180), d(220)));
        assert_eq!(Policy { max: d(200), ..narrow_wall() }.wall(), (d(180), d(200)));
        assert_eq!(Policy { max: d(160), ..narrow_wall() }.wall(), (d(160), d(160)), "limits all below it");
        assert_eq!(Policy { wall_max: None, max: d(250), ..narrow_wall() }.wall(), (d(180), d(250)), "one end alone");
        assert_eq!(Policy { wall_min: Some(d(230)), ..narrow_wall() }.validate(), Err(PolicyError::WallInverted));
        assert_eq!(Policy { wall_min: Some(d(49)), ..narrow_wall() }.validate(), Err(PolicyError::OutOfRange));
    }

    #[test]
    fn the_wall_sets_inside_its_range_and_elsewhere_inside_the_limits() {
        let mut sp = Setpoint::new(narrow_wall(), d(200));
        assert_eq!(sp.apply_local(d(160), None), Applied { value: d(180), limit: Some(Limit::Min), hold: false });
        assert_eq!(sp.set_hold(d(120), 86_400), None, "a trip's 12 °C");
        assert_eq!((sp.effective(), sp.baseline()), (d(120), d(180)));
        assert_eq!(sp.hold_local(d(120), 3600).value, d(120), "left where it stands, with another end");
        assert_eq!(sp.hold_local(d(130), 3600).value, d(180), "moved, only into the range");
        assert_eq!(sp.set_baseline(d(100)), None, "a level");
        assert_eq!(sp.baseline(), d(100));
        sp.set_hold(d(120), 86_400);
        assert_eq!(sp.keep_local(d(120)).value, d(180), "no hand makes 12 °C a level's temperature");
        sp.set_baseline(d(250));
        sp.set_policy(Policy { wall_max: Some(d(210)), ..narrow_wall() }).unwrap();
        assert_eq!(sp.baseline(), d(250), "a narrower wall moves nothing");
    }

    #[test]
    fn a_turn_moves_a_setpoint_outside_the_walls_range_only_into_it() {
        let p = narrow_wall();
        assert_eq!(p.turned(d(200), d(5)), d(205));
        assert_eq!(p.turned(d(200), d(50)), d(220));
        assert_eq!(p.turned(d(120), d(0)), d(120), "shown as it is");
        assert_eq!(p.turned(d(120), d(-5)), d(120), "no further out");
        assert_eq!(p.turned(d(120), d(5)), d(180));
        assert_eq!(p.turned(d(250), d(5)), d(250));
        assert_eq!(p.turned(d(250), d(-5)), d(220));
    }
}
