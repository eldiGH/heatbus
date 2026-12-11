//! The second core, drawing half of every picture: the odd rows of each
//! rectangle that changed, while the first core draws the even rows
//! (`heatbus_display::scene::Scene::draw_within`). Neighbouring rows hold
//! nearly the same ink, so the two take about as long on any screen, and
//! each row's work is done once.
//!
//! Core 1 draws into a frame of its own, and core 0 copies those rows into
//! its own frame when both are done (0.5 ms for the whole panel). The frame
//! passes between the cores through two channels, so at any moment exactly
//! one core holds it, and no `unsafe` is needed.
//!
//! On the bench (2026-12-11), a whole screen took 8.6–10.9 ms instead of
//! 13.3–17.1 ms on one core. Both cores draw the same shapes on
//! neighbouring rows at once, so they wait on each other's memory and
//! instruction fetches: each took 11 % longer for its rows than alone.
//!
//! Each core waits for the other in a loop that tries its channel and
//! sleeps (`wfe`) until the other sends an event (`sev`) after posting.
//! Core 1 runs no executor: an embassy executor would never sleep there,
//! as each pass of its loop sets the core's own event
//! (`heatbus_rp::executor`). On the bench a loop with an atomic per pass
//! woke 15 million times a second, and the spinning core slowed the
//! other's drawing by 8 %; with plain loads and stores it woke only on the
//! other core's events. The channels' critical section takes the SIO
//! spinlock with plain loads and stores, so it does not wake the loop.
//! Core 0 waits for core 1's rows in such a loop too, inside the drawing
//! task, rather than awaiting them: a waker called on core 1 would not
//! reach core 0's executor (`heatbus_rp::executor`). The wait is short, as
//! both halves take about as long, and the task was busy drawing anyway.
//!
//! Contract: [`start`] once. [`Painter::draw`] returns once both cores'
//! rows are in the frame it was given.

use embassy_rp::Peri;
use embassy_rp::multicore::{Stack, spawn_core1};
use embassy_rp::peripherals::CORE1;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::{Channel, TrySendError};
use static_cell::ConstStaticCell;

use heatbus_display::frame::{Frame, Rows};
use heatbus_display::scene::{Changes, Scene};

/// Core 1's stack. Drawing goes a few calls deep, and a job (its scene is
/// about 2 KiB) is moved through it.
static STACK: ConstStaticCell<Stack<16_384>> = ConstStaticCell::new(Stack::new());
/// The frame core 1 draws into (106 KiB), kept off the stack.
static FRAME: ConstStaticCell<Frame> = ConstStaticCell::new(Frame::new());

/// Core 1's part of a picture, and the frame to draw it in.
struct Job {
    scene: Scene,
    regions: Changes,
    frame: &'static mut Frame,
}

/// To core 1: one job at a time.
static JOBS: Channel<CriticalSectionRawMutex, Job, 1> = Channel::new();
/// Back from core 1: its frame, with the job drawn.
static DONE: Channel<CriticalSectionRawMutex, &'static mut Frame, 1> = Channel::new();

/// Core 0's side of the drawing.
pub struct Painter {
    /// Core 1's frame, between draws.
    frame: Option<&'static mut Frame>,
}

/// Starts core 1.
pub fn start(core1: Peri<'static, CORE1>) -> Painter {
    spawn_core1(core1, STACK.take(), paint);
    Painter { frame: Some(FRAME.take()) }
}

impl Painter {
    /// Draws `scene` into `frame` within `regions` ([`Scene::regions`], or
    /// [`Changes::whole`] for a new picture): the even rows here, the odd
    /// rows on core 1 at the same time, then copied across.
    pub fn draw(&mut self, frame: &mut Frame, scene: &Scene, regions: &Changes) {
        let theirs = self.frame.take().expect("core 1's frame is back after every draw");
        if let Err(TrySendError::Full(job)) = JOBS.try_send(Job { scene: *scene, regions: *regions, frame: theirs }) {
            // Not while core 1 takes each job before the next is sent; if
            // it ever were, this core draws it all.
            self.frame = Some(job.frame);
            scene.draw_within(frame, regions, Rows::All);
            return;
        }
        // Wakes core 1 (`paint`).
        cortex_m::asm::sev();
        scene.draw_within(frame, regions, Rows::Even);
        let theirs = loop {
            if let Ok(theirs) = DONE.try_receive() {
                break theirs;
            }
            // Core 1 sends an event once its frame is back.
            cortex_m::asm::wfe();
        };
        for r in regions.rects() {
            frame.copy_rect(theirs, r, Rows::Odd);
        }
        self.frame = Some(theirs);
    }
}

/// Core 1: draws each job's odd rows and sends its frame back, with an
/// event for core 0; between jobs, asleep.
fn paint() -> ! {
    loop {
        let Job { scene, regions, mut frame } = loop {
            if let Ok(job) = JOBS.try_receive() {
                break job;
            }
            // An event sent since the channel was tried ends this at once.
            cortex_m::asm::wfe();
        };
        scene.draw_within(frame, &regions, Rows::Odd);
        // Never full: core 0 takes each frame back before the next job.
        while let Err(TrySendError::Full(back)) = DONE.try_send(frame) {
            frame = back;
            cortex_m::asm::wfe();
        }
        // Wakes core 0 (`Painter::draw`).
        cortex_m::asm::sev();
    }
}
