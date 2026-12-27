//! The admin page's server, sans-I/O (§4.9; owner, 20.12.2026,
//! `docs/notes/admin-page.md`): what each request is answered with, the
//! login and its limit, the session, and the live feed's WebSocket.
//!
//! - [`password`]: the password, kept as PBKDF2 of it, and the limit on
//!   wrong ones.
//! - [`session`]: the signed token in the session's cookie.
//! - [`websocket`]: the feed's frames; [`feed`]: its messages; [`watch`]:
//!   what it shows of the tree.
//! - [`hmac`]: HMAC-SHA-256 and PBKDF2, under both.
//! - [`page`]: the page's files, the app's bundle.
//! - [`certificate`]: a certificate of the owner's own to serve it under.
//!
//! **What is served** ([`Route`]): the page's files to anyone (they are
//! this repository's code, with no secret in them); `POST /login` with the
//! password as a form (`password=…`), which sets the cookie;
//! `POST /logout`, which clears it; `POST /logout-everywhere`, after which
//! no token signed before checks; `POST /password` with the current password
//! and the next as a form (`password=…&new=…`), after which only the browser
//! that sent it is logged in; `GET /session`, 204 while the session
//! holds (renewing the cookie when it is a day old) and 401 when not, so
//! the page knows whether to show the login before it opens the feed,
//! whose refusal a browser hides from it; `GET /feed`, the WebSocket;
//! `POST /release/check` with a release file's head as its body, 204 where
//! the root would take the release now; and `POST /release` with the whole
//! file (`crate::update::upload`), 204 once it is in flash and checked, the
//! root then restarting into it. The check comes first because a refusal of
//! 1.5 MB still being sent reaches no browser. `POST /certificate` with the
//! owner's certificate and its key as PEM, 204 once it is stored, and
//! `POST /certificate/remove`, 204 once it is gone, the root then serving
//! its own again.
//!
//! **Every change and the feed check `Origin`** ([`same_origin`]): a
//! browser attaches the cookie by itself and lets any page open a
//! WebSocket, so without it any page open on the LAN could drive the
//! root. `SameSite=Strict` covers most of it; this covers the rest.
//!
//! **The platform's contract:** read a request's head and parse it
//! (`crate::http::Head`), read [`Server::body`] bytes of body, then ask
//! [`Server::answer`] with the time, the session key and the password's
//! hash; write the [`Answer`] ([`Answer::write`]), or for
//! [`Answer::Page`] the page's file ([`page`]), or [`Error::NotFound`]. [`Answer::LoggedOutEverywhere`]
//! asks it to drop the session key, [`Answer::ChangePassword`] to hash the
//! next password, keep it with a new session key
//! (`Coordinator::change_admin_password`) and answer [`Answer::LoggedIn`]
//! with that key's token, [`Answer::CheckRelease`] and
//! [`Answer::TakeRelease`] to check or take a release and answer with
//! [`Answer::Taken`] or [`Error::Release`], [`Answer::TakeCertificate`] and
//! [`Answer::RemoveCertificate`] to answer with [`Answer::Taken`] or
//! [`Error::Certificate`], [`Answer::Feed`] to turn the
//! connection into the feed, rechecking each second that the key it was
//! opened under is still the one ([`session::Session::holds`]). The login
//! checks the password, which takes 0.59 s on the RP2350 (`password`), and a
//! change of it takes that twice: the platform answers on a core that can
//! spare it.

use core::fmt::{self, Write};

use crate::http::{Head, Security};
use crate::text::Text;
use crate::update::upload::{MAX_HEAD, Refused};

pub mod certificate;
pub mod feed;
pub mod hmac;
pub mod page;
pub mod password;
pub mod session;
pub mod watch;
pub mod websocket;

use password::{Attempts, PasswordHash};
use session::{Session, Signer, Token};

/// The longest body read before the answer: a change of the password, every
/// byte of both percent-encoded.
pub const MAX_BODY: usize = "password=&new=".len() + 2 * 3 * password::MAX_BYTES;
const _: () = assert!(MAX_BODY >= MAX_HEAD, "a release file's head fits");

/// What a request asks for, by its method and path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Route {
    /// One of the page's files: any other `GET` or `HEAD`.
    Page,
    /// `POST /login`.
    Login,
    /// `POST /logout`.
    Logout,
    /// `POST /logout-everywhere`.
    LogoutEverywhere,
    /// `POST /password`.
    Password,
    /// `GET /session`.
    Session,
    /// `GET /feed`.
    Feed,
    /// `GET /place/` and eight hex digits: the source file whose path has
    /// that hash ([`crate::crash::file_hash`]).
    Place(u32),
    /// `POST /release/check`.
    CheckRelease,
    /// `POST /release`.
    TakeRelease,
    /// `POST /certificate`.
    TakeCertificate,
    /// `POST /certificate/remove`.
    RemoveCertificate,
    /// Any other method, or a `POST` elsewhere.
    NotAllowed,
}

impl Route {
    /// The route of `head`, by its method and its path (its query
    /// dropped).
    pub fn of(head: &Head<'_>) -> Route {
        let path = head.target.split_once('?').map_or(head.target, |(p, _)| p);
        match (head.method, path) {
            ("POST", "/login") => Route::Login,
            ("POST", "/logout") => Route::Logout,
            ("POST", "/logout-everywhere") => Route::LogoutEverywhere,
            ("POST", "/password") => Route::Password,
            ("POST", "/release/check") => Route::CheckRelease,
            ("POST", "/release") => Route::TakeRelease,
            ("POST", "/certificate") => Route::TakeCertificate,
            ("POST", "/certificate/remove") => Route::RemoveCertificate,
            ("GET", "/session") => Route::Session,
            ("GET", "/feed") => Route::Feed,
            ("GET", path) if place(path).is_some() => place(path).map_or(Route::Page, Route::Place),
            ("GET" | "HEAD", _) => Route::Page,
            _ => Route::NotAllowed,
        }
    }
}

