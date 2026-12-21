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
//! - `mode`: `mode`, `auto` or `manual`;
//! - `read_week`: nothing more; its result carries the zone's week as
//!   `cells` ([`WEEK_CHARS`] characters: the grid's 336 bytes,
//!   `heatbus_control::schedule`, Monday 00:00 first, in base64);
//! - `week`: `cells`, the zone's whole week as `read_week` gives it, in
//!   one message, so a week is never half another. Nothing else edits a
//!   week but a tool on the bus (§4.9; owner, 20.12.2026).
//!
//! And of the rollout (§12.7) and the page itself, with no `zone`:
//!
//! - `rollout_pause`: `pause`, `true` to hold the rollout, `false` to let
//!   it run, as a write of the root's `rollout_pause`;
//! - `rollout_retry`: lifts a halted rollout, as a write that changes
//!   `rollout_retry`;
//! - `layout`: sets the rooms' groups and their order (`crate::layout`) to
//!   the message's `layout`, whole as the watcher's `layout` message
//!   carries it, so it is never half another;
//! - `release_stop`: drops the release being uploaded
//!   (`crate::update::upload`), `no_upload` where there is none to drop.
//!
//! The answer is [`carry_out`]'s `{"type":"result","id":…,"error":…}`,
//! `error` `null` where it was done, else why not, a
//! [`Refused`]'s name (`unknown_topic` for a type the root does not
//! know). Done means taken: what it changed comes with the zone's next
//! message, once the room unit has it. A message without an `id` cannot be
//! answered and is dropped.
//!
//! An [`Ask`] is kept small, as the firmware's task holds it across a
//! send: a week's cells and a layout are read from the message itself when
//! it is carried out.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use heatbus_control::schedule::{self, Grid};
use heatbus_registers::enums::ZoneMode;

use crate::baseline::ZoneCommand;
use crate::clock::UNIX_2000_S;
use crate::config::ZONES;
use crate::coordinator::Coordinator;
use crate::layout::{self, Layout};
use crate::mqtt::command::{self, Command, Refused, field};
use crate::mqtt::json::Json;
use crate::mqtt::publish;
use crate::poll::Port;
use crate::update::Receiver;

use super::session::Session;
use super::websocket::{Close, Frame, Opcode};

/// The longest message the root sends: a coordinator with every channel a
/// board can have, every error flag and the longest path is the longest
/// (`watch`'s `the_longest_coordinator_fits`), then a week read.
pub const MAX_MESSAGE: usize = 576;

/// A week's characters in a message: its cells in base64, with no padding
/// to take.
pub const WEEK_CHARS: usize = schedule::CELLS / 3 * 4;
const _: () = assert!(schedule::CELLS.is_multiple_of(3), "a week's base64 has no padding");

/// A layout's characters in a message: its bytes in base64, with no
/// padding to take.
pub const LAYOUT_CHARS: usize = layout::BYTES / 3 * 4;
const _: () = assert!(layout::BYTES.is_multiple_of(3), "a layout's base64 has no padding");

/// The rooms' groups and their order, whole, as the page sends it back: the
/// message `layout`, sent as the feed opens and when it changes.
pub fn layout<'a>(out: &'a mut [u8], layout: &Layout) -> Option<&'a [u8]> {
    let mut text = [0; LAYOUT_CHARS];
    let n = STANDARD.encode_slice(layout.bytes(), &mut text).ok()?;
    let mut json = Json::new(out);
    json.open().key("type").string("layout").key("layout").string(core::str::from_utf8(text.get(..n)?).ok()?).close();
    json.finish()
}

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
    /// What it asks for, or why that cannot be.
    pub asked: Result<Asked, Refused>,
}

