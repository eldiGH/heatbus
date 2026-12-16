//! A lock for state that tasks on both cores share, which flash writes
//! can be made under.
//!
//! embassy-sync's `CriticalSectionRawMutex` would do between the cores,
//! but its critical section masks interrupts while it waits. A flash write
//! on core 0 first pauses core 1 (embassy-rp's flash driver, and the boot
//! ROM's buy in [`crate::update`]), through an interrupt on core 1. If
//! core 0 writes while it holds the lock, and core 1 waits for the lock
//! with its interrupts masked, core 1 never takes the pause and both
//! cores wait for good. The coordinator hung so on the bench (16.12.2026).
//!
//! This lock waits with interrupts on. Contract: no interrupt handler takes
//! it, and a task never takes it again while it holds it (tasks on one
//! core never preempt each other, so a holder is only ever waited for by
//! the other core). It is held only for a synchronous step.

use core::sync::atomic::{AtomicBool, Ordering};

use embassy_sync::blocking_mutex::raw::RawMutex;

/// A spin lock between the cores, waited for with interrupts on.
pub struct CoreMutex {
    /// Whether a core holds it.
    held: AtomicBool,
}

// SAFETY: `lock` gives one caller at a time the inside, across both cores:
// the swap is an exclusive access, which the RP2350's global monitor orders
// between the cores; Acquire and Release order what the holder did.
#[expect(unsafe_code, reason = "a RawMutex is an unsafe trait")]
unsafe impl RawMutex for CoreMutex {
    const INIT: Self = CoreMutex { held: AtomicBool::new(false) };

    fn lock<R>(&self, f: impl FnOnce() -> R) -> R {
        while self.held.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        let result = f();
        self.held.store(false, Ordering::Release);
        result
    }
}
