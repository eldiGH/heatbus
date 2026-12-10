//! Anti-aliased shapes on a [`Frame`]: lines and arcs with round ends, and
//! filled discs. Positions and sizes are in sixteenths of a pixel
//! ([`SUB`]), and the arithmetic is integer: a pixel's coverage falls from
//! full to none across the one pixel that straddles a shape's edge, from
//! its centre's distance to the shape.
//!
//! Angles are whole degrees, clockwise from 3 o'clock, as `y` grows down.
//!
//! Cost matters, as a frame is drawn while the knob turns: a pixel that is
//! fully lit or not lit at all is decided without a division or a square
//! root, and an arc visits only the rows' spans that cross its ring.

use core::ops::Range;

use crate::frame::{COVERED, Frame, Ink, Rect, SIZE};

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
    /// Across, from the left edge.
    pub x: i32,
    /// Down, from the top edge.
    pub y: i32,
}

impl Point {
    /// The point `radius` from `self` at `degrees`.
    #[must_use]
    #[expect(clippy::cast_possible_truncation, reason = "each step is at most `radius`")]
    pub fn at(self, radius: i32, degrees: i32) -> Point {
        let (cos, sin) = direction(degrees);
        Point { x: self.x + (i64::from(radius) * cos / Q14) as i32, y: self.y + (i64::from(radius) * sin / Q14) as i32 }
    }
}

/// (cos, sin) of `degrees`, scaled by 2¹⁴.
fn direction(degrees: i32) -> (i64, i64) {
    let d = degrees.rem_euclid(360).unsigned_abs();
    let sin = |d: u32| -> i64 {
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
    let (outer, inner) = edges(half);
    if dist_sq >= outer * outer {
        return 0;
    }
    if inner > 0 && dist_sq <= inner * inner {
        return COVERED;
    }
    coverage_at(sqrt(dist_sq), half)
}

/// Coverage of a pixel whose centre lies `d` subpixels from a shape's
/// spine: full within the stroke, falling by one level a subpixel across
/// the edge.
fn coverage_at(d: i64, half: i64) -> u8 {
    let (outer, _) = edges(half);
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0..=COVERED")]
    let coverage = (outer - d).clamp(0, i64::from(COVERED)) as u8;
    coverage
}

/// The distances from a spine, for a stroke `half` subpixels each side of
/// it, beyond which a pixel is dark (the first) and within which it is
/// fully lit (the second, if positive).
const fn edges(half: i64) -> (i64, i64) {
    let edge = SUB as i64 / 2;
    (half + edge, half - edge)
}

/// ⌊√v⌋ for v ≥ 0, in 32 bits when it fits, as every squared distance on the
/// panel does: the 64-bit root is several times slower on the MCU.
fn sqrt(v: i64) -> i64 {
    match u32::try_from(v) {
        Ok(v) => i64::from(v.isqrt()),
        Err(_) => v.max(0).isqrt(),
    }
}

/// The pixel rows or columns whose centres may lie between `from` and `to`
/// subpixels, on the panel.
fn span(from: i64, to: i64) -> Range<u16> {
    let size = i64::from(SIZE);
    let lo = from.div_euclid(i64::from(SUB)).clamp(0, size);
    let hi = (to.div_euclid(i64::from(SUB)) + 1).clamp(lo, size);
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "both clamped to 0..=SIZE")]
    let span = lo as u16..hi as u16;
    span
}

/// The centre of pixel `n`, in subpixels.
fn centre_of(n: u16) -> i64 {
    i64::from(n) * i64::from(SUB) + i64::from(SUB / 2)
}

/// `r` within `within`.
fn clip(r: Range<u16>, within: &Range<u16>) -> Range<u16> {
    let start = r.start.max(within.start);
    start..r.end.min(within.end).max(start)
}

/// The squared distance from (`x`, `y`) to `p`, in subpixels.
fn dist_sq(x: i64, y: i64, p: Point) -> i64 {
    (x - i64::from(p.x)).pow(2) + (y - i64::from(p.y)).pow(2)
}

/// What [`fill`] needs of a shape: the pixels to visit, and each one's
/// coverage. A pixel with any coverage lies in the box and in its row's
/// spans; the tests check that against every pixel of the panel.
trait Shape {
    /// The box, as columns and rows.
    fn bounds(&self) -> (Range<u16>, Range<u16>);
    /// The columns of row `y` worth visiting, within the box.
    fn spans(&self, y: u16) -> [Range<u16>; 2];
    /// The coverage of pixel (`x`, `y`), 0 to [`COVERED`].
    fn coverage(&self, x: u16, y: u16) -> u8;
}

