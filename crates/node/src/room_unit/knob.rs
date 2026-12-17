//! The ring (§9.5): a mechanical incremental encoder, an EC11, read as two
//! contacts, A and B, and turned into detents for the interaction state
//! machine ([`Input::Rotate`]).
//!
//! Each contact closes to the common pin and is pulled up, so `true` is
//! open. Turning walks (A, B) through a Gray code, one contact changing at a
//! time:
//!
//! ```text
//! clockwise:        (1,1) → (0,1) → (0,0) → (1,0) → (1,1)
//! counterclockwise: (1,1) → (1,0) → (0,0) → (0,1) → (1,1)
//! ```
//!
//! Clockwise is warmer. Which contact leads clockwise is the part's; on
//! the bench, swapping A and B reverses the ring.
//!
//! A detent rests where the part puts it ([`Detents`]): with both contacts
//! open (one whole cycle, four changes, per detent), or with both open and
//! both closed (half a cycle, two changes). The decoder counts the changes
//! since the ring last rested, signed by direction, and reports detents
//! only when the ring comes to rest again with at least two counted one way.
//! A contact chattering at a rest moves the count one way and back, so
//! bounce counts nothing, and a detent is reported once it is complete.
//! Where both contacts changed between two readings (a reading missed in a
//! fast turn), the turn is taken to have gone on in its last direction.
//!
//! Contract: the platform reads both contacts whenever either changes and
//! passes each reading to [`Knob::update`], in order; repeated readings are
//! harmless.

use super::interaction::Input;

/// Where the part's detents rest, from its data sheet: an EC11 with as many
/// pulses as detents a turn (20 and 20, say) rests once a cycle; one with
/// half as many pulses (30 detents, 15 pulses) twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Detents {
    /// One detent a cycle, resting with both contacts open.
    EveryCycle,
    /// Two detents a cycle, resting with both contacts open and with both
    /// closed.
    EveryHalfCycle,
}

impl Detents {
    /// Contact changes from one detent to the next.
    const fn changes(self) -> i8 {
        match self {
            Detents::EveryCycle => 4,
            Detents::EveryHalfCycle => 2,
        }
    }

    /// Whether the ring rests at `state`.
    const fn rests_at(self, state: u8) -> bool {
        match self {
            Detents::EveryCycle => state == OPEN,
            Detents::EveryHalfCycle => state == OPEN || state == CLOSED,
        }
    }
}

/// Both contacts open, as (A, B) bits: A high, B low.
const OPEN: u8 = 0b11;
/// Both contacts closed.
const CLOSED: u8 = 0b00;
/// The states in clockwise order, from rest.
const CLOCKWISE: [u8; 4] = [OPEN, 0b01, CLOSED, 0b10];

/// Where `state` stands in [`CLOCKWISE`].
const fn phase(state: u8) -> i8 {
    match state {
        OPEN => 0,
        0b01 => 1,
        CLOSED => 2,
        _ => 3,
    }
}

const _: () = assert!(
    phase(CLOCKWISE[0]) == 0 && phase(CLOCKWISE[1]) == 1 && phase(CLOCKWISE[2]) == 2 && phase(CLOCKWISE[3]) == 3,
    "phase inverts CLOCKWISE"
);

/// The decoder, one per ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Knob {
    detents: Detents,
    /// The contacts as last read, (A, B) bits.
    state: u8,
    /// Changes since the ring last rested, clockwise positive.
    changes: i8,
    /// The direction of the last single change: 1, -1, or 0 before any.
    direction: i8,
}

impl Knob {
    /// The decoder for a part whose detents rest as `detents` says, with the
    /// contacts as they read at start.
    pub const fn new(detents: Detents, a: bool, b: bool) -> Self {
        Knob { detents, state: state(a, b), changes: 0, direction: 0 }
    }

    /// One reading of the contacts (`true` is open). Returns the detents
    /// completed, clockwise positive, once the ring comes to rest.
    pub fn update(&mut self, a: bool, b: bool) -> Option<Input> {
        let now = state(a, b);
        let step = match (phase(now) - phase(self.state)).rem_euclid(4) {
            0 => return None,
            1 => 1,
            3 => -1,
            // Both changed: a reading was missed. Two changes on, in the
            // direction the ring was turning; unknown before any turn.
            _ => 2 * self.direction,
        };
        self.state = now;
        if step.abs() == 1 {
            self.direction = step;
        }
        self.changes = self.changes.saturating_add(step);
        if !self.detents.rests_at(now) {
            return None;
        }
        let changes = i16::from(core::mem::take(&mut self.changes));
        if changes.abs() < 2 {
            return None;
        }
        // Rounded to the nearest detent, so that a missed change or two
        // still count as the detent they belonged to.
        let per = i16::from(self.detents.changes());
        Some(Input::Rotate((changes + changes.signum() * (per / 2)) / per))
    }
}

