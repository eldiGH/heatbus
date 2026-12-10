//! The bench console: keys typed into the log's serial port stand in for
//! the knob, so the interface can be driven from the PC, by a person or a
//! script, without a finger on the glass or an encoder fitted. Two more keys
//! move the simulated room temperature, as no sensor is fitted yet, and one
//! sets the hold length as Home Assistant would, so the DURATION screen can
//! be reached (the spec's default, 0, makes every change permanent).
//!
//! | Key          | Meaning |
//! |--------------|---------|
//! | `+` or `.`   | one detent warmer (or longer) |
//! | `-` or `,`   | one detent cooler (or shorter) |
//! | `p` or space | a press |
//! | `l`          | a long press |
//! | `]`, `[`     | the room 0.1 °C warmer, cooler |
//! | `h`          | holds on (2 h) or off: writes `override_duration` |
//!
//! Other bytes are ignored. Contract: [`task`] owns the port's receiving
//! side; the log keeps the sending side.

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Sender;
use heatbus_amoled_board::usb::Console;
use heatbus_node::room_unit::interaction::Input;

/// What a key stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub enum Key {
    /// The knob.
    Knob(Input),
    /// The simulated room temperature moves by this many 0.01 °C.
    Room(i16),
    /// Toggle the hold length between 0 and [`crate::HOLD_S`].
    Holds,
}

impl Key {
    const fn of(byte: u8) -> Option<Key> {
        match byte {
            b'+' | b'.' => Some(Key::Knob(Input::Rotate(1))),
            b'-' | b',' => Some(Key::Knob(Input::Rotate(-1))),
            b'p' | b' ' => Some(Key::Knob(Input::Press)),
            b'l' => Some(Key::Knob(Input::LongPress)),
            b']' => Some(Key::Room(10)),
            b'[' => Some(Key::Room(-10)),
            b'h' => Some(Key::Holds),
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
