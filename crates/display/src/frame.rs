//! The frame the room unit draws into (§7.1): 466×466 pixels at 4 bits
//! each, 106 KiB, where a 16-bit frame (434 KB) does not fit beside the
//! firmware. Each value is black, one of seven levels of the accent or one
//! of eight of white, the only colours the design draws in; the levels
//! carry anti-aliasing. [`Frame::row_rgb565`] expands a row through a
//! [`Palette`] on its way to the panel.
//!
//! The frame does not track what changed: the screens' scenes do
//! ([`crate::scene`]). To draw a change, clear the rectangles where the
//! pictures differ ([`Frame::clear_rect`]), draw the new picture clipped to
//! each ([`Frame::set_clip`]), and send them to the panel. Two cores can
//! share the drawing: each draws every other row ([`Rows`]) into a frame of
//! its own, and one copies the other's rows into its frame
//! ([`Frame::copy_rect`]).

use core::iter::StepBy;
use core::ops::Range;

use crate::palette::Palette;

/// The panel's side, in pixels.
pub const SIZE: u16 = 466;
const BYTES: usize = SIZE as usize * SIZE as usize / 2;
const ROW_BYTES: usize = SIZE as usize / 2;
const _: () = assert!(SIZE.is_multiple_of(2), "two pixels to a byte");

/// Full coverage of a pixel by a shape, in [`Ink::shade`]'s units.
pub const COVERED: u8 = 16;

/// The first value of each colour, and how many levels each has.
pub(crate) const ACCENT_BASE: u8 = 1;
pub(crate) const WHITE_BASE: u8 = 8;
pub(crate) const ACCENT_LEVELS: u8 = 7;
pub(crate) const WHITE_LEVELS: u8 = 8;

/// The light of each value, 0–255, so a fainter edge never covers a
/// brighter stroke where two shapes meet.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a level of its ramp, times 255 over the ramp's length: at most 255"
)]
const LIGHT: [u8; 16] = {
    let mut light = [0u8; 16];
    let mut value: u8 = 1;
    while value < 16 {
        let (base, levels) = if value < WHITE_BASE { (ACCENT_BASE, ACCENT_LEVELS) } else { (WHITE_BASE, WHITE_LEVELS) };
        light[value as usize] = ((value - base + 1) as u32 * 255 / levels as u32) as u8;
        value += 1;
    }
    light
};

/// What a shape is drawn in: the accent or white, and how bright.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Ink {
    /// The palette value of level 1.
    base: u8,
    /// The brightest level used, at full coverage.
    level: u8,
}

impl Ink {
    /// The full accent: what can be changed, or has not been confirmed.
    pub const ACCENT: Ink = Ink::accent(ACCENT_LEVELS);
    /// Full white: what is measured.
    pub const WHITE: Ink = Ink::white(WHITE_LEVELS);

    /// The accent at `level` of 7; higher values are the full accent.
    pub const fn accent(level: u8) -> Ink {
        Ink { base: ACCENT_BASE, level: if level > ACCENT_LEVELS { ACCENT_LEVELS } else { level } }
    }

    /// White at `level` of 8; higher values are full white.
    pub const fn white(level: u8) -> Ink {
        Ink { base: WHITE_BASE, level: if level > WHITE_LEVELS { WHITE_LEVELS } else { level } }
    }

    /// The palette value this ink gives a pixel at `coverage` of
    /// [`COVERED`]; 0 (black) where that rounds to no light.
    pub const fn shade(self, coverage: u8) -> u8 {
        let coverage = if coverage < COVERED { coverage } else { COVERED };
        #[expect(clippy::cast_possible_truncation, reason = "at most `level`, below 16")]
        let level = ((self.level as u16 * coverage as u16 + COVERED as u16 / 2) / COVERED as u16) as u8;
        if level == 0 { 0 } else { self.base + level - 1 }
    }

    /// [`Ink::shade`] at every coverage from 0 to [`COVERED`], for a shape
    /// to look up per pixel.
    pub const fn shades(self) -> [u8; COVERED as usize + 1] {
        let mut shades = [0; COVERED as usize + 1];
        let mut c = 0;
        while c <= COVERED {
            shades[c as usize] = self.shade(c);
            c += 1;
        }
        shades
    }
}

