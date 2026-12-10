# heatbus-ui-bench — bench step 2, the room unit's interface

The room unit's interface (§9.5) on the round AMOLED of Waveshare's RP2350-Touch-AMOLED-1.43, the board of `firmware/display-bench`. It runs the code the room unit will run:

- the room unit's register model (`heatbus_node::room_unit`);
- the interaction state machine of §9.5 (`interaction`): IDLE; DISPLAY with its pages (home, humidity, CO₂, air, pressure); ADJUST; DURATION; TIMER for a running hold; with their timeouts;
- the screens (`heatbus-display`), drawn into a 4-bit frame (§7.1), with the clock at the top. Each screen is a list of what it draws (`scene`), and a change is drawn and sent only where the new list differs from the one on the panel;
- motion (`heatbus_display::motion`): within a screen, a changed figure rolls, its new value coming in from below as it rises and from above as it falls, only the changed digits where the rest stays; the ring's moving end (ADJUST's fill, home's dot, a hold's length, a reading's dot) glides. Rolls take 180 ms and glides 220 ms, easing out;
- transitions (`heatbus_display::transition`): pages slide sideways through a round window inside the ring, from the right for the next page, while the ring, the clock and the page dots stay and fade to the new page's (280 ms); the other screens fade into each other (200 ms). The new screen is drawn whole into a second frame, and each frame sent meanwhile is composed of the two as it goes out, so it costs only its sending;
- the fade (`heatbus_display::fade`): the panel lights up over 0.2 s as the screen wakes, and dims over 0.5 s before it goes dark.

What stands in for what the board lacks:

| Missing | Stand-in |
|---|---|
| The ring (EC11) | A drag that starts near the edge of the glass (`room_unit::gesture`) turns the ring: 24 detents a turn, clockwise warmer. Also keys typed into the log's serial port (below). The product turns a real ring; the glass only taps, holds and swipes there. |
| The sensors | Simulated readings of the full variant (§7.5), all sensors present: the room 21.0 °C at start, humidity 45 %, CO₂ 840 ppm, VOC 102, NOx 1, 1013 hPa. The console moves the room and CO₂. |
| NVM | None: what the model would store is logged, and a restart starts from the spec's defaults. |
| The bus | None. The console's `h` and `k` write `override_duration` and `override_permanent` through the model, as Home Assistant would over Modbus, and `@HHMM` writes `local_time` as the coordinator would. `ui_console.py` sends the PC's time when it starts, as the next minute starts, and hourly. |

The glass taps (a press, or the hold button where ADJUST shows it, in the bottom quarter), holds still for 2 s (a long press), and swipes across the middle (a page: right to left for the next one). The words on it are Polish.

With the spec's defaults, a tap in ADJUST keeps the change for good, and the hold button (CZASOWO) leads to DURATION, which starts at 2h. `h` makes the zone's default a 2 h hold, as a child's room might have it, and `k` then offers ∞ there.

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
| `t` | a tap on the hold button (CZASOWO) |
| `l` | a long press |
| `>`, `<` | a swipe to the next page, the page before |
| `]`, `[` | the simulated room 0.1 °C warmer, cooler |
| `}`, `{` | the simulated CO₂ 100 ppm higher, lower |
| `h` | the zone's default, a 2 h hold or for good: writes `override_duration` |
| `k` | ∞ offered where the default is a hold, or not: writes `override_permanent` |
| `@HHMM` | the clock set to HH:MM: writes `local_time` (the script sends it; `--no-clock` does not) |

For a repeatable run, give the keys with their times instead: `ui_console.py PORT --seconds 12 1:p 2:++ 4:p`.

The log names each input and each change of screen and setpoint, and sums up each run of frames: a change, or a motion until it settles. It gives the pixels sent by all of them, the longest drawing of one frame, and the longest frame with its sending:

```text
INFO  key: Input(Rotate(1))
INFO  screen Adjust { candidate: DeciCelsius(205), limit: None }
INFO  frames: 13, 141388 px sent, longest drawn in 6185 us, with sending 7691 us
```

