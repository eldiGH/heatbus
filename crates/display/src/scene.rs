//! A screen as a list of what it draws, so that a new picture can be drawn
//! over the last one by redrawing only where the two differ.
//!
//! [`crate::screen`] builds a [`Scene`] for each view; [`Scene::changes`]
//! compares it with the scene the panel shows, element by element, and
//! returns the few rectangles where they differ. The platform clears each,
//! draws the new scene clipped to it ([`Scene::redraw`]) and sends only
//! those. That is exact: shapes keep the brighter of two pixels, so the
//! order they are drawn in does not matter, and every element lights only
//! pixels inside its bounds. A moving end of an arc changes only the
//! stretch between its old and new angle, so a gliding ring redraws a
//! sliver.
//!
//! Two cores can share the drawing ([`Scene::draw_within`]): each draws
//! every other row ([`Rows`]) of the rectangles into a frame of its own,
//! and one copies the other's rows into its frame ([`Frame::copy_rect`]).
//! A new picture is drawn the same way, within [`Changes::whole`].
//!
//! An element can roll: one text giving way to another, the old one moving
//! out of its line and the new one in, as on a counter's drum. Where the two
//! have the same characters but for digits, only the digits roll, and the
//! others slide to their new places.

use crate::font::{self, Style};
use crate::frame::{Frame, Ink, Rect, Rows};
use crate::shape::{self, Point, SUB};
use crate::text::Text;
use crate::week::WeekGrid;

/// Room for the most elements a screen draws: home during a hold, its
/// setpoint below the condensation guard's floor, draws 21
/// (`every_screen_fits_its_scene`).
pub(crate) const CAPACITY: usize = 24;

/// A roll's progress at its end.
pub(crate) const DONE: u16 = 1_000;

/// One thing a screen draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Line {
        a: Point,
        b: Point,
        width: i32,
        ink: Ink,
    },
    Arc {
        centre: Point,
        radius: i32,
        from: i32,
        to: i32,
        width: i32,
        ink: Ink,
    },
    Disc {
        centre: Point,
        radius: i32,
        ink: Ink,
    },
    Text {
        text: Text,
        centre: Point,
        style: Style,
    },
    /// `from` rolling out and `to` in, both centred on `centre`; upwards
    /// when `up`. `progress` runs to [`DONE`].
    Roll {
        from: Text,
        from_style: Style,
        to: Text,
        to_style: Style,
        centre: Point,
        up: bool,
        progress: u16,
    },
    /// A row of dots, `count` of them `step` apart from `first` on; the one
    /// at `lit` larger and brighter.
    Dots {
        first: Point,
        step: i32,
        count: u8,
        lit: u8,
    },
    /// A level's half hours of the week.
    Week(WeekGrid),
}

/// The dots of [`Item::Dots`], in pixels: the one lit and the others.
const LIT_DOT: (i32, Ink) = (6, Ink::WHITE);
const DOT: (i32, Ink) = (4, Ink::white(3));

