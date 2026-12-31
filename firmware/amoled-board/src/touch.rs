//! The AMOLED's touch layer (§7.1, §9.5) on the board's shared I²C1
//! ([`crate::i2c`]). The 1.43" board carries one of two controllers: an
//! FT6146 on board revision V2.0, a CST820B on V2.1 (since 02.12.2026).
//! Both report the first touch point in registers 0x02–0x06 in the same
//! layout, so one reader serves both; which one answers tells the board's
//! revision. The 1.75" board carries a CST9217, read as Waveshare's example
//! reads it: 7 bytes from register 0xD000 (16-bit addresses), the report
//! valid where byte 6 is 0xAB, the first point's state, 12-bit coordinates
//! and the finger count in it; then 0xAB written back, which marks the
//! report read. Its axes run the other way round from the panel's.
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
use embassy_time::{Duration, Timer, with_timeout};

use crate::i2c::{Bus, TRANSACTION};

/// Register of the touch count; the first point's coordinates follow.
const REG_TOUCHES: u8 = 0x02;
/// The CST9217's report, its length (the first point and the count), the
/// byte that marks it valid and read, and a point's state while down.
const CST9217_REPORT: [u8; 2] = [0xd0, 0x00];
const CST9217_REPORT_BYTES: usize = 7;
const CST9217_ACK: u8 = 0xab;
const CST9217_DOWN: u8 = 0x06;
/// The CST9217's coordinates run from the panel's far edge (466 pixels).
const CST9217_SPAN: u16 = 466;
/// While a finger is down, read this often.
const POLL: Duration = Duration::from_millis(20);
/// The longest a report's read may take, where it takes well under 1 ms. A
/// controller that holds the clock low would otherwise keep the bus, which
/// the sensors share, for good.
const READ: Duration = Duration::from_millis(50);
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
    /// The 1.75" board.
    Cst9217,
}

impl Controller {
    const ALL: [Self; 3] = [Self::Ft6146, Self::Cst820b, Self::Cst9217];

    /// Its 7-bit I²C address.
    const fn address(self) -> u8 {
        match self {
            Self::Ft6146 => 0x38,
            Self::Cst820b => 0x15,
            Self::Cst9217 => 0x5a,
        }
    }