## Checks

| # | Do | Expect |
|---|---|---|
| 1 | Start | The panel stays dark: IDLE. |
| 2 | Tap, or `p` | The panel fades in on DISPLAY's home page: the PC's time small at the top; the room, 21,0°, large in white; the setpoint, 20,0°, in amber below; an amber dot on the ring at the setpoint, the ring running clockwise over the top from 5 °C at the lower left to 30 °C at the lower right; five dots at the bottom, the first bright. After 10 s it fades out. |
| 3 | Swipe right to left across the middle, or `>` | The pages in turn: WILGOTNOŚĆ 45%, CO₂ 840 ppm, POWIETRZE 102 with NOx 1, CIŚNIENIE 1013 hPa, then home again; the ring is each reading's gauge, a brighter band where it is comfortable, a white dot at the value. Left to right, or `<`, goes back. `}` moves the CO₂ dot along. |
| 4 | On any page, drag round the edge, or `+` and `-` | The first detent opens ADJUST at the setpoint as it is, 20,0°, in large amber figures, the ring filled to it, CZASOWO in an outline at the bottom. Each detent after it moves 0,5 °C. MAKS or MIN at 30,0 and 5,0. |
| 5 | Tap above the button, or `p` | The value becomes the setpoint for good (logged as "would store"), back to home. |
| 6 | Wait 8 s in ADJUST | Back to home, the setpoint unchanged. |
| 7 | Adjust, then tap CZASOWO, or `t`, and turn | DURATION: the value small at the top, 2h large, steps of 30 min from 30 min to 12h. Below the length, when the hold would end by the clock and what returns then: at 21:47, 8h shows "05:47 → 20,0°". A tap starts the hold, and home shows "05:47 → 20,0°" under the setpoint; without a clock (`--no-clock`), the time left, "8h → 20,0°". Untouched for 8 s, it holds for the length shown. No "would store": a hold is not kept over a restart. |
| 8 | Tap on home | TIMER: the hold's time left, counting down, and below it the same end time. Turning changes the time left and the end time with it, down to KONIEC; a tap applies it, KONIEC ends the hold. Untouched for 8 s, or a tap before turning, changes nothing. |
| 9 | `h`, then adjust | NA 2h above the candidate: a tap now holds for 2 h. CZASOWO opens DURATION at 2h; turning up stops at 12h. |
| 10 | `k`, then as 9 | DURATION past 12h reaches ∞, and TIMER does too; waiting 8 s on ∞ holds for the default 2 h instead. |
| 11 | Hold a finger still for 2 s, or `l` | A running hold ends; the setpoint goes back to the baseline. |
| 12 | Watch the clock; type `@2359` | It turns over with the PC's minute; `@2359` sets 23:59, and a minute later it shows 00:00. |
| 13 | Look | Edges smooth, no pixels left over from the screen before, text readable at arm's length, the fades smooth. |
| 14 | Turn slowly in ADJUST, then quickly; `]` on home; turn in DURATION | Each detent rolls the changed digits up (warmer) or down (cooler), and the fill glides after; a quick turn keeps up without jumps in the ring. The room's figure rolls when it changes; the hold's length rolls, into KONIEC and ∞ as a whole. No tearing, nothing left behind. |
| 15 | Swipe both ways through the pages; turn from home; tap to confirm; CZASOWO | The page slides out and the next one in, in the swipe's direction, clipped to a disc inside the ring; the ring's band and dot and the page dots fade across, the clock stays. Home → ADJUST, ADJUST → DURATION and back home fade; the ring's track and the clock stay still, and a turn during the fade already rolls. Nothing left behind when a swipe comes mid-slide. |

## Results

First run, 2026-12-10, from the console only (nobody at the board, so touch and the look are not checked yet):

