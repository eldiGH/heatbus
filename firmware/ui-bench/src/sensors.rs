//! The room unit's sensors, wired to the board's I²C1 (J8 or J3; the
//! README has the wiring), run by `heatbus_rp::sensors` on the bus the
//! board's own chips share.

use heatbus_amoled_board::i2c::Bus;
use heatbus_rp::sensors::{self, Updates};

/// Runs the sensors on `bus` and signals each new update to `out`.
#[embassy_executor::task]
pub async fn task(bus: &'static Bus, out: &'static Updates) -> ! {
    sensors::run(bus, out).await
}
