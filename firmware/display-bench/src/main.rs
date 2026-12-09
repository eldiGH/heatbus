//! heatbus display bench, step 2 of §16: brings up the round AMOLED and its
//! touch layer (§7.1) on the Waveshare RP2350-Touch-AMOLED-1.43, the bench
//! board for the room unit's display, and measures what B8 asks: frame time
//! over quad-SPI, colours, the panel's centre.
//!
//! The board has no SWD, so everything goes over its USB-C port: picotool
//! flashes it, and the defmt log arrives as a USB serial port (`usb`, `log`).
//! A panic is logged after the reboot it causes (`panic`).
//!
//! What it does: scans the I²C bus (the touch controller tells the board's
//! revision), fills the panel red, green, blue, white and black and logs how
//! long each full frame took, draws a test pattern, then marks every touch
//! with an amber dot and logs where touches start and end.
//!
//! The board's pins, from Waveshare's schematic:
//!
//! | GPIO  | Function |
//! |-------|----------|
//! | 6, 7  | I²C1 SDA, SCL: touch, IMU (0x6b), RTC (0x51) |
//! | 10    | panel SCLK |
//! | 11–14 | panel D0–D3 |
//! | 15    | panel CS, low = selected |
//! | 16    | panel reset, low = reset |
//! | 17    | touch reset, low = reset |
//! | 19    | panel power, high = on |
//! | 20    | touch interrupt, low = data |

#![no_std]
#![no_main]

mod co5300;
mod log;
mod panic;
mod touch;
mod usb;

use defmt::{info, warn};
use embassy_executor::Spawner;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::i2c::{self, I2c};
use embassy_rp::peripherals::{DMA_CH0, I2C1, PIO2, USB};
use embassy_rp::pio::{self, Pio};
use embassy_rp::{bind_interrupts, dma, usb as rp_usb};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant, Timer};

use co5300::{Area, Co5300, HEIGHT, QspiPins, Rgb565, WIDTH};
use touch::Point;

// SAFETY: the section holds only these entries, which picotool reads from
// the image; nothing else is placed there or reads it at run time.
#[allow(unsafe_code, reason = "binary info for picotool lives in its own link section")]
#[unsafe(link_section = ".bi_entries")]
#[used]
pub static PICOTOOL_ENTRIES: [embassy_rp::binary_info::EntryAddr; 4] = [
    embassy_rp::binary_info::rp_program_name!(c"heatbus-display-bench"),
    embassy_rp::binary_info::rp_program_description!(
        c"heatbus display bench: the round AMOLED and its touch layer; defmt log over USB serial"
    ),
    embassy_rp::binary_info::rp_cargo_version!(),
    embassy_rp::binary_info::rp_program_build_attribute!(),
];

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => rp_usb::InterruptHandler<USB>;
    PIO2_IRQ_0 => pio::InterruptHandler<PIO2>;
    I2C1_IRQ => i2c::InterruptHandler<I2C1>;
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
});

/// Brightness for the bench, out of 255 (Waveshare's default).
const BRIGHTNESS: u8 = 0xa0;
/// How long each test colour stays up.
const COLOUR_TIME: Duration = Duration::from_millis(700);
/// A touch mark's side, in pixels (even, see `Area`).
const DOT: u16 = 12;

