//! The settings a person changes, by friendly names: a zone's and the
//! house's, each a register of the coordinator's map (§5.7) shown and
//! written in human terms (`21.5 °C`, `2h`, `on`, `english`), and
//! `default` to reset one to the firmware's default.

use std::fmt::Write as _;

use anyhow::{Result, anyhow, bail, ensure};
use heatbus_registers::{Kind, Reg, coordinator as co};

/// How a setting's value reads and is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// A temperature, in the register's tenths: `21.5 °C`.
    Temperature,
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
    /// A zone by its number in the house, its "not available" value as
    /// `none`.
    Zone,
    /// A length in the register's tenths of a metre: `42.5 m`.
    Metres,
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

/// A zone's settings, in the order of its page (0x0101–0x0108); bit n of
/// `zone_set` is the register at 0x0101 + n.
pub const ZONE: [Setting; 8] = [
    Setting { key: "min", reg: &co::SETPOINT_MIN, shape: Shape::Temperature, about: "the lowest setpoint" },
    Setting { key: "max", reg: &co::SETPOINT_MAX, shape: Shape::Temperature, about: "the highest setpoint" },
    Setting {
        key: "hold",
        reg: &co::OVERRIDE_DURATION,
        shape: Shape::Duration,
        about: "what a change at the wall does: forever, or held this long",
    },
    Setting {
        key: "forever",
        reg: &co::OVERRIDE_PERMANENT,
        shape: Shape::Switch,
        about: "whether ∞ may be chosen at the wall where changes are held",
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
        key: "mode",
        reg: &co::ZONE_MODE,
        shape: Shape::Choice,
        about: "auto follows the week, manual the setpoint",
    },
    Setting {
        key: "setpoint",
        reg: &co::MANUAL_SETPOINT,
        shape: Shape::Temperature,
        about: "the manual setpoint: the zone's normal temperature",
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
        about: "which way the actuators work, unless a channel says otherwise",
    },
];

/// An actuator channel's settings, in the order of its page (0x00C2–);
/// bit n of `channel_set` is the register at 0x00C2 + n.
pub const CHANNEL: [Setting; 3] = [
    Setting {
        key: "zone",
        reg: &co::CHANNEL_ZONE,
        shape: Shape::Zone,
        about: "the zone whose loop it opens and closes",
    },
    Setting {
        key: "actuators",
        reg: &co::CHANNEL_ACTUATOR,
        shape: Shape::Choice,
        about: "which way its actuators work: the house's, or its own",
    },
    Setting { key: "loop", reg: &co::CHANNEL_LOOP_LENGTH, shape: Shape::Metres, about: "the length of its loop" },
];

