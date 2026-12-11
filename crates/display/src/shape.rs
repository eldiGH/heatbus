//! Anti-aliased shapes on a [`Frame`]: lines and arcs with round ends, and
//! filled discs. Positions and sizes are in sixteenths of a pixel
//! ([`SUB`]), and the arithmetic is integer: a pixel's coverage falls from
//! full to none across the one pixel that straddles a shape's edge, from
//! its centre's distance to the shape.
//!
//! Angles are whole degrees, clockwise from 3 o'clock, as `y` grows down.
//!
//! Cost matters, as a frame is drawn while the knob turns:
//! - No pixel needs a division or a square root, which the MCU does in
//!   software (a 64-bit division took 0.9 µs, a square root 0.45 µs, on the
//!   bench). Each shape works out once where its edge's coverage steps down
//!   (`Ramp`), and a pixel compares its distance, squared or scaled,
//!   against those steps.
//! - A pixel's arithmetic is 32-bit, which the MCU multiplies in a cycle: a
//!   shape is drawn only within [`MARGIN`] of the panel, where every
//!   squared distance and cross product fits.
//! - An arc visits only the rows' spans that cross its ring, and a whole
//!   circle skips the test for lying between its ends.
//! - A shape's box is worked out before the shape, which costs more (its
//!   steps are 64-bit sums and products, slow on the MCU), so a shape
//!   outside the frame's clip is never built, and its bounds need none.
//!   A changed rectangle draws the whole scene clipped to it; building
//!   every glyph's strokes for each cost about 0.8 ms (bench, 2026-12-11).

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
const Q14: i32 = 1 << 14;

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
        let step = |unit: i32| (i64::from(radius) * i64::from(unit) / i64::from(Q14)) as i32;
        Point { x: self.x + step(cos), y: self.y + step(sin) }
    }
}

/// (cos, sin) of `degrees`, scaled by 2¹⁴.
fn direction(degrees: i32) -> (i32, i32) {
    let d = degrees.rem_euclid(360).unsigned_abs();
    let sin = |d: u32| -> i32 {
        match d {
            0..=90 => SIN_Q14[d as usize],
            91..=180 => SIN_Q14[(180 - d) as usize],
            181..=270 => -SIN_Q14[(d - 180) as usize],
            _ => -SIN_Q14[(360 - d) as usize],
        }
    };
    (sin((d + 90) % 360), sin(d))
}

/// How far beyond the panel's edges a shape's points may lie, in subpixels
/// (500 px), and how large its radius and width may be. Within it every
/// difference between two of a shape's coordinates, or between one and a
/// pixel's centre, is below 2¹⁵, so a squared distance or a cross product
/// of two (also with a direction, below 2¹⁴) fits 32 bits. A shape reaching
/// further is not drawn; the screens' shapes lie on the panel
/// (`shapes_at_the_margin_fit_32_bits`).
pub const MARGIN: i32 = 500 * SUB;

/// The panel's width and height, in subpixels.
const PANEL: i32 = SIZE as i32 * SUB;

/// Whether `p` lies within [`MARGIN`] of the panel.
fn near_panel(p: Point) -> bool {
    let window = -MARGIN..=PANEL + MARGIN;
    window.contains(&p.x) && window.contains(&p.y)
}

/// Whether a radius or a width is within [`MARGIN`].
fn modest(size: i32) -> bool {
    (0..=MARGIN).contains(&size)
}

/// Coverage of a pixel whose centre lies `d` subpixels from a shape's
/// spine, for a stroke `half` subpixels each side of it: full within the
/// stroke, falling by one level a subpixel across the edge. What a
/// [`Ramp`] gives without computing `d`.
#[cfg(test)]
fn coverage_at(d: i32, half: i32) -> u8 {
    let (outer, _) = edges(half);
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0..=COVERED")]
    let coverage = (outer - d).clamp(0, i32::from(COVERED)) as u8;
    coverage
}

/// Where a stroke's edge steps down, as thresholds on a measure that grows
/// with the distance from its spine (`d` = ⌊√m⌋, or ⌊m / length⌋): a pixel's
/// coverage is how many thresholds its measure lies below, exactly
/// `coverage_at(d)`, found in four comparisons instead of a square root or
/// a division per pixel.
struct Ramp([i32; COVERED as usize]);

