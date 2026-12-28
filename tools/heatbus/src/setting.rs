//! The settings a person changes, by friendly names: a zone's and the
//! house's, each a register of the coordinator's map (§5.7) shown and
//! written in human terms (`21.5 °C`, `2h`, `on`, `english`), and
//! `default` to reset one to the firmware's default.

use std::fmt::Write as _;

use anyhow::{Result, anyhow, bail, ensure};
use heatbus_node::board::UNIT_SETTINGS;
use heatbus_node::config::{CHANNELS, Zone};
use heatbus_registers::{Kind, Reg, coordinator as co, room_unit as ru};

/// How a setting's value reads and is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// A temperature, in the register's tenths: `21.5 °C`.
    Temperature,
    /// A temperature that limits another only where it is set: `18.0 °C`;
    /// 0 as `none`.
    Bound,
    /// A temperature difference: `5.0 K`.
    Difference,
    /// Seconds, as `2h`, `1h30m`, `45m`; 0 as `forever`.
    Duration,
    /// 0 or 1, as `off` and `on`.
    Switch,
    /// A value of the register's enum, by its name.
    Choice,
    /// Minutes east of UTC, as `+01:00`.
    Offset,
    /// Minutes after midnight, as `02:00`.
    TimeOfDay,
    /// Minutes, as `60 min`.
    Minutes,
    /// A day as a POSIX rule, month × 100 + week × 10 + weekday, as `M3.5.0`.
    Rule,
    /// A length in the register's tenths of a metre: `42.5 m`.
    Metres,
    /// A share: `30 %`.
    Percent,
    /// What is added to a sensor's readings, the register's value with
    /// `decimals` in `unit`: `-0.35 °C`.
    Added {
        /// The unit.
        unit: &'static str,
        /// How many digits of the value come after the point.
        decimals: u8,
    },
}

/// A setting a person changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setting {
    /// Its friendly name.
    pub key: &'static str,
    /// The register it is.
    pub reg: &'static Reg,
    /// How its value reads.
    pub shape: Shape,
    /// What it does, for `--help` and the listings.
    pub about: &'static str,
}

/// A zone's settings, as `heatbus_node::config` has them: `Zone::SETTINGS`,
/// then what opens and closes its loops, `Zone::DRIVE`.
pub const ZONE: [Setting; 11] = [
    Setting {
        key: "min",
        reg: &co::SETPOINT_MIN,
        shape: Shape::Temperature,
        about: "the lowest setpoint, from the wall or elsewhere",
    },
    Setting {
        key: "max",
        reg: &co::SETPOINT_MAX,
        shape: Shape::Temperature,
        about: "the highest setpoint, from the wall or elsewhere",
    },
    Setting {
        key: "hold",
        reg: &co::OVERRIDE_DURATION,
        shape: Shape::Duration,
        about: "what a change at the wall does: it stays (forever), or goes back after this long, or at the \
                week's next change where that is sooner",
    },
    Setting {
        key: "wall-min",
        reg: &co::WALL_MIN,
        shape: Shape::Bound,
        about: "the lowest setpoint the wall can set, where that is not `min`",
    },
    Setting {
        key: "wall-max",
        reg: &co::WALL_MAX,
        shape: Shape::Bound,
        about: "the highest setpoint the wall can set, where that is not `max`",
    },
    Setting {
        key: "guard",
        reg: &co::CONDENSATION_GUARD,
        shape: Shape::Switch,
        about: "the condensation guard: the floor kept above the dew point",
    },
    Setting {
        key: "margin",
        reg: &co::CONDENSATION_MARGIN,
        shape: Shape::Difference,
        about: "how far above the dew point the guard keeps the floor",
    },
    Setting {
        key: "setpoint",
        reg: &co::NORMAL_SETPOINT,
        shape: Shape::Temperature,
        about: "the zone's normal temperature, the first of its levels: what it keeps wherever its week names no other",
    },
    Setting {
        key: "guard-max",
        reg: &co::CONDENSATION_MAX,
        shape: Shape::Temperature,
        about: "how warm the guard may keep the room by itself; `max` is the hard limit and wins where lower",
    },
    Setting {
        key: "control",
        reg: &co::ZONE_CONTROL,
        shape: Shape::Choice,
        about: "what opens and closes the loops, for a zone with no room unit",
    },
    Setting {
        key: "share",
        reg: &co::ZONE_DUTY,
        shape: Shape::Percent,
        about: "how much of the time they are open on a duty cycle",
    },
];

