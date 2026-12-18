//! The room unit's sensors (§7.5), run by `heatbus_rp::sensors`, on the bus
//! the board offers for them:
//!
//! - the 1.43" board's I²C1 (J8 or J3; the README has the wiring), which the
//!   board's own chips share;
//! - the 1.75" board's header, whose I²C1 is not brought out: I²C0 on
//!   GPIO28 (SDA) and GPIO29 (SCL), where the ring's B goes otherwise. The
//!   board's IMU and power manager leave those lines undriven
//!   (`heatbus_amoled_board::board::quiet`). [`on_header`] finds at start
//!   whether the sensors are wired there: an SHT4x, which every variant of
//!   the unit has (§7.5), answers.
//!
//! Contract: [`on_header`] before the pins go to the ring or to [`header`],
//! then [`start`] once.

use defmt::info;
use embassy_executor::Spawner;
use embassy_rp::Peri;
use embassy_rp::i2c::{self, I2c, InterruptHandler};
use embassy_rp::interrupt::typelevel::{Binding, I2C0_IRQ};
use embassy_rp::peripherals::{I2C0, PIN_28, PIN_29};
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, with_timeout};
use heatbus_amoled_board::i2c::Bus as BoardBus;
use heatbus_rp::sensors::{self, Bus, Updates};
use heatbus_sensors::sht4x;
use static_cell::StaticCell;

/// The header's bus speed: 100 kHz, as on the Pico 2 room unit, for wires
/// to breakouts; every sensor takes 400 kHz.
const HEADER_HZ: u32 = 100_000;
/// The SHT4x's command that reads its serial number: harmless, and
/// acknowledged only where one is there.
const SHT4X_SERIAL: u8 = 0x89;
/// A probe that takes longer found nothing: a ring contact closed holds
/// the clock low.
const PROBE: Duration = Duration::from_millis(50);

/// Where the sensors are wired.
#[derive(Clone, Copy)]
pub enum Wired {
    /// The board's own I²C1, shared with its chips.
    Board(&'static BoardBus),
    /// I²C0 on the 1.75" board's header.
    Header(&'static Bus<I2C0>),
    /// Nowhere: every reading is not available, or simulated where the
    /// unit has no coordinator or the console asks for it.
    None,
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

/// Whether an SHT4x answers on I²C0 at the header: the sensors are wired
/// there, not the ring. The bus is cleared first, so a sensor the reset
/// caught in a read does not pass for the ring (review, 18.12.2026). The
/// pins are borrowed for the probe only.
pub async fn on_header(
    i2c0: Peri<'_, I2C0>,
    mut scl: Peri<'_, PIN_29>,
    mut sda: Peri<'_, PIN_28>,
    irq: impl Binding<I2C0_IRQ, InterruptHandler<I2C0>>,
) -> bool {
    heatbus_rp::i2c::clear("header", scl.reborrow(), sda.reborrow());
    let mut bus = I2c::new_async(i2c0, scl, sda, irq, config());
    let found = matches!(with_timeout(PROBE, bus.write_async(sht4x::ADDRESS, [SHT4X_SERIAL])).await, Ok(Ok(())));
    info!("header: {=str}", if found { "the sensors on I2C0 (GPIO28 SDA, GPIO29 SCL)" } else { "the ring" });
    found
}

/// The sensors' bus on the header.
pub fn header(
    i2c0: Peri<'static, I2C0>,
    scl: Peri<'static, PIN_29>,
    sda: Peri<'static, PIN_28>,
    irq: impl Binding<I2C0_IRQ, InterruptHandler<I2C0>>,
) -> &'static Bus<I2C0> {
    static BUS: StaticCell<Bus<I2C0>> = StaticCell::new();
    BUS.init(Mutex::new(I2c::new_async(i2c0, scl, sda, irq, config())))
}

/// Runs the sensors where they are `wired`, each new update signalled to
/// `out`.
pub fn start(spawner: Spawner, wired: Wired, out: &'static Updates) {
    match wired {
        Wired::Board(bus) => spawner.spawn(board(bus, out).expect("the sensor task is spawned once")),
        Wired::Header(bus) => spawner.spawn(on_i2c0(bus, out).expect("the sensor task is spawned once")),
        Wired::None => info!("sensors: none wired"),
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
