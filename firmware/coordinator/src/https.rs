//! The admin page's HTTPS server, on core 1 (§4.9; owner, 16.12.2026): TLS
//! 1.3 by rustls (`heatbus_tls::server`) on a heap of its own, answering as
//! `heatbus_node::admin` says: the login, the session's cookie, and the
//! live feed's WebSocket ([`feed`]), and the page's files, the app's bundle
//! that `build.rs` embeds ([`PAGE`], `heatbus_node::admin::page`); and
//! taking a release sent from it ([`take_release`]), whose flash core 0
//! writes (`crate::uploads`).
//!
//! Its keys are this core's to make ([`keys`]): the certificate's, the
//! session key, and the password's hash ([`change_password`] too), which
//! takes 0.59 s of PBKDF2 that the bus's core must not spend.
//!
//! On the root only. Its certificate ([`certificate`]) is the owner's own,
//! where one was uploaded ([`take_certificate`]), else the board's,
//! self-signed, made from a key the configuration keeps: made once, the
//! same certificate at every start, a new one on `https_renew`. Every response carries the security headers
//! of `heatbus_node::http`, with the origins that may frame the page as
//! set. Plain HTTP on port 80 only redirects to HTTPS ([`redirect`]).
//!
//! The heap is the only one on the board: nothing else allocates (no crate
//! of ours uses `alloc`), so whatever runs out of it is TLS. Running out
//! would panic and reset the board, heating included (a client sending
//! full records on two connections did it, bench 16.12.2026). So the heap
//! is sized for the worst every connection can take at once, and each
//! connection reserves its worst before it starts ([`Reserved`]): never
//! more than [`CONNECTIONS`] served, and one more told the server is busy
//! ([`BUSY_PAGE`]), whatever the clients send.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::fmt::Write as _;
use core::sync::atomic::{AtomicUsize, Ordering};

use defmt::{info, warn};
use embassy_futures::select::{Either, select};
use embassy_net::Stack;
use embassy_net::tcp::TcpSocket;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::semaphore::Semaphore as _;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_alloc::TlsfHeap;
use embedded_io_async::{Read, ReadReady, Write};
use heatbus_node::admin::certificate::{Bundle, Refused as Unwanted};
use heatbus_node::admin::page;
use heatbus_node::admin::password::{self, PasswordHash};
use heatbus_node::admin::session::{self, Session, Signer};
use heatbus_node::admin::watch::{Step, Watcher};
use heatbus_node::admin::websocket::{self, Close, Frame, Opcode};
use heatbus_node::admin::{self, Answer, Context, Server, feed as messages};
use heatbus_node::crash;
use heatbus_node::http;
use heatbus_node::network::{self, KEY_BYTES};
use heatbus_node::text::Text;
use heatbus_node::update::upload::{Checked, Refused, Ticket};
use heatbus_registers::PROTOCOL_VERSION;
use heatbus_registers::enums::HttpsState;
use heatbus_tls::server::crypto::{P256Signing, Secp256r1};
use heatbus_tls::server::hello;
use heatbus_tls::server::stream::{self, TlsStream};
use rand_core::RngCore as _;
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, UnixTime};
use rustls::time_provider::TimeProvider;
use static_cell::ConstStaticCell;

use crate::random::Random;
use crate::wifi;
use crate::{SharedCell, certificate};

/// A slot of [`CONNECTIONS`].
type Slots =
    embassy_sync::semaphore::FairSemaphore<embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex, ACCEPTORS>;

/// The heap's size: what [`CONNECTIONS`] and the busy page's connection
/// can take at worst, the configuration (about 1 KB and the certificates,
/// up to 3.5 KB; twice while it is replaced), and room for the allocator's
/// overhead. An upload is taken into a static (`certificate::TAKING`), and
/// its copy on the way to core 0 is gone before the configuration is made
/// anew. Core 0's stack, from what the statics leave, peaked at 52 KB of 96 KB with it (bench, 16.12.2026).
const HEAP_BYTES: usize = 160 * 1024;
/// A connection served: the most it can take ([`stream::WORST`]).
const FULL: usize = stream::WORST;
/// The busy page's connection reads nothing after its handshake, so its
/// buffer for records takes only the handshake's ([`BUSY_INCOMING`]). The
/// most it took was 18.3 KB, with a hello at every limit of
/// `heatbus_tls::server::hello` (an emulated Cortex-M, 17.12.2026), under
/// the self-signed certificate; the longest chain adds up to 12.3 KB, as
/// rustls holds it three times over (measured on a PC, 21.12.2026).
const BUSY: usize = 31 * 1024;
/// Records the busy page's connection takes: the longest `ClientHello`
/// taken, or the client's Finished.
const BUSY_INCOMING: usize = 4096;
const _: () =
    assert!(BUSY_INCOMING >= 5 + hello::MAX_HELLO, "the busy page's connection takes every hello a full one does");
/// The heap reserved for connections, out of [`HEAP_BYTES`].
const RESERVABLE: usize = CONNECTIONS * FULL + BUSY;
const _: () = assert!(RESERVABLE + 13 * 1024 <= HEAP_BYTES, "room for the configuration and the allocator's overhead");
/// Connections served at once: the page and its live feed.
pub const CONNECTIONS: usize = 2;
/// Sockets listening, more than [`CONNECTIONS`]: embassy-net keeps no
/// backlog, so a client connecting while every socket is busy is refused;
/// one accepted beyond [`CONNECTIONS`] waits for a slot instead, its TLS
/// state not made until then. A browser opens a few at once.
pub const ACCEPTORS: usize = 4;
/// The sockets the admin page takes: [`ACCEPTORS`] and the redirect's.
pub const SOCKETS: usize = ACCEPTORS + REDIRECTS;
/// Sockets listening on plain HTTP's port: two, so that one listens while
/// the other closes (embassy-net keeps no backlog, and a client's second
/// request right after its first was refused with one, bench 16.12.2026).
const REDIRECTS: usize = 2;
/// A handshake, and each request, must be done within this.
const TIMEOUT: Duration = Duration::from_secs(10);
/// After an answer, the next request must begin within this, or the
/// connection ends (review, 20.12.2026). A browser keeps a connection open
/// for its next request, and a page's load takes both [`CONNECTIONS`] (the
/// script and the stylesheet at once): held for [`TIMEOUT`], they kept the
/// feed, a third connection, out until it gave up waiting ([`SLOT_WAIT`])
/// and was told busy; the page showed the root lost for 6 s and went live
/// after 11 s (bench, release 0.111). Below `SLOT_WAIT`, so a connection
/// that waits finds a slot. A browser opens a new one when it needs it.
const IDLE: Duration = Duration::from_secs(1);
const _: () = assert!(IDLE.as_ticks() < SLOT_WAIT.as_ticks(), "an idle connection makes way for a waiting one");
/// How often an idle connection is probed for its peer.
const KEEP_ALIVE: Duration = Duration::from_secs(5);
/// The TCP socket's buffers, each way: statics, not the heap's.
const SOCKET_BYTES: usize = 4096;
/// The port.
const PORT: u16 = 443;

/// The heap, counted so its high-water mark shows.
#[global_allocator]
static HEAP: Counted = Counted { heap: TlsfHeap::empty(), used: AtomicUsize::new(0), peak: AtomicUsize::new(0) };

