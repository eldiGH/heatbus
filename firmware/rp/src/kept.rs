//! RAM a reset leaves alone, at an address every release shares: what an
//! image leaves there, another image reads after the reset (a trial's
//! outcome, `crate::update`; the crashes counted, [`Crashes`]; what the last
//! one was, [`Crash`]).
//!
//! It is the last [`SIZE`] bytes of SRAM9, which each board's `memory.x`
//! keeps out of the linker's reach, so no build moves it and none puts
//! anything else there. Until 17.12.2026 the trial's record was a static
//! in `.uninit`, and an image with other statics before it looked for it in
//! another place.
//!
//! The layout is fixed for good, as the NVM area's is:
//!
//! | Offset | Words | What |
//! |--------|-------|------|
//! | 0x00   | 4     | the trial's record (`crate::update`) |
//! | 0x10   | 6     | the crashes ([`heatbus_node::safe_mode`]) |
//! | 0x28   | 5     | the last crash ([`heatbus_node::crash`]) |
//! | 0x3C   | 1     | that a room unit's glass was lit as it restarted ([`keep_lit`]) |
//!
//! After a loss of power it holds anything: each user checks its words.
//! Only core 0's main task touches it, but for the last crash, which the
//! panic and fault handlers write on either core (`crate::crash`).

use embassy_rp::watchdog::{ResetReason, Watchdog};
use embassy_time::Instant;
use heatbus_node::crash::{self, Crash};
use heatbus_node::led::Fault;
use heatbus_node::safe_mode::{self, Crashes};
use heatbus_registers::enums::UpdateState;

use crate::update::Boot;

/// Where it starts, in SRAM9: `memory.x` asserts that the linker's part ends
/// here.
const START: usize = 0x2008_1F00;
/// Its length, to SRAM9's end.
const SIZE: usize = 0x100;

/// `N` words of it, from `offset` bytes on.
pub(crate) struct Kept<const N: usize> {
    offset: usize,
}

/// The trial's record.
pub(crate) const TRIAL: Kept<4> = Kept::new(0x00);
/// The crashes counted.
const CRASHES: Kept<{ safe_mode::WORDS }> = Kept::new(0x10);
/// The last crash.
pub(crate) const CRASH: Kept<{ crash::WORDS }> = Kept::new(0x28);
/// [`LIT`] where the glass was lit.
const GLASS: Kept<1> = Kept::new(0x3C);
/// "LIT!": nothing a loss of power is likely to leave there.
const LIT: u32 = 0x4C49_5421;

impl<const N: usize> Kept<N> {
    const fn new(offset: usize) -> Self {
        assert!(offset.is_multiple_of(4) && offset + 4 * N <= SIZE, "whole words within the kept RAM");
        Kept { offset }
    }

    const fn word(&self, i: usize) -> *mut u32 {
        assert!(i < N, "a word of its own");
        core::ptr::with_exposed_provenance_mut(START + self.offset + 4 * i)
    }

    /// The words as they are.
    pub(crate) fn read(&self) -> [u32; N] {
        core::array::from_fn(|i| {
            // SAFETY: an aligned word of SRAM that the linker gives to
            // nothing else, touched by one task only; volatile, as another
            // run of the chip wrote it.
            #[expect(unsafe_code, reason = "RAM kept across a reset")]
            unsafe {
                core::ptr::read_volatile(self.word(i))
            }
        })
    }

    /// Keep `words`.
    pub(crate) fn write(&self, words: [u32; N]) {
        for (i, word) in words.into_iter().enumerate() {
            // SAFETY: as `read`; volatile, so that it is written before a
            // reset no code sees coming.
            #[expect(unsafe_code, reason = "RAM kept across a reset")]
            unsafe {
                core::ptr::write_volatile(self.word(i), word);
            }
        }
    }
}

/// Count this start, find whether the device is to run in safe mode
/// (`heatbus_node::safe_mode`), and what its last crash was
/// (`heatbus_node::crash`), for its model to show: first thing at start-up,
/// before `crate::update::report_last_trial`, with the image's `fw_version`
/// and how it was `boot`ed. Safe mode shows on the status LED. Then call
/// [`watch`] every second.
pub fn start(watchdog: &Watchdog, boot: &Boot, fw_version: u16) -> (Crashes, Option<Crash>) {
    crate::crash::set_fw_version(fw_version);
    // The boot ROM starts a new image through the watchdog too.
    let by_watchdog = watchdog.reset_reason() == Some(ResetReason::TimedOut) && !boot.trial;
    let before = CRASHES.read();
    // The watchdog also ends a trial that ran out, which is no crash, and
    // a reboot that forgot the crashes first is none either.
    let hung = Crashes::ran(before).filter(|_| by_watchdog && !crate::update::trial_ran_out());
    let crash = Crash::at_start(CRASH.read(), hung);
    CRASH.write(crash.map_or([0; crash::WORDS], |crash| crash.words()));
    if let Some(crash) = crash {
        defmt::warn!("the last crash, {=u8} starts ago: {}", crash.starts, crash);
    }
    let crashes = Crashes::at_start(before, fw_version, by_watchdog);
    keep(&crashes);
    crate::led::set(Fault::SafeMode, crashes.safe());
    if crashes.safe() {
        defmt::error!("the device keeps crashing: safe mode, the defaults, the bus and updates only");
    } else if crashes.count() > 0 {
        defmt::warn!("the watchdog reset the device; resets counted: {=u8}", crashes.count());
    }
    (crashes, crash)
}

/// Every second, with where an update stands on the device: keep `crashes`
/// for a reset that may come from now on, and, in safe mode, restart once it
/// is time to try a normal start.
pub async fn watch(crashes: &Crashes, update: UpdateState) {
    keep(crashes);
    if crashes.safe() && safe_mode::retry_due(Instant::now().as_millis(), update) {
        defmt::info!("safe mode: trying a normal start");
        crate::reset::reboot().await;
    }
}

/// Keep `crashes` for a reset that may come from now on.
fn keep(crashes: &Crashes) {
    CRASHES.write(crashes.words(Instant::now().as_secs()));
}

/// Forget the crashes: what follows is no crash, though the boot ROM goes
/// through the watchdog for it (an update's reboot, picotool's).
pub fn forget_crashes() {
    CRASHES.write([0; safe_mode::WORDS]);
}

/// Keep for the next start whether the glass is `lit` as the unit restarts:
/// somebody is looking at it, and it says then that it starts.
pub fn keep_lit(lit: bool) {
    GLASS.write([if lit { LIT } else { 0 }]);
}

/// Whether the glass was lit as the unit restarted ([`keep_lit`]), told
/// once: a crash later on starts dark.
pub fn take_lit() -> bool {
    let lit = GLASS.read() == [LIT];
    keep_lit(false);
    lit
}