/// The hash `path` asks the file of: `/place/` and eight hex digits.
fn place(path: &str) -> Option<u32> {
    let digits = path.strip_prefix("/place/")?;
    // A sign is no digit, though the parser would take one.
    if digits.len() != 8 || !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

/// Whether `head` comes from a page of the root's own origin: its
/// `Origin` is `https://` and the host it was sent to, as a proxy passes
/// it on (`X-Forwarded-Host`) or as it came (`Host`). A browser sends
/// `Origin` with every `POST` and WebSocket, and a page cannot set it. A
/// page of another origin can set `X-Forwarded-Host` only after a CORS
/// preflight, which the server refuses (`OPTIONS` is 405, with no
/// `Access-Control-*` header): that is what this rule rests on. A form and
/// a WebSocket cannot set it at all.
pub fn same_origin(head: &Head<'_>) -> bool {
    let host = head.forwarded_host.or(head.host);
    match (head.origin.and_then(|o| o.strip_prefix("https://")), host) {
        (Some(origin), Some(host)) => !host.is_empty() && origin.eq_ignore_ascii_case(host),
        _ => false,
    }
}

/// The password the field `name` of a form
/// (`application/x-www-form-urlencoded`) carries, decoded into `out`; `None`
/// where it carries none, or one too long or not UTF-8.
pub fn form_password<'a>(body: &[u8], name: &str, out: &'a mut [u8; password::MAX_BYTES]) -> Option<&'a str> {
    let value = body.split(|&b| b == b'&').find_map(|pair| pair.strip_prefix(name.as_bytes())?.strip_prefix(b"="))?;
    let mut n = 0;
    let mut bytes = value.iter();
    while let Some(&b) = bytes.next() {
        let byte = match b {
            b'+' => b' ',
            b'%' => {
                let hex = |b: Option<&u8>| char::from(*b?).to_digit(16);
                let (hi, lo) = (hex(bytes.next())?, hex(bytes.next())?);
                u8::try_from(hi << 4 | lo).ok()?
            }
            b => b,
        };
        *out.get_mut(n)? = byte;
        n += 1;
    }
    core::str::from_utf8(&out[..n]).ok()
}

/// What the server knows when it answers: the time, the session key, the
/// password.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    /// Now, in ms on the platform's clock.
    pub now_ms: u64,
    /// Now, in Unix seconds, while the clock is set.
    pub now_s: Option<u64>,
    /// The session key's signer, once the root has a key.
    pub signer: Option<&'a Signer>,
    /// The password, once one is set.
    pub password: Option<&'a PasswordHash>,
}

/// What a request is answered with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The page's file: the platform's to serve.
    Page,
    /// The password was right, or is changed: 204, and the session's cookie.
    LoggedIn(Token),
    /// 204, the cookie cleared.
    LoggedOut,
    /// 204, the cookie cleared; the platform drops the session key.
    LoggedOutEverywhere,
    /// The current password was right, and this is the next: the platform's
    /// to hash and keep, and to answer [`Answer::LoggedIn`].
    ChangePassword(Text<{ password::MAX_BYTES }>),
    /// 204: the session holds; its cookie renewed where it is a day old.
    Session(Option<Token>),
    /// 101: the connection becomes the feed, for `session`.
    Feed {
        /// The session it is opened for.
        session: Session,
        /// `Sec-WebSocket-Accept`.
        accept: [u8; websocket::ACCEPT_CHARS],
        /// The session's cookie renewed, where it is a day old.
        renewed: Option<Token>,
    },
    /// The body is a release file's head: the platform's to check, and to
    /// answer [`Answer::Taken`] where the root would take the release now.
    CheckRelease,
    /// The body, not read yet, is a release file: the platform's to take,
    /// for `session`, which must still hold as the root restarts into it.
    TakeRelease {
        /// The session it is sent for.
        session: Session,
        /// The file's bytes, the body's length.
        size: usize,
    },
    /// The body, not read yet, is a certificate and its key as PEM
    /// ([`certificate::Bundle`]): the platform's to take, for `session`,
    /// which must still hold once it came.
    TakeCertificate {
        /// The session it is sent for.
        session: Session,
        /// The body's length, at most [`certificate::MAX_PEM`].
        size: usize,
    },
    /// The owner's certificate is the platform's to forget.
    RemoveCertificate,
    /// The source file whose path has this hash is asked for: the
    /// platform's to find in the image it runs ([`crate::crash::find_file`])
    /// and to answer with [`write_place`].
    Place(u32),
    /// 204: the release would be taken, or is; or the certificate is, or is
    /// gone.
    Taken,
    /// An error, with no body but its reason.
    Error(Error),
}

