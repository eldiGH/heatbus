//! The Wi-Fi chip, a CYW43439 (§4.9), where the board has one.
//!
//! The Pico 2 W carries it on GP23 (power), GP24 (data), GP25 (chip select)
//! and GP29 (clock): the pins a plain Pico 2 gives its SMPS's power-save
//! input, VBUS sense, LED and VSYS sense. One image runs on both boards
//! (owner, 16.12.2026), so a rollout can never send the wrong one:
//! [`present`] asks for the chip's test pattern before its driver starts,
//! as the driver would wait for it for ever. On a plain Pico 2 the probe
//! only lights the LED for a moment and drives the sense dividers' taps
//! through their resistors.
//!
//! While this coordinator is the root, with a network set
//! (`heatbus_node::network`), [`control`] joins it and keeps it joined,
//! embassy-net takes an address from its DHCP server, and [`ntp`] sets the
//! clock from the NTP server hourly (`heatbus_node::clock::sntp`); the time
//! then travels down the tree as any set time does. Elsewhere the chip
//! stays off the air (§4.9: the network is off while not the root).
//!
//! On the Pico 2 W the status LED is the chip's GPIO 0, driven by
//! [`control`] between its other work: it pauses while a join runs, a few
//! seconds.

use cyw43::{JoinAuth, JoinOptions};
use cyw43_pio::{PioSpi, RM2_CLOCK_DIVIDER};
use defmt::{info, warn};
use embassy_futures::select::{Either, select};
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{DhcpConfig, IpEndpoint, Stack, StackResources};
use embassy_rp::Peri;
use embassy_rp::clocks::RoscRng;
use embassy_rp::dma::Channel;
use embassy_rp::gpio::{Flex, Level, Output};
use embassy_rp::peripherals::{PIN_23, PIN_24, PIN_25, PIN_29, PIO0};
use embassy_rp::pio::{Common, Irq, StateMachine};
use embassy_time::{Duration, Instant, Timer};
use heatbus_node::clock::sntp;
use heatbus_node::network::{Network, Status};
use heatbus_registers::enums::WifiState;
use static_cell::StaticCell;

use crate::{RTC_WAKE, SharedCell};

/// The chip's bus: PIO0's state machine 2, beside the master line's 0 and 1.
/// It waits on DMA and on PIO0's IRQ 0, never on a FIFO, so the shared FIFO
/// wakers (`rs485`) do not reach it.
type Spi = PioSpi<'static, PIO0, 2>;
/// The driver's bus: the power pin and the SPI.
type Bus = cyw43::SpiBus<Output<'static>, Spi>;

/// The chip's firmware, its regulatory data and its board's NVRAM, as
/// embassy ships them for this driver (`cyw43-firmware/README.md`).
static FIRMWARE: &cyw43::Aligned<cyw43::A4, [u8]> = cyw43::aligned_bytes!("../../cyw43-firmware/43439A0.bin");
static CLM: &cyw43::Aligned<cyw43::A4, [u8]> = cyw43::aligned_bytes!("../../cyw43-firmware/43439A0_clm.bin");
static NVRAM: &cyw43::Aligned<cyw43::A4, [u8]> = cyw43::aligned_bytes!("../../cyw43-firmware/nvram_rp2040.bin");

/// What the chip's test register reads (the driver's `FEEDBEAD`).
const TEST_PATTERN: u32 = 0xFEED_BEAD;
/// The test register's address in the bus function.
const TEST_REGISTER: u32 = 0x14;
/// Half a bit of the probe's clock, in core cycles: 5 µs at 150 MHz, so
/// 100 kHz, far below what the chip takes.
const HALF_BIT: u32 = 750;