/// The house's settings, in the order of its page (0x0040–0x004B); bit n
/// of `house_set` is the register at 0x0040 + n.
pub const HOUSE: [Setting; 12] = [
    Setting { key: "language", reg: &co::LANGUAGE, shape: Shape::Choice, about: "the words on the glass" },
    Setting { key: "clock", reg: &co::CLOCK_SHOW, shape: Shape::Choice, about: "what the top of the glass shows" },
    Setting { key: "time", reg: &co::TIME_FORMAT, shape: Shape::Choice, about: "how the time reads" },
    Setting { key: "date", reg: &co::DATE_FORMAT, shape: Shape::Choice, about: "how the date reads" },
    Setting { key: "accent", reg: &co::ACCENT, shape: Shape::Choice, about: "the glass's accent colour" },
    Setting {
        key: "utc-offset",
        reg: &co::TZ_OFFSET,
        shape: Shape::Offset,
        about: "the time zone's offset from UTC, outside summer time",
    },
    Setting { key: "summer-adds", reg: &co::DST_SAVE, shape: Shape::Minutes, about: "what summer time adds" },
    Setting { key: "summer-from", reg: &co::DST_START, shape: Shape::Rule, about: "the day summer time starts" },
    Setting {
        key: "summer-from-time",
        reg: &co::DST_START_TIME,
        shape: Shape::TimeOfDay,
        about: "when it starts, in standard time",
    },
    Setting { key: "summer-to", reg: &co::DST_END, shape: Shape::Rule, about: "the day summer time ends" },
    Setting {
        key: "summer-to-time",
        reg: &co::DST_END_TIME,
        shape: Shape::TimeOfDay,
        about: "when it ends, in summer time",
    },
    Setting {
        key: "actuators",
        reg: &co::ACTUATOR_TYPE,
        shape: Shape::Choice,
        about: "which way the actuators work, but for a zone's `nc` and `no` channels",
    },
];

/// The "not available" value of a 16-bit setting.
pub const NA_U16: u16 = heatbus_registers::na::U16;

/// The length of the loop on one of a zone's channels, beside its page's
/// settings (0x0128 and after); 0 while unknown.
const LENGTH: Setting =
    Setting { key: "lengths", reg: &co::ZONE_LENGTH_0, shape: Shape::Metres, about: "the length of a channel's loop" };

/// A board's minimum open pipe length (§10.6), set with `channels`.
pub const MIN_OPEN: Setting = Setting {
    key: "min-open",
    reg: &co::MIN_OPEN_LENGTH,
    shape: Shape::Metres,
    about: "the loops' length kept open on the board's manifold; 0 for none",
};

/// What a room unit adds to its sensors' readings, its own settings in the
/// order of its registers (`heatbus_node::board::UNIT_SETTINGS`).
pub const UNIT: [Setting; UNIT_SETTINGS.len()] = [
    Setting {
        key: "temperature",
        reg: &ru::CAL_TEMP_OFFSET,
        shape: Shape::Added { unit: "°C", decimals: 2 },
        about: "added to the thermometer's reading",
    },
    Setting {
        key: "humidity",
        reg: &ru::CAL_RH_OFFSET,
        shape: Shape::Added { unit: "%", decimals: 2 },
        about: "added to the humidity",
    },
    Setting {
        key: "co2",
        reg: &ru::CAL_CO2_OFFSET,
        shape: Shape::Added { unit: "ppm", decimals: 0 },
        about: "added to the CO₂",
    },
    // The register's Pa, as hPa.
    Setting {
        key: "pressure",
        reg: &ru::CAL_PRESSURE_OFFSET,
        shape: Shape::Added { unit: "hPa", decimals: 2 },
        about: "added to the air pressure",
    },
];

const _: () = {
    let mut i = 0;
    while i < UNIT.len() {
        assert!(UNIT[i].reg.addr == UNIT_SETTINGS[i].addr, "a unit's settings in the order of its registers");
        assert!(i == 0 || UNIT[i].reg.addr == UNIT[i - 1].reg.addr + 1, "which follow one another");
        i += 1;
    }
};

