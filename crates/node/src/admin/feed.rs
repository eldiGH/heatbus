//! The live feed's messages (§4.9; a proposal, 20.12.2026): JSON text
//! frames, each an object whose `type` says what it is, as MQTT's payloads
//! are JSON (`crate::mqtt::json`). The first is [`hello`] when the feed
//! opens; then [`clock`] each second, and the house's own
//! (`super::watch`). The page ignores a type it does not know, so more
//! may join them.
//!
//! What the page sends is read by [`incoming`]: the control frames, and
//! its own messages, each an [`Ask`]: a room's everyday control, as MQTT
//! gives it (`crate::mqtt::command`), and carried out the same way. They
//! are flat JSON objects with a `type`, the `zone`'s number from 0, and an
//! `id` of the page's choosing, which the root's `result` repeats:
//!
//! - `setpoint`: `value` in °C, what the zone heats to now: a change for
//!   good as at the wall, or, while a hold runs, that hold at this
//!   temperature;
//! - `hold`: `value` in °C for `minutes`; `end_hold` ends the hold;
//! - `normal`: `value` in °C, the zone's normal temperature, its manual
//!   setpoint;
//! - `mode`: `mode`, `auto` or `manual`.
//!
//! The answer is [`carry_out`]'s `{"type":"result","id":…,"error":…}`,
//! `error` `null` where it was done, else why not, a
//! [`Refused`]'s name (`unknown_topic` for a type the root does not
//! know). Done means taken: what it changed comes with the zone's next
//! message, once the room unit has it. A message without an `id` cannot be
//! answered and is dropped.

use heatbus_registers::enums::ZoneMode;

use crate::baseline::ZoneCommand;
use crate::clock::UNIX_2000_S;
use crate::config::ZONES;
use crate::coordinator::Coordinator;
use crate::mqtt::command::{self, Command, MAX_HOLD_MIN, Refused, field};
use crate::mqtt::json::Json;
use crate::mqtt::publish;
use crate::poll::Port;

use super::session::Session;
use super::websocket::{Close, Frame, Opcode};

/// The longest message the root sends.
pub const MAX_MESSAGE: usize = 512;

/// The first message: the firmware (`fw_version`, `major.minor`), the
/// protocol it speaks, and when the session's login was.
pub fn hello<'a>(out: &'a mut [u8], fw_version: u16, protocol_version: u16, session: &Session) -> Option<&'a [u8]> {
    let mut json = Json::new(out);
    let [fw_major, fw_minor] = fw_version.to_be_bytes();
    let [p_major, p_minor] = protocol_version.to_be_bytes();
    json.open().key("type").string("hello");
    json.key("firmware").open_array().int(fw_major.into()).int(fw_minor.into()).close_array();
    json.key("protocol").open_array().int(p_major.into()).int(p_minor.into()).close_array();
    json.key("login").time(session.login_s.saturating_sub(UNIX_2000_S.cast_unsigned()).saturating_mul(1000));
    json.close();
    json.finish()
}

/// The coordinator's clock: its time in UTC, `utc_ms` since 2000-01-01
/// 00:00 as the clock keeps it, `null` while it is not set.
pub fn clock(out: &mut [u8], utc_ms: Option<u64>) -> Option<&[u8]> {
    let mut json = Json::new(out);
    json.open().key("type").string("clock").key("utc").time_or_null(utc_ms).close();
    json.finish()
}

/// What to do with a frame the page sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Incoming {
    /// Nothing: a pong, or a message that cannot be answered.
    Nothing,
    /// Carry it out and send its result ([`carry_out`]).
    Ask(Ask),
    /// Send a pong with the ping's payload (the frame's).
    Pong,
    /// Send a close frame with this code and end the connection.
    Close(Close),
}

/// What to do with `frame`, its payload in `buf`.
pub fn incoming(frame: &Frame, buf: &[u8]) -> Incoming {
    let payload = buf.get(frame.payload.0..frame.payload.1).unwrap_or_default();
    match frame.opcode {
        Opcode::Ping => Incoming::Pong,
        // Answered with a close, as RFC 6455 §5.5.1 asks; any code, or none, ends it.
        Opcode::Close => Incoming::Close(Close::Normal),
        Opcode::Text if core::str::from_utf8(payload).is_err() => Incoming::Close(Close::InvalidText),
        Opcode::Text => core::str::from_utf8(payload).ok().and_then(ask).map_or(Incoming::Nothing, Incoming::Ask),
        Opcode::Pong => Incoming::Nothing,
    }
}

/// What the page asks for in one message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Ask {
    /// The page's number for it, which the result repeats.
    pub id: u32,
    /// The command it carries, or why it carries none.
    pub command: Result<Command, Refused>,
}