/// Touch points, from the touch task to the display.
static TOUCHES: Channel<CriticalSectionRawMutex, Point, 8> = Channel::new();

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let after_panic = panic::restore();
    let p = embassy_rp::init(Default::default());

    let (device, log_port) = usb::new(rp_usb::Driver::new(p.USB, Irqs));
    spawner.spawn(usb::device_task(device).expect("the USB task is spawned once"));
    spawner.spawn(usb::log_task(log_port).expect("the log task is spawned once"));
    info!("heatbus display bench {=str}", env!("CARGO_PKG_VERSION"));
    if after_panic {
        warn!("restarted after a panic: the lines before this run's banner are the panicked run's");
    }

    let mut i2c_config = i2c::Config::default();
    i2c_config.frequency = 400_000;
    // Waveshare's examples enable the internal pull-ups too.
    i2c_config.sda_pullup = true;
    i2c_config.scl_pullup = true;
    let mut i2c = I2c::new_async(p.I2C1, p.PIN_7, p.PIN_6, Irqs, i2c_config);
    let mut touch_reset = Output::new(p.PIN_17, Level::High);
    let controller = touch::detect(&mut i2c, &mut touch_reset).await;
    match controller {
        Some(c) => info!("touch controller {} (board {=str})", c, c.board()),
        None => warn!("no touch controller answered at 0x15 or 0x38"),
    }

    let mut power = Output::new(p.PIN_19, Level::Low);
    let mut reset = Output::new(p.PIN_16, Level::High);
    let cs = Output::new(p.PIN_15, Level::High);
    let Pio { mut common, sm0, .. } = Pio::new(p.PIO2, Irqs);
    let pins = QspiPins {
        sclk: common.make_pio_pin(p.PIN_10),
        data: [
            common.make_pio_pin(p.PIN_11),
            common.make_pio_pin(p.PIN_12),
            common.make_pio_pin(p.PIN_13),
            common.make_pio_pin(p.PIN_14),
        ],
    };
    let mut display = Co5300::new(&mut common, sm0, dma::Channel::new(p.DMA_CH0, Irqs), pins, cs);
    display.init(&mut power, &mut reset).await;
    display.fill(Area::FULL, Rgb565::BLACK).await;
    display.display_on().await;
    display.set_brightness(BRIGHTNESS).await;
    info!("panel on, brightness {=u8}/255", BRIGHTNESS);

    for (name, colour) in [
        ("red", Rgb565::RED),
        ("green", Rgb565::GREEN),
        ("blue", Rgb565::BLUE),
        ("white", Rgb565::WHITE),
        ("black", Rgb565::BLACK),
    ] {
        let start = Instant::now();
        display.fill(Area::FULL, colour).await;
        info!("{=str}: full frame in {=u64} us", name, start.elapsed().as_micros());
        Timer::after(COLOUR_TIME).await;
    }
    let start = Instant::now();
    display.draw(Area::FULL, test_pattern).await;
    info!(
        "test pattern in {=u64} us: colour bars, a white cross through the centre, a white ring at the edge",
        start.elapsed().as_micros()
    );

    if let Some(controller) = controller {
        let int = Input::new(p.PIN_20, Pull::Up);
        spawner.spawn(touch::task(i2c, int, controller, TOUCHES.sender()).expect("the touch task is spawned once"));
        info!("touch the panel: each touch leaves an amber dot");
    }
    loop {
        let point = TOUCHES.receive().await;
        if let Some(area) = dot(point) {
            display.fill(area, Rgb565::AMBER).await;
        }
    }
}

/// A [`DOT`]-sized square around `point`, kept on the panel and on even
/// coordinates. `None` for a point the controller placed off the panel.
fn dot(point: Point) -> Option<Area> {
    if point.x >= WIDTH || point.y >= HEIGHT {
        return None;
    }
    let corner = |c: u16, size: u16| (c.saturating_sub(DOT / 2) & !1).min(size - DOT);
    Area::new(corner(point.x, WIDTH), corner(point.y, HEIGHT), DOT, DOT)
}

/// Eight vertical colour bars, a white cross through the centre and a white
/// ring at the edge of the round panel. Off-centre or clipped, the cross and
/// the ring show a wrong offset; wrong colours show a wrong byte order.
fn test_pattern(y: u16, row: &mut [u8]) {
    const BARS: [Rgb565; 8] = [
        Rgb565::WHITE,
        Rgb565::YELLOW,
        Rgb565::CYAN,
        Rgb565::GREEN,
        Rgb565::MAGENTA,
        Rgb565::RED,
        Rgb565::BLUE,
        Rgb565::BLACK,
    ];
    // Doubled coordinates, so the centre (232.5, 232.5) is a whole number.
    let dy = 2 * i32::from(y) + 1 - i32::from(HEIGHT);
    // The ring: radius 231 px, about 2 px wide.
    let radius = i32::from(WIDTH) - 4;
    for (x, px) in (0u16..).zip(row.chunks_exact_mut(2)) {
        let dx = 2 * i32::from(x) + 1 - i32::from(WIDTH);
        let cross = dx.abs() <= 2 || dy.abs() <= 2;
        let ring = (dx * dx + dy * dy - radius * radius).abs() <= 2 * radius * 2;
        let colour = if cross || ring { Rgb565::WHITE } else { BARS[usize::from(x) * BARS.len() / usize::from(WIDTH)] };
        px.copy_from_slice(&colour.to_bytes());
    }
}