/// The allocator with what it has handed out, and the most it ever had.
/// Never ask `TlsfHeap` itself what is free or used: it walks every block
/// inside the critical section both cores share, and with an area not on
/// its granularity the walk never ended, holding core 0 (bus, regulation,
/// the watchdog's feed) with core 1 (bench, 16.12.2026).
struct Counted {
    heap: TlsfHeap,
    used: AtomicUsize,
    peak: AtomicUsize,
}

// SAFETY: every call goes to `TlsfHeap`, a sound allocator; the counters
// only add up the sizes it handed out.
#[expect(unsafe_code, reason = "a GlobalAlloc impl is unsafe by definition")]
unsafe impl core::alloc::GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        let p = unsafe { self.heap.alloc(layout) };
        if !p.is_null() {
            let used = self.used.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            self.peak.fetch_max(used, Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: core::alloc::Layout) {
        self.used.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller's contract, passed on.
        unsafe { self.heap.dealloc(ptr, layout) }
    }
}

/// The time rustls asks for: the coordinator's clock, where set.
struct Clock(&'static SharedCell);

impl core::fmt::Debug for Clock {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Clock")
    }
}

impl TimeProvider for Clock {
    fn current_time(&self) -> Option<UnixTime> {
        let now_s = self.0.lock(|s| s.borrow().coordinator.clock().unix_s(Instant::now().as_millis()))?;
        Some(UnixTime::since_unix_epoch(core::time::Duration::from_secs(now_s)))
    }
}

/// The key exchange, drawing on the TRNG.
static KX: Secp256r1 = Secp256r1::new(&Random);

/// The connections being served, up to [`CONNECTIONS`].
static SLOTS: Slots = Slots::new(CONNECTIONS);
/// The one connection past [`CONNECTIONS`] that is told the server is busy
/// ([`BUSY_PAGE`]) and closed: its handshake needs the heap too.
static BUSY_SLOT: Slots = Slots::new(1);
/// How long a connection waits for a slot before it gets the busy page: a
/// browser opens connections for a page's files at once, which a slot
/// soon frees for: once the one before is idle for [`IDLE`], and a browser
/// that was shown a self-signed certificate makes every connection twice.
/// At 2 s a page loaded beside another's feed was refused its stylesheet
/// (bench, 22.12.2026). Below the 5 s the page waits for its feed
/// (`SILENT_MS`, `admin-page/src/lib/link.ts`).
const SLOT_WAIT: Duration = Duration::from_secs(4);
/// How long the busy page's connection takes in what its client sends
/// before it is closed.
const LINGER: Duration = Duration::from_millis(500);
/// What a connection past [`CONNECTIONS`] is sent, as a 503 (a proposal;
/// the admin page may replace it) right after its handshake, then closed. It
/// asks again by itself: nobody may be there to reload a page that landed
/// on it, as one renewed after an update did (bench, 22.12.2026).
const BUSY_PAGE: &str = "<!doctype html><meta charset=utf-8><meta http-equiv=refresh content=5><meta name=viewport content=\"width=device-width\">\
<title>heatbus is busy</title><body style=\"font-family:sans-serif;max-width:32em;margin:3em auto;padding:0 1em\">\
<h1>heatbus is busy</h1><p>The admin page is open somewhere else, and the coordinator serves only a few at a \
time. This one tries again by itself; it helps to close it elsewhere.</p>\n";

/// The heap's area, on the allocator's granularity (16 bytes), so that it
/// uses every byte of it.
#[repr(align(16))]
struct Area([u8; HEAP_BYTES]);

/// The TCP sockets' buffers, two a task.
static BUFFERS: ConstStaticCell<[[u8; SOCKET_BYTES]; 2 * ACCEPTORS]> =
    ConstStaticCell::new([[0; SOCKET_BYTES]; 2 * ACCEPTORS]);

/// The redirect's sockets' buffers, two a task.
static PLAIN: ConstStaticCell<[[u8; HTTP_BYTES]; 2 * REDIRECTS]> =
    ConstStaticCell::new([[0; HTTP_BYTES]; 2 * REDIRECTS]);

/// Start the server: the heap, the configuration, a task a connection.
pub fn start(spawner: embassy_executor::Spawner, stack: Stack<'static>, shared: &'static SharedCell) {
    static AREA: ConstStaticCell<Area> = ConstStaticCell::new(Area([0; HEAP_BYTES]));
    let area = &mut AREA.take().0;
    #[expect(unsafe_code, reason = "the heap's area is handed to the allocator once")]
    // SAFETY: `area` is a `'static` region taken once and never touched
    // again but through the allocator.
    unsafe {
        HEAP.heap.init(area.as_mut_ptr() as usize, HEAP_BYTES);
    }
    spawner.spawn(keys(shared).expect("spawned once"));
    let mut buffers = BUFFERS.take().iter_mut();
    while let (Some(rx), Some(tx)) = (buffers.next(), buffers.next()) {
        spawner.spawn(serve(stack, shared, rx, tx).expect("one task a socket"));
    }
    let mut buffers = PLAIN.take().iter_mut();
    while let (Some(rx), Some(tx)) = (buffers.next(), buffers.next()) {
        spawner.spawn(redirect(stack, rx, tx).expect("one task a socket"));
    }
    info!("https: listening on {=u16}, a heap of {=usize} KB", PORT, HEAP_BYTES / 1024);
}

/// The server's configuration under the board's certificate, while there
/// is one: what each connection is served with, taken when it is accepted.
static CONFIG: Mutex<CriticalSectionRawMutex, RefCell<Option<Arc<ServerConfig>>>> = Mutex::new(RefCell::new(None));

/// The configuration to serve a connection with, if any.
fn config() -> Option<Arc<ServerConfig>> {
    CONFIG.lock(|c| c.borrow().clone())
}

