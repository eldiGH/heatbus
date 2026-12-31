//! Touch on the round glass, as [`Input`]s for the interaction state machine
//! (§9.5, "Inputs on the round unit", a proposal of 07.12.2026):
//!
//! - a tap, whose finger may slide a little ([`TAP_PX`]), is a press, or the
//!   screen's button where it lands at the bottom
//!   of the glass, from [`BUTTON_FROM_Y_PX`] down (ADJUST and TIMER draw
//!   their buttons there, `heatbus_display`; elsewhere it is a press);
//! - a touch held still for [`LONG_PRESS_MS`] is a long press, reported
//!   while the finger is still down;
//! - with [`Ring::Glass`], a drag that starts in the outer band of the glass
//!   turns the ring: clockwise is warmer, [`DETENTS_PER_TURN`] detents to
//!   the turn;
//! - a drag that starts inside that band (anywhere, with [`Ring::Knob`])
//!   and goes at least [`SWIPE_PX`] further left or right, more across than
//!   up or down, is a swipe between pages: right to left for the next page,
//!   as on a phone. With [`Ring::Knob`] it is reported the moment the finger
//!   gets that far, so the page moves while the finger still does (bench,
//!   17.12.2026: at the lift, a swipe felt late); with [`Ring::Glass`] only
//!   when it lifts, as a drag round the band heads across before it curves.
//!
//! The drag round the edge is a bench stand-in for the ring where no
//! encoder is fitted. The design rejects touch as the only input (§9.5), so
//! the room unit turns a real ring (`knob`), and its glass only taps, holds
//! and swipes.
//!
//! Contract: the platform reads the touch layer at least every 50 ms while a
//! finger is down and passes every reading to [`Gestures::sample`], and
//! `None` once the finger lifts. Points are panel pixels, origin top left.
//! Time is milliseconds of uptime and never goes back.

use super::interaction::{Input, LONG_PRESS_MS, Swipe};

/// The panel's side in pixels (§7.1).
pub const PANEL_PX: u16 = 466;
/// Touches starting this far from the centre or further are on the ring.
pub const RING_FROM_PX: u16 = 150;
/// Detents in a full turn of the stand-in ring: one every 15°.
pub const DETENTS_PER_TURN: u16 = 24;
/// With [`Ring::Knob`], a finger that stays this close to where it landed
/// taps, however it slides: about 3 mm on the 1.43" glass, 3.7 mm on the
/// 1.75" (§7.1). A drag from here to [`SWIPE_PX`] is nothing, so that a
/// swipe given up half way sets no temperature (owner, 31.12.2026, on the bench).
pub const TAP_PX: u16 = 40;
/// With [`Ring::Glass`], a finger that moves this far from where it landed
/// is dragging: soon, so that the stand-in ring follows it.
pub const SLOP_PX: u16 = 16;
/// A drag inside the band is a swipe if it ends this far across from where
/// it landed: about 6 mm on the 1.43" glass, 7.5 mm on the 1.75" (§7.1).
pub const SWIPE_PX: u16 = 80;
/// Taps this far down the glass or further are on the button's place: the
/// bottom, in the ring's gap, below ADJUST's candidate and TIMER's lines.
pub const BUTTON_FROM_Y_PX: u16 = 350;

/// One detent, in microradians: fine enough that 20 ms steps lose nothing
/// to rounding.
const DETENT_URAD: i64 = 6_283_185 / DETENTS_PER_TURN as i64;
/// The panel's centre, in pixels.
const CENTRE: i64 = PANEL_PX as i64 / 2;
/// Closer to the centre than this, a point says too little about the angle.
const MIN_RADIUS_PX: i64 = 24;

const _: () = assert!(RING_FROM_PX < PANEL_PX / 2, "the ring band lies on the panel");
const _: () = assert!(TAP_PX < SWIPE_PX && SLOP_PX < SWIPE_PX, "a swipe is no tap");

/// A touch, in panel pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Point {
    /// Across, from the left edge.
    pub x: u16,
    /// Down, from the top edge.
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
    /// Not moved past [`Ring::slop_px`] yet: a tap or a long press.
    Still,
    /// The long press has been reported.
    Held,
    /// Turning the ring; the part of a detent turned but not reported yet.
    Ring { residue_urad: i64 },
    /// Dragging inside the ring band.
    Swipe,
    /// The swipe has been reported; the rest of the drag does nothing.
    Swiped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
