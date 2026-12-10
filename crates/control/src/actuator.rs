//! Actuator types and the last layer of the output chain (§6.2).
//!
//! Everything upstream (regulation, the condensation guard, the minimum open
//! length) decides *open* or *closed*. Only here does that become a coil
//! state: `energise = want_open XOR (type == NO)`.

/// How an actuator's valve rests when its coil is not powered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ActuatorType {
    /// Opens when powered. Wired to `+24V`.
    NormallyClosed,
    /// Closes when powered. Wired to `+24V_S`, which the failsafe relay cuts.
    NormallyOpen,
}

/// Whether to power a channel so that its valve is open (`want_open`) or closed.
pub const fn energise(want_open: bool, ty: ActuatorType) -> bool {
    want_open ^ matches!(ty, ActuatorType::NormallyOpen)
}

/// What the type detection found on a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Detected {
    /// An actuator of this type.
    Type(ActuatorType),
    /// No voltage on `OUT` at all: nothing connected, or a broken actuator or cable.
    OpenCircuit,
}

/// Classify a channel from two readings of its `OUT` sense with the channel
/// MOSFET off: `out_high` with `+24V_S` on, then `out_high_without_s` during
/// the ~100 ms with `+24V_S` switched off.
pub const fn detect(out_high: bool, out_high_without_s: bool) -> Detected {
    match (out_high, out_high_without_s) {
        (true, true) => Detected::Type(ActuatorType::NormallyClosed),
        (true, false) => Detected::Type(ActuatorType::NormallyOpen),
        // (false, true) cannot happen with a sound channel; treat as a fault.
        (false, _) => Detected::OpenCircuit,
    }
}

/// Compare with the type expected from configuration. A mismatch keeps the
/// channel unpowered and raises an event (§6.2).
pub fn check(expected: ActuatorType, detected: Detected) -> Result<(), Detected> {
    if detected == Detected::Type(expected) { Ok(()) } else { Err(detected) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ActuatorType::*;

    #[test]
    fn energise_truth_table() {
        assert!(energise(true, NormallyClosed));
        assert!(!energise(false, NormallyClosed));
        assert!(!energise(true, NormallyOpen), "NO opens unpowered");
        assert!(energise(false, NormallyOpen));
    }

    #[test]
    fn detection() {
        assert_eq!(detect(true, true), Detected::Type(NormallyClosed));
        assert_eq!(detect(true, false), Detected::Type(NormallyOpen));
        assert_eq!(detect(false, false), Detected::OpenCircuit);
        assert_eq!(check(NormallyOpen, detect(true, true)), Err(Detected::Type(NormallyClosed)));
        assert_eq!(check(NormallyOpen, detect(true, false)), Ok(()));
    }
}
