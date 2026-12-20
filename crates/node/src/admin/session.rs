//! The admin page's session (§4.9; owner, 20.12.2026, `docs/notes/admin-page.md`):
//! a token the root signs and the browser keeps in a cookie, so the root
//! keeps no table of sessions and a restart logs nobody out.
//!
//! A token holds the time of its login and the time it was issued, both
//! in Unix seconds, signed with HMAC-SHA-256 under the root's session key
//! (32 bytes from its TRNG, kept in flash). It is good for [`IDLE_S`]
//! after it was issued and [`LIFE_S`] after its login; one older than
//! [`RENEW_S`] is answered with a fresh one ([`Session::renewal`]), so a
//! session ends 30 days after its last use and a year after its login.
//!
//! "Log out everywhere" and a new password drop the session key, and the
//! root makes another: every token signed before no longer checks. The
//! owner's decision named a counter in flash that every token carries;
//! a new key has the same effect with nothing to count (a proposal,
//! 20.12.2026).
//!
//! The cookie is `__Host-heatbus`: `HttpOnly; Secure; SameSite=Strict;
//! Path=/`, which the `__Host-` prefix makes a browser insist on.

use core::fmt::{self, Display, Formatter, Write};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::hmac::{self, Hmac, TAG_BYTES};

/// The session key's bytes.
pub const KEY_BYTES: usize = 32;
/// A session lapses this long after its token was issued, in seconds: 30
/// days after its last use.
pub const IDLE_S: u64 = 30 * DAY_S;
/// A session ends this long after its login, whatever its use, in seconds.
pub const LIFE_S: u64 = 365 * DAY_S;
/// A token older than this is renewed, in seconds.
pub const RENEW_S: u64 = DAY_S;
/// How far ahead of the clock a token may have been issued, in seconds:
/// the clock may have been set back a little since.
const AHEAD_S: u64 = 300;
const DAY_S: u64 = 86_400;

/// The cookie's name.
pub const COOKIE: &str = "__Host-heatbus";
/// The token's format, its first byte.
const VERSION: u8 = 1;
/// A token's bytes: its format, the login's and the issue's time (u64,
/// big-endian), the tag.
const TOKEN_BYTES: usize = 1 + 8 + 8 + TAG_BYTES;
/// A token's characters in the cookie: base64url, without padding.
pub const TOKEN_CHARS: usize = (TOKEN_BYTES * 4).div_ceil(3);

/// A session: when its login was, and when its token was issued, in Unix
/// seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Session {
    /// The login's time.
    pub login_s: u64,
    /// The token's time.
    pub issued_s: u64,
}

/// Why a token was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Refused {
    /// The clock is not set: a lifetime means nothing without the time.
    NoClock,
    /// It is no token of ours.
    Malformed,
    /// Its signature does not check: forged, or signed under a key since
    /// dropped (a logout everywhere, a new password).
    Signature,
    /// Its time has passed: [`IDLE_S`] since it was issued, or [`LIFE_S`]
    /// since its login.
    Lapsed,
    /// Issued after now: the clock was set back since.
    Ahead,
}

impl Display for Refused {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Refused::NoClock => "the clock is not set",
            Refused::Malformed => "not a session token",
            Refused::Signature => "the token's signature does not check",
            Refused::Lapsed => "the session has lapsed",
            Refused::Ahead => "the token was issued after now",
        })
    }
}

impl core::error::Error for Refused {}

/// The session key: signs tokens and checks them.
#[derive(Clone)]
pub struct Signer(Hmac);

impl Signer {
    /// The signer of `key`.
    pub fn new(key: &[u8; KEY_BYTES]) -> Signer {
        Signer(Hmac::new(key))
    }

    /// The token of `session`.
    pub fn token(&self, session: Session) -> Token {
        let mut bytes = [0; TOKEN_BYTES];
        bytes[0] = VERSION;
        bytes[1..9].copy_from_slice(&session.login_s.to_be_bytes());
        bytes[9..17].copy_from_slice(&session.issued_s.to_be_bytes());
        let tag = self.0.tag(&[&bytes[..17]]);
        bytes[17..].copy_from_slice(&tag);
        let mut text = [0; TOKEN_CHARS];
        let n = URL_SAFE_NO_PAD.encode_slice(bytes, &mut text).expect("TOKEN_CHARS holds a token's base64");
        debug_assert_eq!(n, TOKEN_CHARS);
        Token(text)
    }

