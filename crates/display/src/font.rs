//! A geometric stroke font, drawn with [`crate::shape`] at any size: the
//! digits, and the letters and signs the screens need: the Polish words of
//! [`crate::words`] with their accents (`Ś`, `Ć`), `h` and `min` for
//! durations, `∞` and `→` for holds, the units, and the decimal comma.
//! Capitals and digits fill the grid's height, and accents rise above it;
//! the small letters stand on the baseline at about half of it, and `p` and
//! the comma reach below. Each glyph is a handful of lines and
//! arcs on a grid 100 units tall, `y` down. A font built from
//! strokes needs no font file, so there is no licence to carry and no
//! bitmap to store.
//!
//! The strokes run along the centre of the ink: a glyph's ink spreads half
//! the stroke's width around them, so it reaches half a stroke outside the
//! grid on every side.

use crate::frame::{Frame, Ink, Rect, SIZE};
use crate::shape::{self, Point, SUB};

/// Grid units to a glyph's height.
const EM: i32 = 100;

/// One stroke of a glyph, in grid units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stroke {
    /// From (x, y) to (x, y).
    Line(i16, i16, i16, i16),
    /// Around (x, y), radius, from and to degrees clockwise from 3 o'clock.
    Arc(i16, i16, i16, i16, i16),
    /// A dot at (x, y), a little wider than the stroke.
    Dot(i16, i16),
}

use Stroke::{Arc, Dot, Line};

/// A glyph: the width its strokes span, and the strokes.
struct Glyph {
    width: i16,
    strokes: &'static [Stroke],
}