impl Ramp {
    /// For a stroke `half` subpixels each side of its spine, and `bound` as
    /// the least measure whose distance reaches `n`: the step to coverage
    /// `k` (1 to [`COVERED`]) lies where ⌊distance⌋ passes `outer` − `k`, so
    /// at `bound(outer − k + 1)`. Worked out in 64 bits; within [`MARGIN`]
    /// each fits 32.
    fn new(half: i32, bound: impl Fn(i64) -> i64) -> Ramp {
        let (outer, _) = edges(half);
        let mut steps = [0; COVERED as usize];
        for (step, n) in steps.iter_mut().zip((0..=i64::from(outer)).rev().chain(core::iter::repeat(0))) {
            *step = narrow(bound(n));
        }
        Ramp(steps)
    }

    /// For `m` = the squared distance: ⌊√m⌋ < n where m < n².
    fn squared(half: i32) -> Ramp {
        Ramp::new(half, |n| n * n)
    }

    /// The coverage of a pixel whose measure is `m`.
    #[inline]
    fn level(&self, m: i32) -> u8 {
        let steps = &self.0;
        if m >= steps[0] {
            0
        } else if m < steps[steps.len() - 1] {
            COVERED
        } else {
            #[expect(clippy::cast_possible_truncation, reason = "at most COVERED")]
            let level = steps.partition_point(|&t| m < t) as u8;
            level
        }
    }
}

/// `v` in 32 bits, saturated: what a value beyond them is compared as.
fn narrow(v: i64) -> i32 {
    i32::try_from(v).unwrap_or(if v < 0 { i32::MIN } else { i32::MAX })
}

/// The distances from a spine, for a stroke `half` subpixels each side of
/// it, beyond which a pixel is dark (the first) and within which it is
/// fully lit (the second, if positive).
const fn edges(half: i32) -> (i32, i32) {
    let edge = SUB / 2;
    (half + edge, half - edge)
}

/// ⌊√v⌋, 0 for v < 0.
fn sqrt(v: i32) -> i32 {
    u32::try_from(v).map_or(0, |v| v.isqrt().cast_signed())
}

/// The pixel rows or columns whose centres may lie between `from` and `to`
/// subpixels, on the panel.
fn span(from: i32, to: i32) -> Range<u16> {
    let size = i32::from(SIZE);
    let lo = from.div_euclid(SUB).clamp(0, size);
    let hi = (to.div_euclid(SUB) + 1).clamp(lo, size);
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "both clamped to 0..=SIZE")]
    let span = lo as u16..hi as u16;
    span
}

/// The centre of pixel `n`, in subpixels.
fn centre_of(n: u16) -> i32 {
    i32::from(n) * SUB + SUB / 2
}

/// `r` within `within`.
fn clip(r: Range<u16>, within: &Range<u16>) -> Range<u16> {
    let start = r.start.max(within.start);
    start..r.end.min(within.end).max(start)
}