/// Why a request was refused: its status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Error {
    /// 400: not a request the route takes (a feed without a WebSocket's
    /// headers, a login without a password).
    BadRequest,
    /// 401: no session, or one that no longer holds; or a wrong password.
    Unauthorized,
    /// 422: the current password given for a change of it is wrong. Not 401,
    /// which says that the session ended.
    WrongPassword,
    /// 400: a password the page does not take ([`password::valid`]).
    BadPassword,
    /// 403: from another origin.
    Forbidden,
    /// 404: none of the page's files ([`page::find`]).
    NotFound,
    /// 405: a method the path does not take.
    NotAllowed,
    /// 413: a body longer than [`MAX_BODY`].
    TooLarge,
    /// 429: too many wrong passwords; the next may be tried in this many
    /// seconds.
    Wait(u64),
    /// 503: no password is set, so nobody can log in.
    NoPassword,
    /// 503: the clock is not set, so no session can be started or checked
    /// (a proposal, 20.12.2026: a token's lifetime means nothing without
    /// the time, and one issued without it could not be checked later).
    NoClock,
    /// 503: the session key is being made, within a second of a start or
    /// of the last one's drop.
    NoKey,
    /// 426: a WebSocket of a version other than 13.
    Version,
    /// A release not taken: 422 for what is wrong with the file, 413 where
    /// it does not fit, 409 for what is under way, 500 for the flash.
    Release(Refused),
    /// A certificate not taken: 422 for what is wrong with it, 413 where it
    /// is too long, 409 while another is taken, 500 for the flash.
    Certificate(certificate::Refused),
}

impl Error {
    /// The status line's code and reason.
    pub const fn status(self) -> &'static str {
        match self {
            Error::BadRequest | Error::BadPassword => "400 Bad Request",
            Error::Unauthorized => "401 Unauthorized",
            Error::WrongPassword => "422 Unprocessable Content",
            Error::Forbidden => "403 Forbidden",
            Error::NotFound => "404 Not Found",
            Error::NotAllowed => "405 Method Not Allowed",
            Error::TooLarge => "413 Content Too Large",
            Error::Wait(_) => "429 Too Many Requests",
            Error::NoPassword | Error::NoClock | Error::NoKey => "503 Service Unavailable",
            Error::Version => "426 Upgrade Required",
            Error::Release(refused) => match refused {
                Refused::NotRelease | Refused::Length | Refused::Signature | Refused::Damaged => {
                    "422 Unprocessable Content"
                }
                Refused::TooLarge => "413 Content Too Large",
                Refused::Trial | Refused::Busy | Refused::Overtaken => "409 Conflict",
                Refused::Flash => "500 Internal Server Error",
            },
            Error::Certificate(refused) => match refused {
                certificate::Refused::TooLong => "413 Content Too Large",
                certificate::Refused::Busy => "409 Conflict",
                certificate::Refused::Flash => "500 Internal Server Error",
                _ => "422 Unprocessable Content",
            },
        }
    }

    /// The body: what the page shows of it.
    pub const fn reason(self) -> &'static str {
        match self {
            Error::BadRequest => "bad request",
            Error::Unauthorized => "not logged in, or a wrong password",
            Error::WrongPassword => "that is not the current password",
            Error::BadPassword => "a password has 8 to 64 bytes and no control characters",
            Error::Forbidden => "from another site",
            Error::NotFound => "no such page",
            Error::NotAllowed => "not allowed here",
            Error::TooLarge => "too long",
            Error::Wait(_) => "too many wrong passwords: wait",
            Error::NoPassword => "no password is set: set one with `heatbus network --admin-password`",
            Error::NoClock => "the coordinator's clock is not set yet: `heatbus clock --set` sets it",
            Error::NoKey => "the coordinator is making its session key: try again in a second",
            Error::Version => "a WebSocket of version 13 only",
            Error::Release(refused) => refused.reason(),
            Error::Certificate(refused) => refused.reason(),
        }
    }
}

/// The admin page's server: what it keeps between requests, which is
/// only the count of wrong passwords.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Server {
    attempts: Attempts,
}

impl Server {
    /// A server that has seen no wrong password.
    pub const NEW: Server = Server { attempts: Attempts::NEW };

    /// The body's bytes to read for `head` before [`Server::answer`]:
    /// `Err` where it is too long to take. None of a release's
    /// ([`Answer::TakeRelease`]) or a certificate's, which are taken as they
    /// come.
    pub fn body(head: &Head<'_>) -> Result<usize, Error> {
        if matches!(Route::of(head), Route::TakeRelease | Route::TakeCertificate) {
            return Ok(0);
        }
        if head.content_length > MAX_BODY { Err(Error::TooLarge) } else { Ok(head.content_length) }
    }

    /// Whether the connection ends with the answer to `head`: where it asks
    /// for that, and where not all of its body is read ([`Server::body`]).
    /// What is left of a body would be read as the next request, one that
    /// another site's page could write whole, its `Origin` included
    /// (review, 21.12.2026).
    pub fn closes(head: &Head<'_>) -> bool {
        head.close || Server::body(head) != Ok(head.content_length)
    }

    /// The answer to `head` with its `body`, in `cx`.
    pub fn answer(&mut self, head: &Head<'_>, body: &[u8], cx: &Context<'_>) -> Answer {
        let route = Route::of(head);
        // Every route but those that only read.
        let changes = !matches!(route, Route::Page | Route::Session | Route::Place(_) | Route::NotAllowed);
        if changes && !same_origin(head) {
            return Answer::Error(Error::Forbidden);
        }
        let result = match route {
            Route::Page => Ok(Answer::Page),
            Route::NotAllowed => Err(Error::NotAllowed),
            Route::Login => self.login(body, cx),
            Route::Logout => Ok(Answer::LoggedOut),
            Route::LogoutEverywhere => session(head, cx).map(|_| Answer::LoggedOutEverywhere),
            Route::Password => self.change_password(head, body, cx),
            Route::Session => session(head, cx).map(|(s, now_s)| Answer::Session(renewed(cx, s, now_s))),
            Route::Feed => feed(head, cx),
            Route::Place(hash) => session(head, cx).map(|_| Answer::Place(hash)),
            Route::CheckRelease => session(head, cx).map(|_| Answer::CheckRelease),
            Route::TakeCertificate => session(head, cx).and_then(|(session, _)| {
                let size = head.content_length;
                let fits = size <= certificate::MAX_PEM;
                let answer = Answer::TakeCertificate { session, size };
                fits.then_some(answer).ok_or(Error::Certificate(certificate::Refused::TooLong))
            }),
            Route::RemoveCertificate => session(head, cx).map(|_| Answer::RemoveCertificate),
            Route::TakeRelease => {
                session(head, cx).map(|(session, _)| Answer::TakeRelease { session, size: head.content_length })
            }
        };
        result.unwrap_or_else(Answer::Error)
    }

