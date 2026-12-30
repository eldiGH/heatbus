//! Which of Waveshare's two AMOLED boards this is, and what the 1.75"
//! board's own chips need before its pins can be used.
//!
//! - **RP2350-Touch-AMOLED-1.43:** the panel on GPIO 10–15 (SCLK, D0–D3,
//!   CS), its supply switched by GPIO 19; touch reset 17, interrupt 20; the
//!   ring on GPIO 0/1 (J10).
//! - **RP2350-Touch-AMOLED-1.75:** the panel on GPIO 10–17 (CS, SCLK,
//!   D0–D3, reset, TE), on the always-on 3.3 V rail; touch (CST9217) reset
//!   23, interrupt 22. Its 8-pin header carries VBUS, GND, 3V3, GPIO 26
//!   (TXD1), 25 (RXD1), 27, 28, 29, three of which the board's chips share:
//!   GPIO 27 the RTC's interrupt (open drain), 28 the IMU's INT1, 29 the
//!   IMU's INT2 and the AXP2101's IRQ (open drain, pulled up). The bench
//!   puts the link to its coordinator on 25/26 and the sensors' I²C0 on
//!   28/29. The microSD slot carries GPIO 18 (CLK), 19 (CMD), 20 (DAT0) and
//!   21 (DAT3), each pulled up by 10 kΩ and shared with nothing: the ring on
//!   18 and 20.
//!
//! Both put I²C1 on GPIO 6/7. The 1.75" board's AXP2101 power manager
//! (0x34) is on it, the 1.43" board has none, so its answer tells them
//! apart. [`quiet`] keeps the board's chips off the header's lines: it
//! switches the AXP2101's and the RTC's interrupts off, both open drain and
//! so released, and leaves the IMU's two interrupt pins high-impedance (the
//! QMI8658's reset default, made sure of), so that GPIO 28 and 29 can carry
//! I²C0 and 27 stays free.
//!
//! Contract: [`detect`] once the bus exists, then on the 1.75" board
//! [`log_power`], and [`quiet`] before the header's I²C0 is used. None waits on a bus
//! held low.

use defmt::{info, warn};
use embassy_rp::i2c::{AbortReason, Error};

use embassy_time::{Duration, with_timeout};

use crate::i2c::{Bus, TRANSACTION};

/// The AXP2101's address, and its chip id register and value.
const AXP2101: u8 = 0x34;
const AXP2101_ID_REG: u8 = 0x03;
const AXP2101_ID: u8 = 0x4a;
/// Its three interrupt enables from here, and their three status flags
/// from here (a 1 written clears a flag).
const AXP2101_INTEN: u8 = 0x40;
const AXP2101_INTSTS: u8 = 0x48;
/// Why it last powered on, a bit a cause, and why it last powered off,
/// which it keeps until it loses its own supply (datasheet V1.4, REG 20 and
/// 21).
const AXP2101_ON_CAUSE: u8 = 0x20;
const AXP2101_OFF_CAUSE: u8 = 0x21;
/// [`AXP2101_ON_CAUSE`]'s bits, from bit 0.
const ON_CAUSES: [&str; 6] =
    ["the button", "its interrupt pin", "USB plugged in", "the battery charged", "a battery put in", "its enable pin"];
/// [`AXP2101_OFF_CAUSE`]'s bits, from bit 0.
const OFF_CAUSES: [&str; 8] = [
    "the button held",
    "software",
    "its enable pin",
    "its input too low",
    "USB's voltage too high",
    "a rail 15 % too low (a short, an overload, or a weak supply)",
    "a rail too high",
    "its own heat",
];
/// The PCF85063 RTC's address, and its `Control_2` register: 0x07 enables no
/// interrupt and stops CLKOUT.
const PCF85063: u8 = 0x51;
const PCF85063_CONTROL_2: u8 = 0x01;
const PCF85063_QUIET: u8 = 0x07;
/// The QMI8658 IMU's addresses (its SA0 chooses), its `CTRL1` register, and
/// there the bits that drive INT2 and INT1 (0: high-impedance).
const QMI8658: [u8; 2] = [0x6b, 0x6a];
const QMI8658_CTRL1: u8 = 0x02;
const QMI8658_INT_EN: u8 = 0b0001_1000;

/// How long [`quiet`] may take: its dozen transactions take about 3 ms.
const QUIET: Duration = Duration::from_millis(500);

/// The board.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub enum Board {
    /// RP2350-Touch-AMOLED-1.43.
    Amoled143,
    /// RP2350-Touch-AMOLED-1.75.
    Amoled175,
}

