//! The bench console: keys typed into the log's serial port stand in for
//! the ring and the glass, so the interface can be driven from the PC, by a
//! person or a script, without a finger on the glass or an encoder fitted.
//! More keys move the simulated readings, as no sensor is fitted yet, set
//! the zone's policy as Home Assistant would (where DURATION starts, and
//! whether ∞ is offered where it starts at a hold), and set the clock as
//! the coordinator would; `ui_console.py` sends the PC's time.
//!
//! | Key          | Meaning |
//! |--------------|---------|
//! | `+` or `.`   | one detent warmer (or longer) |
//! | `-` or `,`   | one detent cooler (or shorter) |
//! | `p` or space | a press (a tap) |
//! | `t`          | a tap on the hold button (ADJUST's CZASOWO) |
//! | `l`          | a long press |
//! | `>`, `<`     | a swipe to the next page, the page before |
//! | `]`, `[`     | the room 0.1 °C warmer, cooler |
//! | `}`, `{`     | CO₂ 100 ppm higher, lower |
//! | `h`          | the zone's default, a 2 h hold or for good: writes `override_duration` |
//! | `k`          | ∞ offered where the default is a hold, or not: writes `override_permanent` |
//! | `@HHMM`      | the clock set to HH:MM: writes `local_time` |
//!
//! Other bytes are ignored, and so is an `@` not followed by a valid time.
//! Contract: [`task`] owns the port's receiving side; the log keeps the
//! sending side.

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Sender;
use heatbus_amoled_board::usb::Console;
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
}

impl Key {
    const fn of(byte: u8) -> Option<Key> {
        match byte {
            b'+' | b'.' => Some(Key::Input(Input::Rotate(1))),
            b'-' | b',' => Some(Key::Input(Input::Rotate(-1))),
            b'p' | b' ' => Some(Key::Input(Input::Press)),
            b't' => Some(Key::Input(Input::HoldButton)),
            b'l' => Some(Key::Input(Input::LongPress)),
            b'>' => Some(Key::Input(Input::Swipe(Swipe::Next))),
            b'<' => Some(Key::Input(Input::Swipe(Swipe::Previous))),
            b']' => Some(Key::Room(10)),
            b'[' => Some(Key::Room(-10)),
            b'}' => Some(Key::Co2(100)),
            b'{' => Some(Key::Co2(-100)),
            b'h' => Some(Key::Holds),
            b'k' => Some(Key::Permanent),
            _ => None,
        }
    }
}

/// Reads the bytes typed as keys, one at a time: most stand alone, and
/// `@HHMM` spans five.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Decoder {
    /// Inside `@HHMM`: how many digits are read, and their value.
    clock: Option<(u8, u16)>,
}

impl Decoder {
    fn feed(&mut self, byte: u8) -> Option<Key> {
        if let Some((digits, value)) = self.clock.take()
            && byte.is_ascii_digit()
        {
            let value = value * 10 + u16::from(byte - b'0');
            if digits < 3 {
                self.clock = Some((digits + 1, value));
                return None;
            }
            let (hours, minutes) = (value / 100, value % 100);
            return (hours < 24 && minutes < 60).then_some(Key::Clock(hours * 60 + minutes));
        }
        // Outside `@HHMM`, or a byte that ends one early and stands alone.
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
