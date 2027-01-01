//! What the panel shows, and how it gets there: the screens of
//! `heatbus_display` drawn into 4-bit frames and sent in their palette's
//! colours.
//!
//! A change is drawn only where the new scene differs from the one on the
//! panel, by both cores (`crate::painter`), and only those rectangles are
//! sent. Within a screen, a changed figure rolls and the ring glides
//! (`heatbus_display::motion`). A new screen is drawn whole, by both cores
//! too, into the second frame, and frames composed of the old and the new
//! are sent while pages slide and other screens fade
//! (`heatbus_display::transition`). The panel fades in as the screen wakes
//! and out before it goes dark (`heatbus_display::fade`). The log sums up
//! each run of frames.
//!
//! Contract: call [`Display::show`] with the current view whenever anything
//! may have changed, and again by [`Display::due`] while something moves.

use defmt::{info, warn};
use embassy_rp::peripherals::PIO2;
use embassy_time::{Duration, Instant};

use heatbus_amoled_board::co5300::{Area, Co5300};
use heatbus_display::fade::{Aim, Fade};
use heatbus_display::frame::{Frame, Rect};
use heatbus_display::motion::Motion;
use heatbus_display::palette::Palette;
use heatbus_display::scene::{Changes, Scene};
use heatbus_display::screen::{self, View};
use heatbus_display::transition::{Kind, Transition};
use heatbus_node::room_unit::interaction::Screen;

use crate::painter::Painter;

/// Brightness at full light, out of 255 (Waveshare's default).
const BRIGHTNESS: u8 = 0xa0;
/// The shortest time between two frames while something moves: about the
/// panel's 60 Hz.
const FRAME: Duration = Duration::from_millis(16);

/// The panel, and what is on it.
pub struct Display {
    panel: Co5300<'static, PIO2, 0>,
    /// Draws with the second core.
    painter: Painter,
    /// The picture on the panel, or the one a transition is heading to.
    front: &'static mut Frame,
    /// The picture a transition leaves.
    back: &'static mut Frame,
    /// The colours of `front` and of `back`, swapped with them.
    palette: Palette,
    back_palette: Palette,
    /// The view last drawn.
    shown: View,
    /// What `front` holds.
    on_panel: Scene,
    motion: Motion,
    /// A transition under way.
    changing: Option<Changing>,
    fade: Fade,
    /// When the last frame began.
    last_frame: Instant,
    frames: Frames,
}

/// A transition under way, and the panel's area its frames cover.
#[derive(Clone, Copy)]
struct Changing {
    transition: Transition,
    area: Rect,
}

impl Display {
    /// The display on `panel`, dark and black, drawing into `frames` with
    /// `painter`; the first [`Display::show`] draws `view` and fades it in.
    pub fn new(
        panel: Co5300<'static, PIO2, 0>,
        frames: &'static mut [Frame; 2],
        painter: Painter,
        view: &View,
    ) -> Display {
        let [front, back] = frames.each_mut();
        let palette = Palette::new(screen::tint(view));
        Display {
            panel,
            painter,
            front,
            back,
            back_palette: palette.clone(),
            palette,
            shown: *view,
            // The panel is black: the first `show` draws the screen.
            on_panel: Scene::new(),
            motion: Motion::new(),
            changing: None,
            fade: Fade::new(BRIGHTNESS),
            last_frame: Instant::now(),
            frames: Frames::default(),
        }
    }

    /// When the next frame is due, while something moves or fades.
    pub fn due(&self) -> Option<Instant> {
        let moving = self.motion.busy(Instant::now().as_millis()) || self.changing.is_some();
        [moving.then_some(self.last_frame + FRAME), self.fade.next_ms().map(Instant::from_millis)]
            .into_iter()
            .flatten()
            .min()
    }

    /// Whether the panel is dark, a fade out over.
    pub const fn is_dark(&self) -> bool {
        self.fade.is_dark()
    }

    /// Brings the panel a step closer to `view`. A waking screen is drawn
    /// first and then fades in; a screen going dark fades out first, and
    /// its last picture stays until it has.
    pub async fn show(&mut self, view: View) {
        let dark = view.screen == Screen::Off;
        if dark {
            self.fade.aim(Aim::Dark, Instant::now().as_millis());
        }
        if !dark || self.fade.is_dark() {
            self.draw(&view).await;
        }
        if let Some(changing) = self.changing {
            self.transition_frame(changing).await;
        }
        if self.changing.is_none() && !self.motion.busy(Instant::now().as_millis()) {
            self.frames.log();
        }
        if !dark {
            self.fade.aim(Aim::Lit, Instant::now().as_millis());
        }
        if let Some(level) = self.fade.step(Instant::now().as_millis()) {
            self.panel.set_brightness(level).await;
        }
    }