/// The glyph for `c`; `None` for a character the font does not have.
fn glyph(c: char) -> Option<Glyph> {
    let (width, strokes): (i16, &'static [Stroke]) = match c {
        '0' => (56, &[Line(0, 28, 0, 72), Line(56, 28, 56, 72), Arc(28, 28, 28, 180, 360), Arc(28, 72, 28, 0, 180)]),
        '1' => (16, &[Line(16, 0, 16, 100), Line(16, 0, 0, 16)]),
        '2' => (56, &[Arc(28, 28, 28, 180, 390), Line(52, 42, 0, 100), Line(0, 100, 56, 100)]),
        '3' => (56, &[Arc(28, 24, 24, 200, 450), Arc(28, 74, 26, 270, 520)]),
        '4' => (56, &[Line(40, 0, 0, 68), Line(0, 68, 56, 68), Line(40, 0, 40, 100)]),
        '5' => (56, &[Line(54, 0, 8, 0), Line(8, 0, 10, 47), Arc(27, 71, 29, 235, 505)]),
        '6' => (56, &[Arc(28, 72, 28, 0, 360), Line(44, 0, 2, 62)]),
        '7' => (56, &[Line(0, 0, 56, 0), Line(56, 0, 16, 100)]),
        '8' => (56, &[Arc(28, 24, 24, 0, 360), Arc(28, 74, 26, 0, 360)]),
        '9' => (56, &[Arc(28, 28, 28, 0, 360), Line(54, 38, 12, 100)]),
        '.' => (8, &[Dot(4, 96)]),
        ',' => (10, &[Dot(6, 94), Line(8, 96, 2, 114)]),
        ':' => (8, &[Dot(4, 30), Dot(4, 78)]),
        '°' => (24, &[Arc(12, 12, 12, 0, 360)]),
        '-' => (30, &[Line(0, 54, 30, 54)]),
        ' ' => (20, &[]),
        'h' => (38, &[Line(0, 0, 0, 100), Arc(19, 59, 19, 180, 360), Line(38, 59, 38, 100)]),
        'm' => (
            52,
            &[
                Line(0, 53, 0, 100),
                Arc(13, 53, 13, 180, 360),
                Line(26, 53, 26, 100),
                Arc(39, 53, 13, 180, 360),
                Line(52, 53, 52, 100),
            ],
        ),
        'p' => (52, &[Line(0, 44, 0, 128), Arc(26, 72, 26, 0, 360)]),
        'a' => (48, &[Arc(24, 74, 24, 0, 360), Line(48, 50, 48, 100)]),
        'i' => (0, &[Dot(0, 20), Line(0, 42, 0, 100)]),
        'n' => (38, &[Line(0, 40, 0, 100), Arc(19, 59, 19, 180, 360), Line(38, 59, 38, 100)]),
        'x' => (44, &[Line(0, 48, 44, 100), Line(44, 48, 0, 100)]),
        '!' => (8, &[Line(4, 0, 4, 68), Dot(4, 96)]),
        '/' => (40, &[Line(40, 0, 0, 100)]),
        'A' => (56, &[Line(0, 100, 28, 0), Line(28, 0, 56, 100), Line(10, 64, 46, 64)]),
        // An ogonek: a hook under the right foot.
        'Ą' => (56, &[Line(0, 100, 28, 0), Line(28, 0, 56, 100), Line(10, 64, 46, 64), Arc(46, 104, 10, 0, 160)]),
        'B' => (
            50,
            &[
                Line(0, 0, 0, 100),
                Line(0, 0, 22, 0),
                Arc(22, 24, 24, 270, 450),
                Line(0, 48, 24, 48),
                Arc(24, 74, 26, 270, 450),
                Line(24, 100, 0, 100),
            ],
        ),
        'C' => (50, &[Line(0, 28, 0, 72), Arc(28, 28, 28, 180, 320), Arc(28, 72, 28, 40, 180)]),
        'Ć' => {
            (50, &[Line(0, 28, 0, 72), Arc(28, 28, 28, 180, 320), Arc(28, 72, 28, 40, 180), Line(22, -12, 36, -30)])
        }
        'D' => (
            52,
            &[
                Line(0, 0, 0, 100),
                Line(0, 0, 24, 0),
                Line(0, 100, 24, 100),
                Arc(24, 28, 28, 270, 360),
                Line(52, 28, 52, 72),
                Arc(24, 72, 28, 0, 90),
            ],
        ),
        'E' => (46, &[Line(46, 0, 0, 0), Line(0, 0, 0, 100), Line(0, 100, 46, 100), Line(0, 50, 38, 50)]),
        'Ę' => (
            46,
            &[
                Line(46, 0, 0, 0),
                Line(0, 0, 0, 100),
                Line(0, 100, 46, 100),
                Line(0, 50, 38, 50),
                Arc(36, 104, 10, 0, 160),
            ],
        ),
        'F' => (44, &[Line(44, 0, 0, 0), Line(0, 0, 0, 100), Line(0, 50, 36, 50)]),
        'G' => (
            56,
            &[
                Line(0, 28, 0, 72),
                Arc(28, 28, 28, 180, 330),
                Arc(28, 72, 28, 0, 180),
                Line(56, 72, 56, 54),
                Line(56, 54, 32, 54),
            ],
        ),
        'H' => (52, &[Line(0, 0, 0, 100), Line(52, 0, 52, 100), Line(0, 50, 52, 50)]),
        'I' => (0, &[Line(0, 0, 0, 100)]),
        'J' => (44, &[Line(44, 0, 44, 78), Arc(22, 78, 22, 0, 180)]),
        'K' => (50, &[Line(0, 0, 0, 100), Line(50, 0, 0, 58), Line(16, 39, 50, 100)]),
        'L' => (44, &[Line(0, 0, 0, 100), Line(0, 100, 44, 100)]),
        'Ł' => (52, &[Line(8, 0, 8, 100), Line(8, 100, 52, 100), Line(0, 62, 26, 42)]),
        'M' => (56, &[Line(0, 100, 0, 0), Line(0, 0, 28, 64), Line(28, 64, 56, 0), Line(56, 0, 56, 100)]),
        'N' => (52, &[Line(0, 100, 0, 0), Line(0, 0, 52, 100), Line(52, 100, 52, 0)]),
        'Ń' => (52, &[Line(0, 100, 0, 0), Line(0, 0, 52, 100), Line(52, 100, 52, 0), Line(20, -12, 34, -30)]),
        'O' => (56, &[Line(0, 28, 0, 72), Line(56, 28, 56, 72), Arc(28, 28, 28, 180, 360), Arc(28, 72, 28, 0, 180)]),
        'Ó' => (
            56,
            &[
                Line(0, 28, 0, 72),
                Line(56, 28, 56, 72),
                Arc(28, 28, 28, 180, 360),
                Arc(28, 72, 28, 0, 180),
                Line(22, -12, 36, -30),
            ],
        ),
        'P' => (50, &[Line(0, 100, 0, 0), Line(0, 0, 24, 0), Arc(24, 26, 26, 270, 450), Line(24, 52, 0, 52)]),
        'Q' => (
            56,
            &[
                Line(0, 28, 0, 72),
                Line(56, 28, 56, 72),
                Arc(28, 28, 28, 180, 360),
                Arc(28, 72, 28, 0, 180),
                Line(34, 76, 58, 104),
            ],
        ),
        'R' => (
            50,
            &[
                Line(0, 100, 0, 0),
                Line(0, 0, 24, 0),
                Arc(24, 26, 26, 270, 450),
                Line(24, 52, 0, 52),
                Line(24, 52, 50, 100),
            ],
        ),
        'S' => (50, &[Arc(25, 25, 25, 90, 330), Arc(25, 75, 25, 270, 510)]),
        'Ś' => (50, &[Arc(25, 25, 25, 90, 330), Arc(25, 75, 25, 270, 510), Line(20, -12, 34, -30)]),
        'T' => (52, &[Line(0, 0, 52, 0), Line(26, 0, 26, 100)]),
        'U' => (52, &[Line(0, 0, 0, 74), Line(52, 0, 52, 74), Arc(26, 74, 26, 0, 180)]),
        'V' => (56, &[Line(0, 0, 28, 100), Line(28, 100, 56, 0)]),
        'W' => (76, &[Line(0, 0, 19, 100), Line(19, 100, 38, 24), Line(38, 24, 57, 100), Line(57, 100, 76, 0)]),
        'X' => (56, &[Line(0, 0, 56, 100), Line(56, 0, 0, 100)]),
        'Y' => (56, &[Line(0, 0, 28, 52), Line(56, 0, 28, 52), Line(28, 52, 28, 100)]),
        'Z' => (50, &[Line(0, 0, 50, 0), Line(50, 0, 0, 100), Line(0, 100, 50, 100)]),
        'Ź' => (50, &[Line(0, 0, 50, 0), Line(50, 0, 0, 100), Line(0, 100, 50, 100), Line(20, -12, 34, -30)]),
        'Ż' => (50, &[Line(0, 0, 50, 0), Line(50, 0, 0, 100), Line(0, 100, 50, 100), Dot(25, -20)]),
        // A warning: an exclamation mark in a triangle.
        '⚠' => {
            (84, &[Line(42, 0, 84, 100), Line(84, 100, 0, 100), Line(0, 100, 42, 0), Line(42, 36, 42, 68), Dot(42, 86)])
        }
        // A subscript 2, for CO₂.
        '₂' => (34, &[Arc(17, 62, 17, 180, 390), Line(32, 71, 0, 100), Line(0, 100, 34, 100)]),
        '%' => (60, &[Arc(12, 14, 12, 0, 360), Arc(48, 86, 12, 0, 360), Line(54, 0, 6, 100)]),
        '→' => (60, &[Line(0, 50, 60, 50), Line(60, 50, 38, 28), Line(60, 50, 38, 72)]),
        '∞' => (116, &[Arc(29, 50, 29, 0, 360), Arc(87, 50, 29, 0, 360)]),
        _ => return None,
    };
    Some(Glyph { width, strokes })
}

