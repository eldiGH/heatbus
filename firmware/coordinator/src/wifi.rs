//! The Wi-Fi chip, a CYW43439 (§4.9), where the board has one.
//!
//! The Pico 2 W carries it on GP23 (power), GP24 (data), GP25 (chip select)
//! and GP29 (clock): the pins a plain Pico 2 gives its SMPS's power-save
//! input, VBUS sense, LED and VSYS sense. One image runs on both boards
//! (owner, 16.12.2026), so a rollout can never send the wrong one:
//! [`present`] asks for the chip's test pattern before its driver starts,
//! as the driver would wait for it for ever, and without the driver, whose
//! PIO program and DMA a board without the chip should not run (bench,
//! 16.12.2026: a plain Pico 2 reset 0.4 s into the driver's start). On a
//! plain Pico 2 the probe only lights the LED for a moment and drives the
//! sense dividers' taps through their resistors. The chip reads its data
//! line as it powers up to choose its bus, gSPI where the line is low, so
//! the probe holds GP24 low until it has power (bench, 16.12.2026: with
//! the line floating the chip never answered). [`start`] still gives the
//! driver [`CHIP_TIMEOUT`].
//!
//! While this coordinator is the root, with a network set
//! (`heatbus_node::network`), [`control`] joins it and keeps it joined
//! (or the one on trial from the admin page, `network::trial`),
//! embassy-net takes an address from its DHCP server, and [`ntp`] sets the
//! clock from the NTP server hourly (`heatbus_node::clock::sntp`); the time
//! then travels down the tree as any set time does; `crate::mqtt`
//! publishes to the MQTT broker, where one is set. Elsewhere the chip
//! stays off the air (§4.9: the network is off while not the root).
//!
//! On the Pico 2 W the status LED is the chip's GPIO 0, driven by
//! [`control`] between its other work: it pauses while a join runs, a few
//! seconds.

use cyw43::{JoinAuth, JoinOptions};
use cyw43_pio::{PioSpi, RM2_CLOCK_DIVIDER};
use defmt::{info, warn};
use embassy_futures::select::{Either, select};
use embassy_net::dns::DnsQueryType;
use embassy_net::raw::{IpProtocol, IpVersion, PacketMetadata as RawMeta, RawSocket};
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{DhcpConfig, HardwareAddress, IpAddress, IpEndpoint, Ipv4Address, Stack, StackResources};
use embassy_rp::Peri;
use embassy_rp::clocks::RoscRng;
use embassy_rp::dma::Channel;
use embassy_rp::gpio::{Flex, Level, Output};
use embassy_rp::peripherals::{PIN_23, PIN_24, PIN_25, PIN_29, PIO0, TRNG};
use embassy_rp::pio::{Common, Irq, StateMachine};
use embassy_rp::trng::Trng;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use heatbus_node::clock::sntp;
use heatbus_node::network::nearby::List;
use heatbus_node::network::{DEFAULT_NTP_SERVER, NTP_BYTES, Status, Wifi, dhcp};
use heatbus_node::text::Text;
use heatbus_registers::enums::{NtpSource, WifiState};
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

/// How long the driver has to bring the chip up, its firmware loaded,
/// before the board counts as one without a chip.
pub const CHIP_TIMEOUT: Duration = Duration::from_secs(3);

/// What the chip's test register reads (the driver's `FEEDBEAD`).
const TEST_PATTERN: u32 = 0xFEED_BEAD;
/// The test register's address in the bus function.
const TEST_REGISTER: u32 = 0x14;
/// Half a bit of the probe's clock, in core cycles: 5 µs at 150 MHz, so
/// 100 kHz, far below what the chip takes.
const HALF_BIT: u32 = 750;
/// Reads of the test register before the chip counts as absent: its
/// driver, too, reads until the pattern comes back.
const TEST_READS: u32 = 20;

/// Whether a CYW43439 answers on GP23–25 and GP29: power it up as its
/// driver does (off 20 ms, on 250 ms, the data line held low to choose
/// gSPI), read its test register at a slow clock until it shows its
/// pattern, at most [`TEST_READS`] times 2 ms apart, and power it down
/// again for the driver.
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
    dio.set_low();
    dio.set_as_output();
    Timer::after_millis(20).await;
    pwr.set_high();
    Timer::after_millis(250).await;
    let mut word = 0;
    let mut found = false;
    for read in 1..=TEST_READS {
        word = read_test(&mut cs, &mut clk, &mut dio);
        if word == TEST_PATTERN {
            info!("wifi: chip found at read {=u32}", read);
            found = true;
            break;
        }
        Timer::after_millis(2).await;
    }
    pwr.set_low();
    dio.set_as_input();
    if !found {
        info!("wifi: no chip (its test register last read {=u32:#010x})", word);
    }
    found
}