#[expect(clippy::cast_possible_truncation, reason = "a page holds at most 16 settings")]
const _: () = {
    let mut i = 0;
    while i < ZONE.len() {
        let there = Zone::SETTINGS.len();
        let reg = if i < there { Zone::SETTINGS[i] } else { Zone::DRIVE[i - there] };
        assert!(ZONE[i].reg.addr == reg.addr, "the zone's settings in the configuration's order");
        i += 1;
    }
    let mut i = 0;
    while i < HOUSE.len() {
        assert!(HOUSE[i].reg.addr == co::LANGUAGE.addr + i as u16, "the house's settings in page order");
        i += 1;
    }
};

/// The setting of `settings` named `key`: its friendly name, or its
/// register's.
pub fn find(settings: &'static [Setting], key: &str) -> Result<&'static Setting> {
    settings.iter().find(|s| s.key == key || s.reg.name == key).ok_or_else(|| {
        let keys: Vec<_> = settings.iter().map(|s| s.key).collect();
        anyhow!("no setting {key:?}; there are {}", keys.join(", "))
    })
}

/// One entry of a command's list of settings: its key, what it does
/// (with its default), and the values it takes, a line each.
pub type HelpRow = (String, String, Vec<String>);

/// The entries of `settings`, whose defaults are `defaults`, word for
/// word (the firmware's default configuration), for [`help`].
pub fn help_rows(settings: &[Setting], defaults: &[u16]) -> Vec<HelpRow> {
    settings
        .iter()
        .zip(defaults.iter().map(Some).chain(core::iter::repeat(None)))
        .map(|(s, default)| {
            let about = match default {
                Some(&word) => format!("{}; default {}", s.about, s.show(word).replace('_', "-")),
                None => s.about.to_owned(),
            };
            (s.key.to_owned(), about, s.values())
        })
        .collect()
}

/// A command's list of settings under `title`: each key with what it
/// does, and below it the values it takes.
pub fn help(title: &str, rows: &[HelpRow]) -> String {
    let key_w = rows.iter().map(|r| r.0.chars().count()).max().unwrap_or(0);
    let mut out = format!("{title}:\n");
    for (key, about, values) in rows {
        let _ = writeln!(out, "  {key:<key_w$}  {about}");
        for line in values {
            let _ = writeln!(out, "  {:key_w$}    {line}", "");
        }
    }
    out
}

impl Setting {
    /// The values it takes, a line each, for `--help`.
    pub fn values(&self) -> Vec<String> {
        let range = |unit: &str| {
            self.reg.range.map_or_else(
                || format!("a number, {unit}"),
                |(lo, hi)| format!("{} to {} {unit}", tenths(i64::from(lo)), tenths(i64::from(hi))),
            )
        };
        let one = |line: &str| vec![line.to_owned()];
        match self.shape {
            Shape::Temperature => vec![range("°C")],
            Shape::Bound => one("5.0 to 30.0 °C, or none"),
            Shape::Difference => vec![range("K")],
            Shape::Metres => vec![range("m")],
            Shape::Percent => one("0 (closed) to 100 (always open), %"),
            Shape::Added { unit, decimals } => {
                let of = |raw: i32| decimal(raw.into(), decimals);
                self.reg.range.map_or_else(|| one(unit), |(lo, hi)| vec![format!("{} to {} {unit}", of(lo), of(hi))])
            }
            Shape::Duration => one("forever, or a length: 30m, 2h, 1h30m"),
            Shape::Switch => one("on, off"),
            Shape::Choice => match self.reg.kind {
                Kind::Enum(def) => {
                    let w = def.values.iter().map(|v| v.name.len()).max().unwrap_or(0);
                    def.values
                        .iter()
                        .map(|v| {
                            let doc = v.doc.split(". ").next().unwrap_or(v.doc).trim_end_matches('.');
                            format!("{:<w$}  {doc}", v.name.replace('_', "-"))
                        })
                        .collect()
                }
                _ => one("a name"),
            },
            Shape::Offset => one("+HH:MM or -HH:MM"),
            Shape::TimeOfDay => one("HH:MM"),
            Shape::Minutes => one("minutes: 60"),
            Shape::Rule => one("M<month>.<week>.<weekday>, week 5 the month's last, weekday 0 Sunday: M10.5.0"),
        }
    }

    /// `word` in human terms.
    pub fn show(&self, word: u16) -> String {
        let reg = self.reg;
        if reg.na == Some(u32::from(word)) {
            return "n/a".to_owned();
        }
        let raw = reg.ty.value(u32::from(word));
        match self.shape {
            Shape::Bound if raw == 0 => "none".to_owned(),
            Shape::Temperature | Shape::Bound => format!("{} °C", tenths(raw)),
            Shape::Difference => format!("{} K", tenths(raw)),
            Shape::Duration if raw == 0 => "forever".to_owned(),
            Shape::Duration => duration(raw),
            Shape::Switch => (if raw == 0 { "off" } else { "on" }).to_owned(),
            Shape::Choice => reg.display(u32::from(word)).to_string(),
            Shape::Offset => {
                let sign = if raw < 0 { '-' } else { '+' };
                format!("{sign}{:02}:{:02}", raw.abs() / 60, raw.abs() % 60)
            }
            Shape::TimeOfDay => format!("{:02}:{:02}", raw / 60, raw % 60),
            Shape::Minutes => format!("{raw} min"),
            Shape::Rule => rule(raw),
            Shape::Metres => format!("{} m", tenths(raw)),
            Shape::Percent => format!("{raw} %"),
            Shape::Added { unit, decimals } => format!("{} {unit}", decimal(raw, decimals)),
        }
    }

    /// The word that `text` means: as [`Setting::show`] writes it, in
    /// other common forms (`21,5`, `21.5C`, `90m`, `yes`), or `default`
    /// for the register's "not available" value, which resets it.
    pub fn parse(&self, text: &str) -> Result<u16> {
        let reg = self.reg;
        let text = text.trim();
        let word = |bits: u32| u16::try_from(bits).map_err(|_| anyhow!("{}: a 16-bit register", reg.name));
        if text == "default" {
            // An offset has no "not available": its default is none.
            let none = matches!(self.shape, Shape::Added { .. }).then_some(0);
            return word(reg.na.or(none).ok_or_else(|| anyhow!("{} cannot be reset", self.key))?);
        }
        let plain =
            |text: &str| -> Result<u16> { word(reg.parse(text).map_err(|e| anyhow!("{}: {text:?}: {e}", self.key))?) };
        match self.shape {
            Shape::Bound if text == "none" => Ok(0),
            Shape::Temperature | Shape::Bound | Shape::Difference => {
                let number = text.trim_end_matches(['C', 'K', '°', ' ']).replace(',', ".");
                plain(&number)
            }
            Shape::Duration => match text {
                "forever" | "for good" | "0" => Ok(0),
                _ => {
                    let s = seconds(text)?;
                    ensure!(s > 0 && s < 65_535, "{}: from 1s to 18h12m", self.key);
                    word(s)
                }
            },
            Shape::Switch => match text {
                "on" | "yes" | "true" | "1" => Ok(1),
                "off" | "no" | "false" | "0" => Ok(0),
                _ => bail!("{}: on or off", self.key),
            },
            Shape::Choice => {
                let name = text.replace(['-', ' '], "_");
                if let Kind::Enum(def) = reg.kind
                    && def.value_of(&name).is_none()
                {
                    let names: Vec<_> = def.values.iter().map(|v| v.name).collect();
                    bail!("{}: {text:?} is not one of {}", self.key, names.join(", "));
                }
                plain(&name)
            }
            Shape::Offset => {
                let (sign, rest) = match text.strip_prefix('-') {
                    Some(rest) => (-1, rest),
                    None => (1, text.trim_start_matches('+')),
                };
                let minutes = clock(rest).map_err(|e| anyhow!("{}: {e}", self.key))?;
                Ok((sign * i16::try_from(minutes)?).cast_unsigned())
            }
            Shape::TimeOfDay => Ok(clock(text).map_err(|e| anyhow!("{}: {e}", self.key))?),
            Shape::Minutes => plain(text.trim_end_matches("min").trim()),
            Shape::Metres => plain(&text.trim_end_matches(['m', ' ']).replace(',', ".")),
            Shape::Percent => plain(text.trim_end_matches(['%', ' '])),
            Shape::Added { unit, decimals } => {
                let number = text.strip_suffix(unit).unwrap_or(text).trim().replace(',', ".").replace('−', "-");
                let raw = undecimal(&number, decimals).and_then(|raw| i16::try_from(raw).ok()).map(i16::cast_unsigned);
                raw.filter(|&word| reg.accepts(word.into()))
                    .ok_or_else(|| anyhow!("{}: {text:?}: expected {}", self.key, self.values().join(", ")))
            }
            Shape::Rule => {
                let parts: Vec<_> = text.trim_start_matches('M').split('.').collect();
                let [month, week, day] = parts[..] else { bail!("{}: a rule is M<month>.<week>.<weekday>", self.key) };
                let n = |s: &str| s.parse::<u16>().map_err(|_| anyhow!("{}: {text:?}: not a rule", self.key));
                let (month, week, day) = (n(month)?, n(week)?, n(day)?);
                ensure!(
                    (1..=12).contains(&month) && (1..=5).contains(&week) && day <= 6,
                    "{}: {text:?}: month 1 to 12, week 1 to 5 (5 the last), weekday 0 to 6 (0 Sunday)",
                    self.key
                );
                Ok(month * 100 + week * 10 + day)
            }
        }
    }
}

/// What `changes` (KEY=VALUE each) make of `settings`: the index of each
/// and its register's word. None may come twice.
pub fn parse_all(settings: &'static [Setting], changes: &[String]) -> Result<Vec<(usize, u16)>> {
    let mut out: Vec<(usize, u16)> = Vec::new();
    for c in changes {
        let Some((key, value)) = c.split_once('=') else { bail!("{c:?}: expected KEY=VALUE") };
        let s = find(settings, key.trim())?;
        let i = settings.iter().position(|x| x == s).expect("found among them");
        ensure!(out.iter().all(|&(j, _)| j != i), "{}: given twice", s.key);
        out.push((i, s.parse(value)?));
    }
    Ok(out)
}

/// Tenths as a decimal: 215 → `21.5`.
fn tenths(raw: i64) -> String {
    decimal(raw, 1)
}

/// `raw` with its last `decimals` digits after a point: -35 → `-0.35`.
fn decimal(raw: i64, decimals: u8) -> String {
    let sign = if raw < 0 { "-" } else { "" };
    let one = 10u64.pow(decimals.into());
    let (whole, rest) = (raw.unsigned_abs() / one, raw.unsigned_abs() % one);
    if decimals == 0 { format!("{sign}{whole}") } else { format!("{sign}{whole}.{rest:0w$}", w = decimals.into()) }
}

/// What [`decimal`] writes, read back, with fewer decimals or a plus sign
/// too: `None` where `text` is no such number.
fn undecimal(text: &str, decimals: u8) -> Option<i64> {
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => (-1, digits),
        None => (1, text.strip_prefix('+').unwrap_or(text)),
    };
    let (whole, rest) = digits.split_once('.').unwrap_or((digits, ""));
    let plain = |digits: &str| digits.bytes().all(|b| b.is_ascii_digit());
    let sound = !whole.is_empty() && plain(whole) && plain(rest) && rest.len() <= decimals.into();
    let all = format!("{whole}{rest:0<w$}", w = decimals.into());
    all.parse::<i64>().ok().filter(|_| sound).map(|raw| sign * raw)
}

