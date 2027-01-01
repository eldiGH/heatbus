//! What moves when a value on the screen changes (§7.1, a proposal): the
//! large figure rolls, the new value coming in from below as it rises and
//! from above as it falls, only its changed digits where the rest stays;
//! the ring's moving end (ADJUST's fill, home's dot, a hold's length, a
//! reading's dot) glides to its new place. Both ease out: fast at first,
//! settling gently.
//!
//! Only a change within one screen moves; a new screen or page appears at
//! once. A change that comes while a glide runs carries it on from where
//! it is; one that comes while a roll runs starts a new roll from the value
//! the last one was bringing in.
//!
//! The caller's contract: call [`Motion::aim`] with each view the screen
//! is to show, then draw [`crate::screen::scene`] with [`Motion::pose`] at
//! the same time, and keep drawing frames while [`Motion::busy`] says so.
//! Time is the caller's monotonic clock, in ms.

use crate::font::Style;
use crate::scene::DONE;
use crate::screen::{Moving, View, moving};
use crate::text::Text;

/// How long a figure rolls, ms.
pub const ROLL_MS: u64 = 180;
/// How long the ring glides, ms.
pub const GLIDE_MS: u64 = 220;

/// Where what moves stands at one moment: what [`crate::screen::scene`]
/// draws in place of the screen at rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pose {
    /// The ring's moving end, degrees; `None` where it is at rest.
    pub(crate) ring: Option<i32>,
    /// A figure rolling in; `None` where it is at rest.
    pub(crate) roll: Option<RollPose>,
}

impl Pose {
    /// Everything at rest.
    pub const STILL: Pose = Pose { ring: None, roll: None };
}

/// A figure part of the way through rolling in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RollPose {
    pub from: Text,
    pub from_style: Style,
    /// The figure rolling in; the roll applies only while the screen's
    /// figure is this.
    pub to: Text,
    /// Rolling upwards: the new value is the larger.
    pub up: bool,
    /// Of [`DONE`].
    pub progress: u16,
}

/// The ring's end on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Glide {
    from: i32,
    to: i32,
    start_ms: u64,
}

/// A figure on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Roll {
    from: Text,
    from_style: Style,
    to: Text,
    up: bool,
    start_ms: u64,
}

/// What moves on the screen, and how far it has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Motion {
    /// What moves on the last view aimed at, at rest.
    target: Moving,
    glide: Option<Glide>,
    roll: Option<Roll>,
}

impl Default for Motion {
    fn default() -> Self {
        Self::new()
    }
}

impl Motion {
    /// Nothing on the screen, nothing moving.
    pub const fn new() -> Motion {
        Motion { target: Moving { figure: None, ring: None }, glide: None, roll: None }
    }

    /// The screen is to show `view` from `now_ms`: what changed within the
    /// same screen starts moving.
    pub fn aim(&mut self, view: &View, now_ms: u64) {
        let next = moving(view);
        if next == self.target {
            return;
        }
        let (Some(was), Some(is)) = (self.target.figure, next.figure) else {
            return self.jump(next);
        };
        if was.kind != is.kind {
            return self.jump(next);
        }
        if next.ring != self.target.ring {
            let from = self.ring_at(now_ms).or(self.target.ring);
            self.glide = match (from, next.ring) {
                (Some(from), Some(to)) => Some(Glide { from, to, start_ms: now_ms }),
                _ => None,
            };
        }
        if was.text != is.text {
            let up = is.order > was.order;
            self.roll = Some(Roll { from: was.text, from_style: was.style, to: is.text, up, start_ms: now_ms });
        }
        self.target = next;
    }

    /// A new screen: it shows at once.
    const fn jump(&mut self, next: Moving) {
        *self = Motion { target: next, glide: None, roll: None };
    }