/// What the message `text` asks; `None` where it has no `id`.
fn ask(text: &str) -> Option<Ask> {
    let text = text.trim();
    let id = field(text, "id")?.parse().ok()?;
    Some(Ask { id, command: asked(text) })
}

/// The command in the message `text`.
fn asked(text: &str) -> Result<Command, Refused> {
    let string = |key| field(text, key).and_then(|v| v.strip_prefix('"')?.strip_suffix('"'));
    let kind = string("type").ok_or(Refused::Topic)?;
    if !matches!(kind, "setpoint" | "hold" | "end_hold" | "normal" | "mode") {
        return Err(Refused::Topic);
    }
    let k = field(text, "zone").and_then(|z| z.parse::<usize>().ok()).filter(|&k| k < ZONES).ok_or(Refused::Zone)?;
    let value = || command::setpoint(field(text, "value").ok_or(Refused::Payload)?);
    Ok(match kind {
        "setpoint" => Command::Setpoint(k, ZoneCommand::Set(value()?)),
        "hold" => {
            let minutes = field(text, "minutes").and_then(|m| m.parse::<u16>().ok()).ok_or(Refused::Payload)?;
            let seconds = (1..=MAX_HOLD_MIN).contains(&minutes).then(|| minutes * 60).ok_or(Refused::Payload)?;
            Command::Setpoint(k, ZoneCommand::Hold { value: value()?, seconds })
        }
        "end_hold" => Command::Setpoint(k, ZoneCommand::EndHold),
        "normal" => Command::Normal(k, value()?),
        _ => Command::Mode(
            k,
            match string("mode") {
                Some("auto") => ZoneMode::Auto,
                Some("manual") => ZoneMode::Manual,
                _ => return Err(Refused::Payload),
            },
        ),
    })
}