/// Whether a CYW43439 answers on GP23–25 and GP29: power it up as its
/// driver does (off 20 ms, on 250 ms), read its test register once at a
/// slow clock, and power it down again for the driver.
pub async fn present(
    pwr: Peri<'_, PIN_23>,
    dio: Peri<'_, PIN_24>,
    cs: Peri<'_, PIN_25>,
    clk: Peri<'_, PIN_29>,
) -> bool {
    let mut pwr = Output::new(pwr, Level::Low);
    let mut cs = Output::new(cs, Level::High);
    let mut clk = Output::new(clk, Level::Low);
    let mut dio = Flex::new(dio);
    Timer::after_millis(20).await;
    pwr.set_high();
    Timer::after_millis(250).await;

    // A 32-bit read, incrementing, of the bus function, 4 bytes. Until the
    // driver configures it, the chip takes words as two swapped halves.
    let cmd = ((1 << 30) | (TEST_REGISTER << 11) | 4u32).rotate_left(16);
    cs.set_low();
    dio.set_as_output();
    // The chip samples on the rising edge, and answers on the falling one.
    for bit in (0..32).rev() {
        dio.set_level(Level::from(cmd >> bit & 1 == 1));
        cortex_m::asm::delay(HALF_BIT);
        clk.set_high();
        cortex_m::asm::delay(HALF_BIT);
        clk.set_low();
    }
    dio.set_as_input();
    let mut word = 0u32;
    for _ in 0..32 {
        cortex_m::asm::delay(HALF_BIT);
        word = word << 1 | u32::from(dio.is_high());
        clk.set_high();
        cortex_m::asm::delay(HALF_BIT);
        clk.set_low();
    }
    cs.set_high();
    pwr.set_low();
    let found = word.rotate_left(16) == TEST_PATTERN;
    if !found {
        info!("wifi: no chip (its test register read {=u32:#010x})", word.rotate_left(16));
    }
    found
}

/// How soon a failed join is tried again.
const JOIN_RETRY: Duration = Duration::from_secs(30);
/// How often the signal is read while online.
const RSSI_EVERY: Duration = Duration::from_secs(10);
/// The name the coordinator gives the network's DHCP server: generic, as
/// nothing of the house belongs in it.
const HOSTNAME: &str = "heatbus";
/// Sockets: DHCP, DNS, the NTP client's, and room for MQTT and the admin
/// page.
const SOCKETS: usize = 6;

/// Start the chip's driver on PIO0's state machine 2 and `dma`, the
/// network stack on it, and their tasks.
#[expect(clippy::too_many_arguments, reason = "the chip's pins, and the PIO and DMA it runs on")]
pub async fn start(
    spawner: embassy_executor::Spawner,
    shared: &'static SharedCell,
    common: &mut Common<'static, PIO0>,
    sm: StateMachine<'static, PIO0, 2>,
    irq: Irq<'static, PIO0, 0>,
    dma: Channel<'static>,
    pwr: Peri<'static, PIN_23>,
    dio: Peri<'static, PIN_24>,
    cs: Peri<'static, PIN_25>,
    clk: Peri<'static, PIN_29>,
) {
    static STATE: StaticCell<cyw43::State> = StaticCell::new();
    static RESOURCES: StaticCell<StackResources<SOCKETS>> = StaticCell::new();
    let started = Instant::now();
    let pwr = Output::new(pwr, Level::Low);
    let cs = Output::new(cs, Level::High);
    let spi = PioSpi::new(common, sm, RM2_CLOCK_DIVIDER, irq, cs, dio, clk, dma);
    let state = STATE.init(cyw43::State::new());
    let (device, mut control, runner) = cyw43::new(state, pwr, spi, FIRMWARE, NVRAM).await;
    spawner.spawn(driver(runner).expect("spawned once"));
    control.init(CLM).await;
    control.set_power_management(cyw43::PowerManagementMode::PowerSave).await;
    let mac = control.address().await;
    info!("wifi: chip up in {=u64} ms, MAC {=[u8]:02x}", started.elapsed().as_millis(), mac);

    let mut dhcp = DhcpConfig::default();
    dhcp.hostname = Some(heapless::String::try_from(HOSTNAME).expect("a short name"));
    let config = embassy_net::Config::dhcpv4(dhcp);
    let (stack, runner) = embassy_net::new(device, config, RESOURCES.init(StackResources::new()), RoscRng.next_u64());
    spawner.spawn(net(runner).expect("spawned once"));
    spawner.spawn(self::control(control, stack, shared).expect("spawned once"));
    spawner.spawn(ntp(stack, shared).expect("spawned once"));
}

