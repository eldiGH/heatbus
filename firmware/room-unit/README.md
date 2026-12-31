# heatbus-room-unit — bench step 1

Step 1 of §16, the slave side of bench question B1: a Pico 2 answers Modbus RTU at 9600 8N1 over RS-485, and `mbpoll` reads it through a USB ↔ RS-485 adapter.

What the firmware does now:

- the full room unit register block from `spec/registers.toml`, with the same semantics as `heatbus-node-sim`, since both run `heatbus-node`;
- clamping, holds, versions, `change_counter`, the hot block, and the exceptions;
- the `reboot` command;
- the settings marked NVM in §5.6 kept in the flash's last 8 KiB across resets and power cuts (see Settings in flash);
- a watchdog, the crashes counted, and safe mode;
- firmware updates over the bus (see Firmware updates).

All but the sensors and the bench knob is every room unit's, one copy in `heatbus_rp::room_unit`, which the AMOLED unit (`firmware/room-unit-amoled`) runs too (18.12.2026). Release 0.91, the first on it, went to this unit over the bus with the rest of the bench's chain and confirmed itself; a setpoint set from the PC was saved, and came back from a probe reset (record 71).

What it does not do yet:

- no sensors: measurements read "not available", except `temp_mcu` (the chip's own sensor, accurate only to a few °C);
- no display or encoder. A bench knob stands in for the encoder: a push button from GP15 to GND raises the setpoint by 0.5 °C per press (see Wiring).

## Wiring

These are the bench defaults; the room unit's board will decide the real pins. UART0 (GP0/GP1) stays free for a debug console, and GP4/GP5 for the sensors' I²C in step 2.

| Pico 2 (physical pin) | Signal | Waveshare 4777 (SP3485) |
|---|---|---|
| GP8 (11) | UART1 TX | DI (driver input) |
| GP9 (12) | UART1 RX | RO (receiver output) |
| GP10 (14) | direction, high = transmit | RSE (DE and /RE tied together) |
| 3V3 OUT (36) | 3.3 V | VCC |
| GND (13) | ground | GND |
| GP15 (20) | bench knob | a push button to GND (18), optional |

The bench knob raises the setpoint by 0.5 °C per press, as a turn of the encoder would, a running hold keeping its end, and wraps from the top of the wall's range (`wall_max`, or `setpoint_max` where that is not set) back to its bottom. It is debounced, so a jumper wire touched to GND also works. Bench step 3 uses it to move `change_counter` (`firmware/coordinator/README.md`).

The 4777's pin labels were not checked against the board: match them by function. Its SP3485 is a 3.3 V part, so do not power it from VBUS or VSYS.

RS-485 side:

- 4777 **A** to the USB adapter's **A+**, **B** to **B−**, and **GND** to the adapter's **GND**. The ground is a signal reference, and the link needs it.
- On a bench cable of a metre or so, termination is optional.
- If bus errors appear while the line is idle, the line has no bias: add 680 Ω from A to 3.3 V and from B to GND at one end.

Connect the Debug Probe's **D** port to the Pico's 3-pin DEBUG connector. Power the Pico from its own USB.

### The sensors

The room unit's sensors (§7.5) on I²C0 at 100 kHz, every breakout in parallel on the same four wires; each brings its own pull-ups. Any subset works: at start-up the firmware looks for each four times, a second apart, and a measurement of one not found reads "not available".

| Pico 2 (physical pin) | Signal | Each breakout |
|---|---|---|
| GP4 (6) | I²C0 SDA | SDA |
| GP5 (7) | I²C0 SCL | SCL |
| 3V3 OUT (36) | 3.3 V | VIN or 3V3 (the SCD41's M5Stack unit too, through its own regulator) |
| GND (38) | ground | GND |

The sensors and their addresses are those of `firmware/room-unit-amoled/README.md` (SHT45 0x44, BMP390 0x77 or 0x76, APDS-9960 0x39, SGP41 0x59, SCD41 0x62); the loop that runs them is shared with the interface bench (`heatbus_rp::sensors`).

On the bench (17.12.2026, release 0.55, the unit on K2's port at the end of the 30 m cable): all five found within a second of start, `sensor_flags` 0x1f1f, 24.6 °C, 47 %RH and 99,106 Pa; the VOC and NOx indices, n/a at first, read 101 and 1 later the same day, CO₂ 3630 ppm at the start and 599 ppm by the afternoon. K1 two hops up read the same, and zone 0 regulated on the room's temperature instead of the fallback duty.

## Flash and watch the log

```sh
cd firmware
cargo run --release -p heatbus-room-unit
```

probe-rs flashes the Pico over the Debug Probe and streams the defmt log. Expected (after a timestamp):

```text
INFO  heatbus room unit 0.1.0, Modbus RTU unit 1 at 9600 8N1
```

Every request the slave answers is logged at debug level. One answered with an exception is logged at info level.

To lower the log level, set `DEFMT_LOG` in `firmware/.cargo/config.toml`.

## Read it with mbpoll

`mbpoll` is in the AUR. The serial port needs your user in the `uucp` group (on Arch); log in again after adding it. The adapter usually appears as `/dev/ttyUSB0`.

mbpoll's defaults are wrong for heatbus: TCP mode, 19 200 baud, even parity, and 1-based references. Always pass `-m rtu -b 9600 -P none -0`.

```sh
P="-m rtu -b 9600 -P none -a 1 -0"
mbpoll $P -1 -r 0 -c 125 /dev/ttyUSB0            # the whole block in one transaction
mbpoll $P -r 112 -c 6 /dev/ttyUSB0               # the hot block (0x0070), every second; Ctrl-C stops
mbpoll $P -1 -t 4:int -B -r 3 /dev/ttyUSB0       # uptime, 32-bit, high word first
mbpoll $P -1 -t 4:int16 -r 32 /dev/ttyUSB0       # temp_mcu, 0.01 °C
```

In the full read, check:

| Ref | Register | Expect |
|---|---|---|
| 0 | `protocol_version` | 256, which is 0x0100: version 1.0, major << 8 \| minor |
| 1 | `device_type` | 2 (room unit) |
| 2 | `fw_version` | 1 (0.1) |
| 3–4 | `uptime` | seconds since reset, high word first |
| 5 | `setpoint_effective` | 200 (20.0 °C) |
| 7–9 | `setpoint_min`, `max`, `baseline` | 50, 300, 200 |
| 13 | `mode` | 1 (heat) |
| 16 | `temp_air` | 32768, which is 0x8000, "not available" (`-t 4:int16` shows −32768) |
| 32 | `temp_mcu` | about 2000–4000 |
| 33 | `v_supply` | 65535, "not available" |
| 34 | `change_counter` | moves only when something observable changes |

Writes, and the answers they should get:

```sh
mbpoll $P -1 -r 7 /dev/ttyUSB0 180 220           # min, max = 18.0, 22.0 °C (FC 0x10): ok
mbpoll $P -1 -r 9 /dev/ttyUSB0 250               # baseline 25.0 °C: ok, clamped to 22.0
mbpoll $P -1 -r 5 -c 1 /dev/ttyUSB0              # setpoint_effective: 220
mbpoll $P -1 -r 12 /dev/ttyUSB0 3600             # override_duration = 1 h
mbpoll $P -1 -r 10 /dev/ttyUSB0 210              # a hold of 21.0 °C for 1 h; ref 11 counts down
mbpoll $P -1 -r 5 /dev/ttyUSB0 210               # setpoint_effective is read-only: exception 02
mbpoll $P -1 -r 9 /dev/ttyUSB0 2150              # outside 5.0–30.0 °C: exception 03
mbpoll $P -1 -r 100 -c 26 /dev/ttyUSB0           # past the block: exception 02
mbpoll $P -1 -t 4:int16 -r 48 /dev/ttyUSB0 -- -50   # cal_temp_offset −0.50 °C (`--` before a negative value)
mbpoll $P -1 -r 96 /dev/ttyUSB0 1                # cmd = reboot: answered, then the Pico resets
```

`docs/registers.md` lists every register.

To rehearse these commands before the hardware is wired, run them against `cargo run -p heatbus-node-sim`: it prints a pty path, so use that path instead of `/dev/ttyUSB0`.

### Or by name, with heatbus-modbus-cli

From the repository root:

```sh
M="cargo run -q -p heatbus-modbus-cli -- -d /dev/ttyUSB0"
$M read                                                  # the whole block, by name
$M read temp_mcu change_counter
$M write setpoint_min=18 setpoint_max=22                 # adjacent registers: one FC 0x10 request
$M write setpoint_override=21 override_remaining=3600    # a hold of 21.0 °C for 1 h
$M poll                                                  # as the coordinator will poll it
```

`poll` reads the header first, then the hot block every second and the full block when `change_counter` moves or every 30 s. It prints events (online, stale, incompatible), failed requests, what each full read changed, and the link counters every minute (`--stats`). `-v` prints every request.

## B1: timing on the logic analyser

Put channels on GP8 (TX), GP9 (RX) and GP10 (RSE), with a UART decoder at 9600 8N1 on TX and RX. Poll with `mbpoll $P -r 0 -c 125`. `tools/bench/b1_timing.py` measures all of the following from a sigrok VCD export with channels named TX, RX and RSE. Check:

- **Gap before the reply ≥ t3.5 (3.65 ms):** time from the stop bit of the request's last byte on RX to RSE going high. The firmware waits t3.5 after the bytes reach it. They reach it up to 32 bit-times (3.3 ms) after the stop bit, so expect about 4–8 ms.
- **The driver covers the whole reply:** RSE rises before the first start bit on TX, and falls after the last stop bit. It should fall within about 0.2 ms of that stop bit: the firmware polls the UART's BUSY flag every 1/8 character.
- **No echo:** RX stays high while RSE is high. The SP3485's receiver is off while it transmits, and the firmware pulls RX up.
- **The reply is continuous:** no gaps between characters, even in the 255-byte reply to a 125-register read.

### Result, 2026-12-04

The firmware with the defmt-rtt fix answered 122 transactions, every reply type, captured with sigrok at 2 MHz. All CRCs were valid:

| Transactions | Reply |
|---|---|
| 42 | hot-block read, 17 bytes |
| 26 | full-block read, 255 bytes |
| 20 | single-register write (FC 0x06), 8 bytes |
| 20 | multiple-register write (FC 0x10), 8 bytes |
| 14 | exception, 5 bytes |

| Metric | Min | Median | Max | Requirement |
|---|---|---|---|---|
| Gap before the reply | 6.97 ms | 6.98 ms | 7.09 ms | ≥ t3.5 = 3.65 ms |
| RSE high → first start bit | 2 µs | 6.5 µs | 15 µs | > 0 |
| Last stop bit → RSE low | 10 µs | 111 µs | 132 µs | ≥ 0, well under t3.5 |
| Longest gap inside a reply | 0 | 0 | 0 | ≤ t1.5 = 1.56 ms |
| RX edges while RSE is high | 0 | 0 | 0 | none |

Every metric passes. The gap is the RX timeout (32 bit-times, 3.3 ms) plus the firmware's t3.5 wait. The release time is the BUSY poll period, 1/8 character, so it ranges up to about 130 µs.

**Since 0.274 (2026-12-31) a task on an interrupt executor sends the replies** (`heatbus_rp::rs485`). Measured again on 2026-12-31, both ends of the 30 m cable at 1 MHz, so each figure to about 1 µs:

| | 9600 baud, polls | 115200 baud, taking a release |
| --- | --- | --- |
| Replies, all sent whole | 60 | 406 |
| Direction high before the first start bit | 13–40 µs | 15–43 µs |
| Direction low after the last stop bit | 14–88 µs | 2–14 µs |
| K2 off until the unit is on | 6.3 ms or more | 1.6 ms or more |
| The unit off until K2 is on | 4.7 ms or more | 1.9 ms or more |

No request went without a reply, the gaps between a reply's characters were under 1 µs, and the two drivers were never on at once.

"K2 off until the unit is on" can be less than the 1750 µs of silence the unit waits for at 115200, as K2's own direction pin sometimes falls late: 10 µs after its last stop bit at the median, but 283 µs at the 99th percentile and 832 µs at most (at 9600: 29 µs at the median, 768 µs at most). It stayed inside the silence every time (`docs/notes/next.md`, "The code").

**Since 2026-12-11 the firmware sleeps when idle.** It runs `heatbus_rp::executor` (`firmware/rp`) instead of embassy's thread executor, which never slept on the RP2350. The measurements above were made before that change. It ran on the bench on 2026-12-14, after B2, answering the coordinator of step 3 at protocol 1.1. Its reply came 7.01–7.12 ms after each request (median 7.02), against 6.99–7.06 ms before the change, so sleeping costs the reply next to nothing. That was measured from the coordinator's side (`firmware/coordinator/README.md`), since the analyser's room-unit channels were no longer wired. The other step 1 metrics (the driver's release, gaps inside replies) were not repeated.

## Settings in flash

The registers marked NVM in §5.6 survive resets and power cuts: the policy, the baseline, the calibration offsets and the glass's appearance. They live in region 0 of the NVM area, the flash's last 512 KiB, which `memory.x` keeps out of the image, so flashing a new image leaves them alone (§12.8). Each save appends a record in a 512-byte slot, and the newest whole record counts (`heatbus-store`). Every 8th save erases a 4 KiB sector first. A record holds each register that was set, under its address, whatever its value: a write over the bus sets a register, even to the value it holds, and so does any other change of its value (the ring moving the baseline, new limits clamping it). One that nobody set has no entry, and takes the default of whichever firmware runs. A save carries over any entry it cannot read, a register it does not know or a value only a newer firmware takes, so that a newer firmware's settings survive a rollback. A save comes 2 s after the last change, once the bus has been quiet for 200 ms, which falls between the coordinator's cycles. The flash holds interrupts off while it works, and a request that arrives meanwhile waits in the UART's FIFO.

The log at start, and at each save:

```text
INFO  settings: record 1 (0 slots torn)
INFO  settings saved: record 2, 7 bytes, 815 us
INFO  settings saved: record 17, 7 bytes, a sector erased first, 34342 us
```

"none stored" means the first start, so the spec's defaults apply; a record of an earlier layout, or of a newer format, also gives the defaults. Torn slots are saves cut short by a power cut, or damage. A save that fails is logged and raises `nvm_fault` in `error_flags` until one succeeds; so does a stored record of a newer format, which is never written over.

### Result, 2026-12-14

- **Speed:** a coordinator build that changed the accent every 3 s made the unit save 153 times, with no failure. A save took 535–551 µs, programming one slot and reading it back. The erase of a sector holding 64 records took 34.3 ms in all, and that of a blank sector only 2.2 ms (the flash seems to skip a blank sector).
- **No cost to the bus:** in the first 6 minutes the coordinator made 361 polls and 119 writes, with no failed poll, retry or timeout. The saves fell 200 ms after the cycle's last request, as designed.
- **Restarts** (the same image flashed again): the unit came back with its last record and no torn slots. With the accent blue, the coordinator's first full read after the restart found it blue and wrote nothing.
- **A change in the last 2 s before a restart is lost.** It happened once: the restart came 2 s after a change, and the unit came back with the value before it.
- **The layout of §12.8** (tagged entries, 512-byte slots, the area blanked first; the figures above are from 64-byte slots): the unit started from its defaults and stored nothing. Kept blue by a coordinator, it saved 7 bytes (the format byte and the accent's entry) in 815 µs, reading the previous record back included, and came back blue from a restart; the coordinator wrote nothing. Set back to amber, its next record was the format byte alone (830 µs).
- **Only what was set is stored, whatever its value** (14.12.2026, the same boards, starting from that record): kept blue by a coordinator, which writes its appearance as one request of all five registers, the unit stored all five, 31 bytes in 895 µs; it came back from a restart with them, and the coordinator wrote nothing more. Set back to amber by the default build, it stored the five again, amber's entry included, 31 bytes in 939 µs: a value set to the default stays set.

Not tested on the bench: a power cut during a save. `heatbus-store`'s host tests cut the power at every byte through three rounds of both sectors. On the board it needs the supply pulled by hand, many times, while a build saves continuously.

## Firmware updates

The room unit takes a new image from its coordinator over the bus, keeps answering meanwhile, and boots it on trial (§12.7). It confirms the image once it has answered its coordinator; otherwise its watchdog returns it to the old image after 60 s. It must boot from the partition table, put on with its probe as [`../coordinator/README.md`](../coordinator/README.md#firmware-updates-over-the-bus) shows. A coordinator whose release carries the room unit's image sends it when the unit runs another version.

## When it does not answer

- **Timeout and nothing in the log:**
  - A and B are swapped.
  - The parity is wrong: you left out `-P none`.
  - The port is wrong.
  - mbpoll is still in TCP mode: you left out `-m rtu`.
- **"UART error: Framing" in the log:** a baud-rate mismatch, swapped A/B, or an unbiased line picking up noise.
- **"frame dropped: Crc":** noise, or two masters on the bus.
