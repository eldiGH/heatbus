//! What the root takes over MQTT (§13; owner, 16.12.2026): a zone's
//! setpoint, its mode and holds, the everyday control Home Assistant gives,
//! and Home Assistant's own status, on which the discovery is sent again.
//! Nothing of the configuration, the schedules or the rollout: those stay
//! with the tool and the admin page.
//!
//! - `<prefix>/zone/<k>/setpoint/set`: a bare number in °C, as Home
//!   Assistant's climate entity sends it: the zone's `set` command, or,
//!   while a hold runs, that hold at this temperature (owner, 17.12.2026);
//! - `<prefix>/zone/<k>/normal/set`: a bare number in °C: the zone's normal
//!   temperature, its manual setpoint, whether or not a hold runs;
//! - `<prefix>/zone/<k>/mode/set`: `auto`, or `heat` for Manual (Home
//!   Assistant's names for them);
//! - `<prefix>/zone/<k>/hold/set`: `{"setpoint": 19.0, "minutes": 120}`
//!   holds, `end` ends the hold;
//! - `homeassistant/status`: `online` once Home Assistant (re)starts.

use core::fmt;

use heatbus_control::setpoint::{ABS_MAX, ABS_MIN};
use heatbus_protocol::units::DeciCelsius;
use heatbus_registers::enums::ZoneMode;

use crate::baseline::ZoneCommand;
use crate::config::ZONES;

/// The topic Home Assistant announces its status on.
pub const HA_STATUS: &str = "homeassistant/status";

/// What a message asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Command {
    /// A setpoint command for zone `k`.
    Setpoint(usize, ZoneCommand),
    /// Zone `k`'s normal temperature: its manual setpoint.
    Normal(usize, DeciCelsius),
    /// Zone `k`'s mode.
    Mode(usize, ZoneMode),
    /// Home Assistant came online: send the discovery again.
    HomeAssistantOnline,
    /// Home Assistant announced something else (`offline`): nothing to do.
    Nothing,
}

/// Why a message on a command topic was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Refused {
    /// Not a topic the root takes commands on.
    Topic,
    /// No zone of that number.
    Zone,
    /// A payload the topic does not take: not a number, a setpoint outside
    /// 5–30 °C, a hold of no length or of more minutes than 32 bits of
    /// seconds hold, an unknown mode.
    Payload,
    /// The zone has no room unit a command can reach.
    NoUnit,
    /// The broker had retained it: a command counts when it is given, not
    /// on every connection after.
    Retained,
    /// No release is being uploaded, or it is whole already: the admin
    /// page's stop came too early or too late.
    NoUpload,
    /// The Wi-Fi network to try is the one the root is on.
    SameWifi,
    /// No coordinator answers at the path given.
    Unreachable,
    /// As much is on its way down already as there is room for.
    Busy,
    /// The root's clock is not set, so nothing can run until a time.
    NoClock,
}

impl Refused {
    /// Its name in an event.
    pub const fn name(self) -> &'static str {
        match self {
            Refused::Topic => "unknown_topic",
            Refused::Zone => "unknown_zone",
            Refused::Payload => "invalid_payload",
            Refused::NoUnit => "no_unit",
            Refused::Retained => "retained",
            Refused::NoUpload => "no_upload",
            Refused::SameWifi => "same_wifi",
            Refused::Unreachable => "unreachable",
            Refused::Busy => "busy",
            Refused::NoClock => "no_clock",
        }
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Refused::Topic => "not a command topic",
            Refused::Zone => "no such zone",
            Refused::Payload => "a payload the topic does not take",
            Refused::NoUnit => "the zone has no room unit to take it",
            Refused::Retained => "a command must not be retained",
            Refused::NoUpload => "no release is being uploaded",
            Refused::SameWifi => "the root is on that Wi-Fi network already",
            Refused::Unreachable => "no coordinator answers there",
            Refused::Busy => "earlier settings are still on their way down",
            Refused::NoClock => "the coordinator's clock is not set",
        })
    }
}

