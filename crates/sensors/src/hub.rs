//! [`Sensors`]: every sensor on one bus, one transaction at a time, and
//! what they measure in register units.

use crate::thermometers::{Doubt, Thermometers, Watch};
use crate::{Event, Fault, Progress, Sensor, Transaction, apds9960, bmp390, scd4x, sgp41, sht4x};

/// The first transactions wait this long after start-up: the SCD4x needs
/// up to a second after power-on before it takes commands.
const START_MS: u64 = 1_000;
/// After a failure, the sensor is started again this much later.
const RETRY_MS: u64 = 1_000;
/// Tries at start-up before a sensor counts as not fitted: four, so the
/// BMP390 is tried twice at each of its addresses.
const PROBE_TRIES: u8 = 4;
/// A sensor that counts as not fitted is looked for again this often: a
/// loose contact or a slow supply at start-up must not cost a reboot.
const LOOK_AGAIN_MS: u64 = 60_000;

/// What the sensors measure, in the room unit's register units (§5.6), each
/// `None` while its sensor is missing or failing. No value is ever its
/// register's "not available" sentinel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Measurements {
    /// 0.01 °C
    pub temp_air: Option<i16>,
    /// 0.01 %RH
    pub humidity: Option<u16>,
    /// Pa
    pub pressure: Option<u32>,
    /// ppm
    pub co2: Option<u16>,
    /// Sensirion's VOC index, 1–500.
    pub voc_index: Option<u16>,
    /// Sensirion's NOx index, 1–500.
    pub nox_index: Option<u16>,
    /// lx
    pub illuminance: Option<u16>,
}

/// Whether a sensor is fitted, as far as is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Presence {
    /// Still being looked for; this many tries have failed.
    Probing(u8),
    Present,
    Absent,
}

/// A sensor's standing.
#[derive(Clone, Copy, Debug)]
struct Slot {
    presence: Presence,
    /// It has not failed since it was found, or it has measured since.
    healthy: bool,
}

/// Every sensor of the room unit on one I²C bus. See the crate docs for the
/// platform's contract.
#[derive(Clone, Copy, Debug)]
pub struct Sensors {
    sht: sht4x::Driver,
    scd: scd4x::Driver,
    sgp: sgp41::Driver,
    bmp: bmp390::Driver,
    apds: apds9960::Driver,
    /// In [`Sensor::ALL`]'s order.
    slots: [Slot; 5],
    /// The sensor whose transaction is out.
    pending: Option<Sensor>,
    /// Whether the SHT4x is to be believed.
    watch: Watch,
}

impl Sensors {
    /// Every sensor still to be looked for, starting a second after
    /// `now_ms`.
    pub fn new(now_ms: u64) -> Sensors {
        let start = now_ms + START_MS;
        Sensors {
            sht: sht4x::Driver::new(start),
            scd: scd4x::Driver::new(start),
            sgp: sgp41::Driver::new(start),
            bmp: bmp390::Driver::new(start),
            apds: apds9960::Driver::new(start),
            slots: [Slot { presence: Presence::Probing(0), healthy: false }; 5],
            pending: None,
            watch: Watch::new(),
        }
    }

    /// When the next transaction is due: `u64::MAX` while one is out.
    pub fn due_ms(&self) -> u64 {
        if self.pending.is_some() {
            return u64::MAX;
        }
        Sensor::ALL.into_iter().map(|s| self.due_of(s)).min().unwrap_or(u64::MAX)
    }

    /// The transaction to perform now, if one is due.
    pub fn next(&mut self, now_ms: u64) -> Option<Transaction> {
        if self.pending.is_some() {
            return None;
        }
        // The first due in `Sensor::ALL`'s order among the earliest.
        let sensor = Sensor::ALL.into_iter().filter(|&s| self.due_of(s) <= now_ms).min_by_key(|&s| self.due_of(s))?;
        self.pending = Some(sensor);
        Some(match sensor {
            Sensor::Sht4x => self.sht.request(),
            Sensor::Scd4x => {
                let pressure = self.value(Sensor::Bmp390, self.bmp.pressure());
                self.scd.request(pressure)
            }
            Sensor::Sgp41 => self.sgp.request(self.air()),
            Sensor::Bmp390 => self.bmp.request(),
            Sensor::Apds9960 => self.apds.request(),
        })
    }

