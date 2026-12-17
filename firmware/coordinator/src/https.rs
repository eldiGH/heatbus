//! The admin page's HTTPS server, on core 1 (§4.9; owner, 16.12.2026): TLS
//! 1.3 by rustls (`heatbus_tls::server`) on a heap of its own. For now a
//! test page that shows the heap and the last handshake's time; the admin
//! page comes after.
//!
//! On the root only. Its certificate is the board's own, self-signed
//! (`heatbus_tls::server::cert`), made from a key the configuration keeps
//! ([`certificate`]): made once, the same certificate at every start, a
//! new one on `https_renew`. Every response carries the security headers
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
use core::cell::RefCell;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicUsize, Ordering};

use defmt::{info, warn};
use embassy_net::Stack;
use embassy_net::tcp::TcpSocket;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::semaphore::Semaphore as _;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_alloc::TlsfHeap;
use embedded_io_async::{Read, Write};
use heatbus_node::http;
use heatbus_node::network::{self, KEY_BYTES};
use heatbus_registers::enums::HttpsState;
use heatbus_tls::server::cert;
use heatbus_tls::server::crypto::{P256Signing, Secp256r1};
use heatbus_tls::server::hello;
use heatbus_tls::server::stream::{self, TlsStream};
use rand_core::RngCore as _;
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, UnixTime};
use rustls::time_provider::TimeProvider;
use static_cell::ConstStaticCell;

use crate::SharedCell;
use crate::random::Random;
use crate::wifi;

/// A slot of [`CONNECTIONS`].
type Slots =
    embassy_sync::semaphore::FairSemaphore<embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex, ACCEPTORS>;

/// The heap's size: what [`CONNECTIONS`] and the busy page's connection
/// can take at worst, the configuration (about 1 KB), and room for the
/// allocator's overhead. Core 0's stack, from what the statics leave,
/// peaked at 52 KB of 96 KB with it (bench, 16.12.2026).
const HEAP_BYTES: usize = 160 * 1024;
/// A connection served: the most it can take ([`stream::WORST`]).
const FULL: usize = stream::WORST;
/// The busy page's connection reads nothing after its handshake, so its
/// buffer for records takes only the handshake's ([`BUSY_INCOMING`]). The
/// most it took was 18.3 KB, with a hello at every limit of
/// `heatbus_tls::server::hello` (an emulated Cortex-M, 17.12.2026).
const BUSY: usize = 20 * 1024;
/// Records the busy page's connection takes: the longest `ClientHello`
/// taken, or the client's Finished.
const BUSY_INCOMING: usize = 4096;
const _: () =
    assert!(BUSY_INCOMING >= 5 + hello::MAX_HELLO, "the busy page's connection takes every hello a full one does");
/// The heap reserved for connections, out of [`HEAP_BYTES`].
const RESERVABLE: usize = CONNECTIONS * FULL + BUSY;
const _: () = assert!(RESERVABLE + 16 * 1024 <= HEAP_BYTES, "room for the configuration and the allocator's overhead");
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
/// soon frees for.
const SLOT_WAIT: Duration = Duration::from_secs(2);
/// How long the busy page's connection takes in what its client sends
/// before it is closed.
const LINGER: Duration = Duration::from_millis(500);
/// What a connection past [`CONNECTIONS`] is sent, as a 503 (a proposal;
/// the admin page may replace it) right after its handshake, then closed.
const BUSY_PAGE: &str = "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\">\
<title>heatbus is busy</title><body style=\"font-family:sans-serif;max-width:32em;margin:3em auto;padding:0 1em\">\
<h1>heatbus is busy</h1><p>The admin page is open somewhere else, and the coordinator serves one at a time. \
Close it there, or try again in a moment.</p>\n";

/// The heap's area, on the allocator's granularity (16 bytes), so that it
/// uses every byte of it.
#[repr(align(16))]
struct Area([u8; HEAP_BYTES]);

/// The last handshake's time, in ms.
static HANDSHAKE_MS: AtomicUsize = AtomicUsize::new(0);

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
    spawner.spawn(certificate(shared).expect("spawned once"));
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