/// What a message asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Asked {
    /// A zone's everyday control, MQTT's command.
    Command(Command),
    /// Zone `k`'s week, in the result.
    ReadWeek(usize),
    /// Zone `k`'s week set to the message's `cells`.
    Week(usize),
    /// The rollout held, or let run.
    PauseRollout(bool),
    /// A halted rollout lifted.
    RetryRollout,
    /// The release being uploaded dropped.
    StopRelease,
    /// The rooms' layout set to the message's `layout`.
    Layout,
}

/// What the message `text` asks; `None` where it has no `id`.
fn ask(text: &str) -> Option<Ask> {
    let text = text.trim();
    let id = field(text, "id")?.parse().ok()?;
    Some(Ask { id, asked: asked(text) })
}

/// The string member `key` of the flat JSON object `text`.
fn string<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    field(text, key).and_then(|v| v.strip_prefix('"')?.strip_suffix('"'))
}

/// The week in the message `text`, white space around it or not, as
/// [`ask`] reads it: its `cells`, every one a value or empty.
fn week(text: &str) -> Option<Grid> {
    let mut grid = Grid::EMPTY;
    let cells = string(text.trim(), "cells").filter(|cells| cells.len() == WEEK_CHARS)?;
    let n = STANDARD.decode_slice(cells, &mut grid.0).ok()?;
    (n == schedule::CELLS && grid.0.iter().all(|&c| schedule::valid(c))).then_some(grid)
}

/// The layout in the message `text`, as [`week`] reads its week: every
/// name and place valid.
fn layout_in(text: &str) -> Option<Layout> {
    let mut bytes = [0; layout::BYTES];
    let chars = string(text.trim(), "layout").filter(|chars| chars.len() == LAYOUT_CHARS)?;
    let n = STANDARD.decode_slice(chars, &mut bytes).ok()?;
    (n == layout::BYTES).then(|| Layout::from_bytes(&bytes))?
}