/// How text is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    /// The grid's height, in pixels: a digit's height without its ink's
    /// overhang.
    pub height: i32,
    /// The stroke's width, in grid units.
    pub weight: i32,
    pub ink: Ink,
}

impl Style {
    /// Grid units to subpixels.
    fn scale(&self, units: i32) -> i32 {
        units * self.height * SUB / EM
    }

    /// The stroke's width, in subpixels.
    pub(crate) fn stroke(&self) -> i32 {
        self.scale(self.weight)
    }

    /// The gap between two glyphs' strokes, in grid units: wider for a
    /// heavier stroke, so the ink between them stays the same.
    fn gap(&self) -> i32 {
        16 + self.weight
    }
}

/// `style`, made smaller where `text` would be wider than `max` subpixels:
/// a long word in a slot sized for figures.
pub fn fitted(text: &str, style: &Style, max: i32) -> Style {
    let wide = width(text, style);
    if wide <= max {
        return *style;
    }
    Style { height: style.height * max / wide, ..*style }
}

/// Whether the font has a glyph for `c`.
pub fn has(c: char) -> bool {
    glyph(c).is_some()
}

/// The width of `text`'s ink, in subpixels.
pub fn width(text: &str, style: &Style) -> i32 {
    let mut units = style.weight;
    for (i, g) in text.chars().filter_map(glyph).enumerate() {
        if i > 0 {
            units += style.gap();
        }
        units += i32::from(g.width);
    }
    style.scale(units)
}

