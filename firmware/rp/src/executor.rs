//! The executors that every heatbus firmware runs its tasks on, so that
//! a core sleeps whenever its tasks all wait: core 0's, and core 1's where
//! a firmware runs tasks there too.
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
//! A waker may run on either core: a task on core 1 signalling one on
//! core 0, or an interrupt taken on core 0 waking a task of core 1's.
//! embassy's pender pends the executor's interrupt in the NVIC of the core
//! it runs on, and each core has its own NVIC. So each core's executor has
//! an interrupt of its own (`SWI_IRQ_4` core 0's, `SWI_IRQ_3` core 1's),
//! enabled on both cores, and a handler that marks its executor woken where
//! it runs on that executor's core, and otherwise rings the other core's
//! SIO doorbell, whose handler marks it there. Either way the woken core's
//! `wfi` ends.
//!
//! **What must not wait behind core 0's other tasks** runs on a third
//! executor, polled from `SWI_IRQ_1` above thread mode ([`start_urgent`]):
//! the senders of RS-485 frames, whose direction pin falls when the last bit
//! is out. A plain `InterruptExecutor` would not do beside a second core
//! with tasks: embassy-rp's timer queue wakes whatever is due on the core
//! that sets the next alarm, and pended in core 1's NVIC the executor would
//! never be polled, a line's driver left on. So here too core 1 rings core
//! 0's doorbell.
//!
//! Contract: [`run`] is called once, from `main` on core 0, before anything
//! else; [`run_core1`], where a firmware uses the second core for tasks,
//! once, as the entry of `embassy_rp::multicore::spawn_core1`;
//! [`start_urgent`] at most once, on core 0. Nothing else uses `SWI_IRQ_1`,
//! `SWI_IRQ_3`, `SWI_IRQ_4` or `SIO_IRQ_BELL`.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m::interrupt::InterruptNumber;
use embassy_executor::{InterruptExecutor, SendSpawner, Spawner, raw};
use embassy_rp::interrupt;
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_rp::multicore::{CoreId, current_core};
use embassy_rp::pac;
use static_cell::StaticCell;

/// Core 0's executor, polled from thread mode.
static EXECUTOR_0: StaticCell<raw::Executor> = StaticCell::new();

/// Core 1's.
static EXECUTOR_1: StaticCell<raw::Executor> = StaticCell::new();

/// Core 0's for what must not wait behind its other tasks, polled from
/// `SWI_IRQ_1`.
static URGENT: InterruptExecutor = InterruptExecutor::new();

/// The doorbell that wakes the executor a core runs in thread mode.
const BELL_THREAD: u8 = 1 << 0;
/// The doorbell that wakes [`URGENT`], on core 0.
const BELL_URGENT: u8 = 1 << 1;

/// Set when a task of core 0's (index 0) or core 1's is woken; cleared
/// before each poll.
static WOKEN: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

/// How many times core 0 has slept and woken.
static WAKES: AtomicU32 = AtomicU32::new(0);

/// The core's index in [`WOKEN`].
const fn index(core: CoreId) -> usize {
    match core {
        CoreId::Core0 => 0,
        CoreId::Core1 => 1,
    }
}

/// Marks `core`'s executor woken: here, or by ringing its doorbell.
fn wake(core: CoreId) {
    if current_core() == core {
        WOKEN[index(core)].store(true, Ordering::SeqCst);
    } else {
        ring(BELL_THREAD);
    }
}

/// Rings the other core's `bell`.
fn ring(bell: u8) {
    pac::SIO.doorbell_out_set().write_value(pac::sio::regs::DoorbellOutSet(bell.into()));
}

#[interrupt]
fn SWI_IRQ_4() {
    wake(CoreId::Core0);
}

#[interrupt]
fn SWI_IRQ_3() {
    wake(CoreId::Core1);
}