#[expect(clippy::cast_possible_truncation, reason = "a page holds at most 16 settings")]
const _: () = {
    let mut i = 0;
    while i < ZONE.len() {
        assert!(ZONE[i].reg.addr == co::SETPOINT_MIN.addr + i as u16, "the zone's settings in page order");
        i += 1;
    }
    let mut i = 0;
    while i < CHANNEL.len() {
        assert!(CHANNEL[i].reg.addr == co::CHANNEL_ZONE.addr + i as u16, "the channel's settings in page order");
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

impl Setting {
    /// `word` in human terms.
    pub fn show(&self, word: u16) -> String {
        let reg = self.reg;
        if reg.na == Some(u32::from(word)) {
            return (if self.shape == Shape::Zone { "none" } else { "n/a" }).to_owned();
        }
        let raw = reg.ty.value(u32::from(word));
        match self.shape {
            Shape::Temperature => format!("{} °C", tenths(raw)),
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
            Shape::Zone => raw.to_string(),
            Shape::Metres => format!("{} m", tenths(raw)),
        }
    }

    /// The word that `text` means: as [`Setting::show`] writes it, in
    /// other common forms (`21,5`, `21.5C`, `90m`, `yes`), or `default`
    /// for the register's "not available" value, which resets it.
    pub fn parse(&self, text: &str) -> Result<u16> {
        let reg = self.reg;
        let text = text.trim();
        let word = |bits: u32| u16::try_from(bits).map_err(|_| anyhow!("{}: a 16-bit register", reg.name));
        if text == "default" || (self.shape == Shape::Zone && text == "none") {
            return word(reg.na.ok_or_else(|| anyhow!("{} cannot be reset", self.key))?);
        }
        let plain =
            |text: &str| -> Result<u16> { word(reg.parse(text).map_err(|e| anyhow!("{}: {text:?}: {e}", self.key))?) };
        match self.shape {
            Shape::Temperature | Shape::Difference => {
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
            Shape::Zone => plain(text),
            Shape::Metres => plain(&text.trim_end_matches(['m', ' ']).replace(',', ".")),
            Shape::Rule => {
                let parts: Vec<_> = text.trim_start_matches('M').split('.').collect();
                let [month, week, day] = parts[..] else { bail!("{}: a rule is M<month>.<week>.<weekday>", self.key) };
                let n = |s: &str| s.parse::<u16>().map_err(|_| anyhow!("{}: {text:?}: not a rule", self.key));
                Ok(n(month)? * 100 + n(week)? * 10 + n(day)?)
            }
        }
    }
}

/// Tenths as a decimal: 215 → `21.5`.
fn tenths(raw: i64) -> String {
    let sign = if raw < 0 { "-" } else { "" };
    format!("{sign}{}.{}", raw.abs() / 10, raw.abs() % 10)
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

/// `2h`, `1h30m`, `90m`, `45s` or plain seconds, in seconds.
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
        total += n * match c {
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => bail!("{text:?}: a length is like 2h, 1h30m or 45m"),
        };
    }
    ensure!(number.is_empty(), "{text:?}: a length ends with h, m or s");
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

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(settings: &'static [Setting], key: &str, text: &str, shown: &str) {
        let s = find(settings, key).unwrap();
        let word = s.parse(text).unwrap();
        assert_eq!(s.show(word), shown, "{key}={text}");
        assert_eq!(s.parse(shown).unwrap(), word, "{key}: what is shown reads back");
    }

    #[test]
    fn settings_read_and_write_in_human_terms() {
        round_trip(&ZONE, "setpoint", "21,5", "21.5 °C");
        round_trip(&ZONE, "min", "16C", "16.0 °C");
        round_trip(&ZONE, "margin", "5", "5.0 K");
        round_trip(&ZONE, "hold", "90m", "1h30m");
        round_trip(&ZONE, "hold", "forever", "forever");
        round_trip(&ZONE, "forever", "yes", "on");
        round_trip(&ZONE, "mode", "manual", "manual");
        round_trip(&HOUSE, "language", "english", "english");
        round_trip(&HOUSE, "utc-offset", "-03:30", "-03:30");
        round_trip(&HOUSE, "utc-offset", "+01:00", "+01:00");
        round_trip(&HOUSE, "summer-from", "M3.5.0", "M3.5.0");
        round_trip(&HOUSE, "summer-from-time", "02:00", "02:00");
        round_trip(&HOUSE, "summer-adds", "60", "60 min");
        round_trip(&HOUSE, "actuators", "normally-closed", "normally_closed");
    }

    #[test]
    fn default_resets_and_nonsense_is_refused() {
        let setpoint = find(&ZONE, "setpoint").unwrap();
        assert_eq!(u32::from(setpoint.parse("default").unwrap()), co::MANUAL_SETPOINT.na.unwrap());
        assert!(find(&ZONE, "colour").is_err());
        assert!(find(&ZONE, "manual_setpoint").is_ok(), "a register's own name works too");
        assert!(find(&HOUSE, "language").unwrap().parse("klingon").is_err());
        assert!(find(&ZONE, "hold").unwrap().parse("2x").is_err());
        assert!(find(&ZONE, "guard").unwrap().parse("maybe").is_err());
    }
}
