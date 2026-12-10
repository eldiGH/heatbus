//! Touch on the round glass, as [`Input`]s for the interaction state machine
//! (§9.5, "Inputs on the round unit", a proposal of 07.12.2026):
//!
//! - a tap is a press;
//! - a touch held still for [`LONG_PRESS_MS`] is a long press, reported
//!   while the finger is still down;
//! - a drag that starts in the outer band of the glass turns the ring:
//!   clockwise is warmer, [`DETENTS_PER_TURN`] detents to the turn.
//!
//! The drag is a bench stand-in for the ring until the encoder is fitted.
//! The design rejects touch as the only input (§9.5), so the room unit itself
//! will turn a real ring. A drag that starts inside the band will be a swipe
//! between pages; until pages exist it does nothing.
//!
//! Contract: the platform reads the touch layer at least every 50 ms while a
//! finger is down and passes every reading to [`Gestures::sample`], and
//! `None` once the finger lifts. Points are panel pixels, origin top left.
//! Time is milliseconds of uptime and never goes back.

use super::interaction::{Input, LONG_PRESS_MS};

/// The panel's side in pixels (§7.1).
pub const PANEL_PX: u16 = 466;
/// Touches starting this far from the centre or further are on the ring.
pub const RING_FROM_PX: u16 = 150;
/// Detents in a full turn of the stand-in ring: one every 15°.
pub const DETENTS_PER_TURN: u16 = 24;
/// A finger that moves this far from where it landed is dragging.
pub const SLOP_PX: u16 = 16;

/// One detent, in microradians: fine enough that 20 ms steps lose nothing
/// to rounding.
const DETENT_URAD: i64 = 6_283_185 / DETENTS_PER_TURN as i64;
/// The panel's centre, in pixels.
const CENTRE: i64 = PANEL_PX as i64 / 2;
/// Closer to the centre than this, a point says too little about the angle.
const MIN_RADIUS_PX: i64 = 24;

const _: () = assert!(RING_FROM_PX < PANEL_PX / 2, "the ring band lies on the panel");

/// A touch, in panel pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Point {
    pub x: u16,
    pub y: u16,
}

impl Point {
    /// The vector from the panel's centre to the point.
    fn offset(self) -> (i64, i64) {
        (i64::from(self.x) - CENTRE, i64::from(self.y) - CENTRE)
    }
}

/// What a finger on the glass is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
enum Kind {
    /// Not moved past [`SLOP_PX`] yet: a tap or a long press.
    Still,
    /// The long press has been reported.
    Held,
    /// Turning the ring; the part of a detent turned but not reported yet.
    Ring { residue_urad: i64 },
    /// Dragging inside the ring band.
    Swipe,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
struct Contact {
    since_ms: u64,
    start: Point,
    last: Point,
    kind: Kind,
}

/// The gesture recogniser, one per touch layer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Gestures {
    contact: Option<Contact>,
}

impl Gestures {
    /// No finger down.
    pub const fn new() -> Self {
        Gestures { contact: None }
    }

    /// One reading of the touch layer: where the finger is, or `None` once
    /// it has lifted. Returns what the reading completed, if anything.
    pub fn sample(&mut self, now_ms: u64, touch: Option<Point>) -> Option<Input> {
        let Some(point) = touch else {
            let lifted = self.contact.take()?;
            return (lifted.kind == Kind::Still).then_some(Input::Press);
        };
        let Some(contact) = &mut self.contact else {
            self.contact = Some(Contact { since_ms: now_ms, start: point, last: point, kind: Kind::Still });
            return None;
        };
        let last = core::mem::replace(&mut contact.last, point);
        match contact.kind {
            Kind::Still if distance_sq(contact.start, point) > i64::from(SLOP_PX).pow(2) => {
                if distance_sq(contact.start, centre()) >= i64::from(RING_FROM_PX).pow(2) {
                    // From where it landed: the slop counts towards the turn.
                    contact.kind = Kind::Ring { residue_urad: 0 };
                    turn(&mut contact.kind, contact.start, point)
                } else {
                    contact.kind = Kind::Swipe;
                    None
                }
            }
            Kind::Still if now_ms.saturating_sub(contact.since_ms) >= LONG_PRESS_MS => {
                contact.kind = Kind::Held;
                Some(Input::LongPress)
            }
            Kind::Ring { .. } => turn(&mut contact.kind, last, point),
            Kind::Still | Kind::Held | Kind::Swipe => None,
        }
    }
}

const fn centre() -> Point {
    Point { x: PANEL_PX / 2, y: PANEL_PX / 2 }
}

fn distance_sq(a: Point, b: Point) -> i64 {
    let dx = i64::from(a.x) - i64::from(b.x);
    let dy = i64::from(a.y) - i64::from(b.y);
    dx * dx + dy * dy
}