struct Contact {
    since_ms: u64,
    start: Point,
    last: Point,
    kind: Kind,
}

/// What turns the ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Ring {
    /// A drag round the edge of the glass: the stand-in where no encoder is
    /// fitted.
    Glass,
    /// A real ring (`knob`): a drag on the glass is a swipe or nothing.
    Knob,
}

impl Ring {
    /// How far from where it landed a finger still taps.
    const fn slop_px(self) -> u16 {
        match self {
            Ring::Glass => SLOP_PX,
            Ring::Knob => TAP_PX,
        }
    }
}

/// The gesture recogniser, one per touch layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Gestures {
    ring: Ring,
    contact: Option<Contact>,
}

impl Gestures {
    /// No finger down; the ring turned as `ring` says.
    pub const fn new(ring: Ring) -> Self {
        Gestures { ring, contact: None }
    }

    /// One reading of the touch layer: where the finger is, or `None` once
    /// it has lifted. Returns what the reading completed, if anything.
    pub fn sample(&mut self, now_ms: u64, touch: Option<Point>) -> Option<Input> {
        let Some(point) = touch else {
            let lifted = self.contact.take()?;
            return match lifted.kind {
                Kind::Still if lifted.start.y >= BUTTON_FROM_Y_PX => Some(Input::Button),
                Kind::Still => Some(Input::Press),
                Kind::Swipe => swipe(lifted.start, lifted.last),
                Kind::Held | Kind::Ring { .. } | Kind::Swiped => None,
            };
        };
        let Some(contact) = &mut self.contact else {
            self.contact = Some(Contact { since_ms: now_ms, start: point, last: point, kind: Kind::Still });
            return None;
        };
        let last = core::mem::replace(&mut contact.last, point);
        let slop = i64::from(self.ring.slop_px());
        match contact.kind {
            Kind::Still if distance_sq(contact.start, point) > slop.pow(2) => {
                let on_ring = distance_sq(contact.start, centre()) >= i64::from(RING_FROM_PX).pow(2);
                if self.ring == Ring::Glass && on_ring {
                    // From where it landed: the slop counts towards the turn.
                    contact.kind = Kind::Ring { residue_urad: 0 };
                    turn(&mut contact.kind, contact.start, point)
                } else {
                    contact.kind = Kind::Swipe;
                    self.swiped()
                }
            }
            Kind::Still if now_ms.saturating_sub(contact.since_ms) >= LONG_PRESS_MS => {
                contact.kind = Kind::Held;
                Some(Input::LongPress)
            }
            Kind::Ring { .. } => turn(&mut contact.kind, last, point),
            Kind::Swipe => self.swiped(),
            Kind::Still | Kind::Held | Kind::Swiped => None,
        }
    }

