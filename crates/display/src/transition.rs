//! How one screen gives way to another (§7.1, a proposal).
//!
//! - **Pages** (a swipe on DISPLAY) slide: what lies inside the ring moves
//!   sideways through a round window, the new page pushing the old one out,
//!   from the right for the next page and from the left for the one before.
//!   The ring, the clock above the window and the page dots below it stay
//!   where they are and fade from the old page's to the new one's: the
//!   gauge's band and dot, the bright dot.
//! - **Other screens** (DISPLAY, ADJUST, LEVEL, DURATION, TIMER) fade into each
//!   other. What both draw alike, the ring's track and the clock, stays
//!   still.
//! - **Waking and going dark** are the panel's brightness ([`crate::fade`]),
//!   and a change within one screen moves by itself ([`crate::motion`]).
//!
//! Nothing is drawn while a transition runs: the platform keeps the old
//! picture in one frame, draws the new screen into a second, and sends
//! frames composed of the two row by row ([`Blend::row`]), each one costing
//! about what sending it does. The new screen goes on changing in its frame
//! meanwhile (a turn rolls its figure during a fade), and the next composed
//! frame shows it. At the start the picture is the old one exactly, and at
//! the end the new one.

use heatbus_node::room_unit::interaction::{Page, Pages, Screen};

use crate::frame::{Frame, SIZE};
use crate::motion::eased;
use crate::palette::Palette;
use crate::scene::DONE;
use crate::screen::View;

/// How long a fade takes, ms.
pub const FADE_MS: u64 = 200;
/// How long a slide takes, ms.
pub const SLIDE_MS: u64 = 280;

/// The window pages slide through: a disc inside the ring, between the
/// clock above and the page dots below, in pixels.
const WINDOW_RADIUS: u32 = 196;
const WINDOW_TOP: u16 = 88;
const WINDOW_BOTTOM: u16 = 404;
/// The window's centre, between pixels 232 and 233.
const CENTRE_X2: u32 = SIZE as u32;
/// How far a page slides: the window's width, so the old page and the new
/// never overlap.
const SLIDE_PX: i32 = 2 * WINDOW_RADIUS.cast_signed();

const _: () = assert!(SLIDE_PX % 2 == 0, "slides move whole bytes");

/// How one screen gives way to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Kind {
    /// The new screen shows through the old.
    Fade,
    /// The inside of the ring slides sideways.
    Slide {
        /// Leftwards, the new page coming in from the right, as a swipe to
        /// the next page.
        forward: bool,
    },
}

impl Kind {
    /// How `before` gives way to `after`; `None` where it does not: the
    /// same screen, or to or from dark.
    pub fn between(before: &View, after: &View) -> Option<Kind> {
        match (before.screen, after.screen) {
            (Screen::Off, _) | (_, Screen::Off) => None,
            (Screen::Display { page: a }, Screen::Display { page: b }) if a == b => None,
            (Screen::Display { page: a }, Screen::Display { page: b }) => Some(slide(a, b, after.pages)),
            (a, b) if core::mem::discriminant(&a) == core::mem::discriminant(&b) => None,
            _ => Some(Kind::Fade),
        }
    }

    /// How long it takes, ms.
    pub const fn length_ms(self) -> u64 {
        match self {
            Kind::Fade => FADE_MS,
            Kind::Slide { .. } => SLIDE_MS,
        }
    }
}

/// From page `a` to page `b`: forward where `b` follows `a` among the
/// pages shown, wrapping round as the swipes do, backward where it comes
/// before; a fade where it is neither. With two pages, each follows the
/// other: then home comes first.
fn slide(a: Page, b: Page, pages: Pages) -> Kind {
    let count = pages.shown().count();
    let place = |page| pages.shown().position(|p| p == page);
    let (Some(i), Some(j)) = (place(a), place(b)) else {
        return Kind::Fade;
    };
    if count == 2 {
        Kind::Slide { forward: j > i }
    } else if j == (i + 1) % count {
        Kind::Slide { forward: true }
    } else if i == (j + 1) % count {
        Kind::Slide { forward: false }
    } else {
        Kind::Fade
    }
}