/// What a screen draws, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scene {
    items: [Option<Item>; CAPACITY],
    len: usize,
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl Scene {
    /// Nothing: a dark screen.
    pub const fn new() -> Scene {
        Scene { items: [None; CAPACITY], len: 0 }
    }

    fn push(&mut self, item: Item) {
        // CAPACITY holds every screen (`every_screen_fits_its_scene`); a
        // release build drops what does not fit rather than stop.
        debug_assert!(self.len < CAPACITY, "a scene holds at most {CAPACITY} elements");
        if let Some(slot) = self.items.get_mut(self.len) {
            *slot = Some(item);
            self.len += 1;
        }
    }

    /// How many elements it holds.
    #[cfg(test)]
    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    fn items(&self) -> impl Iterator<Item = &Item> {
        self.items[..self.len].iter().flatten()
    }

    pub(crate) fn line(&mut self, a: Point, b: Point, width: i32, ink: Ink) {
        self.push(Item::Line { a, b, width, ink });
    }

    /// An arc from `from` to `to` degrees; nothing unless `to > from`.
    pub(crate) fn arc(&mut self, centre: Point, radius: i32, from: i32, to: i32, width: i32, ink: Ink) {
        if to > from {
            self.push(Item::Arc { centre, radius, from, to, width, ink });
        }
    }

    pub(crate) fn disc(&mut self, centre: Point, radius: i32, ink: Ink) {
        self.push(Item::Disc { centre, radius, ink });
    }

    pub(crate) fn text(&mut self, text: &str, centre: Point, style: &Style) {
        self.push(Item::Text { text: Text::of(text), centre, style: *style });
    }

    /// `count` dots `step` apart, from `first` on, the one at `lit` brighter.
    pub(crate) fn dots(&mut self, first: Point, step: i32, count: u8, lit: u8) {
        self.push(Item::Dots { first, step, count, lit });
    }

    pub(crate) fn week(&mut self, week: WeekGrid) {
        self.push(Item::Week(week));
    }

    /// `from` rolling into `to`, `progress` of [`DONE`] of the way; just
    /// `to` once done.
    pub(crate) fn roll(&mut self, from: (Text, Style), to: (Text, Style), centre: Point, up: bool, progress: u16) {
        if progress >= DONE || from == to {
            self.push(Item::Text { text: to.0, centre, style: to.1 });
        } else {
            let ((from, from_style), (to, to_style)) = (from, to);
            self.push(Item::Roll { from, from_style, to, to_style, centre, up, progress });
        }
    }

    /// Draws every element, within the frame's clip.
    pub fn render(&self, frame: &mut Frame) {
        for item in self.items() {
            item.render(frame);
        }
    }

    /// The pixels the scene may light; `None` for a dark one.
    pub fn bounds(&self) -> Option<Rect> {
        self.items().filter_map(Item::bounds).reduce(Rect::union)
    }

    /// Draws `self` into `frame`, which holds the picture of `before`,
    /// where the two differ; returns those rectangles, grown to even edges,
    /// for the panel.
    pub fn redraw(&self, frame: &mut Frame, before: &Scene) -> Changes {
        let regions = self.regions(before);
        self.draw_within(frame, &regions, Rows::All);
        regions
    }

    /// Where the picture of `self` differs from that of `before`, grown to
    /// even edges as the panel takes them: what [`Scene::redraw`] draws.
    pub fn regions(&self, before: &Scene) -> Changes {
        let mut even = Changes::default();
        for (slot, r) in even.rects.iter_mut().zip(self.changes(before).rects()) {
            *slot = r.to_even().intersect(Rect::FULL);
        }
        even
    }

    /// Draws `self` on `rows` of each of `regions` ([`Scene::regions`], or
    /// [`Changes::whole`]): clears them in `frame` and draws what lies
    /// there. Elsewhere, `frame` keeps what it holds.
    pub fn draw_within(&self, frame: &mut Frame, regions: &Changes, rows: Rows) {
        // An item lights nothing outside its bounds, so a rectangle draws
        // only the items whose bounds meet it; the bounds are worked out
        // once for all the rectangles (about 0.27 ms on the bench,
        // 2026-12-11), and not where one rectangle is the whole panel.
        let mut bounds = [Some(Rect::FULL); CAPACITY];
        if regions.rects().any(|r| r != Rect::FULL) {
            for (b, item) in bounds.iter_mut().zip(self.items()) {
                *b = item.bounds();
            }
        }
        frame.set_rows(rows);
        for r in regions.rects() {
            frame.clear_rect(r);
            frame.set_clip(r);
            for (item, b) in self.items().zip(bounds) {
                if b.is_some_and(|b| b.intersect(r).is_some()) {
                    item.render(frame);
                }
            }
            frame.reset_clip();
        }
        frame.set_rows(Rows::All);
    }

    /// Where the picture of `self` differs from that of `before`.
    ///
    /// The items pair up in order, and a pair that differs is redrawn where
    /// it changed (`Item::changed_from`). Where items came or went, the
    /// longer list has a run of them that pairs with nothing and is redrawn
    /// whole, placed where the least is redrawn (`Scene::run_at`). Any
    /// place would be exact; the best one pairs each item with itself as
    /// it was, so that a line coming or going does not have the ring's
    /// gliding fill, or the hold button beside it, redrawn whole.
    pub fn changes(&self, before: &Scene) -> Changes {
        let (new, old) = (&self.items[..self.len], &before.items[..before.len]);
        let (long, short) = if new.len() > old.len() { (new, old) } else { (old, new) };
        let gap = long.len() - short.len();
        let differ = |s: &Option<Item>, l: &Option<Item>| {
            let (now, was) = if long.len() == new.len() { (l, s) } else { (s, l) };
            match (now, was) {
                (Some(now), Some(was)) if now != was => now.changed_from(was),
                _ => None,
            }
        };
        let at = if gap == 0 { 0 } else { Scene::run_at(short, long, &differ) };
        let mut changes = Changes::default();
        short[..at]
            .iter()
            .zip(&long[..at])
            .chain(short[at..].iter().zip(&long[at + gap..]))
            .filter_map(|(s, l)| differ(s, l))
            .chain(long[at..at + gap].iter().flatten().filter_map(Item::bounds))
            .for_each(|r| changes.add(r));
        changes
    }

    /// Where in `long` the run of items that `short` lacks starts, so that
    /// what is redrawn, `differ` for each pair and the run whole, covers
    /// the fewest pixels. Moving the run on by one changes only two pairs
    /// and two items in it, so every place is weighed in one pass.
    fn run_at(
        short: &[Option<Item>],
        long: &[Option<Item>],
        differ: &impl Fn(&Option<Item>, &Option<Item>) -> Option<Rect>,
    ) -> usize {
        let gap = long.len() - short.len();
        let area = |r: Option<Rect>| r.map_or(0, |r| u32::from(r.width) * u32::from(r.height));
        let whole = |i: &Option<Item>| area(i.and_then(|i| i.bounds()));
        // The run at the start: each item of `short` pairs `gap` further on.
        let mut cost: u32 = short.iter().zip(&long[gap..]).map(|(s, l)| area(differ(s, l))).sum::<u32>()
            + long[..gap].iter().map(whole).sum::<u32>();
        let (mut best, mut least) = (0, cost);
        for at in 0..short.len() {
            // `short[at]` pairs with `long[at]`, which leaves the run, in
            // place of `long[at + gap]`, which joins it.
            cost = cost + area(differ(&short[at], &long[at])) + whole(&long[at + gap])
                - area(differ(&short[at], &long[at + gap]))
                - whole(&long[at]);
            if cost < least {
                (best, least) = (at + 1, cost);
            }
        }
        best
    }
}

