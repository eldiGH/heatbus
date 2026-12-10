//! The bench console: keys typed into the log's serial port stand in for
//! the ring and the glass, so the interface can be driven from the PC, by a
//! person or a script, without a finger on the glass or an encoder fitted.
//! More keys move the simulated readings, as no sensor is fitted yet, and
//! set the zone's policy as Home Assistant would: the hold length, so
//! DURATION and TIMER can be reached (the spec's default, 0, makes every
//! change permanent), and whether ∞ is offered.
//!
//! | Key          | Meaning |
//! |--------------|---------|
//! | `+` or `.`   | one detent warmer (or longer) |
//! | `-` or `,`   | one detent cooler (or shorter) |
//! | `p` or space | a press (a tap) |
//! | `l`          | a long press |
//! | `>`, `<`     | a swipe to the next page, the page before |
//! | `]`, `[`     | the room 0.1 °C warmer, cooler |
//! | `}`, `{`     | CO₂ 100 ppm higher, lower |
//! | `h`          | holds on (2 h) or off: writes `override_duration` |
//! | `k`          | ∞ offered or not: writes `override_permanent` |
//!
//! Other bytes are ignored. Contract: [`task`] owns the port's receiving
//! side; the log keeps the sending side.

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
    /// Toggle the hold length between 0 and [`crate::HOLD_S`].
    Holds,
    /// Toggle whether the hold lengths end in ∞.
    Permanent,
}

impl Key {
    const fn of(byte: u8) -> Option<Key> {
        match byte {
            b'+' | b'.' => Some(Key::Input(Input::Rotate(1))),
            b'-' | b',' => Some(Key::Input(Input::Rotate(-1))),
            b'p' | b' ' => Some(Key::Input(Input::Press)),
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

/// Sends every key typed to `out`.
#[embassy_executor::task]
pub async fn task(mut port: Console, out: Sender<'static, CriticalSectionRawMutex, Key, 8>) -> ! {
    let mut buf = [0u8; 64];
    loop {
        port.wait_connection().await;
        while let Ok(n) = port.read_packet(&mut buf).await {
            for key in buf[..n].iter().filter_map(|&byte| Key::of(byte)) {
                out.send(key).await;
            }
        }
    }
}