/// Which rows drawing lands on, where two cores share it: every other row
/// each. Neighbouring rows hold nearly the same ink, so the cores' shares
/// are even on any screen (halves were not: the ring is open at the bottom,
/// and ADJUST's filled arc lies on the left), and each row's work (where a
/// shape crosses it) is done by one core, not by both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Rows {
    /// Every row.
    All,
    /// Rows 0, 2, 4, …
    Even,
    /// Rows 1, 3, 5, …
    Odd,
}

impl Rows {
    /// Whether row `y` is one of them.
    pub const fn has(self, y: u16) -> bool {
        match self {
            Rows::All => true,
            Rows::Even => y.is_multiple_of(2),
            Rows::Odd => !y.is_multiple_of(2),
        }
    }

    /// Those of `rows`.
    pub fn within(self, rows: Range<u16>) -> StepBy<Range<u16>> {
        let (start, step) = match self {
            Rows::All => (rows.start, 1),
            _ if self.has(rows.start) => (rows.start, 2),
            _ => (rows.start.saturating_add(1), 2),
        };
        (start..rows.end.max(start)).step_by(step)
    }
}

/// A rectangle of the panel, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Rect {
    /// The left edge.
    pub x: u16,
    /// The top edge.
    pub y: u16,
    /// Across, in pixels.
    pub width: u16,
    /// Down, in pixels.
    pub height: u16,
}

impl Rect {
    /// The whole panel.
    pub const FULL: Rect = Rect { x: 0, y: 0, width: SIZE, height: SIZE };

    /// The part of `self` inside `other`; `None` if they do not meet.
    pub fn intersect(self, other: Rect) -> Option<Rect> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        (right > x && bottom > y).then(|| Rect { x, y, width: right - x, height: bottom - y })
    }

    /// The smallest rectangle holding both.
    #[must_use]
    pub fn union(self, other: Rect) -> Rect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Rect { x, y, width: right - x, height: bottom - y }
    }

    /// Grown to even edges, as the panel's windows need (`co5300::Area`).
    #[must_use]
    pub const fn to_even(self) -> Rect {
        let x = self.x & !1;
        let y = self.y & !1;
        let right = (self.x + self.width + 1) & !1;
        let bottom = (self.y + self.height + 1) & !1;
        Rect { x, y, width: right - x, height: bottom - y }
    }
}

/// The frame, two pixels to a byte, the left one in the high nibble.
///
/// Drawing can be confined to a rectangle ([`Frame::set_clip`]): to redraw
/// part of a picture, clear that part ([`Frame::clear_rect`]), clip to it
/// and draw everything again; what lies outside is not touched, and a shape
/// outside it costs next to nothing. It can be confined to every other row
/// too ([`Frame::set_rows`]), where two cores share the drawing.
///
/// The pixels start on a word, in every frame, so that copying between two
/// frames ([`Frame::copy_rect`]) moves words: two frames 2 bytes apart
/// copied a byte at a time, 1.5 ms for half the panel (bench, 2026-12-11).
/// They start on 32 bytes, too: the RP2350 stripes its SRAM a word to each
/// of 8 banks, and where two cores draw into two frames at once, how often
/// they meet in a bank depends on how far apart the frames lie, modulo 32
/// bytes. In a build whose frames had moved by 8 bytes, a transition's
/// screen took 13.6 ms to draw rather than 9.8, and transitions 1.5 ms
/// longer on average (bench, 2026-12-11); aligned, every build draws alike.
#[repr(C, align(32))]
pub struct Frame {
    pixels: [u8; BYTES],
    /// Where drawing lands; `None`, the whole panel. All zeros, so a frame
    /// in a static takes no flash and no copying at start-up.
    clip: Option<Rect>,
    /// On which rows; [`Rows::All`], the first variant, so zero too.
    rows: Rows,
}

impl Default for Frame {
    fn default() -> Self {
        Self::new()
    }
}

impl Frame {
    /// All black.
    #[expect(clippy::large_stack_arrays, reason = "the firmware builds its frames in statics, at compile time")]
    pub const fn new() -> Frame {
        Frame { pixels: [0; BYTES], clip: None, rows: Rows::All }
    }

    /// All black again.
    pub fn clear(&mut self) {
        self.pixels.fill(0);
    }

    /// `rect`, grown to even edges as the panel takes it ([`Rect::to_even`]),
    /// black again on the rows drawing lands on ([`Frame::set_rows`]);
    /// returns what was cleared. The rest of the picture stays.
    pub fn clear_rect(&mut self, rect: Rect) -> Rect {
        let r = rect.to_even().intersect(Rect::FULL).unwrap_or(Rect { x: 0, y: 0, width: 0, height: 0 });
        // Even edges: whole bytes.
        for y in self.rows.within(r.y..r.y + r.height) {
            let row = usize::from(y) * ROW_BYTES;
            self.pixels[row + usize::from(r.x) / 2..row + usize::from(r.x + r.width) / 2].fill(0);
        }
        r
    }

