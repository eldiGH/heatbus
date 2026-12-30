//! The room unit's sensors (§7.5), run by `heatbus_rp::sensors`, on the bus
//! the board offers for them. One that is not wired is not found, and reads
//! not available or simulated:
//!
//! - the 1.43" board's I²C1 (J8 or J3; the README has the wiring), which the
//!   board's own chips share;
//! - the 1.75" board's header, whose I²C1 is not brought out: I²C0 on
//!   GPIO28 (SDA) and GPIO29 (SCL). The board's IMU and power manager leave
//!   those lines undriven (`heatbus_amoled_board::board::quiet`).
//!
//! Contract: [`header`] once at most, then [`start`] once.

use embassy_executor::Spawner;
use embassy_rp::Peri;
use embassy_rp::i2c::{self, I2c, InterruptHandler};
use embassy_rp::interrupt::typelevel::{Binding, I2C0_IRQ};
use embassy_rp::peripherals::{I2C0, PIN_28, PIN_29};
use embassy_sync::mutex::Mutex;
use heatbus_amoled_board::i2c::Bus as BoardBus;
use heatbus_rp::sensors::{self, Bus, Updates};
use static_cell::StaticCell;

/// The header's bus speed: 100 kHz, as on the Pico 2 room unit, for wires
/// to breakouts; every sensor takes 400 kHz.
const HEADER_HZ: u32 = 100_000;

/// Where the sensors are wired.
#[derive(Clone, Copy)]
pub enum Wired {
    /// The board's own I²C1, shared with its chips.
    Board(&'static BoardBus),
    /// I²C0 on the 1.75" board's header.
    Header(&'static Bus<I2C0>),
}

/// I²C0 on the header, `scl` and `sda`, at [`HEADER_HZ`], with the
/// internal pull-ups beside the breakouts'.
fn config() -> i2c::Config {
    let mut config = i2c::Config::default();
    config.frequency = HEADER_HZ;
    config.sda_pullup = true;
    config.scl_pullup = true;
    config
}

/// The sensors' bus on the header, cleared first: a sensor that a reset
/// caught in a read holds it low otherwise (review, 18.12.2026).
pub fn header(
    i2c0: Peri<'static, I2C0>,
    mut scl: Peri<'static, PIN_29>,
    mut sda: Peri<'static, PIN_28>,
    irq: impl Binding<I2C0_IRQ, InterruptHandler<I2C0>>,
) -> &'static Bus<I2C0> {
    static BUS: StaticCell<Bus<I2C0>> = StaticCell::new();
    heatbus_rp::i2c::clear("header", scl.reborrow(), sda.reborrow());
    BUS.init(Mutex::new(I2c::new_async(i2c0, scl, sda, irq, config())))
}

/// Runs the sensors where they are `wired`, each new update signalled to
/// `out`.
pub fn start(spawner: Spawner, wired: Wired, out: &'static Updates) {
    match wired {
        Wired::Board(bus) => spawner.spawn(board(bus, out).expect("the sensor task is spawned once")),
        Wired::Header(bus) => spawner.spawn(on_i2c0(bus, out).expect("the sensor task is spawned once")),
    }
}

/// The sensors on the board's I²C1.
#[embassy_executor::task]
async fn board(bus: &'static BoardBus, out: &'static Updates) -> ! {
    sensors::run(bus, out).await
}

/// The sensors on the header's I²C0.
#[embassy_executor::task]
async fn on_i2c0(bus: &'static Bus<I2C0>, out: &'static Updates) -> ! {
    sensors::run(bus, out).await
}
