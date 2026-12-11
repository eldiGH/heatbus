//! How hard the chip works, logged every 10 s beside the sensors' line:
//! the die's temperature (`heatbus_rp::die`), and how many times core 0
//! woke from sleep (`heatbus_rp::executor::wakes`). How far the die runs
//! above the room is heat the board adds, which the room unit's air sensor
//! must not take for the room's (§7.4).
//!
//! Contract: [`task`] is spawned once.

use defmt::{Display2Format, info, warn};
use embassy_rp::adc::{Adc, Async, Channel, Error};
use embassy_time::{Duration, Ticker};
use heatbus_rp::{die, executor};

/// How often the log shows the die's temperature and core 0's wakes.
const EVERY: Duration = Duration::from_secs(10);
/// Readings averaged into one, against the ADC's noise of a few counts.
const SAMPLES: usize = 64;

/// Logs the die's temperature and core 0's wakes every [`EVERY`].
#[embassy_executor::task]
pub async fn task(mut adc: Adc<'static, Async>, mut sensor: Channel<'static>) -> ! {
    let mut ticker = Ticker::every(EVERY);
    let mut wakes = executor::wakes();
    loop {
        ticker.next().await;
        let now = executor::wakes();
        let woke = now.wrapping_sub(wakes);
        wakes = now;
        match read(&mut adc, &mut sensor).await {
            Ok(readings) => {
                let temperature = die::temperature(&readings).expect("SAMPLES is not 0");
                info!(
                    "die: {}, core 0 woke {=u32} times in {=u64} s",
                    Display2Format(&temperature),
                    woke,
                    EVERY.as_secs()
                );
            }
            Err(e) => warn!("die: {}", e),
        }
    }
}

/// [`SAMPLES`] readings of the sensor.
async fn read(adc: &mut Adc<'static, Async>, sensor: &mut Channel<'static>) -> Result<[u16; SAMPLES], Error> {
    let mut readings = [0; SAMPLES];
    for r in &mut readings {
        *r = adc.read(sensor).await?;
    }
    Ok(readings)
}