/// How many rectangles [`Changes`] keeps apart: as many as ADJUST changes
/// in one frame where its candidate comes back to the setpoint in a quick
/// turn (the fill, the figure, the line and the dot of the setpoint, the
/// hold button), and one more. With 4, the line joined the figure, and the
/// frame took 18 ms to draw and send instead of 13 ms (bench, 2026-12-11).
const RECTS: usize = 6;

/// Where two scenes differ: a few rectangles, so that a figure changing in
/// the middle and the ring's end moving at the edge are redrawn apart, not
/// as the one rectangle holding both. Once grown to even edges
/// ([`Scene::redraw`]) they may overlap; redrawing an overlap twice gives
/// the same picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    rects: [Option<Rect>; RECTS],
}

impl Changes {
    /// The whole panel: a new picture, drawn whole.
    pub const fn whole() -> Changes {
        let mut rects = [None; RECTS];
        rects[0] = Some(Rect::FULL);
        Changes { rects }
    }

    /// Adds `r`, joined with every rectangle it meets; where all are taken,
    /// with the one that grows least.
    fn add(&mut self, mut r: Rect) {
        loop {
            let met = self.rects.iter_mut().find(|slot| slot.is_some_and(|s| s.intersect(r).is_some()));
            match met.and_then(Option::take) {
                Some(s) => r = r.union(s),
                None => break,
            }
        }
        if let Some(free) = self.rects.iter_mut().find(|slot| slot.is_none()) {
            *free = Some(r);
            return;
        }
        let area = |r: Rect| u32::from(r.width) * u32::from(r.height);
        let nearest =
            (0..RECTS).filter_map(|i| self.rects[i].map(|s| (i, s))).min_by_key(|&(_, s)| area(s.union(r)) - area(s));
        if let Some((i, s)) = nearest {
            // Joined, it may meet another: add it again, one slot freer.
            self.rects[i] = None;
            self.add(s.union(r));
        }
    }