    /// A login with the form `body`.
    fn login(&mut self, body: &[u8], cx: &Context<'_>) -> Result<Answer, Error> {
        let hash = cx.password.ok_or(Error::NoPassword)?;
        let (signer, now_s) = ready(cx)?;
        if self.verify(hash, body, cx.now_ms)? {
            Ok(Answer::LoggedIn(signer.login(now_s)))
        } else {
            Err(Error::Unauthorized)
        }
    }

    /// A change of the password with the form `body`: for a session, and with
    /// the current password too, so that a browser left logged in cannot lock
    /// its owner out. Wrong ones count as a login's do. The next password is
    /// looked at first, as that costs nothing.
    fn change_password(&mut self, head: &Head<'_>, body: &[u8], cx: &Context<'_>) -> Result<Answer, Error> {
        session(head, cx)?;
        let hash = cx.password.ok_or(Error::NoPassword)?;
        let mut buf = [0; password::MAX_BYTES];
        let next = form_password(body, "new", &mut buf).filter(|next| password::valid(next));
        let next = next.and_then(Text::of).ok_or(Error::BadPassword)?;
        if self.verify(hash, body, cx.now_ms)? { Ok(Answer::ChangePassword(next)) } else { Err(Error::WrongPassword) }
    }

    /// Whether the form `body` carries the password of `hash`, counted
    /// against the limit on wrong ones; [`Error::Wait`] while one runs.
    fn verify(&mut self, hash: &PasswordHash, body: &[u8], now_ms: u64) -> Result<bool, Error> {
        if let Some(wait) = self.attempts.wait_ms(now_ms) {
            return Err(Error::Wait(wait.div_ceil(1000)));
        }
        let mut buf = [0; password::MAX_BYTES];
        let given = form_password(body, "password", &mut buf).ok_or(Error::BadRequest)?;
        let right = hash.verify(given.as_bytes());
        if right {
            self.attempts.succeeded();
        } else {
            self.attempts.failed(now_ms);
        }
        Ok(right)
    }
}

/// The session `head`'s cookie holds, and now.
fn session(head: &Head<'_>, cx: &Context<'_>) -> Result<(Session, u64), Error> {
    let (signer, now_s) = ready(cx)?;
    let token = head.cookie.and_then(session::cookie).ok_or(Error::Unauthorized)?;
    let session = signer.check(token, Some(now_s)).map_err(|_| Error::Unauthorized)?;
    Ok((session, now_s))
}

/// The signer and the time, where both are there.
const fn ready<'a>(cx: &Context<'a>) -> Result<(&'a Signer, u64), Error> {
    match (cx.signer, cx.now_s) {
        (_, None) => Err(Error::NoClock),
        (None, _) => Err(Error::NoKey),
        (Some(signer), Some(now_s)) => Ok((signer, now_s)),
    }
}

/// `session`'s token renewed at `now_s`, where it is a day old.
fn renewed(cx: &Context<'_>, session: Session, now_s: u64) -> Option<Token> {
    Some(cx.signer?.token(session.renewal(now_s)?))
}

/// The feed's upgrade, for a session that holds.
fn feed(head: &Head<'_>, cx: &Context<'_>) -> Result<Answer, Error> {
    if !head.websocket {
        return Err(Error::BadRequest);
    }
    if head.websocket_version != Some("13") {
        return Err(Error::Version);
    }
    let accept = head.websocket_key.and_then(websocket::accept).ok_or(Error::BadRequest)?;
    let (session, now_s) = session(head, cx)?;
    Ok(Answer::Feed { session, accept, renewed: renewed(cx, session, now_s) })
}

impl Answer {
    /// Write the answer's status line, headers and body into `out`; for
    /// [`Answer::Page`], [`Answer::ChangePassword`],
    /// [`Answer::CheckRelease`], [`Answer::TakeRelease`],
    /// [`Answer::TakeCertificate`], [`Answer::RemoveCertificate`] and
    /// [`Answer::Place`], the platform's to answer, nothing. `security` is the page's headers,
    /// `close` whether the connection ends after it.
    pub fn write(&self, out: &mut impl Write, security: &Security<'_>, close: bool) -> fmt::Result {
        let connection = if close { "Connection: close\r\n" } else { "" };
        let cookie = |out: &mut _, token: Option<&Token>| session::write_set_cookie(out, token);
        match self {
            Answer::Page
            | Answer::ChangePassword(_)
            | Answer::CheckRelease
            | Answer::TakeRelease { .. }
            | Answer::TakeCertificate { .. }
            | Answer::RemoveCertificate
            | Answer::Place(_) => Ok(()),
            Answer::Taken => write!(out, "HTTP/1.1 204 No Content\r\n{security}{connection}\r\n"),
            Answer::LoggedIn(token) => {
                write!(out, "HTTP/1.1 204 No Content\r\n{security}{connection}")?;
                cookie(out, Some(token))?;
                out.write_str("\r\n")
            }
            Answer::LoggedOut | Answer::LoggedOutEverywhere => {
                write!(out, "HTTP/1.1 204 No Content\r\n{security}{connection}")?;
                cookie(out, None)?;
                out.write_str("\r\n")
            }
            Answer::Session(renewed) => {
                write!(out, "HTTP/1.1 204 No Content\r\n{security}{connection}")?;
                if let Some(token) = renewed {
                    cookie(out, Some(token))?;
                }
                out.write_str("\r\n")
            }
            Answer::Feed { accept, renewed, .. } => {
                let accept = core::str::from_utf8(accept).unwrap_or_default();
                write!(
                    out,
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                     Sec-WebSocket-Accept: {accept}\r\n{security}"
                )?;
                if let Some(token) = renewed {
                    cookie(out, Some(token))?;
                }
                out.write_str("\r\n")
            }
            Answer::Error(e) => {
                let body = e.reason();
                write!(out, "HTTP/1.1 {}\r\n{security}{connection}", e.status())?;
                match e {
                    Error::Wait(s) => write!(out, "Retry-After: {s}\r\n")?,
                    Error::Version => out.write_str("Sec-WebSocket-Version: 13\r\n")?,
                    _ => {}
                }
                write!(out, "Content-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}", body.len())
            }
        }
    }
}