/// Draws `text` centred on `centre`: the middle of its ink across, and the
/// middle of the grid down. Characters the font lacks are skipped.
pub fn draw_centred(frame: &mut Frame, text: &str, centre: Point, style: &Style) {
    let top = top(centre, style);
    for (c, left) in lefts(text, centre.x, style) {
        draw_glyph(frame, c, Point { x: left, y: top }, style);
    }
}

/// The top of the grid for text centred on `centre`, in subpixels.
pub(crate) fn top(centre: Point, style: &Style) -> i32 {
    centre.y - style.scale(EM) / 2
}

/// Each character of `text` the font has, with where its grid starts
/// across, for the text centred on `centre_x` subpixels.
pub(crate) fn lefts<'a>(text: &'a str, centre_x: i32, style: &'a Style) -> impl Iterator<Item = (char, i32)> + 'a {
    let mut x = centre_x - width(text, style) / 2 + style.scale(style.weight) / 2;
    text.chars().filter_map(move |c| {
        let g = glyph(c)?;
        let left = x;
        x += style.scale(i32::from(g.width) + style.gap());
        Some((c, left))
    })
}

/// Draws the glyph for `c` with its grid's top left corner at `at`.
pub(crate) fn draw_glyph(frame: &mut Frame, c: char, at: Point, style: &Style) {
    let Some(g) = glyph(c) else {
        return;
    };
    let stroke = style.scale(style.weight);
    let p = |ux: i16, uy: i16| Point { x: at.x + style.scale(i32::from(ux)), y: at.y + style.scale(i32::from(uy)) };
    for &s in g.strokes {
        match s {
            Line(x0, y0, x1, y1) => shape::line(frame, p(x0, y0), p(x1, y1), stroke, style.ink),
            Arc(cx, cy, r, from, to) => shape::arc(
                frame,
                p(cx, cy),
                style.scale(i32::from(r)),
                i32::from(from),
                i32::from(to),
                stroke,
                style.ink,
            ),
            Dot(cx, cy) => shape::disc(frame, p(cx, cy), stroke * 2 / 3, style.ink),
        }
    }
}

/// The pixels `text` centred on `centre` may light; `None` for no ink.
pub(crate) fn bounds(text: &str, centre: Point, style: &Style) -> Option<Rect> {
    let top = top(centre, style);
    lefts(text, centre.x, style)
        .filter_map(|(c, left)| glyph_bounds(c, Point { x: left, y: top }, style))
        .reduce(Rect::union)
}

