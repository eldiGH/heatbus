//! The board's I²C1 (GPIO 6 SDA, GPIO 7 SCL, 10 kΩ pull-ups on the board),
//! shared: the touch controller, the IMU and the RTC on the board, and
//! whatever is wired to J8 or J3 (the room unit's sensors on the bench,
//! §7.5). Each user locks it for one transaction at a time, so a sensor
//! measuring never holds the touch up.
//!
//! Contract: [`bus`] is called once.

use embassy_rp::Peri;
use embassy_rp::i2c::{self, Async, I2c};
use embassy_rp::interrupt::typelevel::{Binding, I2C1_IRQ};
use embassy_rp::peripherals::{I2C1, PIN_6, PIN_7};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::Duration;
use static_cell::StaticCell;

/// A transaction that takes longer failed: the bus is held low, which
/// embassy-rp's driver would wait for for good. The longest at start, a
/// register read, takes well under 1 ms at 400 kHz.
pub const TRANSACTION: Duration = Duration::from_millis(50);

/// The shared bus.
pub type Bus = Mutex<CriticalSectionRawMutex, I2c<'static, I2C1, Async>>;

/// I²C1 at 400 kHz, the fastest every device on it takes, shared.
pub fn bus(
    peri: Peri<'static, I2C1>,
    scl: Peri<'static, PIN_7>,
    sda: Peri<'static, PIN_6>,
    irq: impl Binding<I2C1_IRQ, i2c::InterruptHandler<I2C1>>,
) -> &'static Bus {
    static BUS: StaticCell<Bus> = StaticCell::new();
    let mut config = i2c::Config::default();
    config.frequency = 400_000;
    // Waveshare's examples enable the internal pull-ups too.
    config.sda_pullup = true;
    config.scl_pullup = true;
    BUS.init(Mutex::new(I2c::new_async(peri, scl, sda, irq, config)))
}
