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
//! not served (Vite serves them). A release uploaded goes through the
//! firmware's own receiver, signature and all, into a partition in memory
//! as slow as flash; the house does not run it, but plays its rollout
//! ([`House::play_rollout`]). Its Wi-Fi is `crate::wifi`'s,
//! its MQTT broker `crate::broker`'s.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use heatbus_node::admin::certificate::{self, Bundle, Served};
use heatbus_node::admin::feed::{self, Incoming, MAX_MESSAGE};
use heatbus_node::admin::password::{self, PasswordHash};
use heatbus_node::admin::session::{KEY_BYTES, Session, Signer};
use heatbus_node::admin::watch::{Step, Watcher};
use heatbus_node::admin::websocket::{self, Close, Frame, Opcode};
use heatbus_node::admin::{Answer, Context, Error, Server, write_place};
use heatbus_node::crash;
use heatbus_node::http::{self, Cache, Head, Security};
use heatbus_node::network::Status;
use heatbus_node::update::signature::{self, Checker, RELEASE_KEY, SIGNATURE_LEN};
use heatbus_node::update::upload::{Checked, Refused, Ticket};
use heatbus_node::update::{Announced, Partition, PartitionError, Receiver, SECTOR};
use heatbus_registers::PROTOCOL_VERSION;
use heatbus_registers::enums::UpdateState;
use heatbus_tls::own::{self, Unfit};
use sha2::{Digest as _, Sha256};

use crate::house::{self, BOARD, House};

/// The longest request taken: the root's.
const REQUEST_BYTES: usize = 2432;
/// How long a request may take to arrive, as on the root.
const TIMEOUT: Duration = Duration::from_secs(10);
/// How long a connection takes in what its client sends after the answer,
/// as on the root.
const LINGER: Duration = Duration::from_millis(500);
/// How often the feed looks for what the page sent.
const FEED_POLL: Duration = Duration::from_millis(50);
/// The headers every answer carries.
const SECURITY: Security<'static> = Security { frame_ancestors: "'self'", cache: Cache::NoStore };

/// The bytes the partition holds: the bench's, in 4 KiB sectors.
const PARTITION: usize = 1788 * 1024;
/// How long a sector's erase and programming take, ms, as on the RP2350.
const SECTOR_MS: u64 = 40;
/// How long the root is out of reach as it restarts into an image, ms: the
/// bench's takes some 40 s, most of it the Wi-Fi's.
const RESTART_MS: u64 = 8_000;
/// How often an upload looks whether there is room, or it is done.
const ROOM_POLL: Duration = Duration::from_millis(5);

/// The fingerprint of the root's own certificate, of which there is none here.
const SELF_SIGNED: [u8; 32] = [0xA7; 32];

/// The release key's check, as the coordinator's firmware makes it.
struct ReleaseKey;

impl Checker for ReleaseKey {
    fn signed(&self, image: &Announced, signature: &[u8; SIGNATURE_LEN]) -> bool {
        heatbus_tls::release::verify(RELEASE_KEY.bytes(), &signature::message(image), signature).is_ok()
    }
}

/// The partition an image goes to, in memory.
struct Memory(Vec<u8>);

impl Memory {
    /// The `len` bytes from `offset` on.
    fn part(&mut self, offset: u32, len: usize) -> Option<&mut [u8]> {
        let at = usize::try_from(offset).ok()?;
        self.0.get_mut(at..at.checked_add(len)?)
    }
}

impl Partition for Memory {
    fn capacity(&self) -> u32 {
        u32::try_from(self.0.len()).unwrap_or(u32::MAX)
    }

    fn erase(&mut self, offset: u32) -> Result<(), PartitionError> {
        self.part(offset, SECTOR as usize).ok_or(PartitionError::Erase)?.fill(0xFF);
        Ok(())
    }

    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), PartitionError> {
        self.part(offset, bytes.len()).ok_or(PartitionError::Program)?.copy_from_slice(bytes);
        Ok(())
    }
}

