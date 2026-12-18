//! USB, the board's only link to the PC (it has no SWD): a CDC-ACM serial
//! port carrying the defmt log (`crate::log`) to the PC and, the other way,
//! whatever the firmware takes as a bench console ([`Console`]); and
//! picotool's reset interface, so `picotool load -f` reboots the running
//! firmware into the boot ROM and no button press is needed after the first
//! flash.
//!
//! The device takes Raspberry Pi's vendor id and the product id of the Pico
//! SDK's USB serial on the RP2350 (2e8a:0009), as SDK firmware does: picotool
//! looks for a reset interface only on the ids it knows. A bench board only.

use core::sync::atomic::Ordering;

use defmt::warn;
use embassy_rp::peripherals::USB;
use embassy_rp::rom_data;
use embassy_rp::usb::Driver;
use embassy_time::{Duration, Timer};
use embassy_usb::class::cdc_acm::{self, CdcAcmClass};
use embassy_usb::control::{OutResponse, Recipient, Request, RequestType};
use embassy_usb::types::InterfaceNumber;
use embassy_usb::{Builder, Handler, UsbDevice};
use static_cell::StaticCell;

use crate::log;
use crate::rom::{NO_RETURN_ON_SUCCESS, REBOOT_TYPE_BOOTSEL, REBOOT_TYPE_NORMAL};

/// Raspberry Pi.
const VID: u16 = 0x2e8a;
/// The Pico SDK's USB serial (`stdio_usb`) on the RP2350.
const PID: u16 = 0x0009;
/// Full-speed bulk endpoints.
const MAX_PACKET: u16 = 64;

/// picotool's reset interface (Pico SDK, `pico/usb_reset_interface.h`): a
/// vendor-class interface without endpoints. picotool drives it with
/// class-type control requests addressed to the interface.
const RESET_INTERFACE_CLASS: u8 = 0xff;
const RESET_INTERFACE_SUBCLASS: u8 = 0x00;
const RESET_INTERFACE_PROTOCOL: u8 = 0x01;
/// Reboot into the boot ROM's USB mode; bits 0–1 of `wValue` are the boot
/// ROM's mask of interfaces to disable.
const RESET_REQUEST_BOOTSEL: u8 = 0x01;
/// Reboot and run the image in flash.
const RESET_REQUEST_FLASH: u8 = 0x02;

/// How long the log waits after a program opens the port: the program sets
/// the terminal's mode just after opening it (about 1 ms for defmt-print).
const OPEN_SETTLE: Duration = Duration::from_millis(100);

/// The Pico SDK's delay before the reboot.
const REBOOT_DELAY_MS: u32 = 10;

/// The USB device.
pub type Device = UsbDevice<'static, Driver<'static, USB>>;
/// What the PC writes to the serial port. A firmware without a console
/// drops it, and the PC's writes then wait unread.
pub type Console = cdc_acm::Receiver<'static, Driver<'static, USB>>;

/// The serial port's way to the PC, for [`log_task`].
pub struct LogPort {
    sender: cdc_acm::Sender<'static, Driver<'static, USB>>,
    control: cdc_acm::ControlChanged<'static>,
}

/// The USB serial number: the chip id in hex, as the boot ROM gives it in
/// its USB mode. picotool follows a device across `load -f` by it.
fn serial_number() -> &'static str {
    static SERIAL: StaticCell<[u8; 16]> = StaticCell::new();
    let serial = SERIAL.init([b'0'; 16]);
    let id = embassy_rp::otp::get_chipid().unwrap_or(0);
    for (i, digit) in serial.iter_mut().enumerate() {
        let nibble = (id >> (60 - 4 * i)) & 0xf;
        *digit = b"0123456789ABCDEF"[nibble as usize];
    }
    core::str::from_utf8(serial).expect("hex digits are ASCII")
}