/// One read of the chip's test register, bit-banged as the driver's PIO
/// program does it: the command out on the falling edges, the reply
/// sampled on the rising ones.
fn read_test(cs: &mut Output<'_>, clk: &mut Output<'_>, dio: &mut Flex<'_>) -> u32 {
    // A 32-bit read, incrementing, of the bus function, 4 bytes. Until the
    // driver configures it, the chip takes words as two swapped halves.
    let cmd = ((1 << 30) | (TEST_REGISTER << 11) | 4u32).rotate_left(16);
    cs.set_low();
    dio.set_as_output();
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
    word.rotate_left(16)
}

/// How soon a failed join is tried again.
const JOIN_RETRY: Duration = Duration::from_secs(30);
/// How long a join may take; a few seconds as a rule. The driver waits for
/// the chip's word on it without end, and one that never comes would leave
/// Wi-Fi `joining` until a restart. Its join may be dropped while it waits.
const JOIN_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a search listens on each channel: two beacons, which most
/// access points send every 102.4 ms. Listening only: an active search with
/// the driver's default times ends at once with nothing (bench, 21.12.2026).
const SCAN_DWELL: Duration = Duration::from_millis(210);
/// How long a search for the networks around may take. One takes 3.4–4.5 s
/// (bench, 21.12.2026), so by then the chip has ended it, whatever became
/// of its last event: giving up does not stop the chip, and a join during a
/// search could fail a setting, on which the driver panics.
const SCAN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a join's link has to come up.
const LINK_UP: Duration = Duration::from_secs(10);
/// How often the signal is read while online.
const RSSI_EVERY: Duration = Duration::from_secs(10);
/// The name the coordinator gives the network's DHCP server: generic, as
/// nothing of the house belongs in it.
const HOSTNAME: &str = "heatbus";
/// Sockets: DHCP, DNS, the NTP client's, the DHCPINFORM's two (UDP and
/// raw), MQTT's, and the admin page's listening sockets (embassy-net
/// panics on a socket past these).
const SOCKETS: usize = 6 + crate::https::SOCKETS;

/// What the chip's driver and the network take: PIO0 (its `Common`, kept
/// for good, as it owns the loaded programs), its state machine 2 and IRQ
/// 0, a DMA channel, the chip's pins, and the TRNG for TLS.
pub struct Chip {
    /// PIO0's common part; the master line's programs are loaded already.
    pub common: Common<'static, PIO0>,
    /// The chip's bus's state machine.
    pub sm: StateMachine<'static, PIO0, 2>,
    /// The PIO interrupt the bus waits on.
    pub irq: Irq<'static, PIO0, 0>,
    /// The bus's DMA channel.
    pub dma: Channel<'static>,
    /// The chip's power.
    pub pwr: Peri<'static, PIN_23>,
    /// Its data line.
    pub dio: Peri<'static, PIN_24>,
    /// Its chip select.
    pub cs: Peri<'static, PIN_25>,
    /// Its clock.
    pub clk: Peri<'static, PIN_29>,
    /// The TLS client's random numbers.
    pub rng: Trng<'static, TRNG>,
}