/// The squared distance from (`x`, `y`) to `p`, in subpixels.
const fn dist_sq(x: i32, y: i32, p: Point) -> i32 {
    (x - p.x).pow(2) + (y - p.y).pow(2)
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

/// How far from its spine a stroke `width` subpixels wide may light a
/// pixel's centre: half its width, and a subpixel for the edge's shading.
const fn reach(width: i32) -> i32 {
    width / 2 + SUB
}

/// The pixels whose centres lie within `reach` subpixels of the box from
/// `lo` to `hi`, as columns and rows.
fn box_of(lo: (i32, i32), hi: (i32, i32), reach: i32) -> (Range<u16>, Range<u16>) {
    (span(lo.0 - reach, hi.0 + reach), span(lo.1 - reach, hi.1 + reach))
}

/// Whether the box `within` meets the frame's clip: a shape outside it is
/// not built.
fn shows(frame: &Frame, within: Option<(Range<u16>, Range<u16>)>) -> bool {
    within.and_then(rect).is_some_and(|r| r.intersect(frame.clip()).is_some())
}

/// Draws `shape` in `ink`, within the frame's clip.
fn fill(frame: &mut Frame, shape: &impl Shape, ink: Ink) {
    let shades = ink.shades();
    let Some(r) = rect(shape.bounds()).and_then(|r| r.intersect(frame.clip())) else {
        return;
    };
    let (columns, rows) = (r.x..r.x + r.width, r.y..r.y + r.height);
    for y in frame.rows().within(rows) {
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

/// The pixels [`line()`] may light; `None` if it lights none.
pub fn line_bounds(a: Point, b: Point, width: i32) -> Option<Rect> {
    line_box(a, b, width).and_then(rect)
}

/// The pixels [`arc`] may light; `None` if it lights none.
pub fn arc_bounds(centre: Point, radius: i32, from: i32, to: i32, width: i32) -> Option<Rect> {
    arc_box(centre, radius, from, to, width).and_then(|a| rect((a.columns, a.rows)))
}

/// The pixels [`disc`] may light; `None` if it lights none.
pub fn disc_bounds(centre: Point, radius: i32) -> Option<Rect> {
    disc_box(centre, radius).and_then(rect)
}

/// A line from `a` to `b`, `width` subpixels wide, with round ends; nothing
/// beyond [`MARGIN`].
pub fn line(frame: &mut Frame, a: Point, b: Point, width: i32, ink: Ink) {
    if shows(frame, line_box(a, b, width))
        && let Some(segment) = Segment::new(a, b, width)
    {
        fill(frame, &segment, ink);
    }
}

/// The box of [`line()`]'s pixels, as [`Segment::bounds`] gives it; `None`
/// beyond [`MARGIN`], where no segment is built.
fn line_box(a: Point, b: Point, width: i32) -> Option<(Range<u16>, Range<u16>)> {
    (near_panel(a) && near_panel(b) && modest(width))
        .then(|| box_of((a.x.min(b.x), a.y.min(b.y)), (a.x.max(b.x), a.y.max(b.y)), reach(width)))
}

/// A segment with round ends.
struct Segment {
    a: (i32, i32),
    /// From `a` to the other end.
    d: (i32, i32),
    len_sq: i32,
    /// ⌊length⌋.
    len: i32,
    /// How far from the spine a pixel's centre may be and still be lit,
    /// with a margin.
    reach: i32,
    /// Beside the segment the distance is ⌊|cross| / ⌊length⌋⌋: its steps
    /// as |cross|.
    side: Ramp,
    /// Past the ends, the squared distance to the nearer one.
    ends: Ramp,
}

impl Segment {
    /// `None` beyond [`MARGIN`].
    fn new(a: Point, b: Point, width: i32) -> Option<Segment> {
        if !(near_panel(a) && near_panel(b) && modest(width)) {
            return None;
        }
        let half = width / 2;
        let d = (b.x - a.x, b.y - a.y);
        let len_sq = d.0 * d.0 + d.1 * d.1;
        let len = sqrt(len_sq);
        let side = Ramp::new(half, |n| n * i64::from(len));
        Some(Segment { a: (a.x, a.y), d, len_sq, len, reach: reach(width), side, ends: Ramp::squared(half) })
    }

    /// Where row `py` subpixels below `a` crosses the band within `reach`
    /// of the line through the segment: x from `a`, widened a subpixel each
    /// side. `None` if it misses.
    fn crossing(&self, py: i32) -> Option<Range<i32>> {
        const WHOLE_ROW: Range<i32> = i32::MIN / 4..i32::MAX / 4;
        let (dx, dy) = self.d;
        // |px·dy − py·dx| ≤ reach · length.
        let (centre, band) = (py * dx, self.reach * self.len);
        if dy == 0 {
            return (centre.abs() <= band).then_some(WHOLE_ROW);
        }
        let (l, r) = ((centre - band) / dy, (centre + band) / dy);
        Some(l.min(r) - 1..l.max(r) + 1)
    }
}

impl Shape for Segment {
    fn bounds(&self) -> (Range<u16>, Range<u16>) {
        let ((ax, ay), (dx, dy)) = (self.a, self.d);
        box_of((ax.min(ax + dx), ay.min(ay + dy)), (ax.max(ax + dx), ay.max(ay + dy)), self.reach)
    }

    fn spans(&self, y: u16) -> [Range<u16>; 2] {
        let ((ax, ay), (dx, dy), reach) = (self.a, self.d, self.reach);
        let cy = centre_of(y);
        let mut hull = self.crossing(cy - ay).map(|r| (ax + r.start, ax + r.end));
        // The round ends.
        for (ex, ey) in [(ax, ay), (ax + dx, ay + dy)] {
            if (cy - ey).abs() <= reach {
                let (from, to) = hull.map_or((i32::MAX, i32::MIN), |h| h);
                hull = Some((from.min(ex - reach), to.max(ex + reach)));
            }
        }
        let (columns, _) = self.bounds();
        [hull.map_or(0..0, |(from, to)| clip(span(from, to), &columns)), 0..0]
    }

    #[inline]
    fn coverage(&self, x: u16, y: u16) -> u8 {
        let ((ax, ay), (dx, dy)) = (self.a, self.d);
        let (px, py) = (centre_of(x) - ax, centre_of(y) - ay);
        let along = px * dx + py * dy;
        if self.len_sq == 0 || along <= 0 {
            self.ends.level(px * px + py * py)
        } else if along >= self.len_sq {
            self.ends.level((px - dx).pow(2) + (py - dy).pow(2))
        } else {
            self.side.level((px * dy - py * dx).abs())
        }
    }
}

/// An arc of the circle around `centre`, from `from` clockwise to `to`
/// degrees (`to` > `from`; a sweep past a full turn is a full turn),
/// `width` subpixels wide, with round ends; nothing beyond [`MARGIN`].
pub fn arc(frame: &mut Frame, centre: Point, radius: i32, from: i32, to: i32, width: i32, ink: Ink) {
    let reach = reach(width);
    // The whole circle's box first, cheaper than the arc's.
    let circle = (near_panel(centre) && modest(radius) && modest(width))
        .then(|| box_of((centre.x, centre.y), (centre.x, centre.y), radius + reach));
    if shows(frame, circle)
        && let Some(arc) = Arc::new(centre, radius, from, to, width)
    {
        fill(frame, &arc, ink);
    }
}

/// Where an arc lies, worked out before the rest of it: `to` within a
/// turn of `from`, the ends, and the box of its pixels.
struct ArcBox {
    to: i32,
    a: Point,
    b: Point,
    columns: Range<u16>,
    rows: Range<u16>,
}

/// `None` unless `to` > `from`, and beyond [`MARGIN`], where no arc is
/// built.
fn arc_box(centre: Point, radius: i32, from: i32, to: i32, width: i32) -> Option<ArcBox> {
    if to <= from || !(near_panel(centre) && modest(radius) && modest(width)) {
        return None;
    }
    let to = from + (to - from).min(360);
    let (a, b) = (centre.at(radius, from), centre.at(radius, to));
    if !(near_panel(a) && near_panel(b)) {
        return None;
    }
    // The ends, and the circle's extremes the arc passes.
    let (mut min, mut max) = ((a.x.min(b.x), a.y.min(b.y)), (a.x.max(b.x), a.y.max(b.y)));
    for k in (from.div_euclid(90) + 1)..=(to.div_euclid(90)) {
        let p = centre.at(radius, k * 90);
        (min, max) = ((min.0.min(p.x), min.1.min(p.y)), (max.0.max(p.x), max.1.max(p.y)));
    }
    let (columns, rows) = box_of(min, max, reach(width));
    Some(ArcBox { to, a, b, columns, rows })
}

/// An arc with round ends.
struct Arc {
    centre: (i32, i32),
    /// The directions of the ends, from `direction`.
    start: (i32, i32),
    end: (i32, i32),
    /// The ends.
    a: Point,
    b: Point,
    /// More than half a turn.
    long: bool,
    /// A whole turn: every direction lies between the ends.
    whole: bool,
    /// The squared distances from the centre between which a pixel may be
    /// lit.
    near_sq: i32,
    far_sq: i32,
    /// Between the ends the distance is |⌊√v⌋ − r|, within the stroke's
    /// full width exactly when v lies here.
    lit: Range<i32>,
    /// r², where ⌊√v⌋ reaches r.
    radius_sq: i32,
    /// Where ⌊√v⌋ ≥ r, its steps as v.
    outside: Ramp,
    /// Where ⌊√v⌋ < r, its steps as −v: ⌊√v⌋ ≥ r − outer + k, so
    /// v ≥ (r − outer + k)², is −v < 1 − (r − outer + k)².
    inside: Ramp,
    /// Past the ends, the squared distance to the nearer one.
    ends: Ramp,
    columns: Range<u16>,
    rows: Range<u16>,
}

impl Arc {
    /// `None` unless `to` > `from`, and beyond [`MARGIN`].
    fn new(centre: Point, radius: i32, from: i32, to: i32, width: i32) -> Option<Arc> {
        let ArcBox { to, a, b, columns, rows } = arc_box(centre, radius, from, to, width)?;
        let half = width / 2;
        let (_, inner) = edges(half);
        let reach = reach(width);
        let r = radius;
        Some(Arc {
            centre: (centre.x, centre.y),
            start: direction(from),
            end: direction(to),
            a,
            b,
            long: to - from > 180,
            whole: to - from >= 360,
            near_sq: (r - reach).max(0).pow(2),
            far_sq: (r + reach).pow(2),
            lit: if inner > 0 && r >= inner { (r - inner).pow(2)..(r + inner + 1).pow(2) } else { 0..0 },
            // Steps at ⌊√v⌋ − r = n, and at r − ⌊√v⌋ = n (n = outer − k + 1).
            radius_sq: r * r,
            outside: Ramp::new(half, |n| (i64::from(r) + n).pow(2)),
            inside: Ramp::new(half, |n| 1 - (i64::from(r) - n + 1).max(0).pow(2)),
            ends: Ramp::squared(half),
            columns,
            rows,
        })
    }

    /// Whether the direction (`vx`, `vy`) lies between the ends: two cross
    /// products for at most half a turn, else outside the gap, which is less.
    #[inline]
    fn between(&self, vx: i32, vy: i32) -> bool {
        let cross = |u: (i32, i32)| u.0 * vy - u.1 * vx;
        if self.whole {
            true
        } else if self.long {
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

    #[inline]
    fn coverage(&self, x: u16, y: u16) -> u8 {
        let (cx, cy) = self.centre;
        let (vx, vy) = (centre_of(x) - cx, centre_of(y) - cy);
        let v_sq = vx * vx + vy * vy;
        if v_sq < self.near_sq || v_sq > self.far_sq {
            0
        } else if !self.between(vx, vy) {
            let (x, y) = (centre_of(x), centre_of(y));
            self.ends.level(dist_sq(x, y, self.a).min(dist_sq(x, y, self.b)))
        } else if self.lit.contains(&v_sq) {
            COVERED
        } else if v_sq >= self.radius_sq {
            self.outside.level(v_sq)
        } else {
            self.inside.level(-v_sq)
        }
    }
}

/// A filled disc; nothing beyond [`MARGIN`].
pub fn disc(frame: &mut Frame, centre: Point, radius: i32, ink: Ink) {
    if shows(frame, disc_box(centre, radius))
        && let Some(disc) = Disc::new(centre, radius)
    {
        fill(frame, &disc, ink);
    }
}

/// The box of [`disc`]'s pixels, as [`Disc::bounds`] gives it; `None`
/// beyond [`MARGIN`], where no disc is built.
fn disc_box(centre: Point, radius: i32) -> Option<(Range<u16>, Range<u16>)> {
    (near_panel(centre) && modest(radius)).then(|| box_of((centre.x, centre.y), (centre.x, centre.y), radius + SUB))
}

/// A filled disc: a dot of a stroke as wide as itself.
struct Disc {
    centre: (i32, i32),
    radius: i32,
    /// The squared distance from the centre.
    edge: Ramp,
}

impl Disc {
    /// `None` beyond [`MARGIN`].
    fn new(centre: Point, radius: i32) -> Option<Disc> {
        (near_panel(centre) && modest(radius)).then(|| Disc {
            centre: (centre.x, centre.y),
            radius,
            edge: Ramp::squared(radius),
        })
    }
}

impl Shape for Disc {
    fn bounds(&self) -> (Range<u16>, Range<u16>) {
        box_of(self.centre, self.centre, self.radius + SUB)
    }

    fn spans(&self, _: u16) -> [Range<u16>; 2] {
        [self.bounds().0, 0..0]
    }

    #[inline]
    fn coverage(&self, x: u16, y: u16) -> u8 {
        let (cx, cy) = self.centre;
        self.edge.level((centre_of(x) - cx).pow(2) + (centre_of(y) - cy).pow(2))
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
                visits_all_it_lights(
                    &Segment::new(c, b, width * SUB).unwrap(),
                    &format!("line {degrees}° {length} px"),
                );
            }
        }
        // Off the panel's edge.
        visits_all_it_lights(&Segment::new(px(-50, 10), px(500, 470), 5 * SUB).unwrap(), "across the panel");
    }

    #[test]
    fn arcs_visit_every_pixel_they_light() {
        let c = px(233, 233);
        for (from, to) in [(135, 405), (135, 136), (135, 300), (0, 90), (80, 100), (170, 190), (-30, 330), (10, 200)] {
            for (radius, width) in [(213, 4), (213, 8), (30, 7), (2, 3)] {
                visits_all_it_lights(
                    &Arc::new(c, radius * SUB, from, to, width * SUB).unwrap(),
                    &format!("arc {from}–{to}° r {radius}"),
                );
            }
        }
        visits_all_it_lights(&Arc::new(px(10, 20), 40 * SUB, 0, 360, 5 * SUB).unwrap(), "past the corner");
    }

    #[test]
    fn discs_visit_every_pixel_they_light() {
        visits_all_it_lights(&Disc::new(Point { x: 233 * 16 + 3, y: 100 * 16 }, 9 * 16).unwrap(), "disc");
        visits_all_it_lights(&Disc::new(Point { x: 0, y: 0 }, 9 * 16).unwrap(), "disc in the corner");
    }

    /// The coverage before ramps: a square root or a division per pixel.
    fn coverage_by_root(dist_sq: i32, half: i32) -> u8 {
        coverage_at(sqrt(dist_sq), half)
    }

    #[test]
    fn ramps_give_what_roots_and_divisions_give() {
        for half in [0, 1, 7, 8, 9, 15, 24, 40, 100] {
            let ramp = Ramp::squared(half);
            for m in 0..(half + 40).pow(2) {
                assert_eq!(ramp.level(m), coverage_by_root(m, half), "squared, half {half}, m {m}");
            }
            for len in [1, 2, 7, 16, 100, 3_000] {
                let ramp = Ramp::new(half, |n| n * i64::from(len));
                for cross in 0..(half + 40) * len {
                    assert_eq!(ramp.level(cross), coverage_at(cross / len, half), "half {half}, len {len}, {cross}");
                }
            }
        }
    }

    #[test]
    fn arcs_shade_as_their_distance_says() {
        for (radius, width) in [(0, 3), (2, 3), (10, 1), (30, 7), (213, 4), (213, 8), (500, 9)] {
            let a = Arc::new(Point { x: 0, y: 0 }, radius * SUB, 0, 360, width * SUB).unwrap();
            let (r, half) = (radius * SUB, width * SUB / 2);
            for v in a.near_sq..=a.far_sq {
                let want = coverage_at((sqrt(v) - r).abs(), half);
                let got = if a.lit.contains(&v) {
                    COVERED
                } else if v >= a.radius_sq {
                    a.outside.level(v)
                } else {
                    a.inside.level(-v)
                };
                assert_eq!(got, want, "radius {radius}, width {width}, v {v}");
            }
        }
    }

    /// The largest shapes [`MARGIN`] lets through, drawn over the whole
    /// panel with overflow checks on: nothing overflows 32 bits.
    #[test]
    fn shapes_at_the_margin_fit_32_bits() {
        let (lo, hi) = (-MARGIN, PANEL + MARGIN);
        let corners = [Point { x: lo, y: lo }, Point { x: hi, y: lo }, Point { x: hi, y: hi }, Point { x: lo, y: hi }];
        let mut f = Frame::new();
        for (i, &a) in corners.iter().enumerate() {
            for &b in &corners[i + 1..] {
                line(&mut f, a, b, MARGIN, Ink::WHITE);
            }
            disc(&mut f, a, MARGIN, Ink::WHITE);
        }
        let centre = Point { x: PANEL / 2, y: PANEL / 2 };
        for (from, to) in [(0, 360), (10, 100), (100, 350)] {
            arc(&mut f, centre, MARGIN, from, to, MARGIN, Ink::WHITE);
        }
        arc(&mut f, corners[0], MARGIN, 0, 90, MARGIN, Ink::WHITE);
        assert_ne!(f.get(233, 233), 0);
    }

    #[test]
    fn shapes_beyond_the_margin_are_not_drawn() {
        let (on, far) = (px(233, 233), Point { x: i32::MAX, y: i32::MIN });
        assert_eq!(line_bounds(on, far, 4 * SUB), None);
        assert_eq!(line_bounds(on, px(240, 240), MARGIN + 1), None);
        assert_eq!(arc_bounds(far, 10 * SUB, 0, 90, 4 * SUB), None);
        assert_eq!(arc_bounds(on, i32::MAX, 0, 90, 4 * SUB), None);
        assert_eq!(arc_bounds(on, 10 * SUB, 0, 90, -1), None);
        assert_eq!(disc_bounds(far, 3 * SUB), None);
        assert_eq!(disc_bounds(on, i32::MIN), None);
        let mut f = Frame::new();
        line(&mut f, on, far, 4 * SUB, Ink::WHITE);
        arc(&mut f, on, i32::MAX, 0, 360, 4 * SUB, Ink::WHITE);
        disc(&mut f, far, 3 * SUB, Ink::WHITE);
        assert!(f.same_pixels(&Frame::new()));
    }
}
