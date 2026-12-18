//! The bench console: keys typed into the log's serial port stand in for
//! the ring and the glass, so the interface can be driven from the PC, by a
//! person or a script, without a hand at the board. More keys turn on
//! and move simulated readings for the sensors not wired, set
//! the zone's policy as Home Assistant would (where DURATION starts, and
//! whether ∞ is offered where it starts at a hold), set the clock, the date
//! and the glass's appearance as the coordinator would (`ui_console.py`
//! sends the PC's time and date), write the condensation guard's floor as
//! the coordinator would, and silence the bench's stand-in for the
//! coordinator, whose polls otherwise keep the link alive.
//!
//! | Key          | Meaning |
//! |--------------|---------|
//! | `+` or `.`   | one detent warmer (or longer) |
//! | `-` or `,`   | one detent cooler (or shorter) |
//! | `p` or space | a press (a tap) |
//! | `t`          | a tap on the button at the bottom (ADJUST's clock, TIMER's ZAKOŃCZ) |
//! | `l`          | a long press |
//! | `>`, `<`     | a swipe to the next page, the page before |
//! | `s`          | simulated readings for the sensors not wired, or none |
//! | `]`, `[`     | the room 0.1 °C warmer, cooler |
//! | `}`, `{`     | CO₂ 100 ppm higher, lower |
//! | `h`          | the zone's default, a 2 h hold or for good: writes `override_duration` |
//! | `k`          | ∞ offered where the default is a hold, or not: writes `override_permanent` |
//! | `@YYYYMMDDHHMMSS` | the date and time: writes `local_time` |
//! | `g`          | the next language: writes `language` |
//! | `d`          | date and time, time only, neither: writes `clock_show` |
//! | `f`          | the next date format: writes `date_format` |
//! | `y`          | the next time format (the language's, 24 h, 12 h): writes `time_format` |
//! | `a`          | the next accent colour: writes `accent` |
//! | `w`          | the condensation guard's floor: none, 18.5 °C, 21.5 °C: writes `condensation_floor` |
//! | `c`          | the stand-in coordinator stops polling, or starts again |
//!
//! Other bytes are ignored, and so is an `@` not followed by a valid date
//! and time.
//! Contract: [`task`] owns the port's receiving side; the log keeps the
//! sending side.

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Sender;
use heatbus_amoled_board::usb::Console;
use heatbus_control::time;
use heatbus_node::room_unit::interaction::{Input, Swipe};
use heatbus_registers::na;

/// What a key stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub enum Key {
    /// The ring or the glass.
    Input(Input),
    /// The sensors not wired read simulated values, or not available.
    Simulate,
    /// The simulated room temperature moves by this many 0.01 °C.
    Room(i16),
    /// The simulated CO₂ moves by this many ppm.
    Co2(i16),
    /// Toggle the zone's default between for good (`override_duration` 0)
    /// and a hold of [`crate::HOLD_S`].
    Holds,
    /// Toggle whether the hold lengths end in ∞ where the default is a hold.
    Permanent,
    /// The clock set to this many seconds since 2000-01-01 00:00, local
    /// time.
    Clock(u32),
    /// The next value of an appearance register.
    Language,
    ClockShow,
    DateFormat,
    TimeFormat,
    Accent,
    /// The next of the condensation guard's floors the bench offers
    /// ([`crate::FLOORS`]).
    Floor,
    /// The stand-in coordinator stops polling, or starts again.
    Coordinator,
}

impl Key {
    const fn of(byte: u8) -> Option<Key> {
        match byte {
            b'+' | b'.' => Some(Key::Input(Input::Rotate(1))),
            b'-' | b',' => Some(Key::Input(Input::Rotate(-1))),
            b'p' | b' ' => Some(Key::Input(Input::Press)),
            b't' => Some(Key::Input(Input::Button)),
            b'l' => Some(Key::Input(Input::LongPress)),
            b'>' => Some(Key::Input(Input::Swipe(Swipe::Next))),
            b'<' => Some(Key::Input(Input::Swipe(Swipe::Previous))),
            b's' => Some(Key::Simulate),
            b']' => Some(Key::Room(10)),
            b'[' => Some(Key::Room(-10)),
            b'}' => Some(Key::Co2(100)),
            b'{' => Some(Key::Co2(-100)),
            b'h' => Some(Key::Holds),
            b'k' => Some(Key::Permanent),
            b'g' => Some(Key::Language),
            b'd' => Some(Key::ClockShow),
            b'f' => Some(Key::DateFormat),
            b'y' => Some(Key::TimeFormat),
            b'a' => Some(Key::Accent),
            b'w' => Some(Key::Floor),
            b'c' => Some(Key::Coordinator),
            _ => None,
        }
    }
}

/// How many digits follow `@`: `YYYYMMDDHHMMSS`.
const CLOCK_DIGITS: u8 = 14;

/// The key `@YYYYMMDDHHMMSS`'s digits spell, if they are a date and time
/// that exists, from 2000 on, within `local_time`'s range.
fn clock(value: u64) -> Option<Key> {
    let (date, of_day) = (value / 1_000_000, value % 1_000_000);
    let (hours, minutes, seconds) = (of_day / 10_000, of_day / 100 % 100, of_day % 100);
    if hours >= 24 || minutes >= 60 || seconds >= 60 {
        return None;
    }
    let year = i32::try_from(date / 10_000).ok()?;
    let (month, day) = (u32::try_from(date / 100 % 100).ok()?, u32::try_from(date % 100).ok()?);
    let days = time::days_from_civil(year, month, day);
    // Not a date that exists, such as 31.02.
    if time::civil_from_days(days) != (year, month, day) {
        return None;
    }
    let days = u64::try_from(days - time::days_from_civil(2000, 1, 1)).ok()?;
    let local_s = u32::try_from(days * 86_400 + (hours * 60 + minutes) * 60 + seconds).ok()?;
    (local_s != na::U32).then_some(Key::Clock(local_s))
}

/// Reads the bytes typed as keys, one at a time: most stand alone, and
/// `@YYYYMMDDHHMMSS` spans fifteen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Decoder {
    /// Inside `@YYYYMMDDHHMMSS`: how many digits are read, and their value.
    clock: Option<(u8, u64)>,
}

impl Decoder {
    fn feed(&mut self, byte: u8) -> Option<Key> {
        if let Some((digits, value)) = self.clock.take()
            && byte.is_ascii_digit()
        {
            let value = value * 10 + u64::from(byte - b'0');
            if digits + 1 < CLOCK_DIGITS {
                self.clock = Some((digits + 1, value));
                return None;
            }
            return clock(value);
        }
        // Outside the clock's digits, or a byte that ends them early and
        // stands alone.
        if byte == b'@' {
            self.clock = Some((0, 0));
            return None;
        }
        Key::of(byte)
    }
}

/// Sends every key typed to `out`.
#[embassy_executor::task]
pub async fn task(mut port: Console, out: Sender<'static, CriticalSectionRawMutex, Key, 8>) -> ! {
    let mut buf = [0u8; 64];
    let mut decoder = Decoder::default();
    loop {
        port.wait_connection().await;
        while let Ok(n) = port.read_packet(&mut buf).await {
            for key in buf[..n].iter().filter_map(|&byte| decoder.feed(byte)) {
                out.send(key).await;
            }
        }
    }
}