    /// The rectangles.
    pub fn rects(&self) -> impl Iterator<Item = Rect> + '_ {
        self.rects.iter().flatten().copied()
    }

    /// Whether the scenes are the same.
    pub fn is_empty(&self) -> bool {
        self.rects.iter().all(Option::is_none)
    }
}

impl Item {
    fn render(&self, frame: &mut Frame) {
        match *self {
            Item::Line { a, b, width, ink } => shape::line(frame, a, b, width, ink),
            Item::Arc { centre, radius, from, to, width, ink } => {
                shape::arc(frame, centre, radius, from, to, width, ink);
            }
            Item::Disc { centre, radius, ink } => shape::disc(frame, centre, radius, ink),
            Item::Text { text, centre, style } => font::draw_centred(frame, text.as_str(), centre, &style),
            Item::Roll { .. } => self.render_roll(frame),
            Item::Dots { first, step, count, lit } => {
                for i in 0..count {
                    let (radius, ink) = if i == lit { LIT_DOT } else { DOT };
                    shape::disc(frame, Point { x: first.x + step * i32::from(i), ..first }, radius * SUB, ink);
                }
            }
            Item::Week(week) => week.render(frame),
        }
    }

    /// A roll: what moves drawn inside its band ([`Item::band`]), the
    /// characters that stay where they are drawn as they stand.
    fn render_roll(&self, frame: &mut Frame) {
        let Item::Roll { from, from_style, to, to_style, centre, up, progress } = *self else {
            return;
        };
        let Some(band) = self.band() else {
            return;
        };
        let outer = frame.clip();
        let inside = band.intersect(outer);
        // Far enough to leave the band: its height.
        let pitch = i32::from(band.height) * SUB;
        let shift = pitch * i32::from(progress) / i32::from(DONE);
        let (out, into) = if up { (-shift, pitch - shift) } else { (shift, shift - pitch) };
        let (from_top, to_top) = (font::top(centre, &from_style), font::top(centre, &to_style));
        let moving = |frame: &mut Frame, draw: &mut dyn FnMut(&mut Frame)| {
            if let Some(clip) = inside {
                frame.set_clip(clip);
                draw(frame);
                frame.set_clip(outer);
            }
        };
        if !by_glyph(&from, &from_style, &to, &to_style) {
            let moved = |c: Point, dy: i32| Point { x: c.x, y: c.y + dy };
            moving(frame, &mut |f| {
                font::draw_centred(f, from.as_str(), moved(centre, out), &from_style);
                font::draw_centred(f, to.as_str(), moved(centre, into), &to_style);
            });
            return;
        }
        let p = i32::from(progress);
        let lerp = |a: i32, b: i32| a + (b - a) * p / i32::from(DONE);
        for ((a, x_from), (b, x_to)) in glyphs(&from, &to, centre, &to_style) {
            if a == b && x_from == x_to {
                font::draw_glyph(frame, b, Point { x: x_to, y: to_top }, &to_style);
            } else if a == b {
                moving(frame, &mut |f| font::draw_glyph(f, b, Point { x: lerp(x_from, x_to), y: to_top }, &to_style));
            } else {
                let x = lerp(x_from, x_to);
                moving(frame, &mut |f| {
                    font::draw_glyph(f, a, Point { x, y: from_top + out }, &from_style);
                    font::draw_glyph(f, b, Point { x, y: to_top + into }, &to_style);
                });
            }
        }
    }

