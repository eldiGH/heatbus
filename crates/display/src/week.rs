//! The week on a level's page of the glass (§8.7; owner, 01.01.2027, chosen
//! from pictures): a row a day, Monday first, its hours across. The half
//! hours the level applies in are thick blocks in the page's colour, the
//! others a thin line; the hours stand above, the days before their rows.
//! A block's ends are round, and flat at midnight where the level runs on
//! into the day beside it. Today's name is white, and so is a mark at the
//! time in its row.

use heatbus_control::plan::Hours;

use crate::font::{self, Style};
use crate::frame::{COVERED, Frame, Ink, Rect};
use crate::shape::{Point, SUB};

/// Where the half hours start across, and how wide each is; the first
/// row's top, how tall a row's blocks are, and from one row to the next;
/// in pixels.
const LEFT: u16 = 128;
const HALF_HOUR: u16 = 5;
const TOP: u16 = 218;
const BLOCK: u16 = 14;
const ROW: u16 = 23;
/// A day's half hours.
const PER_DAY: u16 = 48;
/// The line of the other hours, in the middle of its row, in pixels.
const LINE: u16 = 2;
/// The mark at the time: its width, and how far it stands out over and
/// under a block, in pixels.
const MARK: u16 = 3;
const MARK_OUT: u16 = 3;
/// The hours written above, and their centre line, in pixels.
const HOURS: [(u16, &str); 5] = [(0, "0"), (12, "6"), (24, "12"), (36, "18"), (48, "24")];
const HOURS_Y: i32 = 203;
const HOUR: Style = Style { height: 14, weight: 11, ink: Ink::white(4) };
/// The days' names, whose ends stand this far before the half hours.
const NAME: Style = Style { height: 15, weight: 11, ink: Ink::white(3) };
const TODAY: Style = Style { ink: Ink::WHITE, ..NAME };
const NAME_GAP: i32 = 10;
/// Everything the grid lights lies in here
/// (`it_lights_nothing_outside_its_bounds`).
const BOUNDS: Rect = Rect { x: 82, y: 192, width: 302, height: 184 };

/// The largest radius of a block's corners, in pixels: a round end.
const ROUND: usize = BLOCK as usize / 2;
/// How much of each pixel of a corner a block covers, of [`COVERED`]: by
/// the corner's radius, then by rows and columns from the corner inwards.
const CORNERS: [[[u8; ROUND]; ROUND]; ROUND + 1] = {
    let mut all = [[[COVERED; ROUND]; ROUND]; ROUND + 1];
    let mut r = 0;
    while r <= ROUND {
        let mut i = 0;
        while i < r * r {
            all[r][i / r][i % r] = corner(r, i % r, i / r);
            i += 1;
        }
        r += 1;
    }
    all
};

const _: () = assert!(COVERED == 16, "a pixel is sampled at 4 × 4 points");

/// How many of 4 × 4 points of the pixel `x` and `y` in from a corner of
/// radius `r` lie inside it. In eighths of a pixel, the points at the odd
/// ones.
const fn corner(r: usize, x: usize, y: usize) -> u8 {
    let mut inside = 0;
    let mut i = 0;
    while i < 16 {
        let (dx, dy) = (8 * (r - x) - (2 * (i % 4) + 1), 8 * (r - y) - (2 * (i / 4) + 1));
        if dx * dx + dy * dy <= 64 * r * r {
            inside += 1;
        }
        i += 1;
    }
    inside
}

/// A level's half hours of the week.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WeekGrid {
    hours: Hours,
    /// Today, days from Monday, and how far across its row the time is, in
    /// pixels.
    now: Option<(usize, u16)>,
    /// The days' names, Monday first.
    names: &'static [&'static str; 7],
}

impl WeekGrid {
    /// `hours` of the week, `now` today, days from Monday, and the minutes
    /// since midnight.
    pub(crate) fn new(hours: Hours, now: Option<(usize, u16)>, names: &'static [&'static str; 7]) -> WeekGrid {
        let across = |minute: u16| minute.min(24 * 60) / (30 / HALF_HOUR);
        WeekGrid { hours, now: now.map(|(day, minute)| (day, across(minute))), names }
    }

    pub(crate) const fn bounds() -> Rect {
        BOUNDS
    }

    /// Whether the level applies `half_hour` after midnight before `day`,
    /// from the last of the day before to the first of the day after.
    const fn applies(&self, day: usize, half_hour: i32) -> bool {
        let (day, half_hour) = match half_hour {
            -1 => (day + 6, 47),
            48 => (day + 1, 0),
            h => (day, h),
        };
        self.hours[day % 7] >> half_hour & 1 != 0
    }

    pub(crate) fn render(&self, frame: &mut Frame) {
        for (half_hour, hour) in HOURS {
            let x = i32::from(LEFT + HALF_HOUR * half_hour) * SUB;
            font::draw_centred(frame, hour, Point { x, y: HOURS_Y * SUB }, &HOUR);
        }
        let today = self.now.map(|(day, _)| day);
        for ((day, name), top) in self.names.iter().enumerate().zip((TOP..).step_by(ROW.into())) {
            let style = if today == Some(day) { &TODAY } else { &NAME };
            let end = (i32::from(LEFT) - NAME_GAP) * SUB;
            let centre = Point { x: end - font::width(name, style) / 2, y: i32::from(top + BLOCK / 2) * SUB };
            font::draw_centred(frame, name, centre, style);
            self.row(frame, day, top);
        }
        if let Some((day, across)) = self.now
            && let Some(top) = (TOP..).step_by(ROW.into()).nth(day)
        {
            let (x, y) = (LEFT + across - MARK / 2, top - MARK_OUT);
            fill(frame, Rect { x, y, width: MARK, height: BLOCK + 2 * MARK_OUT }, Ink::WHITE, |_, _| COVERED);
        }
    }

    /// The hours of `day`, their blocks' tops at `top`.
    fn row(&self, frame: &mut Frame, day: usize, top: u16) {
        let mut from = 0;
        while from < PER_DAY {
            let applies = self.applies(day, from.into());
            let to = (from..PER_DAY).find(|&h| self.applies(day, h.into()) != applies).unwrap_or(PER_DAY);
            let (x, width) = (LEFT + HALF_HOUR * from, HALF_HOUR * (to - from));
            if applies {
                let runs_on = (from == 0 && self.applies(day, -1), to == PER_DAY && self.applies(day, 48));
                block(frame, Rect { x, y: top, width, height: BLOCK }, runs_on);
            } else {
                let y = top + (BLOCK - LINE) / 2;
                fill(frame, Rect { x, y, width, height: LINE }, Ink::white(2), |_, _| COVERED);
            }
            from = to;
        }
    }
}