    /// The page turned by a drag that has just got far enough, the finger
    /// still down: once, and only with [`Ring::Knob`].
    fn swiped(&mut self) -> Option<Input> {
        let contact = self.contact.as_mut().filter(|_| self.ring == Ring::Knob)?;
        let swiped = swipe(contact.start, contact.last)?;
        contact.kind = Kind::Swiped;
        Some(swiped)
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

/// The swipe a drag inside the band made from `start` to `end`, if it went
/// far enough across.
fn swipe(start: Point, end: Point) -> Option<Input> {
    let dx = i32::from(end.x) - i32::from(start.x);
    let dy = i32::from(end.y) - i32::from(start.y);
    if dx.abs() < i32::from(SWIPE_PX) || dx.abs() <= dy.abs() {
        return None;
    }
    Some(Input::Swipe(if dx < 0 { Swipe::Next } else { Swipe::Previous }))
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
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a point on the panel")]
    fn on_circle(degrees: f64, radius: f64) -> Point {
        let r = degrees.to_radians();
        let c = f64::from(PANEL_PX / 2);
        p((c + radius * r.sin()).round() as u16, (c - radius * r.cos()).round() as u16)
    }

    /// Drags along a circle from `from` to `to` degrees in 3° steps, 20 ms
    /// apart, then lifts. Returns every input reported.
    fn drag(g: &mut Gestures, from: i32, to: i32, radius: f64) -> Vec<Input> {
        let steps = (to - from).abs() / 3;
        let mut out = Vec::new();
        let mut t = 0;
        for i in 0..=steps {
            let deg = f64::from(from) + f64::from(to - from) * f64::from(i) / f64::from(steps);
            out.extend(g.sample(t, Some(on_circle(deg, radius))));
            t += 20;
        }
        out.extend(g.sample(t, None));
        out
    }

    fn detents(inputs: &[Input]) -> i32 {
        inputs.iter().map(|i| if let Input::Rotate(n) = i { i32::from(*n) } else { 0 }).sum()
    }

    #[test]
    fn a_tap_is_a_press() {
        let mut g = Gestures::new(Ring::Glass);
        assert_eq!(g.sample(0, Some(p(233, 233))), None);
        assert_eq!(g.sample(20, Some(p(240, 236))), None, "a small wobble is still a tap");
        assert_eq!(g.sample(150, None), Some(Input::Press));
        assert_eq!(g.sample(170, None), None, "one release, one press");
    }

    #[test]
    fn a_tap_on_the_ring_band_is_a_press_too() {
        let mut g = Gestures::new(Ring::Glass);
        g.sample(0, Some(on_circle(0.0, 200.0)));
        assert_eq!(g.sample(100, None), Some(Input::Press));
    }

    #[test]
    fn a_tap_at_the_bottom_is_the_button() {
        let mut g = Gestures::new(Ring::Glass);
        g.sample(0, Some(p(233, BUTTON_FROM_Y_PX)));
        assert_eq!(g.sample(100, None), Some(Input::Button));
        g.sample(200, Some(p(233, BUTTON_FROM_Y_PX - 1)));
        assert_eq!(g.sample(300, None), Some(Input::Press), "just above it");
        g.sample(400, Some(on_circle(180.0, 200.0)));
        assert_eq!(g.sample(500, None), Some(Input::Button), "down in the ring's gap");
    }

    #[test]
    fn a_held_touch_is_one_long_press_and_no_press() {
        let mut g = Gestures::new(Ring::Glass);
        let mut inputs = Vec::new();
        for t in (0..=3_000).step_by(20) {
            inputs.extend(g.sample(t, Some(p(233, 233))));
        }
        inputs.extend(g.sample(3_020, None));
        assert_eq!(inputs, [Input::LongPress]);
    }

    #[test]
    fn a_quarter_turn_clockwise_is_six_detents_warmer() {
        let mut g = Gestures::new(Ring::Glass);
        let inputs = drag(&mut g, 0, 93, 200.0);
        assert!(inputs.iter().all(|i| matches!(i, Input::Rotate(n) if *n > 0)), "{inputs:?}");
        assert_eq!(detents(&inputs), 6);
    }

    #[test]
    fn counter_clockwise_is_cooler_and_across_12_oclock() {
        let mut g = Gestures::new(Ring::Glass);
        assert_eq!(detents(&drag(&mut g, 30, -63, 190.0)), -6);
    }

    #[test]
    fn a_full_turn_is_a_full_turn_of_detents() {
        let mut g = Gestures::new(Ring::Glass);
        assert_eq!(detents(&drag(&mut g, 0, 363, 210.0)), i32::from(DETENTS_PER_TURN));
    }

    #[test]
    fn a_drag_inside_the_band_turns_nothing() {
        let mut g = Gestures::new(Ring::Glass);
        assert_eq!(drag(&mut g, 0, 90, 100.0), []);
    }

    /// A straight drag from `from` to `to` in 10 steps, 20 ms apart, then a lift.
    fn line(g: &mut Gestures, from: Point, to: Point) -> Vec<Input> {
        let mut out = Vec::new();
        for i in 0..=10u16 {
            let at = |a: u16, b: u16| {
                u16::try_from(i32::from(a) + (i32::from(b) - i32::from(a)) * i32::from(i) / 10).unwrap()
            };
            out.extend(g.sample(20 * u64::from(i), Some(p(at(from.x, to.x), at(from.y, to.y)))));
        }
        out.extend(g.sample(240, None));
        out
    }

    #[test]
    fn a_swipe_across_the_middle_turns_the_page() {
        let mut g = Gestures::new(Ring::Glass);
        assert_eq!(line(&mut g, p(320, 240), p(150, 260)), [Input::Swipe(Swipe::Next)], "right to left");
        assert_eq!(line(&mut g, p(150, 220), p(310, 200)), [Input::Swipe(Swipe::Previous)], "left to right");
    }

    #[test]
    fn a_swipe_turns_the_page_once_far_enough_before_the_finger_lifts() {
        let mut g = Gestures::new(Ring::Knob);
        let mut at = |ms, x| g.sample(ms, Some(p(x, 240)));
        assert_eq!(at(0, 360), None);
        assert_eq!(at(20, 330), None, "dragging, not far enough");
        assert_eq!(at(40, 285), None, "75 px, short of 80");
        assert_eq!(at(60, 280), Some(Input::Swipe(Swipe::Next)), "80 px: the page turns with the finger down");
        assert_eq!(at(80, 200), None, "the rest of the drag turns no second page");
        assert_eq!(g.sample(100, None), None, "nor does the lift");
    }

    #[test]
    fn a_tap_whose_finger_slides_is_still_a_tap() {
        // On the bench 2 of 15 taps slid past 16 px, and were lost (30.12.2026).
        let mut g = Gestures::new(Ring::Knob);
        assert_eq!(line(&mut g, p(233, 200), p(233 + TAP_PX, 200)), [Input::Press], "across");
        assert_eq!(line(&mut g, p(233, 200), p(225, 170)), [Input::Press], "up");
        let button = p(233, BUTTON_FROM_Y_PX + 5);
        assert_eq!(line(&mut g, button, p(240, BUTTON_FROM_Y_PX - 25)), [Input::Button], "where it landed");
    }

    #[test]
    fn a_half_hearted_swipe_is_neither_a_page_nor_a_press() {
        let mut g = Gestures::new(Ring::Knob);
        assert_eq!(line(&mut g, p(300, 233), p(300 - TAP_PX - 1, 233)), []);
        assert_eq!(line(&mut g, p(300, 233), p(300 - SWIPE_PX + 1, 233)), []);
        // There and back: it was a drag, wherever it lifts.
        g.sample(0, Some(p(300, 233)));
        g.sample(20, Some(p(240, 233)));
        g.sample(40, Some(p(300, 233)));
        assert_eq!(g.sample(60, None), None);
    }

    #[test]
    fn a_flick_past_both_distances_in_one_reading_turns_the_page_at_once() {
        let mut g = Gestures::new(Ring::Knob);
        g.sample(0, Some(p(300, 233)));
        assert_eq!(g.sample(20, Some(p(200, 233))), Some(Input::Swipe(Swipe::Next)));
        assert_eq!(g.sample(40, None), None, "once");
    }

    #[test]
    fn a_held_finger_that_drifts_is_still_a_long_press() {
        let mut g = Gestures::new(Ring::Knob);
        g.sample(0, Some(p(233, 233)));
        g.sample(1_000, Some(p(255, 240)));
        assert_eq!(g.sample(LONG_PRESS_MS, Some(p(258, 240))), Some(Input::LongPress));
    }

    #[test]
    fn a_short_or_steep_drag_in_the_middle_is_nothing() {
        let mut g = Gestures::new(Ring::Glass);
        assert_eq!(line(&mut g, p(260, 233), p(200, 233)), [], "too short");
        assert_eq!(line(&mut g, p(233, 120), p(180, 340)), [], "more down than across");
    }

    #[test]
    fn a_drag_from_the_edge_is_the_ring_not_a_swipe() {
        let mut g = Gestures::new(Ring::Glass);
        let inputs = line(&mut g, p(440, 233), p(300, 120));
        assert!(!inputs.is_empty() && inputs.iter().all(|i| matches!(i, Input::Rotate(_))), "{inputs:?}");
    }

    #[test]
    fn with_a_real_ring_a_drag_from_the_edge_is_a_swipe() {
        let mut g = Gestures::new(Ring::Knob);
        assert_eq!(line(&mut g, p(450, 240), p(280, 250)), [Input::Swipe(Swipe::Next)], "starting at the edge");
        let arc = drag(&mut g, 0, 93, 200.0);
        assert_eq!(arc, [Input::Swipe(Swipe::Previous)], "round the edge heads right first: a page, once");
        assert_eq!(line(&mut g, p(320, 240), p(150, 260)), [Input::Swipe(Swipe::Next)], "across the middle");
    }

    #[test]
    fn turning_back_and_forth_ends_where_it_started() {
        let mut g = Gestures::new(Ring::Glass);
        let mut inputs = Vec::new();
        for (t, deg) in (0..).step_by(20).zip([0.0, 20.0, 40.0, 60.0, 40.0, 20.0, 0.0]) {
            inputs.extend(g.sample(t, Some(on_circle(deg, 200.0))));
        }
        inputs.extend(g.sample(200, None));
        assert_eq!(detents(&inputs), 0);
    }
}
