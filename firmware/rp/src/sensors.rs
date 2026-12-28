//! The room unit's sensors (§7.5) on an I²C bus, run by
//! `heatbus_sensors::Sensors`: each transaction on the bus, which the
//! firmware may share, each sensor found, missing, failing or recovering
//! logged, and what they measure handed to the main loop whenever it
//! changes. Every 10 s a line of the log shows the measurements.
//!
//! Contract: one [`run`] per bus, from a task of the firmware's own; the
//! main loop takes each [`Update`] from the [`Updates`] it was given.

use defmt::{Display2Format, info, warn};
use embassy_rp::i2c::{Async, I2c, Instance};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use heatbus_registers::{na, room_unit as ru};
use heatbus_sensors::thermometers::{Doubt, Thermometers};
use heatbus_sensors::{Event, MAX_READ, Measurements, Op, Sensors};

/// How often the log shows the measurements.
const LOG_EVERY: Duration = Duration::from_secs(10);
/// A transaction that takes longer failed: the longest, the BMP390's
/// calibration, takes about 2.5 ms at 100 kHz. embassy-rp's driver waits
/// for good where a chip holds the bus low; one dropped part-way is cleared
/// as the next begins (its `setup` disables the controller, which empties
/// its FIFOs).
const TRANSACTION: Duration = Duration::from_millis(50);

/// What the sensors last measured, with their `sensor_flags` and whether
/// one of them is failing.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Update {
    /// What they measured, `None` where nothing was.
    pub measurements: Measurements,
    /// `sensor_flags`: which were found, and which are healthy.
    pub flags: u16,
    /// Whether one found is failing (`Condition::SensorFault`).
    pub fault: bool,
    /// Why the room's temperature is not believed, where it is not
    /// (`Condition::SensorWrong`).
    pub doubt: Option<Doubt>,
}

/// The latest [`Update`], for the main loop.
pub type Updates = Signal<CriticalSectionRawMutex, Update>;

/// A bus the sensors share with whatever else is on it, one transaction
/// at a time.
pub type Bus<T> = Mutex<CriticalSectionRawMutex, I2c<'static, T, Async>>;

/// Runs the sensors on `bus` and signals each new [`Update`] to `out`. A
/// firmware runs it from a task of its own (tasks cannot be generic).
pub async fn run<T: Instance>(bus: &Bus<T>, out: &Updates) -> ! {
    let mut sensors = Sensors::new(Instant::now().as_millis());
    let mut last = Update::default();
    let mut next_log = Instant::now() + LOG_EVERY;
    loop {
        let due = sensors.due_ms();
        if due == u64::MAX {
            info!("no sensor answers on the bus; none is looked for until a restart");
            core::future::pending::<()>().await;
        }
        Timer::at(Instant::from_millis(due)).await;
        let Some(t) = sensors.next(Instant::now().as_millis()) else { continue };
        let mut buf = [0u8; MAX_READ];
        let read = &mut buf[..t.read_len()];
        let outcome = {
            let mut i2c = bus.lock().await;
            let transaction = async {
                match t.op {
                    Op::Write => i2c.write_async(t.address, t.bytes().iter().copied()).await,
                    Op::WriteRead(_) => i2c.write_read_async(t.address, t.bytes().iter().copied(), read).await,
                    Op::Read(_) => i2c.read_async(t.address, read).await,
                }
            };
            with_timeout(TRANSACTION, transaction).await
        };
        let reply = matches!(outcome, Ok(Ok(()))).then_some(&*read);
        match sensors.done(Instant::now().as_millis(), reply) {
            Some(e @ (Event::Failed(..) | Event::Doubted(_))) => warn!("{}", Display2Format(&e)),
            Some(e) => info!("{}", Display2Format(&e)),
            None => {}
        }

        let update = Update {
            measurements: sensors.measurements(),
            flags: sensors.flags(),
            fault: sensors.fault(),
            doubt: sensors.doubt(),
        };
        if update != last {
            out.signal(update);
            last = update;
        }
        if Instant::now() >= next_log && sensors.probed() {
            next_log += LOG_EVERY;
            log(&update.measurements, &sensors.thermometers());
        }
    }
}

/// One line of the log with every measurement, "n/a" where there is none, and
/// one with what each thermometer reads, raw: what the room's is judged by.
fn log(m: &Measurements, t: &Thermometers) {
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
    let temp = |v: Option<i16>| ru::TEMP_AIR.display(i16_bits(v));
    info!(
        "thermometers, raw: SHT4x {}, BMP390 {}, SCD4x {}",
        Display2Format(&temp(t.sht4x)),
        Display2Format(&temp(t.bmp390)),
        Display2Format(&temp(t.scd4x)),
    );
}