/// Keep the server's keys (§4.9): on the root, make a key for the
/// certificate where the configuration holds none (stored by core 0 with
/// the network's settings), and the self-signed certificate of the key the
/// configuration holds, again whenever it changes (`https_renew`); make a
/// session key where it holds none (none at all, or dropped by a logout
/// everywhere); serve the owner's certificate instead where there is one
/// (`crate::certificate`), which `https_renew` drops with the key; hash a password written over the bus. Off the root, serve
/// nothing.
#[embassy_executor::task]
async fn keys(shared: &'static SharedCell) -> ! {
    // The key whose certificate is served, or would be without the owner's.
    let mut served: Option<[u8; KEY_BYTES]> = None;
    loop {
        let (root, key, has_session_key, pending) = shared.lock(|s| {
            let s = s.borrow();
            let network = &s.coordinator.config().network;
            (
                network.root,
                network.https_key().copied(),
                network.session_key().is_some(),
                network.admin_password_pending().copied(),
            )
        });
        if root && !has_session_key {
            info!("admin: a new session key");
            shared.lock(|s| s.borrow_mut().coordinator.set_session_key(Some(session_key())));
        }
        if let Some(pending) = pending {
            let mut salt = [0; password::SALT_BYTES];
            Random.fill_bytes(&mut salt);
            let started = Instant::now();
            let hash = PasswordHash::new(pending.as_str().as_bytes(), salt, password::ITERATIONS);
            info!("admin: the password hashed in {=u64} ms", started.elapsed().as_millis());
            // A new password drops the session key: the next one at once.
            let key = session_key();
            shared.lock(|s| {
                let coordinator = &mut *s.borrow_mut().coordinator;
                coordinator.set_admin_hash(&pending, hash);
                if coordinator.config().network.session_key().is_none() {
                    coordinator.set_session_key(Some(key));
                }
            });
        }
        match (root, key) {
            (false, _) if served.is_some() || config().is_some() => {
                CONFIG.lock(|c| c.replace(None));
                served = None;
                wifi::report(shared, |s| {
                    s.https = HttpsState::Off;
                    s.fingerprint = None;
                    s.certificate = None;
                });
            }
            (true, None) => {
                wifi::report(shared, |s| s.https = HttpsState::Starting);
                // Renewed over the bus: the way back from a certificate that
                // keeps every browser out. Without one there is nothing to do.
                if certificate::stored(shared) {
                    let _taking = certificate::TAKING.lock().await;
                    match certificate::remove().await {
                        Ok(()) => info!("https: the owner's certificate dropped"),
                        Err(e) => warn!("https: the owner's certificate is still there: {}", e),
                    }
                }
                let key = new_key();
                info!("https: a new key");
                shared.lock(|s| s.borrow_mut().coordinator.set_https_key(key));
            }
            (true, Some(key)) if served != Some(key) => {
                wifi::report(shared, |s| s.https = HttpsState::Starting);
                if let Some(serving) = certificate::serving(shared, &key) {
                    CONFIG.lock(|c| c.replace(Some(serving.config)));
                    let whose = if serving.own.is_some() { "the owner's" } else { "the root's own" };
                    info!("https: serving, {=str} certificate, SHA-256 {=[u8]:02x}", whose, serving.fingerprint);
                    wifi::report(shared, |s| {
                        s.https = HttpsState::Serving;
                        s.fingerprint = Some(serving.fingerprint);
                        s.certificate = serving.own;
                    });
                } else {
                    CONFIG.lock(|c| c.replace(None));
                    wifi::report(shared, |s| {
                        s.https = HttpsState::Failed;
                        s.fingerprint = None;
                        s.certificate = None;
                    });
                }
                served = Some(key);
            }
            _ => {}
        }
        if let Either::Second(()) = select(Timer::after_secs(1), certificate::CHANGED.wait()).await {
            served = None;
        }
    }
}

/// A new session key: 32 bytes from the TRNG.
fn session_key() -> [u8; session::KEY_BYTES] {
    let mut key = [0; session::KEY_BYTES];
    Random.fill_bytes(&mut key);
    key
}

/// A new key: 32 random bytes from the TRNG, drawn again in the rare case
/// they are no P-256 scalar.
fn new_key() -> [u8; KEY_BYTES] {
    loop {
        let mut key = [0; KEY_BYTES];
        Random.fill_bytes(&mut key);
        if P256Signing::from_scalar(&key).is_some() {
            return key;
        }
    }
}

/// The server's configuration under `chain`, whose first certificate is
/// `key`'s.
pub fn configure(
    shared: &'static SharedCell,
    chain: Vec<CertificateDer<'static>>,
    key: P256Signing,
) -> Option<Arc<ServerConfig>> {
    let config = heatbus_tls::server::config(&KX, Arc::new(Clock(shared)), chain, key);
    config.map(Arc::new).map_err(|e| warn!("https: no configuration: {}", defmt::Debug2Format(&e))).ok()
}

/// Plain HTTP's port, which only redirects to HTTPS.
const HTTP_PORT: u16 = 80;
/// The redirect's socket buffers, each way: a request's head fits.
const HTTP_BYTES: usize = 1024;

/// Answer plain HTTP on port 80 with a redirect to the same host and path
/// over HTTPS (`heatbus_node::http`), while the server serves; one request
/// a connection, which is all a redirect needs.
#[embassy_executor::task(pool_size = REDIRECTS)]
async fn redirect(stack: Stack<'static>, rx: &'static mut [u8; HTTP_BYTES], tx: &'static mut [u8; HTTP_BYTES]) -> ! {
    loop {
        let mut socket = TcpSocket::new(stack, &mut rx[..], &mut tx[..]);
        socket.set_timeout(Some(TIMEOUT));
        if socket.accept(HTTP_PORT).await.is_err() {
            continue;
        }
        if config().is_some() {
            let _ = with_timeout(TIMEOUT, answer_plain(stack, &mut socket)).await;
            socket.close();
            let _ = with_timeout(Duration::from_secs(1), socket.flush()).await;
        }
        socket.abort();
        let _ = socket.flush().await;
    }
}

/// Read a plain HTTP request's head from `socket` and redirect it.
async fn answer_plain(stack: Stack<'static>, socket: &mut TcpSocket<'_>) -> Result<(), Ended> {
    let mut request = [0; HTTP_BYTES];
    let mut len = 0;
    let end = loop {
        let n = socket.read(&mut request[len..]).await.map_err(|_| Ended::Request)?;
        if n == 0 {
            return Err(Ended::Request);
        }
        len += n;
        if let Some(end) = http::end_of_head(&request[..len]) {
            break end;
        }
        if len == request.len() {
            return Err(Ended::Request);
        }
    };
    let head = http::Head::parse(&request[..end]).ok_or(Ended::Request)?;
    let mut address = heapless::String::<15>::new();
    if let Some(config) = stack.config_v4() {
        let _ = write!(address, "{}", config.address.address());
    }
    let mut response = heapless::String::<{ HTTP_BYTES }>::new();
    http::write_redirect(&mut response, &http::redirect(&head, &address)).map_err(|_| Ended::Request)?;
    socket.write_all(response.as_bytes()).await.map_err(|_| Ended::Request)?;
    socket.flush().await.map_err(|_| Ended::Request)
}

/// Serve connections one after another.
#[embassy_executor::task(pool_size = ACCEPTORS)]
async fn serve(
    stack: Stack<'static>,
    shared: &'static SharedCell,
    rx: &'static mut [u8; SOCKET_BYTES],
    tx: &'static mut [u8; SOCKET_BYTES],
) -> ! {
    loop {
        let mut socket = TcpSocket::new(stack, &mut rx[..], &mut tx[..]);
        socket.set_timeout(Some(TIMEOUT));
        // A peer gone while nothing is sent (a laptop asleep) is noticed too.
        socket.set_keep_alive(Some(KEEP_ALIVE));
        if socket.accept(PORT).await.is_err() {
            continue;
        }
        let accepted_ms = Instant::now().as_millis();
        // No certificate yet, or not the root: the connection is reset.
        let Some(config) = config() else {
            socket.abort();
            let _ = socket.flush().await;
            continue;
        };
        // A slot, else the busy page's, else nothing: the connection is reset.
        let (slot, busy) = match with_timeout(SLOT_WAIT, SLOTS.acquire(1)).await {
            Ok(slot) => (slot.expect("a semaphore never closed"), false),
            Err(_) => {
                if let Some(slot) = BUSY_SLOT.try_acquire(1) {
                    (slot, true)
                } else {
                    warn!("https: no slot, not even the busy page's");
                    socket.abort();
                    let _ = socket.flush().await;
                    continue;
                }
            }
        };
        let reserved = Reserved::take(if busy { BUSY } else { FULL });
        if let Err(e) = connection(config, shared, &mut socket, busy, accepted_ms).await {
            info!("https: ended: {}", e);
        }
        drop(reserved);
        drop(slot);
        socket.close();
        let _ = with_timeout(Duration::from_secs(1), socket.flush()).await;
        socket.abort();
        info!(
            "https: heap {=usize} B in use, {=usize} B peak, {=usize} B reserved",
            HEAP.used.load(Ordering::Relaxed),
            HEAP.peak.load(Ordering::Relaxed),
            RESERVED.load(Ordering::Relaxed)
        );
    }
}