    /// The session a login at `now_s` starts.
    pub fn login(&self, now_s: u64) -> Token {
        self.token(Session { login_s: now_s, issued_s: now_s })
    }

    /// The session `token`, the cookie's value, holds, if it is good at
    /// `now_s` (`None` while the clock is not set).
    pub fn check(&self, token: &str, now_s: Option<u64>) -> Result<Session, Refused> {
        let now_s = now_s.ok_or(Refused::NoClock)?;
        let mut bytes = [0; TOKEN_BYTES + 2];
        let n = (token.len() == TOKEN_CHARS)
            .then(|| URL_SAFE_NO_PAD.decode_slice(token, &mut bytes).ok())
            .flatten()
            .filter(|&n| n == TOKEN_BYTES && bytes[0] == VERSION)
            .ok_or(Refused::Malformed)?;
        let (signed, tag) = bytes[..n].split_at(17);
        if !hmac::equal(&self.0.tag(&[signed]), tag) {
            return Err(Refused::Signature);
        }
        let time = |at: usize| u64::from_be_bytes(signed[at..at + 8].try_into().unwrap_or_default());
        let session = Session { login_s: time(1), issued_s: time(9) };
        if session.issued_s > now_s.saturating_add(AHEAD_S) || session.login_s > session.issued_s {
            return Err(Refused::Ahead);
        }
        if now_s.saturating_sub(session.issued_s) >= IDLE_S || now_s.saturating_sub(session.login_s) >= LIFE_S {
            return Err(Refused::Lapsed);
        }
        Ok(session)
    }
}

impl Session {
    /// The session renewed at `now_s`, where its token is older than
    /// [`RENEW_S`]: its login's time kept.
    pub const fn renewal(&self, now_s: u64) -> Option<Session> {
        if now_s.saturating_sub(self.issued_s) >= RENEW_S {
            Some(Session { login_s: self.login_s, issued_s: now_s })
        } else {
            None
        }
    }

    /// Whether the session still holds at `now_s`, for a connection that
    /// stays open: a year from its login.
    pub const fn holds(&self, now_s: u64) -> bool {
        now_s.saturating_sub(self.login_s) < LIFE_S
    }
}

/// A token as the cookie holds it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Token([u8; TOKEN_CHARS]);

impl Token {
    /// The cookie's value.
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.0).unwrap_or_default()
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

/// The session's token in a request's `Cookie` header, if there is one.
pub fn cookie(header: &str) -> Option<&str> {
    header.split(';').filter_map(|pair| pair.trim().split_once('=')).find(|&(name, _)| name == COOKIE).map(|(_, v)| v)
}

