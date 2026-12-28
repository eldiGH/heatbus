//! A simulated room: slow, deterministic drift with a little noise, and
//! values the console can pin.

use heatbus_node::room_unit::Readings;
use heatbus_registers::bits::sensor_flags;

/// The sensors of a full room unit, with their presence/health bits.
pub const SENSORS: [(&str, u16, u16); 5] = [
    ("sht4x", sensor_flags::SHT4X_PRESENT, sensor_flags::SHT4X_HEALTHY),
    ("scd4x", sensor_flags::SCD4X_PRESENT, sensor_flags::SCD4X_HEALTHY),
    ("sgp4x", sensor_flags::SGP4X_PRESENT, sensor_flags::SGP4X_HEALTHY),
    ("bmp390", sensor_flags::BMP390_PRESENT, sensor_flags::BMP390_HEALTHY),
    ("apds9960", sensor_flags::APDS9960_PRESENT, sensor_flags::APDS9960_HEALTHY),
];

/// What a simulated sensor does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensorState {
    /// Fitted and read.
    Ok,
    /// Fitted, but reads fail.
    Fail,
    /// Answers, and is not believed: the room's thermometer alone can be
    /// (`sensor_wrong`).
    Wrong,
    /// Not fitted.
    Off,
}

/// The simulated room and the sensors in it.
pub struct Environment {
    rng: u64,
    /// The temperature pinned by the console, °C; `None` drifts.
    pub temp: Option<f64>,
    /// The humidity pinned by the console, %RH; `None` drifts.
    pub rh: Option<f64>,
    /// The CO₂ pinned by the console, ppm; `None` drifts.
    pub co2: Option<f64>,
    /// Each of [`SENSORS`], in its order.
    pub sensors: [SensorState; 5],
}

fn wave(t: f64, period_s: f64) -> f64 {
    (t * std::f64::consts::TAU / period_s).sin()
}

impl Environment {
    /// Every sensor working, nothing pinned; `seed` starts the noise.
    pub const fn new(seed: u64) -> Environment {
        Environment { rng: seed | 1, temp: None, rh: None, co2: None, sensors: [SensorState::Ok; 5] }
    }

    /// Uniform noise in [-1, 1) (xorshift64).
    fn noise(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        #[expect(clippy::cast_precision_loss, reason = "53 bits, exact in an f64")]
        let noise = (self.rng >> 11) as f64 / (1u64 << 52) as f64 - 1.0;
        noise
    }

    /// The index in [`SENSORS`] of the sensor called `name`.
    pub fn sensor(&self, name: &str) -> Option<usize> {
        SENSORS.iter().position(|(n, ..)| *n == name)
    }

    /// `sensor_flags` as the sensors stand.
    pub fn sensor_flags(&self) -> u16 {
        SENSORS.iter().zip(self.sensors).fold(0, |acc, ((_, present, healthy), state)| match state {
            SensorState::Ok | SensorState::Wrong => acc | present | healthy,
            SensorState::Fail => acc | present,
            SensorState::Off => acc,
        })
    }

    /// Whether the room's thermometer is not believed (`sensor_wrong`).
    pub fn wrong(&self) -> bool {
        self.sensors[0] == SensorState::Wrong
    }

    /// Readings at `t` seconds of simulated time.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a float cast saturates, as a sensor pinned out of its range reads"
    )]
    pub fn sample(&mut self, t: f64) -> Readings {
        let temp = self.temp.unwrap_or_else(|| 20.5 + 0.3 * wave(t, 1800.0)) + 0.01 * self.noise();
        let rh = self.rh.unwrap_or_else(|| 45.0 + 3.0 * wave(t, 3600.0)) + 0.05 * self.noise();
        let co2 = self.co2.unwrap_or_else(|| 650.0 + 150.0 * wave(t, 2400.0)) + 3.0 * self.noise();
        let pressure = 98_300.0 + 50.0 * wave(t, 7200.0) + 2.0 * self.noise();
        let mcu = 26.0 + 0.5 * wave(t, 600.0);
        let ok = |i: usize| self.sensors[i] == SensorState::Ok;
        Readings {
            temp_air: ok(0).then_some((temp * 100.0).round() as i16),
            humidity: ok(0).then_some((rh * 100.0).round().clamp(0.0, 10_000.0) as u16),
            co2: ok(1).then_some(co2.round().max(0.0) as u16),
            voc_index: ok(2).then_some(100),
            nox_index: ok(2).then_some(1),
            pressure: ok(3).then_some(pressure.round() as u32),
            illuminance: ok(4).then_some(150),
            temp_mcu: Some((mcu * 100.0).round() as i16),
            v_supply: Some(23_900),
        }
    }
}
