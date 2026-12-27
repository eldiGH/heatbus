//! The root's link to its MQTT broker (§13; `heatbus_node::mqtt`): while
//! this coordinator is the root, with a broker set and its network online,
//! [`run`] connects over TCP, or TLS 1.3 where `mqtt_tls` says so
//! (`heatbus_tls`), with the user and password set and a last will of
//! `offline`, subscribes to the command topics and Home Assistant's status,
//! then publishes what `heatbus_node::mqtt::publish::Publisher` gives, at
//! once and every second, and hands it every message received.
//!
//! Over TLS the broker is taken only with a certificate valid now for its
//! host name that leads to a root `heatbus_tls::roots` trusts, and only
//! once it has shown it holds that certificate's key; the time comes from
//! the coordinator's clock, so a TLS connection waits until it is set. The
//! random numbers come from the RP2350's TRNG.
//!
//! The connection is read and written by two loops at once, neither ever
//! cancelled mid-way, as a TLS record half read would break the session.
//! They hold the coordinator only for one message at a time, never across
//! an `await`. A broker that cannot be reached, or a connection that drops
//! or goes silent for [`SILENT`], is tried again in [`RETRY`]; one that
//! refuses the user or password, or fails the TLS handshake, in
//! [`REFUSED_RETRY`]. A change of the broker's settings closes the
//! connection and opens one with the new. The password is never logged.

use core::cell::{Cell, RefCell};
use core::net::Ipv4Addr;

use defmt::{info, warn};
use embassy_futures::select::{Either, select};
use embassy_net::Stack;
use embassy_net::tcp::{self, TcpReader, TcpSocket, TcpWriter};
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex};
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_io_async::{ErrorType, Read, Write};
use embedded_tls::{Aes128GcmSha256, TlsConfig, TlsConnection, TlsContext, TlsError};
use heatbus_node::mqtt;
use heatbus_node::mqtt::packet::{self, Connect, Packet, Reader, Will};
use heatbus_node::mqtt::publish::{Buffers, PAYLOAD_BYTES, Publisher, TOPIC_BYTES};
use heatbus_node::network::{Mqtt, Network};
use heatbus_registers::enums::MqttState;
use heatbus_tls::roots;
use heatbus_tls::verify::{self, Provider, Rejected, Trust, Verifier};
use static_cell::{ConstStaticCell, StaticCell};

// The trusted roots are collected into a list of `verify::ROOTS`, which
// would panic past it.
const _: () = assert!(roots::ALL.len() < verify::ROOTS, "room for the owner's root beside the firmware's");

use crate::SharedCell;
use crate::random::Random;
use crate::wifi::{report, resolve};

/// How long the broker may take to answer the connection, and the TLS
/// handshake.
const ANSWER: Duration = Duration::from_secs(10);
/// The keep-alive the broker is told: it drops the root after one and a
/// half of these without a packet.
const KEEP_ALIVE_S: u16 = 60;
/// How often the root pings the broker, to tell a dead connection.
const PING: Duration = Duration::from_secs(30);
/// How long without a packet from the broker counts as a dead connection:
/// two pings unanswered and some.
const SILENT: Duration = Duration::from_secs(75);
/// How soon a broker that could not be reached is tried again.
const RETRY: Duration = Duration::from_secs(10);
/// How soon a broker that refused the root, or its TLS handshake, is tried
/// again.
const REFUSED_RETRY: Duration = Duration::from_secs(60);
/// How often the publisher is asked for what is due, at the least.
const TICK: Duration = Duration::from_secs(1);

/// Wakes the publisher before its next [`TICK`].
static WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Ask the publisher at once for what is due: a zone changed.
pub fn wake() {
    WAKE.signal(());
}

/// The largest packet the root sends: a PUBLISH of the longest topic and
/// payload, with its headers.
const PACKET_BYTES: usize = TOPIC_BYTES + PAYLOAD_BYTES + 8;
/// The largest packet the root reads whole: the commands are short.
const READ_BYTES: usize = 512;
/// The TCP socket's buffers, each way.
const SOCKET_BYTES: usize = 2048;
/// The largest TLS record a server may send, encrypted (RFC 8446 §5.2:
/// 2^14 bytes and 256 of expansion), which the read buffer must hold
/// whole.
const TLS_READ_BYTES: usize = 16_640;
/// The TLS write buffer: a record of the largest packet, and the
/// handshake's messages.
const TLS_WRITE_BYTES: usize = 4096;