/// Seconds as `2h`, `1h30m`, `45m`, `90s`.
fn duration(s: i64) -> String {
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    let mut out = String::new();
    if h > 0 {
        let _ = write!(out, "{h}h");
    }
    if m > 0 {
        let _ = write!(out, "{m}m");
    }
    if s > 0 || out.is_empty() {
        let _ = write!(out, "{s}s");
    }
    out
}

/// `3d`, `2h`, `1h30m`, `90m`, `45s` or plain seconds, in seconds.
pub fn seconds(text: &str) -> Result<u32> {
    if let Ok(s) = text.parse() {
        return Ok(s);
    }
    let mut total = 0u32;
    let mut number = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        let n: u32 = number.parse().map_err(|_| anyhow!("{text:?}: a length is like 2h, 1h30m or 45m"))?;
        number.clear();
        let unit = match c {
            'd' => 86_400,
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => bail!("{text:?}: a length is like 2h, 1h30m or 45m"),
        };
        total = n
            .checked_mul(unit)
            .and_then(|s| total.checked_add(s))
            .ok_or_else(|| anyhow!("{text:?}: too long a length"))?;
    }
    ensure!(number.is_empty(), "{text:?}: a length ends with d, h, m or s");
    Ok(total)
}

/// `HH:MM` in minutes.
fn clock(text: &str) -> Result<u16> {
    let (h, m) = text.split_once(':').ok_or_else(|| anyhow!("{text:?}: a time is HH:MM"))?;
    let (h, m): (u16, u16) = (h.parse()?, m.parse()?);
    ensure!(h < 24 && m < 60, "{text:?}: a time is HH:MM");
    Ok(h * 60 + m)
}

