//! A geometric stroke font, drawn with [`crate::shape`] at any size: the
//! digits, and the few letters the screens need (`h` and `m` for durations,
//! `MAX` and `MIN` for the policy's limits, §9.6). Each glyph is a handful of
//! lines and arcs on a grid 100 units tall, `y` down. A font built from
//! strokes needs no font file, so there is no licence to carry and no
//! bitmap to store.
//!
//! The strokes run along the centre of the ink: a glyph's ink spreads half
//! the stroke's width around them, so it reaches half a stroke outside the
//! grid on every side.

use crate::frame::{Frame, Ink};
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
        'A' => (56, &[Line(0, 100, 28, 0), Line(28, 0, 56, 100), Line(10, 64, 46, 64)]),
        'I' => (0, &[Line(0, 0, 0, 100)]),
        'M' => (56, &[Line(0, 100, 0, 0), Line(0, 0, 28, 64), Line(28, 64, 56, 0), Line(56, 0, 56, 100)]),
        'N' => (52, &[Line(0, 100, 0, 0), Line(0, 0, 52, 100), Line(52, 100, 52, 0)]),
        'X' => (56, &[Line(0, 0, 56, 100), Line(56, 0, 0, 100)]),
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

    /// The gap between two glyphs' strokes, in grid units: wider for a
    /// heavier stroke, so the ink between them stays the same.
    fn gap(&self) -> i32 {
        16 + self.weight
    }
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
    let left = centre.x - width(text, style) / 2 + style.scale(style.weight) / 2;
    let top = centre.y - style.scale(EM) / 2;
    let stroke = style.scale(style.weight);
    let at =
        |x: i32, ux: i16, uy: i16| Point { x: x + style.scale(i32::from(ux)), y: top + style.scale(i32::from(uy)) };
    let mut x = left;
    for g in text.chars().filter_map(glyph) {
        for &s in g.strokes {
            match s {
                Line(x0, y0, x1, y1) => shape::line(frame, at(x, x0, y0), at(x, x1, y1), stroke, style.ink),
                Arc(cx, cy, r, from, to) => shape::arc(
                    frame,
                    at(x, cx, cy),
                    style.scale(i32::from(r)),
                    i32::from(from),
                    i32::from(to),
                    stroke,
                    style.ink,
                ),
                Dot(cx, cy) => shape::disc(frame, at(x, cx, cy), stroke * 2 / 3, style.ink),
            }
        }
        x += style.scale(i32::from(g.width) + style.gap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::SIZE;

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
    fn every_glyph_the_screens_use_exists() {
        for c in "0123456789.°- hmAIMNX".chars() {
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