/// The cipher suite offered: the one every TLS 1.3 server must take
/// (RFC 8446 §9.1).
type Suite = Aes128GcmSha256;

/// What the task keeps between connections, in statics rather than in its
/// future; the buffers zeroed in place, never on the stack.
struct State {
    publisher: Publisher,
    buffers: Buffers,
    reader: Reader<READ_BYTES>,
    rng: Random,
    packet: &'static mut [u8; PACKET_BYTES],
    rx: &'static mut [u8; SOCKET_BYTES],
    tx: &'static mut [u8; SOCKET_BYTES],
    tls_read: &'static mut [u8; TLS_READ_BYTES],
    tls_write: &'static mut [u8; TLS_WRITE_BYTES],
}

/// Why a connection ended.
enum Ended {
    /// Not to be connected: not the root, no broker, no network, or (for
    /// TLS) no time yet.
    Off(MqttState),
    /// The broker could not be reached, or the connection dropped.
    Unreachable,
    /// The broker refused the user or password.
    Refused,
    /// The TLS handshake failed.
    Tls,
    /// The broker's settings changed.
    Changed,
}

/// Keep the root connected to its MQTT broker, as its settings say.
#[embassy_executor::task]
pub async fn run(stack: Stack<'static>, shared: &'static SharedCell) -> ! {
    static STATE: StaticCell<State> = StaticCell::new();
    static PACKET: ConstStaticCell<[u8; PACKET_BYTES]> = ConstStaticCell::new([0; PACKET_BYTES]);
    static RX: ConstStaticCell<[u8; SOCKET_BYTES]> = ConstStaticCell::new([0; SOCKET_BYTES]);
    static TX: ConstStaticCell<[u8; SOCKET_BYTES]> = ConstStaticCell::new([0; SOCKET_BYTES]);
    static TLS_READ: ConstStaticCell<[u8; TLS_READ_BYTES]> = ConstStaticCell::new([0; TLS_READ_BYTES]);
    static TLS_WRITE: ConstStaticCell<[u8; TLS_WRITE_BYTES]> = ConstStaticCell::new([0; TLS_WRITE_BYTES]);
    let state = STATE.init(State {
        publisher: Publisher::new(),
        buffers: Buffers::new(),
        reader: Reader::new(),
        rng: Random,
        packet: PACKET.take(),
        rx: RX.take(),
        tx: TX.take(),
        tls_read: TLS_READ.take(),
        tls_write: TLS_WRITE.take(),
    });
    loop {
        // The settings this try goes by: a change while it fails ends the
        // wait after it too.
        let settings = network(shared);
        let (Ok(ended) | Err(ended)) = session(stack, shared, &settings, state).await;
        // What came of settings that are no longer set says nothing of those
        // that are: the broker may close the old connection before `serve`
        // has ended it.
        if !same_broker(&network(shared), &settings) {
            continue;
        }
        let wait = match ended {
            Ended::Off(why) => {
                set(shared, why);
                TICK
            }
            Ended::Unreachable => {
                set(shared, MqttState::Unreachable);
                RETRY
            }
            Ended::Refused => {
                set(shared, MqttState::Refused);
                REFUSED_RETRY
            }
            Ended::Tls => {
                set(shared, MqttState::TlsFailed);
                REFUSED_RETRY
            }
            // Changed, and changed back.
            Ended::Changed => Duration::from_ticks(0),
        };
        // A change of the settings ends the wait.
        let until = Instant::now() + wait;
        while Instant::now() < until && same_broker(&network(shared), &settings) {
            Timer::at(until.min(Instant::now() + TICK)).await;
        }
    }
}

/// The root's network settings.
fn network(shared: &SharedCell) -> Network {
    shared.lock(|s| s.borrow().coordinator.config().network)
}

/// Whether `a` and `b` name the same broker, the same way.
fn same_broker(a: &Network, b: &Network) -> bool {
    a.mqtt() == b.mqtt()
}

/// Show where the link stands.
fn set(shared: &SharedCell, mqtt: MqttState) {
    report(shared, |s| *s = s.with_mqtt(mqtt));
}