/// The contacts as (A, B) bits.
const fn state(a: bool, b: bool) -> u8 {
    (a as u8) << 1 | b as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The contacts of `state`, as (A, B).
    fn contacts(state: u8) -> (bool, bool) {
        (state & 0b10 != 0, state & 0b01 != 0)
    }

    /// Feeds `states` and collects the detents reported.
    fn turn(knob: &mut Knob, states: &[u8]) -> Vec<i16> {
        states
            .iter()
            .filter_map(|&s| {
                let (a, b) = contacts(s);
                knob.update(a, b)
            })
            .map(|input| match input {
                Input::Rotate(n) => n,
                other => panic!("not a turn: {other:?}"),
            })
            .collect()
    }

    fn at_rest(detents: Detents) -> Knob {
        Knob::new(detents, true, true)
    }

    #[test]
    fn a_whole_cycle_is_one_detent_each_way() {
        let mut knob = at_rest(Detents::EveryCycle);
        assert_eq!(turn(&mut knob, &[0b01, 0b00, 0b10, 0b11]), [1]);
        assert_eq!(turn(&mut knob, &[0b10, 0b00, 0b01, 0b11]), [-1]);
        assert_eq!(turn(&mut knob, &[0b01, 0b00, 0b10, 0b11, 0b01, 0b00, 0b10, 0b11]), [1, 1]);
    }

    #[test]
    fn a_long_turn_whose_rests_were_all_missed_is_counted_without_overflow() {
        for (way, rest) in [([0b01, 0b00, 0b10], 1), ([0b10, 0b00, 0b01], -1)] {
            let mut knob = at_rest(Detents::EveryCycle);
            assert_eq!(turn(&mut knob, &way.repeat(60)), [] as [i16; 0]);
            assert_eq!(turn(&mut knob, &[0b11]), [32 * rest], "as many as the count holds");
        }
    }

    #[test]
    fn nothing_is_reported_until_the_ring_rests() {
        let mut knob = at_rest(Detents::EveryCycle);
        assert_eq!(turn(&mut knob, &[0b01, 0b00, 0b10]), [] as [i16; 0]);
        assert_eq!(turn(&mut knob, &[0b11]), [1]);
    }

    #[test]
    fn half_cycle_parts_rest_twice_a_cycle() {
        let mut knob = at_rest(Detents::EveryHalfCycle);
        assert_eq!(turn(&mut knob, &[0b01, 0b00]), [1]);
        assert_eq!(turn(&mut knob, &[0b10, 0b11]), [1]);
        assert_eq!(turn(&mut knob, &[0b10, 0b00, 0b01, 0b11]), [-1, -1]);
    }

    #[test]
    fn bounce_at_a_rest_counts_nothing() {
        let mut knob = at_rest(Detents::EveryCycle);
        assert_eq!(turn(&mut knob, &[0b01, 0b11, 0b01, 0b11, 0b10, 0b11]), [] as [i16; 0]);
        // Then a real detent is still one.
        assert_eq!(turn(&mut knob, &[0b01, 0b00, 0b10, 0b11]), [1]);
    }

    #[test]
    fn bounce_inside_a_detent_still_makes_one() {
        let mut knob = at_rest(Detents::EveryCycle);
        assert_eq!(turn(&mut knob, &[0b01, 0b00, 0b01, 0b00, 0b10, 0b00, 0b10, 0b11]), [1]);
    }

    #[test]
    fn a_turn_given_up_halfway_counts_nothing() {
        let mut knob = at_rest(Detents::EveryCycle);
        assert_eq!(turn(&mut knob, &[0b01, 0b00, 0b01, 0b11]), [] as [i16; 0]);
    }

    #[test]
    fn a_missed_reading_goes_on_in_the_turns_direction() {
        let mut knob = at_rest(Detents::EveryCycle);
        // 0b01 → 0b10 skips 0b00.
        assert_eq!(turn(&mut knob, &[0b01, 0b10, 0b11]), [1]);
        assert_eq!(turn(&mut knob, &[0b10, 0b01, 0b11]), [-1]);
        // A whole detent skipped in a fast turn: the rest was missed too.
        assert_eq!(turn(&mut knob, &[0b10, 0b00, 0b01, 0b10, 0b00, 0b01, 0b11]), [-2]);
    }

    #[test]
    fn a_jump_before_any_turn_is_ignored() {
        let mut knob = at_rest(Detents::EveryCycle);
        assert_eq!(turn(&mut knob, &[0b00, 0b11]), [] as [i16; 0]);
    }

    #[test]
    fn repeated_readings_are_harmless() {
        let mut knob = at_rest(Detents::EveryCycle);
        assert_eq!(turn(&mut knob, &[0b11, 0b01, 0b01, 0b00, 0b00, 0b10, 0b11, 0b11]), [1]);
    }

    #[test]
    fn starting_between_detents_finds_the_next_rest() {
        let mut knob = Knob::new(Detents::EveryCycle, false, false);
        assert_eq!(turn(&mut knob, &[0b10, 0b11]), [1]);
    }
}