/// The `Set-Cookie` line, CRLF ended, that keeps `token` for [`IDLE_S`];
/// with `None`, the one that clears the cookie (a logout).
pub fn write_set_cookie(out: &mut impl Write, token: Option<&Token>) -> fmt::Result {
    let (value, age) = token.map_or(("", 0), |t| (t.as_str(), IDLE_S));
    write!(out, "Set-Cookie: {COOKIE}={value}; Max-Age={age}; Path=/; Secure; HttpOnly; SameSite=Strict\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn signer() -> Signer {
        Signer::new(&[3; KEY_BYTES])
    }

    #[test]
    fn a_token_checks_under_its_own_key_only() {
        let token = signer().login(NOW);
        assert_eq!(token.as_str().len(), TOKEN_CHARS);
        assert_eq!(signer().check(token.as_str(), Some(NOW + 5)), Ok(Session { login_s: NOW, issued_s: NOW }));
        let other = Signer::new(&[4; KEY_BYTES]);
        assert_eq!(other.check(token.as_str(), Some(NOW)), Err(Refused::Signature), "a key dropped since");
    }

    #[test]
    fn a_token_changed_anywhere_is_refused() {
        let token = signer().login(NOW);
        let text = token.as_str();
        for i in 0..text.len() {
            let mut changed = text.as_bytes().to_vec();
            changed[i] = if changed[i] == b'A' { b'B' } else { b'A' };
            let changed = String::from_utf8(changed).unwrap();
            assert!(signer().check(&changed, Some(NOW)).is_err(), "character {i}");
        }
        assert_eq!(signer().check("", Some(NOW)), Err(Refused::Malformed));
        assert_eq!(signer().check(&"A".repeat(TOKEN_CHARS + 1), Some(NOW)), Err(Refused::Malformed));
        assert_eq!(signer().check(&"*".repeat(TOKEN_CHARS), Some(NOW)), Err(Refused::Malformed));
    }

    #[test]
    fn no_session_holds_without_the_clock() {
        assert_eq!(signer().check(signer().login(NOW).as_str(), None), Err(Refused::NoClock));
    }

    #[test]
    fn a_session_lapses_30_days_after_its_last_use_and_a_year_after_its_login() {
        let s = signer();
        let token = s.login(NOW);
        assert!(s.check(token.as_str(), Some(NOW + IDLE_S - 1)).is_ok());
        assert_eq!(s.check(token.as_str(), Some(NOW + IDLE_S)), Err(Refused::Lapsed));
        // Used every 20 days, renewed each time.
        let mut session = Session { login_s: NOW, issued_s: NOW };
        let mut now = NOW;
        while now + 20 * DAY_S < NOW + LIFE_S {
            now += 20 * DAY_S;
            let checked = s.check(s.token(session).as_str(), Some(now)).unwrap();
            session = checked.renewal(now).unwrap();
            assert_eq!(session.login_s, NOW);
        }
        assert_eq!(s.check(s.token(session).as_str(), Some(NOW + LIFE_S)), Err(Refused::Lapsed));
        assert!(!session.holds(NOW + LIFE_S));
        assert!(session.holds(NOW + LIFE_S - 1));
    }

    #[test]
    fn a_token_is_renewed_once_a_day_old() {
        let session = Session { login_s: NOW, issued_s: NOW };
        assert_eq!(session.renewal(NOW + RENEW_S - 1), None);
        assert_eq!(session.renewal(NOW + RENEW_S), Some(Session { login_s: NOW, issued_s: NOW + RENEW_S }));
    }

    #[test]
    fn a_token_from_the_future_is_refused() {
        let s = signer();
        assert!(s.check(s.login(NOW + AHEAD_S).as_str(), Some(NOW)).is_ok(), "a clock a little behind");
        assert_eq!(s.check(s.login(NOW + AHEAD_S + 1).as_str(), Some(NOW)), Err(Refused::Ahead));
        let odd = s.token(Session { login_s: NOW + 10, issued_s: NOW });
        assert_eq!(s.check(odd.as_str(), Some(NOW)), Err(Refused::Ahead), "a login after its token");
    }

    #[test]
    fn the_cookie_is_found_among_others() {
        assert_eq!(cookie("a=1; __Host-heatbus=xyz; b=2"), Some("xyz"));
        assert_eq!(cookie("__Host-heatbus=xyz"), Some("xyz"));
        assert_eq!(cookie("heatbus=xyz; x__Host-heatbus=1"), None);
        assert_eq!(cookie(""), None);
    }

    #[test]
    fn the_cookie_is_kept_from_scripts_and_other_sites() {
        let token = signer().login(NOW);
        let mut line = String::new();
        write_set_cookie(&mut line, Some(&token)).unwrap();
        assert_eq!(
            line,
            format!(
                "Set-Cookie: __Host-heatbus={}; Max-Age=2592000; Path=/; Secure; HttpOnly; SameSite=Strict\r\n",
                token.as_str()
            )
        );
        let mut line = String::new();
        write_set_cookie(&mut line, None).unwrap();
        assert!(line.starts_with("Set-Cookie: __Host-heatbus=; Max-Age=0;"), "{line}");
        assert_eq!(format!("{token:?}"), "Token(..)");
    }
}