    /// Draws `view`: a transition's new picture, or what changed.
    async fn draw(&mut self, view: &View) {
        log_changes(&self.shown, view);
        let kind = Kind::between(&self.shown, view);
        if kind.is_some() {
            // The old picture stays behind for the transition to leave, in
            // its own colours.
            core::mem::swap(&mut self.front, &mut self.back);
            core::mem::swap(&mut self.palette, &mut self.back_palette);
        }
        // New colours for what is on the panel already (a new accent, a
        // reading crossing into far off): sent again whole, unless a
        // transition's frames send it anyway.
        let tint = screen::tint(view);
        let recolour = tint != self.palette.tint();
        if recolour {
            self.palette = Palette::new(tint);
        }
        self.shown = *view;
        let at = Instant::now();
        self.motion.aim(view, at.as_millis());
        let scene = screen::scene(view, &self.motion.pose(at.as_millis()));
        if let Some(kind) = kind {
            self.painter.draw(self.front, &scene, &Changes::whole());
            info!("transition {}: drawn in {=u64} us", kind, at.elapsed().as_micros());
            // Everything either picture lit, and what a transition still
            // running had on the panel.
            let area = [self.changing.map(|c| c.area), scene.bounds(), self.on_panel.bounds()]
                .into_iter()
                .flatten()
                .reduce(Rect::union)
                .map(Rect::to_even);
            // From now: drawing took a frame's time or two, and a clock
            // started before it would skip the transition's first steps.
            let start = Instant::now().as_millis();
            self.changing = area.map(|area| Changing { transition: Transition::new(kind, start), area });
            self.on_panel = scene;
        } else if scene != self.on_panel {
            self.last_frame = at;
            let drawn = scene.regions(&self.on_panel);
            self.painter.draw(self.front, &scene, &drawn);
            self.on_panel = scene;
            match &mut self.changing {
                // The transition's next frame sends it.
                Some(c) => c.area = drawn.rects().fold(c.area, Rect::union),
                None => self.send(drawn.rects(), at).await,
            }
        }
        if recolour
            && kind.is_none()
            && self.changing.is_none()
            && let Some(lit) = self.on_panel.bounds()
        {
            self.send(core::iter::once(lit.to_even()), at).await;
        }
    }

    /// One frame of the transition under way, composed of both pictures.
    async fn transition_frame(&mut self, changing: Changing) {
        let at = Instant::now();
        self.last_frame = at;
        let blend = changing.transition.blend(at.as_millis(), &self.back_palette, &self.palette);
        let a = changing.area;
        if let Some(area) = Area::new(a.x, a.y, a.width, a.height) {
            let (back, front) = (&*self.back, &*self.front);
            self.panel.draw(area, |y, row| blend.row(back, front, a.y + y, a.x, row)).await;
        }
        self.frames.record(0, at.elapsed().as_micros(), u32::from(a.width) * u32::from(a.height));
        if changing.transition.done(at.as_millis()) {
            self.changing = None;
        }
    }

    /// Sends `rects` of the front picture, drawn from `start` on, to the
    /// panel in its colours.
    async fn send(&mut self, rects: impl Iterator<Item = Rect>, start: Instant) {
        let drawn_us = start.elapsed().as_micros();
        let mut pixels = 0;
        let (front, palette) = (&*self.front, &self.palette);
        for r in rects {
            let Some(area) = Area::new(r.x, r.y, r.width, r.height) else {
                warn!("rectangle {} is not a panel area", r);
                continue;
            };
            self.panel.draw(area, |y, row| front.row_rgb565(palette, r.y + y, r.x, row)).await;
            pixels += u32::from(r.width) * u32::from(r.height);
        }
        self.frames.record(drawn_us, start.elapsed().as_micros(), pixels);
    }
}

/// Logs what `view` changed since `shown` that the screen tells the user.
fn log_changes(shown: &View, view: &View) {
    if view.screen != shown.screen {
        info!("screen {}", view.screen);
    }
    let home = matches!(view.screen, Screen::Display { .. });
    if view.setpoint != shown.setpoint || home && view.ends != shown.ends {
        info!("setpoint {} (0.1 °C), a hold ends {}", view.setpoint.0, view.ends);
    }
    if view.link_lost != shown.link_lost {
        info!("link to the coordinator {=str}", if view.link_lost { "lost" } else { "back" });
    }
}

/// A run of frames, summed up in one log line: a change, or a motion's
/// frames until it settles.
#[derive(Default)]
struct Frames {
    count: u32,
    /// Pixels sent, all frames together.
    pixels: u32,
    /// The longest drawing of one frame, and the longest frame with its
    /// sending, µs.
    drawn_us_max: u64,
    total_us_max: u64,
}

impl Frames {
    /// One frame: drawn in `drawn_us`, sent `total_us` after it began,
    /// `pixels` sent.
    fn record(&mut self, drawn_us: u64, total_us: u64, pixels: u32) {
        self.count += 1;
        self.pixels += pixels;
        self.drawn_us_max = self.drawn_us_max.max(drawn_us);
        self.total_us_max = self.total_us_max.max(total_us);
    }

    /// Logs the run, if any, and starts the next.
    fn log(&mut self) {
        if self.count > 0 {
            info!(
                "frames: {=u32}, {=u32} px sent, longest drawn in {=u64} us, with sending {=u64} us",
                self.count, self.pixels, self.drawn_us_max, self.total_us_max
            );
        }
        *self = Frames::default();
    }
}