    /// `rows` of `rect` in `other`'s picture, copied into this one; across,
    /// grown to whole bytes (two pixels to a byte), which a rectangle with
    /// even edges already is.
    pub fn copy_rect(&mut self, other: &Frame, rect: Rect, rows: Rows) {
        let Some(r) = rect.intersect(Rect::FULL) else {
            return;
        };
        let columns = usize::from(r.x) / 2..usize::from(r.x + r.width).div_ceil(2);
        for y in rows.within(r.y..r.y + r.height) {
            let row = usize::from(y) * ROW_BYTES;
            let bytes = row + columns.start..row + columns.end;
            self.pixels[bytes.clone()].copy_from_slice(&other.pixels[bytes]);
        }
    }

    /// Confines drawing to `rect` until [`Frame::reset_clip`].
    pub const fn set_clip(&mut self, rect: Rect) {
        self.clip = Some(rect);
    }

    /// Where drawing lands now.
    pub const fn clip(&self) -> Rect {
        match self.clip {
            Some(r) => r,
            None => Rect::FULL,
        }
    }

    /// Drawing lands anywhere on the panel again.
    pub const fn reset_clip(&mut self) {
        self.clip = None;
    }

    /// Confines drawing, and clearing, to `rows`, until set to
    /// [`Rows::All`] again.
    pub const fn set_rows(&mut self, rows: Rows) {
        self.rows = rows;
    }

    /// The rows drawing lands on now.
    pub const fn rows(&self) -> Rows {
        self.rows
    }

    /// Whether both frames hold the same picture.
    pub fn same_pixels(&self, other: &Frame) -> bool {
        self.pixels == other.pixels
    }

    /// The palette value at (`x`, `y`).
    pub fn get(&self, x: u16, y: u16) -> u8 {
        let byte = self.pixels[usize::from(y) * ROW_BYTES + usize::from(x / 2)];
        if x.is_multiple_of(2) { byte >> 4 } else { byte & 0x0f }
    }