/// Adds the angle from `from` to `to` around the centre to the ring's
/// residue, and reports the whole detents in it.
fn turn(kind: &mut Kind, from: Point, to: Point) -> Option<Input> {
    let Kind::Ring { residue_urad } = kind else {
        return None;
    };
    let (ax, ay) = from.offset();
    let (bx, by) = to.offset();
    let (ra, rb) = (ax * ax + ay * ay, bx * bx + by * by);
    if ra < MIN_RADIUS_PX.pow(2) || rb < MIN_RADIUS_PX.pow(2) {
        return None;
    }
    // sin of the angle, scaled: a·b·sin θ is the cross product. With y down,
    // clockwise on the glass is positive. Between two readings 20 ms apart
    // the angle is small, and sin θ is θ to within a few per cent.
    let cross = ax * by - ay * bx;
    let norm = (ra * rb).isqrt();
    *residue_urad += cross * 1_000_000 / norm;
    let detents = *residue_urad / DETENT_URAD;
    *residue_urad -= detents * DETENT_URAD;
    let detents = i16::try_from(detents).ok().filter(|&d| d != 0)?;
    Some(Input::Rotate(detents))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: u16, y: u16) -> Point {
        Point { x, y }
    }

    /// The point at `degrees` clockwise from 12 o'clock, `radius` from the centre.
    fn on_circle(degrees: f64, radius: f64) -> Point {
        let r = degrees.to_radians();
        let c = f64::from(PANEL_PX / 2);
        p((c + radius * r.sin()).round() as u16, (c - radius * r.cos()).round() as u16)
    }

    /// Drags along a circle from `from` to `to` degrees in 3° steps, 20 ms
    /// apart, then lifts. Returns every input reported.
    fn drag(g: &mut Gestures, from: f64, to: f64, radius: f64) -> Vec<Input> {
        let steps = ((to - from).abs() / 3.0) as usize;
        let mut out = Vec::new();
        for i in 0..=steps {
            let deg = from + (to - from) * i as f64 / steps as f64;
            out.extend(g.sample(20 * i as u64, Some(on_circle(deg, radius))));
        }
        out.extend(g.sample(20 * steps as u64 + 20, None));
        out
    }

    fn detents(inputs: &[Input]) -> i32 {
        inputs.iter().map(|i| if let Input::Rotate(n) = i { i32::from(*n) } else { 0 }).sum()
    }

    #[test]
    fn a_tap_is_a_press() {
        let mut g = Gestures::new();
        assert_eq!(g.sample(0, Some(p(233, 233))), None);
        assert_eq!(g.sample(20, Some(p(240, 236))), None, "a small wobble is still a tap");
        assert_eq!(g.sample(150, None), Some(Input::Press));
        assert_eq!(g.sample(170, None), None, "one release, one press");
    }

    #[test]
    fn a_tap_on_the_ring_band_is_a_press_too() {
        let mut g = Gestures::new();
        g.sample(0, Some(on_circle(90.0, 200.0)));
        assert_eq!(g.sample(100, None), Some(Input::Press));
    }

    #[test]
    fn a_held_touch_is_one_long_press_and_no_press() {
        let mut g = Gestures::new();
        let mut inputs = Vec::new();
        for t in (0..=3_000).step_by(20) {
            inputs.extend(g.sample(t, Some(p(233, 233))));
        }
        inputs.extend(g.sample(3_020, None));
        assert_eq!(inputs, [Input::LongPress]);
    }

    #[test]
    fn a_quarter_turn_clockwise_is_six_detents_warmer() {
        let mut g = Gestures::new();
        let inputs = drag(&mut g, 0.0, 93.0, 200.0);
        assert!(inputs.iter().all(|i| matches!(i, Input::Rotate(n) if *n > 0)), "{inputs:?}");
        assert_eq!(detents(&inputs), 6);
    }

    #[test]
    fn counter_clockwise_is_cooler_and_across_12_oclock() {
        let mut g = Gestures::new();
        assert_eq!(detents(&drag(&mut g, 30.0, -63.0, 190.0)), -6);
    }

    #[test]
    fn a_full_turn_is_a_full_turn_of_detents() {
        let mut g = Gestures::new();
        assert_eq!(detents(&drag(&mut g, 0.0, 363.0, 210.0)), i32::from(DETENTS_PER_TURN));
    }

    #[test]
    fn a_drag_inside_the_band_turns_nothing() {
        let mut g = Gestures::new();
        assert_eq!(drag(&mut g, 0.0, 90.0, 100.0), []);
    }

    #[test]
    fn turning_back_and_forth_ends_where_it_started() {
        let mut g = Gestures::new();
        let mut inputs = Vec::new();
        for (i, deg) in [0.0, 20.0, 40.0, 60.0, 40.0, 20.0, 0.0].into_iter().enumerate() {
            inputs.extend(g.sample(20 * i as u64, Some(on_circle(deg, 200.0))));
        }
        inputs.extend(g.sample(200, None));
        assert_eq!(detents(&inputs), 0);
    }
}
