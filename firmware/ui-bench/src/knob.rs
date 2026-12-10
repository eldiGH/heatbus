//! The ring on the bench: an EC11 on J10, the board's UART connector, its
//! two pins read as plain inputs (the part's A on GPIO1, RX; its B on GPIO0,
//! TX; the common to GND), each pulled up. `heatbus_node::room_unit::knob`
//! turns their changes into detents, which go to the main loop.
//!
//! The bench's part closes B first when turned clockwise, the other way
//! round from the decoder's A and B (bench, 2026-12-11), so the platform
//! hands GPIO0 to the decoder as its A.

use defmt::info;
use embassy_futures::select::select;
use embassy_rp::gpio;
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

/// Reads the contacts whenever either changes and sends each completed
/// turn to `out`.
#[embassy_executor::task]
pub async fn task(
    mut a: gpio::Input<'static>,
    mut b: gpio::Input<'static>,
    out: Sender<'static, CriticalSectionRawMutex, Input, QUEUE>,
) -> ! {
    let mut knob = Knob::new(DETENTS, a.is_high(), b.is_high());
    info!("ring: A {=bool} B {=bool} at start (true = open), {}", a.is_high(), b.is_high(), DETENTS);
    loop {
        select(a.wait_for_any_edge(), b.wait_for_any_edge()).await;
        if let Some(turn) = knob.update(a.is_high(), b.is_high()) {
            out.send(turn).await;
        }
    }
}