- Checks 1–7 behave as expected in the log: the screens follow the keys, a confirm logs the stored settings, the hold starts at 2h and steps by 30 min, a long press ends it, and the timeouts return to DISPLAY and to dark.
- **Frame times** at 150 MHz: drawing takes 18–21 ms for DISPLAY and DURATION and 25–28 ms for ADJUST; sending the changed rectangle, about 436 × 376 pixels, 10 ms. Several knob steps that arrive while a frame is drawn are shown in the next frame together.
- The first build drew DISPLAY in 115 ms and ADJUST in up to 208 ms, and sent in 21 ms; the drawing code is now faster (arcs and lines visit only the pixels near them) and built with `opt-level = 3` (firmware `Cargo.toml`), which also halved the sending time: expanding rows to RGB565 had been slower than the bus.
- What is left of the drawing time is mostly per-pixel cost while the code runs from flash. If it matters with the real knob: put the drawing loop in RAM, or draw on the second core while the first sends.

Pages, TIMER, ∞ and the fade, 2026-12-10, from the console only: checks 2–11 behave as expected in the log. The swipes visit the five pages and wrap both ways; a turn on the pressure page goes to ADJUST; ∞ keeps 21.0 as the baseline with no hold; TIMER shortens a 2 h hold to 1h30 and END ends one; the screen goes dark 0.5 s after its timeout, once the fade is out. A page takes 24–28 ms to draw and 11 ms to send. Touch swipes and the look are not checked yet.

DURATION after every confirm, the clock and when a hold ends, 2026-12-10, from the console: checks 2, 5, 7–11 behave as expected in the log. DURATION opens at ∞, five detents down reach 8h, and a tap holds 18.0 for 480 min; TIMER turns it to 7h; a long press ends it; ∞ tapped keeps 21.0 as the baseline ("would store"). After `h`, DURATION opens at 2h and stops at 12h, and waiting 8 s holds for 2 h even after turning to 12h, as §9.5 decides. The clock redraws as the minute turns.

The owner's first touches, the same day: taps, swipes both ways and the drag round the edge through DURATION work. Two of eight swipes became ring turns: they began near the side edge, and a drag that starts more than `RING_FROM_PX` (150 px) from the centre counts as the ring.

The hold button, the previewing first detent, half-hour steps and Polish, 2026-12-10, from the console: checks 2, 4, 5, 7–9 behave as expected in the log. The first detent opens ADJUST at 20,0° unchanged; two more and a tap keep 21,0° for good; CZASOWO opens DURATION at 2h, twelve detents reach 8h, and a tap holds 18,0° for 480 min; TIMER turns it to 7h30; after `h` a tap holds for 2 h; and a DURATION turned to 3h30 and left alone holds for 3h30. ADJUST now takes 33–37 ms to draw, the button's outline about 8 ms of it; the other screens 22–30 ms, and sending 10–11 ms.

Rolling figures, the gliding ring, and drawing only what changed, 2026-12-10, from the console (check 14 by eye still to do): a detent that changes the last digit (20,0 → 20,5) takes 13 frames of at most 6 ms to draw and 8 ms with sending, an 88 × 136 px column and a 14 px sliver of ring each; one where a narrow 1 comes or goes, so that every glyph slides (20,5 → 21,0), 12 frames of at most 14 and 18 ms. Six detents in one burst roll once. A whole new screen takes 24–39 ms to draw and 35–51 ms with sending, as before. The screens at rest are pixel for pixel those of the previous build (`heatbus-screens`).

Transitions, 2026-12-10, from the console (check 15 by eye still to do): every frame of a slide or a fade takes 11 ms, the time to send about 436 × 418 pixels, so both run at the 16 ms pacing, 60 fps: a slide 19 frames, a fade 14. The transition's clock starts once the new screen is drawn, or its first frame would skip a third of a slide. The first composition took 24 ms a frame for slides and 18 ms for fades; copying bytes that are alike in both pictures straight through, and composing the slide's window as three runs, made both as cheap as plain sending. Drawing the new screen before the first frame takes 23–36 ms. The two frames take 212 KiB of RAM, in `.bss`: a frame's default clip is now all zeros, so the frames no longer sit in `.data`, which had cost 106 KiB of flash each and their copying at start-up.