/// One connection, from looking the broker up to its end: why it ended,
/// as `Ok` once it was online, else as `Err`.
/// The connection is made with `settings`.
async fn session(
    stack: Stack<'static>,
    shared: &'static SharedCell,
    settings: &Network,
    state: &mut State,
) -> Result<Ended, Ended> {
    let broker = settings.mqtt().ok_or(Ended::Off(MqttState::Off))?;
    if !stack.is_config_up() {
        return Err(Ended::Off(MqttState::Waiting));
    }
    // A certificate's validity needs the time.
    let now_s = shared.lock(|s| s.borrow().coordinator.clock().unix_s(Instant::now().as_millis()));
    let now_s = match (broker.tls, now_s) {
        (false, _) => 0,
        (true, Some(now_s)) => now_s,
        (true, None) => return Err(Ended::Off(MqttState::Waiting)),
    };
    set(shared, MqttState::Connecting);
    let State { publisher, buffers, reader, rng, packet: out, rx, tx, tls_read, tls_write } = state;
    let (out, tls_read, tls_write) = (&mut out[..], &mut tls_read[..], &mut tls_write[..]);
    let mut socket = connect(stack, &broker, &mut rx[..], &mut tx[..]).await?;
    let link = Link { shared, settings, broker: &broker };
    if !broker.tls {
        link.hello(&mut socket, reader, out).await?;
        let (input, output) = socket.split();
        return Ok(link.serve(input, output, publisher, buffers, reader, out).await);
    }

    let (input, output) = socket.split();
    let (input, output) = (Mutex::new(input), Mutex::new(output));
    let mut tls: TlsConnection<'_, Duplex<'_, '_>, Suite> =
        TlsConnection::new(Duplex { input: &input, output: &output }, tls_read, tls_write);
    // The firmware's root and the owner's, unless the owner turned the
    // check off.
    let trusted: heapless::Vec<&[u8], { verify::ROOTS }> = roots::ALL.iter().copied().chain(broker.ca).collect();
    let trust = if broker.insecure { Trust::Anyone } else { Trust::Roots(&trusted) };
    let verifier = Verifier::new(broker.host, now_s, trust).ok_or(Ended::Off(MqttState::Off))?;
    let mut provider = Provider::new(&mut *rng, verifier);
    // No server name sent for an address, which TLS does not allow there.
    let config = TlsConfig::new();
    let config = if broker.host.parse::<Ipv4Addr>().is_ok() { config } else { config.with_server_name(broker.host) };
    let started = Instant::now();
    match with_timeout(ANSWER, tls.open(TlsContext::new(&config, &mut provider))).await {
        Ok(Ok(())) if provider.verified() => {
            let checked = if broker.insecure { ", its certificate unchecked" } else { "" };
            info!("mqtt: TLS with {=str} in {=u64} ms{=str}", broker.host, started.elapsed().as_millis(), checked);
        }
        Ok(Ok(())) => {
            warn!("mqtt: {=str} finished the TLS handshake without proving who it is", broker.host);
            return Err(Ended::Tls);
        }
        Ok(Err(e)) => return Err(tls_failed(&broker, e, provider.rejected())),
        Err(_) => {
            warn!("mqtt: {=str} did not finish the TLS handshake", broker.host);
            return Err(Ended::Unreachable);
        }
    }
    link.hello(&mut tls, reader, out).await?;
    let (input, output) = tls.split();
    Ok(link.serve(input, output, publisher, buffers, reader, out).await)
}

/// Why a TLS handshake failed, logged: the verifier's reason where it
/// refused the server.
fn tls_failed(broker: &Mqtt<'_>, e: TlsError, rejected: Option<Rejected>) -> Ended {
    match (e, rejected) {
        (_, Some(why)) => {
            warn!("mqtt: {=str} refused over TLS: {}", broker.host, why);
            Ended::Tls
        }
        (TlsError::Io(_) | TlsError::IoError | TlsError::ConnectionClosed, None) => {
            warn!("mqtt: {=str} closed the connection during the TLS handshake", broker.host);
            Ended::Unreachable
        }
        (e, None) => {
            warn!("mqtt: TLS with {=str} failed: {}", broker.host, e);
            Ended::Tls
        }
    }
}