/// Keep the server's certificate (§4.9): on the root, make a key where the
/// configuration holds none (stored by core 0 with the network's settings),
/// and the self-signed certificate of the key the configuration holds,
/// again whenever it changes (`https_renew`); off the root, serve nothing.
#[embassy_executor::task]
async fn certificate(shared: &'static SharedCell) -> ! {
    let mut served: Option<[u8; KEY_BYTES]> = None;
    loop {
        let (root, key) = shared.lock(|s| {
            let s = s.borrow();
            let network = &s.coordinator.config().network;
            (network.root, network.https_key().copied())
        });
        match (root, key) {
            (false, _) if served.is_some() || config().is_some() => {
                CONFIG.lock(|c| c.replace(None));
                served = None;
                wifi::report(shared, |s| {
                    s.https = HttpsState::Off;
                    s.fingerprint = None;
                });
            }
            (true, None) => {
                wifi::report(shared, |s| s.https = HttpsState::Starting);
                let key = new_key();
                info!("https: a new key");
                shared.lock(|s| s.borrow_mut().coordinator.set_https_key(key));
            }
            (true, Some(key)) if served != Some(key) => {
                wifi::report(shared, |s| s.https = HttpsState::Starting);
                if let Ok((config, fingerprint)) = server(shared, &key) {
                    CONFIG.lock(|c| c.replace(Some(Arc::new(config))));
                    info!("https: serving, the certificate's SHA-256 {=[u8]:02x}", fingerprint);
                    wifi::report(shared, |s| {
                        s.https = HttpsState::Serving;
                        s.fingerprint = Some(fingerprint);
                    });
                } else {
                    CONFIG.lock(|c| c.replace(None));
                    wifi::report(shared, |s| {
                        s.https = HttpsState::Failed;
                        s.fingerprint = None;
                    });
                }
                served = Some(key);
            }
            _ => {}
        }
        Timer::after_secs(1).await;
    }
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

/// The server's configuration under the self-signed certificate of `key`,
/// and the certificate's fingerprint.
fn server(shared: &'static SharedCell, key: &[u8; KEY_BYTES]) -> Result<(ServerConfig, [u8; 32]), ()> {
    let signing = P256Signing::from_scalar(key).ok_or_else(|| warn!("https: the stored key is no P-256 scalar"))?;
    let mut der = [0; cert::MAX_BYTES];
    let n = cert::self_signed(&signing, &mut der).map_err(|e| warn!("https: {}", e))?;
    let fingerprint = cert::fingerprint(&der[..n]);
    let chain = alloc::vec![CertificateDer::from(der[..n].to_vec())];
    let config = heatbus_tls::server::config(&KX, Arc::new(Clock(shared)), chain, signing)
        .map_err(|e| warn!("https: no configuration: {}", defmt::Debug2Format(&e)))?;
    Ok((config, fingerprint))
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
        if socket.accept(PORT).await.is_err() {
            continue;
        }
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
        if let Err(e) = connection(&config, shared, &mut socket, busy).await {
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
/// where `busy`, its first request answered with [`BUSY_PAGE`].
async fn connection(
    config: &Arc<ServerConfig>,
    shared: &'static SharedCell,
    socket: &mut TcpSocket<'_>,
    busy: bool,
) -> Result<(), Ended> {
    // Who may frame the page, as set when the connection came.
    let frame = shared.lock(|s| s.borrow().coordinator.config().network.admin_frame);
    let frame = network::frame_ancestors(&frame);
    let started = Instant::now();
    let incoming = if busy { BUSY_INCOMING } else { stream::INCOMING };
    let mut tls = TlsStream::new(config.clone(), socket, incoming).map_err(|_| Ended::Tls)?;
    match with_timeout(TIMEOUT, tls.handshake()).await {
        Err(_) => return Err(Ended::Timeout),
        Ok(Err(e)) => {
            info!("https: handshake failed: {}", defmt::Display2Format(&e));
            return Err(Ended::Tls);
        }
        Ok(Ok(())) => {}
    }
    let ms = usize::try_from(started.elapsed().as_millis()).unwrap_or(usize::MAX);
    HANDSHAKE_MS.store(ms, Ordering::Relaxed);
    info!("https: handshake in {=usize} ms", ms);
    if busy {
        // Answered at once, its request never read: what it sends after
        // the handshake stays in the socket, and in no buffer of ours.
        let extra = "Retry-After: 5\r\nConnection: close\r\n";
        let page = respond(&mut tls, frame, "503 Service Unavailable", extra, BUSY_PAGE);
        with_timeout(TIMEOUT, page).await.map_err(|_| Ended::Timeout)??;
        return end(tls).await;
    }
    let mut request = [0; 2048];
    loop {
        // The whole request within the limit, not each piece of it: a client
        // sending a byte now and then would hold the slot for hours.
        let close = match with_timeout(TIMEOUT, request_head(&mut tls, &mut request)).await {
            Err(_) => return Err(Ended::Timeout),
            Ok(Err(e)) => return Err(e),
            Ok(Ok(None)) => return Ok(()),
            Ok(Ok(Some(n))) => http::Head::parse(&request[..n]).is_none_or(|head| head.close),
        };
        let mut body = heapless::String::<512>::new();
        let _ = core::fmt::write(
            &mut body,
            format_args!(
                "<!doctype html><title>heatbus</title><h1>heatbus</h1><p>handshake {} ms; heap {} B in use, {} B peak, {} B reserved</p>\n",
                HANDSHAKE_MS.load(Ordering::Relaxed),
                HEAP.used.load(Ordering::Relaxed),
                HEAP.peak.load(Ordering::Relaxed),
                RESERVED.load(Ordering::Relaxed)
            ),
        );
        let extra = if close { "Connection: close\r\n" } else { "" };
        // And a client that does not take its response.
        with_timeout(TIMEOUT, respond(&mut tls, frame, "200 OK", extra, &body)).await.map_err(|_| Ended::Timeout)??;
        if close {
            return end(tls).await;
        }
    }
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

/// Read a request's head into `request`: its length, or `None` where the
/// client closed instead.
async fn request_head<T: Read + Write>(tls: &mut TlsStream<T>, request: &mut [u8]) -> Result<Option<usize>, Ended> {
    let mut len = 0;
    loop {
        let n = tls.read(&mut request[len..]).await.map_err(|_| Ended::Tls)?;
        if n == 0 {
            return Ok(None);
        }
        len += n;
        if let Some(end) = http::end_of_head(&request[..len]) {
            return Ok(Some(end));
        }
        if len == request.len() {
            return Err(Ended::Request);
        }
    }
}

/// Send a response: `status`, the security headers with `frame` as who may
/// frame the page (`heatbus_node::http::Security`), `extra` header lines,
/// an HTML `body`.
async fn respond<T: Read + Write>(
    tls: &mut TlsStream<T>,
    frame: &str,
    status: &str,
    extra: &str,
    body: &str,
) -> Result<(), Ended> {
    let mut head = heapless::String::<768>::new();
    write!(
        head,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n{}{extra}Content-Length: {}\r\n\r\n",
        http::Security { frame_ancestors: frame },
        body.len()
    )
    .map_err(|_| Ended::Request)?;
    tls.write_all(head.as_bytes()).await.map_err(|_| Ended::Tls)?;
    tls.write_all(body.as_bytes()).await.map_err(|_| Ended::Tls)
}
