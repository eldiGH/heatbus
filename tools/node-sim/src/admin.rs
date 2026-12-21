//! The admin page's server on the simulated house (`docs/notes/admin-page.md`,
//! "node-sim serving the feed"): the root's routes, answered by the
//! firmware's own `heatbus_node::admin`, and its feed, so that the page
//! is designed against a simulated tree with Vite's hot reload and no
//! board (`npm run dev` with `HEATBUS_ROOT=http://127.0.0.1:PORT`).
//!
//! Differences from the root, all of them for a PC on its own loopback:
//! plain HTTP, not TLS; the password given on the command line, a
//! session key from the standard library's hasher's seed, not a TRNG; a
//! connection a thread, each ended after its answer; the page's files are
//! not served (Vite serves them).

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use heatbus_node::admin::feed::{self, Incoming, MAX_MESSAGE};
use heatbus_node::admin::password::{self, PasswordHash};
use heatbus_node::admin::session::{KEY_BYTES, Session, Signer};
use heatbus_node::admin::watch::{Step, Watcher};
use heatbus_node::admin::websocket::{self, Close, Frame, Opcode};
use heatbus_node::admin::{Answer, Context, Error, Server};
use heatbus_node::http::{self, Cache, Head, Security};
use heatbus_registers::PROTOCOL_VERSION;

use crate::house::{BOARD, House};

/// The longest request taken: the root's.
const REQUEST_BYTES: usize = 2048;
/// How long a request may take to arrive, as on the root.
const TIMEOUT: Duration = Duration::from_secs(10);
/// How often the feed looks for what the page sent.
const FEED_POLL: Duration = Duration::from_millis(50);
/// The headers every answer carries.
const SECURITY: Security<'static> = Security { frame_ancestors: "'self'", cache: Cache::NoStore };

/// The simulated root: the house, and what the admin page's server keeps.
pub struct Root {
    /// The house the root is the top of.
    pub house: House,
    server: Server,
    key: [u8; KEY_BYTES],
    hash: PasswordHash,
    started: Instant,
}

/// A fresh session key: not a secret worth the name, on a PC's loopback.
fn session_key() -> [u8; KEY_BYTES] {
    let state = RandomState::new();
    let mut key = [0; KEY_BYTES];
    for (i, chunk) in key.chunks_mut(8).enumerate() {
        chunk.copy_from_slice(&state.hash_one(i).to_le_bytes());
    }
    key
}

impl Root {
    /// A house just started, whose page takes `password`.
    pub fn new(seed: u64, password: &str) -> Result<Root> {
        if !password::valid(password) {
            bail!("a password of {} to {} bytes", password::MIN_BYTES, password::MAX_BYTES);
        }
        let mut salt = [0; password::SALT_BYTES];
        salt.copy_from_slice(&session_key()[..password::SALT_BYTES]);
        Ok(Root {
            house: House::new(seed),
            server: Server::NEW,
            key: session_key(),
            hash: PasswordHash::new(password.as_bytes(), salt, password::ITERATIONS),
            started: Instant::now(),
        })
    }

    /// Now on the house's clock, ms since it started.
    pub fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Run the house to now.
    pub fn step(&mut self) {
        let now_ms = self.now_ms();
        self.house.step(now_ms);
    }

    /// What `head` with its `body` is answered with, as the root answers it.
    fn answer(&mut self, head: &Head<'_>, body: &[u8]) -> Answer {
        let now_ms = self.now_ms();
        let signer = Signer::new(&self.key);
        let cx = Context {
            now_ms,
            now_s: self.house.root.clock().unix_s(now_ms),
            signer: Some(&signer),
            password: Some(&self.hash),
        };
        let answer = self.server.answer(head, body, &cx);
        if answer == Answer::LoggedOutEverywhere {
            self.key = session_key();
        }
        answer
    }
}

/// The simulated root, shared by the house's thread and the connections'.
/// A thread that panicked holding it left a house that is still whole
/// (each step is one call), so the others carry on.
pub fn lock(root: &Mutex<Root>) -> std::sync::MutexGuard<'_, Root> {
    root.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Serve `listener`'s connections, each on a thread of its own, logging
/// to `log`.
pub fn serve(listener: &TcpListener, root: &Arc<Mutex<Root>>, log: &Arc<dyn Fn(String) + Send + Sync>) -> Result<()> {
    for stream in listener.incoming() {
        let stream = stream.context("accepting a connection")?;
        let (root, log) = (root.clone(), log.clone());
        std::thread::spawn(move || {
            if let Err(e) = connection(stream, &root, &*log) {
                log(format!("admin: {e:#}"));
            }
        });
    }
    Ok(())
}