/// `at` filled in the accent, its left and right end round but where the
/// level `runs_on` there. A narrow one's are as round as its width allows.
fn block(frame: &mut Frame, at: Rect, runs_on: (bool, bool)) {
    let round = ROUND.min(usize::from(at.width / 2));
    let radius = |runs_on| if runs_on { 0 } else { round };
    let (left, right) = (radius(runs_on.0), radius(runs_on.1));
    fill(frame, at, Ink::ACCENT, |x, y| {
        let y = usize::from(y.min(at.height - 1 - y));
        let (from_left, from_right) = (usize::from(x), usize::from(at.width - 1 - x));
        if from_left < left && y < left {
            CORNERS[left][y][from_left]
        } else if from_right < right && y < right {
            CORNERS[right][y][from_right]
        } else {
            COVERED
        }
    });
}

/// Fills `at` with `ink`, each pixel as `coverage` says by its column and
/// row in it, within the frame's clip and rows.
fn fill(frame: &mut Frame, at: Rect, ink: Ink, coverage: impl Fn(u16, u16) -> u8) {
    let Some(r) = at.intersect(frame.clip()) else { return };
    let shades = ink.shades();
    for y in frame.rows().within(r.y..r.y + r.height) {
        for x in r.x..r.x + r.width {
            frame.light(x, y, shades[usize::from(coverage(x - at.x, y - at.y))]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::SIZE;
    use crate::words::{ENGLISH, POLISH};

    const ALL_DAY: u64 = (1 << PER_DAY) - 1;

    fn drawn(hours: Hours, now: Option<(usize, u16)>) -> Frame {
        let mut frame = Frame::new();
        WeekGrid::new(hours, now, &POLISH.weekdays).render(&mut frame);
        frame
    }

    /// Whether the pixel `x`, `y` in from the start of `half_hour` of `day`
    /// is lit in the accent at full.
    fn full(frame: &Frame, (day, half_hour): (u16, u16), (x, y): (u16, u16)) -> bool {
        frame.get(LEFT + HALF_HOUR * half_hour + x, TOP + ROW * day + y) == Ink::ACCENT.shade(COVERED)
    }

    #[test]
    fn a_blocks_ends_are_round_but_where_the_level_runs_on_past_midnight() {
        // Monday from 22:00 to Tuesday 6:00, and Sunday's first six hours.
        let frame = drawn([0b1111 << 44, 0xfff, 0, 0, 0, 0, 0xfff], None);
        assert!(!full(&frame, (0, 44), (0, 0)) && full(&frame, (0, 44), (0, 7)), "round where it begins");
        assert!(full(&frame, (0, 47), (4, 0)), "flat at midnight");
        assert!(full(&frame, (1, 0), (0, 0)), "and after it");
        assert!(!full(&frame, (1, 11), (4, 13)), "round where it ends");
        assert!(!full(&frame, (6, 0), (0, 0)), "Saturday's last half hour is another's");
        // From Sunday into Monday.
        let frame = drawn([0b11, 0, 0, 0, 0, 0, 0b11 << 46], None);
        assert!(full(&frame, (6, 47), (4, 0)) && full(&frame, (0, 0), (0, 0)), "the week goes round");
    }

    #[test]
    fn a_half_hour_is_still_seen_and_the_others_are_a_thin_line() {
        let frame = drawn([0, 0, 1 << 26, 0, 0, 0, 0], None);
        assert!((0..HALF_HOUR).all(|x| full(&frame, (2, 26), (x, 7))));
        assert!(!full(&frame, (2, 26), (0, 0)) && full(&frame, (2, 26), (2, 0)));
        let line = |y| frame.get(LEFT + 100, TOP + y);
        assert_eq!([5, 6, 7, 8].map(line), [0, 9, 9, 0]);
    }

    #[test]
    fn today_has_a_mark_at_the_time() {
        for (minute, x) in [(0, 0), (12 * 60, 120), (24 * 60 - 1, 239)] {
            let frame = drawn([ALL_DAY; 7], Some((4, minute)));
            let mark = |day: u16| frame.get(LEFT + x, TOP + ROW * day - MARK_OUT);
            assert_eq!((mark(4), mark(3)), (Ink::WHITE.shade(COVERED), 0), "{minute}");
        }
    }

    #[test]
    fn it_lights_nothing_outside_its_bounds() {
        for names in [&POLISH.weekdays, &ENGLISH.weekdays] {
            for now in [Some((6, 0)), Some((0, 24 * 60 - 1)), None] {
                let mut frame = Frame::new();
                WeekGrid::new([ALL_DAY; 7], now, names).render(&mut frame);
                frame.clear_rect(BOUNDS);
                assert!((0..SIZE).all(|y| (0..SIZE).all(|x| frame.get(x, y) == 0)), "{names:?}, {now:?}");
            }
        }
    }
}