/// Look `broker` up and open a TCP connection to it.
async fn connect<'a>(
    stack: Stack<'static>,
    broker: &Mqtt<'_>,
    rx: &'a mut [u8],
    tx: &'a mut [u8],
) -> Result<TcpSocket<'a>, Ended> {
    let address = resolve(stack, broker.host).await.map_err(|e| {
        warn!("mqtt: {=str}: {=str}", broker.host, e);
        Ended::Unreachable
    })?;
    let mut socket = TcpSocket::new(stack, rx, tx);
    socket.set_timeout(Some(SILENT));
    // embassy-net's connect waits for ever where no SYN is answered.
    match with_timeout(ANSWER, socket.connect((address, broker.port))).await {
        Ok(Ok(())) => Ok(socket),
        Ok(Err(e)) => {
            warn!("mqtt: {=str} ({}:{=u16}): {}", broker.host, address, broker.port, e);
            Err(Ended::Unreachable)
        }
        Err(_) => {
            warn!("mqtt: {=str} ({}:{=u16}) did not answer", broker.host, address, broker.port);
            socket.abort();
            Err(Ended::Unreachable)
        }
    }
}

/// One connection's settings.
#[derive(Clone, Copy)]
struct Link<'a> {
    shared: &'a SharedCell,
    /// The network settings it was opened with.
    settings: &'a Network,
    broker: &'a Mqtt<'a>,
}

