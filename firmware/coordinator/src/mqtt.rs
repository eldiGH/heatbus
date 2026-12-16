//! The root's link to its MQTT broker (§13; `heatbus_node::mqtt`): while
//! this coordinator is the root, with a broker set and its network online,
//! [`run`] connects over TCP with the user and password set and a last will
//! of `offline`, subscribes to the command topics and Home Assistant's
//! status, then publishes what `heatbus_node::mqtt::publish::Publisher`
//! gives, at once and every second, and hands it every message received.
//!
//! It holds the coordinator only for one message at a time, never across
//! an `await`. A broker that cannot be reached, or a connection that drops
//! or goes silent for [`SILENT`], is tried again in [`RETRY`]; one that
//! refuses the user or password in [`REFUSED_RETRY`]. A change of the
//! broker's settings closes the connection and opens one with the new.
//! The password is never logged.

use defmt::{info, warn};
use embassy_futures::select::{Either, select};
use embassy_net::Stack;
use embassy_net::tcp::TcpSocket;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use heatbus_node::mqtt;
use heatbus_node::mqtt::packet::{self, Connect, Packet, Reader, Will};
use heatbus_node::mqtt::publish::{Buffers, PAYLOAD_BYTES, Publisher, TOPIC_BYTES};
use heatbus_node::network::{Mqtt, Network, Status};
use heatbus_registers::enums::MqttState;
use static_cell::StaticCell;

use crate::SharedCell;
use crate::wifi::{report, resolve};

/// How long the broker may take to answer the connection.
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
/// How soon a broker that refused the root is tried again.
const REFUSED_RETRY: Duration = Duration::from_secs(60);
/// How often the publisher is asked for what is due, at the least.
const TICK: Duration = Duration::from_secs(1);

/// The largest packet the root sends: a PUBLISH of the longest topic and
/// payload, with its headers.
const PACKET_BYTES: usize = TOPIC_BYTES + PAYLOAD_BYTES + 8;
/// The largest packet the root reads whole: the commands are short.
const READ_BYTES: usize = 512;

/// What the task keeps between connections, in a static rather than in its
/// future.
struct State {
    publisher: Publisher,
    buffers: Buffers,
    packet: [u8; PACKET_BYTES],
    reader: Reader<READ_BYTES>,
    rx: [u8; 1024],
    tx: [u8; 2048],
}

/// Why a connection ended.
enum Ended {
    /// Not to be connected: not the root, no broker, or no network.
    Off(MqttState),
    /// The broker could not be reached, or the connection dropped.
    Unreachable,
    /// The broker refused the user or password.
    Refused,
    /// The broker's settings changed.
    Changed,
}