/// Heap reserved for connections, out of [`RESERVABLE`].
static RESERVED: AtomicUsize = AtomicUsize::new(0);

/// A connection's share of the heap, reserved while it lives. The slots
/// alone keep the sum within [`RESERVABLE`]; this checks that they do.
struct Reserved(usize);

impl Reserved {
    fn take(bytes: usize) -> Reserved {
        let before = RESERVED.fetch_add(bytes, Ordering::Relaxed);
        assert!(before + bytes <= RESERVABLE, "the slots keep the heap's reservations within it");
        Reserved(bytes)
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        RESERVED.fetch_sub(self.0, Ordering::Relaxed);
    }
}

/// Why a connection ended early.
#[derive(defmt::Format)]
enum Ended {
    Timeout,
    Tls,
    Request,
}

/// One connection: the handshake, then requests until the client closes;
/// where `busy`, its first request answered with [`BUSY_PAGE`]. It was
/// accepted at `accepted_ms`. The configuration is let go once the
/// handshake is done, so one replaced does not stay on the heap for as long
/// as a feed does.
async fn connection(
    config: Arc<ServerConfig>,
    shared: &'static SharedCell,
    socket: &mut TcpSocket<'_>,
    busy: bool,
    accepted_ms: u64,
) -> Result<(), Ended> {
    // Who may frame the page, as set when the connection came.
    let frame = shared.lock(|s| s.borrow().coordinator.config().network.admin_frame);
    let frame = network::frame_ancestors(&frame);
    let started = Instant::now();
    let incoming = if busy { BUSY_INCOMING } else { stream::INCOMING };
    let mut tls = TlsStream::new(config, socket, incoming).map_err(|_| Ended::Tls)?;
    match with_timeout(TIMEOUT, tls.handshake()).await {
        Err(_) => return Err(Ended::Timeout),
        Ok(Err(e)) => {
            info!("https: handshake failed: {}", defmt::Display2Format(&e));
            return Err(Ended::Tls);
        }
        Ok(Ok(())) => {}
    }
    let ms = usize::try_from(started.elapsed().as_millis()).unwrap_or(usize::MAX);
    info!("https: handshake in {=usize} ms", ms);
    if busy {
        turn_away(&mut tls, frame).await?;
        return end(tls).await;
    }
    // The request, and in what is left of it once answered, the answer's
    // head or the feed's frames: one buffer, which every acceptor's task
    // carries (core 0's stack is what the statics leave).
    let mut request = [0; REQUEST_BYTES];
    // Bytes of the next request that came with the last.
    let mut carried = 0;
    // Whether this connection has answered a request yet.
    let mut answered = false;
    loop {
        // Once answered, the next request's first byte within IDLE, unless
        // some came with the last. A read cut short is not resumed (rustls's
        // is not cancel-safe): the connection ends.
        if answered && carried == 0 {
            match with_timeout(IDLE, tls.read(&mut request)).await {
                Err(_) | Ok(Ok(0)) => return Ok(()),
                Ok(Ok(n)) => carried = n,
                Ok(Err(_)) => return Err(Ended::Tls),
            }
        }
        answered = true;
        // The whole request within the limit, not each piece of it: a client
        // sending a byte now and then would hold the slot for hours.
        let (head_end, body, len) = match with_timeout(TIMEOUT, request_whole(&mut tls, &mut request, carried)).await {
            Err(_) => return Err(Ended::Timeout),
            Ok(Err(Ended::Request)) => {
                let answer = Answer::Error(admin::Error::BadRequest);
                write_answer(&mut tls, &mut request, frame, &answer, true).await?;
                return end(tls).await;
            }
            Ok(Err(e)) => return Err(e),
            Ok(Ok(None)) => return Ok(()),
            Ok(Ok(Some(lengths))) => lengths,
        };
        let head = http::Head::parse(&request[..head_end]).ok_or(Ended::Request)?;
        let (close, page) = (Server::closes(&head), head.method != "HEAD");
        let answer = match body {
            Ok(n) => settled(shared, &head, &request[head_end..head_end + n]).await,
            Err(e) => Answer::Error(e),
        };
        if let Answer::TakeCertificate { session, size } = answer {
            request.copy_within(head_end..len, 0);
            let answer = take_certificate(&mut tls, shared, &session, size, &mut request, len - head_end).await?;
            write_answer(&mut tls, &mut request, frame, &answer, true).await?;
            return end(tls).await;
        }
        if let Answer::TakeRelease { session, size } = answer {
            // What came of the file with the head, to the front.
            request.copy_within(head_end..len, 0);
            let (ticket, answered) =
                release(&mut tls, shared, frame, &session, size, &mut request, len - head_end).await;
            let ended = if answered.is_ok() { end(tls).await } else { answered };
            // Whether or not its sender still heard the answer: it was asked
            // for, and nothing more is needed.
            if let Some(ticket) = ticket {
                boot_release(shared, ticket);
            }
            return ended;
        }
        // Found while the head is there: the buffer is the answer's after.
        let file = page::find(PAGE, head.target);
        // What came of the next request goes to the front; the rest is the
        // answer's.
        let used = body.map_or(len, |n| head_end + n);
        // More of the next request than leaves room for this one's answer
        // (only a client that pipelines sends any): answered, then closed.
        // An upgrade with more than that of frames behind it loses them
        // (the feed then likely closes with 1002): no browser sends a frame
        // before the 101.
        let close = close || len - used > REQUEST_BYTES - ANSWER_BYTES;
        let used = if close { len } else { used };
        request.copy_within(used..len, 0);
        carried = len - used;
        let scratch = &mut request[carried..];
        match answer {
            Answer::Page => serve_page(&mut tls, scratch, frame, file, close, page).await?,
            Answer::Place(hash) => serve_place(&mut tls, scratch, frame, hash, close).await?,
            Answer::Feed { session, .. } => {
                let key = shared.lock(|s| s.borrow().coordinator.config().network.session_key().copied());
                write_answer(&mut tls, scratch, frame, &answer, false).await?;
                reached(shared, accepted_ms);
                return match feed(&mut tls, shared, session, key, &mut request, carried, accepted_ms).await? {
                    Feed::Closed => end(tls).await,
                    Feed::PeerGone => Ok(()),
                };
            }
            Answer::LoggedOutEverywhere => {
                // The next key at once, so the page's next request is told 401,
                // not that the key is being made.
                let key = session_key();
                shared.lock(|s| s.borrow_mut().coordinator.set_session_key(Some(key)));
                info!("admin: everyone logged out");
                write_answer(&mut tls, scratch, frame, &answer, close).await?;
            }
            answer => write_answer(&mut tls, scratch, frame, &answer, close).await?,
        }
        if close {
            return end(tls).await;
        }
    }
}

/// A page with a session reached the root over a connection accepted at
/// `accepted_ms`: a Wi-Fi on trial is kept, where it came over that one.
fn reached(shared: &'static SharedCell, accepted_ms: u64) {
    if shared.lock(|s| s.borrow_mut().coordinator.wifi_reached(accepted_ms)) {
        info!("wifi: a page came over the network on trial: kept");
        crate::NEWS.signal(());
    }
}

/// The page's files, built from `admin-page/` by `build.rs`.
static PAGE: &[page::File] = include!(concat!(env!("OUT_DIR"), "/admin_page.rs"));
/// Which page that is, as the feed's `hello` tells it.
const PAGE_ID: &str = include_str!(concat!(env!("OUT_DIR"), "/admin_page_id.txt"));