    /// The outcome of the transaction [`Sensors::next`] gave: the bytes it
    /// read (empty for a write), or `None` if the bus failed. Returns what
    /// changed, if anything did.
    pub fn done(&mut self, now_ms: u64, reply: Option<&[u8]>) -> Option<Event> {
        let sensor = self.pending.take()?;
        let outcome = match reply {
            None => Err(Fault::Bus),
            Some(reply) => match sensor {
                Sensor::Sht4x => self.sht.reply(now_ms, reply),
                Sensor::Scd4x => self.scd.reply(now_ms, reply),
                Sensor::Sgp41 => self.sgp.reply(now_ms, reply),
                Sensor::Bmp390 => self.bmp.reply(now_ms, reply),
                Sensor::Apds9960 => self.apds.reply(now_ms, reply),
            },
        };
        let slot = &mut self.slots[index(sensor)];
        let was_healthy = slot.healthy;
        // After a failure only a measurement makes a sensor healthy again.
        // A command taken does not: a sensor may take every command and
        // answer none, and its last good value would come back as new.
        slot.healthy = match outcome {
            Ok(Progress::Step) => was_healthy || slot.presence != Presence::Present,
            Ok(Progress::Measured) => true,
            Err(_) => false,
        };
        let event = match (outcome, slot.presence) {
            (Ok(_), Presence::Probing(_) | Presence::Absent) => {
                slot.presence = Presence::Present;
                Some(Event::Found(sensor))
            }
            (Ok(_), _) => (!was_healthy && slot.healthy).then_some(Event::Recovered(sensor)),
            (Err(fault), Presence::Probing(failed)) if failed + 1 >= PROBE_TRIES => {
                slot.presence = Presence::Absent;
                self.restart(sensor, now_ms + LOOK_AGAIN_MS);
                Some(Event::Missing(sensor, fault))
            }
            (Err(_), Presence::Absent) => {
                self.restart(sensor, now_ms + LOOK_AGAIN_MS);
                None
            }
            (Err(fault), presence) => {
                if let Presence::Probing(failed) = presence {
                    slot.presence = Presence::Probing(failed + 1);
                }
                self.restart(sensor, now_ms + RETRY_MS);
                (presence == Presence::Present && was_healthy).then_some(Event::Failed(sensor, fault))
            }
        };
        match outcome {
            Err(_) if sensor == Sensor::Sht4x => self.watch.failed(),
            // One change at a time: a reading that comes with another event
            // is judged by the next, a second later.
            Ok(Progress::Measured) if sensor == Sensor::Sht4x && event.is_none() => {
                let changed = self.watch.measured(now_ms, &self.thermometers());
                return changed.then(|| self.watch.doubt().map_or(Event::Believed, Event::Doubted));
            }
            _ => {}
        }
        event
    }

    /// What the sensors measure now.
    pub fn measurements(&self) -> Measurements {
        let air = self.air();
        let (voc_index, nox_index) = self.sgp.indices();
        Measurements {
            temp_air: air.map(|a| a.temp),
            humidity: air.map(|a| a.humidity),
            pressure: self.value(Sensor::Bmp390, self.bmp.pressure()),
            co2: self.value(Sensor::Scd4x, self.scd.co2()),
            voc_index: self.value(Sensor::Sgp41, voc_index),
            nox_index: self.value(Sensor::Sgp41, nox_index),
            illuminance: self.value(Sensor::Apds9960, self.apds.lux()),
        }
    }

