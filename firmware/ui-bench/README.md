# heatbus-ui-bench — bench step 2, the room unit's interface

The room unit's interface (§9.5) on the round AMOLED of Waveshare's RP2350-Touch-AMOLED-1.43, the board of `firmware/display-bench`. It runs the code the room unit will run:

- the room unit's register model (`heatbus_node::room_unit`);
- the interaction state machine of §9.5 (`interaction`): IDLE, DISPLAY, ADJUST, DURATION, with their timeouts;
- the screens (`heatbus-display`), drawn into a 4-bit frame (§7.1), of which only the rectangle that changed goes to the panel.

What stands in for what the board lacks:

| Missing | Stand-in |
|---|---|
| The EC11 knob | A finger on the glass (`room_unit::gesture`): a drag that starts near the edge turns the ring, 24 detents a turn, clockwise warmer; a tap presses; a still touch of 2 s is a long press. Also keys typed into the log's serial port (below). The design rejects touch-only for the product; this is for the bench. |
| A room sensor | A simulated room temperature, 21.0 °C at start, moved from the console. |
| NVM | None: what the model would store is logged, and a restart starts from the spec's defaults. |
| The bus | None. The console's `h` writes `override_duration` through the model, as Home Assistant would over Modbus. |

The spec's default `override_duration` is 0, so a confirmed change is permanent and DURATION never shows. Press `h` first to reach it.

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
| `+` or `.` | one detent warmer (in DURATION, longer) |
| `-` or `,` | one detent cooler (shorter) |
| `p` or space | a press |
| `l` | a long press |
| `]`, `[` | the simulated room 0.1 °C warmer, cooler |
| `h` | holds on (2 h) or off: writes `override_duration` |

For a repeatable run, give the keys with their times instead: `ui_console.py PORT --seconds 12 1:p 2:++ 4:p`.

The log names each input, each change of screen and setpoint, and each frame's times:

```text
INFO  key: Knob(Rotate(1))
INFO  screen Adjust { candidate: DeciCelsius(205), limit: None }
INFO  frame: drawn in 26887 us, 436x376 sent in 9982 us
```

## Checks

| # | Do | Expect |
|---|---|---|
| 1 | Start | The panel stays dark: IDLE. |
| 2 | Tap, or `p` | DISPLAY: the room, 21.0°, large in white; the setpoint, 20.0°, in amber below; an amber dot on the ring at the setpoint, the ring running clockwise over the top from 5 °C at the lower left to 30 °C at the lower right. Dark again after 10 s. |
| 3 | Drag round the edge, or `+` and `-` | ADJUST: the candidate in large amber figures, 0.5 °C a detent, the ring filled to it. MAX or MIN at 30.0 and 5.0. |
| 4 | Tap | The candidate becomes the setpoint (logged as "would store"), back to DISPLAY. |
| 5 | Wait 8 s in ADJUST | Back to DISPLAY, the setpoint unchanged. |
| 6 | `h`, then adjust and tap | DURATION: the value small at the top, the hold's length large, starting at 2h; the ring filled in proportion to 12 h. Turning steps 30 min to 3 h, then 1 h to 12 h. A tap starts the hold; DISPLAY shows its time left under the setpoint. |
| 7 | Hold a finger still for 2 s, or `l` | The hold ends; the setpoint goes back to the baseline. |
| 8 | Look | Edges smooth, no pixels left over from the screen before, text readable at arm's length. |

## Results

First run, 2026-12-10, from the console only (nobody at the board, so touch and the look are not checked yet):

- Checks 1–7 behave as expected in the log: the screens follow the keys, a confirm logs the stored settings, the hold starts at 2h and steps by 30 min, a long press ends it, and the timeouts return to DISPLAY and to dark.
- **Frame times** at 150 MHz: drawing takes 18–21 ms for DISPLAY and DURATION and 25–28 ms for ADJUST; sending the changed rectangle, about 436 × 376 pixels, 10 ms. Several knob steps that arrive while a frame is drawn are shown in the next frame together.
- The first build drew DISPLAY in 115 ms and ADJUST in up to 208 ms, and sent in 21 ms; the drawing code is now faster (arcs and lines visit only the pixels near them) and built with `opt-level = 3` (firmware `Cargo.toml`), which also halved the sending time: expanding rows to RGB565 had been slower than the bus.
- What is left of the drawing time is mostly per-pixel cost while the code runs from flash. If it matters with the real knob: put the drawing loop in RAM, or draw on the second core while the first sends.
