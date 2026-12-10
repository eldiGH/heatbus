//! Anti-aliased shapes on a [`Frame`]: lines and arcs with round ends, and
//! filled discs. Positions and sizes are in sixteenths of a pixel
//! ([`SUB`]), and the arithmetic is integer: a pixel's coverage falls from
//! full to none across the one pixel that straddles a shape's edge, from
//! its centre's distance to the shape.
//!
//! Angles are whole degrees, clockwise from 3 o'clock, as `y` grows down.

use crate::frame::{COVERED, Frame, Ink};

/// Subpixels to a pixel.
pub const SUB: i32 = 16;

/// sin of 0–90°, scaled by 2¹⁴.
const SIN_Q14: [i32; 91] = [
    0, 286, 572, 857, 1143, 1428, 1713, 1997, 2280, 2563, 2845, 3126, 3406, 3686, 3964, 4240, 4516, 4790, 5063, 5334,
    5604, 5872, 6138, 6402, 6664, 6924, 7182, 7438, 7692, 7943, 8192, 8438, 8682, 8923, 9162, 9397, 9630, 9860, 10087,
    10311, 10531, 10749, 10963, 11174, 11381, 11585, 11786, 11982, 12176, 12365, 12551, 12733, 12911, 13085, 13255,
    13421, 13583, 13741, 13894, 14044, 14189, 14330, 14466, 14598, 14726, 14849, 14968, 15082, 15191, 15296, 15396,
    15491, 15582, 15668, 15749, 15826, 15897, 15964, 16026, 16083, 16135, 16182, 16225, 16262, 16294, 16322, 16344,
    16362, 16374, 16382, 16384,
];
const Q14: i64 = 1 << 14;

/// A point, in subpixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    /// The point `radius` from `self` at `degrees`.
    pub fn at(self, radius: i32, degrees: i32) -> Point {
        let (cos, sin) = direction(degrees);
        Point { x: self.x + (i64::from(radius) * cos / Q14) as i32, y: self.y + (i64::from(radius) * sin / Q14) as i32 }
    }
}

/// (cos, sin) of `degrees`, scaled by 2¹⁴.
fn direction(degrees: i32) -> (i64, i64) {
    let d = degrees.rem_euclid(360);
    let sin = |d: i32| -> i64 {
        let s = match d {
            0..=90 => SIN_Q14[d as usize],
            91..=180 => SIN_Q14[(180 - d) as usize],
            181..=270 => -SIN_Q14[(d - 180) as usize],
            _ => -SIN_Q14[(360 - d) as usize],
        };
        i64::from(s)
    };
    (sin((d + 90) % 360), sin(d))
}

/// Coverage of a pixel whose centre lies `dist_sq` (subpixels squared)
/// from a shape's spine, for a stroke `half` subpixels each side of it.
fn coverage(dist_sq: i64, half: i64) -> u8 {
    let edge = i64::from(SUB) / 2;
    let outer = half + edge;
    if dist_sq >= outer * outer {
        return 0;
    }
    let inner = half - edge;
    if inner > 0 && dist_sq <= inner * inner {
        return COVERED;
    }
    let d = (dist_sq as u64).isqrt() as i64;
    (outer - d).clamp(0, i64::from(COVERED)) as u8
}

/// The pixels whose centres may lie within `reach` subpixels of the box
/// from `min` to `max`, with each pixel's centre in subpixels.
fn pixels(min: Point, max: Point, reach: i32, mut each: impl FnMut(i32, i32, Point)) {
    let lo = |v: i32| (v - reach).div_euclid(SUB);
    let hi = |v: i32| (v + reach).div_euclid(SUB) + 1;
    for y in lo(min.y).max(0)..hi(max.y).min(i32::from(crate::frame::SIZE)) {
        for x in lo(min.x).max(0)..hi(max.x).min(i32::from(crate::frame::SIZE)) {
            each(x, y, Point { x: x * SUB + SUB / 2, y: y * SUB + SUB / 2 });
        }
    }
}

fn dist_sq(a: Point, b: Point) -> i64 {
    let dx = i64::from(a.x - b.x);
    let dy = i64::from(a.y - b.y);
    dx * dx + dy * dy
}

/// A line from `a` to `b`, `width` subpixels wide, with round ends.
pub fn line(frame: &mut Frame, a: Point, b: Point, width: i32, ink: Ink) {
    let half = i64::from(width / 2);
    let (dx, dy) = (i64::from(b.x - a.x), i64::from(b.y - a.y));
    let len_sq = dx * dx + dy * dy;
    let min = Point { x: a.x.min(b.x), y: a.y.min(b.y) };
    let max = Point { x: a.x.max(b.x), y: a.y.max(b.y) };
    pixels(min, max, width / 2 + SUB, |x, y, p| {
        let (px, py) = (i64::from(p.x - a.x), i64::from(p.y - a.y));
        let along = px * dx + py * dy;
        let d_sq = if len_sq == 0 || along <= 0 {
            dist_sq(p, a)
        } else if along >= len_sq {
            dist_sq(p, b)
        } else {
            let cross = px * dy - py * dx;
            cross * cross / len_sq
        };
        frame.plot(x, y, ink, coverage(d_sq, half));
    });
}

