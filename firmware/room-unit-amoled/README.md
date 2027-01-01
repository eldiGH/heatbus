# heatbus-room-unit-amoled — the room unit on the round AMOLED

The room unit's firmware on Waveshare's RP2350-Touch-AMOLED-1.75, the panel size §7.1 chose, until the unit has a board of its own (§7); it runs on the RP2350-Touch-AMOLED-1.43, the board of `firmware/display-bench`, as well. The firmware finds which at start (the 1.75" board's AXP2101 answers on I²C1) and takes that board's pins (`heatbus_amoled_board::board`). Until 18.12.2026 it was `heatbus-ui-bench`, the interface's bench, and stored nothing; it is now the room unit with its screen, and runs every room unit's side of the bus as the Pico 2 room unit (`firmware/room-unit`) does, from one copy (`heatbus_rp::room_unit`):

- the link to its coordinator on the 1.75" board (below);
- the settings marked NVM in §5.6 in the flash's NVM area, saved 2 s after a change, the glass's included, so a restart without the coordinator keeps the language and the appearance (`heatbus_rp::store`);
- firmware updates over the bus into the partition it does not run from, on trial and confirmed after a healthy minute (§12.7): the board must boot from the partition table (below);
- the watchdog, the crashes counted, and safe mode: after 5 crashes within 20 minutes of running it starts with only its link and its USB log, on the spec's defaults (`heatbus_node::safe_mode`);

and the room unit's interface:

- the room unit's register model (`heatbus_node::room_unit`);
- the room unit's sensors (`heatbus-sensors`), those wired to the board's I²C: what they measure replaces the simulated readings (wiring below);
- the executor every firmware runs (`heatbus_rp::executor`), under which core 0 sleeps while its tasks wait; every 10 s the log gives the die's temperature and how many times core 0 woke (`src/die.rs`), so that the heat the board adds can be compared with the room's air;
- the ring: an EC11 in the 1.75" board's microSD slot or on the 1.43" board's UART connector, J10 (wiring below), decoded by `heatbus_node::room_unit::knob`, read on its own executor in a software interrupt so that drawing never delays it. Each click is a detent, 20 to the turn, clockwise warmer. A turn while the screen is dark wakes it straight into ADJUST, the first click showing the setpoint as it is; a tap wakes it to home (owner, 2026-12-11). With a real ring, a drag on the glass is a swipe or nothing (`gesture::Ring::Knob`); keys typed into the log's serial port also turn it (below);
- the interaction state machine of §9.5 (`interaction`): IDLE; DISPLAY with its pages (home, humidity, CO₂, air, pressure, and before home one a level of the week, where the ring sets that level: LEVEL); ADJUST; DURATION; TIMER for a running hold; with their timeouts;
- the screens (`heatbus-display`), drawn into a 4-bit frame (§7.1), with the clock at the top and the date below it on home. Each screen is a list of what it draws (`scene`), and a change is drawn and sent only where the new list differs from the one on the panel. Both cores draw, every other row each (`src/painter.rs`): core 1 into a frame of its own, whose rows core 0 then copies into its frame;
- the glass's appearance, which the coordinator chooses (all provisional, protocol 1.1): the language (`language`: Polish or English), whether the clock and the date show (`clock_show`), how they are written (`time_format`, `date_format`, by default as the language writes them), and the accent colour (`accent`: amber, blue, green, rose, violet). The accent is applied as rows go to the panel (`heatbus_display::palette`), so a new one only resends what is lit;
- readings far off: humidity under 30 % or over 70 %, CO₂ over 1500 ppm, the VOC index over 250 turn the page's figure and dot red. Each screen has its own palette (`screen::tint`), and each of the two frames keeps its own, so a page slides in and out in its colours;
- ADJUST shows the setpoint in effect once the candidate differs from it (owner, 2026-12-11: it did not show what the setpoint was): the setpoint in grey under the figure, struck through as a price tag strikes out the old price (owner: a word, TERAZ, now, read as the room's temperature), and a grey dot just inside the ring at its place, where the fill would not hide it;
- the baseline is never held at the wall: while ADJUST shows it (as the first detent does), the button is grey and does nothing in a week without a change (else it keeps the baseline past the next one), and a tap ends any hold instead of starting one;
- left alone for 3 s (8 s until 2026-12-14, owner: too long; 5 s still a tad; 4 s until 2026-12-15, owner: 3 s), ADJUST and TIMER apply what they were turned to, as a tap would, and DURATION the end shown: someone who turns the ring and walks away gets what they turned to. The first detent only shows the setpoint, so a bump changes nothing; turning back, or a long press, cancels;
- home's ring shows the room's temperature as a large white dot, and the setpoint as a smaller amber one, which shows inside the white one where they meet;
- the condensation guard (§10.5), which the coordinator runs: it writes its floor, the dew point plus the zone's margin, to `condensation_floor` (provisional, protocol 1.1). ADJUST marks the floor across the ring; a candidate below it turns ADJUST red, with "💧 GRZEJE DO 19,5°" (heats to) and "RYZYKO KONDENSACJI" (condensation risk) above the figure. A setpoint below it turns home red: the setpoint dimmed and struck through, and after it what the guard heats to, behind a drop ("17,0°  💧19,5°"), and the mark on the ring. The console's `w` stands in for the coordinator;
- TIMER's end button: ZAKOŃCZ (END NOW) in an outline at the bottom ends the hold, a way a newcomer finds; turning down to KONIEC and the long press still work;
- a change during a hold is a change of the hold: a tap in ADJUST gives the hold the new value and keeps its end, which ADJUST shows at the bottom ("◷ DO 00:37", or KONIEC at the baseline); the button starts DURATION at the hold's end, kept to the second until the ring turns;
- the link: while the coordinator is silent for 10 s (`RoomUnit::link_lost`), a warning sign before the clock on every screen, and BRAK ŁĄCZNOŚCI (no connection) on home where the date goes. The readings carry on. A stand-in coordinator tells the model each second that it was polled;
- motion (`heatbus_display::motion`): within a screen, a changed figure rolls, its new value coming in from below as it rises and from above as it falls, only the changed digits where the rest stays; the ring's moving end (ADJUST's fill, home's dot, a reading's dot) glides. Rolls take 180 ms and glides 220 ms, easing out;
- transitions (`heatbus_display::transition`): pages slide sideways through a round window inside the ring, from the right for the next page, while the ring, the clock and the page dots stay and fade to the new page's (280 ms); the other screens fade into each other (200 ms). The new screen is drawn whole into a second frame, and each frame sent meanwhile is composed of the two as it goes out, so it costs only its sending;
- the fade (`heatbus_display::fade`): the panel lights up over 0.2 s as the screen wakes, and dims over 0.5 s before it goes dark.

What stands in for what the board lacks:

| Missing | Stand-in |
|---|---|
| The sensors not wired | Each sensor wired to the board's I²C measures (see the wiring below). The others read not available on the 1.75" board, which has a link, so its coordinator sees them missing; on the 1.43" board, or after the console's `s` on either, they are simulated as the full variant's (§7.5): the room 21.0 °C at start, humidity 45 %, CO₂ 840 ppm, VOC 102, NOx 1, 1013 hPa, and the console moves the room and CO₂. |
| The bus, on the 1.43" board | None (the 1.75" board has the link). The console's `h` writes `override_duration`, and `k` the wall's range, `wall_min` and `wall_max`, through the model, as Home Assistant would over Modbus; `@YYYYMMDDHHMMSS` and the appearance keys write `local_time` and the appearance registers as the coordinator would. `ui_console.py` sends the PC's date and time, to the second, when it starts and as every hour starts. |
| The coordinator, on the 1.43" board | A stand-in in the firmware that "polls" once a second (`RoomUnit::heard`); `c` silences it, and again starts it. |