impl core::error::Error for Refused {}

/// The command a message on `topic` with `payload` carries, the topics
/// starting with `prefix`.
pub fn parse(prefix: &str, topic: &str, payload: &[u8]) -> Result<Command, Refused> {
    let payload = core::str::from_utf8(payload).map_err(|_| Refused::Payload)?.trim();
    if topic == HA_STATUS {
        return Ok(if payload == "online" { Command::HomeAssistantOnline } else { Command::Nothing });
    }
    let rest = topic.strip_prefix(prefix).and_then(|t| t.strip_prefix("/zone/")).ok_or(Refused::Topic)?;
    let (zone, what) = rest.split_once('/').ok_or(Refused::Topic)?;
    let what = what.strip_suffix("/set").ok_or(Refused::Topic)?;
    if !matches!(what, "setpoint" | "normal" | "mode" | "hold") {
        return Err(Refused::Topic);
    }
    let k = zone.parse::<usize>().ok().filter(|&k| k < ZONES && !zone.starts_with('+')).ok_or(Refused::Zone)?;
    let command = match what {
        "setpoint" => Command::Setpoint(k, ZoneCommand::Set(setpoint(payload)?)),
        "normal" => Command::Normal(k, setpoint(payload)?),
        "mode" => Command::Mode(
            k,
            match payload {
                "auto" => ZoneMode::Auto,
                "heat" | "manual" => ZoneMode::Manual,
                _ => return Err(Refused::Payload),
            },
        ),
        _ if payload.trim_matches('"') == "end" => Command::Setpoint(k, ZoneCommand::EndHold),
        _ => {
            let value = setpoint(field(payload, "setpoint").ok_or(Refused::Payload)?)?;
            let seconds = hold_seconds(field(payload, "minutes"))?;
            Command::Setpoint(k, ZoneCommand::Hold { value, seconds })
        }
    };
    Ok(command)
}

/// The longest hold, in minutes: what `command_length`'s 32 bits of
/// seconds hold, in whole minutes. No shorter limit: a hold may last days
/// (§8.7).
const MAX_HOLD_MIN: u32 = u32::MAX / 60;

/// A hold's length in seconds, from its `minutes` as written: 1 to
/// [`MAX_HOLD_MIN`].
pub(crate) fn hold_seconds(minutes: Option<&str>) -> Result<u32, Refused> {
    let minutes = minutes.and_then(|m| m.parse::<u32>().ok()).ok_or(Refused::Payload)?;
    (1..=MAX_HOLD_MIN).contains(&minutes).then(|| minutes * 60).ok_or(Refused::Payload)
}

/// A setpoint in °C, `21`, `21.5` or `21.25` (rounded to 0.1 °C), within
/// the absolute range.
pub(crate) fn setpoint(text: &str) -> Result<DeciCelsius, Refused> {
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !(frac.is_empty() || digits(frac)) || whole.len() > 3 {
        return Err(Refused::Payload);
    }
    let mut tenths = whole.parse::<i32>().map_err(|_| Refused::Payload)? * 10;
    let mut frac = frac.bytes().map(|b| i32::from(b - b'0'));
    tenths += frac.next().unwrap_or(0);
    if frac.next().is_some_and(|d| d >= 5) {
        tenths += 1;
    }
    i16::try_from(tenths).ok().map(DeciCelsius).filter(|v| (ABS_MIN..=ABS_MAX).contains(v)).ok_or(Refused::Payload)
}