/// The board, by whether an AXP2101 answers on I²C1; `None` where the bus
/// tells nothing: a transaction that does not finish (a chip holding SCL
/// low, which embassy-rp's driver would wait for for good) or fails other
/// than by no acknowledge (arbitration lost on SDA held low).
pub async fn detect(bus: &Bus) -> Option<Board> {
    let mut id = [0u8; 1];
    let answer = {
        let mut i2c = bus.lock().await;
        with_timeout(TRANSACTION, i2c.write_read_async(AXP2101, [AXP2101_ID_REG], &mut id)).await
    };
    let Ok(answer) = answer else {
        warn!("I2C1 does not finish a transaction: a chip holds it low");
        return None;
    };
    Some(match answer {
        Ok(()) if id[0] == AXP2101_ID => Board::Amoled175,
        Ok(()) => {
            warn!(
                "0x{=u8:02x} answers with id 0x{=u8:02x}, not an AXP2101's: taken for the 1.43\" board",
                AXP2101, id[0]
            );
            Board::Amoled143
        }
        // Only a plain "no one there" is the 1.43" board's answer.
        Err(Error::Abort(AbortReason::NoAcknowledge)) => Board::Amoled143,
        Err(e) => {
            warn!("I2C1 fails ({}): a chip holds it, or it is broken", e);
            return None;
        }
    })
}

/// Logs why the 1.75" board's AXP2101 last powered on and off: it switches
/// every rail off for a fault, 3V3 on the header included, and stays off
/// until its button is pressed, which looks like a dead board (bench,
/// 23.12.2026). Its two reads take under 1 ms each; gives up after
/// [`TRANSACTION`], on a bus held low.
pub async fn log_power(bus: &Bus) {
    let read = async {
        cause(bus, "on", AXP2101_ON_CAUSE, &ON_CAUSES).await;
        cause(bus, "off", AXP2101_OFF_CAUSE, &OFF_CAUSES).await;
    };
    if with_timeout(TRANSACTION, read).await.is_err() {
        warn!("I2C1 does not finish a transaction: why the board last powered off is not known");
    }
}

/// Logs each of `causes` whose bit is set in the AXP2101's register `reg`.
async fn cause(bus: &Bus, way: &str, reg: u8, causes: &[&str]) {
    let mut bits = [0u8; 1];
    if let Err(e) = bus.lock().await.write_read_async(AXP2101, [reg], &mut bits).await {
        warn!("why the board last powered {=str}: {}", way, e);
        return;
    }
    if bits[0] == 0 {
        info!("the board last powered {=str}: no cause kept", way);
    }
    for (bit, what) in causes.iter().enumerate() {
        if bits[0] & (1 << bit) != 0 {
            info!("the board last powered {=str} by {=str}", way, *what);
        }
    }
}

/// Switches the 1.75" board's AXP2101 and RTC interrupts off and clears
/// those pending, so that neither pulls GPIO 27 or 29 low, and leaves the
/// IMU's interrupt pins on 28 and 29 undriven. Gives up after [`QUIET`],
/// on a bus held low.
pub async fn quiet(bus: &Bus) {
    if with_timeout(QUIET, quiet_now(bus)).await.is_err() {
        warn!("I2C1 does not finish a transaction: its chips' interrupts are as they were");
    }
}

/// [`quiet`], without a limit.
async fn quiet_now(bus: &Bus) {
    let mut i2c = bus.lock().await;
    // One register a write: the AXP2101 may not step through registers.
    let mut pmu = Ok(());
    for reg in 0..3 {
        pmu = pmu.and(i2c.write_async(AXP2101, [AXP2101_INTEN + reg, 0]).await);
        pmu = pmu.and(i2c.write_async(AXP2101, [AXP2101_INTSTS + reg, 0xff]).await);
    }
    report("the AXP2101's interrupts", pmu);
    let rtc = i2c.write_async(PCF85063, [PCF85063_CONTROL_2, PCF85063_QUIET]).await;
    report("the RTC's interrupts", rtc);
    for address in QMI8658 {
        let mut ctrl1 = [0u8; 1];
        if i2c.write_read_async(address, [QMI8658_CTRL1], &mut ctrl1).await.is_err() {
            continue;
        }
        let imu = if ctrl1[0] & QMI8658_INT_EN == 0 {
            Ok(())
        } else {
            i2c.write_async(address, [QMI8658_CTRL1, ctrl1[0] & !QMI8658_INT_EN]).await
        };
        report("the IMU's interrupt pins", imu);
        return;
    }
    warn!("no IMU answers: its interrupt pins are as it left them");
}

fn report(what: &str, result: Result<(), Error>) {
    match result {
        Ok(()) => info!("{=str} off", what),
        Err(e) => warn!("{=str} not switched off: {}", what, e),
    }
}