/// Draws `shape` in `ink`, within the frame's clip.
fn fill(frame: &mut Frame, shape: &impl Shape, ink: Ink) {
    let shades = ink.shades();
    let Some(r) = rect(shape.bounds()).and_then(|r| r.intersect(frame.clip())) else {
        return;
    };
    let (columns, rows) = (r.x..r.x + r.width, r.y..r.y + r.height);
    for y in rows {
        for x in shape.spans(y).into_iter().flat_map(|s| clip(s, &columns)) {
            let c = shape.coverage(x, y);
            if c != 0 {
                frame.light(x, y, shades[usize::from(c)]);
            }
        }
    }
}

/// Columns and rows as a rectangle; `None` if empty.
fn rect((columns, rows): (Range<u16>, Range<u16>)) -> Option<Rect> {
    let (width, height) = (columns.end.saturating_sub(columns.start), rows.end.saturating_sub(rows.start));
    (width > 0 && height > 0).then_some(Rect { x: columns.start, y: rows.start, width, height })
}

/// The pixels [`line`] may light; `None` if it lights none.
pub fn line_bounds(a: Point, b: Point, width: i32) -> Option<Rect> {
    rect(Segment::new(a, b, width).bounds())
}

/// The pixels [`arc`] may light; `None` if it lights none.
pub fn arc_bounds(centre: Point, radius: i32, from: i32, to: i32, width: i32) -> Option<Rect> {
    if to > from { rect(Arc::new(centre, radius, from, to, width).bounds()) } else { None }
}

/// The pixels [`disc`] may light; `None` if it lights none.
pub fn disc_bounds(centre: Point, radius: i32) -> Option<Rect> {
    rect(Disc { centre: (i64::from(centre.x), i64::from(centre.y)), radius: i64::from(radius) }.bounds())
}

/// A line from `a` to `b`, `width` subpixels wide, with round ends.
pub fn line(frame: &mut Frame, a: Point, b: Point, width: i32, ink: Ink) {
    fill(frame, &Segment::new(a, b, width), ink);
}

/// A segment with round ends.
struct Segment {
    a: (i64, i64),
    /// From `a` to the other end.
    d: (i64, i64),
    len_sq: i64,
    /// ⌊length⌋.
    len: i64,
    half: i64,
    /// How far from the spine a pixel's centre may be and still be lit,
    /// with a margin.
    reach: i64,
    /// Beside the segment the distance is |cross| / length: |cross| at and
    /// beyond `dark_from` is dark, below `lit_below` fully lit, so most
    /// pixels need no division.
    dark_from: i64,
    lit_below: i64,
}

impl Segment {
    fn new(a: Point, b: Point, width: i32) -> Segment {
        let half = i64::from(width / 2);
        let (outer, inner) = edges(half);
        let a = (i64::from(a.x), i64::from(a.y));
        let d = (i64::from(b.x) - a.0, i64::from(b.y) - a.1);
        let len_sq = d.0 * d.0 + d.1 * d.1;
        let len = sqrt(len_sq);
        let reach = i64::from(width / 2 + SUB);
        Segment { a, d, len_sq, len, half, reach, dark_from: outer * len, lit_below: (inner + 1) * len }
    }

    /// Where row `py` subpixels below `a` crosses the band within `reach`
    /// of the line through the segment: x from `a`, widened a subpixel each
    /// side. `None` if it misses; the whole row if the sums do not fit 32
    /// bits.
    fn crossing(&self, py: i64) -> Option<Range<i64>> {
        const WHOLE_ROW: Range<i64> = i64::MIN / 4..i64::MAX / 4;
        let (dx, dy) = self.d;
        // |px·dy − py·dx| ≤ reach · length.
        let (centre, band) = (py * dx, self.reach * self.len);
        if dy == 0 {
            return (centre.abs() <= band).then_some(WHOLE_ROW);
        }
        // In 32 bits the division is one instruction on the MCU.
        let (Ok(lo), Ok(hi), Ok(dy)) = (i32::try_from(centre - band), i32::try_from(centre + band), i32::try_from(dy))
        else {
            return Some(WHOLE_ROW);
        };
        let (l, r) = (i64::from(lo / dy), i64::from(hi / dy));
        Some(l.min(r) - 1..l.max(r) + 1)
    }
}

impl Shape for Segment {
    fn bounds(&self) -> (Range<u16>, Range<u16>) {
        let ((ax, ay), (dx, dy), reach) = (self.a, self.d, self.reach);
        (span(ax.min(ax + dx) - reach, ax.max(ax + dx) + reach), span(ay.min(ay + dy) - reach, ay.max(ay + dy) + reach))
    }

