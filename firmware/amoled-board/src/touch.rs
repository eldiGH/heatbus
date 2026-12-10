//! The AMOLED's touch layer (§7.1, §9.5) on I²C1, a bus it shares with the
//! board's IMU and RTC. Waveshare fits one of two controllers: an FT6146 on
//! board revision V2.0, a CST820B on V2.1 (since 02.12.2026). Both report
//! the first touch point in registers 0x02–0x06 in the same layout, so one
//! reader serves both; which one answers tells the board's revision.
//!
//! Contract: [`detect`] resets the controller, so call it once, before
//! [`task`]. The task reads on the interrupt line and polls every 20 ms
//! while a finger stays down: a CST820B pulses INT for every report, an
//! FT6146 may hold it low for the whole touch. It sends each reading, and
//! `None` once the finger lifts, which is what a gesture recogniser takes.

use defmt::{info, warn};
use embassy_rp::gpio::{Input, Output};
use embassy_rp::i2c::{Async, Error, I2c};
use embassy_rp::peripherals::I2C1;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Sender;
use embassy_time::{Duration, Timer};

/// Register of the touch count; the first point's coordinates follow.
const REG_TOUCHES: u8 = 0x02;
/// While a finger is down, read this often.
const POLL: Duration = Duration::from_millis(20);
/// The reset pulse and the controller's start-up time (Waveshare's values).
const RESET_PULSE: Duration = Duration::from_millis(20);
const START_UP: Duration = Duration::from_millis(210);

/// The touch controller the board carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub enum Controller {
    /// Board revision V2.0.
    Ft6146,
    /// Board revision V2.1.
    Cst820b,
}

impl Controller {
    const ALL: [Self; 2] = [Self::Ft6146, Self::Cst820b];

    /// Its 7-bit I²C address.
    const fn address(self) -> u8 {
        match self {
            Self::Ft6146 => 0x38,
            Self::Cst820b => 0x15,
        }
    }

    /// The board revision that carries it.
    pub const fn board(self) -> &'static str {
        match self {
            Self::Ft6146 => "V2.0",
            Self::Cst820b => "V2.1",
        }
    }
}

/// A touch, in the controller's coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub struct Point {
    /// Across, from the left edge.
    pub x: u16,
    /// Down, from the top edge.
    pub y: u16,
}

/// The bus's devices other than the touch controller, by address, for the
/// scan's log.
const OTHERS: [(u8, &str); 3] = [(0x51, "RTC, PCF85063"), (0x6a, "IMU, QMI8658"), (0x6b, "IMU, QMI8658")];

/// Resets the touch controller, logs every device on the bus, and returns
/// the controller that answers. The CST820B stops answering when it sleeps,
/// so the scan runs right after the reset.
pub async fn detect(i2c: &mut I2c<'_, I2C1, Async>, reset: &mut Output<'_>) -> Option<Controller> {
    reset.set_low();
    Timer::after(RESET_PULSE).await;
    reset.set_high();
    Timer::after(START_UP).await;

    let mut found = None;
    // Addresses 0x00–0x07 and 0x78–0x7f are reserved.
    for address in 0x08..=0x77u8 {
        if i2c.read_async(address, &mut [0u8; 1]).await.is_err() {
            continue;
        }
        if let Some(controller) = Controller::ALL.into_iter().find(|c| c.address() == address) {
            info!("I2C1 0x{=u8:02x}: touch, {}", address, controller);
            found = Some(controller);
        } else {
            let name = OTHERS.iter().find(|(a, _)| *a == address).map_or("unknown", |(_, name)| *name);
            info!("I2C1 0x{=u8:02x}: {=str}", address, name);
        }
    }
    found
}

/// Reads the first touch point, if a finger is down.
async fn read(i2c: &mut I2c<'_, I2C1, Async>, controller: Controller) -> Result<Option<Point>, Error> {
    let mut buf = [0u8; 5];
    i2c.write_read_async(controller.address(), [REG_TOUCHES], &mut buf).await?;
    let [status, xh, xl, yh, yl] = buf;
    // The low nibble counts the fingers down.
    let fingers = status & 0x0f;
    if fingers == 0 {
        return Ok(None);
    }
    let x = (u16::from(xh & 0x0f) << 8) | u16::from(xl);
    let y = (u16::from(yh & 0x0f) << 8) | u16::from(yl);
    Ok(Some(Point { x, y }))
}

/// Sends every reading to `out`: the point while a finger is down, `None`
/// once it lifts. While `out` is full the readings wait, so none is lost.
#[embassy_executor::task]
pub async fn task(
    mut i2c: I2c<'static, I2C1, Async>,
    mut int: Input<'static>,
    controller: Controller,
    out: Sender<'static, CriticalSectionRawMutex, Option<Point>, 8>,
) -> ! {
    let mut down = false;
    loop {
        if down {
            Timer::after(POLL).await;
        } else {
            int.wait_for_falling_edge().await;
        }
        match read(&mut i2c, controller).await {
            Ok(Some(point)) => {
                if !down {
                    info!("touch down at {}", point);
                }
                down = true;
                out.send(Some(point)).await;
            }
            Ok(None) => {
                if down {
                    info!("touch up");
                    out.send(None).await;
                }
                down = false;
            }
            Err(e) => {
                warn!("touch read failed: {}", e);
                if down {
                    out.send(None).await;
                }
                down = false;
            }
        }
    }
}