/// One connection: one request, answered; a feed, served until it ends.
fn connection(mut stream: TcpStream, root: &Mutex<Root>, log: &dyn Fn(String)) -> Result<()> {
    stream.set_read_timeout(Some(TIMEOUT)).context("setting the read timeout")?;
    let mut buf = [0; REQUEST_BYTES];
    let mut filled = 0;
    let end = loop {
        if let Some(end) = http::end_of_head(&buf[..filled]) {
            break end;
        }
        let n = stream.read(buf.get_mut(filled..).unwrap_or_default()).context("reading a request")?;
        if n == 0 || filled + n == buf.len() {
            return Ok(());
        }
        filled += n;
    };
    let Some(head) = Head::parse(&buf[..end]) else {
        return write_answer(&mut stream, &Answer::Error(Error::BadRequest));
    };
    let len = match Server::body(&head) {
        Ok(len) => len,
        Err(e) => return write_answer(&mut stream, &Answer::Error(e)),
    };
    let mut body = [0; heatbus_node::admin::MAX_BODY];
    let carried = filled.saturating_sub(end).min(len);
    body[..carried].copy_from_slice(&buf[end..end + carried]);
    stream.read_exact(&mut body[carried..len]).context("reading a body")?;
    let (answer, key) = {
        let mut root = lock(root);
        (root.answer(&head, &body[..len]), root.key)
    };
    log(format!("admin: {} {} → {}", head.method, head.target, status(&answer)));
    match answer {
        // Vite serves the page's files.
        Answer::Page => write_answer(&mut stream, &Answer::Error(Error::NotFound)),
        Answer::Feed { session, .. } => {
            write_answer(&mut stream, &answer)?;
            serve_feed(&mut stream, root, session, key)
        }
        answer => write_answer(&mut stream, &answer),
    }
}

/// The status line's code of `answer`, for the log.
const fn status(answer: &Answer) -> &'static str {
    match answer {
        Answer::Page => "the page",
        Answer::LoggedIn(_) => "logged in",
        Answer::LoggedOut => "logged out",
        Answer::LoggedOutEverywhere => "logged out everywhere",
        Answer::Session(_) => "the session holds",
        Answer::Feed { .. } => "the feed",
        Answer::Error(e) => e.status(),
    }
}

/// Write `answer`, the connection to close after it unless it is the feed.
fn write_answer(stream: &mut TcpStream, answer: &Answer) -> Result<()> {
    let mut out = String::new();
    let close = !matches!(answer, Answer::Feed { .. });
    answer.write(&mut out, &SECURITY, close).map_err(|_| anyhow::anyhow!("an answer too long"))?;
    stream.write_all(out.as_bytes()).context("writing an answer")
}

/// Send a frame of `opcode` with `payload`.
fn send(stream: &mut TcpStream, opcode: Opcode, payload: &[u8]) -> Result<()> {
    let mut head = [0; 4];
    let n = websocket::header(opcode, payload.len(), &mut head);
    stream.write_all(&[&head[..n], payload].concat()).context("writing a frame")
}

/// The feed for `session`, opened under the session key `key`, as the
/// root's: hello, then each second the clock and what changed in the
/// house, until the page closes it or the session ends.
fn serve_feed(stream: &mut TcpStream, root: &Mutex<Root>, session: Session, key: [u8; KEY_BYTES]) -> Result<()> {
    stream.set_read_timeout(Some(FEED_POLL)).context("setting the read timeout")?;
    let mut out = [0; MAX_MESSAGE];
    let hello = feed::hello(&mut out, BOARD.fw_version, PROTOCOL_VERSION, &session).context("hello")?;
    send(stream, Opcode::Text, hello)?;
    let (mut incoming, mut filled) = ([0; REQUEST_BYTES - MAX_MESSAGE], 0);
    let mut watcher = Watcher::NEW;
    let mut tick = Instant::now();
    loop {
        match stream.read(&mut incoming[filled..]) {
            Ok(0) => return Ok(()),
            Ok(n) => filled += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Err(e).context("reading the feed"),
        }
        loop {
            let frame = match Frame::parse(&mut incoming, filled) {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(code) => return close(stream, code),
            };
            match feed::incoming(&frame, &incoming) {
                Incoming::Nothing => {}
                Incoming::Ask(ask) => {
                    // Only while the session still holds, as on the root. The
                    // house's next step advances the root on what this changed.
                    let len = {
                        let mut root = lock(root);
                        let unix_s = root.house.root.clock().unix_s(root.now_ms());
                        if root.key != key || unix_s.is_some_and(|s| !session.holds(s)) {
                            None
                        } else {
                            let house = &mut root.house;
                            let message = &incoming[frame.payload.0..frame.payload.1];
                            let result = feed::carry_out(&ask, message, &mut house.root, &house.root_ports, &mut out);
                            Some(result.map(<[u8]>::len))
                        }
                    };
                    let Some(len) = len else { return close(stream, Close::SessionEnded) };
                    send(stream, Opcode::Text, &out[..len.context("a result")?])?;
                }
                Incoming::Pong => send(stream, Opcode::Pong, &incoming[frame.payload.0..frame.payload.1])?,
                Incoming::Close(code) => return close(stream, code),
            }
            incoming.copy_within(frame.len..filled, 0);
            filled -= frame.len;
        }
        if Instant::now() < tick {
            continue;
        }
        tick += Duration::from_secs(1);
        let (utc_ms, unix_s, same_key) = {
            let root = lock(root);
            let now_ms = root.now_ms();
            let clock = root.house.root.clock();
            (clock.utc_ms(now_ms), clock.unix_s(now_ms), root.key == key)
        };
        if !same_key || unix_s.is_some_and(|s| !session.holds(s)) {
            return close(stream, Close::SessionEnded);
        }
        send(stream, Opcode::Text, feed::clock(&mut out, utc_ms).context("the clock")?)?;
        loop {
            let len = {
                let root = lock(root);
                let house = &root.house;
                match watcher.step(&house.root, &house.root_ports, &house.update, root.now_ms(), &mut out) {
                    Step::Send(text) => Some(text.len()),
                    Step::Quiet => None,
                    Step::Done => break,
                }
            };
            if let Some(len) = len {
                send(stream, Opcode::Text, &out[..len])?;
            }
        }
    }
}