/// A POSIX day rule, month × 100 + week × 10 + weekday, as `M3.5.0`.
fn rule(raw: i64) -> String {
    format!("M{}.{}.{}", raw / 100, raw / 10 % 10, raw % 10)
}

/// Channels as a list, `0,2`, or `none`: bit c for channel c.
pub fn channels(text: &str) -> Result<u32> {
    let text = text.trim();
    if text == "none" || text.is_empty() {
        return Ok(0);
    }
    text.split(',').try_fold(0u32, |mask, c| {
        let c: u32 = c.trim().parse().map_err(|_| anyhow!("{c:?}: channels are numbers, as 0,2, or none"))?;
        ensure!(c < 32, "channel {c}: channels are 0 to 31");
        Ok(mask | 1 << c)
    })
}

/// The lengths of channels' loops in 0.1 m, as [`length_list`] writes them:
/// `0: 42.5 m, 2: 20 m`, or `none`.
pub fn lengths(text: &str) -> Result<Vec<(usize, u16)>> {
    let text = text.trim();
    if text == "none" || text.is_empty() {
        return Ok(Vec::new());
    }
    text.split(',')
        .map(|entry| {
            let (channel, length) = entry
                .split_once(':')
                .ok_or_else(|| anyhow!("{entry:?}: a channel and its loop's length, as 0:42.5,2:20, or none"))?;
            let channel = channel.trim();
            let ch = channel.parse().ok().filter(|&ch| ch < CHANNELS);
            let dm = LENGTH.parse(length)?;
            ensure!(LENGTH.reg.accepts(dm.into()), "{length:?}: a loop is 0 to 1000 m long");
            Ok((ch.ok_or_else(|| anyhow!("{channel:?}: channels are 0 to 31"))?, dm))
        })
        .collect()
}

