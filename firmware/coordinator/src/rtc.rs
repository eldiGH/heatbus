//! The coordinator's RTC: a DS3231 on I2C0 (GP4 SDA, GP5 SCL, 100 kHz,
//! external 4.7 kΩ pull-ups), read and written as
//! `heatbus_node::clock` asks.

use embassy_rp::i2c::{Async, I2c};
use embassy_rp::peripherals::I2C0;
use embassy_time::{Duration, Instant, Timer};
use heatbus_node::clock::{TICK_WAIT_MS, ds3231};

/// The bus the RTC is on.
pub type Bus = I2c<'static, I2C0, Async>;

/// While waiting for the RTC's second to tick over, read it this often. A
/// read takes about 2 ms at 100 kHz, so a tick is seen within 4 ms.
const TICK_POLL: Duration = Duration::from_millis(2);

/// Read the RTC's registers; `None` where it does not answer.
pub async fn read(bus: &mut Bus) -> Option<ds3231::Registers> {
    let mut r = [0u8; ds3231::LEN];
    bus.write_read_async(ds3231::ADDRESS, ds3231::READ, &mut r).await.ok()?;
    Some(ds3231::Registers(r))
}

/// A read taken just after the RTC's second ticked over, and when it
/// began; the last read if the second does not tick within
/// [`TICK_WAIT_MS`] (the oscillator stopped), `None` if it does not answer.
pub async fn read_at_tick(bus: &mut Bus) -> (Instant, Option<ds3231::Registers>) {
    let start = Instant::now();
    let Some(first) = read(bus).await else { return (start, None) };
    loop {
        Timer::after(TICK_POLL).await;
        let at = Instant::now();
        match read(bus).await {
            None => return (at, None),
            Some(r) if r.second() != first.second() || (at - start).as_millis() > TICK_WAIT_MS => {
                return (at, Some(r));
            }
            Some(_) => {}
        }
    }
}

/// Set the RTC: the time's bytes, then its control and status registers.
/// Whether it took both.
pub async fn write(bus: &mut Bus, time: [u8; 8]) -> bool {
    bus.write_async(ds3231::ADDRESS, time).await.is_ok()
        && bus.write_async(ds3231::ADDRESS, ds3231::START).await.is_ok()
}