    /// Where a roll moves anything: where the glyphs that change or slide
    /// stand before and after, or where either text stands where the whole
    /// text rolls. `None` for anything else.
    fn band(&self) -> Option<Rect> {
        let Item::Roll { from, from_style, to, to_style, centre, .. } = *self else {
            return None;
        };
        if !by_glyph(&from, &from_style, &to, &to_style) {
            return either_bounds((&from, &from_style), (&to, &to_style), centre);
        }
        let top = font::top(centre, &to_style);
        glyphs(&from, &to, centre, &to_style)
            .filter(|((a, x_from), (b, x_to))| (a, x_from) != (b, x_to))
            .flat_map(|((a, x_from), (b, x_to))| {
                [
                    font::glyph_bounds(a, Point { x: x_from, y: top }, &to_style),
                    font::glyph_bounds(b, Point { x: x_to, y: top }, &to_style),
                ]
            })
            .flatten()
            .reduce(Rect::union)
    }

    /// The pixels the element may light.
    fn bounds(&self) -> Option<Rect> {
        match *self {
            Item::Line { a, b, width, .. } => shape::line_bounds(a, b, width),
            Item::Arc { centre, radius, from, to, width, .. } => shape::arc_bounds(centre, radius, from, to, width),
            Item::Disc { centre, radius, .. } => shape::disc_bounds(centre, radius),
            Item::Text { text, centre, style } => font::bounds(text.as_str(), centre, &style),
            // Where either text stands: a roll draws what moves inside its
            // band, which lies within them, and the rest where it stands.
            Item::Roll { from, from_style, to, to_style, centre, .. } => {
                either_bounds((&from, &from_style), (&to, &to_style), centre)
            }
            Item::Dots { first, step, count, .. } => {
                let last = Point { x: first.x + step * i32::from(count.saturating_sub(1)), ..first };
                [first, last].into_iter().filter_map(|at| shape::disc_bounds(at, LIT_DOT.0 * SUB)).reduce(Rect::union)
            }
            Item::Week(_) => Some(WeekGrid::bounds()),
        }
    }

    /// Where the picture changes when `before` becomes `self`: for an arc
    /// whose end moved, only the stretch between the two ends; for a roll
    /// that moved on, began or ended, only its band.
    fn changed_from(&self, before: &Item) -> Option<Rect> {
        match (*self, *before) {
            (Item::Arc { centre, radius, from, to, width, ink }, Item::Arc { to: was, .. })
                if *before == (Item::Arc { centre, radius, from, to: was, width, ink }) =>
            {
                shape::arc_bounds(centre, radius, to.min(was), to.max(was), width)
            }
            (roll @ Item::Roll { .. }, other) | (other, roll @ Item::Roll { .. }) if roll.same_roll(&other) => {
                roll.band()
            }
            _ => [self.bounds(), before.bounds()].into_iter().flatten().reduce(Rect::union),
        }
    }

    /// Whether `other` is this roll at another stage: further on, the text
    /// it starts from, or the one it ends at.
    fn same_roll(&self, other: &Item) -> bool {
        let Item::Roll { from, from_style, to, to_style, centre, up, .. } = *self else {
            return false;
        };
        match *other {
            Item::Roll { from: f, from_style: fs, to: t, to_style: ts, centre: c, up: u, .. } => {
                (from, from_style, to, to_style, centre, up) == (f, fs, t, ts, c, u)
            }
            Item::Text { text, centre: c, style } => {
                c == centre && ((text, style) == (from, from_style) || (text, style) == (to, to_style))
            }
            _ => false,
        }
    }
}