/// Keep the root connected to its MQTT broker, as its settings say.
#[embassy_executor::task]
pub async fn run(stack: Stack<'static>, shared: &'static SharedCell) -> ! {
    static STATE: StaticCell<State> = StaticCell::new();
    let state = STATE.init(State {
        publisher: Publisher::new(),
        buffers: Buffers::new(),
        packet: [0; PACKET_BYTES],
        reader: Reader::new(),
        rx: [0; 1024],
        tx: [0; 2048],
    });
    loop {
        let wait = match session(stack, shared, state).await {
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
            Ended::Changed => Duration::from_ticks(0),
        };
        // A change of the settings ends the wait.
        let settings = network(shared);
        let until = Instant::now() + wait;
        while Instant::now() < until && same_broker(&network(shared), &settings) {
            Timer::after(TICK.min(until - Instant::now())).await;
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
    report(shared, |s| *s = Status { mqtt, ..*s });
}

/// One connection, from looking the broker up to its end.
async fn session(stack: Stack<'static>, shared: &'static SharedCell, state: &mut State) -> Ended {
    let settings = network(shared);
    let Some(broker) = settings.mqtt() else { return Ended::Off(MqttState::Off) };
    if !stack.is_config_up() {
        return Ended::Off(MqttState::Waiting);
    }
    set(shared, MqttState::Connecting);
    let State { publisher, buffers, packet: out, reader, rx, tx } = state;
    let mut socket = match open(stack, &broker, rx, tx, reader, out).await {
        Ok(socket) => socket,
        Err(ended) => return ended,
    };
    info!(
        "mqtt: online at {=str}:{=u16} as {=str}, topics under {=str}/",
        broker.host, broker.port, broker.user, broker.prefix
    );
    set(shared, MqttState::Online);
    publisher.connected();
    serve(&mut socket, shared, &settings, publisher, buffers, reader, out).await
}

/// Look `broker` up, connect, and subscribe: the socket, open.
async fn open<'a>(
    stack: Stack<'static>,
    broker: &Mqtt<'_>,
    rx: &'a mut [u8],
    tx: &'a mut [u8],
    reader: &mut Reader<READ_BYTES>,
    out: &mut [u8],
) -> Result<TcpSocket<'a>, Ended> {
    let address = resolve(stack, broker.host).await.map_err(|e| {
        warn!("mqtt: {=str}: {=str}", broker.host, e);
        Ended::Unreachable
    })?;
    let mut socket = TcpSocket::new(stack, rx, tx);
    socket.set_timeout(Some(SILENT));
    match with_timeout(ANSWER, socket.connect((address, broker.port))).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            warn!("mqtt: {=str} ({}:{=u16}): {}", broker.host, address, broker.port, e);
            return Err(Ended::Unreachable);
        }
        Err(_) => {
            warn!("mqtt: {=str} ({}:{=u16}) did not answer", broker.host, address, broker.port);
            socket.abort();
            return Err(Ended::Unreachable);
        }
    }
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
    send(&mut socket, &out[..n]).await.map_err(|()| Ended::Unreachable)?;
    let answer = with_timeout(ANSWER, async {
        loop {
            match reader.packet() {
                Ok(Some(Packet::ConnAck(code))) => return Some(code),
                Ok(Some(_)) => continue,
                Ok(None) => {}
                Err(_) => return None,
            }
            match socket.read(reader.space()).await {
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
    let n = mqtt::subscribe(broker.prefix, 1, out).ok_or(Ended::Off(MqttState::Off))?;
    send(&mut socket, &out[..n]).await.map_err(|()| Ended::Unreachable)?;
    Ok(socket)
}

/// Publish what is due and take what the broker sends, until the
/// connection ends or the broker's settings (`settings`) change.
async fn serve(
    socket: &mut TcpSocket<'_>,
    shared: &SharedCell,
    settings: &Network,
    publisher: &mut Publisher,
    buffers: &mut Buffers,
    reader: &mut Reader<READ_BYTES>,
    out: &mut [u8],
) -> Ended {
    let host = settings.mqtt_host.as_str();
    let mut heard = Instant::now();
    let mut pinged = Instant::now();
    loop {
        if !same_broker(&network(shared), settings) {
            info!("mqtt: the broker's settings changed; reconnecting");
            let _ = send(socket, &packet::BYE).await;
            socket.close();
            return Ended::Changed;
        }
        // Everything due, one message at a time.
        loop {
            let n = shared.lock(|s| {
                let s = s.borrow();
                let m = publisher.next(&s.coordinator, &s.ports, Instant::now().as_millis(), buffers)?;
                let n = packet::publish(m.topic, m.payload, m.retain, out);
                if n.is_none() {
                    warn!("mqtt: {=str}: too large to send", m.topic);
                }
                n
            });
            let Some(n) = n else { break };
            if send(socket, &out[..n]).await.is_err() {
                return Ended::Unreachable;
            }
        }
        if pinged.elapsed() >= PING {
            pinged = Instant::now();
            if send(socket, &packet::PING).await.is_err() {
                return Ended::Unreachable;
            }
        }
        if heard.elapsed() >= SILENT {
            warn!("mqtt: {=str} went silent", host);
            return Ended::Unreachable;
        }
        // What the broker sent, or a second's wait.
        match select(socket.read(reader.space()), Timer::after(TICK)).await {
            Either::First(Ok(0) | Err(_)) => {
                warn!("mqtt: {=str} closed the connection", host);
                return Ended::Unreachable;
            }
            Either::First(Ok(n)) => {
                reader.filled(n);
                heard = Instant::now();
            }
            Either::Second(()) => {}
        }
        loop {
            match reader.packet() {
                Ok(Some(Packet::Publish { topic, payload, .. })) => shared.lock(|s| {
                    let mut s = s.borrow_mut();
                    let s = &mut *s;
                    publisher.take(&mut s.coordinator, &s.ports, topic, payload);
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
}

/// Send all of `bytes`.
async fn send(socket: &mut TcpSocket<'_>, mut bytes: &[u8]) -> Result<(), ()> {
    while !bytes.is_empty() {
        match socket.write(bytes).await {
            Ok(0) | Err(_) => return Err(()),
            Ok(n) => bytes = &bytes[n..],
        }
    }
    Ok(())
}