/// Start the chip's driver on PIO0's state machine 2 and `dma`, the
/// network stack on it, and their tasks; `false` where no chip comes up
/// within [`CHIP_TIMEOUT`], its pins then free again.
pub async fn start(spawner: embassy_executor::Spawner, shared: &'static SharedCell, chip: Chip) -> bool {
    static STATE: StaticCell<cyw43::State> = StaticCell::new();
    static RESOURCES: StaticCell<StackResources<SOCKETS>> = StaticCell::new();
    let Chip { mut common, sm, irq, dma, pwr, dio, cs, clk, rng } = chip;
    let started = Instant::now();
    let pwr = Output::new(pwr, Level::Low);
    let cs = Output::new(cs, Level::High);
    let spi = PioSpi::new(&mut common, sm, RM2_CLOCK_DIVIDER, irq, cs, dio, clk, dma);
    let state = STATE.init(cyw43::State::new());
    let Ok((device, mut control, runner)) =
        with_timeout(CHIP_TIMEOUT, cyw43::new(state, pwr, spi, FIRMWARE, NVRAM)).await
    else {
        info!("wifi: no chip came up within {=u64} ms", CHIP_TIMEOUT.as_millis());
        return false;
    };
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
    crate::random::init(rng);
    spawner.spawn(crate::mqtt::run(stack, shared).expect("spawned once"));
    crate::https::start(spawner, stack, shared);
    true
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

/// The chip's control: join the network the root is to be on (its
/// settings', or the one on trial, `heatbus_node::network::trial`), and
/// keep it joined (again after a lost link, at once; after a failed join,
/// in [`JOIN_RETRY`]); leave it when they no longer name one; report where
/// it stands; and drive the status LED on the chip's GPIO 0 with the blink
/// code every board shows (`heatbus_rp::led`).
#[embassy_executor::task]
async fn control(mut control: cyw43::Control<'static>, stack: Stack<'static>, shared: &'static SharedCell) -> ! {
    // The network it joined, and the one last wanted.
    let mut joined: Option<Wifi> = None;
    let mut last: Option<Wifi> = None;
    let mut retry_at = Instant::MIN;
    // Why the last join failed, shown until the next attempt.
    let mut failure = WifiState::Failed;
    let mut rssi_at = Instant::MIN;
    let mut rssi = None;
    loop {
        let now = Instant::now();
        let (on, until) = heatbus_rp::led::level(now.as_millis());
        control.gpio_set(0, on).await;

        let network = shared.lock(|s| s.borrow_mut().coordinator.wifi(now.as_millis()));
        if last != network {
            // Another network than the one that failed waits for nothing.
            (last, retry_at) = (network, Instant::MIN);
        }
        if let Some(was) = joined
            && (network != Some(was) || !stack.is_link_up())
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
        let state = match (joined, network) {
            (None, Some(wifi)) if now >= retry_at => {
                report(shared, |s| *s = Status { wifi: WifiState::Joining, ..*s });
                info!("wifi: joining {=str}", wifi.ssid.as_str());
                match with_timeout(JOIN_TIMEOUT, control.join(wifi.ssid.as_str(), options(wifi.password.as_str())))
                    .await
                {
                    // The join returns once authenticated; the link comes up
                    // a moment later (bench, 16.12.2026: 60 ms). Taken for a
                    // loss before then, a second join collided with the
                    // first, and the driver panicked on its IOCTL error.
                    Ok(Ok(())) if with_timeout(LINK_UP, stack.wait_link_up()).await.is_ok() => {
                        info!("wifi: joined {=str}; asking for an address", wifi.ssid.as_str());
                        joined = Some(wifi);
                        WifiState::Joining
                    }
                    late @ (Ok(Ok(())) | Err(_)) => {
                        let what = if late.is_ok() { "its link never came up" } else { "the join never ended" };
                        warn!("wifi: joining {=str}: {=str}", wifi.ssid.as_str(), what);
                        failure = WifiState::Failed;
                        tell(shared, &wifi, Err(failure));
                        report(shared, |s| *s = Status { wifi: failure, ..*s });
                        control.leave().await;
                        retry_at = Instant::now() + JOIN_RETRY;
                        failure
                    }
                    Ok(Err(e)) => {
                        warn!("wifi: joining {=str} failed: {}", wifi.ssid.as_str(), e);
                        // Refused its password, the chip stays associated,
                        // and the next join's first settings are an error to
                        // it, on which the driver panics (bench, 21.12.2026).
                        control.leave().await;
                        retry_at = Instant::now() + JOIN_RETRY;
                        failure = match e {
                            cyw43::JoinError::NetworkNotFound => WifiState::NotFound,
                            cyw43::JoinError::AuthenticationFailure => WifiState::WrongPassword,
                            cyw43::JoinError::JoinFailure(_) => WifiState::Failed,
                        };
                        tell(shared, &wifi, Err(failure));
                        failure
                    }
                }
            }
            (None, Some(_)) => failure,
            (None, None) => WifiState::Off,
            (Some(_), _) if stack.config_v4().is_some() => WifiState::Online,
            (Some(_), _) => WifiState::Joining,
        };
        let address = stack.config_v4().filter(|_| joined.is_some()).map(|c| c.address.address().octets());
        if let Some(on) = joined.filter(|_| state == WifiState::Online) {
            tell(shared, &on, Ok(()));
        }
        if state == WifiState::Online && now >= rssi_at {
            rssi = i16::try_from(control.get_rssi().await).ok();
            rssi_at = now + RSSI_EVERY;
        }
        report(shared, |s| *s = Status { wifi: state, rssi_dbm: rssi.filter(|_| address.is_some()), address, ..*s });
        if shared.lock(|s| s.borrow_mut().coordinator.wifi_nearby_mut().due()) {
            let nearby = scan(&mut control).await;
            shared.lock(|s| s.borrow_mut().coordinator.wifi_nearby_mut().found(nearby));
        }
        Timer::at(Instant::from_millis(until).min(Instant::now() + Duration::from_secs(1))).await;
    }
}

/// Search for the networks around, joined to one or not: the chip hears the
/// other channels in between.
async fn scan(control: &mut cyw43::Control<'static>) -> List {
    /// The bit of an access point's capabilities that says it encrypts.
    const PRIVACY: u16 = 0x0010;
    let mut list = List::EMPTY;
    let mut heard = 0_u32;
    let mut options = cyw43::ScanOptions::default();
    options.scan_type = cyw43::ScanType::Passive;
    options.dwell_time = Some(SCAN_DWELL);
    let search = async {
        let mut scanner = control.scan(options).await;
        while let Some(ap) = scanner.next().await {
            let ssid = ap.ssid.get(..ap.ssid_len.into()).unwrap_or_default();
            list.add(ssid, ap.rssi, ap.capability & PRIVACY == 0);
            heard += 1;
        }
    };
    let ended = with_timeout(SCAN_TIMEOUT, search).await.is_ok();
    info!(
        "wifi: searched: {=u32} access points, {=usize} networks, ended {=bool}",
        heard,
        list.as_slice().len(),
        ended
    );
    list
}

/// Tell the root how joining `wifi` went, for a trial of it.
fn tell(shared: &SharedCell, wifi: &Wifi, joined: Result<(), WifiState>) {
    shared.lock(|s| s.borrow_mut().coordinator.wifi_told(wifi, joined, Instant::now().as_millis()));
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
pub fn report(shared: &SharedCell, change: impl FnOnce(&mut Status)) {
    shared.lock(|s| {
        let coordinator = &mut *s.borrow_mut().coordinator;
        let mut status = *coordinator.network_status();
        change(&mut status);
        coordinator.set_network_status(status);
    });
}

/// Set the clock from the root's NTP server while the network is up: at
/// once, then every [`sntp::INTERVAL_MS`], or [`sntp::RETRY_MS`] after a
/// failure; at once too where the server set changes.
#[embassy_executor::task]
async fn ntp(stack: Stack<'static>, shared: &'static SharedCell) -> ! {
    let mut rx_meta = [PacketMetadata::EMPTY; 2];
    let mut rx = [0; 2 * sntp::LEN];
    let mut tx_meta = [PacketMetadata::EMPTY; 2];
    let mut tx = [0; 2 * sntp::LEN];
    loop {
        stack.wait_config_up().await;
        let setting = ntp_setting(shared);
        let server = server(stack, &setting).await;
        let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx, &mut tx_meta, &mut tx);
        let asked = match server {
            Ok((_, address)) => ask(&mut socket, address).await,
            Err(why) => Err(why),
        };
        let wait = match (server, asked) {
            (Ok((source, address)), Ok((received_ms, utc_ms))) => {
                shared.lock(|s| {
                    let coordinator = &mut *s.borrow_mut().coordinator;
                    let was = coordinator.clock().utc_ms(received_ms);
                    coordinator.clock_mut().set_ms(received_ms, utc_ms);
                    let mut status = *coordinator.network_status();
                    status.ntp_synced_ms = Some(received_ms);
                    status.ntp_server = Some((source, address.octets()));
                    coordinator.set_network_status(status);
                    if let Some(was) = was {
                        let ahead = was.cast_signed() - utc_ms.cast_signed();
                        info!("ntp: {} ({}): the clock was {=i64} ms ahead", address, source, ahead);
                    } else {
                        info!("ntp: {} ({}): the clock set", address, source);
                    }
                });
                RTC_WAKE.signal(());
                sntp::INTERVAL_MS
            }
            (server, asked) => {
                if let Ok((source, address)) = server {
                    report(shared, |s| s.ntp_server = Some((source, address.octets())));
                }
                warn!("ntp: {=str}", server.and(asked).err().unwrap_or("?"));
                sntp::RETRY_MS
            }
        };
        drop(socket);
        let until = Instant::now() + Duration::from_millis(wait);
        while Instant::now() < until && ntp_setting(shared) == setting {
            Timer::after_secs(1).await;
        }
    }
}

/// The NTP server set, empty for none.
fn ntp_setting(shared: &SharedCell) -> Text<NTP_BYTES> {
    shared.lock(|s| s.borrow().coordinator.config().network.ntp_server)
}

/// Ask `server` for the time on `socket`: when the reply came, on the
/// platform's clock, and UTC then; or why there is none.
async fn ask(socket: &mut UdpSocket<'_>, address: Ipv4Address) -> Result<(u64, u64), &'static str> {
    socket.bind(0).map_err(|_| "no socket")?;
    let nonce = RoscRng.next_u64();
    let sent_ms = Instant::now().as_millis();
    socket.send_to(&sntp::request(nonce), IpEndpoint::new(address.into(), sntp::PORT)).await.map_err(|_| "not sent")?;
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

/// The NTP server to ask and where it came from: `setting`, else
/// the one the DHCP server advertises, asked afresh, else the default.
async fn server(stack: Stack<'static>, setting: &Text<NTP_BYTES>) -> Result<(NtpSource, Ipv4Address), &'static str> {
    if !setting.is_empty() {
        return Ok((NtpSource::Setting, resolve(stack, setting.as_str()).await?));
    }
    if let Some(address) = advertised(stack).await {
        return Ok((NtpSource::Dhcp, address));
    }
    Ok((NtpSource::Default, resolve(stack, DEFAULT_NTP_SERVER).await?))
}

/// `host`'s IPv4 address: itself, or through DNS.
pub async fn resolve(stack: Stack<'static>, host: &str) -> Result<Ipv4Address, &'static str> {
    let addresses = stack.dns_query(host, DnsQueryType::A).await.map_err(|_| "no address for its name")?;
    match addresses.first() {
        Some(IpAddress::Ipv4(address)) => Ok(*address),
        None => Err("no address for its name"),
    }
}

/// The NTP server the network's DHCP server advertises, if it names one:
/// a DHCPINFORM from this address (`heatbus_node::network::dhcp`), its
/// reply caught on a raw socket before the DHCP client takes it.
async fn advertised(stack: Stack<'static>) -> Option<Ipv4Address> {
    let own = stack.config_v4()?.address.address();
    let HardwareAddress::Ethernet(mac) = stack.hardware_address();
    // It only listens: every UDP packet, two at a time.
    let (mut caught_meta, mut caught) = ([RawMeta::EMPTY; 2], [0; 2 * 600]);
    let (mut unsent_meta, mut unsent) = ([RawMeta::EMPTY; 1], [0; 1]);
    let raw = RawSocket::new(
        stack,
        Some(IpVersion::Ipv4),
        Some(IpProtocol::Udp),
        &mut caught_meta,
        &mut caught,
        &mut unsent_meta,
        &mut unsent,
    );
    let (mut rx_meta, mut rx) = ([PacketMetadata::EMPTY; 1], [0; 1]);
    let (mut tx_meta, mut tx) = ([PacketMetadata::EMPTY; 1], [0; dhcp::LEN]);
    let mut udp = UdpSocket::new(stack, &mut rx_meta, &mut rx, &mut tx_meta, &mut tx);
    udp.bind(dhcp::CLIENT_PORT).ok()?;
    let xid = RoscRng.next_u32();
    let inform = dhcp::inform(xid, mac.0, own.octets());
    let to = IpEndpoint::new(Ipv4Address::BROADCAST.into(), dhcp::SERVER_PORT);
    udp.send_to(&inform, to).await.ok()?;
    let mut packet = [0; 600];
    let mut timeout = Timer::after_millis(dhcp::TIMEOUT_MS);
    loop {
        match select(raw.recv(&mut packet), &mut timeout).await {
            Either::First(Ok(n)) => {
                if let Some(address) = dhcp::udp_payload(&packet[..n]).and_then(|reply| dhcp::ntp_server(reply, xid)) {
                    return Some(Ipv4Address::from(address));
                }
            }
            // Too long for the buffer: not the reply.
            Either::First(Err(_)) => {}
            Either::Second(()) => {
                info!("ntp: the DHCP server advertises no NTP server");
                return None;
            }
        }
    }
}