/// A transition under way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    kind: Kind,
    start_ms: u64,
}

impl Transition {
    /// `kind`, starting at `start_ms`.
    pub const fn new(kind: Kind, start_ms: u64) -> Transition {
        Transition { kind, start_ms }
    }

    /// What it is.
    pub const fn kind(&self) -> Kind {
        self.kind
    }

    /// How to compose the frame at `now_ms`, the old frame in `old`'s
    /// colours and the new in `new`'s.
    pub fn blend<'a>(&self, now_ms: u64, old: &'a Palette, new: &'a Palette) -> Blend<'a> {
        Blend::new(self.kind, eased(now_ms, self.start_ms, self.kind.length_ms()), old, new)
    }

    /// Whether it is over at `now_ms`: the frame composed then shows the
    /// new screen alone.
    pub const fn done(&self, now_ms: u64) -> bool {
        now_ms >= self.start_ms + self.kind.length_ms()
    }
}

/// One frame of a transition: how far it has got, and the colours of the
/// old and new pixels mixed that far.
pub struct Blend<'a> {
    kind: Kind,
    /// The colours of the old frame and of the new: a screen that warns
    /// has its own (`screen::tint`).
    old: &'a Palette,
    new: &'a Palette,
    /// Whether the two give every value the same colour, as they do but
    /// to or from a warning; else `steady` says which bytes they do.
    alike: bool,
    steady: [bool; 256],
    /// How far a slide has moved, pixels, even.
    shift: i32,
    /// RGB565 high byte first, for the old value `i >> 4` mixed with the
    /// new value `i & 0x0f`.
    mixed: [[u8; 2]; 256],
}

impl<'a> Blend<'a> {
    /// `kind`, `progress` of `DONE` of the way, the old frame in `old`'s
    /// colours and the new in `new`'s.
    pub fn new(kind: Kind, progress: u16, old: &'a Palette, new: &'a Palette) -> Blend<'a> {
        let progress = progress.min(DONE);
        let (mut mixed, mut steady) = ([[0; 2]; 256], [false; 256]);
        for ((byte, m), s) in (0..=u8::MAX).zip(&mut mixed).zip(&mut steady) {
            *m = mix(old.colour(byte >> 4), new.colour(byte), u32::from(progress)).to_be_bytes();
            *s = old.pair(byte) == new.pair(byte);
        }
        let alike = old.tint() == new.tint();
        let shift = (SLIDE_PX * i32::from(progress) / i32::from(DONE)) & !1;
        Blend { kind, old, new, alike, steady, shift, mixed }
    }

    /// Row `y` from column `x` as the panel takes it ([`Frame::row_rgb565`]),
    /// `old` giving way to `new`. `x` must be even.
    pub fn row(&self, old: &Frame, new: &Frame, y: u16, x: u16, out: &mut [u8]) {
        let (old_row, new_row) = (old.row(y), new.row(y));
        let start = i32::from(x);
        let end = start + pixels(out);
        let (Kind::Slide { forward }, Some((left, right))) = (self.kind, window(y)) else {
            return self.fade(out, start, (start, end), old_row, new_row);
        };
        self.fade(out, start, (start, left), old_row, new_row);
        // Inside the window, runs: the old page where it has got to, black
        // between, the new page where it has got to. Sources outside the
        // window are black, so each run ends where its source leaves it.
        let (s, rest) = (self.shift, SLIDE_PX - self.shift);
        if forward {
            copy(out, start, (left, right - s), Some((old_row, s, self.old)));
            copy(out, start, ((right - s).max(left), (left + rest).min(right)), None);
            copy(out, start, ((left + rest).max(left), right), Some((new_row, -rest, self.new)));
        } else {
            copy(out, start, (left, right - rest), Some((new_row, rest, self.new)));
            copy(out, start, ((right - rest).max(left), (left + s).min(right)), None);
            copy(out, start, ((left + s).max(left), right), Some((old_row, -s, self.old)));
        }
        self.fade(out, start, (right, end), old_row, new_row);
    }

    /// Pixels `from..to` of `out`, which starts at pixel `start`: the old
    /// and the new mixed. Both even.
    fn fade(&self, out: &mut [u8], start: i32, (from, to): (i32, i32), old_row: &[u8], new_row: &[u8]) {
        let Some((dst, first)) = span(out, start, from, to) else {
            return;
        };
        for ((quad, &o), &n) in dst.chunks_exact_mut(4).zip(&old_row[first..]).zip(&new_row[first..]) {
            if o == n && (self.alike || self.steady[usize::from(o)]) {
                // Black, or what both draw alike: most of the panel.
                quad.copy_from_slice(self.new.pair(o));
            } else {
                let left = self.mixed[usize::from((o & 0xf0) | (n >> 4))];
                let right = self.mixed[usize::from((o << 4) | (n & 0x0f))];
                quad.copy_from_slice(&[left[0], left[1], right[0], right[1]]);
            }
        }
    }
}

