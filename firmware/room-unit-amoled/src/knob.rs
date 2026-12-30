//! The ring on the bench: an EC11, its two pins read as plain inputs, each
//! pulled up, its common to GND. On the 1.75" board it is in the microSD
//! slot, through a breakout that fits it (the part's A on GPIO18, the card's
//! CLK; its B on GPIO20, DAT0), each also pulled up by 10 kΩ on the board;
//! on the 1.43" board on J10, the UART connector (A on GPIO1, RX; B on
//! GPIO0, TX). `heatbus_node::room_unit::knob` turns their changes into
//! detents, which go to the main loop.
//!
//! The bench's part closes B first when turned clockwise, the other way
//! round from the decoder's A and B (bench, 2026-12-11), so the platform
//! hands GPIO20 or GPIO0 to the decoder as its A.
//!
//! The reader runs on its own executor, in a software interrupt above
//! thread mode, so drawing a frame (up to about 36 ms, in thread mode)
//! never delays it. Run with the rest, it missed the reading between two
//! changes 180 times in 1,350 in a quick turn (bench, 2026-12-11), and
//! dropped clicks. It waits for each contact to leave the level it last
//! read, which returns at once if the contact already has, so no change
//! between a reading and the next wait is lost.
//!
//! Contract: [`start`] is called once.

use defmt::info;
use embassy_executor::InterruptExecutor;
use embassy_futures::select::select;
use embassy_rp::gpio;
use embassy_rp::interrupt;
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::{Channel, Sender};
use heatbus_node::room_unit::interaction::Input;
use heatbus_node::room_unit::knob::{Detents, Knob};

/// Where the bench's EC11 rests: once a cycle, 20 detents and 20 pulses a
/// turn (bench, 2026-12-11: each click one detent).
pub const DETENTS: Detents = Detents::EveryCycle;

/// Queued detents, as many as a quick turn gives while a frame is sent.
pub const QUEUE: usize = 8;
/// The ring's detents, for the main loop.
pub type Turns = Channel<CriticalSectionRawMutex, Input, QUEUE>;

/// The reader's executor, run from `SWI_IRQ_0`.
static EXECUTOR: InterruptExecutor = InterruptExecutor::new();

#[interrupt]
fn SWI_IRQ_0() {
    // SAFETY: this is SWI_IRQ_0's handler, the only caller of
    // `on_interrupt`, and the interrupt is enabled only by `EXECUTOR.start`.
    #[expect(unsafe_code, reason = "an interrupt executor is polled from its interrupt's handler")]
    unsafe {
        EXECUTOR.on_interrupt();
    }
}

/// Starts the reader on its executor, above thread mode but below the
/// drivers' interrupts (priority 0), sending each completed turn to `out`.
pub fn start(
    a: gpio::Input<'static>,
    b: gpio::Input<'static>,
    out: Sender<'static, CriticalSectionRawMutex, Input, QUEUE>,
) {
    interrupt::SWI_IRQ_0.set_priority(Priority::P2);
    let spawner = EXECUTOR.start(interrupt::SWI_IRQ_0);
    spawner.spawn(task(a, b, out).expect("the knob task is spawned once"));
}

/// Reads the contacts whenever either changes and sends each completed
/// turn to `out`.
#[embassy_executor::task]
async fn task(
    mut a: gpio::Input<'static>,
    mut b: gpio::Input<'static>,
    out: Sender<'static, CriticalSectionRawMutex, Input, QUEUE>,
) -> ! {
    let (mut a_open, mut b_open) = (a.is_high(), b.is_high());
    let mut knob = Knob::new(DETENTS, a_open, b_open);
    info!("ring: A {=bool} B {=bool} at start (true = open), {}", a_open, b_open, DETENTS);
    loop {
        select(left(&mut a, a_open), left(&mut b, b_open)).await;
        (a_open, b_open) = (a.is_high(), b.is_high());
        if let Some(turn) = knob.update(a_open, b_open) {
            out.send(turn).await;
        }
    }
}

/// Returns once `pin` is no longer at the level it was read at: at once if
/// it already is not.
async fn left(pin: &mut gpio::Input<'static>, was_high: bool) {
    if was_high {
        pin.wait_for_low().await;
    } else {
        pin.wait_for_high().await;
    }
}
