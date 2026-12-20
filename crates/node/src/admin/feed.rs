//! The live feed's messages (§4.9; a proposal, 20.12.2026): JSON text
//! frames, each an object whose `type` says what it is, as MQTT's payloads
//! are JSON (`crate::mqtt::json`). The first is [`hello`] when the feed
//! opens; then [`clock`] each second, which is all the feed carries until
//! the page's views come (`docs/notes/admin-page.md`, "The order of
//! work"): the readings, the zones, the tree and the rollout join it as
//! types of their own, so the page ignores a type it does not know.
//!
//! What the page sends is read by [`incoming`]: for now it sends nothing
//! the root acts on, but the control frames are answered.

use crate::clock::UNIX_2000_S;
use crate::mqtt::json::Json;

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
    /// Nothing: a pong, or a message the root does not act on yet.
    Nothing,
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
        Opcode::Pong | Opcode::Text => Incoming::Nothing,
    }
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
        assert_eq!(incoming(&frame(Opcode::Text), b"{}"), Incoming::Nothing);
        assert_eq!(incoming(&frame(Opcode::Text), &[0xC5, 0x41]), Incoming::Close(Close::InvalidText));
    }
}
