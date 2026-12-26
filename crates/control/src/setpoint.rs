//! Setpoint authority and policy (§9): a baseline set by HA or the schedule,
//! an optional expiring hold set by the knob, both clamped to the policy
//! range. The effective setpoint is the hold while it lasts, else the baseline.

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
    /// The lowest setpoint the zone takes.
    pub min: DeciCelsius,
    /// The highest setpoint the zone takes.
    pub max: DeciCelsius,
    /// What a change confirmed at the knob does, and a change the bus
    /// writes through the knob's path: 0 = permanent, else a hold this
    /// long. The room unit's hold button chooses another length.
    pub override_duration_s: u16,
    /// Where `override_duration_s` is not 0, whether the room unit may still
    /// keep a local change for good: its hold lengths end in ∞ (§9.5,
    /// provisional). `false` unless set: the wall then only ever holds.
    pub override_permanent: bool,
}

/// Why a policy is not valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PolicyError {
    /// A limit outside [`ABS_MIN`]..=[`ABS_MAX`].
    OutOfRange,
    /// min > max.
    Inverted,
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PolicyError::OutOfRange => write!(f, "a limit outside {ABS_MIN}–{ABS_MAX}"),
            PolicyError::Inverted => f.write_str("the minimum is above the maximum"),
        }
    }
}

impl core::error::Error for PolicyError {}

impl Policy {
    /// Safe defaults (§12.3): 5–30 °C, local changes permanent.
    pub const DEFAULT: Policy =
        Policy { min: ABS_MIN, max: ABS_MAX, override_duration_s: 0, override_permanent: false };

    /// A validated policy that does not offer ∞; set
    /// [`Policy::override_permanent`] to offer it.
    pub fn new(min: DeciCelsius, max: DeciCelsius, override_duration_s: u16) -> Result<Policy, PolicyError> {
        let p = Policy { min, max, override_duration_s, override_permanent: false };
        p.validate().map(|()| p)
    }

    /// Whether both limits lie in the absolute range, in order.
    pub fn validate(&self) -> Result<(), PolicyError> {
        let in_abs = |v: DeciCelsius| (ABS_MIN..=ABS_MAX).contains(&v);
        if !in_abs(self.min) || !in_abs(self.max) {
            Err(PolicyError::OutOfRange)
        } else if self.min > self.max {
            Err(PolicyError::Inverted)
        } else {
            Ok(())
        }
    }

    /// `v` limited to the policy, and which limit stopped it, if one did.
    pub fn clamp(&self, v: DeciCelsius) -> (DeciCelsius, Option<Limit>) {
        if v < self.min {
            (self.min, Some(Limit::Min))
        } else if v > self.max {
            (self.max, Some(Limit::Max))
        } else {
            (v, None)
        }
    }
}

/// Which end of the policy range a request hit. The UI shows it (§9.6:
/// "22.0 MAX") rather than refusing silently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Limit {
    /// [`Policy::min`].
    Min,
    /// [`Policy::max`].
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

    /// The knob (§12.3): a permanent change if holds are disabled
    /// (`override_duration == 0`), else a hold of that duration.
    pub fn apply_local(&mut self, requested: DeciCelsius) -> Applied {
        let (value, limit) = self.policy.clamp(requested);
        let duration = self.policy.override_duration_s;
        if duration == 0 {
            self.baseline = value;
        } else {
            self.hold = value;
            self.remaining_s = duration.into();
        }
        Applied { value, limit, hold: duration != 0 }
    }

    /// HA or the schedule: a new baseline, clamped like everything else
    /// (protects against a typo in an automation, §12.3).
    pub fn set_baseline(&mut self, v: DeciCelsius) -> Option<Limit> {
        let (v, limit) = self.policy.clamp(v);
        self.baseline = v;
        limit
    }

    /// ∞ chosen at the wall (§9.5): `v`, clamped, becomes the baseline, and
    /// a hold ends. Whether ∞ is offered is the caller's business
    /// ([`Policy::override_permanent`]).
    pub fn keep(&mut self, v: DeciCelsius) -> Option<Limit> {
        let (v, limit) = self.policy.clamp(v);
        self.baseline = v;
        self.hold = v;
        self.remaining_s = 0;
        limit
    }

    /// Hold `v` (clamped) for `seconds`; 0 stores the value without holding.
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

    /// New policy. The baseline and the hold value are clamped to it at
    /// once: policy is enforced at the edge (§9.1).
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
        let a = sp.apply_local(d(215));
        assert_eq!(a, Applied { value: d(215), limit: None, hold: false });
        assert_eq!(sp.baseline(), d(215));
        assert_eq!(sp.effective(), d(215));
    }

    #[test]
    fn knob_with_holds_expires_back_to_the_baseline() {
        // A child sets 22; it is a three-hour hold; it expires; 20 returns (§9.4).
        let mut sp = Setpoint::new(kids_room(), d(200));
        let a = sp.apply_local(d(280));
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
        assert!(
            sp.set_policy(Policy { min: d(250), max: d(200), override_duration_s: 0, override_permanent: false })
                .is_err()
        );
        assert_eq!(sp.policy(), Policy::DEFAULT);
    }

    #[test]
    fn cancel_returns_to_the_baseline() {
        let mut sp = Setpoint::new(kids_room(), d(200));
        sp.apply_local(d(210));
        sp.set_remaining(0);
        assert_eq!(sp.effective(), d(200));
        assert_eq!(sp.hold(), d(210), "the hold value stays readable");
    }

    #[test]
    fn keeping_makes_the_baseline_and_ends_the_hold() {
        let mut sp = Setpoint::new(kids_room(), d(200));
        sp.apply_local(d(210));
        assert_eq!(sp.keep(d(215)), None);
        assert_eq!((sp.baseline(), sp.effective(), sp.hold_active()), (d(215), d(215), false));
        assert_eq!(sp.keep(d(250)), Some(Limit::Max), "clamped like every other way in");
        assert_eq!(sp.baseline(), d(220));
    }
}