/// What the message `text` asks for.
fn asked(text: &str) -> Result<Asked, Refused> {
    let string = |key| string(text, key);
    let kind = string("type").ok_or(Refused::Topic)?;
    match kind {
        "layout" => return Ok(Asked::Layout),
        "release_stop" => return Ok(Asked::StopRelease),
        "rollout_retry" => return Ok(Asked::RetryRollout),
        "rollout_pause" => {
            return match field(text, "pause") {
                Some("true") => Ok(Asked::PauseRollout(true)),
                Some("false") => Ok(Asked::PauseRollout(false)),
                _ => Err(Refused::Payload),
            };
        }
        "setpoint" | "hold" | "end_hold" | "normal" | "mode" | "read_week" | "week" => {}
        _ => return Err(Refused::Topic),
    }
    let k = field(text, "zone").and_then(|z| z.parse::<usize>().ok()).filter(|&k| k < ZONES).ok_or(Refused::Zone)?;
    let value = || command::setpoint(field(text, "value").ok_or(Refused::Payload)?);
    Ok(Asked::Command(match kind {
        "read_week" => return Ok(Asked::ReadWeek(k)),
        "week" => return Ok(Asked::Week(k)),
        "setpoint" => Command::Setpoint(k, ZoneCommand::Set(value()?)),
        "hold" => {
            let seconds = command::hold_seconds(field(text, "minutes"))?;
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
    }))
}

/// Carry out what `ask` asks on `c` with its `ports` and its `update`, and write its
/// `result` into `out` (at least [`MAX_MESSAGE`]). `message` is the
/// frame's payload the ask was read from ([`incoming`]). The caller then
/// has [`Coordinator::advance`] called where the coordinator
/// [`Coordinator::has_news`].
pub fn carry_out<'a>(
    ask: &Ask,
    message: &[u8],
    c: &mut Coordinator,
    ports: &[Port],
    update: &mut Receiver,
    out: &'a mut [u8],
) -> Option<&'a [u8]> {
    let done = |done: bool, why| if done { Ok(None) } else { Err(why) };
    let cells = ask.asked.and_then(|asked| match asked {
        Asked::Command(command) => publish::carry_out(c, ports, command).map(|()| None),
        Asked::ReadWeek(k) => c.config().zones.get(k).map(|zone| Some(&zone.grid)).ok_or(Refused::Zone),
        Asked::Week(k) => {
            let grid = core::str::from_utf8(message).ok().and_then(week).ok_or(Refused::Payload)?;
            done(c.set_week(k, &grid), Refused::Zone)
        }
        Asked::PauseRollout(pause) => {
            c.pause_rollout(pause);
            Ok(None)
        }
        Asked::RetryRollout => {
            c.retry_rollout();
            Ok(None)
        }
        Asked::Layout => {
            let layout = core::str::from_utf8(message).ok().and_then(layout_in).ok_or(Refused::Payload)?;
            c.set_layout(&layout);
            Ok(None)
        }
        Asked::StopRelease => done(update.stop_upload(), Refused::NoUpload),
    });
    let mut json = Json::new(out);
    json.open().key("type").string("result").key("id").int(ask.id.into()).key("error");
    match cells {
        Err(why) => {
            json.string(why.name());
        }
        Ok(None) => {
            json.null();
        }
        Ok(Some(grid)) => {
            let mut text = [0; WEEK_CHARS];
            let n = STANDARD.encode_slice(grid.0, &mut text).ok()?;
            json.null().key("cells").string(core::str::from_utf8(text.get(..n)?).ok()?);
        }
    }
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
            Incoming::Ask(ask) => (ask.id, ask.asked),
            other => panic!("{text}: {other:?}"),
        };
        assert_eq!(
            command(r#"{"type":"setpoint","id":1,"zone":3,"value":21.5}"#),
            (1, Ok(Asked::Command(Command::Setpoint(3, ZoneCommand::Set(DeciCelsius(215))))))
        );
        assert_eq!(
            command(r#"{ "type": "hold", "id": 2, "zone": 0, "value": 19, "minutes": 120 }"#),
            (2, Ok(Asked::Command(Command::Setpoint(0, ZoneCommand::Hold { value: DeciCelsius(190), seconds: 7200 }))))
        );
        assert_eq!(
            command(r#"{"type":"end_hold","id":3,"zone":47}"#),
            (3, Ok(Asked::Command(Command::Setpoint(47, ZoneCommand::EndHold))))
        );
        assert_eq!(
            command(r#"{"type":"normal","id":4,"zone":2,"value":20}"#),
            (4, Ok(Asked::Command(Command::Normal(2, DeciCelsius(200)))))
        );
        assert_eq!(
            command(r#"{"type":"mode","id":4294967295,"zone":2,"mode":"manual"}"#),
            (u32::MAX, Ok(Asked::Command(Command::Mode(2, ZoneMode::Manual))))
        );
        assert_eq!(
            command(r#"{"type":"mode","id":5,"zone":2,"mode":"auto"}"#).1,
            Ok(Asked::Command(Command::Mode(2, ZoneMode::Auto)))
        );
    }

    #[test]
    fn what_the_page_cannot_ask_is_refused_by_name_or_dropped() {
        let refused = |text| match asks(text) {
            Incoming::Ask(Ask { asked: Err(why), .. }) => why,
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
            serde_json::from_slice(carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), &mut out).unwrap())
                .unwrap()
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

    #[test]
    fn an_upload_is_stopped_from_the_feed_and_none_is_refused() {
        use crate::config::Config;
        use crate::coordinator::tests::BOARD;
        let (mut c, mut update) = (Coordinator::new(&BOARD, Config::DEFAULT), Receiver::new());
        let mut out = [0; MAX_MESSAGE];
        let text = r#"{"type":"release_stop","id":4}"#;
        let Incoming::Ask(ask) = asks(text) else { panic!("{text}") };
        assert_eq!(ask.asked, Ok(Asked::StopRelease));
        let result = carry_out(&ask, text.as_bytes(), &mut c, &[], &mut update, &mut out).unwrap();
        assert_eq!(result, br#"{"type":"result","id":4,"error":"no_upload"}"#);
    }

    /// A week as the page sends it.
    fn cells(grid: &Grid) -> String {
        let mut text = [0; WEEK_CHARS];
        let n = STANDARD.encode_slice(grid.0, &mut text).unwrap();
        String::from_utf8(text[..n].to_vec()).unwrap()
    }

    #[test]
    fn a_week_is_set_whole_and_read_back() {
        use crate::config::Config;
        use crate::coordinator::tests::BOARD;
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let mut answer = |c: &mut Coordinator, text: &str| -> serde_json::Value {
            let Incoming::Ask(ask) = asks(text) else { panic!("{text}") };
            serde_json::from_slice(carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), &mut out).unwrap())
                .unwrap()
        };
        let empty = answer(&mut c, r#"{"type":"read_week","id":1,"zone":2}"#);
        assert_eq!(empty, serde_json::json!({ "type": "result", "id": 1, "error": null, "cells": "/".repeat(448) }));
        // Tuesday 06:00 to 07:00 at 21.0 °C.
        let mut grid = Grid::EMPTY;
        grid.0[60..62].fill(160);
        let set = format!(r#"{{"type":"week","id":2,"zone":2,"cells":"{}"}}"#, cells(&grid));
        assert_eq!(answer(&mut c, &set), serde_json::json!({ "type": "result", "id": 2, "error": null }));
        assert_eq!((c.config().zones[2].grid, c.schedule_version(2)), (grid, 1));
        assert_eq!(c.config().zones[1].grid, Grid::EMPTY, "the other zones' weeks are their own");
        assert_eq!(answer(&mut c, &set)["error"], serde_json::Value::Null);
        assert_eq!(c.schedule_version(2), 1, "the same week is no change");
        let read = answer(&mut c, r#"{"type":"read_week","id":4294967295,"zone":2}"#);
        assert_eq!(read["cells"], cells(&grid));
        // White space around a message counts for nothing, as for every other ask (review, 21.12.2026).
        let padded = format!(" {{\"type\":\"week\",\"id\":5,\"zone\":1,\"cells\":\"{}\"}}\n", cells(&grid));
        assert_eq!(answer(&mut c, &padded)["error"], serde_json::Value::Null);
        assert_eq!(c.config().zones[1].grid, grid);
    }

    #[test]
    fn a_week_that_is_not_one_is_refused_and_nothing_changes() {
        use crate::config::Config;
        use crate::coordinator::tests::BOARD;
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let mut reserved = Grid::EMPTY;
        reserved.0[5] = 251;
        let whole = cells(&Grid::EMPTY);
        for bad in [&cells(&reserved), &whole[4..], &format!("{whole}AAAA"), &whole.replace('/', "!"), ""] {
            let text = format!(r#"{{"type":"week","id":3,"zone":0,"cells":"{bad}"}}"#);
            let Incoming::Ask(ask) = asks(&text) else { panic!("{text}") };
            let result: serde_json::Value = serde_json::from_slice(
                carry_out(&ask, text.as_bytes(), &mut c, &[], &mut Receiver::new(), &mut out).unwrap(),
            )
            .unwrap();
            assert_eq!(result["error"], "invalid_payload", "{bad}");
        }
        let Incoming::Ask(ask) = asks(r#"{"type":"week","id":3,"zone":0}"#) else { panic!() };
        assert_eq!(ask.asked, Ok(Asked::Week(0)));
        assert_eq!(c.schedule_version(0), 0);
        let Incoming::Ask(ask) = asks(r#"{"type":"read_week","id":3,"zone":48}"#) else { panic!() };
        assert_eq!(ask.asked, Err(Refused::Zone));
    }

    #[test]
    fn the_layout_is_set_whole_and_told_as_it_was_sent() {
        use crate::config::Config;
        use crate::name::Name;
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, Config::DEFAULT);
        let mut told = [0; MAX_MESSAGE];
        let mut wanted = Layout::DEFAULT;
        wanted.set_group(0, Name::of("Parter \"A\", {dół}").unwrap(), &[3, 1]).unwrap();
        let told: serde_json::Value = serde_json::from_slice(layout(&mut told, &wanted).unwrap()).unwrap();
        assert_eq!(told["type"], "layout");
        let mut out = [0; MAX_MESSAGE];
        let mut answer = |c: &mut Coordinator, text: &str| -> serde_json::Value {
            let ask = ask(text).unwrap();
            serde_json::from_slice(carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), &mut out).unwrap())
                .unwrap()
        };
        let chars = told["layout"].as_str().unwrap();
        // The longest `id`: the page's longest message the root takes.
        let text = format!(r#"{{"type":"layout","layout":"{chars}","id":4294967295}}"#);
        assert!(text.len() <= MAX_MESSAGE);
        assert_eq!(answer(&mut c, &text)["error"], serde_json::Value::Null);
        assert_eq!(c.config().layout, wanted);
        let changes = c.take_changes();
        assert!(changes.layout() && !changes.network() && !changes.own() && !changes.house());
        answer(&mut c, &text);
        assert!(c.take_changes().is_empty(), "the same again is no change");
        // Its last three bytes with zone 47 in a ninth group.
        let ninth = format!("{}AAkA", &chars[..LAYOUT_CHARS - 4]);
        for bad in [&chars[4..], &ninth, &chars.replace('A', "!"), ""] {
            let text = format!(r#"{{"type":"layout","id":1,"layout":"{bad}"}}"#);
            assert_eq!(answer(&mut c, &text)["error"], "invalid_payload", "{bad}");
        }
        assert_eq!(answer(&mut c, r#"{"type":"layout","id":1}"#)["error"], "invalid_payload");
        assert_eq!(c.config().layout, wanted);
    }

    #[test]
    fn the_rollout_is_held_let_run_and_tried_again_from_the_page() {
        let mut c = Coordinator::new(&crate::coordinator::tests::BOARD, crate::config::Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let mut send = |c: &mut Coordinator, text: &str| -> serde_json::Value {
            let ask = ask(text).unwrap();
            serde_json::from_slice(carry_out(&ask, text.as_bytes(), c, &[], &mut Receiver::new(), &mut out).unwrap())
                .unwrap()
        };
        let done = serde_json::json!({ "type": "result", "id": 1, "error": null });
        assert_eq!(send(&mut c, r#"{"type":"rollout_pause","pause":true,"id":1}"#), done);
        assert!(c.rollout_paused());
        assert_eq!(send(&mut c, r#"{"type":"rollout_pause","pause":false,"id":1}"#), done);
        assert!(!c.rollout_paused());
        assert_eq!(send(&mut c, r#"{"type":"rollout_pause","id":1}"#)["error"], "invalid_payload");
        assert_eq!(send(&mut c, r#"{"type":"rollout_pause","pause":1,"id":1}"#)["error"], "invalid_payload");
        let before = c.rollout_retry();
        assert_eq!(send(&mut c, r#"{"type":"rollout_retry","id":1}"#), done);
        assert_eq!(c.rollout_retry(), before.wrapping_add(1), "a change of the counter lifts a halt");
    }

    /// The longest result: a week read under the longest `id`.
    #[test]
    fn a_week_read_fits_a_message() {
        use crate::config::Config;
        use crate::coordinator::tests::BOARD;
        let mut c = Coordinator::new(&BOARD, Config::DEFAULT);
        let mut out = [0; MAX_MESSAGE];
        let ask = Ask { id: u32::MAX, asked: Ok(Asked::ReadWeek(47)) };
        let text = carry_out(&ask, b"", &mut c, &[], &mut Receiver::new(), &mut out).expect("it fits");
        assert!(text.len() <= MAX_MESSAGE && text.len() > WEEK_CHARS);
    }
}