/// Serve the page's `file`, or 404 where the request named none: its head
/// written in `scratch`, its body only where `page` (not for `HEAD`).
async fn serve_page<T: Read + Write>(
    tls: &mut TlsStream<T>,
    scratch: &mut [u8],
    frame: &str,
    file: Option<&page::File>,
    close: bool,
    page: bool,
) -> Result<(), Ended> {
    let Some(file) = file else {
        return write_answer(tls, scratch, frame, &Answer::Error(admin::Error::NotFound), close).await;
    };
    let mut head = Scratch::new(scratch.get_mut(..ANSWER_BYTES).ok_or(Ended::Request)?);
    page::write_head(&mut head, file, frame, close).map_err(|_| Ended::Request)?;
    let body = if page { file.body } else { &[] };
    // And a client that does not take its response.
    let send = async {
        tls.write_all(head.written()).await?;
        tls.write_all(body).await
    };
    with_timeout(TIMEOUT, send).await.map_err(|_| Ended::Timeout)?.map_err(|_| Ended::Tls)
}

/// Name the source file whose path has `hash`, where a panic said it
/// crashed (`heatbus_node::crash`): searched for in the image this root
/// runs, which holds the room units' images too, so every device of its
/// own release is covered; 404 for none. The search reads the whole image,
/// on this core alone and outside the lock, after the other tasks had
/// their turn.
async fn serve_place<T: Read + Write>(
    tls: &mut TlsStream<T>,
    scratch: &mut [u8],
    frame: &str,
    hash: u32,
    close: bool,
) -> Result<(), Ended> {
    embassy_futures::yield_now().await;
    let began = Instant::now();
    let path = crash::find_file(heatbus_rp::update::running_image(), hash);
    info!("admin: the file of hash {=u32:#010x}: {=?} ({=u64} ms)", hash, path, began.elapsed().as_millis());
    let mut out = Scratch::new(scratch.get_mut(..ANSWER_BYTES).ok_or(Ended::Request)?);
    let security = http::Security { frame_ancestors: frame, cache: http::Cache::NoStore };
    admin::write_place(&mut out, &security, path, close).map_err(|_| Ended::Request)?;
    with_timeout(TIMEOUT, tls.write_all(out.written())).await.map_err(|_| Ended::Timeout)?.map_err(|_| Ended::Tls)
}

