//! The simulated room unit: the shared `RoomUnit` model, a simulated room,
//! NVM with the firmware's debounce, fault injection, and the console.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use heatbus_control::setpoint::Limit;
use heatbus_node::errors::Condition;
use heatbus_node::room_unit::{Config, Persistent, RoomUnit};
use heatbus_protocol::pdu::Request;
use heatbus_protocol::rtu::{Adu, FrameError, MAX_ADU, timing};
use heatbus_protocol::slave::{Served, serve};
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::{Board, Command};
use heatbus_registers::room_unit as ru;

use crate::env::{Environment, SENSORS, SensorState};

/// Flash is written this long after the last change (§12.3).
pub const PERSIST_DEBOUNCE: Duration = Duration::from_secs(5);

const CONFIG: Config = Config {
    fw_version: heatbus_node::fw_version(env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR")),
    commands: &[Command::Reboot, Command::Co2Recalibrate],
    board: Board::Pico2,
};

/// The firmware version the simulated devices run.
pub const FW_VERSION: u16 = CONFIG.fw_version;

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
    /// The reply's length in the output buffer; `None` sends nothing.
    pub len: Option<usize>,
    /// How long to wait before sending it.
    pub delay: Duration,
    /// A line for the log, if the transaction is logged.
    pub log: Option<String>,
}

/// A simulated room unit: the model, its room, NVM, and injected faults.
pub struct Sim {
    /// The unit id it answers to.
    pub unit_id: u8,
    /// The firmware's model.
    pub ru: RoomUnit,
    /// The simulated room.
    pub env: Environment,
    /// Faults to inject into the next replies.
    pub faults: Faults,
    nvm: Persistent,
    persist_due: Option<Duration>,
    /// When it was made, and the time its house gives in place of the PC's
    /// since then ([`Sim::tick_at`]).
    made: Instant,
    given: Option<Duration>,
    /// When it last booted, on that clock.
    boot: Duration,
    /// Whether every transaction is logged.
    pub verbose: bool,
}

impl Sim {
    /// The unit restarts running `fw_version`, as after an update, with
    /// what it kept in NVM.
    pub fn restart_as(&mut self, fw_version: u16) {
        self.ru = RoomUnit::new(Config { fw_version, ..CONFIG }, self.nvm);
        self.boot = self.now();
    }

    /// Freshly booted from the spec's defaults, answering to `unit_id`;
    /// `seed` starts the room's noise.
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
            made: Instant::now(),
            given: None,
            boot: Duration::ZERO,
            verbose: true,
        };
        sim.tick();
        sim
    }

    /// The time its boots and its debounce are counted on.
    fn now(&self) -> Duration {
        self.given.unwrap_or_else(|| self.made.elapsed())
    }

    /// Time since the last boot.
    pub fn uptime(&self) -> Duration {
        self.now().saturating_sub(self.boot)
    }

    /// [`Sim::tick`], `now` after the unit was made: for a house whose time
    /// runs faster than the PC's.
    pub fn tick_at(&mut self, now: Duration) -> Vec<String> {
        self.given = Some(now);
        self.tick()
    }

    /// Once a second: clock, sensors, NVM debounce. Returns log lines.
    pub fn tick(&mut self) -> Vec<String> {
        let mut log = Vec::new();
        let up = self.uptime();
        self.ru.advance(u32::try_from(up.as_secs()).unwrap_or(u32::MAX));
        let readings = self.env.sample(up.as_secs_f64());
        self.ru.set_sensor_flags(self.env.sensor_flags());
        self.ru.set_condition(Condition::SensorWrong, self.env.wrong());
        self.ru.update_readings(readings);
        if self.ru.take_persist_request() {
            self.persist_due = Some(self.now() + PERSIST_DEBOUNCE);
        }
        if self.persist_due.is_some_and(|t| self.now() >= t) {
            self.flush_nvm();
            log.push("NVM written".into());
        }
        log
    }

    const fn flush_nvm(&mut self) {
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
                self.boot = self.now();
                self.tick();
                Some("rebooted (cmd)".into())
            }
            Command::Co2Recalibrate => Some("CO₂ recalibration requested (simulated: nothing to do)".into()),
            other => Some(format!("command {} not simulated", other.name())),
        }
    }

    /// A malformed frame arrived.
    pub fn bus_error(&mut self, error: FrameError) -> Option<String> {
        self.ru.bus_error();
        self.verbose.then(|| format!("bus error: {error}"))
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
                    #[expect(clippy::cast_possible_truncation, reason = "a float cast saturates; the model clamps")]
                    let a = self.ru.apply_local(DeciCelsius((c * 10.0).round() as i16));
                    let limit = match a.limit {
                        Some(Limit::Min) => " MIN",
                        Some(Limit::Max) => " MAX",
                        None => "",
                    };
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
                    "wrong" if i == 0 => SensorState::Wrong,
                    _ => return "usage: sensor <name> ok|fail|off, or sensor sht4x wrong".into(),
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
            ["drop" | "corrupt" | "delay", _] => match words[1].parse::<u32>() {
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
                self.boot = self.now();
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
        for reg in [
            &ru::UPTIME,
            &ru::SETPOINT_EFFECTIVE,
            &ru::SETPOINT_BASELINE,
            &ru::SETPOINT_OVERRIDE,
            &ru::HOLD_REMAINING,
            &ru::SETPOINT_MIN,
            &ru::SETPOINT_MAX,
            &ru::WALL_MIN,
            &ru::WALL_MAX,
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
            let words = [reg.addr, reg.addr + 1].map(|addr| img.word(addr).unwrap_or(0));
            if let Some(bits) = reg.bits_from_words(&words) {
                let _ = writeln!(s, "  {:<20} {}", reg.name, reg.display(bits));
            }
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
        Ok(Request::WriteSingle { addr, value }) => describe_write(&mut s, addr, [value]),
        Ok(Request::WriteMultiple { start, values }) => describe_write(&mut s, start, values.iter()),
        Err(_) => {
            let _ = write!(s, "function {:#04x}", served.function);
        }
    }
    if adu.unit == 0 {
        s.push_str(" (broadcast)");
    }
    match served.exception {
        Some(e) => _ = write!(s, " → {e}"),
        None => s.push_str(" → ok"),
    }
    s
}

/// `write` and each value written from `start`, by name where the map has
/// a one-word register there.
fn describe_write(s: &mut String, start: u16, values: impl IntoIterator<Item = u16>) {
    s.push_str("write");
    for (addr, v) in (start..=u16::MAX).zip(values) {
        match ru::BLOCK.at(addr).filter(|r| r.words() == 1) {
            Some(r) => _ = write!(s, " {}={}", r.name, r.display(u32::from(v))),
            None => _ = write!(s, " {addr:#06x}={v}"),
        }
    }
}

const HELP: &str = "
status                       registers at a glance
knob <°C>                    turn the knob and confirm (policy and holds apply)
temp|rh|co2 <value>|auto     pin a measurement, or let it drift again
sensor <name> ok|fail|off    sht4x, scd4x, sgp4x, bmp390, apds9960
sensor sht4x wrong           it answers and is not believed (ok ends it)
fault nvm|supply on|off      raise or clear a condition
drop <n>                     swallow the next n replies
corrupt <n>                  break the CRC of the next n replies
delay <ms>                   turnaround before each reply (default t3.5 ≈ 4 ms)
reboot                       power-cycle (unsaved NVM changes are lost)
quiet | verbose              stop / resume logging transactions
quit
";