/// Pixels `from..to` of `out`, which starts at pixel `start`, from `source`
/// shifted (the source's pixel is the output's plus the shift) in its
/// palette's colours, or black.
/// All even.
fn copy(out: &mut [u8], start: i32, (from, to): (i32, i32), source: Option<(&[u8], i32, &Palette)>) {
    let Some((dst, first)) = span(out, start, from, to) else {
        return;
    };
    match source {
        Some((row, shift, palette)) => {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_possible_wrap,
                clippy::cast_sign_loss,
                reason = "a byte of the row: the window keeps the source inside it"
            )]
            let first = (2 * first as i32 + shift) as usize / 2;
            for (quad, &two) in dst.chunks_exact_mut(4).zip(&row[first..]) {
                quad.copy_from_slice(palette.pair(two));
            }
        }
        None => dst.fill(0),
    }
}

/// The bytes of `out`, which starts at pixel `start`, for pixels
/// `from..to` cut to it, and the frame byte of the first; `None` if empty.
#[expect(clippy::cast_sign_loss, reason = "`start` is a column of the panel, and the span lies after it")]
fn span(out: &mut [u8], start: i32, from: i32, to: i32) -> Option<(&mut [u8], usize)> {
    let end = start + pixels(out);
    let (from, to) = (from.max(start), to.min(end));
    let bytes = |px: i32| (px - start) as usize * 2;
    (to > from).then(|| (&mut out[bytes(from)..bytes(to)], from as usize / 2))
}

/// The pixels `out` holds, at two bytes each; its whole pairs, as frame
/// bytes hold pixels in pairs.
#[expect(clippy::cast_possible_truncation, clippy::cast_possible_wrap, reason = "at most a row of the panel")]
const fn pixels(out: &[u8]) -> i32 {
    (out.len() / 4 * 2) as i32
}

/// The columns of the slide's window on row `y`, both even: `None` above
/// or below it.
fn window(y: u16) -> Option<(i32, i32)> {
    if !(WINDOW_TOP..WINDOW_BOTTOM).contains(&y) {
        return None;
    }
    // In half pixels from the centre, which lies between two pixels.
    let dy2 = (2 * u32::from(y) + 1).abs_diff(CENTRE_X2);
    let half2 = (4 * WINDOW_RADIUS * WINDOW_RADIUS).checked_sub(dy2 * dy2)?.isqrt();
    // Inward to whole pixels, then to even columns, alike on both sides.
    let left = CENTRE_X2.saturating_sub(half2).div_ceil(2).next_multiple_of(2);
    let right_x2 = CENTRE_X2 + half2;
    let right = (right_x2 / 2) & !1;
    (right > left).then_some((left.cast_signed(), right.cast_signed()))
}

