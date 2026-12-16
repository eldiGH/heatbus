//! The status LED (`heatbus_node::led`): its blink code on a GPIO, from
//! faults any task sets. One LED a board, so the faults are one static.

use core::sync::atomic::{AtomicU8, Ordering};

use embassy_rp::gpio::Output;
use embassy_time::{Instant, Timer};
use heatbus_node::led::{self, Fault, Faults};

static FAULTS: AtomicU8 = AtomicU8::new(Faults::NONE.bits());

/// Mark `fault` present or gone. The LED shows it from its next edge,
/// within [`led::PERIOD_MS`].
pub fn set(fault: Fault, present: bool) {
    let update = |bits| Some(Faults::from_bits(bits).with(fault, present).bits());
    // The closure always returns `Some`, so this cannot fail.
    let _ = FAULTS.fetch_update(Ordering::Relaxed, Ordering::Relaxed, update);
}

/// Whether the LED is on at `now_ms`, and when that next changes, in ms:
/// for an LED that is not a GPIO of the board's own (the Pico 2 W's is its
/// Wi-Fi chip's).
pub fn level(now_ms: u64) -> (bool, u64) {
    led::at(Faults::from_bits(FAULTS.load(Ordering::Relaxed)), now_ms)
}

/// Drive the LED on `pin` (high = on) for good. It wakes only at the
/// pattern's edges: twice in [`led::PERIOD_MS`] while all is well.
#[embassy_executor::task]
pub async fn run(mut pin: Output<'static>) -> ! {
    loop {
        let (on, until) = level(Instant::now().as_millis());
        pin.set_level(on.into());
        Timer::at(Instant::from_millis(until)).await;
    }
}
