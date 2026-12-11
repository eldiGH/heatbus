//! The executor that every heatbus firmware runs its tasks on, so that
//! core 0 sleeps whenever they all wait.
//!
//! embassy's thread executor never sleeps on the RP2350. It polls its
//! tasks, then waits for an event (`wfe`), but each pass takes its run
//! queue with an atomic swap. embassy-rp routes exclusive accesses through
//! the global monitor (ACTLR.EXTEXCLALL, so that atomics work between the
//! cores), and there a store-exclusive sets the core's own event, so the
//! `wfe` returns at once. On the bench (2026-12-11) such a loop woke 15
//! million times a second: the core ran flat out, drawing power and
//! warming the board that the room unit's air sensor sits on.
//!
//! This one polls embassy's raw executor in thread mode, as the thread
//! executor does, but sleeps with `wfi`, which events do not end. A woken
//! task makes embassy's pender pend `SWI_IRQ_4` (the executor's context
//! is that interrupt's number), whose handler marks the executor woken.
//! The loop checks the mark with interrupts off and sleeps only if it is
//! unset; `wfi` still ends when an interrupt becomes pending, and the
//! interrupt is taken as soon as they are back on, so no wake falls
//! between the check and the sleep.
//!
//! Not `SWI_IRQ_5`: rp-pac numbers the spare interrupts 47 to 52, but the
//! RP2350 has 52 lines, 0 to 51, and line 52 does not exist. Its enable
//! bit reads back 0 and pending it does nothing (bench, 2026-12-11), so an
//! executor on it is never polled.
//!
//! The pending goes to the NVIC of the core that wakes the task, and each
//! core has its own. So a task must be woken only from core 0: a waker
//! called on core 1 would pend an interrupt that core 1 never takes, and
//! the task would wait for whatever wakes core 0 next. The interface
//! bench's second core therefore hands its work back through a channel
//! that core 0 tries, not one that it awaits.
//!
//! Contract: [`run`] is called once, from `main`, before anything else.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m::interrupt::InterruptNumber;
use embassy_executor::{Spawner, raw};
use embassy_rp::interrupt;
use embassy_rp::interrupt::InterruptExt;
use static_cell::StaticCell;

/// The executor, polled from thread mode.
static EXECUTOR: StaticCell<raw::Executor> = StaticCell::new();

/// Set when a task is woken; cleared before each poll.
static WOKEN: AtomicBool = AtomicBool::new(false);

/// How many times core 0 has slept and woken.
static WAKES: AtomicU32 = AtomicU32::new(0);

#[interrupt]
fn SWI_IRQ_4() {
    WOKEN.store(true, Ordering::SeqCst);
}

/// Hands the executor's spawner to `start`, which spawns the firmware's
/// first tasks, then polls the tasks whenever one is woken and sleeps in
/// between.
pub fn run(start: impl FnOnce(Spawner)) -> ! {
    let context = core::ptr::without_provenance_mut(usize::from(interrupt::SWI_IRQ_4.number()));
    let executor = EXECUTOR.init(raw::Executor::new(context));
    // SAFETY: the handler only sets a flag, so it breaks no critical
    // section.
    #[expect(unsafe_code, reason = "unmasking an interrupt")]
    unsafe {
        interrupt::SWI_IRQ_4.enable();
    }
    start(executor.spawner());
    loop {
        WOKEN.store(false, Ordering::SeqCst);
        // SAFETY: only this loop polls the executor, and never from within
        // a poll: the pender only pends an interrupt.
        #[expect(unsafe_code, reason = "a raw executor is polled by its owner")]
        unsafe {
            executor.poll();
        }
        cortex_m::interrupt::free(|_| {
            if !WOKEN.load(Ordering::SeqCst) {
                cortex_m::asm::wfi();
                // Only this loop writes it, so a load and a store suffice.
                WAKES.store(WAKES.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed);
            }
        });
    }
}

/// How many times core 0 has slept and woken since start, wrapping.
pub fn wakes() -> u32 {
    WAKES.load(Ordering::Relaxed)
}
