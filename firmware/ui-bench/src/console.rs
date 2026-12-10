//! The bench console: keys typed into the log's serial port stand in for
//! the ring and the glass, so the interface can be driven from the PC, by a
//! person or a script, without a finger on the glass or an encoder fitted.
//! More keys move the simulated readings, as no sensor is fitted yet, set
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
//! | `]`, `[`     | the room 0.1 °C warmer, cooler |
//! | `}`, `{`     | CO₂ 100 ppm higher, lower |
//! | `h`          | the zone's default, a 2 h hold or for good: writes `override_duration` |
//! | `k`          | ∞ offered where the default is a hold, or not: writes `override_permanent` |
//! | `@HHMM`      | the clock set to HH:MM: writes `local_time` |
//! | `#YYYYMMDD`  | the date: writes `local_date` (refused until the clock is set) |
//! | `g`          | the next language: writes `language` |
//! | `d`          | date and time, time only, neither: writes `clock_show` |
//! | `f`          | the next date format: writes `date_format` |
//! | `y`          | the next time format (the language's, 24 h, 12 h): writes `time_format` |
//! | `a`          | the next accent colour: writes `accent` |
//! | `w`          | the condensation guard's floor: none, 18.5 °C, 21.5 °C: writes `condensation_floor` |
//! | `c`          | the stand-in coordinator stops polling, or starts again |
//!
//! Other bytes are ignored, and so is an `@` or `#` not followed by a valid
//! time or date.
//! Contract: [`task`] owns the port's receiving side; the log keeps the
//! sending side.

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Sender;
use heatbus_amoled_board::usb::Console;
use heatbus_control::time;
use heatbus_node::room_unit::interaction::{Input, Swipe};

/// What a key stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub enum Key {
    /// The ring or the glass.
    Input(Input),
    /// The simulated room temperature moves by this many 0.01 °C.
    Room(i16),
    /// The simulated CO₂ moves by this many ppm.
    Co2(i16),
    /// Toggle the zone's default between for good (`override_duration` 0)
    /// and a hold of [`crate::HOLD_S`].
    Holds,
    /// Toggle whether the hold lengths end in ∞ where the default is a hold.
    Permanent,
    /// The clock set to this many minutes since midnight.
    Clock(u16),
    /// The date set to this many days since 2000-01-01.
    Date(u16),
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

/// A key spelt as a mark and digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    /// `@HHMM`.
    Clock,
    /// `#YYYYMMDD`.
    Date,
}

impl Field {
    const fn digits(self) -> u8 {
        match self {
            Field::Clock => 4,
            Field::Date => 8,
        }
    }

    /// The key its digits spell, if they are a time or a date.
    fn key(self, value: u32) -> Option<Key> {
        match self {
            Field::Clock => {
                let (hours, minutes) = (value / 100, value % 100);
                let minute = (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)?;
                u16::try_from(minute).ok().map(Key::Clock)
            }
            Field::Date => {
                let (year, month, day) = (i32::try_from(value / 10_000).ok()?, value / 100 % 100, value % 100);
                let days = time::days_from_civil(year, month, day);
                // Not a date that exists (31.02), or outside `local_date`.
                let real = time::civil_from_days(days) == (year, month, day);
                let since_2000 = u16::try_from(days - time::days_from_civil(2000, 1, 1)).ok();
                since_2000.filter(|&d| real && d != u16::MAX).map(Key::Date)
            }
        }
    }
}

/// Reads the bytes typed as keys, one at a time: most stand alone, and
/// `@HHMM` spans five, `#YYYYMMDD` nine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Decoder {
    /// Inside a field: which, how many digits are read, and their value.
    field: Option<(Field, u8, u32)>,
}

impl Decoder {
    fn feed(&mut self, byte: u8) -> Option<Key> {
        if let Some((field, digits, value)) = self.field.take()
            && byte.is_ascii_digit()
        {
            let value = value * 10 + u32::from(byte - b'0');
            if digits + 1 < field.digits() {
                self.field = Some((field, digits + 1, value));
                return None;
            }
            return field.key(value);
        }
        // Outside a field, or a byte that ends one early and stands alone.
        match byte {
            b'@' => self.field = Some((Field::Clock, 0, 0)),
            b'#' => self.field = Some((Field::Date, 0, 0)),
            _ => return Key::of(byte),
        }
        None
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
