//! The simulated room unit: the shared `RoomUnit` model, a simulated room,
//! NVM with the firmware's debounce, fault injection, and the console.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use heatbus_node::room_unit::{Condition, Config, Persistent, RoomUnit};
use heatbus_protocol::pdu::Request;
use heatbus_protocol::rtu::{Adu, MAX_ADU, timing};
use heatbus_protocol::slave::{Served, serve};
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::Command;
use heatbus_registers::room_unit as ru;

use crate::env::{Environment, SENSORS, SensorState};

/// Flash is written this long after the last change (§12.3).
pub const PERSIST_DEBOUNCE: Duration = Duration::from_secs(5);

const CONFIG: Config = Config {
    fw_version: heatbus_node::fw_version(env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR")),
    commands: &[Command::Reboot, Command::Co2Recalibrate],
};

/// Injected bus faults.
#[derive(Clone, Copy, Debug)]
pub struct Faults {
    /// Swallow this many replies.
    pub drop: u32,
    /// Send this many replies with a broken CRC.
    pub corrupt: u32,
    /// Turnaround before replying.
    pub delay: Duration,
}

/// What to do with a received frame.
pub struct Reply {
    pub len: Option<usize>,
    pub delay: Duration,
    pub log: Option<String>,
}

pub struct Sim {
    pub unit_id: u8,
    pub ru: RoomUnit,
    pub env: Environment,
    pub faults: Faults,
    nvm: Persistent,
    persist_due: Option<Instant>,
    boot: Instant,
    pub verbose: bool,
}

impl Sim {
    pub fn new(unit_id: u8, seed: u64) -> Sim {
        let mut sim = Sim {
            unit_id,
            ru: RoomUnit::new(CONFIG, Persistent::DEFAULT),
            env: Environment::new(seed),
            faults: Faults {
                drop: 0,
                corrupt: 0,
                delay: Duration::from_micros(u64::from(timing::t35_us(9600, timing::BITS_8N1))),
            },
            nvm: Persistent::DEFAULT,
            persist_due: None,
            boot: Instant::now(),
            verbose: true,
        };
        sim.tick();
        sim
    }

    pub fn uptime(&self) -> Duration {
        self.boot.elapsed()
    }

    /// Once a second: clock, sensors, NVM debounce. Returns log lines.
    pub fn tick(&mut self) -> Vec<String> {
        let mut log = Vec::new();
        let up = self.uptime();
        self.ru.advance(up.as_secs() as u32);
        let readings = self.env.sample(up.as_secs_f64());
        self.ru.set_sensor_flags(self.env.sensor_flags());
        self.ru.update_readings(readings);
        if self.ru.take_persist_request() {
            self.persist_due = Some(Instant::now() + PERSIST_DEBOUNCE);
        }
        if self.persist_due.is_some_and(|t| Instant::now() >= t) {
            self.flush_nvm();
            log.push("NVM written".into());
        }
        log
    }

    fn flush_nvm(&mut self) {
        self.nvm = self.ru.persistent();
        self.persist_due = None;
    }

    /// Serve one frame; the reply (if any) is in `out`.
    pub fn handle(&mut self, adu: Adu<'_>, out: &mut [u8; MAX_ADU]) -> Reply {
        let served = serve(self.unit_id, adu, &mut self.ru, out);
        if !served.ignored {
            self.ru.heard();
        }
        let mut len = served.reply;
        let mut note = "";
        if let Some(n) = len {
            if self.faults.drop > 0 {
                self.faults.drop -= 1;
                len = None;
                note = " [reply dropped]";
            } else if self.faults.corrupt > 0 {
                self.faults.corrupt -= 1;
                out[n - 1] ^= 0xFF;
                note = " [reply corrupted]";
            }
        }
        let log = (self.verbose && !served.ignored).then(|| describe(&served, adu) + note);
        Reply { len, delay: self.faults.delay, log }
    }

    /// Run a command written over the bus, after its reply has gone out.
    pub fn after_reply(&mut self) -> Option<String> {
        match self.ru.take_command()? {
            Command::Reboot => {
                // A commanded reboot is graceful: pending NVM is written first.
                self.flush_nvm();
                self.ru = RoomUnit::new(CONFIG, self.nvm);
                self.boot = Instant::now();
                self.tick();
                Some("rebooted (cmd)".into())
            }
            Command::Co2Recalibrate => Some("CO₂ recalibration requested (simulated: nothing to do)".into()),
            other => Some(format!("command {} not simulated", other.name())),
        }
    }

    /// A malformed frame arrived.
    pub fn bus_error(&mut self, what: &str) -> Option<String> {
        self.ru.bus_error();
        self.verbose.then(|| format!("bus error: {what}"))
    }

    /// One console line; returns the answer.
    pub fn console(&mut self, line: &str) -> String {
        let words: Vec<&str> = line.split_whitespace().collect();
        let num = |i: usize| words.get(i).and_then(|w| w.parse::<f64>().ok());
        match words.as_slice() {
            [] => String::new(),
            ["help"] => HELP.trim().into(),
            ["status"] => self.status(),
            ["knob", _] => match num(1) {
                Some(c) => {
                    let a = self.ru.apply_local(DeciCelsius((c * 10.0).round() as i16));
                    let limit = a.limit.map(|l| format!(" {l:?}").to_uppercase()).unwrap_or_default();
                    let kind = if a.hold { "hold" } else { "baseline" };
                    format!("{kind} {}{limit}", a.value)
                }
                None => "usage: knob <°C>".into(),
            },
            ["temp" | "rh" | "co2", "auto"] => {
                match words[0] {
                    "temp" => self.env.temp = None,
                    "rh" => self.env.rh = None,
                    _ => self.env.co2 = None,
                }
                format!("{} follows the simulation", words[0])
            }
            ["temp" | "rh" | "co2", _] => match num(1) {
                Some(v) => {
                    match words[0] {
                        "temp" => self.env.temp = Some(v),
                        "rh" => self.env.rh = Some(v),
                        _ => self.env.co2 = Some(v),
                    }
                    self.tick();
                    format!("{} pinned at {v}", words[0])
                }
                None => format!("usage: {} <value>|auto", words[0]),
            },
            ["sensor", name, state] => {
                let Some(i) = self.env.sensor(name) else {
                    return format!("sensors: {}", SENSORS.map(|s| s.0).join(", "));
                };
                self.env.sensors[i] = match *state {
                    "ok" => SensorState::Ok,
                    "fail" => SensorState::Fail,
                    "off" => SensorState::Off,
                    _ => return "usage: sensor <name> ok|fail|off".into(),
                };
                self.tick();
                format!("{name} {state}")
            }
            ["fault", which, onoff @ ("on" | "off")] => {
                let c = match *which {
                    "nvm" => Condition::NvmFault,
                    "supply" => Condition::SupplyLow,
                    _ => return "usage: fault nvm|supply on|off".into(),
                };
                self.ru.set_condition(c, *onoff == "on");
                format!("{which} fault {onoff}")
            }
            ["drop", _] | ["corrupt", _] | ["delay", _] => match words[1].parse::<u32>() {
                Ok(n) => {
                    match words[0] {
                        "drop" => self.faults.drop = n,
                        "corrupt" => self.faults.corrupt = n,
                        _ => self.faults.delay = Duration::from_millis(u64::from(n)),
                    }
                    format!("{} {n}", words[0])
                }
                Err(_) => format!("usage: {} <n>", words[0]),
            },
            ["reboot"] => {
                // A power cut: whatever was not yet persisted is lost.
                self.ru = RoomUnit::new(CONFIG, self.nvm);
                self.persist_due = None;
                self.boot = Instant::now();
                self.tick();
                "power-cycled".into()
            }
            ["quiet"] => {
                self.verbose = false;
                "transactions not logged".into()
            }
            ["verbose"] => {
                self.verbose = true;
                "transactions logged".into()
            }
            _ => "unknown command; try `help`".into(),
        }
    }

    fn status(&self) -> String {
        let img = self.ru.image();
        let mut s = String::new();
        let show = |s: &mut String, reg: &heatbus_registers::Reg| {
            let bits =
                reg.bits_from_words(&[img.word(reg.addr).unwrap(), img.word(reg.addr + 1).unwrap_or(0)]).unwrap();
            let _ = writeln!(s, "  {:<20} {}", reg.name, reg.display(bits));
        };
        for reg in [
            &ru::UPTIME,
            &ru::SETPOINT_EFFECTIVE,
            &ru::SETPOINT_BASELINE,
            &ru::SETPOINT_OVERRIDE,
            &ru::OVERRIDE_REMAINING,
            &ru::SETPOINT_MIN,
            &ru::SETPOINT_MAX,
            &ru::OVERRIDE_DURATION,
            &ru::MODE,
            &ru::TEMP_AIR,
            &ru::HUMIDITY,
            &ru::CO2,
            &ru::PRESSURE,
            &ru::CHANGE_COUNTER,
            &ru::SENSOR_FLAGS,
            &ru::ERROR_FLAGS,
            &ru::ERROR_COUNT,
        ] {
            show(&mut s, reg);
        }
        let _ = write!(
            s,
            "  faults: drop {}, corrupt {}, delay {:?}",
            self.faults.drop, self.faults.corrupt, self.faults.delay
        );
        s
    }
}

/// One line per transaction: what was asked and how it ended.
fn describe(served: &Served, adu: Adu<'_>) -> String {
    let mut s = String::new();
    match Request::decode(adu.pdu) {
        Ok(Request::ReadHolding { start, count }) => {
            let _ = write!(s, "read  {start:#06x}+{count}");
        }
        Ok(req @ (Request::WriteSingle { .. } | Request::WriteMultiple { .. })) => {
            let (start, _) = req.span();
            let values: Vec<u16> = match req {
                Request::WriteSingle { value, .. } => vec![value],
                Request::WriteMultiple { values, .. } => values.iter().collect(),
                Request::ReadHolding { .. } => unreachable!(),
            };
            s.push_str("write");
            for (i, v) in values.iter().enumerate() {
                let addr = start.wrapping_add(i as u16);
                match ru::BLOCK.at(addr).filter(|r| r.words() == 1) {
                    Some(r) => _ = write!(s, " {}={}", r.name, r.display(u32::from(*v))),
                    None => _ = write!(s, " {addr:#06x}={v}"),
                }
            }
        }
        Err(_) => {
            let _ = write!(s, "function {:#04x}", served.function);
        }
    }
    if adu.unit == 0 {
        s.push_str(" (broadcast)");
    }
    match served.exception {
        Some(e) => _ = write!(s, " → exception {:02} {e:?}", e.code()),
        None => s.push_str(" → ok"),
    }
    s
}

const HELP: &str = "
status                       registers at a glance
knob <°C>                    turn the knob and confirm (policy and holds apply)
temp|rh|co2 <value>|auto     pin a measurement, or let it drift again
sensor <name> ok|fail|off    sht4x, scd4x, sgp4x, bmp390, apds9960
fault nvm|supply on|off      raise or clear a condition
drop <n>                     swallow the next n replies
corrupt <n>                  break the CRC of the next n replies
delay <ms>                   turnaround before each reply (default t3.5 ≈ 4 ms)
reboot                       power-cycle (unsaved NVM changes are lost)
quiet | verbose              stop / resume logging transactions
quit
";