    /// Where what moves stands at `now_ms`.
    pub fn pose(&self, now_ms: u64) -> Pose {
        let roll = self.roll.and_then(|r| {
            let progress = eased(now_ms, r.start_ms, ROLL_MS);
            (progress < DONE).then_some(RollPose {
                from: r.from,
                from_style: r.from_style,
                to: r.to,
                up: r.up,
                progress,
            })
        });
        Pose { ring: self.ring_at(now_ms), roll }
    }

    /// Whether anything still moves at `now_ms`: draw another frame.
    pub fn busy(&self, now_ms: u64) -> bool {
        let running = |start_ms: u64, length_ms: u64| now_ms < start_ms + length_ms;
        self.glide.is_some_and(|g| running(g.start_ms, GLIDE_MS))
            || self.roll.is_some_and(|r| running(r.start_ms, ROLL_MS))
    }

    /// The gliding ring's end at `now_ms`; `None` without a glide.
    fn ring_at(&self, now_ms: u64) -> Option<i32> {
        self.glide.map(|g| {
            let p = i32::from(eased(now_ms, g.start_ms, GLIDE_MS));
            g.from + (g.to - g.from) * p / i32::from(DONE)
        })
    }
}

/// How far a motion that started at `start_ms` and lasts `length_ms` has
/// got at `now_ms`, of [`DONE`], easing out (a cubic).
pub(crate) fn eased(now_ms: u64, start_ms: u64, length_ms: u64) -> u16 {
    let done = u64::from(DONE);
    let t = (now_ms.saturating_sub(start_ms) * done / length_ms).min(done);
    let left = done - t;
    #[expect(clippy::cast_possible_truncation, reason = "at most DONE")]
    let eased = (done - left * left * left / (done * done)) as u16;
    eased
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Frame, Rows};
    use crate::scene::Scene;
    use crate::screen::{End, scene};
    use heatbus_control::plan::LevelSet;
    use heatbus_control::setpoint::Limit;
    use heatbus_node::room_unit::Appearance;
    use heatbus_node::room_unit::Persistent;
    use heatbus_node::room_unit::ends::Span;
    use heatbus_node::room_unit::interaction::{HoldButton, Page, Pages, Screen};
    use heatbus_protocol::units::{CentiCelsius, DeciCelsius};
    use heatbus_registers::enums::Language;

    fn view(screen: Screen) -> View {
        View {
            screen,
            temp_air: Some(CentiCelsius(2_140)),
            setpoint: DeciCelsius(210),
            baseline: DeciCelsius(210),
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

    fn adjusting(tenths: i16) -> View {
        view(Screen::Adjust { candidate: DeciCelsius(tenths), limit: None })
    }

    #[test]
    fn easing_starts_fast_and_settles() {
        assert_eq!(eased(100, 100, 200), 0);
        assert_eq!(eased(300, 100, 200), DONE);
        assert_eq!(eased(900, 100, 200), DONE, "and stays done");
        let half = eased(200, 100, 200);
        assert!(half > 800, "most of the way at half time: {half}");
        let mut last = 0;
        for t in 100..=300 {
            let e = eased(t, 100, 200);
            assert!(e >= last);
            last = e;
        }
    }

    #[test]
    fn a_turn_rolls_the_figure_and_glides_the_ring() {
        let mut m = Motion::new();
        m.aim(&adjusting(210), 0);
        assert!(!m.busy(0), "a new screen shows at once");
        m.aim(&adjusting(215), 1_000);
        assert!(m.busy(1_000));
        let pose = m.pose(1_000);
        let roll = pose.roll.unwrap();
        assert_eq!((roll.from.as_str(), roll.to.as_str(), roll.up, roll.progress), ("21,0°", "21,5°", true, 0));
        let start = moving(&adjusting(210)).ring.unwrap();
        assert_eq!(pose.ring, Some(start), "the ring starts where it was");
        let end = moving(&adjusting(215)).ring.unwrap();
        assert!(end > start);
        assert_eq!(m.pose(1_000 + GLIDE_MS), Pose { ring: Some(end), roll: None }, "and settles");
        assert!(!m.busy(1_000 + GLIDE_MS));
    }

    #[test]
    fn a_fall_rolls_down() {
        let mut m = Motion::new();
        m.aim(&adjusting(210), 0);
        m.aim(&adjusting(205), 10);
        assert!(!m.pose(10).roll.unwrap().up);
    }

    #[test]
    fn a_new_turn_carries_the_glide_on_from_where_it_is() {
        let mut m = Motion::new();
        m.aim(&adjusting(200), 0);
        m.aim(&adjusting(210), 100);
        let midway = m.pose(150).ring.unwrap();
        m.aim(&adjusting(220), 150);
        assert_eq!(m.pose(150).ring, Some(midway), "no jump");
        assert_eq!(m.pose(150).roll.unwrap().from.as_str(), "21,0°", "rolls on from the value it was bringing in");
    }

    #[test]
    fn a_new_screen_does_not_move() {
        let mut m = Motion::new();
        m.aim(&view(Screen::Display { page: Page::Home }), 0);
        m.aim(&adjusting(215), 10);
        assert!(!m.busy(10));
        assert_eq!(m.pose(10), Pose::STILL);
        m.aim(&view(Screen::Display { page: Page::Co2 }), 20);
        m.aim(&view(Screen::Display { page: Page::Pressure }), 30);
        assert!(!m.busy(30), "nor a new page");
    }

    #[test]
    fn a_reading_that_changes_rolls_on_its_page() {
        let mut m = Motion::new();
        let mut v = view(Screen::Display { page: Page::Co2 });
        m.aim(&v, 0);
        v.co2 = Some(812);
        m.aim(&v, 5);
        assert!(m.busy(5));
        assert_eq!(m.pose(5).roll.unwrap().to.as_str(), "812");
    }

    /// A detent that changes only the last digit redraws that digit's
    /// column and a sliver of the ring, each frame of the way.
    #[test]
    fn a_detent_redraws_little() {
        // Off the baseline, where the hold button would turn amber too, and
        // off the setpoint, whose line under the figure stays.
        let adjusting = |tenths| View { baseline: DeciCelsius(200), setpoint: DeciCelsius(200), ..adjusting(tenths) };
        let mut m = Motion::new();
        m.aim(&adjusting(210), 0);
        m.aim(&adjusting(215), 1_000);
        let mut shown = scene(&adjusting(210), &Pose::STILL);
        for t in (1_000..1_000 + GLIDE_MS + 16).step_by(16) {
            let next = scene(&adjusting(215), &m.pose(t));
            for r in next.changes(&shown).rects() {
                assert!(r.width <= 100 && r.height <= 140, "{t} ms: {r:?}");
            }
            shown = next;
        }
    }

    #[test]
    fn a_line_that_comes_or_goes_redraws_little() {
        // The line and dot of the setpoint in effect come with the second
        // detent, and go as the candidate turns back to it; the ring's fill
        // glides meanwhile, and is redrawn only where it moves.
        let adjusting = |tenths| View { baseline: DeciCelsius(210), setpoint: DeciCelsius(210), ..adjusting(tenths) };
        for (from, to) in [(210, 215), (215, 210)] {
            let mut m = Motion::new();
            m.aim(&adjusting(from), 0);
            m.aim(&adjusting(to), 1_000);
            let mut shown = scene(&adjusting(from), &Pose::STILL);
            for t in (1_000..1_000 + GLIDE_MS + 16).step_by(16) {
                let next = scene(&adjusting(to), &m.pose(t));
                let area: u32 = next.changes(&shown).rects().map(|r| u32::from(r.width) * u32::from(r.height)).sum();
                assert!(area < 40_000, "{from} to {to}, {t} ms: {area} px");
                shown = next;
            }
        }
    }

    /// Drawing each frame over the last, only where they differ, gives the
    /// picture drawing it whole would: the redraw regions are exact. The
    /// views change every 100 ms, so most come while something still moves.
    #[test]
    fn partial_redraws_match_whole_ones() {
        let home =
            |room: i16| View { temp_air: Some(CentiCelsius(room)), ..view(Screen::Display { page: Page::Home }) };
        // Ends on the day itself, at an hour, and one three weeks on.
        let at = |days: u32, hour: u32| Some(End::At((9_840 + days) * 1_440 + hour * 60));
        let duration = |span, ends| View {
            ends,
            then: ends.and(Some(DeciCelsius(210))),
            ..view(Screen::Duration { value: DeciCelsius(180), span: Some(span) })
        };
        // During a hold of 23.0 until 00:37, back to 21.0 then.
        let in_hold = |screen| View {
            setpoint: DeciCelsius(230),
            held: true,
            ends: at(1, 1),
            then: Some(DeciCelsius(210)),
            ..view(screen)
        };
        let mut co2 = view(Screen::Display { page: Page::Co2 });
        let views = [
            home(2_140),
            home(2_151),
            home(1_996),
            adjusting(210),
            adjusting(215),
            adjusting(220),
            adjusting(225),
            adjusting(95),
            view(Screen::Adjust { candidate: DeciCelsius(300), limit: Some(Limit::Max) }),
            duration(Span::Until(0), at(0, 23)),
            duration(Span::Until(0), at(1, 6)),
            duration(Span::Until(0), at(3, 16)),
            duration(Span::Until(0), at(24, 0)),
            duration(Span::Always, None),
            in_hold(Screen::Adjust { candidate: DeciCelsius(230), limit: None }),
            in_hold(Screen::Adjust { candidate: DeciCelsius(220), limit: None }),
            in_hold(Screen::Adjust { candidate: DeciCelsius(210), limit: None }),
            in_hold(Screen::Duration { value: DeciCelsius(210), span: None }),
            in_hold(Screen::Duration { value: DeciCelsius(210), span: Some(Span::Until(0)) }),
            co2,
            {
                co2.co2 = Some(1_012);
                co2
            },
            {
                co2.co2 = None;
                co2
            },
            View { link_lost: true, ..home(1_996) },
            View { link_lost: true, clock_min: None, ..home(1_996) },
            home(1_996),
            View { appearance: Appearance { language: Language::English, ..home(1_996).appearance }, ..home(1_996) },
            // The condensation guard's floor: below it, above it, and gone.
            View { floor: Some(DeciCelsius(225)), ..home(1_996) },
            View { floor: Some(DeciCelsius(225)), ..adjusting(220) },
            View { floor: Some(DeciCelsius(225)), ..adjusting(230) },
            View { floor: Some(DeciCelsius(225)), ..adjusting(220) },
            adjusting(220),
            view(Screen::Off),
        ];
        let mut frame = Frame::new();
        // The same, drawn by two cores: the even rows into `shared`, the odd
        // into `scratch`, which holds an older picture, and copied.
        let (mut shared, mut scratch) = (Frame::new(), Frame::new());
        let mut shown = Scene::new();
        let mut m = Motion::new();
        for (i, v) in views.iter().enumerate() {
            let start = 100 * i as u64;
            m.aim(v, start);
            for t in (start..start + 100).step_by(16) {
                let next = scene(v, &m.pose(t));
                next.redraw(&mut frame, &shown);
                let regions = next.regions(&shown);
                next.draw_within(&mut shared, &regions, Rows::Even);
                next.draw_within(&mut scratch, &regions, Rows::Odd);
                for r in regions.rects() {
                    shared.copy_rect(&scratch, r, Rows::Odd);
                }
                shown = next;
                let mut whole = Frame::new();
                next.render(&mut whole);
                assert!(frame.same_pixels(&whole), "view {i} at {t} ms");
                assert!(shared.same_pixels(&whole), "view {i} at {t} ms, drawn by two cores");
            }
        }
        assert!(frame.same_pixels(&Frame::new()), "dark again");
    }
}