    /// What each thermometer reads, raw, the SHT4x's even while it is not
    /// believed.
    pub fn thermometers(&self) -> Thermometers {
        Thermometers {
            sht4x: self.value(Sensor::Sht4x, self.sht.reading()).map(|r| r.temp),
            bmp390: self.value(Sensor::Bmp390, self.bmp.temp()),
            scd4x: self.value(Sensor::Scd4x, self.scd.temp()),
        }
    }

    /// Why the SHT4x's readings are not believed, if they are not: the room
    /// unit's `sensor_wrong`. No room temperature or humidity is measured
    /// meanwhile, though the sensor is present and healthy.
    pub const fn doubt(&self) -> Option<Doubt> {
        self.watch.doubt()
    }

    /// The `sensor_flags` register: the present and healthy bits of each
    /// sensor.
    pub fn flags(&self) -> u16 {
        Sensor::ALL.into_iter().fold(0, |flags, s| {
            let (present, healthy) = s.flags();
            let slot = self.slots[index(s)];
            let present = if slot.presence == Presence::Present { present } else { 0 };
            let healthy = if slot.presence == Presence::Present && slot.healthy { healthy } else { 0 };
            flags | present | healthy
        })
    }

    /// Whether `sensor` has answered since start-up.
    pub fn present(&self, sensor: Sensor) -> bool {
        self.slots[index(sensor)].presence == Presence::Present
    }

    /// Whether a fitted sensor is failing: the room unit's `sensor_fault`.
    pub fn fault(&self) -> bool {
        self.slots.iter().any(|s| s.presence == Presence::Present && !s.healthy)
    }

    /// Whether start-up has decided about every sensor.
    pub fn probed(&self) -> bool {
        self.slots.iter().all(|s| !matches!(s.presence, Presence::Probing(_)))
    }

    const fn due_of(&self, sensor: Sensor) -> u64 {
        match sensor {
            Sensor::Sht4x => self.sht.due_ms,
            Sensor::Scd4x => self.scd.due_ms,
            Sensor::Sgp41 => self.sgp.due_ms,
            Sensor::Bmp390 => self.bmp.due_ms,
            Sensor::Apds9960 => self.apds.due_ms,
        }
    }

    const fn restart(&mut self, sensor: Sensor, due_ms: u64) {
        match sensor {
            Sensor::Sht4x => self.sht.restart(due_ms),
            Sensor::Scd4x => self.scd.restart(due_ms),
            Sensor::Sgp41 => self.sgp.restart(due_ms),
            Sensor::Bmp390 => self.bmp.restart(due_ms),
            Sensor::Apds9960 => self.apds.restart(due_ms),
        }
    }

    /// The room's temperature and humidity, while their sensor works and is
    /// believed.
    fn air(&self) -> Option<sht4x::Reading> {
        self.value(Sensor::Sht4x, self.sht.reading()).filter(|_| self.doubt().is_none())
    }

    /// `value` while `sensor` is present and healthy.
    fn value<T>(&self, sensor: Sensor, value: Option<T>) -> Option<T> {
        let slot = self.slots[index(sensor)];
        value.filter(|_| slot.presence == Presence::Present && slot.healthy)
    }
}