#[interrupt]
fn SWI_IRQ_1() {
    if current_core() == CoreId::Core0 {
        // SAFETY: this is SWI_IRQ_1's handler, the only caller of
        // `on_interrupt`. On core 0 the interrupt is enabled only by
        // `URGENT.start`, and core 1 never gets here.
        #[expect(unsafe_code, reason = "an interrupt executor is polled from its interrupt's handler")]
        unsafe {
            URGENT.on_interrupt();
        }
    } else {
        ring(BELL_URGENT);
    }
}

#[interrupt]
fn SIO_IRQ_BELL() {
    let rung = pac::SIO.doorbell_in_clr().read().0;
    pac::SIO.doorbell_in_clr().write_value(pac::sio::regs::DoorbellInClr(rung));
    if rung & u32::from(BELL_THREAD) != 0 {
        WOKEN[index(current_core())].store(true, Ordering::SeqCst);
    }
    if rung & u32::from(BELL_URGENT) != 0 {
        interrupt::SWI_IRQ_1.pend();
    }
}

/// Enables this core's view of the executors' interrupts.
fn enable_interrupts() {
    // SAFETY: the handlers only set a flag or ring a doorbell, so they
    // break no critical section.
    #[expect(unsafe_code, reason = "unmasking interrupts")]
    unsafe {
        interrupt::SWI_IRQ_4.enable();
        interrupt::SWI_IRQ_3.enable();
        interrupt::SIO_IRQ_BELL.enable();
    }
}

/// Hands core 0's spawner to `start`, which spawns the firmware's first
/// tasks, then polls the tasks whenever one is woken and sleeps in between.
pub fn run(start: impl FnOnce(Spawner)) -> ! {
    enable_interrupts();
    serve(&EXECUTOR_0, CoreId::Core0, interrupt::SWI_IRQ_4.number(), start)
}

/// The same on core 1: its entry, from `spawn_core1`. Its tasks sleep
/// and wake as core 0's do; a waker may run on either core.
pub fn run_core1(start: impl FnOnce(Spawner)) -> ! {
    enable_interrupts();
    // SAFETY: on this core the handler only rings a doorbell.
    #[expect(unsafe_code, reason = "unmasking an interrupt")]
    unsafe {
        interrupt::SWI_IRQ_1.enable();
    }
    serve(&EXECUTOR_1, CoreId::Core1, interrupt::SWI_IRQ_3.number(), start)
}

/// Starts core 0's executor for what must not wait behind its other tasks,
/// above thread mode but below the drivers' interrupts (priority 0), and
/// gives its spawner. A task on it holds up every other task of core 0's
/// while it runs, so it only waits and does little in between.
pub fn start_urgent() -> SendSpawner {
    interrupt::SWI_IRQ_1.set_priority(Priority::P2);
    URGENT.start(interrupt::SWI_IRQ_1)
}

/// Polls `cell`'s executor on `core`, its pender pending `irq`.
fn serve(cell: &'static StaticCell<raw::Executor>, core: CoreId, irq: u16, start: impl FnOnce(Spawner)) -> ! {
    let executor = cell.init(raw::Executor::new(core::ptr::without_provenance_mut(usize::from(irq))));
    let woken = &WOKEN[index(core)];
    start(executor.spawner());
    loop {
        woken.store(false, Ordering::SeqCst);
        // SAFETY: only this loop polls the executor, and never from within
        // a poll: the pender only pends an interrupt.
        #[expect(unsafe_code, reason = "a raw executor is polled by its owner")]
        unsafe {
            executor.poll();
        }
        cortex_m::interrupt::free(|_| {
            if !woken.load(Ordering::SeqCst) {
                cortex_m::asm::wfi();
                if core == CoreId::Core0 {
                    // Only this loop writes it, so a load and a store suffice.
                    WAKES.store(WAKES.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed);
                }
            }
        });
    }
}

/// How many times core 0 has slept and woken since start, wrapping.
pub fn wakes() -> u32 {
    WAKES.load(Ordering::Relaxed)
}