    /// The board, and its revision, that carries it.
    pub const fn board(self) -> &'static str {
        match self {
            Self::Ft6146 => "1.43\" V2.0",
            Self::Cst820b => "1.43\" V2.1",
            Self::Cst9217 => "1.75\"",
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

/// The board's other devices on the bus, by address, for the scan's log.
const OTHERS: [(u8, &str); 5] = [
    (0x18, "audio codec, ES8311"),
    (0x34, "power manager, AXP2101"),
    (0x51, "RTC, PCF85063"),
    (0x6a, "IMU, QMI8658"),
    (0x6b, "IMU, QMI8658"),
];

/// What one read of the controller found.
enum Report {
    /// A finger is down here.
    Down(Point),
    /// No finger is down.
    Up,
    /// The controller had no valid report.
    Nothing,
}

/// Resets the touch controller, logs every device on the bus, and returns
/// the controller that answers. The CST820B stops answering when it sleeps,
/// so the scan runs right after the reset.
pub async fn detect(bus: &Bus, reset: &mut Output<'_>) -> Option<Controller> {
    reset.set_low();
    Timer::after(RESET_PULSE).await;
    reset.set_high();
    Timer::after(START_UP).await;

    let mut i2c = bus.lock().await;
    let mut found = None;
    // Addresses 0x00–0x07 and 0x78–0x7f are reserved.
    for address in 0x08..=0x77u8 {
        match with_timeout(TRANSACTION, i2c.read_async(address, &mut [0u8; 1])).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => continue,
            Err(_) => {
                warn!("I2C1 does not finish a transaction: no touch");
                return None;
            }
        }
        if let Some(controller) = Controller::ALL.into_iter().find(|c| c.address() == address) {
            info!("I2C1 0x{=u8:02x}: touch, {}", address, controller);
            found = Some(controller);
        } else {
            let name = OTHERS.iter().find(|(a, _)| *a == address).map_or("not on the board", |(_, name)| *name);
            info!("I2C1 0x{=u8:02x}: {=str}", address, name);
        }
    }
    found
}

/// Reads the first touch point, if a finger is down.
async fn read(i2c: &mut I2c<'_, I2C1, Async>, controller: Controller) -> Result<Report, Error> {
    match controller {
        Controller::Ft6146 | Controller::Cst820b => read_ft(i2c, controller.address()).await,
        Controller::Cst9217 => read_cst9217(i2c).await,
    }
}

/// The FT6146's and CST820B's report.
async fn read_ft(i2c: &mut I2c<'_, I2C1, Async>, address: u8) -> Result<Report, Error> {
    let mut buf = [0u8; 5];
    i2c.write_read_async(address, [REG_TOUCHES], &mut buf).await?;
    let [status, xh, xl, yh, yl] = buf;
    // The low nibble counts the fingers down.
    let fingers = status & 0x0f;
    if fingers == 0 {
        return Ok(Report::Up);
    }
    let x = (u16::from(xh & 0x0f) << 8) | u16::from(xl);
    let y = (u16::from(yh & 0x0f) << 8) | u16::from(yl);
    Ok(Report::Down(Point { x, y }))
}

/// The CST9217's report, marked read once taken.
async fn read_cst9217(i2c: &mut I2c<'_, I2C1, Async>) -> Result<Report, Error> {
    let address = Controller::Cst9217.address();
    let mut buf = [0u8; CST9217_REPORT_BYTES];
    i2c.write_read_async(address, CST9217_REPORT, &mut buf).await?;
    let [state, xh, yh, low, _, count, ack] = buf;
    if ack != CST9217_ACK {
        return Ok(Report::Nothing);
    }
    let [r0, r1] = CST9217_REPORT;
    i2c.write_async(address, [r0, r1, CST9217_ACK]).await?;
    let fingers = count & 0x7f;
    if fingers == 0 || state & 0x0f != CST9217_DOWN {
        return Ok(Report::Up);
    }
    let x = (u16::from(xh) << 4) | u16::from(low >> 4);
    let y = (u16::from(yh) << 4) | u16::from(low & 0x0f);
    let flip = |v: u16| CST9217_SPAN.saturating_sub(v).min(CST9217_SPAN - 1);
    Ok(Report::Down(Point { x: flip(x), y: flip(y) }))
}

/// Sends every reading to `out`: the point while a finger is down, `None`
/// once it lifts. While `out` is full the readings wait, so none is lost.
#[embassy_executor::task]
pub async fn task(
    bus: &'static Bus,
    mut int: Input<'static>,
    controller: Controller,
    out: Sender<'static, CriticalSectionRawMutex, Option<Point>, 8>,
) -> ! {
    // Where the finger was last read, while one is down.
    let mut down = None;
    loop {
        if down.is_some() {
            Timer::after(POLL).await;
        } else {
            int.wait_for_falling_edge().await;
        }
        // The bus is let go before the report is passed on, which may wait.
        let report = {
            let mut i2c = bus.lock().await;
            with_timeout(READ, read(&mut i2c, controller)).await
        };
        match report {
            Ok(Ok(Report::Nothing)) => {}
            Ok(Ok(Report::Down(point))) => {
                if down.is_none() {
                    info!("touch down at {}", point);
                }
                down = Some(point);
                out.send(Some(point)).await;
            }
            Ok(Ok(Report::Up)) => {
                if let Some(last) = down.take() {
                    info!("touch up from {}", last);
                    out.send(None).await;
                }
            }
            failed => {
                if let Ok(Err(e)) = failed {
                    warn!("touch read failed: {}", e);
                } else {
                    warn!("touch read not done in {}", READ);
                }
                if down.take().is_some() {
                    out.send(None).await;
                }
            }
        }
    }
}