/// Where `sensor` sits in [`Sensor::ALL`].
const fn index(sensor: Sensor) -> usize {
    match sensor {
        Sensor::Sht4x => 0,
        Sensor::Bmp390 => 1,
        Sensor::Apds9960 => 2,
        Sensor::Sgp41 => 3,
        Sensor::Scd4x => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sensirion::{word, words};
    use crate::{Op, bmp390};

    /// Ticks for 20.63 °C and 40.88 %RH, so the SGP41's compensation differs
    /// from its defaults.
    const AIR_TICKS: [u16; 2] = [0x6000, 0x6000];
    const AIR: sht4x::Reading = sht4x::Reading { temp: 2_063, humidity: 4_088 };
    /// Calibration giving 100025 Pa for a raw pressure of 0 and the raw
    /// temperature below (see `bmp390`'s tests).
    const RAW_TEMP: u32 = 25_600 + 25 * 65_536;

    /// The sensors on a bus, answering as the real ones do.
    struct Bus {
        /// The addresses that answer.
        fitted: Vec<u8>,
        /// The addresses that answer, but whose replies arrive damaged.
        damaged: Vec<u8>,
        /// Whether the SCD4x lost its power and waits to be started.
        scd_idle: bool,
        /// What the SHT4x measures, in ticks.
        air: [u16; 2],
        /// The last command written to each Sensirion sensor, which decides
        /// what its next read returns.
        last: Vec<(u8, Vec<u8>)>,
        /// What the SCD4x was told the pressure is, hPa.
        pressures: Vec<u16>,
        /// The compensation the SGP41 got, humidity and temperature ticks.
        compensation: Vec<[u16; 2]>,
    }

    impl Bus {
        fn with(fitted: &[u8]) -> Bus {
            Bus {
                fitted: fitted.to_vec(),
                damaged: Vec::new(),
                scd_idle: false,
                air: AIR_TICKS,
                last: Vec::new(),
                pressures: Vec::new(),
                compensation: Vec::new(),
            }
        }

        fn all() -> Bus {
            Bus::with(&[sht4x::ADDRESS, scd4x::ADDRESS, sgp41::ADDRESS, bmp390::ADDRESS, apds9960::ADDRESS])
        }

        fn last(&self, address: u8) -> &[u8] {
            self.last.iter().rev().find(|(a, _)| *a == address).map_or(&[], |(_, c)| c)
        }

        fn transact(&mut self, t: &Transaction) -> Option<Vec<u8>> {
            let mut reply = self.answer(t)?;
            if self.damaged.contains(&t.address)
                && let Some(byte) = reply.first_mut()
            {
                *byte ^= 0xFF;
            }
            Some(reply)
        }

        fn answer(&mut self, t: &Transaction) -> Option<Vec<u8>> {
            if !self.fitted.contains(&t.address) {
                return None;
            }
            let bytes = t.bytes();
            match t.op {
                Op::Write => {
                    if t.address == scd4x::ADDRESS && bytes[..2] == [0xE0, 0x00] {
                        self.pressures.push(words::<1>(&bytes[2..]).unwrap()[0]);
                    }
                    if t.address == scd4x::ADDRESS && bytes == [0x21, 0xAC] {
                        self.scd_idle = false;
                    }
                    if t.address == sgp41::ADDRESS {
                        self.compensation.push(words(&bytes[2..]).unwrap());
                    }
                    self.last.push((t.address, bytes.to_vec()));
                    Some(Vec::new())
                }
                Op::Read(_) => Some(match (t.address, self.last(t.address)) {
                    (sht4x::ADDRESS, [0xFD]) => self.air.iter().flat_map(|&w| word(w)).collect(),
                    (scd4x::ADDRESS, [0xE4, 0xB8]) => word(if self.scd_idle { 0x8000 } else { 0x8006 }).to_vec(),
                    (scd4x::ADDRESS, [0xEC, 0x05]) => [612, 0x6667, 0x5EB9].iter().flat_map(|&w| word(w)).collect(),
                    (sgp41::ADDRESS, [0x26, 0x12, ..]) => word(30_000).to_vec(),
                    (sgp41::ADDRESS, [0x26, 0x19, ..]) => [30_000, 16_000].iter().flat_map(|&w| word(w)).collect(),
                    (address, command) => panic!("a read from {address:#04x} after {command:02x?}"),
                }),
                Op::WriteRead(_) => Some(match (bytes, t.address) {
                    ([0x00], _) => vec![bmp390::CHIP_ID],
                    ([0x31], _) => {
                        let mut r = vec![0u8; 21];
                        r[0..2].copy_from_slice(&100u16.to_le_bytes());
                        r[2..4].copy_from_slice(&16_384u16.to_le_bytes());
                        r[5..7].copy_from_slice(&16_384u16.to_le_bytes());
                        r[7..9].copy_from_slice(&16_384u16.to_le_bytes());
                        r[11..13].copy_from_slice(&12_500u16.to_le_bytes());
                        r[13..15].copy_from_slice(&64u16.to_le_bytes());
                        r
                    }
                    ([0x03], _) => {
                        let [t0, t1, t2, _] = RAW_TEMP.to_le_bytes();
                        vec![0x70, 0, 0, 0, t0, t1, t2]
                    }
                    ([0x92], apds9960::ADDRESS) => vec![0xAB],
                    ([0x93], apds9960::ADDRESS) => [1_000u16, 300, 400, 300].iter().fold(vec![1], |mut v, c| {
                        v.extend(c.to_le_bytes());
                        v
                    }),
                    (register, address) => panic!("a register read {register:02x?} from {address:#04x}"),
                }),
            }
        }
    }

    /// Performs every transaction due up to `until_ms`, as the platform
    /// would, and gives the events.
    fn run(sensors: &mut Sensors, bus: &mut Bus, until_ms: u64) -> Vec<Event> {
        let mut events = Vec::new();
        loop {
            let due = sensors.due_ms();
            if due > until_ms {
                return events;
            }
            let t = sensors.next(due).expect("a transaction is due");
            assert_eq!(sensors.next(due), None, "one at a time");
            let reply = bus.transact(&t);
            if let Some(reply) = &reply {
                assert_eq!(reply.len(), t.read_len());
            }
            events.extend(sensors.done(due, reply.as_deref()));
        }
    }

    #[test]
    fn the_order_is_alls() {
        assert!(Sensor::ALL.iter().enumerate().all(|(i, &s)| index(s) == i));
    }

    #[test]
    fn every_sensor_is_found_and_measures() {
        let mut sensors = Sensors::new(0);
        let mut bus = Bus::all();
        assert_eq!(sensors.due_ms(), START_MS);
        // Ten minutes: the VOC index starts near 0 after its 45 s blackout
        // and settles at 100 within a few minutes, as Sensirion's does.
        let events = run(&mut sensors, &mut bus, 600_000);
        assert_eq!(events, Sensor::ALL.map(Event::Found));
        assert_eq!(
            sensors.measurements(),
            Measurements {
                temp_air: Some(AIR.temp),
                humidity: Some(AIR.humidity),
                pressure: Some(100_025),
                co2: Some(612),
                voc_index: Some(100),
                nox_index: Some(1),
                illuminance: Some(116),
            }
        );
        assert_eq!(sensors.flags(), 0x1F1F, "all present, all healthy");
        assert!(sensors.probed() && !sensors.fault());
        assert_eq!(bus.pressures, [1_000], "the BMP390's pressure, passed on once");
        let defaults = sgp41::compensation(sht4x::Reading { temp: 2_500, humidity: 5_000 });
        assert_eq!(bus.compensation[..10], [defaults; 10], "conditioning with the defaults");
        assert!(bus.compensation[10..].iter().all(|&c| c == sgp41::compensation(AIR)), "then the SHT4x's air");
    }

    #[test]
    fn a_bus_with_nothing_on_it_is_asked_once_a_minute() {
        let mut sensors = Sensors::new(0);
        let events = run(&mut sensors, &mut Bus::with(&[]), 60_000);
        assert_eq!(events, Sensor::ALL.map(|s| Event::Missing(s, Fault::Bus)));
        assert!((60_000..=65_000).contains(&sensors.due_ms()), "a minute after it gave up: {}", sensors.due_ms());
        assert_eq!(sensors.measurements(), Measurements::default());
        assert_eq!(sensors.flags(), 0);
        assert!(sensors.probed() && !sensors.fault());
    }

    #[test]
    fn the_reduced_variant_runs_without_co2_and_voc() {
        let mut sensors = Sensors::new(0);
        let mut bus = Bus::with(&[sht4x::ADDRESS, bmp390::ADDRESS, apds9960::ADDRESS]);
        let events = run(&mut sensors, &mut bus, 60_000);
        assert!(events.contains(&Event::Missing(Sensor::Scd4x, Fault::Bus)));
        assert!(events.contains(&Event::Missing(Sensor::Sgp41, Fault::Bus)));
        let m = sensors.measurements();
        assert_eq!((m.co2, m.voc_index, m.nox_index), (None, None, None));
        assert_eq!(m.temp_air, Some(AIR.temp));
        assert_eq!(sensors.flags(), 0x1919);
    }

    #[test]
    fn a_sensor_missing_at_start_up_is_found_once_it_answers() {
        for address in [sht4x::ADDRESS, scd4x::ADDRESS, sgp41::ADDRESS, bmp390::ADDRESS, bmp390::ADDRESS_ALT] {
            let mut sensors = Sensors::new(0);
            let mut bus = Bus::all();
            bus.fitted.retain(|&a| a != address && (address != bmp390::ADDRESS_ALT || a != bmp390::ADDRESS));
            let events = run(&mut sensors, &mut bus, 600_000);
            let missing = events.iter().filter(|e| matches!(e, Event::Missing(..))).count();
            assert_eq!(missing, 1, "said once, though it is looked for again: {events:?}");
            assert!(sensors.probed() && !sensors.fault(), "not fitted is no fault");

            bus.fitted.push(address);
            let events = run(&mut sensors, &mut bus, 730_000);
            assert!(matches!(events[..], [Event::Found(_)]), "{events:?}");
            assert_eq!(sensors.flags(), 0x1F1F, "every sensor present and healthy");
        }
    }

    #[test]
    fn the_bmp390_is_found_at_its_other_address() {
        let mut sensors = Sensors::new(0);
        let mut bus = Bus::with(&[bmp390::ADDRESS_ALT]);
        let events = run(&mut sensors, &mut bus, 10_000);
        assert!(events.contains(&Event::Found(Sensor::Bmp390)));
        assert_eq!(sensors.measurements().pressure, Some(100_025));
    }

    #[test]
    fn a_failing_sensor_is_reported_once_and_recovers() {
        let mut sensors = Sensors::new(0);
        let mut bus = Bus::all();
        run(&mut sensors, &mut bus, 20_000);

        bus.fitted.retain(|&a| a != sht4x::ADDRESS);
        let events = run(&mut sensors, &mut bus, 25_000);
        assert_eq!(events, [Event::Failed(Sensor::Sht4x, Fault::Bus)], "once, though it is retried");
        assert_eq!(sensors.measurements().temp_air, None);
        assert!(sensors.fault());
        assert_eq!(sensors.flags() & 0x0101, 0x0001, "present, not healthy");
        let defaults = sgp41::compensation(sht4x::Reading { temp: 2_500, humidity: 5_000 });
        assert_eq!(bus.compensation.last(), Some(&defaults), "the SGP41 falls back to the defaults");

        bus.fitted.push(sht4x::ADDRESS);
        let events = run(&mut sensors, &mut bus, 30_000);
        assert_eq!(events, [Event::Recovered(Sensor::Sht4x)]);
        assert_eq!(sensors.measurements().temp_air, Some(AIR.temp));
        assert!(!sensors.fault());
    }

    /// As [`run`], but also gives every temperature seen on the way, after
    /// each transaction: what the platform passes on.
    fn temperatures(sensors: &mut Sensors, bus: &mut Bus, until_ms: u64) -> Vec<Option<i16>> {
        let mut seen = Vec::new();
        while sensors.due_ms() <= until_ms {
            let due = sensors.due_ms();
            let t = sensors.next(due).expect("a transaction is due");
            let reply = bus.transact(&t);
            sensors.done(due, reply.as_deref());
            seen.push(sensors.measurements().temp_air);
        }
        seen
    }

    #[test]
    fn a_sensor_that_answers_but_measures_nothing_stays_failed() {
        let mut sensors = Sensors::new(0);
        let mut bus = Bus::all();
        run(&mut sensors, &mut bus, 20_000);

        // It takes each command, and every reply fails its checksum: the
        // last good temperature must not come back between the two.
        bus.damaged.push(sht4x::ADDRESS);
        let mut failed = sensors;
        let events = run(&mut failed, &mut bus, 60_000);
        assert_eq!(events, [Event::Failed(Sensor::Sht4x, Fault::Crc)], "once, though it is retried");
        assert!(failed.fault());
        assert_eq!(failed.flags() & 0x0101, 0x0001, "present, not healthy");
        let seen = temperatures(&mut sensors, &mut bus, 60_000);
        let until = seen.iter().position(Option::is_none).expect("it fails");
        assert!(seen[until..].iter().all(Option::is_none), "no old temperature after the failure");

        bus.damaged.clear();
        let events = run(&mut sensors, &mut bus, 65_000);
        assert_eq!(events, [Event::Recovered(Sensor::Sht4x)]);
        assert_eq!(sensors.measurements().temp_air, Some(AIR.temp));
        assert!(!sensors.fault());
    }

    #[test]
    fn a_wrong_thermometer_is_not_believed_and_the_rest_goes_on() {
        const HOUR: u64 = 3_600_000;
        let mut sensors = Sensors::new(0);
        let mut bus = Bus::all();
        // 20.63 °C, where the BMP390 and the SCD4x read 25 °C.
        assert_eq!(run(&mut sensors, &mut bus, HOUR), Sensor::ALL.map(Event::Found));
        assert_eq!(sensors.measurements().temp_air, Some(AIR.temp));
        let events = run(&mut sensors, &mut bus, HOUR + 5_000);
        assert_eq!(events, [Event::Doubted(Doubt::Apart)]);
        let m = sensors.measurements();
        assert_eq!((m.temp_air, m.humidity), (None, None));
        assert_eq!((m.pressure, m.co2), (Some(100_025), Some(612)));
        assert_eq!((sensors.flags(), sensors.fault()), (0x1F1F, false), "it answers: wrong is not failing");
        let read = Thermometers { sht4x: Some(AIR.temp), bmp390: Some(2_500), scd4x: Some(2_500) };
        assert_eq!(sensors.thermometers(), read, "what it reads is still told, for the log");
        let defaults = sgp41::compensation(sht4x::Reading { temp: 2_500, humidity: 5_000 });
        assert_eq!(bus.compensation.last(), Some(&defaults), "the SGP41 does not go by it either");

        // It fails, and is no more right for working again.
        bus.fitted.retain(|&a| a != sht4x::ADDRESS);
        assert_eq!(run(&mut sensors, &mut bus, HOUR + 10_000), [Event::Failed(Sensor::Sht4x, Fault::Bus)]);
        bus.fitted.push(sht4x::ADDRESS);
        assert_eq!(run(&mut sensors, &mut bus, HOUR + 20_000), [Event::Recovered(Sensor::Sht4x)]);
        assert_eq!(sensors.measurements().temp_air, None);

        // 24.8 °C: another one put in its place.
        bus.air[0] = 26_139;
        assert_eq!(run(&mut sensors, &mut bus, HOUR + 25_000), [Event::Believed]);
        assert_eq!(sensors.measurements().temp_air, Some(2_480));
        // Beside the others, and always the same: a real one has noise.
        let events = run(&mut sensors, &mut bus, 26 * HOUR);
        assert_eq!(events, [Event::Doubted(Doubt::Stuck)]);
    }

    #[test]
    fn an_scd4x_that_lost_its_power_fails_and_is_started_again() {
        let mut sensors = Sensors::new(0);
        let mut bus = Bus::all();
        run(&mut sensors, &mut bus, 60_000);
        assert_eq!(sensors.measurements().co2, Some(612));

        // A brown-out: it answers again, idle, with no measurement ready.
        bus.scd_idle = true;
        let events = run(&mut sensors, &mut bus, 200_000);
        assert_eq!(events, [Event::Failed(Sensor::Scd4x, Fault::NotReady), Event::Recovered(Sensor::Scd4x)]);
        assert_eq!(sensors.measurements().co2, Some(612), "measuring again");
    }
}