/// An arc of the circle around `centre`, from `from` clockwise to `to`
/// degrees (`to` > `from`, at most a full turn on), `width` subpixels wide,
/// with round ends.
pub fn arc(frame: &mut Frame, centre: Point, radius: i32, from: i32, to: i32, width: i32, ink: Ink) {
    // Pieces of at most half a turn, where "between the ends" is two cross
    // products.
    let mut start = from;
    while start < to {
        let end = (start + 180).min(to);
        half_arc(frame, centre, radius, start, end, width, ink);
        start = end;
    }
}

fn half_arc(frame: &mut Frame, centre: Point, radius: i32, from: i32, to: i32, width: i32, ink: Ink) {
    let half = i64::from(width / 2);
    let reach = width / 2 + SUB;
    let (s, e) = (direction(from), direction(to));
    let (a, b) = (centre.at(radius, from), centre.at(radius, to));
    let r = i64::from(radius);
    let (near, far) = ((r - i64::from(reach)).max(0), r + i64::from(reach));
    let min = Point { x: centre.x - radius, y: centre.y - radius };
    let max = Point { x: centre.x + radius, y: centre.y + radius };
    pixels(min, max, reach, |x, y, p| {
        let (vx, vy) = (i64::from(p.x - centre.x), i64::from(p.y - centre.y));
        let v_sq = vx * vx + vy * vy;
        if v_sq < near * near || v_sq > far * far {
            return;
        }
        let between = s.0 * vy - s.1 * vx >= 0 && vx * e.1 - vy * e.0 >= 0;
        let d_sq = if between {
            let d = (v_sq as u64).isqrt() as i64 - r;
            d * d
        } else {
            dist_sq(p, a).min(dist_sq(p, b))
        };
        frame.plot(x, y, ink, coverage(d_sq, half));
    });
}

/// A filled disc.
pub fn disc(frame: &mut Frame, centre: Point, radius: i32, ink: Ink) {
    // A disc is a dot of a stroke as wide as itself.
    let half = i64::from(radius);
    let min = centre;
    pixels(min, min, radius + SUB, |x, y, p| frame.plot(x, y, ink, coverage(dist_sq(p, centre), half)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Frame;

    fn px(x: i32, y: i32) -> Point {
        Point { x: x * SUB + SUB / 2, y: y * SUB + SUB / 2 }
    }

    #[test]
    fn directions_are_clockwise_from_3_oclock() {
        assert_eq!(direction(0), (Q14, 0));
        assert_eq!(direction(90), (0, Q14), "down the screen");
        assert_eq!(direction(180), (-Q14, 0));
        assert_eq!(direction(-90), (0, -Q14));
        assert_eq!(direction(450), direction(90));
    }

    #[test]
    fn a_line_covers_its_width_and_fades_at_the_edge() {
        let mut f = Frame::new();
        line(&mut f, px(10, 20), px(40, 20), 4 * SUB, Ink::WHITE);
        assert_eq!(f.get(25, 20), 15, "on the spine");
        assert_eq!(f.get(25, 21), 15, "inside the width");
        assert!((8..15).contains(&f.get(25, 22)), "the edge pixel is partly lit: {}", f.get(25, 22));
        assert_eq!(f.get(25, 23), 0, "outside");
        assert_eq!(f.get(25, 17), 0);
    }

    #[test]
    fn an_arc_lies_on_its_circle_between_its_ends() {
        let mut f = Frame::new();
        let c = px(100, 100);
        arc(&mut f, c, 50 * SUB, 180, 360, 3 * SUB, Ink::AMBER);
        assert_eq!(f.get(100, 50), 7, "top of the circle, inside the arc");
        assert_eq!(f.get(50, 100), 7, "its start");
        assert_eq!(f.get(100, 150), 0, "bottom, outside the arc");
        assert_eq!(f.get(100, 100), 0, "the centre");
    }

    #[test]
    fn an_arc_over_half_a_turn_is_whole() {
        let mut f = Frame::new();
        let c = px(100, 100);
        arc(&mut f, c, 40 * SUB, 135, 405, 3 * SUB, Ink::WHITE);
        for (x, y) in [(100, 60), (140, 100), (60, 100)] {
            assert_eq!(f.get(x, y), 15, "({x}, {y})");
        }
        assert_eq!(f.get(100, 140), 0, "the gap at the bottom");
    }

    #[test]
    fn a_disc_is_filled() {
        let mut f = Frame::new();
        disc(&mut f, px(30, 30), 5 * SUB, Ink::WHITE);
        assert_eq!(f.get(30, 30), 15);
        assert_eq!(f.get(33, 30), 15);
        assert_eq!(f.get(37, 30), 0);
    }
}