/// The chip's driver: its bus, its events, its packets.
#[embassy_executor::task]
async fn driver(runner: cyw43::Runner<'static, Bus>) -> ! {
    runner.run().await
}

/// The network stack: its sockets, DHCP and DNS.
#[embassy_executor::task]
async fn net(mut runner: embassy_net::Runner<'static, cyw43::NetDriver<'static>>) -> ! {
    runner.run().await
}

/// The chip's control: join the network the root's settings name, and
/// keep it joined (again after a lost link, at once; after a failed join,
/// in [`JOIN_RETRY`]); leave it when they no longer name one; report where
/// it stands; and drive the status LED on the chip's GPIO 0 with the blink
/// code every board shows (`heatbus_rp::led`).
#[embassy_executor::task]
async fn control(mut control: cyw43::Control<'static>, stack: Stack<'static>, shared: &'static SharedCell) -> ! {
    // The settings it joined with.
    let mut joined: Option<Network> = None;
    let mut retry_at = Instant::MIN;
    let mut rssi_at = Instant::MIN;
    let mut rssi = None;
    loop {
        let now = Instant::now();
        let (on, until) = heatbus_rp::led::level(now.as_millis());
        control.gpio_set(0, on).await;

        let network = shared.lock(|s| s.borrow().coordinator.config().network);
        if let Some(was) = joined
            && (was.wifi() != network.wifi() || !stack.is_link_up())
        {
            if stack.is_link_up() {
                info!("wifi: leaving {=str}", was.ssid.as_str());
                control.leave().await;
            } else {
                warn!("wifi: lost {=str}", was.ssid.as_str());
            }
            joined = None;
            rssi = None;
        }
        let state = match (joined, network.wifi()) {
            (None, Some(wifi)) if now >= retry_at => {
                report(shared, |s| *s = Status { wifi: WifiState::Joining, ..*s });
                info!("wifi: joining {=str}", wifi.ssid);
                match control.join(wifi.ssid, options(wifi.password)).await {
                    Ok(()) => {
                        info!("wifi: joined {=str}; asking for an address", wifi.ssid);
                        joined = Some(network);
                        WifiState::Joining
                    }
                    Err(e) => {
                        warn!("wifi: joining {=str} failed: {}", wifi.ssid, e);
                        retry_at = Instant::now() + JOIN_RETRY;
                        WifiState::Failed
                    }
                }
            }
            (None, Some(_)) => WifiState::Failed,
            (None, None) => WifiState::Off,
            (Some(_), _) if stack.config_v4().is_some() => WifiState::Online,
            (Some(_), _) => WifiState::Joining,
        };
        let address = stack.config_v4().filter(|_| joined.is_some()).map(|c| c.address.address().octets());
        if state == WifiState::Online && now >= rssi_at {
            rssi = i16::try_from(control.get_rssi().await).ok();
            rssi_at = now + RSSI_EVERY;
        }
        report(shared, |s| *s = Status { wifi: state, rssi_dbm: rssi.filter(|_| address.is_some()), address, ..*s });
        Timer::at(Instant::from_millis(until).min(Instant::now() + Duration::from_secs(1))).await;
    }
}