/// The simulated root: the house, and what the admin page's server keeps.
pub struct Root {
    /// The house the root is the top of.
    pub house: House,
    /// Which page the feed says is served (`feed::hello`), where any.
    pub page: Option<String>,
    server: Server,
    key: [u8; KEY_BYTES],
    hash: PasswordHash,
    started: Instant,
    /// What takes a release uploaded, and where to.
    update: Receiver,
    partition: Memory,
    /// When the flash takes the next sector.
    flash_free_ms: u64,
    /// Until when the root is out of reach, restarting into an image.
    down_until_ms: u64,
    /// What a release's signature is checked with.
    checker: Arc<dyn Checker + Send + Sync>,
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

/// A fresh salt for a password's hash, as [`session_key`].
fn salt() -> [u8; password::SALT_BYTES] {
    let mut salt = [0; password::SALT_BYTES];
    salt.copy_from_slice(&session_key()[..password::SALT_BYTES]);
    salt
}

impl Root {
    /// A house just started, whose page takes `password`.
    pub fn new(seed: u64, password: &str) -> Result<Root> {
        if !password::valid(password) {
            bail!("a password of {} to {} bytes", password::MIN_BYTES, password::MAX_BYTES);
        }
        Ok(Root {
            house: House::new(seed),
            page: None,
            server: Server::NEW,
            key: session_key(),
            hash: PasswordHash::new(password.as_bytes(), salt(), password::ITERATIONS),
            started: Instant::now(),
            update: Receiver::new(),
            partition: Memory(vec![0xFF; PARTITION]),
            flash_free_ms: 0,
            down_until_ms: 0,
            checker: Arc::new(ReleaseKey),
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
        if self.update.upload_due() && now_ms >= self.flash_free_ms {
            self.update.write_upload(&mut self.partition);
            self.flash_free_ms = now_ms + SECTOR_MS;
        }
        if self.house.root.take_restart() {
            // Asked from the page: out of reach for as long, and back as it was.
            self.down_until_ms = now_ms + RESTART_MS;
        }
        if self.update.take_apply() {
            // Booted: the receiver starts anew, on trial as the house plays it.
            self.down_until_ms = now_ms + RESTART_MS;
            self.update = Receiver::new();
            self.house.play_rollout(None);
        }
        // The trial is the house's to play; the rest is the receiver's.
        let trial = self.house.update.state == UpdateState::Trial;
        self.update.set_trial(trial);
        if !trial {
            self.house.update = self.update.standing();
        }
    }

    /// Whether the root restarts, out of reach meanwhile.
    fn restarting(&self) -> bool {
        self.now_ms() < self.down_until_ms
    }

    /// Whether `session`, opened under the session key `key`, still holds.
    fn holds(&self, session: &Session, key: &[u8; KEY_BYTES]) -> bool {
        let unix_s = self.house.root.clock().unix_s(self.now_ms());
        self.key == *key && unix_s.is_none_or(|s| session.holds(s))
    }

    /// What `head` with its `body` is answered with, as the root answers it.
    fn answer(&mut self, head: &Head<'_>, body: &[u8]) -> Answer {
        let now_ms = self.now_ms();
        let unix_s = self.house.root.clock().unix_s(now_ms);
        let signer = Signer::new(&self.key);
        let cx = Context { now_ms, now_s: unix_s, signer: Some(&signer), password: Some(&self.hash) };
        let answer = self.server.answer(head, body, &cx);
        match answer {
            Answer::LoggedOutEverywhere => {
                self.key = session_key();
                answer
            }
            // Hashed under the house's lock: a PC takes a moment for it.
            Answer::ChangePassword(next) => {
                self.key = session_key();
                self.hash = PasswordHash::new(next.as_str().as_bytes(), salt(), password::ITERATIONS);
                match unix_s {
                    Some(login_s) => Answer::LoggedIn(Signer::new(&self.key).login(login_s)),
                    None => Answer::Error(Error::NoClock),
                }
            }
            answer => answer,
        }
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
    // Reached over the Wi-Fi the root is on; on none a page reaches, not.
    let accepted_ms = {
        let root = lock(root);
        if !root.house.air.reachable() || root.restarting() {
            return Ok(());
        }
        root.now_ms()
    };
    stream.set_read_timeout(Some(TIMEOUT)).context("setting the read timeout")?;
    let mut buf = [0; REQUEST_BYTES];
    let mut filled = 0;
    let end = loop {
        if let Some(end) = http::end_of_head(&buf[..filled]) {
            break end;
        }
        // 0 where the client closed, and where the head fills the buffer
        // without ending.
        let n = stream.read(&mut buf[filled..]).context("reading a request")?;
        if n == 0 {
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
        Answer::CheckRelease => {
            let answer = check_release(root, &body[..len]);
            log(format!("admin: the release's check: {}", status(&answer)));
            write_answer(&mut stream, &answer)
        }
        Answer::TakeRelease { session, size } => {
            let answer = match take_release(&mut stream, root, size, &buf[end..filled])? {
                Err(e) => Answer::Error(Error::Release(e)),
                Ok(ticket) => {
                    let mut root = lock(root);
                    if root.holds(&session, &key) {
                        root.update
                            .apply_upload(ticket)
                            .map_or_else(|e| Answer::Error(Error::Release(e)), |()| Answer::Taken)
                    } else {
                        root.update.abort_upload(ticket);
                        Answer::Error(Error::Unauthorized)
                    }
                }
            };
            log(format!("admin: the release: {}", status(&answer)));
            write_answer(&mut stream, &answer)?;
            linger(&mut stream)
        }
        Answer::TakeCertificate { size, .. } => {
            let mut text = buf[end..filled].to_vec();
            text.truncate(size);
            let came = text.len();
            text.resize(size, 0);
            stream.read_exact(&mut text[came..]).context("reading a certificate")?;
            let answer = match taken(&text) {
                Ok((served, fingerprint)) => {
                    serve_under(root, Some(served), fingerprint);
                    Answer::Taken
                }
                Err(e) => Answer::Error(Error::Certificate(e)),
            };
            log(format!("admin: the certificate: {}", status(&answer)));
            write_answer(&mut stream, &answer)?;
            linger(&mut stream)
        }
        Answer::RemoveCertificate => {
            serve_under(root, None, SELF_SIGNED);
            write_answer(&mut stream, &Answer::Taken)
        }
        Answer::Place(hash) => {
            let mut out = String::new();
            let path = crash::find_file(house::SOURCES, hash);
            write_place(&mut out, &SECURITY, path, true).map_err(|_| anyhow::anyhow!("an answer too long"))?;
            stream.write_all(out.as_bytes()).context("writing a place")
        }
        // Vite serves the page's files.
        Answer::Page => write_answer(&mut stream, &Answer::Error(Error::NotFound)),
        Answer::Feed { session, .. } => {
            write_answer(&mut stream, &answer)?;
            if lock(root).house.root.wifi_reached(accepted_ms) {
                log("admin: the Wi-Fi on trial is kept".into());
            }
            serve_feed(&mut stream, root, session, key, accepted_ms)
        }
        answer => write_answer(&mut stream, &answer),
    }
}

/// The certificate whose PEM, with its key, is `text`, as the root reads it,
/// and its fingerprint. Nothing is served under it here, on plain HTTP.
fn taken(text: &[u8]) -> Result<(Served, [u8; 32]), certificate::Refused> {
    use certificate::Refused;
    let refused = |unfit| match unfit {
        Unfit::Malformed => Refused::Malformed,
        Unfit::KeyType => Refused::KeyType,
        Unfit::Mismatch => Refused::Mismatch,
    };
    let mut bundle = Bundle::NEW;
    bundle.take(text)?;
    let (chain, key) = bundle.finish()?;
    let leaf = own::arrange(chain, &own::scalar(key).map_err(refused)?).map_err(refused)?;
    let now_s = std::time::UNIX_EPOCH.elapsed().map_or(0, |since| since.as_secs());
    if now_s > leaf.not_after {
        return Err(Refused::Expired);
    }
    let served = Served::new(leaf.names(), leaf.not_after);
    let first = own::certificates(chain).next().unwrap_or_default();
    Ok((served, Sha256::digest(first).into()))
}

/// Tell the house's page that it is served under the owner's certificate, as
/// `own` says, or under the root's own.
fn serve_under(root: &Mutex<Root>, own: Option<Served>, fingerprint: [u8; 32]) {
    let root = &mut lock(root).house.root;
    let status = *root.network_status();
    root.set_network_status(Status { certificate: own, fingerprint: Some(fingerprint), ..status });
}

/// Take in what the client still sends, unread, for as long as the root
/// does: a socket closed on unread data resets the connection, and the
/// answer with it.
fn linger(stream: &mut TcpStream) -> Result<()> {
    stream.shutdown(std::net::Shutdown::Write).context("ending an answer")?;
    stream.set_read_timeout(Some(LINGER)).context("setting the read timeout")?;
    let until = Instant::now() + LINGER;
    let mut sink = [0; REQUEST_BYTES];
    while Instant::now() < until && stream.read(&mut sink).is_ok_and(|n| n > 0) {}
    Ok(())
}

/// Whether the root would take the release whose file's head is `head`.
fn check_release(root: &Mutex<Root>, head: &[u8]) -> Answer {
    let root = lock(root);
    let result = Checked::read(head, &*root.checker)
        .and_then(|read| read.ok_or(Refused::NotRelease))
        .and_then(|(release, _)| root.update.may_upload(&release, root.partition.capacity(), None));
    result.map_or_else(|e| Answer::Error(Error::Release(e)), |()| Answer::Taken)
}

/// Take the release file of `size` bytes from `stream`, `carried` its first,
/// as the root does: into the partition as fast as the flash takes it, and
/// dropped where the sender goes away.
fn take_release(
    stream: &mut TcpStream,
    root: &Mutex<Root>,
    size: usize,
    carried: &[u8],
) -> Result<Result<Ticket, Refused>> {
    let key = lock(root).checker.clone();
    let mut waiting = carried[..carried.len().min(size)].to_vec();
    let mut more = |waiting: &mut Vec<u8>, left: usize| -> Result<usize> {
        let mut some = [0; REQUEST_BYTES];
        let n = stream.read(&mut some[..left.min(REQUEST_BYTES)]).context("reading a release")?;
        if n == 0 {
            bail!("the release's sender went away");
        }
        waiting.extend_from_slice(&some[..n]);
        Ok(n)
    };
    let mut read = waiting.len();
    let (release, head) = loop {
        match Checked::read(&waiting, &*key) {
            Ok(Some(read)) => break read,
            Ok(None) if read < size => read += more(&mut waiting, size - read)?,
            Ok(None) => return Ok(Err(Refused::NotRelease)),
            Err(e) => return Ok(Err(e)),
        }
    };
    let begun = release.whole(head, size).and_then(|()| {
        let mut root = lock(root);
        let capacity = root.partition.capacity();
        root.update.begin_upload(&release, capacity, None)
    });
    let ticket = match begun {
        Ok(ticket) => ticket,
        Err(e) => return Ok(Err(e)),
    };
    waiting.drain(..head);
    loop {
        if waiting.is_empty() && read < size {
            match more(&mut waiting, size - read) {
                Ok(n) => read += n,
                Err(e) => {
                    lock(root).update.abort_upload(ticket);
                    return Err(e);
                }
            }
        }
        let step = {
            let update = &mut lock(root).update;
            let taken = if waiting.is_empty() { Ok(0) } else { update.take_upload(ticket, &waiting) };
            taken.and_then(|taken| Ok((taken, update.upload_ready(ticket)?)))
        };
        match step {
            Err(e) => return Ok(Err(e)),
            Ok((_, true)) => return Ok(Ok(ticket)),
            Ok((taken, false)) => drop(waiting.drain(..taken)),
        }
        if !waiting.is_empty() || read == size {
            std::thread::sleep(ROOM_POLL);
        }
    }
}

/// The status line's code of `answer`, for the log.
const fn status(answer: &Answer) -> &'static str {
    match answer {
        Answer::Page => "the page",
        Answer::Place(_) => "a crash's file, to name",
        Answer::LoggedIn(_) => "logged in",
        Answer::LoggedOut => "logged out",
        Answer::LoggedOutEverywhere => "logged out everywhere",
        Answer::ChangePassword(_) => "a password, to change",
        Answer::Session(_) => "the session holds",
        Answer::Feed { .. } => "the feed",
        Answer::CheckRelease => "a release's head, to check",
        Answer::TakeRelease { .. } => "a release, to take",
        Answer::TakeCertificate { .. } => "a certificate, to take",
        Answer::RemoveCertificate => "a certificate, to remove",
        Answer::Taken => "taken",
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
/// house, until the page closes it, the session ends, or the root leaves the
/// Wi-Fi the connection came over at `accepted_ms`.
fn serve_feed(
    stream: &mut TcpStream,
    root: &Mutex<Root>,
    session: Session,
    key: [u8; KEY_BYTES],
    accepted_ms: u64,
) -> Result<()> {
    stream.set_read_timeout(Some(FEED_POLL)).context("setting the read timeout")?;
    let mut out = [0; MAX_MESSAGE];
    let page = lock(root).page.clone();
    let hello =
        feed::hello(&mut out, BOARD.fw_version, PROTOCOL_VERSION, &session, page.as_deref()).context("hello")?;
    send(stream, Opcode::Text, hello)?;
    let (mut incoming, mut filled) = ([0; REQUEST_BYTES - MAX_MESSAGE], 0);
    let mut watcher = Watcher::NEW;
    let mut tick = Instant::now();
    loop {
        if lock(root).restarting() {
            return close(stream, Close::GoingAway);
        }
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
                        let now_ms = root.now_ms();
                        if root.holds(&session, &key) {
                            let Root { house, update, .. } = &mut *root;
                            let message = &incoming[frame.payload.0..frame.payload.1];
                            let result = feed::carry_out(
                                &ask,
                                message,
                                &mut house.root,
                                &house.root_ports,
                                update,
                                now_ms,
                                &mut out,
                            );
                            Some(result.map(<[u8]>::len))
                        } else {
                            None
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
        let (utc_ms, down, holds) = {
            let root = lock(root);
            if root.house.root.wifi_trial().moved_since(accepted_ms) {
                return Ok(());
            }
            let now_ms = root.now_ms();
            let down = root.house.root.down_pending(&root.house.root_ports, now_ms) != 0;
            (root.house.root.clock().utc_ms(now_ms), down, root.holds(&session, &key))
        };
        if !holds {
            return close(stream, Close::SessionEnded);
        }
        send(stream, Opcode::Text, feed::clock(&mut out, utc_ms, down).context("the clock")?)?;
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

    /// The password changed on the page: the browser that changed it goes on
    /// with its new cookie, every other is logged out, and the old password
    /// opens nothing.
    #[test]
    fn a_changed_password_keeps_its_own_browser_logged_in_alone() {
        let root = Arc::new(Mutex::new(Root::new(1, "simulated").unwrap()));
        lock(&root).step();
        let post = |path: &str, cookie: &str, body: &str| {
            let length = body.len();
            let head = format!("POST {path} HTTP/1.1\r\nHost: h\r\nOrigin: https://h\r\nCookie: {cookie}\r\n");
            exchange(&root, &format!("{head}Content-Length: {length}\r\n\r\n{body}"))
        };
        let cookie = |answer: &str| {
            let set = answer.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).unwrap();
            set.split(';').next().unwrap().to_owned()
        };
        let session = |cookie: &str| exchange(&root, &format!("GET /session HTTP/1.1\r\nCookie: {cookie}\r\n\r\n"));
        let old = cookie(&post("/login", "", "password=simulated"));
        assert!(post("/password", &old, "password=wrong&new=another+one").starts_with("HTTP/1.1 422"));
        assert!(session(&old).starts_with("HTTP/1.1 204"), "nothing changed");
        let changed = post("/password", &old, "password=simulated&new=another+one");
        assert!(changed.starts_with("HTTP/1.1 204"), "{changed}");
        assert!(session(&cookie(&changed)).starts_with("HTTP/1.1 204"));
        assert!(session(&old).starts_with("HTTP/1.1 401"));
        assert!(post("/login", "", "password=simulated").starts_with("HTTP/1.1 401"));
        assert!(post("/login", "", "password=another+one").starts_with("HTTP/1.1 204"));
    }

    /// A certificate and its key sent as PEM: shown on the feed's status, and
    /// gone again; one without its key changes nothing.
    #[test]
    fn a_certificate_is_taken_and_removed() {
        use base64::Engine as _;
        const LEAF: &[u8] = include_bytes!("../../../crates/tls/tests/data/leaf.der");
        const KEY: &[u8] = include_bytes!("../../../crates/tls/tests/data/leaf.pkcs8.der");
        let pem = |label: &str, der: &[u8]| {
            let text = base64::engine::general_purpose::STANDARD.encode(der);
            format!("-----BEGIN {label}-----\n{text}\n-----END {label}-----\n")
        };
        let root = Arc::new(Mutex::new(Root::new(1, "simulated").unwrap()));
        lock(&root).step();
        let post = |path: &str, cookie: &str, body: &str| {
            let length = body.len();
            let head = format!("POST {path} HTTP/1.1\r\nHost: h\r\nOrigin: https://h\r\nCookie: {cookie}\r\n");
            exchange(&root, &format!("{head}Content-Length: {length}\r\n\r\n{body}"))
        };
        let login = post("/login", "", "password=simulated");
        let cookie = login.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).unwrap().split(';').next().unwrap();
        let served = || lock(&root).house.root.network_status().certificate;
        let alone = post("/certificate", cookie, &pem("CERTIFICATE", LEAF));
        assert!(alone.starts_with("HTTP/1.1 422") && alone.contains("private key is missing"), "{alone}");
        assert_eq!(served(), None);
        let both = pem("CERTIFICATE", LEAF) + &pem("PRIVATE KEY", KEY);
        assert!(post("/certificate", "", &both).starts_with("HTTP/1.1 401"));
        let taken = post("/certificate", cookie, &both);
        assert!(taken.starts_with("HTTP/1.1 204"), "{taken}");
        assert!(served().is_some_and(|own| !own.names.is_empty()));
        assert!(post("/certificate/remove", cookie, "").starts_with("HTTP/1.1 204"));
        assert_eq!(served(), None);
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
        assert_ne!(lock(&root).house.root.config().zones[0].normal.0, 250);
    }

    /// Takes any signature whose bytes are all 1.
    struct Ones;

    impl Checker for Ones {
        fn signed(&self, _: &Announced, signature: &[u8; SIGNATURE_LEN]) -> bool {
            *signature == [1; SIGNATURE_LEN]
        }
    }

    /// A release uploaded through the routes: refused by its head alone,
    /// dropped where its sender goes away, taken where it is whole, and its
    /// rollout then played on the house.
    #[test]
    fn a_release_uploaded_is_checked_taken_and_rolled_out() {
        use heatbus_node::update::signature::Signed;
        let root = Arc::new(Mutex::new(Root::new(1, "simulated").unwrap()));
        lock(&root).checker = Arc::new(Ones);
        lock(&root).step();
        let login = exchange(
            &root,
            "POST /login HTTP/1.1\r\nHost: h\r\nOrigin: https://h\r\nContent-Length: 18\r\n\r\npassword=simulated",
        );
        let cookie = login.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).unwrap().split(';').next().unwrap();
        let post = |path: &str, length: usize, body: &str| {
            exchange(
                &root,
                &format!(
                    "POST {path} HTTP/1.1\r\nHost: h\r\nOrigin: https://h\r\nCookie: {cookie}\r\n\
                     Content-Length: {length}\r\n\r\n{body}"
                ),
            )
        };
        // Text, so that a request is a string; its SHA-256 by the receiver's
        // own hasher.
        let image = "heatbus ".repeat(1200);
        let sha256 = <sha2::Sha256 as sha2::Digest>::digest(image.as_bytes()).into();
        let announced = Announced { size: 9600, version: 0x0080, sha256 };
        let head = |signature| format!("{}\n", Signed { image: announced, signature });
        let (good, forged) = (head([1; SIGNATURE_LEN]), head([2; SIGNATURE_LEN]));

        let refused = post("/release/check", forged.len(), &forged);
        assert!(refused.starts_with("HTTP/1.1 422"), "{refused}");
        assert!(post("/release/check", good.len(), &good).starts_with("HTTP/1.1 204"));
        assert_eq!(lock(&root).update.standing().state, UpdateState::Idle, "a check begins nothing");
        let short = format!("{good}{}", &image[1..]);
        assert!(post("/release", short.len(), &short).starts_with("HTTP/1.1 422"));

        // The house's thread, as `node-sim --root` runs it.
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let steps = {
            let (root, stop) = (root.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    lock(&root).step();
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        };
        let whole = format!("{good}{image}");
        let taken = post("/release", whole.len(), &whole);
        assert!(taken.starts_with("HTTP/1.1 204"), "{taken}");
        // Its rollout begins at the house's next second.
        let until = Instant::now() + Duration::from_secs(10);
        while lock(&root).house.update.state != UpdateState::Trial && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        steps.join().unwrap();
        assert_eq!(&lock(&root).partition.0[..image.len()], image.as_bytes());
        assert_eq!(lock(&root).house.update.state, UpdateState::Trial, "its rollout is played");
        // Out of reach as it restarts, then back.
        assert!(lock(&root).restarting());
        lock(&root).down_until_ms = 0;
        let trial = post("/release/check", good.len(), &good);
        assert!(trial.starts_with("HTTP/1.1 409"), "{trial}");
    }

    #[test]
    fn a_short_password_is_refused() {
        assert!(Root::new(1, "short").is_err());
    }
}