/// Close the feed with `code`.
fn close(stream: &mut TcpStream, code: Close) -> Result<()> {
    send(stream, Opcode::Close, &code.payload())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A request through a real socket to a server on its own thread.
    fn exchange(root: &Arc<Mutex<Root>>, request: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let root = root.clone();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            connection(stream, &root, &|_| {}).unwrap();
        });
        let mut stream = TcpStream::connect(addr).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        server.join().unwrap();
        answer
    }

    #[test]
    fn the_simulated_root_takes_its_password_from_the_same_origin() {
        let root = Arc::new(Mutex::new(Root::new(1, "simulated").unwrap()));
        lock(&root).step();
        let login = |password: &str, origin: &str| {
            let body = format!("password={password}");
            exchange(
                &root,
                &format!(
                    "POST /login HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nOrigin: {origin}\r\n\
                     Content-Length: {}\r\n\r\n{body}",
                    body.len()
                ),
            )
        };
        assert!(login("simulated", "https://127.0.0.1:8080").starts_with("HTTP/1.1 204"));
        assert!(login("wrong one", "https://127.0.0.1:8080").starts_with("HTTP/1.1 401"));
        assert!(login("simulated", "https://elsewhere").starts_with("HTTP/1.1 403"));
        assert!(exchange(&root, "GET / HTTP/1.1\r\nHost: x\r\n\r\n").starts_with("HTTP/1.1 404"));
    }

    /// An ask on a feed whose session ended since its last tick is not
    /// carried out: the feed closes with 4001 (review, 21.12.2026).
    #[test]
    fn an_ask_after_a_logout_everywhere_closes_the_feed_unanswered() {
        let root = Arc::new(Mutex::new(Root::new(1, "simulated").unwrap()));
        lock(&root).step();
        let login = exchange(
            &root,
            "POST /login HTTP/1.1\r\nHost: h\r\nOrigin: https://h\r\nContent-Length: 18\r\n\r\npassword=simulated",
        );
        let cookie = login.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).unwrap().split(';').next().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let house = root.clone();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            connection(stream, &house, &|_| {}).unwrap();
        });
        let mut stream = TcpStream::connect(addr).unwrap();
        let upgrade = format!(
            "GET /feed HTTP/1.1\r\nHost: h\r\nOrigin: https://h\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nCookie: {cookie}\r\n\r\n"
        );
        stream.write_all(upgrade.as_bytes()).unwrap();
        // Once the feed is open and its first tick's clock has come, the key
        // goes, and an ask follows before the next tick.
        let mut all = vec![];
        while !all.windows(7).any(|w| w == b"\"clock\"") {
            let mut some = [0; 512];
            let n = stream.read(&mut some).unwrap();
            assert_ne!(n, 0, "the feed closed early");
            all.extend_from_slice(&some[..n]);
        }
        lock(&root).key = session_key();
        let ask = br#"{"type":"normal","id":1,"zone":0,"value":25}"#;
        let mut frame = vec![0x81, 0x80 | u8::try_from(ask.len()).unwrap(), 0, 0, 0, 0];
        frame.extend_from_slice(ask);
        stream.write_all(&frame).unwrap();
        stream.read_to_end(&mut all).unwrap();
        server.join().unwrap();
        assert!(all.ends_with(&[0x88, 2, 0x0F, 0xA1]), "closed with 4001");
        assert!(!all.windows(8).any(|w| w == b"\"result\""), "no result");
        assert_ne!(lock(&root).house.root.config().zones[0].manual_setpoint.0, 250);
    }

    #[test]
    fn a_short_password_is_refused() {
        assert!(Root::new(1, "short").is_err());
    }
}
