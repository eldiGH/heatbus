//! The room unit's sensors, wired to the board's I²C1 (J8 or J3; the
//! README has the wiring), run by `heatbus_sensors::Sensors`: each
//! transaction on the shared bus, each sensor found, missing, failing or
//! recovering logged, and what they measure handed to the main loop
//! whenever it changes. Every 10 s a line of the log shows the
//! measurements.

use defmt::{Display2Format, info, warn};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use heatbus_amoled_board::i2c::Bus;
use heatbus_registers::{na, room_unit as ru};
use heatbus_sensors::{Event, MAX_READ, Measurements, Op, Sensors};

/// How often the log shows the measurements.
const LOG_EVERY: Duration = Duration::from_secs(10);

/// What the sensors last measured, with their `sensor_flags` and whether
/// one of them is failing.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Update {
    pub measurements: Measurements,
    pub flags: u16,
    pub fault: bool,
}

/// The latest [`Update`], for the main loop.
pub type Updates = Signal<CriticalSectionRawMutex, Update>;

/// Runs the sensors on `bus` and signals each new [`Update`] to `out`.
#[embassy_executor::task]
pub async fn task(bus: &'static Bus, out: &'static Updates) -> ! {
    let mut sensors = Sensors::new(Instant::now().as_millis());
    let mut last = Update::default();
    let mut next_log = Instant::now() + LOG_EVERY;
    loop {
        let due = sensors.due_ms();
        if due == u64::MAX {
            info!("no sensor on the bus: the readings stay simulated");
            core::future::pending::<()>().await;
        }
        Timer::at(Instant::from_millis(due)).await;
        let Some(t) = sensors.next(Instant::now().as_millis()) else { continue };
        let mut buf = [0u8; MAX_READ];
        let read = &mut buf[..t.read_len()];
        let outcome = {
            let mut i2c = bus.lock().await;
            match t.op {
                Op::Write => i2c.write_async(t.address, t.bytes().iter().copied()).await,
                Op::WriteRead(_) => i2c.write_read_async(t.address, t.bytes().iter().copied(), read).await,
                Op::Read(_) => i2c.read_async(t.address, read).await,
            }
        };
        let reply = outcome.is_ok().then_some(&*read);
        match sensors.done(Instant::now().as_millis(), reply) {
            Some(e @ Event::Failed(..)) => warn!("{}", Display2Format(&e)),
            Some(e) => info!("{}", Display2Format(&e)),
            None => {}
        }

        let update = Update { measurements: sensors.measurements(), flags: sensors.flags(), fault: sensors.fault() };
        if update != last {
            out.signal(update);
            last = update;
        }
        if Instant::now() >= next_log && sensors.probed() {
            next_log += LOG_EVERY;
            log(&update.measurements);
        }
    }
}

/// One line of the log with every measurement, "n/a" where there is none.
fn log(m: &Measurements) {
    let i16_bits = |v: Option<i16>| u32::from(v.unwrap_or(na::I16).cast_unsigned());
    let u16_bits = |v: Option<u16>| u32::from(v.unwrap_or(na::U16));
    info!(
        "sensors: {} {} {} CO2 {} VOC {} NOx {} light {}",
        Display2Format(&ru::TEMP_AIR.display(i16_bits(m.temp_air))),
        Display2Format(&ru::HUMIDITY.display(u16_bits(m.humidity))),
        Display2Format(&ru::PRESSURE.display(m.pressure.unwrap_or(na::U32))),
        Display2Format(&ru::CO2.display(u16_bits(m.co2))),
        Display2Format(&ru::VOC_INDEX.display(u16_bits(m.voc_index))),
        Display2Format(&ru::NOX_INDEX.display(u16_bits(m.nox_index))),
        Display2Format(&ru::ILLUMINANCE.display(u16_bits(m.illuminance))),
    );
}