/// RGB565 `a` mixed with `b`, `t` of [`DONE`] of the way to `b`: `a` at 0,
/// `b` at [`DONE`].
fn mix(a: u16, b: u16, t: u32) -> u16 {
    let done = u32::from(DONE);
    #[expect(clippy::cast_possible_truncation, reason = "at most the channel's mask")]
    let channel = |shift: u16, mask: u16| {
        let (from, to) = (u32::from((a >> shift) & mask), u32::from((b >> shift) & mask));
        (((from * (done - t) + to * t + done / 2) / done) as u16) << shift
    };
    channel(11, 0x1f) | channel(5, 0x3f) | channel(0, 0x1f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{COVERED, Ink};
    use crate::palette::Tint;
    use heatbus_control::levels::Level;
    use heatbus_control::plan::LevelSet;
    use heatbus_node::room_unit::Persistent;
    use heatbus_registers::enums::Accent;

    const AMBER: Palette = Palette::new(Tint::Accent(Accent::Amber));
    const RED: Palette = Palette::new(Tint::Alert);
    use crate::motion::Pose;
    use crate::screen::scene;
    use heatbus_node::room_unit::ends::Span;
    use heatbus_node::room_unit::interaction::{HoldButton, Notice};
    use heatbus_protocol::units::{CentiCelsius, DeciCelsius};

    fn view(screen: Screen) -> View {
        View {
            screen,
            temp_air: Some(CentiCelsius(2_140)),
            setpoint: DeciCelsius(210),
            baseline: DeciCelsius(200),
            held: false,
            ends: None,
            then: None,
            next: None,
            hold_button: HoldButton::Active,
            clock_min: Some(21 * 60 + 47),
            date: Some(9_840),
            appearance: Persistent::DEFAULT.appearance,
            link_lost: false,
            coming: None,
            floor: None,
            min: DeciCelsius(50),
            max: DeciCelsius(300),
            pages: Pages { sensors: 0x0F0F, levels: LevelSet::NONE },
            level: None,
            humidity: Some(4_500),
            co2: Some(800),
            voc: Some(100),
            nox: Some(1),
            pressure: Some(101_300),
        }
    }

    fn page(page: Page) -> View {
        view(Screen::Display { page })
    }

    fn drawn(v: &View) -> Frame {
        let mut f = Frame::new();
        scene(v, &Pose::STILL).render(&mut f);
        f
    }

    fn row(blend: &Blend, old: &Frame, new: &Frame, y: u16) -> Vec<u8> {
        let mut out = vec![0; usize::from(SIZE) * 2];
        blend.row(old, new, y, 0, &mut out);
        out
    }

    fn plain(f: &Frame, y: u16) -> Vec<u8> {
        let mut out = vec![0; usize::from(SIZE) * 2];
        f.row_rgb565(&AMBER, y, 0, &mut out);
        out
    }

    #[test]
    fn pages_slide_the_way_the_swipe_went() {
        let forward = Some(Kind::Slide { forward: true });
        let backward = Some(Kind::Slide { forward: false });
        assert_eq!(Kind::between(&page(Page::Home), &page(Page::Humidity)), forward);
        assert_eq!(Kind::between(&page(Page::Humidity), &page(Page::Home)), backward);
        assert_eq!(Kind::between(&page(Page::Pressure), &page(Page::Home)), forward, "wrapping round");
        assert_eq!(Kind::between(&page(Page::Home), &page(Page::Pressure)), backward);
        assert_eq!(Kind::between(&page(Page::Home), &page(Page::Air)), Some(Kind::Fade), "not a neighbour");
        let two = |p: Page| View { pages: Pages { sensors: 0x0101, levels: LevelSet::NONE }, ..page(p) };
        assert_eq!(Kind::between(&two(Page::Home), &two(Page::Humidity)), forward);
        assert_eq!(Kind::between(&two(Page::Humidity), &two(Page::Home)), backward);
        let levels = LevelSet::NONE.with(Level::NORMAL).with(Level::of(2));
        let week = |p: Page| View { pages: Pages { sensors: 0x0101, levels }, ..page(p) };
        let [normal, second] = [Level::NORMAL, Level::of(2)].map(|level| week(Page::Level(level)));
        assert_eq!(Kind::between(&week(Page::Home), &normal), backward);
        assert_eq!(Kind::between(&normal, &second), backward, "over the level with no page");
        assert_eq!(Kind::between(&second, &week(Page::Humidity)), backward, "and round to the readings");
        assert_eq!(Kind::between(&normal, &page(Page::Home)), Some(Kind::Fade), "the week changes nothing any more");
    }

    #[test]
    fn other_screens_fade_and_the_same_screen_does_not_change() {
        let adjust = |c: i16| view(Screen::Adjust { candidate: DeciCelsius(c), limit: None });
        let fade = Some(Kind::Fade);
        assert_eq!(Kind::between(&page(Page::Co2), &adjust(210)), fade);
        assert_eq!(Kind::between(&adjust(210), &page(Page::Home)), fade);
        let duration = view(Screen::Duration { value: DeciCelsius(180), span: Some(Span::Until(0)) });
        assert_eq!(Kind::between(&adjust(180), &duration), fade);
        assert_eq!(Kind::between(&adjust(210), &adjust(215)), None);
        let level = Level::of(1);
        let set = |c: i16| view(Screen::Level { level, candidate: DeciCelsius(c), limit: None });
        assert_eq!(Kind::between(&page(Page::Level(level)), &set(210)), fade);
        assert_eq!(Kind::between(&set(210), &set(215)), None);
        assert_eq!(Kind::between(&page(Page::Home), &page(Page::Home)), None);
        let timer = |span| view(Screen::Timer { span });
        assert_eq!(Kind::between(&timer(None), &timer(Some(Span::End))), None);
        assert_eq!(Kind::between(&view(Screen::Off), &page(Page::Home)), None, "waking is the brightness");
        assert_eq!(Kind::between(&adjust(210), &view(Screen::Off)), None);
        let notice = |what| view(Screen::Notice(what));
        assert_eq!(Kind::between(&page(Page::Home), &notice(Notice::Updating)), Some(Kind::Fade));
        assert_eq!(Kind::between(&notice(Notice::Starting), &page(Page::Home)), Some(Kind::Fade));
    }

    #[test]
    fn a_transition_starts_at_the_old_picture_and_ends_at_the_new() {
        let pairs = [
            (page(Page::Home), page(Page::Humidity)),
            (page(Page::Co2), page(Page::Humidity)),
            (page(Page::Home), view(Screen::Adjust { candidate: DeciCelsius(215), limit: None })),
        ];
        for (a, b) in pairs {
            let kind = Kind::between(&a, &b).unwrap();
            let (old, new) = (drawn(&a), drawn(&b));
            let t = Transition::new(kind, 100);
            for y in (0..SIZE).step_by(7) {
                assert_eq!(
                    row(&t.blend(100, &AMBER, &AMBER), &old, &new, y),
                    plain(&old, y),
                    "{kind:?} row {y} at the start"
                );
                assert_eq!(
                    row(&t.blend(100 + kind.length_ms(), &AMBER, &AMBER), &old, &new, y),
                    plain(&new, y),
                    "{kind:?} row {y}"
                );
            }
            assert!(!t.done(99 + kind.length_ms()) && t.done(100 + kind.length_ms()));
        }
    }

    #[test]
    fn what_both_screens_draw_alike_stays_still() {
        let (a, b) = (page(Page::Home), view(Screen::Adjust { candidate: DeciCelsius(215), limit: None }));
        let (old, new) = (drawn(&a), drawn(&b));
        let blend = Blend::new(Kind::Fade, DONE / 2, &AMBER, &AMBER);
        for y in [66, 233, 300] {
            let (mixed, before, after) = (row(&blend, &old, &new, y), plain(&old, y), plain(&new, y));
            for x in 0..usize::from(SIZE) {
                if before[2 * x..2 * x + 2] == after[2 * x..2 * x + 2] {
                    assert_eq!(mixed[2 * x..2 * x + 2], before[2 * x..2 * x + 2], "({x}, {y})");
                }
            }
        }
    }

    #[test]
    fn a_page_slides_inside_the_window_and_the_ring_fades() {
        let (mut old, new) = (Frame::new(), Frame::new());
        old.plot(250, 233, Ink::WHITE, COVERED);
        old.plot(450, 233, Ink::WHITE, COVERED);
        let blend = Blend::new(Kind::Slide { forward: true }, DONE / 4, &AMBER, &AMBER);
        let shift = usize::try_from(blend.shift).unwrap();
        assert!(shift > 0 && shift.is_multiple_of(2));
        let out = row(&blend, &old, &new, 233);
        let lit = |x: usize| out[2 * x..2 * x + 2] != [0, 0];
        assert!(lit(250 - shift) && !lit(250), "inside the window it moved left");
        assert!(lit(450), "the ring's zone does not move");
        assert_ne!(out[900..902], AMBER.colour(15).to_be_bytes(), "but fades");
        let back = row(&Blend::new(Kind::Slide { forward: false }, DONE / 4, &AMBER, &AMBER), &old, &new, 233);
        assert!(back[2 * (250 + shift)..2 * (250 + shift) + 2] != [0, 0], "and right going back");
    }

    /// The composed rows are those of the rule, pixel by pixel: in the
    /// window a page's pixel comes from where it has slid from, if that lies
    /// in the window; elsewhere the old and new are mixed.
    #[test]
    fn composed_rows_follow_the_rule() {
        // A stuffy room's CO₂ in the accent's values, which a warning shows
        // red; also as both pictures, alike byte for byte but not in colour.
        let stuffy = || drawn(&View { co2: Some(1_800), ..page(Page::Co2) });
        let pressure = || drawn(&page(Page::Pressure));
        let kinds = [Kind::Fade, Kind::Slide { forward: true }, Kind::Slide { forward: false }];
        // One palette, and a warning's red giving way to amber.
        let palettes = [(&AMBER, &AMBER), (&RED, &AMBER)];
        // One pair of frames at a time: they are large for a test's stack.
        for pair in 0..3 {
            let (old, new) = match pair {
                0 => (drawn(&page(Page::Co2)), pressure()),
                1 => (stuffy(), pressure()),
                _ => (stuffy(), stuffy()),
            };
            let (old, new) = (&old, &new);
            for (kind, (old_palette, new_palette)) in kinds.into_iter().flat_map(|k| palettes.map(|c| (k, c))) {
                for progress in [0, 1, 500, 999, DONE] {
                    let blend = Blend::new(kind, progress, old_palette, new_palette);
                    let shift = blend.shift;
                    for y in (0..SIZE).step_by(3) {
                        let (x, width) = (14, 436);
                        let mut out = vec![0; usize::from(width) * 2];
                        blend.row(old, new, y, x, &mut out);
                        for px in x..x + width {
                            let column = i32::from(px);
                            let at = |f: &Frame, src: i32| u16::try_from(src).map_or(0, |src| f.get(src, y));
                            let want = match (kind, window(y)) {
                                (Kind::Slide { forward }, Some((left, right))) if (left..right).contains(&column) => {
                                    let dir = if forward { 1 } else { -1 };
                                    let from_old = column + dir * shift;
                                    let from_new = column - dir * (SLIDE_PX - shift);
                                    let inside = |c: &i32| (left..right).contains(c);
                                    let colour = if inside(&from_old) {
                                        old_palette.colour(at(old, from_old))
                                    } else if inside(&from_new) {
                                        new_palette.colour(at(new, from_new))
                                    } else {
                                        0
                                    };
                                    colour.to_be_bytes()
                                }
                                _ => blend.mixed[usize::from(old.get(px, y) << 4 | new.get(px, y))],
                            };
                            let i = usize::from(px - x) * 2;
                            assert_eq!(out[i..i + 2], want, "{kind:?} at {progress}: ({px}, {y})");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_window_is_round_and_even() {
        assert_eq!(window(WINDOW_TOP - 1), None);
        assert_eq!(window(WINDOW_BOTTOM), None);
        let (left, right) = window(233).unwrap();
        assert!(left % 2 == 0 && right % 2 == 0);
        assert!(right - left <= SLIDE_PX && right - left >= SLIDE_PX - 4, "{left}..{right}");
        let (l, r) = window(WINDOW_TOP).unwrap();
        assert!(l > left && r < right);
        assert_eq!(233 - l, r - 233, "symmetric round the centre");
    }

    #[test]
    fn mixing_runs_from_one_colour_to_the_other() {
        assert_eq!(mix(AMBER.colour(7), AMBER.colour(15), 0), AMBER.colour(7));
        assert_eq!(mix(AMBER.colour(7), AMBER.colour(15), u32::from(DONE)), AMBER.colour(15));
        assert_eq!(mix(0, 0xffff, u32::from(DONE) / 2), 0x8410, "half of each channel");
    }
}