/// Carry out what `ask` asks on `c` with its `ports`, and write its
/// `result` into `out`. The caller then has [`Coordinator::advance`]
/// called where the coordinator [`Coordinator::has_news`].
pub fn carry_out<'a>(ask: &Ask, c: &mut Coordinator, ports: &[Port], out: &'a mut [u8]) -> Option<&'a [u8]> {
    let refused = ask.command.and_then(|command| publish::carry_out(c, ports, command)).err();
    let mut json = Json::new(out);
    json.open().key("type").string("result").key("id").int(ask.id.into()).key("error");
    match refused {
        Some(why) => json.string(why.name()),
        None => json.null(),
    };
    json.close();
    json.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_says_what_answers_and_since_when() {
        let mut out = [0; MAX_MESSAGE];
        let session = Session { login_s: 1_800_000_000, issued_s: 1_800_000_000 };
        let text = hello(&mut out, 0x006B, 0x0101, &session).unwrap();
        let value: serde_json::Value = serde_json::from_slice(text).unwrap();
        assert_eq!(value["type"], "hello");
        assert_eq!(value["firmware"], serde_json::json!([0, 107]));
        assert_eq!(value["protocol"], serde_json::json!([1, 1]));
        assert_eq!(value["login"], "2027-01-15T08:00:00Z");
    }

    #[test]
    fn the_clock_is_null_while_unset() {
        let mut out = [0; MAX_MESSAGE];
        let value: serde_json::Value = serde_json::from_slice(clock(&mut out, None).unwrap()).unwrap();
        assert_eq!(value, serde_json::json!({ "type": "clock", "utc": null }));
        let value: serde_json::Value = serde_json::from_slice(clock(&mut out, Some(0)).unwrap()).unwrap();
        assert_eq!(value["utc"], "2000-01-01T00:00:00Z");
    }

    #[test]
    fn pings_are_answered_and_a_close_ends_it() {
        let frame = |opcode| Frame { opcode, payload: (0, 2), len: 2 };
        assert_eq!(incoming(&frame(Opcode::Ping), b"hi"), Incoming::Pong);
        assert_eq!(incoming(&frame(Opcode::Pong), b"hi"), Incoming::Nothing);
        assert_eq!(incoming(&frame(Opcode::Close), &[3, 232]), Incoming::Close(Close::Normal));
        assert_eq!(incoming(&frame(Opcode::Text), b"{}"), Incoming::Nothing, "no id to answer");
        assert_eq!(incoming(&frame(Opcode::Text), &[0xC5, 0x41]), Incoming::Close(Close::InvalidText));
    }

    /// What the page's text message asks.
    fn asks(text: &str) -> Incoming {
        incoming(&Frame { opcode: Opcode::Text, payload: (0, text.len()), len: text.len() }, text.as_bytes())
    }

    #[test]
    fn the_pages_messages_are_a_zones_commands() {
        use heatbus_protocol::units::DeciCelsius;
        let command = |text| match asks(text) {
            Incoming::Ask(ask) => (ask.id, ask.command),
            other => panic!("{text}: {other:?}"),
        };
        assert_eq!(
            command(r#"{"type":"setpoint","id":1,"zone":3,"value":21.5}"#),
            (1, Ok(Command::Setpoint(3, ZoneCommand::Set(DeciCelsius(215)))))
        );
        assert_eq!(
            command(r#"{ "type": "hold", "id": 2, "zone": 0, "value": 19, "minutes": 120 }"#),
            (2, Ok(Command::Setpoint(0, ZoneCommand::Hold { value: DeciCelsius(190), seconds: 7200 })))
        );
        assert_eq!(
            command(r#"{"type":"end_hold","id":3,"zone":47}"#),
            (3, Ok(Command::Setpoint(47, ZoneCommand::EndHold)))
        );
        assert_eq!(
            command(r#"{"type":"normal","id":4,"zone":2,"value":20}"#),
            (4, Ok(Command::Normal(2, DeciCelsius(200))))
        );
        assert_eq!(
            command(r#"{"type":"mode","id":4294967295,"zone":2,"mode":"manual"}"#),
            (u32::MAX, Ok(Command::Mode(2, ZoneMode::Manual)))
        );
        assert_eq!(command(r#"{"type":"mode","id":5,"zone":2,"mode":"auto"}"#).1, Ok(Command::Mode(2, ZoneMode::Auto)));
    }

    #[test]
    fn what_the_page_cannot_ask_is_refused_by_name_or_dropped() {
        let refused = |text| match asks(text) {
            Incoming::Ask(Ask { command: Err(why), .. }) => why,
            other => panic!("{text}: {other:?}"),
        };
        assert_eq!(refused(r#"{"type":"reboot","id":1,"zone":3}"#), Refused::Topic);
        assert_eq!(refused(r#"{"id":1,"zone":3}"#), Refused::Topic);
        assert_eq!(refused(r#"{"type":"setpoint","id":1,"zone":48,"value":21}"#), Refused::Zone);
        assert_eq!(refused(r#"{"type":"setpoint","id":1,"value":21}"#), Refused::Zone);
        assert_eq!(refused(r#"{"type":"setpoint","id":1,"zone":3,"value":30.1}"#), Refused::Payload);
        assert_eq!(refused(r#"{"type":"setpoint","id":1,"zone":3}"#), Refused::Payload);
        assert_eq!(refused(r#"{"type":"hold","id":1,"zone":3,"value":21,"minutes":0}"#), Refused::Payload);
        assert_eq!(refused(r#"{"type":"hold","id":1,"zone":3,"value":21,"minutes":1093}"#), Refused::Payload);
        assert_eq!(refused(r#"{"type":"mode","id":1,"zone":3,"mode":"off"}"#), Refused::Payload);
        for dropped in [r#"{"type":"setpoint","zone":3,"value":21}"#, r#"{"type":"mode","id":-1}"#, "[1]", ""] {
            assert_eq!(asks(dropped), Incoming::Nothing, "{dropped}");
        }
    }

    #[test]
    fn a_command_carried_out_is_answered_and_changes_the_zone() {
        use crate::config::Config;
        use crate::coordinator::tests::BOARD;
        use heatbus_protocol::units::DeciCelsius;
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let mut answer = |c: &mut Coordinator, text: &str| -> serde_json::Value {
            let Incoming::Ask(ask) = asks(text) else { panic!("{text}") };
            serde_json::from_slice(carry_out(&ask, c, &[], &mut out).unwrap()).unwrap()
        };
        let done = answer(&mut c, r#"{"type":"normal","id":7,"zone":2,"value":19.5}"#);
        assert_eq!(done, serde_json::json!({ "type": "result", "id": 7, "error": null }));
        assert_eq!(c.config().zones[2].manual_setpoint, DeciCelsius(195));
        let done = answer(&mut c, r#"{"type":"mode","id":8,"zone":2,"mode":"manual"}"#);
        assert_eq!(done["error"], serde_json::Value::Null);
        assert_eq!(c.config().zones[2].mode, ZoneMode::Manual);
        // No room unit to take a setpoint, and what was not understood.
        let refused = answer(&mut c, r#"{"type":"setpoint","id":9,"zone":2,"value":21}"#);
        assert_eq!(refused, serde_json::json!({ "type": "result", "id": 9, "error": "no_unit" }));
        assert_eq!(answer(&mut c, r#"{"type":"setpoint","id":10,"zone":2}"#)["error"], "invalid_payload");
    }
}