/// How to join a network with `password`: open where there is none, its
/// key as it is where it is 64 hex digits (WPA2 only), else a passphrase
/// for WPA2 or WPA3.
fn options(password: &str) -> JoinOptions<'_> {
    match password.len() {
        0 => JoinOptions::new_open(),
        64 => {
            let mut options = JoinOptions::new(password.as_bytes());
            options.auth = JoinAuth::Wpa2;
            options.passphrase_is_prehashed = true;
            options
        }
        _ => JoinOptions::new(password.as_bytes()),
    }
}

/// Change the network's status as `change` says.
fn report(shared: &SharedCell, change: impl FnOnce(&mut Status)) {
    shared.lock(|s| {
        let coordinator = &mut s.borrow_mut().coordinator;
        let mut status = *coordinator.network_status();
        change(&mut status);
        coordinator.set_network_status(status);
    });
}

/// Set the clock from the root's NTP server while the network is up: at
/// once, then every [`sntp::INTERVAL_MS`], or [`sntp::RETRY_MS`] after a
/// failure.
#[embassy_executor::task]
async fn ntp(stack: Stack<'static>, shared: &'static SharedCell) -> ! {
    let mut rx_meta = [PacketMetadata::EMPTY; 2];
    let mut rx = [0; 2 * sntp::LEN];
    let mut tx_meta = [PacketMetadata::EMPTY; 2];
    let mut tx = [0; 2 * sntp::LEN];
    loop {
        stack.wait_config_up().await;
        let network = shared.lock(|s| s.borrow().coordinator.config().network);
        let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx, &mut tx_meta, &mut tx);
        let wait = match ask(stack, &mut socket, network.ntp_server()).await {
            Ok((received_ms, utc_ms)) => {
                shared.lock(|s| {
                    let coordinator = &mut s.borrow_mut().coordinator;
                    let was = coordinator.clock().utc_ms(received_ms);
                    coordinator.clock_mut().set_ms(received_ms, utc_ms);
                    let mut status = *coordinator.network_status();
                    status.ntp_synced_ms = Some(received_ms);
                    coordinator.set_network_status(status);
                    if let Some(was) = was {
                        let ahead = was.cast_signed() - utc_ms.cast_signed();
                        info!("ntp: {=str}: the clock was {=i64} ms ahead", network.ntp_server(), ahead);
                    } else {
                        info!("ntp: {=str}: the clock set", network.ntp_server());
                    }
                });
                RTC_WAKE.signal(());
                sntp::INTERVAL_MS
            }
            Err(why) => {
                warn!("ntp: {=str}: {=str}", network.ntp_server(), why);
                sntp::RETRY_MS
            }
        };
        drop(socket);
        Timer::after_millis(wait).await;
    }
}

/// Ask `server` for the time on `socket`: when the reply came, on the
/// platform's clock, and UTC then; or why there is none.
async fn ask(stack: Stack<'static>, socket: &mut UdpSocket<'_>, server: &str) -> Result<(u64, u64), &'static str> {
    let addresses = stack.dns_query(server, embassy_net::dns::DnsQueryType::A).await.map_err(|_| "no address")?;
    let address = *addresses.first().ok_or("no address")?;
    socket.bind(0).map_err(|_| "no socket")?;
    let nonce = RoscRng.next_u64();
    let sent_ms = Instant::now().as_millis();
    socket.send_to(&sntp::request(nonce), IpEndpoint::new(address, sntp::PORT)).await.map_err(|_| "not sent")?;
    let mut reply = [0; sntp::LEN];
    let mut timeout = Timer::after_millis(sntp::TIMEOUT_MS);
    loop {
        match select(socket.recv_from(&mut reply), &mut timeout).await {
            Either::First(Ok((n, _))) => {
                let received_ms = Instant::now().as_millis();
                // Another packet: wait on for the reply.
                if let Some(utc_ms) = sntp::utc_ms(&reply[..n], nonce, sent_ms, received_ms) {
                    return Ok((received_ms, utc_ms));
                }
            }
            Either::First(Err(_)) => return Err("a reply too long"),
            Either::Second(()) => return Err("no reply"),
        }
    }
}