    fn spans(&self, y: u16) -> [Range<u16>; 2] {
        let ((ax, ay), (dx, dy), reach) = (self.a, self.d, self.reach);
        let cy = centre_of(y);
        let mut hull = self.crossing(cy - ay).map(|r| (ax + r.start, ax + r.end));
        // The round ends.
        for (ex, ey) in [(ax, ay), (ax + dx, ay + dy)] {
            if (cy - ey).abs() <= reach {
                let (from, to) = hull.map_or((i64::MAX, i64::MIN), |h| h);
                hull = Some((from.min(ex - reach), to.max(ex + reach)));
            }
        }
        let (columns, _) = self.bounds();
        [hull.map_or(0..0, |(from, to)| clip(span(from, to), &columns)), 0..0]
    }

    fn coverage(&self, x: u16, y: u16) -> u8 {
        let ((ax, ay), (dx, dy)) = (self.a, self.d);
        let (px, py) = (centre_of(x) - ax, centre_of(y) - ay);
        let along = px * dx + py * dy;
        if self.len_sq == 0 || along <= 0 {
            coverage(px * px + py * py, self.half)
        } else if along >= self.len_sq {
            coverage((px - dx).pow(2) + (py - dy).pow(2), self.half)
        } else {
            let cross = (px * dy - py * dx).abs();
            if cross >= self.dark_from {
                0
            } else if cross < self.lit_below {
                COVERED
            } else {
                coverage_at(cross / self.len, self.half)
            }
        }
    }
}

/// An arc of the circle around `centre`, from `from` clockwise to `to`
/// degrees (`to` > `from`; a sweep past a full turn is a full turn),
/// `width` subpixels wide, with round ends.
pub fn arc(frame: &mut Frame, centre: Point, radius: i32, from: i32, to: i32, width: i32, ink: Ink) {
    if to > from {
        fill(frame, &Arc::new(centre, radius, from, to, width), ink);
    }
}

/// An arc with round ends.
struct Arc {
    centre: (i64, i64),
    radius: i64,
    half: i64,
    /// The directions of the ends, from `direction`.
    start: (i64, i64),
    end: (i64, i64),
    /// The ends.
    a: Point,
    b: Point,
    /// More than half a turn.
    long: bool,
    /// The squared distances from the centre between which a pixel may be
    /// lit.
    near_sq: i64,
    far_sq: i64,
    /// Between the ends the distance is |⌊√v⌋ − r|, within the stroke's
    /// full width exactly when v lies here: no square root for those pixels.
    lit: Range<i64>,
    columns: Range<u16>,
    rows: Range<u16>,
}

impl Arc {
    fn new(centre: Point, radius: i32, from: i32, to: i32, width: i32) -> Arc {
        let to = from + (to - from).min(360);
        let half = i64::from(width / 2);
        let (_, inner) = edges(half);
        let reach = i64::from(width / 2 + SUB);
        let r = i64::from(radius);
        let (a, b) = (centre.at(radius, from), centre.at(radius, to));
        // The box: the ends, and the circle's extremes the arc passes.
        let (mut min, mut max) = ((a.x.min(b.x), a.y.min(b.y)), (a.x.max(b.x), a.y.max(b.y)));
        for k in (from.div_euclid(90) + 1)..=(to.div_euclid(90)) {
            let p = centre.at(radius, k * 90);
            (min, max) = ((min.0.min(p.x), min.1.min(p.y)), (max.0.max(p.x), max.1.max(p.y)));
        }
        Arc {
            centre: (i64::from(centre.x), i64::from(centre.y)),
            radius: r,
            half,
            start: direction(from),
            end: direction(to),
            a,
            b,
            long: to - from > 180,
            near_sq: (r - reach).max(0).pow(2),
            far_sq: (r + reach).pow(2),
            lit: if inner > 0 && r >= inner { (r - inner).pow(2)..(r + inner + 1).pow(2) } else { 0..0 },
            columns: span(i64::from(min.0) - reach, i64::from(max.0) + reach),
            rows: span(i64::from(min.1) - reach, i64::from(max.1) + reach),
        }
    }

    /// Whether the direction (`vx`, `vy`) lies between the ends: two cross
    /// products for at most half a turn, else outside the gap, which is less.
    fn between(&self, vx: i64, vy: i64) -> bool {
        let cross = |u: (i64, i64)| u.0 * vy - u.1 * vx;
        if self.long {
            !(cross(self.end) > 0 && cross(self.start) < 0)
        } else {
            cross(self.start) >= 0 && cross(self.end) <= 0
        }
    }
}

impl Shape for Arc {
    fn bounds(&self) -> (Range<u16>, Range<u16>) {
        (self.columns.clone(), self.rows.clone())
    }