    /// Lights (`x`, `y`) with `ink` at `coverage` of [`COVERED`]. A pixel
    /// already brighter keeps its value. Off the panel, nothing happens.
    pub fn plot(&mut self, x: i32, y: i32, ink: Ink, coverage: u8) {
        let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
            return;
        };
        let c = self.clip();
        if !(c.x..c.x + c.width).contains(&x) || !(c.y..c.y + c.height).contains(&y) || !self.rows.has(y) {
            return;
        }
        self.light(x, y, ink.shade(coverage));
    }

    /// Lights (`x`, `y`) with palette `value` ([`Ink::shade`]) unless it
    /// already shows a brighter one. Off the panel, nothing happens. Unlike
    /// [`Frame::plot`] it ignores the clip and the rows: a shape clips its
    /// spans once, and visits only those rows.
    #[inline]
    pub(crate) fn light(&mut self, x: u16, y: u16, value: u8) {
        if x >= SIZE || y >= SIZE {
            return;
        }
        let value = value & 0x0f;
        let byte = &mut self.pixels[usize::from(y) * ROW_BYTES + usize::from(x / 2)];
        let shift = if x.is_multiple_of(2) { 4 } else { 0 };
        if LIGHT[usize::from(value)] > LIGHT[usize::from((*byte >> shift) & 0x0f)] {
            *byte = (*byte & !(0x0f << shift)) | (value << shift);
        }
    }

    /// Row `y` from column `x` as the panel takes it, through `palette`:
    /// RGB565, high byte first, `out.len() / 2` pixels. `x` must be even.
    pub fn row_rgb565(&self, palette: &Palette, y: u16, x: u16, out: &mut [u8]) {
        for (pair, &two) in out.chunks_exact_mut(4).zip(&self.row(y)[usize::from(x / 2)..]) {
            pair.copy_from_slice(palette.pair(two));
        }
    }

    /// Row `y` as stored, two pixels to a byte.
    pub(crate) fn row(&self, y: u16) -> &[u8] {
        let start = usize::from(y) * ROW_BYTES;
        &self.pixels[start..start + ROW_BYTES]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::Tint;
    use heatbus_registers::enums::Accent;

    #[test]
    fn even_and_odd_rows_take_turns() {
        let all = |rows: Rows, r: Range<u16>| rows.within(r).collect::<Vec<_>>();
        assert_eq!(all(Rows::All, 3..7), [3, 4, 5, 6]);
        assert_eq!(all(Rows::Even, 3..7), [4, 6]);
        assert_eq!(all(Rows::Odd, 3..7), [3, 5]);
        assert_eq!(all(Rows::Even, 4..5), [4]);
        assert_eq!(all(Rows::Odd, 4..5), [] as [u16; 0]);
        assert_eq!(all(Rows::Odd, 4..4), [] as [u16; 0]);
        assert!(Rows::Even.has(0) && !Rows::Even.has(1) && Rows::Odd.has(465) && Rows::All.has(7));
    }

    #[test]
    fn drawing_clearing_and_copying_keep_to_their_rows() {
        let mut f = Frame::new();
        f.set_rows(Rows::Odd);
        f.plot(12, 4, Ink::WHITE, COVERED);
        f.plot(12, 5, Ink::WHITE, COVERED);
        assert_eq!((f.get(12, 4), f.get(12, 5)), (0, 15), "drawn on odd rows only");
        f.set_rows(Rows::All);
        f.plot(12, 4, Ink::WHITE, COVERED);
        f.set_rows(Rows::Even);
        f.clear_rect(Rect { x: 10, y: 4, width: 4, height: 2 });
        assert_eq!((f.get(12, 4), f.get(12, 5)), (0, 15), "cleared on even rows only");
        let mut g = Frame::new();
        g.copy_rect(&f, Rect { x: 10, y: 4, width: 4, height: 2 }, Rows::Odd);
        assert_eq!((g.get(12, 4), g.get(12, 5), g.get(14, 5)), (0, 15, 0), "copied: its rows, within the rectangle");
    }

    #[test]
    fn a_brighter_pixel_stays() {
        let mut f = Frame::new();
        f.plot(10, 10, Ink::WHITE, COVERED);
        f.plot(10, 10, Ink::WHITE, COVERED / 2);
        assert_eq!(f.get(10, 10), 15);
        f.plot(11, 10, Ink::accent(3), COVERED);
        f.plot(11, 10, Ink::WHITE, COVERED);
        assert_eq!((f.get(11, 10), f.get(10, 10)), (15, 15), "neighbours in one byte");
    }

    #[test]
    fn off_the_panel_is_ignored() {
        let mut f = Frame::new();
        f.plot(-1, 0, Ink::WHITE, COVERED);
        f.plot(0, i32::from(SIZE), Ink::WHITE, COVERED);
        assert!(f.same_pixels(&Frame::new()));
    }

    #[test]
    fn a_clip_confines_drawing_and_a_partial_clear_keeps_the_rest() {
        let mut f = Frame::new();
        f.plot(10, 10, Ink::WHITE, COVERED);
        f.plot(40, 10, Ink::WHITE, COVERED);
        let r = f.clear_rect(Rect { x: 35, y: 5, width: 9, height: 9 });
        assert_eq!(r, Rect { x: 34, y: 4, width: 10, height: 10 }, "grown to even edges");
        assert_eq!((f.get(10, 10), f.get(40, 10)), (15, 0), "the rest stays");
        f.set_clip(r);
        f.plot(20, 10, Ink::WHITE, COVERED);
        f.plot(41, 10, Ink::WHITE, COVERED);
        f.reset_clip();
        assert_eq!((f.get(20, 10), f.get(41, 10)), (0, 15), "only inside the clip");
        f.clear();
        assert!(f.same_pixels(&Frame::new()));
    }

    #[test]
    fn rows_expand_through_the_palette() {
        let mut f = Frame::new();
        f.plot(2, 1, Ink::WHITE, COVERED);
        f.plot(3, 1, Ink::ACCENT, COVERED);
        let mut out = [0u8; 8];
        f.row_rgb565(&Palette::new(Tint::Accent(Accent::Amber)), 1, 2, &mut out);
        assert_eq!(out, [0xff, 0xff, 0xfd, 0x60, 0, 0, 0, 0]);
    }

    #[test]
    fn rects_grow_to_even_edges() {
        let r = Rect { x: 3, y: 4, width: 4, height: 3 }.to_even();
        assert_eq!(r, Rect { x: 2, y: 4, width: 6, height: 4 });
    }
}
