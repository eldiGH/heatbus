//! Panics, for a board whose log leaves over USB: a panic stops the USB task,
//! so the handler logs the panic, saves the log the host has not read yet in
//! RAM that start-up does not clear, and reboots. The next start puts the
//! saved log back in front of its own, and the host reads both.
//!
//! Contract: [`restore`] runs first thing in `main`, before anything logs.
//! The saved bytes are defmt frames of this same image, so the host decodes
//! them with the same ELF.

use core::mem::MaybeUninit;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::log;

/// Marks a saved log; a cold start leaves arbitrary bits in this RAM.
const MAGIC: u32 = 0x6865_6174;

/// Flags of the boot ROM's `reboot` function (RP2350 datasheet, boot ROM
/// API).
const REBOOT_TYPE_NORMAL: u32 = 0x0000;
const NO_RETURN_ON_SUCCESS: u32 = 0x0100;

/// The log of a run that panicked. Every bit pattern is a valid value, so
/// reading it after a cold start is sound; the magic and its check tell
/// whether it holds a log.
#[repr(C)]
struct Saved {
    magic: u32,
    /// `!MAGIC ^ len`.
    check: u32,
    len: u32,
    bytes: [u8; log::CAPACITY],
}

#[allow(unsafe_code, reason = "the saved log lives in a link section that start-up leaves alone")]
// SAFETY: `.uninit` is neither zeroed nor initialised by cortex-m-rt, so the
// contents survive a reboot. Only `panic` and `restore` touch it: `panic`
// with interrupts disabled, `restore` before anything else runs.
#[unsafe(link_section = ".uninit.heatbus_panic")]
static mut SAVED: MaybeUninit<Saved> = MaybeUninit::uninit();

/// Set by the first panic, so a panic inside the handler reboots at once.
static PANICKING: AtomicBool = AtomicBool::new(false);

/// Puts a log saved by [`panic`] back into the log pipe. Returns whether
/// there was one.
#[allow(unsafe_code, reason = "reads the saved log")]
pub fn restore() -> bool {
    // SAFETY: nothing else runs yet (see the contract above), and every bit
    // pattern is a valid `Saved`.
    let saved = unsafe { &mut *(&raw mut SAVED).cast::<Saved>() };
    let len = saved.len as usize;
    let valid = saved.magic == MAGIC && saved.check == !MAGIC ^ saved.len && len <= log::CAPACITY;
    saved.magic = 0;
    if valid {
        let mut rest = &saved.bytes[..len];
        while !rest.is_empty() {
            match log::PIPE.try_write(rest) {
                Ok(n) => rest = &rest[n..],
                Err(_) => break,
            }
        }
    }
    valid
}

#[allow(unsafe_code, reason = "writes the saved log")]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    cortex_m::interrupt::disable();
    if !PANICKING.swap(true, Ordering::Relaxed) && !log::busy() {
        defmt::error!("{}", defmt::Display2Format(info));
    }
    // SAFETY: interrupts are off, so nothing else runs, and every bit
    // pattern is a valid `Saved`.
    let saved = unsafe { &mut *(&raw mut SAVED).cast::<Saved>() };
    let mut len = 0;
    while let Some(free) = saved.bytes.get_mut(len..).filter(|free| !free.is_empty()) {
        match log::PIPE.try_read(free) {
            Ok(n) => len += n,
            Err(_) => break,
        }
    }
    saved.len = len as u32;
    saved.check = !MAGIC ^ saved.len;
    saved.magic = MAGIC;
    embassy_rp::rom_data::reboot(REBOOT_TYPE_NORMAL | NO_RETURN_ON_SUCCESS, 1, 0, 0);
    cortex_m::peripheral::SCB::sys_reset()
}

/// defmt's `panic!` and `unwrap!`, used inside embassy, end here.
#[defmt::panic_handler]
fn defmt_panic() -> ! {
    core::panic!("defmt panic")
}