    fn spans(&self, y: u16) -> [Range<u16>; 2] {
        let (cx, cy) = self.centre;
        let vy_sq = (centre_of(y) - cy).pow(2);
        if vy_sq > self.far_sq {
            return [0..0, 0..0];
        }
        // The ring crosses the row where near² ≤ vx² + vy² ≤ far²; the
        // roots round towards more pixels.
        let outer = sqrt(self.far_sq - vy_sq);
        let inner = if self.near_sq > vy_sq { sqrt(self.near_sq - vy_sq) } else { 0 };
        let left = clip(span(cx - outer, cx - inner), &self.columns);
        let right = clip(span(cx + inner, cx + outer), &self.columns);
        let right = right.start.max(left.end)..right.end.max(left.end);
        [left, right]
    }

    fn coverage(&self, x: u16, y: u16) -> u8 {
        let (cx, cy) = self.centre;
        let (vx, vy) = (centre_of(x) - cx, centre_of(y) - cy);
        let v_sq = vx * vx + vy * vy;
        if v_sq < self.near_sq || v_sq > self.far_sq {
            0
        } else if !self.between(vx, vy) {
            let (x, y) = (centre_of(x), centre_of(y));
            coverage(dist_sq(x, y, self.a).min(dist_sq(x, y, self.b)), self.half)
        } else if self.lit.contains(&v_sq) {
            COVERED
        } else {
            coverage_at((sqrt(v_sq) - self.radius).abs(), self.half)
        }
    }
}

/// A filled disc.
pub fn disc(frame: &mut Frame, centre: Point, radius: i32, ink: Ink) {
    fill(frame, &Disc { centre: (i64::from(centre.x), i64::from(centre.y)), radius: i64::from(radius) }, ink);
}

/// A filled disc: a dot of a stroke as wide as itself.
struct Disc {
    centre: (i64, i64),
    radius: i64,
}

impl Shape for Disc {
    fn bounds(&self) -> (Range<u16>, Range<u16>) {
        let ((cx, cy), reach) = (self.centre, self.radius + i64::from(SUB));
        (span(cx - reach, cx + reach), span(cy - reach, cy + reach))
    }

    fn spans(&self, _: u16) -> [Range<u16>; 2] {
        [self.bounds().0, 0..0]
    }

    fn coverage(&self, x: u16, y: u16) -> u8 {
        let (cx, cy) = self.centre;
        coverage((centre_of(x) - cx).pow(2) + (centre_of(y) - cy).pow(2), self.radius)
    }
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
        arc(&mut f, c, 50 * SUB, 180, 360, 3 * SUB, Ink::ACCENT);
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

    /// Every pixel `shape` lights lies in its box and its row's spans.
    fn visits_all_it_lights(shape: &impl Shape, what: &str) {
        let (columns, rows) = shape.bounds();
        for y in 0..SIZE {
            let spans = shape.spans(y);
            for x in 0..SIZE {
                if shape.coverage(x, y) != 0 {
                    assert!(
                        rows.contains(&y) && columns.contains(&x) && spans.iter().any(|s| s.contains(&x)),
                        "{what}: ({x}, {y}) is lit but not visited"
                    );
                }
            }
        }
    }

    #[test]
    fn lines_visit_every_pixel_they_light() {
        let c = px(233, 233);
        for degrees in (0..360).step_by(23).chain([0, 45, 90, 180, 270]) {
            for (length, width) in [(0, 6), (1, 3), (12, 8), (150, 4), (300, 12)] {
                let b = c.at(length * SUB, degrees);
                visits_all_it_lights(&Segment::new(c, b, width * SUB), &format!("line {degrees}° {length} px"));
            }
        }
        // Off the panel's edge.
        visits_all_it_lights(&Segment::new(px(-50, 10), px(500, 470), 5 * SUB), "across the panel");
    }

    #[test]
    fn arcs_visit_every_pixel_they_light() {
        let c = px(233, 233);
        for (from, to) in [(135, 405), (135, 136), (135, 300), (0, 90), (80, 100), (170, 190), (-30, 330), (10, 200)] {
            for (radius, width) in [(213, 4), (213, 8), (30, 7), (2, 3)] {
                visits_all_it_lights(
                    &Arc::new(c, radius * SUB, from, to, width * SUB),
                    &format!("arc {from}–{to}° r {radius}"),
                );
            }
        }
        visits_all_it_lights(&Arc::new(px(10, 20), 40 * SUB, 0, 360, 5 * SUB), "past the corner");
    }

    #[test]
    fn discs_visit_every_pixel_they_light() {
        visits_all_it_lights(&Disc { centre: (233 * 16 + 3, 100 * 16), radius: 9 * 16 }, "disc");
        visits_all_it_lights(&Disc { centre: (0, 0), radius: 9 * 16 }, "disc in the corner");
    }
}