/// The known ones of `lengths_dm`, by channel: `0: 42.5 m, 2: 20.0 m`;
/// empty for none.
pub fn length_list(lengths_dm: &[u16; CHANNELS]) -> String {
    let known = lengths_dm.iter().enumerate().filter(|&(_, &length)| length > 0);
    known.map(|(ch, &length)| format!("{ch}: {}", LENGTH.show(length))).collect::<Vec<_>>().join(", ")
}

/// A loop's length in 0.1 m: `42.5 m`.
pub fn length(dm: u16) -> String {
    LENGTH.show(dm)
}

/// A channel mask as a list: `0, 2`, or `none`.
pub fn channel_list(mask: u32) -> String {
    if mask == 0 {
        return "none".to_owned();
    }
    (0..32).filter(|c| mask & 1 << c != 0).map(|c: u32| c.to_string()).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_lengths_read_as_written_and_a_wrong_one_is_refused() {
        let mut dm = [0; CHANNELS];
        (dm[0], dm[31]) = (425, 10_000);
        assert_eq!(length_list(&dm), "0: 42.5 m, 31: 1000.0 m");
        assert_eq!(lengths(&length_list(&dm)).unwrap(), [(0, 425), (31, 10_000)]);
        assert_eq!(lengths("2:20").unwrap(), [(2, 200)]);
        assert_eq!((lengths("none").unwrap(), length_list(&[0; CHANNELS])), (vec![], String::new()));
        for bad in ["42.5", "32:1", "x:1", "0:far", "0:1000.1", "0:1,,"] {
            assert!(lengths(bad).is_err(), "{bad}");
        }
    }

    fn round_trip(settings: &'static [Setting], key: &str, text: &str, shown: &str) {
        let s = find(settings, key).unwrap();
        let word = s.parse(text).unwrap();
        assert_eq!(s.show(word), shown, "{key}={text}");
        assert_eq!(s.parse(shown).unwrap(), word, "{key}: what is shown reads back");
    }

    #[test]
    fn the_minimum_open_length_reads_in_metres() {
        assert_eq!(MIN_OPEN.parse("30,5 m").unwrap(), 305);
        assert_eq!(MIN_OPEN.parse("0").unwrap(), 0);
        assert_eq!(MIN_OPEN.parse("default").unwrap(), NA_U16);
        assert_eq!(MIN_OPEN.show(305), "30.5 m");
    }

    #[test]
    fn settings_read_and_write_in_human_terms() {
        round_trip(&ZONE, "setpoint", "21,5", "21.5 °C");
        round_trip(&ZONE, "min", "16C", "16.0 °C");
        round_trip(&ZONE, "margin", "5", "5.0 K");
        round_trip(&ZONE, "guard-max", "24", "24.0 °C");
        round_trip(&ZONE, "hold", "90m", "1h30m");
        round_trip(&ZONE, "hold", "forever", "forever");
        round_trip(&ZONE, "wall-min", "18", "18.0 °C");
        round_trip(&ZONE, "wall-max", "none", "none");
        round_trip(&ZONE, "guard", "yes", "on");
        round_trip(&ZONE, "control", "duty-cycle", "duty_cycle");
        round_trip(&ZONE, "share", "30%", "30 %");
        round_trip(&HOUSE, "language", "english", "english");
        round_trip(&HOUSE, "utc-offset", "-03:30", "-03:30");
        round_trip(&HOUSE, "utc-offset", "+01:00", "+01:00");
        round_trip(&HOUSE, "summer-from", "M3.5.0", "M3.5.0");
        round_trip(&HOUSE, "summer-from-time", "02:00", "02:00");
        round_trip(&HOUSE, "summer-adds", "60", "60 min");
        round_trip(&HOUSE, "actuators", "normally-closed", "normally_closed");
    }

    #[test]
    fn a_units_offsets_read_in_their_units_as_far_as_their_registers_take() {
        round_trip(&UNIT, "temperature", "-0.35", "-0.35 °C");
        round_trip(&UNIT, "temperature", "−0,3°C", "-0.30 °C");
        round_trip(&UNIT, "temperature", "+5", "5.00 °C");
        round_trip(&UNIT, "humidity", "1.5 %", "1.50 %");
        round_trip(&UNIT, "co2", "-40ppm", "-40 ppm");
        round_trip(&UNIT, "pressure", "1.5", "1.50 hPa");
        let pressure = find(&UNIT, "pressure").unwrap();
        assert_eq!(pressure.parse("1.5").unwrap(), 150, "the register's Pa");
        assert_eq!(find(&UNIT, "temperature").unwrap().values(), ["-5.00 to 5.00 °C"]);
        assert_eq!(pressure.parse("default").unwrap(), 0);
        for (key, bad) in [
            ("temperature", "5.01"),
            ("temperature", "-0.355"),
            ("temperature", "warm"),
            ("temperature", ""),
            ("temperature", "-"),
            ("temperature", "0.-5"),
            ("co2", "1.5"),
            ("co2", "1001"),
            ("pressure", "-50.01 hPa"),
            ("humidity", "99999999999999999999"),
        ] {
            assert!(find(&UNIT, key).unwrap().parse(bad).is_err(), "{key}={bad}");
        }
    }

    #[test]
    fn default_resets_and_nonsense_is_refused() {
        let setpoint = find(&ZONE, "setpoint").unwrap();
        assert_eq!(u32::from(setpoint.parse("default").unwrap()), co::NORMAL_SETPOINT.na.unwrap());
        assert!(find(&ZONE, "colour").is_err());
        assert!(find(&ZONE, "normal_setpoint").is_ok(), "a register's own name works too");
        assert!(find(&HOUSE, "language").unwrap().parse("klingon").is_err());
        assert!(find(&ZONE, "hold").unwrap().parse("2x").is_err());
        assert!(find(&ZONE, "guard").unwrap().parse("maybe").is_err());
        let rule = find(&HOUSE, "summer-from").unwrap();
        for wrong in ["M3.12.0", "M13.1.0", "M3.0.0", "M3.5.7", "M700.5.0", "M3.5"] {
            assert!(rule.parse(wrong).is_err(), "{wrong}");
        }
        for long in ["1193047h", "4294967295m", "1193046h1193046h"] {
            assert!(seconds(long).is_err(), "{long}");
        }
    }

    #[test]
    fn a_setting_given_twice_or_an_unknown_one_is_refused() {
        let all = |changes: &[&str]| parse_all(&ZONE, &changes.iter().map(|&c| c.to_owned()).collect::<Vec<_>>());
        assert_eq!(all(&["setpoint=21", "min=18"]).unwrap().len(), 2);
        assert!(all(&["setpoint=22", "setpoint=21"]).unwrap_err().to_string().contains("twice"));
        assert!(all(&["setpoint=22", "normal_setpoint=21"]).is_err(), "by its other name");
        assert!(all(&["setpoint"]).is_err() && all(&["colour=red"]).is_err());
    }
}