/// Text written into a buffer: the answers' heads, in what the request
/// leaves of its buffer.
struct Scratch<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> Scratch<'a> {
    const fn new(buf: &'a mut [u8]) -> Scratch<'a> {
        Scratch { buf, len: 0 }
    }

    fn written(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl core::fmt::Write for Scratch<'_> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let end = self.len + text.len();
        self.buf.get_mut(self.len..end).ok_or(core::fmt::Error)?.copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// A request's head and body at most: a browser's head with its cookie, or
/// a login's head and form. Once answered, what the request leaves of it
/// takes the answer's head ([`ANSWER_BYTES`]), or the feed's frames, of
/// which a certificate for the MQTT broker needs the most.
const REQUEST_BYTES: usize = 2512;
/// The longest answer's head, the page's headers and a cookie among them.
const ANSWER_BYTES: usize = 1024;
/// Of the request's buffer, the feed's frames coming in; the rest is for
/// those going out.
const FEED_IN: usize = REQUEST_BYTES - FEED_OUT;
/// Of the request's buffer, a frame going out: its header and a message.
const FEED_OUT: usize = 4 + messages::MAX_MESSAGE;
/// The header of a page's frame: two bytes, its length's two, its mask's four.
const HEADER_IN: usize = 8;
const _: () = assert!(FEED_IN >= HEADER_IN + messages::MAX_ASK, "the page's frames fit");

/// What `head` with its `body` is answered with, once what the server leaves
/// to the platform is done; what takes the connection itself is left still.
async fn settled(shared: &'static SharedCell, head: &http::Head<'_>, body: &[u8]) -> Answer {
    // The one a session is checked under, for what takes longer.
    let key = shared.lock(|s| s.borrow().coordinator.config().network.session_key().copied());
    match answer(shared, head, body) {
        Answer::CheckRelease => check_release(shared, body).await,
        Answer::ChangePassword(next) => change_password(shared, &next, key.as_ref()).await,
        Answer::RemoveCertificate => remove_certificate().await,
        answer => answer,
    }
}

/// What the server answers `head` with its `body`: in the coordinator's
/// time, under its session key and password. A login checks the password
/// here, 0.59 s of this core's.
fn answer(shared: &'static SharedCell, head: &http::Head<'_>, body: &[u8]) -> Answer {
    let now_ms = Instant::now().as_millis();
    let (unix_s, key, hash) = shared.lock(|s| {
        let s = s.borrow();
        let network = &s.coordinator.config().network;
        (s.coordinator.clock().unix_s(now_ms), network.session_key().copied(), network.admin_hash().copied())
    });
    let signer = key.map(|key| Signer::new(&key));
    let cx = Context { now_ms, now_s: unix_s, signer: signer.as_ref(), password: hash.as_ref() };
    // Taken out and put back with no `await` between: the other
    // connection's task cannot come in between on this core.
    let mut server = SERVER.lock(Cell::get);
    let answer = server.answer(head, body, &cx);
    SERVER.lock(|s| s.set(server));
    if let Answer::Error(e) = answer {
        info!("admin: {=str} {=str}: {}", head.method, head.target, e);
    }
    answer
}

/// Keep `next` as the page's password, asked for by a session of the key
/// `under`, with a new session key: the answer carries its token, so the
/// browser that asked goes on, and every other session ends. Another 0.59 s
/// of this core, after the current one's check: the other tasks run between.
async fn change_password(
    shared: &'static SharedCell,
    next: &Text<{ password::MAX_BYTES }>,
    under: Option<&[u8; session::KEY_BYTES]>,
) -> Answer {
    embassy_futures::yield_now().await;
    let mut salt = [0; password::SALT_BYTES];
    Random.fill_bytes(&mut salt);
    let hash = PasswordHash::new(next.as_str().as_bytes(), salt, password::ITERATIONS);
    let key = session_key();
    let now_ms = Instant::now().as_millis();
    let result = shared.lock(|s| {
        let coordinator = &mut *s.borrow_mut().coordinator;
        let login_s = coordinator.clock().unix_s(now_ms).ok_or(admin::Error::NoClock)?;
        let changed = under.is_some_and(|under| coordinator.change_admin_password(hash, under, key));
        if changed { Ok(login_s) } else { Err(admin::Error::Unauthorized) }
    });
    match result {
        Ok(login_s) => {
            info!("admin: the password changed, every other browser logged out");
            Answer::LoggedIn(Signer::new(&key).login(login_s))
        }
        Err(e) => {
            info!("admin: the password not changed: {}", e);
            Answer::Error(e)
        }
    }
}

/// What the server keeps between requests: the count of wrong passwords.
static SERVER: Mutex<CriticalSectionRawMutex, Cell<Server>> = Mutex::new(Cell::new(Server::NEW));

/// Write `answer`: its head, and an error's body, composed in `scratch`.
async fn write_answer<T: Read + Write>(
    tls: &mut TlsStream<T>,
    scratch: &mut [u8],
    frame: &str,
    answer: &Answer,
    close: bool,
) -> Result<(), Ended> {
    let mut out = Scratch::new(scratch.get_mut(..ANSWER_BYTES).ok_or(Ended::Request)?);
    answer
        .write(&mut out, &http::Security { frame_ancestors: frame, cache: http::Cache::NoStore }, close)
        .map_err(|_| Ended::Request)?;
    with_timeout(TIMEOUT, tls.write_all(out.written())).await.map_err(|_| Ended::Timeout)?.map_err(|_| Ended::Tls)
}

/// How often the feed looks for what the page sent, and sends the clock.
const FEED_POLL: Duration = Duration::from_millis(50);
/// How often the feed sends the clock, and checks the session still holds.
const FEED_TICK: Duration = Duration::from_secs(1);

/// Carry out what the page's `ask` asks, read from `message`, and write its
/// result into `out`: its length, or `Err` where it did not fit. Under the
/// lock, as MQTT's commands are, and only while `session`, opened under
/// `key`, still holds, else `None`: the feed's tick looks once a second,
/// and a logout everywhere counts at once. The bus's core then advances on
/// the news.
fn carry_out(
    shared: &'static SharedCell,
    ask: &messages::Ask,
    message: &[u8],
    session: &Session,
    key: Option<&[u8; session::KEY_BYTES]>,
    out: &mut [u8],
) -> Option<Result<usize, Ended>> {
    let now_ms = Instant::now().as_millis();
    shared.lock(|s| {
        let mut s = s.borrow_mut();
        let s = &mut *s;
        if !holds(s, session, key, now_ms) {
            return None;
        }
        let n = messages::carry_out(ask, message, s.coordinator, &s.ports[..], s.update, now_ms, out).map(<[u8]>::len);
        if s.coordinator.has_news() {
            crate::NEWS.signal(());
        }
        if matches!(ask.asked, Ok(messages::Asked::Restart)) {
            // The root's own, if it was: taken once this result is out.
            crate::RESTART.signal(());
        }
        Some(n.ok_or(Ended::Request))
    })
}

/// Whether `session`, opened under `key`, still holds: not once everyone
/// was logged out or the password changed.
fn holds(s: &crate::Shared, session: &Session, key: Option<&[u8; session::KEY_BYTES]>, now_ms: u64) -> bool {
    let same_key = s.coordinator.config().network.session_key() == key;
    same_key && s.coordinator.clock().unix_s(now_ms).is_none_or(|unix_s| session.holds(unix_s))
}

/// How long the root watches an image the line is bringing, to tell a
/// transfer under way from one whose sender went away: many chunks' time,
/// at 9600 baud too.
const LINE_WATCH: Duration = Duration::from_secs(1);
/// How often an upload looks whether core 0 has made room, or is done.
const ROOM_POLL: Duration = Duration::from_millis(5);
/// How long an upload waits for that at most: core 0 writes a sector as
/// soon as its ports are idle, within a transaction's time.
const ROOM_WAIT: Duration = Duration::from_secs(20);

/// The bytes an image the line is bringing has: seen [`LINE_WATCH`] ago,
/// for `Receiver::begin_upload` to tell whether it still moves.
async fn stalled(shared: &'static SharedCell) -> Option<u32> {
    let seen = shared.lock(|s| s.borrow().update.line_transfer());
    if seen.is_some() {
        Timer::after(LINE_WATCH).await;
    }
    seen
}

/// Whether the root would take the release whose file's head is `head`.
/// Its signature's check takes 90 ms of this core.
async fn check_release(shared: &'static SharedCell, head: &[u8]) -> Answer {
    let result = match Checked::read(head, &crate::ReleaseKey) {
        Ok(Some((release, _))) => {
            let seen = stalled(shared).await;
            shared.lock(|s| {
                let s = s.borrow();
                s.update.may_upload(&release, s.slot.size, seen)
            })
        }
        Ok(None) => Err(Refused::NotRelease),
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => Answer::Taken,
        Err(e) => {
            info!("admin: a release not taken: {}", e);
            Answer::Error(admin::Error::Release(e))
        }
    }
}

/// Take the release file of `size` bytes that `session` sends, the first
/// `filled` of them in `buf`, and answer: the release where it is whole and
/// checked, to boot once the connection has ended, and whether the answer
/// went out.
async fn release<T: Read + Write>(
    tls: &mut TlsStream<T>,
    shared: &'static SharedCell,
    frame: &str,
    session: &Session,
    size: usize,
    buf: &mut [u8; REQUEST_BYTES],
    filled: usize,
) -> (Option<Ticket>, Result<(), Ended>) {
    let key = shared.lock(|s| s.borrow().coordinator.config().network.session_key().copied());
    let started = Instant::now();
    let taken = match take_release(tls, shared, size, buf, filled).await {
        Err(ended) => return (None, Err(ended)),
        Ok(Err(e)) => Err(admin::Error::Release(e)),
        Ok(Ok(ticket)) => shared.lock(|s| {
            let mut s = s.borrow_mut();
            if holds(&s, session, key.as_ref(), Instant::now().as_millis()) {
                Ok(ticket)
            } else {
                s.update.abort_upload(ticket);
                Err(admin::Error::Unauthorized)
            }
        }),
    };
    let answer = match taken {
        Ok(_) => {
            info!("admin: a release of {=usize} B taken in {=u64} ms", size, started.elapsed().as_millis());
            Answer::Taken
        }
        Err(e) => {
            info!("admin: a release not taken: {}", e);
            Answer::Error(e)
        }
    };
    (taken.ok(), write_answer(tls, buf, frame, &answer, true).await)
}

/// Have core 0 boot the release of `ticket`.
fn boot_release(shared: &'static SharedCell, ticket: Ticket) {
    match shared.lock(|s| s.borrow_mut().update.apply_upload(ticket)) {
        Ok(()) => crate::UPLOADED.signal(()),
        Err(e) => warn!("admin: the release taken is not booted: {}", e),
    }
}

/// Take the release file into the partition: its head checked, then its
/// image as fast as core 0 writes it. `Ok` once it is whole in flash and is
/// what was signed. A connection that ends early takes the upload with it.
async fn take_release<T: Read + Write>(
    tls: &mut TlsStream<T>,
    shared: &'static SharedCell,
    size: usize,
    buf: &mut [u8; REQUEST_BYTES],
    filled: usize,
) -> Result<Result<Ticket, Refused>, Ended> {
    // Nothing past the file, should the client send more behind it.
    let mut filled = filled.min(size);
    let (release, head) = loop {
        match Checked::read(&buf[..filled], &crate::ReleaseKey) {
            Ok(Some(read)) => break read,
            Ok(None) if filled < size => filled += read_some(tls, buf, filled, size).await?,
            Ok(None) => return Ok(Err(Refused::NotRelease)),
            Err(e) => return Ok(Err(e)),
        }
    };
    if let Err(e) = release.whole(head, size) {
        return Ok(Err(e));
    }
    let seen = stalled(shared).await;
    let begun = shared.lock(|s| {
        let mut s = s.borrow_mut();
        let capacity = s.slot.size;
        s.update.begin_upload(&release, capacity, seen)
    });
    let ticket = match begun {
        Ok(ticket) => ticket,
        Err(e) => return Ok(Err(e)),
    };
    let image = release.image();
    info!("admin: taking release {=u16:#06x}, {=u32} B", image.version, image.size);
    let result = take_image(tls, shared, ticket, size, buf, (head, filled)).await;
    if result.is_err() {
        shared.lock(|s| s.borrow_mut().update.abort_upload(ticket));
        info!("admin: the release's sender went away");
    }
    Ok(result?.map(|()| ticket))
}

/// The image of `ticket`, of a file of `size` bytes: those of `buf` within
/// `held` first, then the rest as it comes.
async fn take_image<T: Read + Write>(
    tls: &mut TlsStream<T>,
    shared: &'static SharedCell,
    ticket: Ticket,
    size: usize,
    buf: &mut [u8; REQUEST_BYTES],
    held: (usize, usize),
) -> Result<Result<(), Refused>, Ended> {
    let (mut from, mut to) = held;
    // The file's bytes read so far.
    let mut read = to;
    let mut waiting_since = Instant::now();
    loop {
        if from == to && read < size {
            let n = read_some(tls, buf, 0, size - read).await?;
            (from, to, read) = (0, n, read + n);
            waiting_since = Instant::now();
        }
        let step = shared.lock(|s| {
            let update = &mut *s.borrow_mut().update;
            let taken = if from < to { update.take_upload(ticket, &buf[from..to])? } else { 0 };
            Ok((taken, update.upload_ready(ticket)?, update.upload_due()))
        });
        let (taken, ready, due) = match step {
            Ok(step) => step,
            Err(e) => return Ok(Err(e)),
        };
        if ready {
            return Ok(Ok(()));
        }
        if due {
            crate::UPLOADED.signal(());
        }
        from += taken;
        if from < to || read == size {
            if waiting_since.elapsed() > ROOM_WAIT {
                return Err(Ended::Timeout);
            }
            Timer::after(ROOM_POLL).await;
        }
    }
}

/// Take the certificate and its key that `session` sends as `size` bytes of
/// PEM, the first `filled` of them in `buf`, and answer. The body is read to
/// its end whatever is wrong with it, so that the client hears why.
async fn take_certificate<T: Read + Write>(
    tls: &mut TlsStream<T>,
    shared: &'static SharedCell,
    session: &Session,
    size: usize,
    buf: &mut [u8; REQUEST_BYTES],
    filled: usize,
) -> Result<Answer, Ended> {
    let Ok(mut bundle) = certificate::TAKING.try_lock() else {
        return Ok(Answer::Error(admin::Error::Certificate(Unwanted::Busy)));
    };
    let result = take_bundle(tls, shared, session, size, buf, filled, &mut bundle).await;
    // They hold the key, however it ended.
    bundle.clear();
    buf.fill(0);
    let Some(taken) = result? else { return Ok(Answer::Error(admin::Error::Unauthorized)) };
    Ok(match taken {
        Ok(()) => {
            info!("admin: a certificate of the owner's taken");
            Answer::Taken
        }
        Err(e) => {
            info!("admin: a certificate not taken: {}", e);
            Answer::Error(admin::Error::Certificate(e))
        }
    })
}

/// [`take_certificate`]'s part that fills `bundle`, which its caller clears:
/// whether the certificate was taken, `None` where the session ended.
async fn take_bundle<T: Read + Write>(
    tls: &mut TlsStream<T>,
    shared: &'static SharedCell,
    session: &Session,
    size: usize,
    buf: &mut [u8; REQUEST_BYTES],
    filled: usize,
    bundle: &mut Bundle,
) -> Result<Option<Result<(), Unwanted>>, Ended> {
    let key = shared.lock(|s| s.borrow().coordinator.config().network.session_key().copied());
    let read = async {
        let mut filled = filled.min(size);
        let mut read = filled;
        let mut taken = bundle.take(&buf[..filled]);
        while read < size {
            filled = read_some(tls, buf, 0, size - read).await?;
            read += filled;
            taken = taken.and_then(|()| bundle.take(&buf[..filled]));
        }
        Ok(taken)
    };
    let taken = with_timeout(TIMEOUT, read).await.map_err(|_| Ended::Timeout)??;
    if !shared.lock(|s| holds(&s.borrow(), session, key.as_ref(), Instant::now().as_millis())) {
        return Ok(None);
    }
    Ok(Some(match taken {
        Ok(()) => certificate::take(shared, bundle).await,
        Err(e) => Err(e),
    }))
}

/// Forget the owner's certificate, and answer.
async fn remove_certificate() -> Answer {
    let Ok(_taking) = certificate::TAKING.try_lock() else {
        return Answer::Error(admin::Error::Certificate(Unwanted::Busy));
    };
    match certificate::remove().await {
        Ok(()) => {
            info!("admin: the owner's certificate removed");
            Answer::Taken
        }
        Err(e) => Answer::Error(admin::Error::Certificate(e)),
    }
}

/// Read what comes next into `buf` from `at` on, up to `end`: how many
/// bytes, at least one.
async fn read_some<T: Read + Write>(
    tls: &mut TlsStream<T>,
    buf: &mut [u8; REQUEST_BYTES],
    at: usize,
    end: usize,
) -> Result<usize, Ended> {
    let end = end.min(buf.len());
    match with_timeout(TIMEOUT, tls.read(&mut buf[at..end])).await {
        Err(_) => Err(Ended::Timeout),
        Ok(Err(_)) => Err(Ended::Tls),
        Ok(Ok(0)) => Err(Ended::Request),
        Ok(Ok(n)) => Ok(n),
    }
}

/// The live feed (`heatbus_node::admin::feed`), for `session`, opened under
/// the session key `key`: hello, then the clock each second and what
/// changed in the tree (`heatbus_node::admin::watch`), until the page
/// closes it, the connection fails, or the session ends (a logout
/// everywhere, a new password: the key is no longer `key`), or the root
/// leaves the Wi-Fi that the connection came over at `accepted_ms`
/// (`heatbus_node::network::trial`), or it is about to restart. Its frames go
/// through `buf`, the request's, whose first `filled` bytes are the page's,
/// sent with its upgrade.
async fn feed<T: Read + Write + ReadReady>(
    tls: &mut TlsStream<T>,
    shared: &'static SharedCell,
    session: Session,
    key: Option<[u8; session::KEY_BYTES]>,
    buf: &mut [u8; REQUEST_BYTES],
    mut filled: usize,
    accepted_ms: u64,
) -> Result<Feed, Ended> {
    let (incoming, out) = buf.split_at_mut(FEED_IN);
    if filled > incoming.len() {
        return close_feed(tls, out, Close::TooBig).await;
    }
    let n = messages::hello(&mut out[4..], crate::FW_VERSION, PROTOCOL_VERSION, &session, Some(PAGE_ID))
        .ok_or(Ended::Request)?
        .len();
    send(tls, out, Opcode::Text, n).await?;
    info!("admin: the feed is open");
    // What the page has been sent of the tree: its first pass, at once, is
    // the snapshot.
    let mut watcher = Watcher::NEW;
    let mut tick = Instant::now();
    loop {
        if crate::RESTARTING.load(Ordering::Relaxed) {
            return close_feed(tls, out, Close::GoingAway).await;
        }
        // A read is not cancel-safe, so the feed reads only once the page
        // has sent something.
        while filled > 0 || tls.read_ready().map_err(|_| Ended::Tls)? {
            loop {
                let frame = match Frame::parse(incoming, filled) {
                    Ok(Some(frame)) => frame,
                    Ok(None) => break,
                    Err(code) => return close_feed(tls, out, code).await,
                };
                match messages::incoming(&frame, incoming) {
                    messages::Incoming::Nothing => {}
                    messages::Incoming::Ask(ask) => {
                        let message = incoming.get(frame.payload.0..frame.payload.1).unwrap_or_default();
                        let n = carry_out(shared, &ask, message, &session, key.as_ref(), &mut out[4..]);
                        let Some(n) = n else {
                            info!("admin: the session ended, the feed with it");
                            return close_feed(tls, out, Close::SessionEnded).await;
                        };
                        send(tls, out, Opcode::Text, n?).await?;
                    }
                    messages::Incoming::Pong => {
                        let (from, to) = frame.payload;
                        out[4..4 + to - from].copy_from_slice(&incoming[from..to]);
                        send(tls, out, Opcode::Pong, to - from).await?;
                    }
                    messages::Incoming::Close(code) => return close_feed(tls, out, code).await,
                }
                incoming.copy_within(frame.len..filled, 0);
                filled -= frame.len;
            }
            if !tls.read_ready().map_err(|_| Ended::Tls)? {
                break;
            }
            // Ready may be half a record, whose rest may never come: the
            // read is bounded, and a read dropped ends the connection with it.
            let read = with_timeout(TIMEOUT, tls.read(&mut incoming[filled..])).await;
            let n = read.map_err(|_| Ended::Timeout)?.map_err(|_| Ended::Tls)?;
            if n == 0 {
                return Ok(Feed::PeerGone);
            }
            filled += n;
        }
        if Instant::now() >= tick {
            tick += FEED_TICK;
            let now_ms = Instant::now().as_millis();
            let (utc_ms, down, holds, moved) = shared.lock(|s| {
                let s = s.borrow();
                let moved = s.coordinator.wifi_trial().moved_since(accepted_ms);
                let down = s.coordinator.down_pending(&s.ports[..], now_ms) != 0;
                (s.coordinator.clock().utc_ms(now_ms), down, holds(&s, &session, key.as_ref(), now_ms), moved)
            });
            if moved {
                info!("admin: the feed ends: another Wi-Fi");
                return Ok(Feed::PeerGone);
            }
            if !holds {
                info!("admin: the session ended, the feed with it");
                return close_feed(tls, out, Close::SessionEnded).await;
            }
            let n = messages::clock(&mut out[4..], utc_ms, down).ok_or(Ended::Request)?.len();
            send(tls, out, Opcode::Text, n).await?;
            // The coordinator is held for one step at a time, so the bus's
            // core waits for no more than one message's writing.
            loop {
                let step = shared.lock(|s| {
                    let s = s.borrow();
                    match watcher.step(s.coordinator, &s.ports[..], &s.update.standing(), now_ms, &mut out[4..]) {
                        Step::Send(text) => Some(Some(text.len())),
                        Step::Quiet => Some(None),
                        Step::Done => None,
                    }
                });
                match step {
                    Some(Some(n)) => send(tls, out, Opcode::Text, n).await?,
                    Some(None) => {}
                    None => break,
                }
            }
        }
        Timer::after(FEED_POLL).await;
    }
}

/// How the feed ended.
enum Feed {
    /// It sent its close frame: the connection is to be ended.
    Closed,
    /// The page closed the connection, or is out of reach.
    PeerGone,
}

/// Close the feed with `code`; `out` as [`send`]'s.
async fn close_feed<T: Read + Write>(tls: &mut TlsStream<T>, out: &mut [u8], code: Close) -> Result<Feed, Ended> {
    info!("admin: the feed closes: {}", code);
    out[4..6].copy_from_slice(&code.payload());
    send(tls, out, Opcode::Close, 2).await?;
    Ok(Feed::Closed)
}

/// Send a frame of `opcode` whose payload, `len` bytes, is at `out[4..]`:
/// its header goes in front of it, so the frame is one record.
async fn send<T: Read + Write>(
    tls: &mut TlsStream<T>,
    out: &mut [u8],
    opcode: Opcode,
    len: usize,
) -> Result<(), Ended> {
    let mut head = [0; 4];
    let n = websocket::header(opcode, len, &mut head);
    out[4 - n..4].copy_from_slice(&head[..n]);
    let frame = out.get(4 - n..4 + len).ok_or(Ended::Request)?;
    with_timeout(TIMEOUT, tls.write_all(frame)).await.map_err(|_| Ended::Timeout)?.map_err(|_| Ended::Tls)
}

/// Answer [`BUSY_PAGE`] at once, the request never read: what the client
/// sends after the handshake stays in the socket, and in no buffer of ours.
async fn turn_away(tls: &mut TlsStream<&mut TcpSocket<'_>>, frame: &str) -> Result<(), Ended> {
    let extra = "Retry-After: 5\r\nConnection: close\r\n";
    let mut scratch = [0; 768];
    let page = respond(tls, &mut scratch, frame, "503 Service Unavailable", extra, BUSY_PAGE);
    with_timeout(TIMEOUT, page).await.map_err(|_| Ended::Timeout)?
}

/// End the connection after its last response: say so, and take in what
/// the client sent meanwhile, unread. A socket closed on unread data resets
/// the connection, and a browser may then show the reset rather than the
/// page.
async fn end(mut tls: TlsStream<&mut TcpSocket<'_>>) -> Result<(), Ended> {
    with_timeout(TIMEOUT, tls.close()).await.map_err(|_| Ended::Timeout)?.map_err(|_| Ended::Tls)?;
    let socket = tls.into_inner();
    let mut sink = [0; 256];
    let _ = with_timeout(LINGER, async {
        while let Ok(n) = socket.read(&mut sink).await
            && n > 0
        {}
    })
    .await;
    Ok(())
}

/// Read a request into `request`, whose first `carried` bytes came with the
/// last: where its head ends, its body's length (or why it is not taken,
/// unread), and the bytes read in all; `None` where the client closed
/// instead. A head that is no request, or too long, is `Ended::Request`.
async fn request_whole<T: Read + Write>(
    tls: &mut TlsStream<T>,
    request: &mut [u8],
    carried: usize,
) -> Result<Option<(usize, Result<usize, admin::Error>, usize)>, Ended> {
    let mut len = carried;
    let end = loop {
        if let Some(end) = http::end_of_head(&request[..len]) {
            break end;
        }
        if len == request.len() {
            return Err(Ended::Request);
        }
        let n = tls.read(&mut request[len..]).await.map_err(|_| Ended::Tls)?;
        if n == 0 {
            return Ok(None);
        }
        len += n;
    };
    let head = http::Head::parse(&request[..end]).ok_or(Ended::Request)?;
    let body = Server::body(&head);
    if let Ok(body) = body {
        if end + body > request.len() {
            return Err(Ended::Request);
        }
        while len < end + body {
            let n = tls.read(&mut request[len..end + body]).await.map_err(|_| Ended::Tls)?;
            if n == 0 {
                return Ok(None);
            }
            len += n;
        }
    }
    Ok(Some((end, body, len)))
}

/// Send a response: `status`, the security headers with `frame` as who may
/// frame the page (`heatbus_node::http::Security`), `extra` header lines,
/// an HTML `body`.
async fn respond<T: Read + Write>(
    tls: &mut TlsStream<T>,
    scratch: &mut [u8],
    frame: &str,
    status: &str,
    extra: &str,
    body: &str,
) -> Result<(), Ended> {
    let mut head = Scratch::new(scratch);
    write!(
        head,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n{}{extra}Content-Length: {}\r\n\r\n",
        http::Security { frame_ancestors: frame, cache: http::Cache::NoStore },
        body.len()
    )
    .map_err(|_| Ended::Request)?;
    tls.write_all(head.written()).await.map_err(|_| Ended::Tls)?;
    tls.write_all(body.as_bytes()).await.map_err(|_| Ended::Tls)
}