impl Link<'_> {
    /// Connect as the root over `io`, and subscribe.
    async fn hello<Io: Read + Write>(
        self,
        io: &mut Io,
        reader: &mut Reader<READ_BYTES>,
        out: &mut [u8],
    ) -> Result<(), Ended> {
        let broker = self.broker;
        *reader = Reader::new();
        let status = mqtt::status_topic(broker.prefix);
        let client_id = mqtt::client_id(broker.prefix);
        let (Some(status), Some(client_id)) = (status.as_str(), client_id.as_str()) else {
            return Err(Ended::Off(MqttState::Off));
        };
        let connect = Connect {
            client_id,
            user: broker.user,
            password: broker.password,
            will: Some(Will { topic: status, payload: b"offline", retain: true }),
            keep_alive_s: KEEP_ALIVE_S,
        };
        let n = packet::connect(&connect, out).ok_or(Ended::Off(MqttState::Off))?;
        send(io, &out[..n]).await.map_err(|()| Ended::Unreachable)?;
        let answer = with_timeout(ANSWER, async {
            loop {
                match reader.packet() {
                    Ok(Some(Packet::ConnAck(code))) => return Some(code),
                    Ok(Some(_)) => continue,
                    Ok(None) => {}
                    Err(_) => return None,
                }
                match io.read(reader.space()).await {
                    Ok(0) | Err(_) => return None,
                    Ok(n) => reader.filled(n),
                }
            }
        })
        .await;
        match answer {
            Ok(Some(0)) => {}
            Ok(Some(code)) => {
                // 4: a bad user or password; 5: not authorised.
                warn!("mqtt: {=str} refused user {=str} (code {=u8})", broker.host, broker.user, code);
                return Err(Ended::Refused);
            }
            Ok(None) | Err(_) => {
                warn!("mqtt: {=str} did not answer", broker.host);
                return Err(Ended::Unreachable);
            }
        }
        let n = mqtt::subscribe(broker.prefix, broker.commands, 1, out).ok_or(Ended::Off(MqttState::Off))?;
        send(io, &out[..n]).await.map_err(|()| Ended::Unreachable)?;
        info!(
            "mqtt: online at {=str}:{=u16}{=str} as {=str}, topics under {=str}/",
            broker.host,
            broker.port,
            if broker.tls { " over TLS" } else { "" },
            broker.user,
            broker.prefix
        );
        // Not where they changed meanwhile: `serve` then ends it at once.
        if same_broker(&network(self.shared), self.settings) {
            set(self.shared, MqttState::Online);
        }
        Ok(())
    }

    /// Publish what is due through `output`, and take what the broker sends
    /// through `input`, until the connection ends or the broker's settings
    /// change.
    async fn serve<R: Read, W: Write>(
        self,
        mut input: R,
        mut output: W,
        publisher: &mut Publisher,
        buffers: &mut Buffers,
        reader: &mut Reader<READ_BYTES>,
        out: &mut [u8],
    ) -> Ended {
        let host = self.broker.host;
        let shared = self.shared;
        publisher.connected();
        let publisher = RefCell::new(publisher);
        let heard = Cell::new(Instant::now());
        let receive = async {
            loop {
                match input.read(reader.space()).await {
                    Ok(0) | Err(_) => {
                        warn!("mqtt: {=str} closed the connection", host);
                        return Ended::Unreachable;
                    }
                    Ok(n) => {
                        reader.filled(n);
                        heard.set(Instant::now());
                    }
                }
                loop {
                    match reader.packet() {
                        Ok(Some(Packet::Publish { topic, payload, retain })) => shared.lock(|cell| {
                            let mut held = cell.borrow_mut();
                            let held = &mut *held;
                            publisher.borrow_mut().take(held.coordinator, &held.ports[..], topic, payload, retain);
                            if held.coordinator.has_news() {
                                crate::NEWS.signal(());
                            }
                        }),
                        Ok(Some(Packet::SubAck { granted: false, .. })) => {
                            warn!("mqtt: {=str} refused a subscription: commands may not arrive", host);
                        }
                        Ok(Some(_)) => {}
                        Ok(None) => break,
                        Err(e) => {
                            warn!("mqtt: {=str}: {}", host, e);
                            return Ended::Unreachable;
                        }
                    }
                }
            }
        };
        let transmit = async {
            let mut pinged = Instant::now();
            loop {
                if !same_broker(&network(shared), self.settings) {
                    info!("mqtt: the broker's settings changed; reconnecting");
                    // A clean end has the broker drop the will, and where
                    // the broker or the prefix is another now, nothing else
                    // would clear the retained `online`.
                    let status = mqtt::status_topic(self.broker.prefix);
                    let offline = status.as_str().and_then(|topic| packet::publish(topic, b"offline", true, out));
                    if let Some(n) = offline {
                        let _ = send(&mut output, &out[..n]).await;
                    }
                    let _ = send(&mut output, &packet::BYE).await;
                    return Ended::Changed;
                }
                // Everything due, one message at a time.
                loop {
                    let n = shared.lock(|cell| {
                        let held = cell.borrow();
                        let now_ms = Instant::now().as_millis();
                        let mut publisher = publisher.borrow_mut();
                        let m = publisher.next(held.coordinator, &held.ports[..], now_ms, buffers)?;
                        let n = packet::publish(m.topic, m.payload, m.retain, out);
                        if n.is_none() {
                            warn!("mqtt: {=str}: too large to send", m.topic);
                        }
                        n
                    });
                    let Some(n) = n else { break };
                    if send(&mut output, &out[..n]).await.is_err() {
                        return Ended::Unreachable;
                    }
                }
                if pinged.elapsed() >= PING {
                    pinged = Instant::now();
                    if send(&mut output, &packet::PING).await.is_err() {
                        return Ended::Unreachable;
                    }
                }
                if heard.get().elapsed() >= SILENT {
                    warn!("mqtt: {=str} went silent", host);
                    return Ended::Unreachable;
                }
                select(Timer::after(TICK), WAKE.wait()).await;
            }
        };
        match select(receive, transmit).await {
            Either::First(ended) | Either::Second(ended) => ended,
        }
    }
}

/// Send all of `bytes`, and flush them out (TLS keeps a record until then).
async fn send<W: Write>(w: &mut W, bytes: &[u8]) -> Result<(), ()> {
    w.write_all(bytes).await.map_err(|_| ())?;
    w.flush().await.map_err(|_| ())
}

/// A TCP connection's two halves as one, which TLS can split again: its
/// reader and writer may then wait at once, each half behind its own lock.
#[derive(Clone, Copy)]
struct Duplex<'a, 's> {
    input: &'a Mutex<NoopRawMutex, TcpReader<'s>>,
    output: &'a Mutex<NoopRawMutex, TcpWriter<'s>>,
}

impl ErrorType for Duplex<'_, '_> {
    type Error = tcp::Error;
}

impl Read for Duplex<'_, '_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, tcp::Error> {
        self.input.lock().await.read(buf).await
    }
}

impl Write for Duplex<'_, '_> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, tcp::Error> {
        self.output.lock().await.write(buf).await
    }

    async fn flush(&mut self) -> Result<(), tcp::Error> {
        self.output.lock().await.flush().await
    }
}