The glass taps (a press, or the hold button where ADJUST shows it, in the bottom quarter; the finger may slide up to 40 px), holds still for 2 s (a long press), and swipes across (a page: right to left for the next one). The words on it are Polish by default; `g` switches to English.

With the spec's defaults, a tap in ADJUST keeps the change for good (during a hold, it changes the hold), and the button, "◷ NA STAŁE", leads to DURATION, which starts at a full hour about 2 h away. `h` makes a change go back after 2 h, as a child's room might have it, with no hold button then; `k` narrows what the ring can set to 18 to 22 °C.

## The 1.75" board

Its free pins are on its 8-pin 2.54 mm header and in its microSD slot (H2 and SD1 on Waveshare's schematic, whose labels give the header's order below; the wiki gives the GPIOs' functions but not that order). Three of the header's share lines with the board's chips, so the inputs go there and nothing drives a line a chip can pull low; the firmware switches the AXP2101's and the RTC's interrupts off at start, and makes sure the IMU's interrupt pins are high-impedance, as they are from reset (`board::quiet`).

The link takes two of the header's five GPIOs and the sensors two more, GPIO28 and GPIO29 as I²C0's SDA and SCL. The ring goes in the microSD slot, whose four lines nothing else uses, through a breakout shaped as a card with 2.54 mm pins (a "microSD sniffer"), its own card socket empty (30.12.2026; until then the ring or the sensors were on the header, whichever was wired):

| Card's line | GPIO | Bench use |
|---|---|---|
| CLK | 18 | the ring, the EC11's A |
| VSS (GND) | — | the ring's common pin |
| DAT0 | 20 | the ring, the EC11's B |
| CMD, DAT3 | 19, 21 | — |
| VDD (3V3) | — | nothing: keep it from touching its neighbours |

The board pulls each of the four up with 10 kΩ, so the ring needs no resistors, and with nothing in the slot it never turns. DAT1 and DAT2 are not connected. An RS-485 direction pin would find room too, on a spare one (not tried).

| Header pin | Signal | Bench use |
|---|---|---|
| 1 | VBUS (5 V while USB is plugged in) | — |
| 2 | GND | the sensors' and the link's ground |
| 3 | 3V3 | the sensors' supply |
| 4 | GPIO26 (TXD1) | the link to the coordinator: to its RX (K1's GP17, port 2) |
| 5 | GPIO25 (RXD1) | the link to the coordinator: from its TX (K1's GP16) |
| 6 | GPIO27, the RTC's interrupt | — |
| 7 | Adjust, then tap the button, or `t`, and turn | DURATION: the value and its fill of the ring dim, and under it, bright, until when: at 21:47 "DO 00:00". A detent each: the full hours to 09:00, then 12:00, 18:00, midnight and 06:00 with their weekday ("DO ND 12:00"), past a week days ("DO 3 STY"), a month at most; back past the first hour, NA STAŁE. "POTEM 20,0°" under it is what follows. A tap starts the hold, and home shows the same two lines under the setpoint, reading on from it ("18,0°, until 06:00, then 20,0°"); without a clock (`--no-clock`), "NA 8h". Untouched for 3 s, it holds until the end shown. No "would store": a hold is not kept over a restart. |
| 8 | Tap on home during a hold | TIMER: the same picture with the hold's end. Turning moves it, down to KONIEC; a tap applies it, KONIEC ends the hold; so does waiting 3 s after turning. ZAKOŃCZ at the bottom, or `t`, ends the hold however it was turned. Untouched, or a tap before turning, changes nothing. |

The board's own I²C is not on the header. The sensors on the header (3V3 and GND from pins 3 and 2) run at 100 kHz, as on the Pico 2 room unit, with the board's pull-up on GPIO29, the chip's own, and the breakouts'. Each I²C bus is cleared before its first use (`heatbus_rp::i2c`): a sensor that a reset caught in a read holds SDA low until clocked free. The touch controller is a CST9217 (0x5a), whose axes the driver turns to the panel's. On the bench (17.12.2026) the board was found, its chips' interrupts went off, touch tapped and swiped through the pages, and the ring set the temperature; a whole screen drew in 10.2 ms and was sent in 21 ms, as on the 1.43" board.

**The link** (`heatbus_rp::room_unit`): on this board the firmware is a Modbus RTU slave on UART1, 9600 8N1, unit 1, wired as plain UART to the coordinator beside it, with no transceivers and their grounds joined: the Pico 2 room unit's own code, which answers from the model and the `update` block, takes `cmd` reboot and the line's speed, and saves the settings between the coordinator's cycles. With a link there is no stand-in coordinator, so the glass warns once the real one has been silent for 10 s. The unit reports `board` = `amoled_175`, and the coordinator sends it the AMOLED image of its release, never the Pico 2 unit's (`firmware/coordinator/README.md`, "A release"); USB is needed only to put it on the partition table, or for a build outside a release. The coordinator finds it on its port 2 by itself while it has heard a parent within 5 minutes (§4.9; for K1 the PC on its upstream port counts), or set the mode from the PC: `heatbus-modbus-cli -d PATH write port_2_mode=room_unit`.

## Sensors: wiring

On the 1.75" board the sensors go on the header (above). On the 1.43" board they go on the board's I²C1, the bus the touch controller, the IMU and the RTC are on, as below. At start-up the firmware looks for each sensor, four times a second apart, and logs which it found. A sensor that is not wired keeps its simulated readings, so any subset works, one sensor at a time too.

| Sensor | Breakout | Address | Supply | Measures |
|---|---|---|---|---|
| SHT45 | Adafruit | 0x44 | 3V3 | temperature, humidity, every second |
| BMP390 | Waveshare | 0x77 or 0x76 (the firmware tries both) | 3V3 | pressure, every second |
| APDS-9960 | Adafruit | 0x39 | 3V3 | light, every second (the log only; the glass does not show it) |
| SGP41 | Adafruit | 0x59 | 3V3 | VOC and NOx, every second |
| SCD41 | M5Stack U104 | 0x62 | 3V3 (its input says 5 V) | CO₂, every 30 s (§11.2) |

The board's own devices are at 0x38 (touch), 0x51 (RTC) and 0x6b (IMU), so nothing clashes.

Where the bus comes out, from Waveshare's schematic:

| Connector | Pins |
|---|---|
| J8, SH1.0 4 pins | 1 SCL, 2 SDA, 3 3V3, 4 GND |
| J10, SH1.0 4 pins | RXD (GPIO1), TXD (GPIO0), 3V3, GND: the ring |
| J3, 2×7, 1.27 mm | 1 3V3, 3 SCL, 5 SDA, 7 GND (13 is 3V3 too) |
| J1, 2×7, 1.27 mm | 4 VBUS (5 V from USB), 6 GND |

**J8 is the way in:** an SH1.0 4-pin connector (Waveshare: "UART and I2C SH1.0 4PIN"), the size of STEMMA QT and Qwiic, and the board comes with two SH1.0 4-pin cables. Along the connector the order is GND, 3V3, SDA, SCL, as on STEMMA QT, but the schematic numbers it from the other end, so whether a cable lands the right way round depends on the cable. **Find the wires by measuring, not by number or colour.** With the cable in J8, the board on USB and nothing at the far end:

- GND is the end wire against which the other three all read +3.3 V.
- The wire beside it is 3V3, then SDA, then SCL.
- To be sure of 3V3, load it with 10 kΩ to GND: it stays at 3.3 V, where SDA or SCL would drop to about 1.5–2 V.

Swapping SDA and SCL harms nothing; the sensors just do not answer. Do not plug a cable from J8 straight into a breakout's STEMMA QT socket until those measurements show that it lands the right way round. To reach a breadboard, use a cable whose far end is 2.54 mm (female: male jumpers into it), or cut an SH1.0 cable in half and solder each wire to a male jumper wire, with nothing connected to either.

J3's and J1's sockets are 1.27 mm, and 2.54 mm jumper pins do not fit. Do not force them: they spread the contacts. A jumper wire with its pin cut off and its end tinned goes in, but it falls out easily (tried on the bench), and a loose wire 1.27 mm from its neighbours can short them. Nothing here needs those sockets.

On a breadboard:

1. From the board: 3V3 and GND to the two power rails, SDA and SCL to a row each.
2. Each Adafruit breakout: VIN to 3V3, GND to GND, SDA to SDA, SCL to SCL. Leave 3Vo and INT open.
3. The BMP390 (Waveshare): supply to 3V3, GND, SDA and SCL by its silkscreen. If it has a CS pin, tie it to 3V3: CS high keeps the chip in I²C mode. Its address pin (SDO or ADDR) may stay open or go to GND.
4. The SCD41 (M5Stack U104), with its Grove → 2.54 mm cable (black GND, red "5V", yellow SDA, white SCL; the unit's silkscreen decides): red to **3V3**, like the others. The unit's 5 V input only feeds its own 3.3 V regulator (M5Stack: "Integrated 5V -> 3.3V LDO"), which passes a little under 3.3 V on, inside the SCD41's 2.4–5.5 V; so its bus can never rise above 3.3 V. On the bench it runs this way (2026-12-10).

The bus: the board pulls SDA and SCL up with 10 kΩ, and each breakout adds its own pull-ups (10 kΩ on Adafruit's). With all five the bus sees about 2 kΩ or a little less, within I²C's 3 mA at 3.3 V and fine at 400 kHz. Keep the whole bus short, under about 30 cm of wire.

Where things go: the SHT45 away from the board and from the SCD41, both of which warm the air around them; the APDS-9960 facing the room, uncovered.

What to expect: the log's bus scan at start lists every address that answers, the sensors as "not on the board". Within about 4 s comes a line per sensor, "found" or "not found", then every 10 s a line with every measurement ("n/a" where there is none), and one with what each of the three thermometers reads, raw, which the room's is judged by (`docs/notes/room-unit.md`). The glass shows the SHT45's and BMP390's readings within a second, the CO₂ after the first 30 s measurement, and the VOC and NOx indices after about a minute: 10 s of the SGP41 conditioning its NOx heater, then 45 s in which Sensirion's algorithm gives nothing. The VOC index starts low and settles to 100 within minutes; it then learns the room over hours, so its first day says little.

## The ring: wiring

On the 1.75" board the EC11 goes in the microSD slot (above). On the 1.43" board it goes on J10, the board's UART connector, with the box's second SH1.0 cable; find its wires by measuring, as for J8. Its two signal pins are read as plain inputs, as nothing on this board uses the UART.

| EC11 pin | To |
|---|---|
| C, the middle of the three | GND |
| A, B, the outer two | RXD (GPIO1) and TXD (GPIO0), A on RXD on the bench |
| the switch's two pins | nothing: the ring has no press |

A 10 kΩ resistor from each of A and B to 3V3 makes the contacts' edges cleaner than the chip's own pull-ups alone. The decoder ignores contact bounce, so no capacitors are needed. Which contact leads clockwise is the part's: the bench's leads with B, so the firmware hands B's pin, GPIO0 or GPIO20, to the decoder as its A (`src/main.rs`); for a part that turns the other way, swap its two wires. The log's start shows both contacts at rest ("A true B true", open).

## Flash, watch the log, drive it

Flashing and the log work as for the display bench (see its README: picotool over USB, `-f` after the file name), with the image going into partition A of the partition table. **Put the board on the partition table** once (on the bench's 1.75" board, 18.12.2026); the settings in the NVM area, past the partitions, stay. No button is needed while a heatbus firmware runs, as `-f` reboots it into the boot ROM; the table's write destroys the image at the flash's start, so the board then waits in the boot ROM for the rest:

```sh
cd firmware
S=/tmp/heatbus; mkdir -p $S; T=target/thumbv8m.main-none-eabihf/release
cargo build --release -p heatbus-room-unit-amoled
picotool partition create partition-table.json $S/pt.bin
head -c 4096 /dev/zero | tr '\0' '\377' > $S/ff4k.bin     # the table's slot 1, kept erased
rust-objcopy -O binary $T/heatbus-room-unit-amoled $S/amoled.bin
picotool load --ignore-partitions $S/pt.bin -t bin -o 0x10000000 -f
picotool load --ignore-partitions $S/ff4k.bin -t bin -o 0x10001000
picotool load --ignore-partitions $S/amoled.bin -t bin -o 0x10002000 -v   # partition A
picotool reboot     # the log: "running from partition 0; images go to partition 1"
```

From then on, a new build goes into partition A:

```sh
picotool load -p 0 -v -x target/thumbv8m.main-none-eabihf/release/heatbus-room-unit-amoled -t elf -f
```

`picotool info -f` reboots the board to read it. Each reboot by picotool goes through the boot ROM and the watchdog, which the firmware forgets as a crash where its own USB interface takes the request; a reboot from the boot ROM's own USB mode counts one, and the next start's count then begins again at 1, so reflashing never leads to safe mode.

The console needs a program that both writes keys and reads the log, because `defmt-print` opens the port exclusively; `tools/bench/ui_console.py` copies the log to `defmt-print` on stdin and sends what you type:

```sh
python3 ../tools/bench/ui_console.py /dev/serial/by-id/usb-heatbus_heatbus_room_unit_*-if00 \
    | defmt-print -e target/thumbv8m.main-none-eabihf/release/heatbus-room-unit-amoled stdin
```

| Key | Meaning |
|---|---|
| `+` or `.` | one detent warmer (in DURATION and TIMER, longer) |
| `-` or `,` | one detent cooler (shorter) |
| `p` or space | a press (a tap) |
| `t` | a tap on the button at the bottom (ADJUST's "◷ NA STAŁE", TIMER's ZAKOŃCZ) |
| `l` | a long press |
| `>`, `<` | a swipe to the next page, the page before |
| `s` | simulated readings for the sensors not wired, or not available (the 1.75" board starts with none, the 1.43" with them) |
| `]`, `[` | the simulated room 0.1 °C warmer, cooler |
| `}`, `{` | the simulated CO₂ 100 ppm higher, lower |
| `h` | a change goes back after 2 h, or stays: writes `override_duration` |
| `k` | the wall's range 18 to 22 °C, or the room's limits: writes `wall_min` and `wall_max` |
| `@YYYYMMDDHHMMSS` | the date and time, to the second: writes `local_time` (the script sends it at start and every hour; `--no-clock` does not) |
| `g` | the next language (Polish, English): writes `language` |
| `d` | date and time, time only, neither: writes `clock_show` |
| `f` | the next date format: writes `date_format` |
| `y` | the next time format (the language's, 24 h, 12 h): writes `time_format` |
| `a` | the next accent colour: writes `accent` |
| `c` | the stand-in coordinator stops polling, or starts again |
| `w` | the condensation guard's floor: none, 18,5 °C, 21,5 °C: writes `condensation_floor` |

For a repeatable run, give the keys with their times instead: `ui_console.py PORT --seconds 12 1:p 2:++ 4:p`.

The log names each input and each change of screen and setpoint, and sums up each run of frames: a change, or a motion until it settles. It gives the pixels sent by all of them, the longest drawing of one frame, and the longest frame with its sending:

```text
INFO  key: Input(Rotate(1))
INFO  screen Adjust { candidate: DeciCelsius(205), limit: None }
INFO  frames: 13, 141388 px sent, longest drawn in 6185 us, with sending 7691 us
```

Every 10 s, beside the sensors' summary, the die's temperature and how often core 0 woke:

```text
INFO  die: 26.31 °C, core 0 woke 152 times in 10 s
```

## Checks

| # | Do | Expect |
|---|---|---|
| 1 | Start | The panel stays dark: IDLE. |
| 2 | Tap, or `p` | The panel fades in on DISPLAY's home page: the PC's time small at the top; the room, 21,0°, large in white; the setpoint, 20,0°, in amber below; an amber dot on the ring at the setpoint, the ring running clockwise over the top from 5 °C at the lower left to 30 °C at the lower right; five dots at the bottom, the first bright. After 10 s it fades out. |
| 3 | Swipe right to left across the middle, or `>` | The pages in turn: WILGOTNOŚĆ 45%, CO₂ 840 ppm, POWIETRZE 102 with NOx 1, CIŚNIENIE 1013 hPa, then home again; the ring is each reading's gauge, a brighter band where it is comfortable, a white dot at the value. Left to right, or `<`, goes back. `}` moves the CO₂ dot along. |
| 4 | On any page, turn the ring, or `+` and `-` | The first detent opens ADJUST at the setpoint as it is, 20,0°, in large amber figures, the ring filled to it, the button at the bottom, "◷ NA STAŁE", grey. Each detent after it moves 0,5 °C, and the button is amber. At 30,0 and 5,0 MAKS or MIN, small inside that end of the ring. |
| 5 | Tap above the button, or `p` | The value becomes the setpoint for good, back to home; 2 s later the log says "settings saved". |
| 6 | `+` three times, then wait 3 s; then `+` once and wait | Back to home with 21,0° applied, as a tap would have (for good, or held after `h`, or the running hold's value until its end). The first detent alone only showed the setpoint: waiting then changes nothing. |
| 7 | Adjust, then tap the clock, or `t`, and turn | DURATION: the value small at the top, 2h large, steps of 30 min from 30 min to 12h. Below the length, when the hold would end by the clock and what returns then: at 21:47, 8h shows "◷ DO 05:47" and, dimmer, "POTEM 20,0°". A tap starts the hold, and home shows the same two lines under the setpoint, reading on from it ("18,0°, until 05:47, then 20,0°"); without a clock (`--no-clock`), the time left, "◷ 8h", and "POTEM 20,0°". Untouched for 4 s, it holds for the length shown. No "would store": a hold is not kept over a restart. |
| 8 | Tap on home | TIMER: the hold's time left, counting down, and below it the same end time. Turning changes the time left and the end time with it, down to KONIEC; a tap applies it, KONIEC ends the hold; so does waiting 4 s after turning. ZAKOŃCZ at the bottom, or `t`, ends the hold however it was turned. Untouched, or a tap before turning, changes nothing. |
| 9 | `h`, then adjust | "◷ DO" and the time 2 h from now at the bottom, without an outline: a tap holds until then, wherever on the glass. On home a tap opens TIMER, which turns only to KONIEC and back. |
| 10 | `k`, then adjust | The ring runs from 18,0 at its start to 22,0 at its end, with MIN and MAKS there. `k` again: from 5,0 to 30,0. |
| 11 | Hold a finger still for 2 s, or `l` | A running hold ends; the setpoint goes back to the baseline. |
| 12 | Watch the clock; type `@2359` | It turns over with the PC's minute; `@2359` sets 23:59, and a minute later it shows 00:00. |
| 13 | Look | Edges smooth, no pixels left over from the screen before, text readable at arm's length, the fades smooth. |
| 14 | Turn slowly in ADJUST, then quickly; `]` on home; turn in DURATION | Each detent rolls the changed digits up (warmer) or down (cooler), and the fill glides after; a quick turn keeps up without jumps in the ring. The room's figure rolls when it changes; the end rolls, into KONIEC and NA STAŁE as a whole. No tearing, nothing left behind. |
| 15 | Swipe both ways through the pages; turn from home; tap to confirm; the clock | The page slides out and the next one in, in the swipe's direction, clipped to a disc inside the ring; the ring's band and dot and the page dots fade across, the clock stays. Home → ADJUST, ADJUST → DURATION and back home fade; the ring's track and the clock stay still, and a turn during the fade already rolls. Nothing left behind when a swipe comes mid-slide. |
| 16 | Look at home; `f` seven times; `y` twice | Under the clock, the date: CZ 10 GRU on Thursday 10 December 2026. `f` steps through CZ 10.12, 10.12, 10.12.2026, 2026-12-10, CZ GRU 10 and back; `y` through 24 h and 12 h ("9:47 PM"), the hold's end time with it. |
| 17 | `d` three times | Time only (no date); neither (nothing at the top); both again. |
| 18 | `g`, then pages, ADJUST, the clock, TIMER; `g` again | Everything in English: THU 10 DEC, HUMIDITY, FOR GOOD, UNTIL, END, MAX, decimal points; then Polish again. |
| 19 | `a` five times | The accent goes blue, green, rose, violet and back to amber at once, on every amber thing (setpoint, ring dot, ADJUST); white stays white. |
| 20 | `c`, wait 10 s; `c` again | A warning sign before the clock, and BRAK ŁĄCZNOŚCI in amber where the date was; the readings carry on. With `c` again, gone within a second. |
| 21 | From home without a hold, `+` once; then `t`; then `p` | ADJUST at 20,0°, the baseline: the button grey (after `h`, nothing at the bottom). `t` does nothing; `p` goes home with no hold. `+` once more: 20,5°, the button amber, and `t` opens DURATION. |
| 22 | On the CO₂ page, `}` eight times; `{`; `}`; swipe both ways | Over 1500 ppm the figure and the ring's dot turn red, under it white again; the red page slides in and out in its own colours, the next page in its own. |
| 23 | Start a hold (`+` three times, `t`, `p`); later `+` twice and `p` | ADJUST shows the end a tap keeps in the button, "◷ DO 00:00"; the tap changes the hold's value and home shows the same end. Turned back to 20,0°, KONIEC at the bottom, and a tap ends the hold. During a hold `t` opens DURATION at its end; a tap keeps it, a detent steps to the stops either side. |
| 24 | On home, `[` and `]` a few times; turn the setpoint to the room's temperature | A large white dot on the ring at the room's temperature moves with it, 0,1 °C a step; the setpoint's amber dot is smaller, and where the two meet it shows inside the white one. |
| 25 | Setpoint 20,0: `w` (floor 18,5), turn the ring down past it and up again; `w` (21,5) on home; `w` (none); then `w` twice and `c` | ADJUST marks 18,5 across the ring; below it ADJUST turns red, with "💧 GRZEJE DO 18,5°" and "RYZYKO KONDENSACJI" above the figure, and back above it amber again. At 21,5 home turns red: "20,0°  💧21,5°", the 20,0° dimmed and struck through, and the mark on the ring; with no floor, home is as before. With the coordinator silent the warning goes. |
| 26 | Wire one or more sensors (above); start | The log lists each sensor found and each not found. Their pages carry what they measure: humidity at once, CO₂ after about 30 s, POWIETRZE after about a minute ("--" until then). The pages of sensors not wired keep their simulated values. |
| 27 | Breathe on the SHT45; then on the SCD41 | The room's temperature and humidity rise within seconds, on home and WILGOTNOŚĆ; the CO₂ rises at its next measurement, and a long breath can take it over 1500 ppm, in red. `[`, `]`, `{` and `}` say in the log that the sensor measures and change nothing on the glass. |
| 28 | Cover the APDS-9960; then shine a torch on it | The log's light falls to a few lux, then rises. |
| 29 | Pull one sensor's SDA wire while it runs; put it back | "failed" in the log, and its page shows "--": a failing sensor's values are hidden. Back, "works again" and its values return. Another sensor carries on meanwhile. |
| 30 | Wait for the screen to go dark; turn the ring one click either way; wait | ADJUST fades in at the setpoint as it is; nothing changes. Left alone, back to home after 4 s and dark 10 s later, nothing saved. |
| 31 | In the dark, turn one click, then three clockwise, and tap | ADJUST at the setpoint, then 1,5 °C warmer, a step a click; the tap applies it. A tap in the dark wakes to home instead. |
| 32 | Turn quickly, a full turn each way | 20 steps a turn, none lost or doubled; clockwise is warmer. |
| 33 | From home, turn the ring one click, then two more; then back two; during a hold, the same | The first click: ADJUST at the setpoint, nothing more. Off it: 20,0° in grey under the figure, struck through, and a grey dot just inside the ring at 20,0; back at it, both gone. During a hold, the hold's value. |
| 34 | Leave the board alone, dark, for 10 minutes | A die line every 10 s, core 0 waking about 150 times in each; the sensors' summary every 10 s as well. The die runs about 7 K above the air the SHT45 measures beside it. |

| 35 | Change the setpoint or the language (`g`); restart the board (`picotool reboot -f`, or unplug it) | "settings: record N" at start, and the glass as it was left, before the coordinator writes anything. |
| 36 | Five crashes within 20 minutes (a build that panics a few seconds after start) | Each start counts one more ("resets counted"); after the fifth the panel stays dark, the unit answers its coordinator, which shows SAFE MODE (`heatbus status`). `picotool load -f` still reaches it. |
| 37 | Wire the sensors on the header (pins 3, 2, 7, 8) and the ring in the microSD slot; start; turn the ring | The sensors found as on the 1.43" board, "ring: A true B true at start", and a detent a click, clockwise warmer, while the sensors measure. |
| 38 | Hold I²C1's SDA low (J8's SDA to GND) and start | "I2C1 does not finish a transaction" in the log, no touch, and the unit answers its coordinator: the link does not wait on the bus. |
| 39 | In a room whose week changes, from home swipe left to right (`<`), and on through the levels; on a level's page turn the ring (`+`), wait 3 s; again, and tap; again, and hold still 2 s | Normal's page in white, then each level's in its colour, with its half hours, today's name white and a mark at the time. The first click only shows the value; the wait and the tap set it for good, the long press leaves it, each back on the level's page. Within some 15 s the admin page has the new temperature, "changed at the wall". A room whose week never changes has no such pages. |
| 40 | While a release comes in, wake the glass | "AKTUALIZACJA 12%" where home's date was, counting on; "AKTUALIZACJA GOTOWA" once it is whole. Pages, ADJUST and holds work as ever. A dark glass stays dark. |
| 41 | Keep the glass lit as the unit restarts into the release (or by "Restart" on its page) | The screen fades into "AKTUALIZACJA / RESTART" (or "RESTART"), which stands until the restart. Less than a second later "URUCHAMIANIE", still, then home, smooth from its first frame. Turned or tapped meanwhile, nothing changes. |
| 42 | The same with the glass dark | It lights up and says the same. After a loss of power instead: dark, and "URUCHAMIANIE" only where it is touched within two seconds. |

## Results

**The room unit, 18.12.2026** (the bench's 1.75" board, linked to K2's port 2; release 0.91 on every device): put on the partition table over USB with no button, as above. It ran from partition 0, with partition 1 for images; its first start found no settings and saved the coordinator's writes as record 1 2 s later, and a reflash kept them (35, through picotool). A build panicking 5 s after each start was counted 1 to 5 and then came up in safe mode, answering K2, which showed `[1,2]` in SAFE MODE (36); `picotool load -f` put the normal build back from safe mode, and the count started again at 1. The ring's B still on GPIO29, the header was found to carry the ring; 37 needs the wires moved. Updates over the bus not tried then: no coordinator carried this board's image until release 0.96 (below). Core 0 woke about 330–390 times a second with the link polled, against 15 at rest without it: most likely the reply's wait for the UART to drain, which polls every eighth of a character (`heatbus_rp::rs485::Port::transmit`), not looked into.

From the review, the same day (release 0.92 on every device, 2 min 10 s): the bus comes first in the main loop, and the link takes the bytes a pass left waiting before it judges the line silent, so a long request arriving in chunks is not dropped while a finger moves on the glass (found by reading; a bench check needs a transfer to this unit, which no coordinator sends yet, and a finger). Every step on I²C1 at start gives up after 50 ms a transaction, and a board that does not answer is taken for the 1.75" board, so a chip holding the bus low can no longer keep the unit, in safe mode too, from its link. Check 38 without hands: test builds held GPIO6 (SDA), then GPIO7 (SCL), low from start through the pad's output override (`IO_BANK0` `CTRL`, OUTOVER low, OEOVER on). Both times each step on I²C1 gave up after 50 ms (the transactions hung rather than failed), the board was taken for the 1.75", and the link was up 68 ms after start and answered 126 requests in 25 s, no reset. Only a plain no-acknowledge now counts as the 1.43" board's answer; any other failure tells nothing.

Check 37, the same day (release 0.93): the bench's sensor board (SHT45, BMP390, APDS-9960, SGP41, SCD41) on the header, SDA pin 7, SCL pin 8, 3V3 pin 3, GND pin 2, the ring taken off. The log said "header: the sensors on I2C0" and found all five within 1.3 s of start; in 300 s none failed, the unit answered 1,243 requests with none dropped while the glass took 38 touches, and K2's zone 1 showed the real 23.1 °C in place of the simulated reading. A breath on the SHT45 took it from 30.1 to 45.5 %RH and 23.1 to 23.8 °C within 10 s, back to 30.8 %RH 30 s later. A first try with the sensors' 3V3 and GND swapped, and the board's GND on K1's 3V3, harmed nothing that could be seen: every device answered after it, nothing reset, and all five sensors and the board's own chips work.

From the second review, the same day (release 0.94): the header's probe could take a sensor that a reset caught in a read, holding SDA low, for the ring, and the readings then simulated would have gone to the coordinator as present and healthy. Every room unit's I²C bus is now cleared before its first use, and a unit with a link hands a sensor not wired as not available. On the bench, a test build left the SHT45 in a read by bit-banging, SDA low: without the clear the probe failed, the header was taken for the ring, and the unit read `temp_air` n/a with `sensor_flags` 0x0000; with it, SDA was free after 1 clock and all five sensors were found.

From the third review, the same day (release 0.95): that clear stopped clocking at the first 1 the sensor showed, and its stop's falling clock then brought out the next bit, a 0 holding the bus again; a model of the old sequence leaves the bus held in 769 of 2,304 cases (every byte, every bit). The sequence is now `heatbus_sensors::bus_clear`: where SDA is seen high it sends a start and a stop without letting SCL fall, which resets the slave whatever bit it is on, and it clocks only while SDA is low; its host tests free a model slave at every byte and bit. On the bench a test build left the SHT45 in a real reading at each of its eight data bits: the clear freed it every time, three times without a clock (a 1 showing, 0s after it, the review's second case), and the SHT45 acknowledged its address after each.

**Its first update over the bus, the same day (release 0.96):** the first release carrying this board's image. K2 sent it the 215 KB at 115200 baud, about 25 s, while it sent the Pico 2 unit its own on the other port; the unit booted it on the go and confirmed it, reporting 0.96 with `board` `amoled_175`, its settings and its five sensors' readings kept, no error. With release 0.97 the owner kept a finger moving on the glass from before the release was sent until after the unit confirmed it: the 215 KB took 27 s, against 25 s untouched; one chunk of the two transfers K2 ran at once timed out and was sent again (the log does not say which port; the AMOLED board's header pins have been unreliable before), and the glass answered throughout, but for one lag, probably before the transfer began. So long requests are no longer dropped while touch is in use (the review of `one-room-unit`). The restart into the new image looked rough on the glass (`docs/notes/next.md`, "The room unit's glass").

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

The owner's look at motion and transitions, 2026-12-10: "looks and feels phenomenal"; speed is nice, no tearing anywhere, the round window feels really nice. They are kept as built.

The date, the appearance and the link, 2026-12-10, from the console (checks 16–20 by eye still to do): every key writes its register and each appearance change is logged as stored; `#20270229` is ignored and `#20261231` sets day 9861. The link is lost 10 s after the stand-in's last poll and back with its next. A new accent is one frame: the lit area, about 180,000 px, resent in 11.5 ms without drawing. The warning comes and goes in one frame of 17,568 px, 8–11 ms; the scenes' diff first redrew everything (162,520 px, 42 ms) when an item came or went, and now redraws only between the items alike at either end. A new language rolls the figure's decimal separator: 11 frames of at most 23 ms. The screens of the earlier build are pixel for pixel the same, but for the date on home (`heatbus-screens`, whose views 21–25 show the new variants).

The baseline never held, and readings far off in red, 2026-12-10, from the console (checks 21 and 22 by eye still to do): the first detent opens ADJUST at 20,0°, `t` changes nothing and `p` goes home without a hold; at 20,5° `t` opens DURATION and the hold starts as before. On the CO₂ page, crossing 1500 ppm either way recolours the page with the digits' roll: 13 frames, the first 28 ms as it resends the lit area. Slides to and from the red page take 19 frames of 11.2 ms, as with one palette: composing tells bytes alike in both pictures but not in colour from those it may copy straight through.

A change during a hold, and the stopwatch, 2026-12-10, from the console (check 23 by eye still to do): with the spec's default (for good), a 2 h hold of 21,0° turned to 21,5° and tapped stays a hold with its 120 min ("setpoint 215, hold 120 min"), and nothing is stored; the stopwatch during the hold opens DURATION at the time left (`span: None`), and its tap changes nothing; turned back to 20,0° and tapped, the hold ends. The owner had seen the old behaviour: the tap applied the zone's default, so the value became the baseline and the hold vanished. ADJUST now draws in 31 ms (the outlined word took 33–37); a detent that turns the stopwatch amber or grey is 13 frames of at most 8.4 ms, 10.1 ms with sending.

The clock, 2026-12-10 (owner: a clock rather than a stopwatch, a small one before home's hold line, and a border round the button): the button is a clock in a round amber border with padding, grey at the baseline; home's "00:37 → 20,0°" and ADJUST's during a hold have a small clock before them, as tall as the digits, centred with them and fitted within the line's width (`heatbus-screens` views 03, 10, 11, 24). From the console: ADJUST draws in 32–35 ms, a detent is 12–13 frames of at most 14 ms (18 ms with sending).

A turn left alone, 2026-12-10, from the console (checks 6 and 8): three detents and 8 s untouched apply 21,0° for good ("would store"), as a tap would; the first detent alone and 8 s change nothing; four detents down apply 19,5°. During a 2 h hold, TIMER turned to 2h30 and left alone applies 150 min, and turned to KONIEC and left alone ends the hold.

Which temperature is which, 2026-12-10 (owner: three temperatures during a hold do not say what happens; and the button without its border, as large as it was with it): during a hold, home's setpoint is followed by two lines that read on from it, "◷ DO 00:37" (until) and, dimmer, "POTEM 20,0°" (then), in English "UNTIL 12:37 AM" and "THEN 20.0°"; ADJUST during a hold, DURATION and TIMER show the same two lines. The setpoint sits 14 px higher to make room. The hold button is a plain clock, 68 px across, the size the border was. Home during a hold with the coordinator silent draws 17 elements, so a scene now holds 20 (it held 16, and a 17th, a page dot, would have been lost).

TIMER's end button, 2026-12-10 (owner: ending a hold by turning to the end, or by the long press, is not intuitive): ZAKOŃCZ in an amber outline in the ring's gap; TIMER's value, length and lines move up to make room (the length 100 px tall), and the zone where a tap is the button starts at 350 px instead of 340, so a tap on TIMER's lines stays a press. ADJUST's clock moves down 4 px with it.

The condensation guard on the glass, 2026-12-10 (owner: a warning that the setpoint is below the dew point, and the protection temperature; the coordinator decides, with a switch and a margin per zone; words only on ADJUST, an icon on home, a mark on the ring): from the console, `w` and the ring, check 25 behaves as described. Crossing the floor costs one slower frame, 36 ms drawn and 47 ms with sending, as the screen turns red and its lines change; the other detents took at most 22 ms to draw. The look: `heatbus-screens` views 27. Then (owner: home showed the setpoint that will not hold, but not what the room will be) home's line became the setpoint dimmed, then the floor behind a drop; and (owner: nothing said the setpoint is ignored) the setpoint is struck through.

The room on home's ring, 2026-12-10 (owner: the ring showed only the setpoint; a bigger and a smaller dot so that both show where they overlap, the room's white one the larger, as it matters more, with the setpoint's on top): the room's dot is white, 11 px, and the setpoint's amber, 5 px (it was 9). The frame keeps the brighter of two values, and the full accent counts as bright as full white, so the room's dot is a step below full white (`screen::ROOM_DOT`, white 7 of 8), which the eye does not tell apart, and the setpoint's full amber wins inside it. A room change redraws with the digits' roll: 12 frames of at most 18 ms.

Transitions, 2026-12-10, from the console (check 15 by eye still to do): every frame of a slide or a fade takes 11 ms, the time to send about 436 × 418 pixels, so both run at the 16 ms pacing, 60 fps: a slide 19 frames, a fade 14. The transition's clock starts once the new screen is drawn, or its first frame would skip a third of a slide. The first composition took 24 ms a frame for slides and 18 ms for fades; copying bytes that are alike in both pictures straight through, and composing the slide's window as three runs, made both as cheap as plain sending. Drawing the new screen before the first frame takes 23–36 ms. The two frames take 212 KiB of RAM, in `.bss`: a frame's default clip is now all zeros, so the frames no longer sit in `.data`, which had cost 106 KiB of flash each and their copying at start-up.

The sensors, 2026-12-10, the first run (checks 26 and 27 in part): all five on a breadboard, the bus from J8 through the board's SH1.0 cable, the SCD41 on 3V3. Each was found at the first probe, 1.3 s after start, and over 5.5 minutes none failed; touch kept working on the shared bus, taps and swipes through all five pages, each showing what its sensor measures. Temperature 23.6–24.0 °C; humidity 37–45 %, 71 % after a breath; pressure 964.4–964.7 hPa; light 14 lx, then about 207 lx, then 0 lx from the second minute on (the room light switched on and off). The CO₂ read 2080–3000 ppm, moving by a few hundred ppm between its 30 s readings with someone at the board, and its page red, over 1500. With the window and door open it fell to about 1250 ppm and stayed there while someone sat at the board; once they left the room, it fell 150 ppm in two minutes, then on to 674 ppm 11 minutes later, as the room cooled from 23.1 to 21.0 °C. So the sensor follows the room; whether it reads true is for the side-by-side check against a reference (B9) and its self-calibration over days. Light 0 lx was the room light switched off. Without a hand nearby, the VOC index sat at 87–103; with one, it reached 157. The first CO₂ came at once after the restart, probably the measurement the sensor, which stays powered, still held; the first new one came about 40 s after start. The VOC index started at 1 after 50 s and reached about 100 within 5 minutes, as Sensirion's algorithm starts; the NOx index stayed at 1.

The ring, 2026-12-11 (owner, by hand): the bench's EC11 on J10 gives one detent a click, 20 to the turn, every click registered when turned slowly; it closes B first clockwise, so the first build turned the wrong way, and the decoder now takes GPIO0 as its A. With the ring a turn from the dark took three clicks before the first change (waking, showing the setpoint, then changing); at the owner's suggestion a turn now wakes straight into ADJUST, and a tap wakes to home. The drag round the edge of the glass is gone, and with it the swipes that read as the ring.

The ring in its own interrupt, 2026-12-11 (check 32): turned quickly, the first build lost clicks. Its log showed why: 180 of 1,350 readings found both contacts changed since the last, so a reading had been missed, because the reader ran in thread mode beside frames that take up to 36 ms to draw. The reader now runs on its own executor in SWI_IRQ_0, at priority 2, above thread mode and below the drivers, and waits for each contact to leave the level it last read, so a change just before it waits is not missed either. Quick full turns then counted 20, 20, 20 and 20 detents, and twice 21 (a click past the mark), each detent reported on its own; the owner: "knob works perfectly now". Over 3 minutes of hard use after that (1,162 detents, 66 touch gestures, 3,283 frames), the sensors' summary came every 10.0 s and no sensor failed. Frames: a new screen's first frame, drawn whole, takes 28–36 ms (48 ms with sending), as before; while the figures roll in a quick turn, frames take up to 24 ms with sending, so a quick turn runs at about 40–60 fps instead of 60. Motion is timed by the clock, not by frames, so it keeps its speed; the reader's interrupt costs microseconds a click and is not the cause.

Faster drawing, 2026-12-11 (owner: make it faster). A profile on the board (the program counter sampled at 10 kHz) put most of a frame in the shapes' coverage: a 64-bit division and a square root for every pixel. A shape now finds a pixel's coverage among 16 thresholds per edge, worked out once per shape, in 32-bit maths: a whole screen takes 13.3 ms to draw (home), 14.9 ms (humidity) and 17.2 ms (ADJUST), from 21.4, 23.9 and 27.2 ms. Then the second core, which did nothing: embassy runs one executor per core and never moves a task between them. Core 1 now draws the odd rows of every change while core 0 draws the even rows, into a frame of its own (106 KiB more RAM; 354 KiB of the 512 KiB are taken before the stack), and core 0 copies its rows in, 0.5 ms for the whole panel. The frames start on a word for that: copied a byte at a time, two frames 2 bytes apart took 1.5 ms. Halves, left and right, were tried first, but they are uneven: ADJUST's left took 12.1 ms and its right 9.4 ms. A whole screen now takes 8.6, 9.9 and 10.9 ms. Each core takes 11 % longer for its rows than it does alone, as both fetch the same shapes' code and data at once. Over the scripted turns and swipes (14 runs of detents and 11 transitions, 396 frames), the longest frame took 12.0 ms to draw, against 24.6 ms before. Every frame fit within the 16.7 ms of 60 fps with sending, at most 13.4 ms, except the first after waking: 22 ms, sent while the panel is still dark. A transition's new screen took 10.4 ms on average and 12.3 ms at most, against 26.7 and 36.6 ms. The screens are pixel for pixel those of the previous build (`heatbus-screens`). Two things that were tried were left out because they gained little: running the code from RAM rather than through the flash cache (8 % on a new screen, nothing on motion), and `opt-level = 3` (nothing).

Core 1 runs no executor, because embassy's thread executor never sleeps on the RP2350. embassy-rp sets ACTLR.EXTEXCLALL, which routes exclusive accesses through the global monitor, as atomics between the cores need. Every pass of the executor's loop takes its run queue with an atomic swap, and that sets the core's own event, so the `wfe` after it returns at once. On the board, a loop with an atomic per pass woke 15 million times a second, and the spinning core slowed the other's drawing by 8 %. Core 1 waits in a loop of plain loads and `wfe`, which wakes only on core 0's events (`src/painter.rs`). Core 0's executor spun in the same way whenever it was idle, until it was replaced (below).

The setpoint in effect on ADJUST, 2026-12-11 (owner: ADJUST did not show what the setpoint was; check 33). Once the candidate differs from the setpoint, "TERAZ 20,0°" (now) shows in grey under the figure, and a grey dot just inside the ring where the setpoint lies: on the ring the fill would hide it, as the frame keeps the brighter of two values, and grey says it is a reference, not something to set (`heatbus-screens` views 10–13, 24, 25, 27). The line coming and going first cost frames. The scenes' diff redrew everything between the items alike at either end, so the ring's gliding fill and the hold button were redrawn whole; it now places the items that came or went where the least is redrawn, in one pass. `Changes` kept 4 rectangles apart, and returning to the setpoint in a quick turn changes 5 things, so the line was joined to the figure; it keeps 6 now. And every changed rectangle drew the whole scene clipped to it, building each glyph's strokes and their edges even outside the clip, about 0.8 ms a rectangle; a shape's box is now tested against the clip before it is built, and a rectangle draws only the items whose bounds meet it. Over the scripted turns and swipes, the longest frame took 10.0 ms to draw, and every frame fit within the 16.7 ms of 60 fps with sending, except the first after waking (20 ms), sent while the panel is still dark. The screens at rest are pixel for pixel those of the previous build, but for ADJUST's new line and dot.

Core 0 sleeps, 2026-12-11 (owner: the spinning core is unnecessary power, and heat that may bias the air's reading; check 34). Every firmware now runs `heatbus_rp::executor`: embassy's raw executor polled in thread mode, sleeping with `wfi` until its pender's interrupt marks it woken. At rest, core 0 wakes about 15 times a second, against 15 million before. The sensors' summary still comes every 10.0 s, and the die line every 10 s. The die's temperature, against the air the SHT45 measured on the breadboard beside the board, averaged over the last 2 minutes of each run, in one sitting:

| Build | Run | Die | Air | Die above air |
|---|---|---|---|---|
| sleeping | 5 min | 26.39 °C | 19.88 °C | 6.5 K |
| spinning | 10 min | 27.30 °C | 20.04 °C | 7.3 K |
| sleeping | 10 min | 27.05 °C | 20.22 °C | 6.8 K |

So the spinning core cost about 0.5 K at the die. The rest is the board's other heat (the panel and its supply, the regulator, USB) and the sensor's own error, a few degrees from part to part. What the chip draws is for the INA226 to measure.

The first tries failed. The executor's first interrupt was `SWI_IRQ_5`, which rp-pac puts on line 52, but the RP2350's lines run from 0 to 51. Its enable bit read back 0, so the executor was never polled. As an interrupt executor that held every task, it hung the board before USB came up, so the night's sensor log was lost. With `wfe`, it stopped after the first poll. With `wfi`, it ran only when some other interrupt came. On `SWI_IRQ_4`, all three work.

Core 0 now waits for core 1's rows with `wfe` inside the drawing task (`src/painter.rs`), and core 1 sends an event once they are back: a waker run on core 1 would pend an interrupt in core 1's own NVIC, which core 0's executor never sees.

The scripted turns and swipes then showed transitions 1.5 ms slower on average, and one 3.8 ms slower, while a build with timing added was as fast as before. The difference was where the frames lay, not the sleeping. The RP2350 stripes its SRAM a word to each of 8 banks, and in the slow build core 1's frame lay 8 bytes nearer core 0's frames than in the fast ones, so the two cores met in a bank more often. Frames now start on 32 bytes (`heatbus_display::frame::Frame`), one turn of the banks. Over the scripted turns and swipes, a transition's screen takes 10.9 ms on average and 13.0 ms at most (10.4–10.9 and 12.3–12.9 before), and the longest frame 9.8–11.3 ms to draw. Every frame fits 60 fps with sending, except the first after waking. The timing also showed core 1 starting its rows 0.2–0.5 ms after core 0 posts them, time core 0 then spends waiting at the end: a possible gain for later.

The setpoint struck through, 2026-12-11. The owner found that "TERAZ 20,0°" (now) read as the room's temperature now, not as the setpoint in effect. A word that names the relation, ZAMIAST (instead of), reads well only on from the figure. The owner proposed no word at all: the setpoint in grey, struck through, as a price tag strikes out the old price. It works in both languages and cannot be read as a measurement. Home already strikes through a setpoint the condensation guard overrides, so a struck setpoint means the same on both screens: not what you will get. Home's line and ADJUST's are drawn by one function (`screen::struck`). `heatbus-screens` views 10–13 show it. On the board, from the console: off the setpoint the struck line appears with the figure's roll, 13 frames of at most 7.8 ms, 11.5 ms with sending; back at the setpoint and left alone, nothing applies. The look on the glass is for the owner to judge.

A long run, 2026-12-11/12, the struck-through build. 16.7 h were logged, from Friday 13:31 to Saturday 06:11, when the logging script's console time limit ran out.
- **Sensors:** 6,001 summaries, every one 10.0 s after the last (±6 ms), and no sensor failed. VOC and NOx were missing only for the first 40 s, as the gas index starts.
- **By hand, Friday afternoon:** 5,067 ring detents, 101 touches, 63 swipes and 4,227 screen changes. Core 0 woke up to 7,300 times a second while the screen moved, and about 15 at rest.
- **Overnight:** no input but the console's hourly clock, so no phantom touches.
- **The die** ran 6.6 K above the air all night, with the air at 21.7–22.0 °C. One reading of 6,001 was an outlier: 33.4 °C at 30 s, 4.8 K above the readings either side. The die cannot warm and cool that fast, so the reading was bad. Its cause is unknown. It was not the first reading: a rerun from boot with the same console keys (2026-12-14) read 28.7–29.0 °C throughout. The bench averages 64 samples, so many of them must have been off. The room unit's `temp_mcu` reads a single sample, so it should take the median of several.
- **The room:** CO₂ fell from about 1,000 ppm in the evening to 498 ppm by morning with nobody there, and humidity went down to 22 %.

The edit timeout, 2026-12-14 (owner: 8 s after turning was too long; then 5 s still a tad). ADJUST, DURATION and TIMER then ended 4 s after the last input, and since 2026-12-15 (owner) 3 s. From the console, four detents and then nothing: the last detent at 4.88 s, applied and back to home at 8.88 s, dark 10 s later.

A finger on the glass, 17.12.2026, the unit on a coordinator: the ring turned, a finger put down about 2 s later and held until the screen closed: the setpoint stayed as it was, three times of three. Before, the 3 s timeout applied the new value under the finger.

The ring beside the sensors, 30.12.2026 (owner, by hand; the EC11 on a microSD sniffer in the 1.75" board's card slot, the sensors on its header; a build of the branch `ring-card-slot` as 0.272): all five sensors found within 1.3 s of start, "ring: A true B true", clockwise warmer, every click registered; 247 detents both ways in the log while the sensors measured, with no warning in it (check 37).

Replies beside the drawing, 31.12.2026 (owner, 30.12.2026: animations stutter after a change), the unit on K2, 12 changes from the console, each tap at another moment of the coordinator's looks. Before (0.273), the fades that opened ADJUST had 12 to 14 frames, and those home after a tap 6, 7, 9, 9 and 9 in five of 12, lasting up to 483 ms instead of 200: the ones with a full read inside. After, all 24 had 14 frames and took 213 to 226 ms, 7 of them with a full read inside. The same again on release 0.274, over the bus on every device: 13 frames or more in each of 24, 211 to 228 ms, and K2 counted no failed poll in that minute, neither on this unit's port nor on the Pico 2 unit's, whose replies go through a transceiver and the 30 m cable. This unit took 0.274 at 115200 baud with the new sender; the Pico 2 unit still had the old one then, and took 0.275 with the new one: rebooting into it 15 s after K2 had started, so at 115200 baud throughout, with no failed poll on its port. Its direction pin, on the analyser the same day: `firmware/room-unit/README.md`. By hand, the same day (owner): the animations smooth again, the touch much more responsive.

An update and a restart on the glass, 01.01.2027 (checks 40 to 42, from the log alone; the look is not checked yet), the unit on K2. The first runs are of a glass that went dark before the restart, and stayed dark where it was. Before (0.283) the start was busy until about 1.75 s and drew smoothly from about 2 s, while the glass already took input. Restarted over the bus on 0.284 with the glass lit: "RESTART" drawn 0.6 ms after the command, dark 1.9 s later, then the reboot; home 2.6 s after the start, its fade 14 frames, a slide 2 s later 19. Dark: the reboot 12 ms after the command, dark until a swipe at 4.6 s, which woke home. Updated from 0.284 to 0.285: home redrew one small piece some four times a second (the line's count, by its size; the log does not say what it reads), the notice 1.9 s, home 2.8 s after the start; but the link stayed at 115200 baud through the notice and heard only breaks. Updated from 0.286 to 0.287, with that put right: 9600 baud 5 ms before the notice, no break, a press in it without effect, home 3.0 s after the start. The same day the owner had the glass lit through every restart asked for. On 0.288, restarted over the bus from a dark glass: "RESTART" drawn 19 ms after the command and standing until the reboot 1.8 s after it, a press in it without effect; "URUCHAMIANIE" drawn 0.70 s after the start, a press at 1.7 s without effect, home at 2.8 s in 14 frames, a slide 2 s later in 19.
