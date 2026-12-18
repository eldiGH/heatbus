# heatbus-display-bench — bench step 2, the display

Step 2 of §16 starts with the room unit's display: the round 1.43" AMOLED with its touch layer (§7.1), on Waveshare's RP2350-Touch-AMOLED-1.43, the bench board for it. This firmware brings the panel and the touch controller up and measures what bench question B8 asks first: frame time over quad-SPI, colours, the panel's centre.

What the firmware does:

- scans the I²C bus and names what answers; the touch controller tells the board's revision (FT6146 at 0x38 on V2.0, CST820B at 0x15 on V2.1);
- fills the panel red, green, blue, white and black, 0.7 s each, and logs how long each full frame took;
- draws a test pattern: eight colour bars, a white cross through the centre, a white ring at the panel's edge;
- then leaves an amber dot wherever the panel is touched, and logs where each touch starts and ends.

What it does not do: no sensors, no RS-485, no encoder, no 4-bit frame. The room unit's screens run on this board in `firmware/room-unit-amoled`.

## The board has no SWD

Its schematic takes SWCLK and SWDIO nowhere and the board has no pads for them (checked 2026-12-09). Everything goes over its USB-C port:

- **Flashing:** picotool, over USB. The first time, the board must be in the boot ROM's USB mode: hold BOOT while plugging it in, or hold BOOT and press RST. After that the firmware answers picotool's reset request, and `picotool load -f` reboots it into the boot ROM by itself.
- **Logs:** the firmware is a USB serial port that carries the defmt log; `defmt-print` decodes it with the same ELF. The firmware sends only while a program has the port open (DTR set), starting 100 ms after the open, once the program has set the port's mode. Until then it keeps the first 4 KiB of log and drops what comes after, and says how many lines it dropped.
- **Panics:** a panic logs its message, saves the log the host has not read in RAM that start-up leaves alone, and reboots. The next run sends that log first, followed by a warning that it came from the run that panicked.

The device takes Raspberry Pi's USB ids for the Pico SDK's USB serial on the RP2350, 2e8a:0009, because picotool looks for its reset interface only on ids it knows. That is what Pico SDK firmware does too; it is a bench board only.

## What you need

- picotool 2.x (Arch: `paru -S picotool`; it installs the udev rules that let it run without root).
- `defmt-print`: `cargo install defmt-print`.
- The board and a USB-C data cable. Nothing else is connected.

## Flash and watch the log

```sh
cd firmware
cargo build --release -p heatbus-display-bench
picotool load -v -x target/thumbv8m.main-none-eabihf/release/heatbus-display-bench -t elf -f
defmt-print -e target/thumbv8m.main-none-eabihf/release/heatbus-display-bench \
    serial --path /dev/serial/by-id/usb-heatbus_heatbus_display_bench_*-if00
```

`-x` starts the firmware after loading. `-f` reboots a running firmware into the boot ROM first; picotool takes it only after the file name. The serial port's name ends in the chip id, the serial number the boot ROM gives in its USB mode, so picotool finds the board again after the reboot.

The log, after a timestamp:

```text
INFO  heatbus display bench 0.1.0
INFO  I2C1 0x38: touch, FT6146           (or 0x15: touch, CST820B)
INFO  I2C1 0x51: RTC, PCF85063
INFO  I2C1 0x6b: IMU, QMI8658
INFO  touch controller Ft6146 (board V2.0)
INFO  panel on, brightness 160/255
INFO  red: full frame in … us            (and green, blue, white, black)
INFO  test pattern in … us: …
INFO  touch the panel: each touch leaves an amber dot
INFO  touch down at Point { x: …, y: … }
INFO  touch up
```

To go back to Waveshare's demo, load `factory.uf2` from their repository (`firmware/` in `waveshareteam/RP2350-Touch-AMOLED-1.43`) with `picotool load -x factory.uf2 -f`.

## Checks

| # | Look at | Expect |
|---|---|---|
| 1 | The scan | The touch controller, the RTC at 0x51 and the IMU at 0x6a or 0x6b. Write down the board revision. |
| 2 | The five fills | Red, green, blue, white, black in that order: other colours mean a wrong byte order or pixel format. Full frames in about 12 ms: 466 × 466 × 2 bytes at 75 MHz × 4 bits. |
| 3 | The test pattern | The cross meets in the middle of the round panel and the ring runs just inside its edge, the same width all round. A ring cut on one side means a wrong column offset (`X_OFFSET`, 6). |
| 4 | Touch the centre, then near the edge at 12, 3, 6 and 9 o'clock | Each dot appears under the finger. A dot mirrored or rotated against the finger means the touch axes need mapping. |
| 5 | The panel at low brightness | Kept for B8 with the brightness setting exposed: uniformity and black at about 5 %. |

## Results

First run, 2026-12-10:

- **Flashing and the log.** The first flash needed BOOT and RST; every later one was `picotool load -f`, with no button. The whole start-up log reaches a port opened seconds after boot. Two bugs found on the way, both fixed: picotool's reset arrives as a class request, not a vendor request, and a log packet armed at enumeration never reached the PC (see the notes in `firmware/amoled-board/src/usb.rs`).
- **Check 1.** Board revision V2.0: the FT6146 at 0x38, the RTC at 0x51, the IMU at 0x6b.
- **Check 2.** A full frame takes 12.83–12.85 ms, against 11.6 ms for the pixels alone at 37.5 MB/s. The rest is probably the window commands and the gaps between rows' DMA transfers (not measured). The test pattern takes 55.7 ms: computing a row of it takes longer than sending one.
- **Check 2, colours.** The five fills appear in the order red, green, blue, white, black (seen by eye, 2026-12-10).
- **Check 3.** The colour bars, the white cross and the ring at the edge show.
- **Check 4.** A touch leaves a dot under the finger.

Still to look at: the coordinates the controller reports near the edge (check 4), postponed. The interface bench (`firmware/room-unit-amoled`) relies on them: a drag round the edge turns the ring.
