//! What crashed the device, kept for its next start
//! ([`heatbus_node::crash`], §13.7): the panic handler and the fault
//! handler write a record into the RAM a reset leaves alone
//! (`crate::kept`), which the next start reads and the device's `crash_`
//! registers show.
//!
//! A fault is a `HardFault`, whatever raised it: the handler here is every
//! firmware's. The panic handler is [`crate::panic_handler`]'s, for a board
//! whose log leaves over a probe: it keeps the record, logs the panic, and
//! has the watchdog reset the device at once, where it runs; without one
//! the core stops there, for the probe to read. A board with a panic
//! handler of its own calls [`panicked`] from it.
//!
//! Either handler may run on either core, with the other one still
//! running: the record's words are written by nothing else after start-up.

use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, AtomicU16, Ordering};

use embassy_time::Instant;
use heatbus_node::crash::Crash;

use crate::kept;

/// The running image's `fw_version`, as `crate::kept::start` was told;
/// 0 before it.
static FW_VERSION: AtomicU16 = AtomicU16::new(0);

/// The image's `fw_version`, for a record made from now on.
pub(crate) fn set_fw_version(fw_version: u16) {
    FW_VERSION.store(fw_version, Ordering::Relaxed);
}

/// Keep where the firmware panicked for the next start. Call it from the
/// panic handler, once.
pub fn panicked(info: &PanicInfo) {
    let (file, line) = info.location().map_or(("", 0), |place| (place.file(), place.line()));
    kept::CRASH.write(Crash::panic(FW_VERSION.load(Ordering::Relaxed), Instant::now().as_secs(), file, line).words());
}

/// Reset the device through its watchdog, at once, so that the reset counts
/// as a crash (`crate::kept`) and ends a trial; where no watchdog runs,
/// stop here.
pub fn reset() -> ! {
    let watchdog = embassy_rp::pac::WATCHDOG;
    loop {
        // Its timeout, from now: 1 ms. A write restarts the count, as a
        // feed does, so the next comes only after the timeout had its
        // time, several times over: it is there for the other core, which
        // may still feed the watchdog and put its own timeout back.
        if watchdog.ctrl().read().enable() {
            watchdog.load().write_value(embassy_rp::pac::watchdog::regs::Load(1_000));
        }
        cortex_m::asm::delay(WAIT_CYCLES);
    }
}

/// How long [`reset`] leaves the watchdog to run out before it sets it
/// again, in the core's cycles: 10 ms at 150 MHz, and longer on a slower
/// clock.
const WAIT_CYCLES: u32 = 1_500_000;

/// Every firmware's `HardFault` handler.
#[expect(unsafe_code, reason = "cortex-m-rt's HardFault handler is an unsafe fn")]
mod fault {
    use cortex_m_rt::ExceptionFrame;

    #[cortex_m_rt::exception]
    // SAFETY: it touches the kept RAM's crash record alone, which nothing
    // else writes after start-up, and never returns.
    unsafe fn HardFault(frame: &ExceptionFrame) -> ! {
        super::faulted(frame.pc());
        super::reset()
    }
}

/// Keep that the processor faulted at the instruction at `address`.
fn faulted(address: u32) {
    kept::CRASH.write(Crash::fault(FW_VERSION.load(Ordering::Relaxed), Instant::now().as_secs(), address).words());
}

/// The panic handler of a firmware whose log leaves over a probe, for its
/// `main.rs`: it keeps where the firmware panicked ([`panicked`]), logs the
/// panic, and resets the device ([`reset`]). A macro, as a program has one
/// panic handler and a board with its own links this crate too.
#[macro_export]
macro_rules! panic_handler {
    () => {
        #[panic_handler]
        fn panic(info: &core::panic::PanicInfo) -> ! {
            $crate::crash::panic(info)
        }
    };
}

/// What [`crate::panic_handler`]'s handler does.
pub fn panic(info: &PanicInfo) -> ! {
    /// Set by the first panic, so that one inside the handler resets at
    /// once.
    static PANICKING: AtomicBool = AtomicBool::new(false);
    cortex_m::interrupt::disable();
    if !PANICKING.swap(true, Ordering::Relaxed) {
        panicked(info);
        defmt::error!("{}", defmt::Display2Format(info));
    }
    reset()
}
