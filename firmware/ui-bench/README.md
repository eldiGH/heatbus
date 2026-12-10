# heatbus-ui-bench — bench step 2, the room unit's interface

The room unit's interface (§9.5) on the round AMOLED of Waveshare's RP2350-Touch-AMOLED-1.43, the board of `firmware/display-bench`. It runs the code the room unit will run:

- the room unit's register model (`heatbus_node::room_unit`);
- the interaction state machine of §9.5 (`interaction`): IDLE; DISPLAY with its pages (home, humidity, CO₂, air, pressure); ADJUST; DURATION; TIMER for a running hold; with their timeouts;
- the screens (`heatbus-display`), drawn into a 4-bit frame (§7.1), of which only the rectangle that changed goes to the panel;
- the fade (`heatbus_display::fade`): the panel lights up over 0.2 s as the screen wakes, and dims over 0.5 s before it goes dark.

What stands in for what the board lacks:

| Missing | Stand-in |
|---|---|
| The ring (EC11) | A drag that starts near the edge of the glass (`room_unit::gesture`) turns the ring: 24 detents a turn, clockwise warmer. Also keys typed into the log's serial port (below). The product turns a real ring; the glass only taps, holds and swipes there. |
| The sensors | Simulated readings of the full variant (§7.5), all sensors present: the room 21.0 °C at start, humidity 45 %, CO₂ 840 ppm, VOC 102, NOx 1, 1013 hPa. The console moves the room and CO₂. |
| NVM | None: what the model would store is logged, and a restart starts from the spec's defaults. |
| The bus | None. The console's `h` and `k` write `override_duration` and `override_permanent` through the model, as Home Assistant would over Modbus. |

The glass taps (a press), holds still for 2 s (a long press), and swipes across the middle (a page: right to left for the next one).

The spec's defaults make every confirmed change permanent, so DURATION and TIMER never show, and ∞ is not offered. Press `h` to turn holds on, and `k` to offer ∞.

## Flash, watch the log, drive it

Flashing and the log work as for the display bench (see its README: picotool over USB, `-f` after the file name). The console needs a program that both writes keys and reads the log, because `defmt-print` opens the port exclusively; `tools/bench/ui_console.py` copies the log to `defmt-print` on stdin and sends what you type:

```sh
cd firmware
cargo build --release -p heatbus-ui-bench
picotool load -v -x target/thumbv8m.main-none-eabihf/release/heatbus-ui-bench -t elf -f
python3 ../tools/bench/ui_console.py /dev/serial/by-id/usb-heatbus_heatbus_ui_bench_*-if00 \
    | defmt-print -e target/thumbv8m.main-none-eabihf/release/heatbus-ui-bench stdin
```

| Key | Meaning |
|---|---|
| `+` or `.` | one detent warmer (in DURATION and TIMER, longer) |
| `-` or `,` | one detent cooler (shorter) |
| `p` or space | a press (a tap) |
| `l` | a long press |
| `>`, `<` | a swipe to the next page, the page before |
| `]`, `[` | the simulated room 0.1 °C warmer, cooler |
| `}`, `{` | the simulated CO₂ 100 ppm higher, lower |
| `h` | holds on (2 h) or off: writes `override_duration` |
| `k` | ∞ offered or not: writes `override_permanent` |

For a repeatable run, give the keys with their times instead: `ui_console.py PORT --seconds 12 1:p 2:++ 4:p`.

The log names each input, each change of screen and setpoint, and each frame's times:

```text
INFO  key: Input(Rotate(1))
INFO  screen Adjust { candidate: DeciCelsius(205), limit: None }
INFO  frame: drawn in 26887 us, 436x376 sent in 9982 us
```

## Checks

| # | Do | Expect |
|---|---|---|
| 1 | Start | The panel stays dark: IDLE. |
| 2 | Tap, or `p` | The panel fades in on DISPLAY's home page: the room, 21.0°, large in white; the setpoint, 20.0°, in amber below; an amber dot on the ring at the setpoint, the ring running clockwise over the top from 5 °C at the lower left to 30 °C at the lower right; five dots at the bottom, the first bright. After 10 s it fades out. |
| 3 | Swipe right to left across the middle, or `>` | The pages in turn: HUMIDITY 45%, CO₂ 840 ppm, VOC 102 with NOx 1, PRESSURE 1013 hPa, then home again; the ring is each reading's gauge, a brighter band where it is comfortable, a white dot at the value. Left to right, or `<`, goes back. `}` moves the CO₂ dot along. |
| 4 | On any page, drag round the edge, or `+` and `-` | ADJUST: the candidate in large amber figures, 0.5 °C a detent, the ring filled to it. MAX or MIN at 30.0 and 5.0. |
| 5 | Tap | The candidate becomes the setpoint (logged as "would store"), back to home. |
| 6 | Wait 8 s in ADJUST | Back to home, the setpoint unchanged. |
| 7 | `h`, then adjust | HOLD above the candidate: confirming will start a hold. |
| 8 | Tap | DURATION: the value small at the top, the hold's length large, starting at 2h, "→ 20.0°" below (what returns after it); the ring filled in proportion to 12 h. Turning steps 30 min to 3 h, then 1 h to 12 h, and stops there. A tap starts the hold; home shows "2h → 20.0°" under the setpoint. |
| 9 | Tap on home | TIMER: the hold's time left, counting down. Turning changes it, down to END; a tap applies it, END ends the hold. Untouched for 8 s, or a tap before turning, changes nothing. |
| 10 | `k`, then adjust, tap, and turn DURATION past 12h | ∞, with nothing returning below it; a tap keeps the value as the new setpoint, no hold. TIMER also reaches ∞ past 12h. Waiting 8 s on ∞ holds for the default 2 h instead. |
| 11 | Hold a finger still for 2 s, or `l` | A running hold ends; the setpoint goes back to the baseline. |
| 12 | Look | Edges smooth, no pixels left over from the screen before, text readable at arm's length, the fades smooth. |

## Results

First run, 2026-12-10, from the console only (nobody at the board, so touch and the look are not checked yet):

- Checks 1–7 behave as expected in the log: the screens follow the keys, a confirm logs the stored settings, the hold starts at 2h and steps by 30 min, a long press ends it, and the timeouts return to DISPLAY and to dark.
- **Frame times** at 150 MHz: drawing takes 18–21 ms for DISPLAY and DURATION and 25–28 ms for ADJUST; sending the changed rectangle, about 436 × 376 pixels, 10 ms. Several knob steps that arrive while a frame is drawn are shown in the next frame together.
- The first build drew DISPLAY in 115 ms and ADJUST in up to 208 ms, and sent in 21 ms; the drawing code is now faster (arcs and lines visit only the pixels near them) and built with `opt-level = 3` (firmware `Cargo.toml`), which also halved the sending time: expanding rows to RGB565 had been slower than the bus.
- What is left of the drawing time is mostly per-pixel cost while the code runs from flash. If it matters with the real knob: put the drawing loop in RAM, or draw on the second core while the first sends.

Pages, TIMER, ∞ and the fade, 2026-12-10, from the console only: checks 2–11 behave as expected in the log. The swipes visit the five pages and wrap both ways; a turn on the pressure page goes to ADJUST; ∞ keeps 21.0 as the baseline with no hold; TIMER shortens a 2 h hold to 1h30 and END ends one; the screen goes dark 0.5 s after its timeout, once the fade is out. A page takes 24–28 ms to draw and 11 ms to send. Touch swipes and the look are not checked yet.