/// Write the answer to [`Answer::Place`] into `out`: the `path` found, as
/// text, or 404 for none; `security` and `close` as [`Answer::write`]'s.
pub fn write_place(out: &mut impl Write, security: &Security<'_>, path: Option<&str>, close: bool) -> fmt::Result {
    let Some(path) = path else {
        return Answer::Error(Error::NotFound).write(out, security, close);
    };
    let connection = if close { "Connection: close\r\n" } else { "" };
    write!(
        out,
        "HTTP/1.1 200 OK\r\n{security}{connection}Content-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\n\r\n{path}",
        path.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Head;

    const NOW_S: u64 = 1_800_000_000;
    const SECURITY: Security<'static> = Security { frame_ancestors: "'self'", cache: crate::http::Cache::NoStore };

    struct Bench {
        server: Server,
        signer: Signer,
        hash: PasswordHash,
        now_ms: u64,
    }

    impl Bench {
        fn new() -> Bench {
            Bench {
                server: Server::NEW,
                signer: Signer::new(&[5; session::KEY_BYTES]),
                hash: PasswordHash::new(b"correct horse", [1; password::SALT_BYTES], 10),
                now_ms: 1_000,
            }
        }

        /// The answer to `head` and `body` in the context `change` makes
        /// of the bench's.
        fn answer(&mut self, head: &Head<'_>, body: &[u8], change: fn(Context<'_>) -> Context<'_>) -> Answer {
            let now_s = Some(NOW_S + self.now_ms / 1000);
            let cx = Context { now_ms: self.now_ms, now_s, signer: Some(&self.signer), password: Some(&self.hash) };
            self.server.answer(head, body, &change(cx))
        }

        /// The whole response to `request`, a head and its body, as the
        /// platform would write it.
        fn send(&mut self, request: &str) -> String {
            let end = crate::http::end_of_head(request.as_bytes()).unwrap();
            let head = Head::parse(&request.as_bytes()[..end]).unwrap();
            let body = &request.as_bytes()[end..end + Server::body(&head).unwrap()];
            let answer = self.answer(&head, body, |cx| cx);
            let mut out = String::new();
            answer.write(&mut out, &SECURITY, head.close).unwrap();
            out
        }

        fn login(&mut self, password: &str) -> String {
            let body = format!("password={password}");
            self.send(&format!(
                "POST /login HTTP/1.1\r\nHost: heatbus\r\nOrigin: https://heatbus\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ))
        }

        /// A logged-in session's cookie header.
        fn cookie(&mut self) -> String {
            let response = self.login("correct+horse");
            let token = response.split("__Host-heatbus=").nth(1).unwrap().split(';').next().unwrap();
            format!("Cookie: __Host-heatbus={token}\r\n")
        }
    }

    fn status(response: &str) -> &str {
        response.lines().next().unwrap()
    }

    #[test]
    fn a_certificate_is_taken_from_a_session_of_the_roots_own_page_only() {
        let mut b = Bench::new();
        let cookie = b.cookie();
        let request = |path: &str, headers: &str, size: usize| {
            format!("POST {path} HTTP/1.1\r\nHost: heatbus\r\n{headers}Content-Length: {size}\r\n\r\n")
        };
        let own = format!("Origin: https://heatbus\r\n{cookie}");
        let mut answer = |request: &str| {
            let head = Head::parse(request.as_bytes()).unwrap();
            let closes = Server::closes(&head);
            (b.answer(&head, b"", |cx| cx), Server::body(&head), closes)
        };
        let (taken, body, closes) = answer(&request("/certificate", &own, 3000));
        assert!(matches!(taken, Answer::TakeCertificate { size: 3000, .. }));
        assert_eq!((body, closes), (Ok(0), true), "its body is the platform's to read");
        assert_eq!(answer(&request("/certificate/remove", &own, 0)).0, Answer::RemoveCertificate);
        let too_long = Answer::Error(Error::Certificate(certificate::Refused::TooLong));
        assert_eq!(answer(&request("/certificate", &own, certificate::MAX_PEM + 1)).0, too_long);
        for path in ["/certificate", "/certificate/remove"] {
            let none = request(path, "Origin: https://heatbus\r\n", 0);
            assert_eq!(answer(&none).0, Answer::Error(Error::Unauthorized), "{path}");
            let other = request(path, &format!("Origin: https://evil.example\r\n{cookie}"), 0);
            assert_eq!(answer(&other).0, Answer::Error(Error::Forbidden), "{path}");
        }
    }

    #[test]
    fn the_right_password_sets_the_sessions_cookie() {
        let mut b = Bench::new();
        let response = b.login("correct+horse");
        assert_eq!(status(&response), "HTTP/1.1 204 No Content");
        assert!(response.contains("Set-Cookie: __Host-heatbus="), "{response}");
        assert!(response.contains("HttpOnly; SameSite=Strict"));
        assert!(response.contains("Content-Security-Policy: "), "the page's headers on every answer");
        assert!(response.ends_with("\r\n\r\n"));
    }

    #[test]
    fn a_wrong_password_sets_nothing_and_five_cost_a_wait() {
        let mut b = Bench::new();
        for _ in 0..password::FREE_ATTEMPTS {
            let response = b.login("wrong+horse");
            assert_eq!(status(&response), "HTTP/1.1 401 Unauthorized");
            assert!(!response.contains("Set-Cookie"));
        }
        let response = b.login("correct+horse");
        assert_eq!(status(&response), "HTTP/1.1 429 Too Many Requests", "not even the right one is checked");
        assert!(response.contains("Retry-After: 30\r\n"), "{response}");
        b.now_ms += password::FIRST_WAIT_MS;
        assert_eq!(status(&b.login("correct+horse")), "HTTP/1.1 204 No Content");
        assert_eq!(status(&b.login("wrong")), "HTTP/1.1 401 Unauthorized", "forgotten after the right one");
    }

    #[test]
    fn a_login_needs_a_password_set_and_the_clock() {
        let mut b = Bench::new();
        let head = Head::parse(b"POST /login HTTP/1.1\r\nHost: heatbus\r\nOrigin: https://heatbus\r\n\r\n").unwrap();
        let body = b"password=correct+horse";
        assert_eq!(b.answer(&head, body, |cx| Context { password: None, ..cx }), Answer::Error(Error::NoPassword));
        assert_eq!(b.answer(&head, body, |cx| Context { now_s: None, ..cx }), Answer::Error(Error::NoClock));
        assert_eq!(b.answer(&head, body, |cx| Context { signer: None, ..cx }), Answer::Error(Error::NoKey));
        let session = Head::parse(b"GET /session HTTP/1.1\r\nHost: heatbus\r\n\r\n").unwrap();
        assert_eq!(b.answer(&session, b"", |cx| Context { signer: None, ..cx }), Answer::Error(Error::NoKey));
        assert_eq!(b.answer(&head, b"user=x", |cx| cx), Answer::Error(Error::BadRequest));
    }

    #[test]
    fn a_change_from_another_origin_is_refused() {
        let mut b = Bench::new();
        let cookie = b.cookie();
        for origin in ["Origin: https://evil.example\r\n", "Origin: http://heatbus\r\n", "Origin: null\r\n", ""] {
            for target in [
                "POST /login",
                "POST /logout",
                "POST /logout-everywhere",
                "POST /password",
                "POST /release/check",
                "POST /release",
            ] {
                let response =
                    b.send(&format!("{target} HTTP/1.1\r\nHost: heatbus\r\n{origin}{cookie}Content-Length: 0\r\n\r\n"));
                assert_eq!(status(&response), "HTTP/1.1 403 Forbidden", "{target} {origin}");
            }
            let response = b.send(&format!(
                "GET /feed HTTP/1.1\r\nHost: heatbus\r\n{origin}{cookie}Upgrade: websocket\r\nConnection: Upgrade\r\n\
                 Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
            ));
            assert_eq!(status(&response), "HTTP/1.1 403 Forbidden", "the feed, {origin}");
        }
    }

    #[test]
    fn a_body_not_read_is_never_the_next_request() {
        let closes = |text: &str| Server::closes(&Head::parse(text.as_bytes()).unwrap());
        // Refused before its body is read, whoever sends it: another site, or a session that ended.
        for origin in ["https://evil.example", "https://heatbus"] {
            let release =
                format!("POST /release HTTP/1.1\r\nHost: heatbus\r\nOrigin: {origin}\r\nContent-Length: 90\r\n\r\n");
            assert!(closes(&release), "{origin}");
        }
        assert!(closes("POST /login HTTP/1.1\r\nContent-Length: 100000\r\n\r\n"), "too long to read");
        assert!(closes("GET / HTTP/1.1\r\nConnection: close\r\n\r\n"), "asked for");
        assert!(!closes("POST /login HTTP/1.1\r\nContent-Length: 17\r\n\r\n"), "read whole");
        assert!(!closes("GET / HTTP/1.1\r\n\r\n"), "no body");
    }

    #[test]
    fn behind_a_proxy_the_origin_is_the_proxys() {
        let head = |text: &'static str| Head::parse(text.as_bytes()).unwrap();
        assert!(same_origin(&head("POST / HTTP/1.1\r\nHost: heatbus\r\nOrigin: https://HeatBus\r\n\r\n")));
        assert!(same_origin(&head(
            "POST / HTTP/1.1\r\nHost: heatbus\r\nX-Forwarded-Host: heat.example:8443\r\n\
             Origin: https://heat.example:8443\r\n\r\n"
        )));
        assert!(!same_origin(&head(
            "POST / HTTP/1.1\r\nHost: heat.example\r\nX-Forwarded-Host: heatbus\r\nOrigin: https://heat.example\r\n\r\n"
        )));
        assert!(!same_origin(&head("POST / HTTP/1.1\r\nOrigin: https://\r\n\r\n")), "no host");
    }

    #[test]
    fn the_session_holds_and_is_renewed_once_a_day_old() {
        let mut b = Bench::new();
        let cookie = b.cookie();
        let ask =
            |b: &mut Bench, cookie: &str| b.send(&format!("GET /session HTTP/1.1\r\nHost: heatbus\r\n{cookie}\r\n"));
        let response = ask(&mut b, &cookie);
        assert_eq!(status(&response), "HTTP/1.1 204 No Content");
        assert!(!response.contains("Set-Cookie"), "not a day old");
        b.now_ms += session::RENEW_S * 1000;
        assert!(ask(&mut b, &cookie).contains("Set-Cookie: __Host-heatbus="), "a day old");
        assert_eq!(status(&ask(&mut b, "")), "HTTP/1.1 401 Unauthorized");
        assert_eq!(status(&ask(&mut b, "Cookie: __Host-heatbus=forged\r\n")), "HTTP/1.1 401 Unauthorized");
    }

    #[test]
    fn a_logout_clears_the_cookie_and_everywhere_asks_for_a_new_key() {
        let mut b = Bench::new();
        let cookie = b.cookie();
        let post = |b: &mut Bench, target: &str, cookie: &str| {
            b.send(&format!("POST {target} HTTP/1.1\r\nHost: heatbus\r\nOrigin: https://heatbus\r\n{cookie}\r\n"))
        };
        let response = post(&mut b, "/logout", "");
        assert!(response.contains("Set-Cookie: __Host-heatbus=; Max-Age=0;"), "{response}");
        assert_eq!(status(&post(&mut b, "/logout-everywhere", "")), "HTTP/1.1 401 Unauthorized", "only with a session");
        let head =
            format!("POST /logout-everywhere HTTP/1.1\r\nHost: heatbus\r\nOrigin: https://heatbus\r\n{cookie}\r\n");
        let head = Head::parse(head.as_bytes()).unwrap();
        assert_eq!(b.answer(&head, b"", |cx| cx), Answer::LoggedOutEverywhere);
        // The platform drops the key; a new one signs from then on.
        b.signer = Signer::new(&[6; session::KEY_BYTES]);
        let response = b.send(&format!("GET /session HTTP/1.1\r\nHost: heatbus\r\n{cookie}\r\n"));
        assert_eq!(status(&response), "HTTP/1.1 401 Unauthorized", "the old token no longer checks");
    }

    #[test]
    fn the_password_is_changed_for_a_session_that_knows_it() {
        let mut b = Bench::new();
        let cookie = b.cookie();
        let ask = |b: &mut Bench, cookie: &str, body: &str| {
            let head = format!("POST /password HTTP/1.1\r\nHost: heatbus\r\nOrigin: https://heatbus\r\n{cookie}\r\n");
            b.answer(&Head::parse(head.as_bytes()).unwrap(), body.as_bytes(), |cx| cx)
        };
        let good = "password=correct+horse&new=battery+staple";
        assert_eq!(ask(&mut b, "", good), Answer::Error(Error::Unauthorized), "only with a session");
        assert_eq!(ask(&mut b, &cookie, good), Answer::ChangePassword(Text::of("battery staple").unwrap()));
        for (body, why) in [
            ("password=correct+horse", "no next one"),
            ("password=correct+horse&new=short", "too short"),
            ("password=correct+horse&new=battery%0Astaple", "a control character"),
            ("password=correct+horse&new=battery%00staple", "a zero byte"),
        ] {
            assert_eq!(ask(&mut b, &cookie, body), Answer::Error(Error::BadPassword), "{why}");
        }
        assert_eq!(ask(&mut b, &cookie, "new=battery+staple"), Answer::Error(Error::BadRequest), "not the current");
        // Wrong ones count with a login's, and a wait holds here too.
        for _ in 0..password::FREE_ATTEMPTS {
            let wrong = ask(&mut b, &cookie, "password=wrong&new=battery+staple");
            assert_eq!(wrong, Answer::Error(Error::WrongPassword));
        }
        assert_eq!(ask(&mut b, &cookie, good), Answer::Error(Error::Wait(30)));
        assert_eq!(status(&b.login("correct+horse")), "HTTP/1.1 429 Too Many Requests");
    }

    #[test]
    fn the_longest_passwords_fit_the_body() {
        let every = "%C5%BC".repeat(password::MAX_BYTES / 2);
        assert_eq!(format!("password={every}&new={every}").len(), MAX_BODY);
    }

    #[test]
    fn the_feed_opens_for_a_session_only() {
        let mut b = Bench::new();
        let cookie = b.cookie();
        let upgrade = |b: &mut Bench, cookie: &str, version: &str| {
            b.send(&format!(
                "GET /feed HTTP/1.1\r\nHost: heatbus\r\nOrigin: https://heatbus\r\n{cookie}Upgrade: websocket\r\n\
                 Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: {version}\r\n\r\n"
            ))
        };
        let response = upgrade(&mut b, &cookie, "13");
        assert_eq!(status(&response), "HTTP/1.1 101 Switching Protocols");
        assert!(response.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"), "{response}");
        assert!(response.ends_with("\r\n\r\n"));
        assert_eq!(status(&upgrade(&mut b, "", "13")), "HTTP/1.1 401 Unauthorized", "refused before a socket exists");
        let response = upgrade(&mut b, &cookie, "8");
        assert_eq!(status(&response), "HTTP/1.1 426 Upgrade Required");
        assert!(response.contains("Sec-WebSocket-Version: 13\r\n"));
        let plain = b.send(&format!("GET /feed HTTP/1.1\r\nHost: heatbus\r\nOrigin: https://heatbus\r\n{cookie}\r\n"));
        assert_eq!(status(&plain), "HTTP/1.1 400 Bad Request");
    }

    #[test]
    fn a_crashes_file_is_named_for_a_session_only() {
        let mut b = Bench::new();
        let cookie = b.cookie();
        let get = |path: &str, cookie: &str| format!("GET {path} HTTP/1.1\r\nHost: heatbus\r\n{cookie}\r\n");
        let asked = |b: &mut Bench, request: &str| {
            let head = Head::parse(request.as_bytes()).unwrap();
            b.answer(&head, b"", |cx| cx)
        };
        assert_eq!(asked(&mut b, &get("/place/9c3a12f0", &cookie)), Answer::Place(0x9C3A_12F0));
        assert_eq!(asked(&mut b, &get("/place/9C3A12F0?x", &cookie)), Answer::Place(0x9C3A_12F0));
        assert_eq!(asked(&mut b, &get("/place/9c3a12f0", "")), Answer::Error(Error::Unauthorized));
        // Anything else there is a file the page does not have.
        for path in ["/place/9c3a12f", "/place/9c3a12f0a", "/place/+c3a12f0", "/place/"] {
            assert_eq!(asked(&mut b, &get(path, &cookie)), Answer::Page, "{path}");
        }
        let mut found = String::new();
        write_place(&mut found, &SECURITY, Some("crates/node/src/poll/mod.rs"), false).unwrap();
        assert_eq!(status(&found), "HTTP/1.1 200 OK");
        assert!(found.ends_with("Content-Length: 27\r\n\r\ncrates/node/src/poll/mod.rs"), "{found}");
        let mut none = String::new();
        write_place(&mut none, &SECURITY, None, true).unwrap();
        assert_eq!(status(&none), "HTTP/1.1 404 Not Found");
    }

    #[test]
    fn the_pages_files_are_served_to_anyone_and_other_methods_to_nobody() {
        let mut b = Bench::new();
        assert_eq!(b.send("GET /index.html HTTP/1.1\r\nHost: heatbus\r\n\r\n"), "", "the platform's file");
        let response = b.send("DELETE / HTTP/1.1\r\nHost: heatbus\r\nOrigin: https://heatbus\r\n\r\n");
        assert_eq!(status(&response), "HTTP/1.1 405 Method Not Allowed");
        assert!(response.ends_with("\r\n\r\nnot allowed here"), "{response}");
        let head = Head::parse(b"POST /login HTTP/1.1\r\nContent-Length: 399\r\n\r\n").unwrap();
        assert_eq!(Server::body(&head), Err(Error::TooLarge));
    }

    #[test]
    fn a_release_is_taken_for_a_session_only_and_its_body_left_to_the_platform() {
        let mut b = Bench::new();
        let cookie = b.cookie();
        let head = |target: &str, cookie: &str| {
            format!(
                "POST {target} HTTP/1.1\r\nHost: heatbus\r\nOrigin: https://heatbus\r\n{cookie}\
                 Content-Length: 1452300\r\n\r\n"
            )
        };
        let text = head("/release", &cookie);
        let release = Head::parse(text.as_bytes()).unwrap();
        assert_eq!(Server::body(&release), Ok(0), "taken as it comes");
        assert!(matches!(b.answer(&release, b"", |cx| cx), Answer::TakeRelease { size: 1_452_300, .. }));
        let text = head("/release/check", &cookie);
        let check = Head::parse(text.as_bytes()).unwrap();
        assert_eq!(Server::body(&check), Err(Error::TooLarge), "the head alone");
        assert_eq!(b.answer(&check, b"", |cx| cx), Answer::CheckRelease);
        for target in ["/release", "/release/check"] {
            let text = head(target, "");
            let stranger = Head::parse(text.as_bytes()).unwrap();
            assert_eq!(b.answer(&stranger, b"", |cx| cx), Answer::Error(Error::Unauthorized), "{target}");
        }
        let mut out = String::new();
        Answer::Error(Error::Release(Refused::Signature)).write(&mut out, &SECURITY, true).unwrap();
        assert_eq!(status(&out), "HTTP/1.1 422 Unprocessable Content");
        assert!(out.ends_with("\r\n\r\nthe release is not signed with the release key"), "{out}");
    }

    #[test]
    fn a_preflight_is_refused_so_no_other_site_sets_a_header() {
        let mut b = Bench::new();
        let response = b.send(
            "OPTIONS /login HTTP/1.1\r\nHost: heatbus\r\nOrigin: https://evil.example\r\n\
             Access-Control-Request-Method: POST\r\nAccess-Control-Request-Headers: x-forwarded-host\r\n\r\n",
        );
        assert_eq!(status(&response), "HTTP/1.1 405 Method Not Allowed");
        assert!(!response.to_ascii_lowercase().contains("access-control-"), "{response}");
    }

    #[test]
    fn a_forms_password_is_decoded() {
        let mut out = [0; password::MAX_BYTES];
        assert_eq!(form_password(b"password=correct+horse%21", "password", &mut out), Some("correct horse!"));
        assert_eq!(form_password(b"x=1&password=za%C5%BC%C3%B3%C5%82%C4%87", "password", &mut out), Some("zażółć"));
        assert_eq!(form_password(b"password=", "password", &mut out), Some(""));
        assert_eq!(form_password(b"password=a&new=b", "new", &mut out), Some("b"));
        assert_eq!(form_password(b"password=a&newer=b", "new", &mut out), None, "the whole name");
        assert_eq!(form_password(b"user=x", "password", &mut out), None);
        assert_eq!(form_password(b"password=%4", "password", &mut out), None, "cut short");
        assert_eq!(form_password(b"password=%C5", "password", &mut out), None, "not UTF-8");
        let long = format!("password={}", "x".repeat(65));
        assert_eq!(form_password(long.as_bytes(), "password", &mut out), None);
    }
}