/// Builds the device: the serial port, then the reset interface.
/// `product` names the firmware; the serial port's name in
/// `/dev/serial/by-id` carries it. `before_reboot` runs as picotool's
/// reboot is taken: the boot ROM reboots through the watchdog, which a
/// firmware that counts its crashes must not take for one.
pub fn new(driver: Driver<'static, USB>, product: &'static str, before_reboot: fn()) -> (Device, LogPort, Console) {
    static CONFIG_DESCRIPTOR: StaticCell<[u8; 256]> = StaticCell::new();
    static BOS_DESCRIPTOR: StaticCell<[u8; 64]> = StaticCell::new();
    static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
    static CDC_STATE: StaticCell<cdc_acm::State> = StaticCell::new();
    static RESET: StaticCell<ResetInterface> = StaticCell::new();

    let mut config = embassy_usb::Config::new(VID, PID);
    config.manufacturer = Some("heatbus");
    config.product = Some(product);
    config.serial_number = Some(serial_number());
    config.max_power = 250;

    let mut builder = Builder::new(
        driver,
        config,
        CONFIG_DESCRIPTOR.init([0; 256]),
        BOS_DESCRIPTOR.init([0; 64]),
        &mut [],
        CONTROL_BUF.init([0; 64]),
    );
    let serial = CdcAcmClass::new(&mut builder, CDC_STATE.init(cdc_acm::State::new()), MAX_PACKET);
    let (sender, console, control) = serial.split_with_control();

    let mut function = builder.function(RESET_INTERFACE_CLASS, RESET_INTERFACE_SUBCLASS, RESET_INTERFACE_PROTOCOL);
    let mut interface = function.interface();
    let number = interface.interface_number();
    interface.alt_setting(RESET_INTERFACE_CLASS, RESET_INTERFACE_SUBCLASS, RESET_INTERFACE_PROTOCOL, None);
    drop(function);
    builder.handler(RESET.init(ResetInterface { number, before_reboot }));

    (builder.build(), LogPort { sender, control }, console)
}

/// Runs the USB device.
#[embassy_executor::task]
pub async fn device_task(mut device: Device) -> ! {
    device.run().await
}

/// Sends the log pipe to the host while a program has the port open (DTR
/// set). Until then the pipe keeps the log, start-up included; once it is
/// full, `crate::log` drops new frames and counts them.
///
/// A packet is armed only while the port is open. One armed at enumeration
/// never reached the opener on the bench: the start-up log was lost. A packet
/// still armed when the port closes reaches the next opener first.
#[embassy_executor::task]
pub async fn log_task(port: LogPort) -> ! {
    let LogPort { mut sender, control } = port;
    let mut buf = [0u8; MAX_PACKET as usize];
    // Bytes taken from the pipe and not sent yet.
    let mut len = 0;
    loop {
        sender.wait_connection().await;
        while !control.dtr() {
            control.control_changed().await;
        }
        Timer::after(OPEN_SETTLE).await;
        while control.dtr() {
            if len == 0 {
                len = log::PIPE.read(&mut buf).await;
                continue;
            }
            if sender.write_packet(&buf[..len]).await.is_err() {
                break;
            }
            let full = len == buf.len();
            len = 0;
            // A full packet does not end a bulk transfer, and the host's read
            // waits for more. A zero-length packet ends it when nothing follows.
            if full && log::PIPE.is_empty() && sender.write_packet(&[]).await.is_err() {
                break;
            }
            let dropped = log::DROPPED.swap(0, Ordering::Relaxed);
            if dropped > 0 {
                warn!("{=u32} log lines dropped while the log pipe was full", dropped);
            }
        }
    }
}

/// picotool's reset interface.
struct ResetInterface {
    number: InterfaceNumber,
    /// Runs before the boot ROM reboots.
    before_reboot: fn(),
}

impl Handler for ResetInterface {
    fn control_out(&mut self, req: Request, _data: &[u8]) -> Option<OutResponse> {
        if req.request_type != RequestType::Class
            || req.recipient != Recipient::Interface
            || req.index != u16::from(self.number.0)
        {
            return None;
        }
        // As the Pico SDK does: the boot ROM reboots after the delay and the
        // call does not return, so the host sees no status stage; picotool
        // expects that. It returns only on failure.
        let flags = match req.request {
            RESET_REQUEST_BOOTSEL => REBOOT_TYPE_BOOTSEL,
            RESET_REQUEST_FLASH => REBOOT_TYPE_NORMAL,
            _ => return Some(OutResponse::Rejected),
        };
        (self.before_reboot)();
        let error = rom_data::reboot(flags | NO_RETURN_ON_SUCCESS, REBOOT_DELAY_MS, u32::from(req.value & 0x3), 0);
        warn!("the boot ROM refused to reboot: {=i32}", error);
        Some(OutResponse::Rejected)
    }
}