/// The pixels either text may light, both centred on `centre`.
fn either_bounds(from: (&Text, &Style), to: (&Text, &Style), centre: Point) -> Option<Rect> {
    [font::bounds(from.0.as_str(), centre, from.1), font::bounds(to.0.as_str(), centre, to.1)]
        .into_iter()
        .flatten()
        .reduce(Rect::union)
}

/// Whether `from` rolls into `to` glyph by glyph: in one style, and
/// [`digits_roll_alone`].
fn by_glyph(from: &Text, from_style: &Style, to: &Text, to_style: &Style) -> bool {
    from_style == to_style && digits_roll_alone(from.as_str(), to.as_str())
}

/// The glyphs of `from` and `to` side by side, with where each starts
/// across, both texts centred on `centre`.
fn glyphs<'a>(
    from: &'a Text,
    to: &'a Text,
    centre: Point,
    style: &'a Style,
) -> impl Iterator<Item = ((char, i32), (char, i32))> + 'a {
    font::lefts(from.as_str(), centre.x, style).zip(font::lefts(to.as_str(), centre.x, style))
}

/// Whether `from` rolls into `to` digit by digit: the same number of
/// characters, and where they differ both are digits.
fn digits_roll_alone(from: &str, to: &str) -> bool {
    from.chars().count() == to.chars().count()
        && from.chars().zip(to.chars()).all(|(a, b)| a == b || (a.is_ascii_digit() && b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STYLE: Style = Style { height: 100, weight: 7, ink: Ink::ACCENT };
    const CENTRE: Point = Point { x: 233 * SUB, y: 233 * SUB };

    #[test]
    fn only_digits_roll_alone() {
        assert!(digits_roll_alone("21,5°", "22,0°"));
        assert!(digits_roll_alone("2h", "3h"));
        assert!(!digits_roll_alone("9,5°", "10,0°"), "a new digit: the whole text rolls");
        assert!(!digits_roll_alone("1h30", "2h"));
        assert!(!digits_roll_alone("30 min", "1h"));
    }

    #[test]
    fn a_finished_roll_is_plain_text() {
        let mut a = Scene::new();
        a.roll((Text::of("20,0°"), STYLE), (Text::of("20,5°"), STYLE), CENTRE, true, DONE);
        let mut b = Scene::new();
        b.text("20,5°", CENTRE, &STYLE);
        assert_eq!(a, b);
    }

    #[test]
    fn a_moved_arc_end_changes_only_the_stretch_between() {
        let arc = |to| {
            let mut s = Scene::new();
            s.arc(CENTRE, 213 * SUB, 135, to, 8 * SUB, Ink::ACCENT);
            s
        };
        let changes = arc(200).changes(&arc(205));
        let r = changes.rects().next().unwrap();
        let whole = shape::arc_bounds(CENTRE, 213 * SUB, 135, 205, 8 * SUB).unwrap();
        assert!(u32::from(r.width) * u32::from(r.height) * 10 < u32::from(whole.width) * u32::from(whole.height));
        assert!(arc(200).changes(&arc(200)).is_empty());
    }

    #[test]
    fn changes_stay_apart_until_they_meet() {
        let mut c = Changes::default();
        let r = |x, y| Rect { x, y, width: 10, height: 10 };
        c.add(r(0, 0));
        c.add(r(100, 0));
        assert_eq!(c.rects().count(), 2);
        c.add(r(5, 5));
        assert_eq!(c.rects().collect::<Vec<_>>(), [Rect { x: 0, y: 0, width: 15, height: 15 }, r(100, 0)]);
        // Two kept, then one each 100 to the right, one more than fit.
        for x in (2..=RECTS).map(|i| u16::try_from(i * 100).unwrap()) {
            c.add(r(x, 0));
        }
        assert_eq!(c.rects().count(), RECTS, "one more joins its nearest");
        let joined = u16::try_from((RECTS - 1) * 100).unwrap();
        assert!(c.rects().any(|s| s == Rect { x: joined, y: 0, width: 110, height: 10 }));
    }
}