/// The value of `key` in a flat JSON object, as written: `{"key": 19.5}`
/// gives `19.5`.
pub(crate) fn field<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let body = json.strip_prefix('{')?.strip_suffix('}')?;
    body.split(',').find_map(|pair| {
        let (k, v) = pair.split_once(':')?;
        (k.trim().strip_prefix('"')?.strip_suffix('"')? == key).then(|| v.trim())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setpoints_modes_and_holds_are_read_from_their_topics() {
        let p = |topic: &str, payload: &str| parse("heatbus", topic, payload.as_bytes());
        assert_eq!(
            p("heatbus/zone/3/setpoint/set", "21.5"),
            Ok(Command::Setpoint(3, ZoneCommand::Set(DeciCelsius(215))))
        );
        assert_eq!(
            p("heatbus/zone/3/setpoint/set", " 21 "),
            Ok(Command::Setpoint(3, ZoneCommand::Set(DeciCelsius(210))))
        );
        assert_eq!(
            p("heatbus/zone/0/setpoint/set", "20.25"),
            Ok(Command::Setpoint(0, ZoneCommand::Set(DeciCelsius(203))))
        );
        assert_eq!(p("heatbus/zone/1/mode/set", "heat"), Ok(Command::Mode(1, ZoneMode::Manual)));
        assert_eq!(p("heatbus/zone/1/mode/set", "auto"), Ok(Command::Mode(1, ZoneMode::Auto)));
        assert_eq!(p("heatbus/zone/2/normal/set", "21.5"), Ok(Command::Normal(2, DeciCelsius(215))));
        assert_eq!(
            p("heatbus/zone/2/hold/set", r#"{"setpoint": 19, "minutes": 120}"#),
            Ok(Command::Setpoint(2, ZoneCommand::Hold { value: DeciCelsius(190), seconds: 7200 }))
        );
        assert_eq!(p("heatbus/zone/2/hold/set", "end"), Ok(Command::Setpoint(2, ZoneCommand::EndHold)));
        assert_eq!(p("heatbus/zone/2/hold/set", "\"end\""), Ok(Command::Setpoint(2, ZoneCommand::EndHold)));
        assert_eq!(p(HA_STATUS, "online"), Ok(Command::HomeAssistantOnline));
        assert_eq!(p(HA_STATUS, "offline"), Ok(Command::Nothing));
        assert_eq!(
            parse("home/heat", "home/heat/zone/4/setpoint/set", b"22"),
            Ok(Command::Setpoint(4, ZoneCommand::Set(DeciCelsius(220))))
        );
    }

    #[test]
    fn what_cannot_be_a_command_is_refused_and_says_why() {
        let p = |topic: &str, payload: &str| parse("heatbus", topic, payload.as_bytes());
        for bad in ["4.5", "30.1", "-1", "abc", "21,5", "", "1e2", "0021.5"] {
            assert_eq!(p("heatbus/zone/3/setpoint/set", bad), Err(Refused::Payload), "{bad}");
        }
        assert_eq!(p("heatbus/zone/48/setpoint/set", "21"), Err(Refused::Zone));
        assert_eq!(p("heatbus/zone/x/setpoint/set", "21"), Err(Refused::Zone));
        assert_eq!(p("heatbus/zone/3/state", "21"), Err(Refused::Topic));
        assert_eq!(p("other/zone/3/setpoint/set", "21"), Err(Refused::Topic));
        assert_eq!(p("heatbus/zone/3/mode/set", "off"), Err(Refused::Payload));
        assert_eq!(p("heatbus/zone/3/hold/set", r#"{"setpoint": 19, "minutes": 0}"#), Err(Refused::Payload));
        assert_eq!(p("heatbus/zone/3/hold/set", r#"{"setpoint": 19, "minutes": 71582789}"#), Err(Refused::Payload));
        assert_eq!(
            p("heatbus/zone/3/hold/set", r#"{"setpoint": 19, "minutes": 4320}"#),
            Ok(Command::Setpoint(3, ZoneCommand::Hold { value: DeciCelsius(190), seconds: 3 * 86_400 })),
            "three days"
        );
        assert_eq!(p("heatbus/zone/3/hold/set", r#"{"minutes": 60}"#), Err(Refused::Payload));
        assert_eq!(parse("heatbus", "heatbus/zone/3/setpoint/set", &[0xFF]), Err(Refused::Payload));
    }
}