/// The pixels the glyph for `c` may light, its grid's top left corner at
/// `at`; `None` for no ink.
pub(crate) fn glyph_bounds(c: char, at: Point, style: &Style) -> Option<Rect> {
    let ink = glyph(c)?.strokes.iter().map(|&s| match s {
        Line(x0, y0, x1, y1) => (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)),
        Arc(cx, cy, r, _, _) => (cx - r, cy - r, cx + r, cy + r),
        Dot(cx, cy) => (cx, cy, cx, cy),
    });
    let (x0, y0, x1, y1) = ink.reduce(|(a, b, c, d), (e, f, g, h)| (a.min(e), b.min(f), c.max(g), d.max(h)))?;
    let x = |v: i16| at.x + style.scale(i32::from(v));
    let y = |v: i16| at.y + style.scale(i32::from(v));
    // A stroke reaches half its width past its spine and a dot two thirds;
    // the edge pixel's anti-aliasing one subpixel more.
    let reach = style.scale(style.weight) + SUB;
    let px = |v: i32| v.div_euclid(SUB).clamp(0, i32::from(SIZE)) as u16;
    let (left, top) = (px(x(x0) - reach), px(y(y0) - reach));
    let (right, bottom) = ((px(x(x1) + reach) + 1).min(SIZE), (px(y(y1) + reach) + 1).min(SIZE));
    (right > left && bottom > top).then(|| Rect { x: left, y: top, width: right - left, height: bottom - top })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STYLE: Style = Style { height: 100, weight: 8, ink: Ink::WHITE };

    /// The columns and rows that hold ink.
    fn ink_box(f: &Frame) -> (u16, u16, u16, u16) {
        let mut b = (SIZE, SIZE, 0, 0);
        for y in 0..SIZE {
            for x in 0..SIZE {
                if f.get(x, y) != 0 {
                    b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
                }
            }
        }
        b
    }

    #[test]
    fn the_bounds_hold_every_lit_pixel() {
        let centre = Point { x: 233 * SUB, y: 233 * SUB };
        for text in ["21,5°", "WILGOTNOŚĆ", "ppm", "30 min", "KONIEC", "∞", "1"] {
            let mut f = Frame::new();
            draw_centred(&mut f, text, centre, &STYLE);
            let b = bounds(text, centre, &STYLE).unwrap();
            for y in 0..SIZE {
                for x in 0..SIZE {
                    if f.get(x, y) != 0 {
                        assert!(
                            (b.x..b.x + b.width).contains(&x) && (b.y..b.y + b.height).contains(&y),
                            "{text}: ({x}, {y}) outside {b:?}"
                        );
                    }
                }
            }
        }
        assert_eq!(bounds(" ", centre, &STYLE), None);
    }

    #[test]
    fn fitted_text_fits() {
        let max = 300 * SUB;
        assert_eq!(fitted("8h", &STYLE, max), STYLE, "short text keeps its size");
        let long = "KONIEC KONIEC";
        assert!(width(long, &STYLE) > max);
        let small = fitted(long, &STYLE, max);
        assert!(width(long, &small) <= max && small.height < STYLE.height);
    }

    #[test]
    fn every_glyph_the_screens_use_exists() {
        for c in "0123456789.,:°- hmpaxinACĆDEGHIKLMNOPRSŚTUVWXYZ₂%→∞".chars() {
            assert!(glyph(c).is_some(), "{c}");
        }
        assert!(glyph('?').is_none());
    }

    #[test]
    fn text_is_centred_where_asked() {
        let mut f = Frame::new();
        draw_centred(&mut f, "20.5", Point { x: 233 * SUB, y: 233 * SUB }, &STYLE);
        let (left, top, right, bottom) = ink_box(&f);
        let mid_x = (i32::from(left) + i32::from(right)) / 2;
        let mid_y = (i32::from(top) + i32::from(bottom)) / 2;
        assert!((mid_x - 233).abs() <= 2, "across: {left}–{right}");
        assert!((mid_y - 233).abs() <= 2, "down: {top}–{bottom}");
        assert!((105..=112).contains(&(bottom - top)), "a grid 100 px tall, plus the ink's overhang: {}", bottom - top);
        let measured = width("20.5", &STYLE) / SUB;
        assert!((i32::from(right - left) - measured).abs() <= 2, "width() matches the ink");
    }

    #[test]
    fn unknown_characters_take_no_room() {
        assert_eq!(width("2?1", &STYLE), width("21", &STYLE));
    }
}
