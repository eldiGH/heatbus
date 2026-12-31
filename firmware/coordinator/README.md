# heatbus-coordinator — bench step 3

Step 3 of §16, the master side of bench question B1. A second Pico 2 polls the room unit from step 1 over RS-485, the way the coordinator will:

- the header first;
- then the hot block every second, and the full block when `change_counter` moves or every 30 s;
- one retry, staleness after three failed polls, and link counters.

The polling logic is `heatbus-node::poll`, the same code `heatbus-modbus-cli poll` runs on a PC. The line is a PIO UART, as five of the coordinator board's six ports will be (§12.4).

What the firmware does now:

- polls what port 1's mode says (§4.2), on PIO0, at 9600 8N1: a room unit, a child coordinator, or nothing. **Every port starts `unconfigured`** (§4.8), so a fresh board, or one whose NVM area was erased, polls nothing until a parent talks to it on the upstream port (port 2 until release 0.53, port 3 since), or it is made the root (`write root=1`), which since release 0.264 needs no parent: from then it probes port 1 every 10 s, and a room unit or coordinator that answers sets the port's mode (§4.9, from release 0.15; earlier releases needed `write port_1_mode=room_unit`). It regulates no zone on the unit until a zone's unit is port 1: `heatbus map 1 0`, or `write zone=0`, then `write zone_unit=1` (from release 0.18; releases 0.13–0.17 took `write port_1_zone=0`, earlier ones port 1's unit as zone 0);
- logs every request at debug level, failures and events (online, stale, removed, incompatible) at warn or info, and the registers each full read changed;
- logs the link counters once a minute;
- keeps the zone's configuration on the unit, read from its NVM area at start-up (see Configuration in flash);
- answers its parent on a second PIO UART (PIO1), where the parent reads the coordinator's registers, the room unit's through the window, and sets the configuration (see The slave side);
- regulates the zones whose units are on its ports, passes the house, the zones and setpoint commands down to child coordinators, and takes releases over the bus and passes them on (the sections below);
- on a Pico 2 W made the root: joins the Wi-Fi, sets its clock by NTP, and publishes to an MQTT broker for Home Assistant (see The root's network and MQTT);
- a watchdog, fed only while the port tasks run and, on a Pico 2 W, the network's core does.

- drives its actuator channels' 74HC595 chain from the zones' state (see The actuator chain).

What it does not do yet: no failsafe relay or type readback (B5), no actuators' travel times, no admin page.

## What you need

- The room unit from step 1: Pico 2 H #1, 4777 #1 and the Raspberry Pi Debug Probe. Reflash it with today's firmware first: the old one reports `protocol_version` 1, which now counts as incompatible.
- Pico 2 H #2: the coordinator.
- Pico 2 H #3: the coordinator's debug probe.
- 4777 #2.
- For the slave side only: 4777 #3, and the USB ↔ RS-485 adapter as the coordinator's parent.
- A push button, or a jumper wire, for the room unit's bench knob.
- The logic analyser.

The USB ↔ RS-485 adapter stays off the room unit's bus: a link has one master. On the upstream link it is the master.

## 1. Make Pico #3 a debug probe

1. Download `debugprobe_on_pico2.uf2` from the [debugprobe releases](https://github.com/raspberrypi/debugprobe/releases).
2. Hold BOOTSEL on Pico #3 while plugging it into the PC. It mounts as a drive.
3. Copy the file onto the drive. The Pico reboots as a CMSIS-DAP probe.

Wire it to Pico #2's 3-pin DEBUG connector:

| Pico #3, the probe (physical pin) | Pico #2's DEBUG connector |
|---|---|
| GP2 (4) | SWCLK |
| GP3 (5) | SWDIO |
| GND (3) | GND |

The Debug Probe's kit has a cable from a 3-pin JST-SH plug to 0.1″ female sockets. Put the JST end into Pico #2's DEBUG connector and the sockets onto Pico #3's pins. In that cable orange is SWCLK, black GND and yellow SWDIO; if in doubt, go by the labels on the board.

Power each Pico from its own USB cable.

## 2. Wiring

The coordinator uses the same pins as the room unit, so its 4777 is wired the same way:

| Pico #2 (physical pin) | Signal | 4777 #2 |
|---|---|---|
| GP8 (11) | PIO UART TX | DI |
| GP9 (12) | PIO UART RX | RO |
| GP10 (14) | direction, high = transmit | RSE |
| 3V3 OUT (36) | 3.3 V | VCC |
| GND (13) | ground | GND |

The bus: 4777 #1 **A** to 4777 #2 **A**, **B** to **B**, and **GND** to **GND**.

The upstream port, for the slave side, on the next three pins and a third 4777:

| Pico #2 (physical pin) | Signal | 4777 #3 |
|---|---|---|
| GP11 (15) | PIO1 UART TX | DI |
| GP12 (16) | PIO1 UART RX | RO |
| GP13 (17) | direction, high = transmit | RSE |
| 3V3 OUT (36) | 3.3 V | VCC |
| GND (18) | ground | GND |

Its bus: 4777 #3 **A** to the USB adapter's **A**, **B** to **B**, **GND** to **GND**. Unwired, the port only waits: RX has a pull-up, and nothing is heard.

Since release 0.53 (17.12.2026) the upstream port is **port 3**, and **port 2** is a second master line on the chip's UART0, without a transceiver: on the bench K1's port 2 was first wired as plain UART to the AMOLED room unit beside it (`firmware/room-unit-amoled/README.md`). Unwired, it is a listening port with a pull-up on RX, and a probe finds nothing.

| Pico (physical pin) | Signal | The unit beside it |
|---|---|---|
| GP16 (21) | UART0 TX | its RX |
| GP17 (22) | UART0 RX | its TX |
| GND (23) | ground | GND |

On the bench (17.12.2026, release 0.54): K1's port 2 to the AMOLED unit; the silkscreen's RXD and TXD on the AMOLED board's header are the board's own, so its TXD goes to GP17 and its RXD to GP16. Set to `room_unit` by hand (K1's probes ran while the wires were still wrong, so finding the unit by itself was not seen here), K1 read the unit at once, wrote it the house's language and the local time, and offered it no image (`board` = `amoled_175`). Two bugs found on the way, both fixed: a master port's task that only probed came round its loop every 10 s, past the 3 s the liveness check allows, so 0.53 and the first 0.54 were reset in their trial and returned to 0.52; and K1 gave up on every full read from the unit, as the UART hands a reply over in bursts of up to 28 characters and the gap that ends a reply was 10 (now 40 on a UART line, `port::Line::gap_chars`). The first 0.54 trial was also slowed by a second program on the PC's adapter (an old rollout script still polling), which made the transfer fall back to 9600 baud: one program on the bus at a time.

How each was found, for the next time: a trial that fails is silent on the bus, so the release went into both partitions through the probe, and the log named the stopped task. For the wires, K1's TX was held low through the probe (`IO_BANK0` GPIO16_CTRL, OUTOVER) and the unit's log watched for the break: none came, so the wire did not reach its RX.

The RTC (§8.1, B6), a DS3231 module (the small Raspberry Pi kind: +, D, C, NC, −), on I2C0 at 100 kHz:

| Pico #2 (physical pin) | Signal | DS3231 module |
|---|---|---|
| 3V3 OUT (36) | 3.3 V | + |
| GP4 (6) | I2C0 SDA, 4.7 kΩ to 3V3 | D |
| GP5 (7) | I2C0 SCL, 4.7 kΩ to 3V3 | C |
| — | — | NC |
| GND (38) | ground | − (the unlabelled fifth pin) |

The Pi modules rely on the Pi's pull-ups, hence the two resistors. The coordinator works without the module: its clock then stays unset until the parent sets it, and is lost at a reboot.

The bench knob: a push button from the room unit's GP15 (pin 20) to GND (pin 18). Each press raises the setpoint by 0.5 °C, as a turn of the knob would, and wraps from 30.0 °C back to 5.0 °C. Touching a jumper wire from GP15 to GND works too; the firmware debounces it.

**Bias.** With the USB adapter gone, nothing may hold the idle bus at a defined level while neither side transmits. Unpowered, measure the resistance between A and B:

- Open, or several kΩ: no termination is fitted. On a bench cable that is fine.
- About 120 Ω or 60 Ω: a terminating resistor is fitted on one or both boards. Then add bias at one end: 680 Ω from A to 3.3 V and 680 Ω from B to GND.

The symptom of a floating bus is `framing_errors` above 0 in the coordinator's counters, or edges on RX between frames on the analyser.

## 3. Flash both and watch the logs

Both probes have the same USB id, so probe-rs needs each one's serial number:

```sh
probe-rs list
```

It lists two CMSIS-DAP probes, `2e8a:000c:<serial>`. To tell them apart, unplug one and list again.

Use one terminal per board:

```sh
cd firmware
PROBE_RS_PROBE=2e8a:000c:<Debug Probe serial> cargo run --release -p heatbus-room-unit
PROBE_RS_PROBE=2e8a:000c:<Pico #3 serial>     cargo run --release -p heatbus-coordinator
```

The coordinator's log, after a timestamp:

```text
INFO  heatbus coordinator 0.1.0, polling room unit 1 at 9600 8N1 on PIO0
DEBUG header ok
DEBUG full block ok
INFO  Online
INFO    protocol_version 1.0
INFO    device_type room_unit
…                                   (every register)
DEBUG hot block ok                  (every second)
INFO  Counters { polls: 60, failed_polls: 0, retries: 0, … } framing_errors: 0   (every minute)
```

The room unit logs each request it answers at debug level.

## 4. Tests

| # | Do | Expect |
|---|---|---|
| 1 | Let it run 5 minutes. | `hot block ok` every second, and a full read every 30 s. Its changes are only noise in `temp_mcu`. After 5 minutes the counters show about 300 polls, `failed_polls: 0`, `retries: 0`, `framing_errors: 0`. |
| 2 | Press the bench knob. | Room unit: `bench knob: 20.5 °C (baseline)`. Coordinator, within a second: `hot block ok`, then `full block ok`, then `setpoint_effective 20.0 °C -> 20.5 °C`, along with `setpoint_baseline`, `setpoint_version` and `change_counter`. |
| 3 | Pull the A wire for about 10 s, then put it back. | `hot block: Timeout` twice a second (the request and its retry), and `Stale` after 3 s. After reconnecting: `header ok`, `full block ok`, `Online`. `failed_polls` grows by about the number of seconds the wire was out. |
| 4 | Unplug the room unit's USB for about 10 s, then plug it back. | As test 3. The room unit rebooted, so the coordinator reads its header again before using it. |
| 5 | Leave both running overnight, and do not attach a probe meanwhile (an attach can cost a reply, see the results). | The morning's counters line. `failed_polls` should not have grown since the evening. Any `retries` are worth writing down: retries per day is the link-quality figure of §13.8. |

## 5. The logic analyser: B1, master side

The analyser now watches both ends of the link. That also shows whether the two drivers are ever on at the same time. The room unit keeps D0–D2 from step 1; the coordinator's pins go on D3–D5.

| Channel | Name | Pin |
|---|---|---|
| D0 | `RTX` | room unit GP8 |
| D1 | `RRX` | room unit GP9 |
| D2 | `RRSE` | room unit GP10 |
| D3 | `CTX` | coordinator GP8 |
| D4 | `CRX` | coordinator GP9 |
| D5 | `CRSE` | coordinator GP10 |
| GND | | common ground |

The room unit's channels alone would show the requests only as they arrive. The coordinator's show what is new in this step: its PIO driver, meaning when CRSE rises and falls around its frames, and whether it overlaps RRSE.

Capture 70 s at 2 MHz. That covers at least two of the 30 s full reads; press the bench knob twice meanwhile. Then analyse it:

```sh
sigrok-cli -d fx2lafw --config samplerate=2m --time 70000 \
    --channels D0=RTX,D1=RRX,D2=RRSE,D3=CTX,D4=CRX,D5=CRSE -O vcd -o b1-master.vcd
python3 tools/bench/b1_timing.py b1-master.vcd --master C --slave R
```

The script decodes both UARTs and checks every frame's CRC. It groups the requests into poll cycles and prints three tables.

**Master side, new in this step:**

| Metric | Requirement | Expected |
|---|---|---|
| Poll cycle period | 1000 ms (§5.4) | 1000 ms, within a few ms |
| Gap before a request, from the line's last stop bit | ≥ t3.5 = 3.65 ms | About 4.7 ms before a full read that follows a hot read (t3.5 plus one character of margin); nearly 1 s otherwise |
| CRSE high → first start bit | > 0 | About 104 µs: the PIO program holds the line high for one bit before the start bit |
| Last stop bit → CRSE low | ≥ 0, well under t3.5 | 0–40 µs: the PIO's stall flag marks the start of the stop bit, polled every quarter bit, then one bit for the stop bit |
| Longest gap inside a request | ≤ t1.5 = 1.56 ms | 0 |
| CRX edges while CRSE is high | 0 | 0: the receiver is off while the coordinator transmits, and RX is pulled up |
| Request end → reply | < 100 ms, the reply timeout | About 7 ms, the room unit's turnaround |

The cycle list should show:

- `header + full` once, at first contact;
- `hot` in most cycles;
- `hot + full` once for each knob press;
- `full` alone every 30 s: the periodic full read replaces that cycle's hot read.

**Slave side:** the same checks as step 1, now with the coordinator as master.

**Both drivers:**

- CRSE and RRSE are never high at the same time;
- the margin from one driver switching off to the other switching on is about 7 ms in one direction, and 4–5 ms or about 1 s in the other.

Record the results here and in the design document, as for step 1.

## Results, 2026-12-07

Both boards ran the firmware of this repository at the time; the coordinator's poller fix (below) was flashed before test 4.

| # | Result |
|---|---|
| 1 | **Pass.** 29 min instead of 5: 1,741 polls (1,683 hot, 59 full, 1 header). Every counter was 0: failed polls, retries, timeouts, CRC, malformed, exceptions, mismatches and framing errors. The full reads every 30 s showed only `temp_mcu` noise. |
| 2 | **Pass.** One touch of GP15 to GND gave one step. 0.74 s later, in the next cycle, the hot read saw `change_counter` move. The full read that followed showed `setpoint_effective`, `setpoint_baseline`, `setpoint_version` and `change_counter` changed. |
| 3 | **Pass.** The A wire made and broke contact a few times, a harsher test than a clean pull. The coordinator showed timeouts and retries, and `Stale` after 3 failed polls. It then sent header reads until the room unit answered, followed by a full read and `Online`. The garbled frames were counted on both sides: the room unit's `bus_frame` error, and the coordinator's CRC (1), malformed (1) and framing (2) counters. This test found the second firmware bug below. |
| 4 | **Pass.** The room unit was off for 9 s. The coordinator showed timeouts, `Stale` after 3 s, header reads, then `header ok`, `full block ok` and `Online`. The setpoint went back to 20.0 °C and `change_counter` to 0, because the room unit has no NVM yet. Before this test the coordinator was power-cycled by mistake. It came back `Online` 0.32 s after boot. The room unit saw one break condition and one truncated frame, and dropped the frame. |
| 5 | **Pass.** 6 h 52 min from test 4 to the morning: 24,720 polls, none failed. There was one timeout, and its retry succeeded. Every other counter stayed where test 4 left it. The retry came from the debugger, not the link. Both probes had lost their SWD link at about 01:31, unnoticed by either board, and the retry fell at the moment the log recorder attached to the coordinator again. In that transaction, the coordinator's clock lost 2.1 ms as seen from the room unit, and the RP2350's timer stops only while a debugger holds the core halted. How so short a halt lost a whole reply is not known. In the 6 h 36 min after it, 23,760 polls, no counter moved. Retries per day from the link (§13.8): none seen. |

**The capture:** 75 s at 2 MHz with two knob presses. All 77 requests were answered with valid CRCs: 72 hot reads, 2 `hot + full` cycles (the presses), and one periodic `full`.

| Coordinator (master) | Min | Median | Max | Requirement |
|---|---|---|---|---|
| Poll cycle period | 1000.10 ms | 1000.11 ms | 1000.12 ms | 1000 ms |
| Gap before a request | 4.78 ms | 967 ms | 967 ms | ≥ t3.5 = 3.65 ms |
| CRSE high → first start bit | 107 µs | 109 µs | 115 µs | > 0 |
| Last stop bit → CRSE low | 8 µs | 14 µs | 18 µs | ≥ 0, well under t3.5 |
| Longest gap inside a request | 0 | 0 | 0 | ≤ t1.5 = 1.56 ms |
| CRX edges while CRSE is high | 0 | 0 | 0 | none |
| Request end → reply | 6.99 ms | 7.00 ms | 7.06 ms | < 100 ms |

| Room unit (slave) | Min | Median | Max | Requirement |
|---|---|---|---|---|
| Gap before the reply | 6.99 ms | 7.00 ms | 7.06 ms | ≥ t3.5 = 3.65 ms |
| RRSE high → first start bit | 6.5 µs | 11 µs | 15.5 µs | > 0 |
| Last stop bit → RRSE low | 39 µs | 111 µs | 117 µs | ≥ 0, well under t3.5 |
| Longest gap inside a reply | 0 | 0 | 0 | ≤ t1.5 = 1.56 ms |
| RRX edges while RRSE is high | 0 | 0 | 0 | none |

| Both drivers | Min | Median | Max | Requirement |
|---|---|---|---|---|
| Both RSE lines high at once | 0 | 0 | 0 | 0 |
| Coordinator off → room unit on | 6.97 ms | 6.97 ms | 7.03 ms | > 0 |
| Room unit off → coordinator on | 4.56 ms | 967 ms | 967 ms | > 0 |

Every metric passes:
- The tightest master-side gap, 4.78 ms, is the full read that follows a hot read. That is t3.5 plus the character of margin the coordinator adds, plus its wake-up.
- The cycle period's 0.1 ‰ above 1000 ms is within the tolerance of the analyser's own clock.
- The room unit's figures match step 1.

**Firmware findings, both fixed:**
- **Lost log lines.** The coordinator's log lacked the first full read's register list. With `disable-blocking-mode`, defmt-rtt writes over lines the host has not read yet; that list is about 2 KiB, and the ring was 1 KiB. The ring is now 8 KiB.
- **No full read after a garbled one.** In test 3, the room unit answered the header after being stale, but both tries at the full read were garbled. The poller then read the hot block, so the device stayed stale until `change_counter` moved or 30 s passed. A stale device now gets a full read every cycle until one succeeds.

**Since 2026-12-11 the firmware sleeps when idle.** It runs `heatbus_rp::executor` (`firmware/rp`) instead of embassy's thread executor, which never slept on the RP2350. The measurements above were made before that change. It ran on the bench on 2026-12-14, after B2, both boards on the current build (e66cdbc), at protocol 1.1. Tests 1–5 were not repeated, and the analyser watched only the coordinator's side; its room-unit channels were no longer wired. Over 70 s, every master-side metric passed:
- the cycle was 1000.11 ms;
- RSE rose 111.5–112.5 µs before the first start bit, and fell 16.3–18.3 µs after the last stop bit;
- no gaps inside requests, no echo, the two drivers never on at once;
- the reply came 7.01–7.12 ms after the request (6.99–7.06 ms on 2026-12-07).

The coordinator read the room unit's header as 1.1, and its full read had the 1.1 registers. In its first 4 minutes the coordinator made 241 polls, with no failure or retry.

### A frame's end on time, 2026-12-31

K2's direction pin on the line to the Pico 2 unit, before and after each line got a sender on the urgent executor (`src/outbox.rs`): from its last stop bit until the pin is low, at 1 MHz, so to about 1 µs.

| | 0.275 and 0.276 | 0.277 |
| --- | --- | --- |
| 9600 baud, polls: median, most | 29 µs, 768 µs (60 requests) | 27 µs, 39 µs (160) |
| 115200 baud, a release sent to the unit: median, 99th percentile, most | 10 µs, 283 µs, 832 µs (406) | 8 µs, 17 µs, 22 µs (407) |
| K2 off until the unit is on, at 115200 | 1.6 ms or more | 2.1 ms or more |

No request went without a reply, and never were both drivers on. K1's replies to the PC, 200 of them on 0.277 with its network running on core 1: low 7 to 37 µs after the last stop bit. Core 0's stack: 7,024 (K1) and 7,112 (K2) of 28,540 B never used. A sender is polled on that stack, on top of whatever runs then: by the ELF's frames 0.55 KB at most, its panic's path and the interrupt's own frame included, where the deepest task, a port's with a save in it, takes 16.2 KB.

**Safe mode, the same day:** 0.278 dropped the master lines it does not run there, and port 1's direction pin rose and stayed high, so K2 drove the bus. 0.279 keeps them: the pin low to the capture's end, 12 s after the restart. To do it again on a coordinator that runs: write the kept words of four crashes through its probe (`heatbus_node::safe_mode`, `Crashes::words`, at `0x20081F10`), then 1 to the watchdog's `LOAD` (`0x400D8004`), with D5 captured; `probe-rs reset` ends it.

## B2, from 2026-12-10

The same two boards, coordinator and room unit, on 30 m of unshielded installation cable (OWY 4×0.75) instead of the short bench wires, from 10:20 on 2026-12-10. The cable lay coiled, and from that evening on a PC's power strip. The coordinator was flashed with the build of the time (93df3e0), and its counters run from then. A short `probe-rs attach` reads them without stopping it, though an attach can cost one retry.

| When | Hours | Polls | Failed | Retries | Timeouts, CRC, framing, exceptions |
|---|---|---|---|---|---|
| 2026-12-10 19:49 | 9.5 | 34,141 | 0 | 1 | 0 |
| 2026-12-11 07:57 | 21.6 | 77,821 | 0 | 1 | 0 |
| 2026-12-14 00:17 | 85.9 | 309,421 | 0 | 1 | 0 |
| 2026-12-14 12:07, the end | 97.8 | 352,021 | 0 | 2 | 0 |

Both retries are malformed hot replies at the moment a debugger attached: the logger on the first day, and the final reading. Between them, over a weekend, the room unit answered every request. The run covers the length and the shared 0 V core, and they pass. A coil on a power strip is not a cable laid along a loaded 230 V cord, which is what B2 is for (§16). The owner has no setup for that now (2026-12-14), so that part waits.

Afterwards (2026-12-14) both boards were flashed with the current build (below).

## The write path, 2026-12-14

The coordinator keeps the zone's configuration on the room unit (`heatbus_node::poll::writes`). This covers the setpoint limits and hold rules, the glass's appearance, and the condensation floor, computed from the room's temperature and humidity (guard on, 5.0 K). After each cycle's reads it writes whatever differs, then reads the full block once more in the same cycle. Since the evening of 2026-12-14 the configuration comes from its flash (see Configuration in flash). It has no clock yet, so it writes none.

On the bench, with both boards on the build of the day:
- **The default build:** the room unit already held the defaults, and its bench Pico has no sensors, so it has no floor. Nothing was written in 60 s.
- **A temporary build keeping English and a blue accent:** one write of `language` to `accent`, 40 ms after the first full read (`fn 0x10 0x0043+5 ok` in the room unit's log). The full read after it showed `language polish -> english` and `accent blue`, 0.64 s after start.
- **The default build again:** one write back to Polish and amber, read back in the same cycle. Then 61 polls in 60 s: none failed, one write, nothing pending.
- **The clock, as one 32-bit register in seconds:** a temporary build whose clock started at a fixed time wrote `local_time` 0.35 s after start, in the first cycle (`fn 0x10 0x0041+2 ok`), and nothing more in 40 s. The full read at 30 s found the unit's clock within 2 s. The default build then polled 61 times in 60 s, none failed, nothing written.

The room unit of step 1 had no NVM then, so it forgot what was written when it restarted, and the coordinator wrote it again once a full read showed the difference. It keeps its settings in flash since (`firmware/room-unit/README.md`).

## Configuration in flash, 2026-12-14

The coordinator reads its configuration from the NVM area, the flash's last 512 KiB, which `memory.x` keeps out of the image (§12.8): the house's from region 1 (the glass's appearance), zone k's from region 16 + k (its policy and condensation guard), for all 48 zones. Only a value that was set is stored, whatever its value, so a coordinator that nobody configured holds no record and runs on its firmware's defaults. The parent changes the configuration through the slave side (below). The log at start, which lists only the regions that hold a record:

```text
INFO  house: none stored; the defaults: House { appearance: Appearance { language: Polish, ... }, set: Set(0) }
INFO  zones with no record: the defaults: Zone { policy: Policy { min: DeciCelsius(50), ... }, condensation_guard: true, condensation_margin: DeciCelsius(50), set: Set(0) }
```

Reading the house and the 48 zones takes 44 ms at start (bench, 2026-12-14, all regions empty).

On the bench, with the NVM area blanked first (`probe-rs download --binary-format bin --base-address 0x10380000` of 512 KiB of 0xFF):
- Both boards started from their defaults; the coordinator wrote nothing.
- A temporary build that kept blue on the unit, without storing it, made the room unit save blue. The unit came back blue from a restart, and the coordinator wrote nothing.
- The default build set amber back, and the unit's record lost the accent's entry.

## The slave side

Built 2026-12-14 and run on the bench the same evening: all eight steps pass, the eighth on 2026-12-15 (results below the steps). It needs 4777 #3 (see Wiring). The PC is the coordinator's parent: `heatbus-modbus-cli` reads the header first, so it names the coordinator's registers (`docs/registers.md`, Coordinator). Flash today's coordinator; the room unit stays as it is. In `firmware/`, as in step 3, with the coordinator's log open. On the PC, `D=/dev/ttyUSB0` and `cargo run -q -p heatbus-modbus-cli -- -d $D` stands for `cli` below.

1. `cli read`: the coordinator's registers. Expect `device_type coordinator`, `uptime` counting, `config_version 0`, the house's settings at the defaults with `house_set` 0, zone 0 at 5.0–30.0 °C with the guard on at 5.0 K and `zone_set` 0, and `selector_status ready` (0 selects the coordinator itself).
2. `cli --path 1 read`: the room unit, read from the coordinator's mirror through the window. It must match the coordinator's last full read, `uptime` a little behind the unit's own. `cli read data_age` afterwards: the seconds since that read, 0 to 1 at 1 Hz polling.
3. `cli write language=english`, then `cli write accent=blue` (the CLI writes only adjacent registers in one request): the coordinator's log shows `house: …` with the new values after each; in its next cycle it writes `language` to `accent` to the unit (`fn 0x10 0x0043+5 ok` in the room unit's log), and the glass would turn English and blue. `cli read config_version house_set`: 2, and `0x0011` (`language | accent`). About 2 s later: `House saved: record 1, … bytes`.
4. `cli write zone=0 setpoint_min=16 setpoint_max=24`: one request; the unit's limits follow in the next cycle. `cli write setpoint_min=25`: refused with exception 03 (the limits would cross), and `config_version` does not move.
5. `cli write cmd=reboot`: the reply comes first, then the coordinator restarts. Its log at start shows `house: record 1` and `zone 0: record …`, and it writes nothing to the unit, which already holds it.
6. Reset: `cli write language=n/a` and `cli write zone=0 setpoint_min=n/a setpoint_max=n/a`. The values return to the defaults and their bits clear; the unit follows; the saved records lose those entries.
7. The analyser on the upstream line, as in section 5: the gap before each reply at least t3.5 (4.0 ms at 9600), the driver released after the last stop bit, no echo. `tools/bench/b1_timing.py` measures it from a capture of the coordinator's TX, RX and RSE on GP11–13.
8. `cli inventory`: one device, `[1]`, not stale, 0–1 s old; `inventory_version` 1. `cli refresh 1`: the coordinator's log shows `up: fn 0x10 0x0504+2 ok`, then `full block ok` within about 0.3 s, out of the 30 s rhythm. `cli refresh 2` (no unit there) and `cli refresh 1,1`: exception 0A.

**On the bench (2026-12-14):**

- **The first run got no reply.** GP12 followed the PC's bytes (read through the probe while the PC sent zeros), and PIO1's receiving state machine held the request's 8 bytes in its FIFO, stalled full; the upstream task had run once, 44 ms after start, and never woke. embassy-rp 0.10.0 keeps its FIFO wakers in one static for all its PIOs, by state machine number, so the room-unit port's receiver (PIO0 SM1) took the upstream receiver's (PIO1 SM1) wake-ups. The upstream line now uses SM2 and SM3, and the firmware asserts the two lines' numbers differ (`src/rs485.rs`).
- **1:** the header, `config_version 0`, every setting at its default, both `*_set` 0, `selector_status ready`.
- **2:** the room unit's 43 registers through the window, `uptime` from the coordinator's full read at its start; `data_age` 0 s.
- **3:** the two writes 112 ms apart; the unit got all five appearance registers in one request in the next cycle (`fn 0x10 0x0043+5`); `config_version 2`, `house_set 0x0011`; `House saved: record 1, 13 bytes` 2.0 s after the second write. The unit saved its own copy (31 bytes).
- **4:** zone 0's limits in one request; the unit took 16.0–24.0 °C in the next cycle (`fn 0x10 0x0007+2`, `policy_version 1`); `setpoint_min=25` got exception 03 and `config_version` stayed 3; `Zone(0) saved: record 1, 13 bytes`.
- **5:** the CLI got its reply, then the coordinator restarted, read `house: record 1` and `zone 0: record 1` (every zone read within 47 ms), and wrote nothing to the unit.
- **6:** after the resets, `house_set 0x0010` (only `accent` set) and `zone_set 0`, the values back at their defaults, the unit following in one cycle; the saved records shrank to 7 bytes (the house: the format byte and `accent`'s entry) and 1 byte (zone 0: the format byte alone).
- **7:** a 25 s capture of both lines (`--channels D0=UTX,D1=URX,D2=URSE,D3=CTX,D4=CRX,D5=CRSE`; on the bench analyser, labelled CH1–CH8, sigrok's D*n* is CH*n+1*) while the PC read both devices four times and wrote once: `b1_timing.py --slave U` over 34 replies of 7–199 bytes: gap before the reply 4.78–4.80 ms (t3.5 3.65 ms), RSE up 106–118 µs before the first start bit and down 12–28 µs after the last stop bit, no gap inside a reply, no echo; no problems. `--master C` on the same capture: the room unit polled every 1000.1 ms throughout, 25 of 25 answered, 7.00–7.04 ms after each request, so serving the parent did not disturb the port.
- **8** (2026-12-15): as expected; three refreshes, each `full block ok` 281 ms after the request (the full block's time on the wire, so the read began at once); 0A for `[2]` and `[1,1]`.

A save stalls the chip: under 1 ms for a record, about 34 ms when a sector is erased first. The coordinator saves between its port's transactions, and only once the upstream line has been quiet for 200 ms, so a request that comes during an erase is rare; one that does may be lost, and the parent retries.

**The error registers** (§13.7, 0x0050–0x0053, as on a room unit): `read error_flags error_count last_error_code last_error_age`. On the bench (2026-12-15), from release 0.4: none at first; a frame with a bad CRC from the PC set `bus_errors`, `bus_frame`, count 1, cleared 60 s later; the room unit held halted by a GDB server (`probe-rs gdb`, then `gdb -batch -ex "target remote :1337"`) went stale and raised `port_link`, count 2, cleared once it ran again (resumed by writing `0xA05F0001` to DHCSR, `0xE000EDF0`, since killing the GDB server leaves the core halted).

**As a child coordinator** (§4.5): `modbus-cli -d /dev/ttyUSB0 mirror` makes the PC this coordinator's parent, running the parent's poller (`heatbus_node::poll::child`): the inventory every second, and every 10 s the coordinator's own block and each device below it through the selector and window. On the bench (2026-12-15), release 0.4: the coordinator and the room unit at `[1]`, its age as the coordinator reported it, 26 polls in 25 s, none failed.

**Port modes** (§4.2, §4.8; `port_count`, `port_1_mode`, `port_2_mode`): on the bench (2026-12-15), release 0.5 sent over the bus. With nothing stored both ports read `unconfigured`, the inventory was empty and no error was raised. `port_3_mode`, `port_2_mode = room_unit` and `port_1_mode = uplink_slave` were refused with 03. `port_1_mode = room_unit` listed the room unit within a second; `uplink_master` with the room unit on the line raised `port_incompatible` (0x0020) and emptied the inventory; each mode came back from a reboot, and `room_unit` again cleared the error.

## The clock, 2026-12-15

The coordinator reads its DS3231 at start and every 10 minutes, each read just as the chip's second ticks over, and logs it (`rtc: 2026-12-15 09:38:01 UTC, ahead of the count by … ms, die … quarter °C`; `rtc: no valid time` while its oscillator-stop flag is set). `utc_time` and `clock_status` show it to the parent. From the PC:

```sh
cargo run --release -p heatbus-modbus-cli -- -d /dev/ttyUSB0 clock --set   # set it to the PC's clock, then measure
cargo run --release -p heatbus-modbus-cli -- -d /dev/ttyUSB0 clock         # how far it is from the PC's, at 5 ticks
```

On the bench (2026-12-15, release 0.6): the module answered with its oscillator-stop flag set (never set, or its cell flat when power went), so `clock_status` read `unset`. A plain `write utc_time=…` set it 345 ms behind the PC; `clock --set` to 0–1 ms (±12 ms a tick). The room unit's `local_time` followed, an hour ahead of UTC.

**The register review** (2026-12-15, release 0.7): `uplink_port` read 2, `house_set` and `zone_set` at their new places (0x004F, 0x011E), the hot block at 0x0070–0x0074 matched the registers it copies, and with `selector` = 1 and `window_base` = 0x0070 the window showed the room unit's hot block, one register past its block answering 0A. `mirror` reads the hot block every second.

## Regulation, 2026-12-15

The coordinator regulates the zone of its port-1 room unit (`heatbus_node::regulate`) and logs the zone's state when it changes; there are no actuators yet. `modbus-cli zones` reads the zone state. Release 0.8: the bench room unit has no sensors, so its temperature reads n/a and zone 0 runs failsafe level 2, `open lost`, duty 30 %: open the first 9 minutes of every 30 from boot (zone 0's phase is 0). With a sensor, `closed` or `open`, the target and the room's temperature, and `holding` 5 minutes after the unit goes silent.

## Schedules, 2026-12-15

`modbus-cli schedule 0 week.txt` writes zone 0's levels and week (since 27.12.2026: `level 1 21.0` and `level 2 18.0`, then a line per group of days, `mon-fri 06:30-08:00 1  22:00-06:30 2`; half hours no range covers are Normal's, the zone's manual setpoint; a range may still name a temperature, as the runs below did), and without the file shows them. The zone's mode and manual setpoint are written after selecting the zone in a request of its own (`write zone=0`, then `write zone_mode=manual`), since a request's registers must be adjacent. The parent's setpoint commands go in one request: `write command_zone=0 setpoint_command=hold command_value=23 command_length=600`.

Releases 0.9 and 0.10, Tuesday 13:39 local time: the week set the room unit's baseline to that cell's 21.0 °C, `zones` showing `from schedule`. A `set` of 19.5 °C in Auto became the unit's baseline; a hold of 23.0 °C showed `from hold` and ended with `end_hold`; a maximum of 20.0 °C flagged `clamped`. In Manual the unit took the 20.0 °C manual setpoint, and a `set` of 19.5 °C became the stored manual setpoint (`zone_set` 0x00C2). After a reboot the grid, the mode and the limit came back from flash, and the coordinator sent the clamped 20.0 °C at once. The first run found that new limits clamping an ended hold's leftover value (23.0 °C) moved the unit's `setpoint_version`, so the coordinator's baseline command was dropped as a change at the wall; the room unit's 0.10 fixes it. Rerun with 0.10 on the unit (13:57): a hold of 23.0 °C ended, then a maximum of 20.0 °C clamped its leftover value without moving `setpoint_version`, and the unit took the coordinator's clamped 20.0 °C. The zone was then reset to its defaults: no limits set, Auto, an empty week.

Releases 0.11 and 0.12, Tuesday 14:46–15:05 local time, the schedule ahead (§8.6): a week of `tue 15:30-16:00 21.0  17:00-18:00 19.0` put four changes on the unit (`--path 1 read ahead_1_time …`: minute 2370, 15:30, 21.0 °C; 16:00 20.0; 17:00 19.0; 18:00 20.0, the manual setpoint again). A `set` of 22.5 °C in Auto at 15:04:12 became a hold of 22.5 °C for 1549 s, until 15:30, the manual setpoint left at 20.0 °C. `end_hold` and an empty week then emptied the list. The run found that a unit updated from 0.10, whose firmware refused the list, was not asked again after its update; fixed in 0.12 (a full read showing a restart or another `fw_version` forgets refusals). 0.12 also passes a release on after 3 healthy minutes: the coordinator confirmed it at 15:03:59 and the unit ran it at 15:08:24, against 12 minutes for 0.11.

## Firmware updates over the bus

Both boards take a new image over Modbus while they keep working, through the RP2350's boot ROM (§12.7, `heatbus_node::update`, `heatbus_rp::update`). The board must have been booted from the partition table in [`../partition-table.json`](../partition-table.json): partitions A and B of 1788 KiB each, the NVM area outside them. A board flashed with `cargo run` (the image at the flash's start, over the table) runs as before but takes no image: `update_capacity` reads 0.

**Put a board on the partition table**, once, with its probe (`PROBE` as `probe-rs list` shows it). Its settings in the NVM area stay.

```sh
cd firmware
picotool partition create partition-table.json /tmp/pt.bin
head -c 4096 /dev/zero | tr '\0' '\377' > /tmp/ff4k.bin     # slot 1, kept erased
T=target/thumbv8m.main-none-eabihf/release
cargo build --release && rust-objcopy -O binary $T/heatbus-coordinator /tmp/coordinator.bin
P="--chip RP235x --probe $PROBE"
probe-rs download $P --binary-format bin --base-address 0x10000000 /tmp/pt.bin
probe-rs download $P --binary-format bin --base-address 0x10001000 /tmp/ff4k.bin
probe-rs download $P --binary-format bin --base-address 0x10002000 /tmp/coordinator.bin   # partition A
probe-rs reset $P
probe-rs attach $P --no-catch-reset $T/heatbus-coordinator   # the log: "running from partition 0"
```

The same for the room unit, with its image and its probe.

**A release** is the coordinator's image with the room units' of the same version inside it, one for each board (`build.rs`): the Pico 2 unit's and the AMOLED unit's. A coordinator sends a unit the one for its `board`, and a unit of a board left out gets nothing. Every release takes a new `fw_version`, above every one before. One command, from the repository's root, builds it, signs it and keeps it:

```sh
cargo run --release -p heatbus-release -- build --fw-version 0.106
```

It refuses a version not above the last release in the archive (`heatbus-release list` shows them and the next), a key other than the one in `crates/node/src/update/release-key.pub`, and changes not committed (`--allow-dirty` builds them and keeps their diff). Then it builds both room units and the coordinator with `HEATBUS_FW_VERSION` set, which every firmware takes as its `fw_version` in place of the crate's 0.1 (`heatbus_rp::fw_version!`), so `firmware/Cargo.toml` stays as it is; embeds the units' images, signs the release, and keeps it in `~/.local/share/heatbus/releases/0.106/` (or `--archive`, `$HEATBUS_RELEASES`): `heatbus-0.106.bin` and its `.sig`, `heatbus-0.106.release` with both for the admin page, the units' images, the three ELF files for reading the logs (`elf/`), the firmware's `Cargo.lock`, `rust-toolchain.toml`, and `BUILD`, which names the commit and the toolchain. It takes about 30 s after a build, a few minutes from nothing. By hand it was the steps `heatbus-release`'s `make` module lists; `heatbus-release sign` still signs an image built so.

The key is `~/.config/heatbus/release-key.pem` (or `$HEATBUS_RELEASE_KEY`). A first one, for a fork or after a key was lost: `heatbus-release keygen`, which writes the private key there and the public one into the repository, for the next build; `heatbus-release public` writes the public half of the key there again, where `release-key.pub` was lost or `keygen` could not write it.

**Send it** from the root's admin page, under Devices ("Install a release"), with the `.release` file; or to the coordinator from the PC, on the upstream port's adapter; the version and the signature come from the `.sig` beside it:

```sh
cargo run --release -p heatbus-modbus-cli -- -d /dev/ttyUSB0 update ~/.local/share/heatbus/releases/0.106/heatbus-0.106.bin
```

It prints each step, ends with the verdict, and fails unless the coordinator confirmed the image. The coordinator sends the release on at once, between its polls (a child coordinator the image it holds, before it boots it), and its devices hold it until the go: once the root has run its trial 45 s and confirmed, every device boots it (from 0.31; until then each coordinator ran its release healthily for 3 minutes first, 10 minutes until 0.11). Its log shows `update:` lines. A transfer cut short goes on where it stopped when the same command is run again.

### Results, 2026-12-15

At 9600 baud, both boards on the partition table:

- **From the PC to the coordinator:** a 92 KB image in 111 s; the new image confirmed itself 3 s after its reboot. A 157 KB release, with the room unit's image inside, took 194 s.
- **A downgrade left unconfirmed** (the sender stopped after `apply`): the board booted the old version on trial, warned at 60 s, and its watchdog returned it to the newer image 64 s after the reboot. A confirmed downgrade stayed through a reset.
- **Settings** in the NVM area read back unchanged through every reboot.
- **From the coordinator to its room unit:** 10 minutes after the coordinator confirmed release 0.2, it sent the unit its 62 KB image in 77 s, between its polls, and the unit confirmed. The first run then offered the image again at once, because the mirror still showed the old version: fixed (a minute's wait after an offer, and nothing sent to a unit already at the version). Release 0.3 then went down once; the coordinator's counters show 0 failed polls, and one timeout, retried, as the unit rebooted.

**Port discovery** (§4.9): on the bench (2026-12-15), release 0.15 sent over the bus, then `port_1_mode = unconfigured` written from the PC: the next reads, 100 ms later, showed `room_unit` again, `config_version` moved by 2 (the write, then the discovery), the unit listed and zone 0 still regulated. A coordinator with no parent never probes; that is tested on the host (`ports_are_discovered_from_the_root_down_and_set_at_once`), since any read from the PC makes it a parent. The root probes with nobody above it since release 0.264: tried on 28.12.2026 with the PC silent since K1's restart, K1's log then says `port 1: found a device, now UplinkMaster` (`docs/notes/tree.md`, "The root needs nobody above it").

**Zones by their unit's path** (§4.5, §5.7): on the bench (2026-12-15), release 0.18 sent over the bus. The zone stored under 0.17 on port 1 was gone (`port_1_zone` read n/a), as the port's zone is now the zone's: `heatbus map 1 0` put it back, `port_1_zone` read 0 and zone 0's `zone_set` 0x0200 (its unit set). `map 1 9` moved the unit to zone 9 and `map 1 none` took it out of any zone; `map 3 0` (a board of 2 ports) and `map 2,1 0` (no coordinator at `[2]`) were refused before anything was written; a backup kept `unit = "1"` and restored. Passing units down and learning them from below is tested on the host through two and three coordinators (`a_zones_unit_comes_up_where_the_parent_knew_nothing_and_goes_down_from_then_on`, `the_root_puts_a_unit_in_a_zone_two_coordinators_down_hop_by_hop`).

**Two coordinators** (§4.5, §4.9): on the bench (2026-12-15), the PC → K1 (the Pico 2 W, the root, with the DS3231) → K2 (a Pico 2, no RTC) → 30 m → the room unit. K1's port 1 and K2's upstream port are joined by plain UART, no transceivers (K1 GP8 → K2 GP12, K1 GP9 ← K2 GP11, GND; the direction pins left open): with RS-485 on every hop the chain takes five 4777s. The 4777 at the cable's coordinator end moved to K2's GP8–10. K2 was first put on the partition table with release 0.18 (above), its old settings kept.

- **Discovery:** with K1's port 1 set back to `unconfigured`, K1 found K2 as `uplink_master` 112 ms and 240 ms after the write; `heatbus status` listed `[1]` the coordinator and `[1,1]` the room unit.
- **The house:** K2's stored blue accent was reset to the root's amber, `house_set` 0, and the room unit followed.
- **Units by path:** `heatbus map 1,1 0` waited until K2 held it, 4 s, and K2's `port_1_zone` read 0. With zone 0's unit reset on K1, K1 learnt `[1,1]` from K2 within 1.4 s.
- **Zones down, state up:** a name set on K1 reached K2 within a second (its log shows the write and the save); a manual setpoint of 21.5 °C on K1 reached the room unit's baseline two hops down; `heatbus zones` on K1 showed zone 0 as K2 regulates it.
- **The clock (release 0.19, K2 flashed by its probe, K1 over the bus):** K2 had no time under 0.18; under 0.19 its `clock_status` read `memory` within seconds of K1's restart, set from K1's. K2 logs each write with how far off it found its clock (`clock: set by the parent; it was N ms ahead`). **Attaching probe-rs to either board spoils the reading:** the halt stops the RP2350's timer, so the first readings, −89 ms on K2 and K1's own RTC 34 ms ahead of its count, were the logs' attaches. Left alone, K1's count was 3 ms off its DS3231 after 10 minutes, and K2's, the 34 ms of K1's correction taken out, about 1 ms off K1's. K2's log fills its 8 KiB ring in under a minute, so read its line within seconds of a write, or not at all.
- **Releases down the tree (2026-12-16):** 0.20 from the PC to K1; once K1 had run it healthily for 3 minutes it sent K2 its own image (256 KiB, the room unit's inside) in about 6 minutes, K2 confirmed it, and 3 minutes later passed 0.20 to the room unit: the whole chain on 0.20 10 minutes after K1 confirmed it. 0.21 followed the same way.
- **Commands and what is on its way down (release 0.21):** `heatbus hold 0 19 1h` on K1 reached the room unit two hops down (`setpoint_effective` 19.0 °C, the hold counting down), and `resume` ended it. Each change waited on K1's `down_pending`: a house setting cleared in 8–10 s, a zone's limit in 3–4 s, a hold in 2–3 s, each then held by the room unit. Reads through `--path 1,1` show K1's copy of K2's mirror, up to a sweep (10 s) late, so they can lag the clear.
- **Actuators, the zone's (release 0.22):** `heatbus zone 7 board=1 channels=0,2 other=2 loop=38.5` on K1 reached K2 in 5 s, and `heatbus channels 1` listed K2's channel 0 normally open and 2 normally closed for zone 7. With zone 7's actuators reset on K1, K1 learnt them back from K2 within seconds, so K2 held them. `zone 0 board=here channels=1` showed on K1's own channel view. A backup kept both as `[zone.actuators]`; cleared and restored, zone 7's came back. Both were then cleared again.
- **Faster rollouts (releases 0.24–0.26):** at 115200 baud the PC sent K1 its 601 KB release in 82–84 s, and each hop to the next device took 75–84 s. From 0.25 a coordinator sends the release down as soon as it has confirmed it, and the device holds it, `ready`, until the coordinator has run healthily for 3 minutes: 0.26 reached the room unit two hops down 7 minutes after the PC started sending (K1 confirmed at 12:49:18; K2 held the image from 12:50:43 and ran it at 12:52:28; the room unit at 12:55:28). On 0.24, K2 once returned to its old image with no log to say why; its second try confirmed in 1.6 s. Since 0.26 a rollback says why (`rollout_error`), and a failure halts the rollout up to the root. `heatbus rollout retry` on K1 raised its `rollout_retry` to 1, and K2 held 1 within a sweep (its hot block through K1's window). No failure has been provoked on the bench yet: the host tests cover the halt.

### A trial that fails, and a device that keeps crashing, 2026-12-17

Releases 0.65 to 0.69 over the bus, K1 → K2 → the room unit, three of them built to crash. The results are in `docs/notes/updates.md` ("RAM kept across a reset", "Safe mode"). To do it again, put an `assert!` after `kept::watch` in a copy of the tree: `now_ms < 20_000` fails the trial; `safe || trial.is_on() || now_ms < 5_000` crashes the confirmed image until it is in safe mode. Then watch `heatbus status`, or the count itself through the probe: `probe-rs read … b32 0x20081F10 6`, the second word's low byte being the resets counted, with 0x80 for safe mode, and the fifth word the seconds running.

### Results, 2026-12-17

Releases 0.56, 0.57 and 0.58, 1.22 MB each, from the PC to K1 at 115200 baud in 4 minutes, the trial included; every device below it ran the release 2.5 minutes after K1 confirmed. While K1 sent the image on at 115200 baud, about every second read of K2's own block (255 bytes) came back cut short and was read again at once, with success; at 9600 baud none did. Bytes are probably lost while the once-a-second work holds core 0 for longer than the PIO's receive FIFO lasts at that speed (8 bytes, 0.7 ms); not measured.

### Results, 2026-12-18: 1 Mbaud

Releases 0.79 to 0.83, 1.24 MB each. 0.79 went from the PC to K1 at 115200 baud, as K1's 0.78 refused `baud_1000000`, and from K1 to K2 at 115200 through the new DMA line. From 0.80 on, 1 Mbaud on both hops: the PC to K1 in 48–50 s, no reply lost, and every device on the release 2 min 27–29 s after the PC began (`docs/notes/updates.md` has the breakdown). With the logs of K1 and K2 read through their probes during 0.81 and 0.83: 91 and 172 failed reads of the devices below while the image came, and none once a chunk with no room is answered busy. Releases 0.84 to 0.87 shortened the silence between frames at 1 Mbaud to 500 µs: the PC to K1 in 36 s, everything on the release in 2 min 12 s, and with 0.87 no warning in either coordinator's log (0.85, which still waited on timers after a frame, dropped 15 of the PC's requests). To see it again: `probe-rs attach --chip RP235x --probe … ELF > k1.txt &` for both boards before `modbus-cli update`, then count `WARN` and read the `image in flash, N chunks put off` line.

**By hand, the same day (releases 0.59 and 0.60; K1 → K2 → the sensor unit and, from noon, the AMOLED unit on K2's port 2):**

- **K2's cable** pulled for 15 s, then some 8 times for 1 to 10 s while holds and limits changed: stale within about 6 s, back each time, K1 never restarted, and the unit two levels down ended with the last hold and limit.
- **K1's power** cut 10 s after a change at the wall: the setpoint kept.
- **The sensors** (SHT45, the BMP390 behind it): SDA pulled, temperature and pressure gone, CO₂ and light still read; SDA shorted to ground, every reading gone and the unit running on; all back within a reading. The BMP390 missing at power-up was found later without a restart.
- **K2 on a port set for a room unit**, K1 restarted: the fault shown, and the other port's zone regulated from the first second (closed, its target below the room).
- **A second unit below K2:** found by K2's probe, and neither unit left K1's list in 90 s. A zone without its unit ran the 30 % safe duty.
- **MQTT:** a retained setpoint applied once, when it was sent, and not again after the broker restarted; a zone unmapped while the broker was down left Home Assistant, and came back once mapped; K1 online within 10 s of the broker; after a change of prefix the old `status` read `offline`.
- **The ring** nudged one detent as a 24.0 °C hold ended, three times in time: the zone's 23.0 °C kept.
- **Found:** a unit that restarts without its settings set its zone to 20.0 °C. Fixed, and seen to keep 23.0 °C on 0.60.

Not done: touch and sensors on one I²C bus for an hour (the sensors are on the other unit), and the setpoint set and set back while the unit's cable is out.

## The root's network and MQTT

On a Pico 2 W made the root (`heatbus network root=on wifi=NAME --password`), the coordinator joins the Wi-Fi, takes the time from the NTP server its DHCP server advertises, and, with a broker set, publishes to MQTT (topics and payloads: `heatbus_node::mqtt`):

```bash
heatbus -d PATH network mqtt=BROKER mqtt-user=NAME --mqtt-password   # asks for the password; mqtt=off stops it
mosquitto_sub -h BROKER -u NAME -P … -v -t 'heatbus/#' -t 'homeassistant/#'
mosquitto_pub -h BROKER … -t heatbus/zone/0/setpoint/set -m 21.5
mosquitto_pub -h BROKER … -t heatbus/zone/0/hold/set -m '{"setpoint": 19, "minutes": 90}'   # or -m end
mosquitto_pub -h BROKER … -t heatbus/zone/0/normal/set -m 21                                  # the zone's normal temperature
heatbus -d PATH network mqtt-tls=on                                   # TLS 1.3, port 8883 unless mqtt-port is set
heatbus -d PATH network mqtt-ca=my-ca.pem                              # trust your own CA (ECDSA) beside Let's Encrypt
heatbus -d PATH network mqtt-tls-check=off                             # encrypted, the certificate unchecked
```

`heatbus network` shows where the link stands: waiting for the network (and, over TLS, the clock), connecting, online, unreachable (tried again every 10 s), refused (every 60 s), or TLS failed (every 60 s; the log says why: `mqtt: HOST refused over TLS: …`). A broker on a PC needs its port open in the PC's firewall. Over TLS the broker's certificate must be valid for the host name set, now, and lead to ISRG Root X2 (Let's Encrypt's ECDSA chain); a self-signed one is refused.

**On the bench (16.12.2026, releases 0.32 and 0.33; PC → K1 → K2 → room unit, a Mosquitto 2.1 on the PC):**

- With the broker's port closed by the PC's firewall, release 0.32 stayed `connecting` for minutes: embassy-net's connect waits for ever when no SYN is answered. Release 0.33 gives it 10 s, then `unreachable` and a retry.
- With the port open, K1 connected at once and published `online`, the zone's four discovery messages, its state, the heartbeat, the rollout, the unit's measurements and every device's diagnostics; the zone's unit two hops down is `node/1-1`.
- From `mosquitto_pub` on the PC: a setpoint of 22.5 °C was the unit's within a second; a hold of 19 °C for 90 minutes showed in the state within 5 s with its end and the setpoint after it, and `end` and `heat` (Manual) applied; a zone without a unit and 45 °C were refused as events.
- A broker requiring a user, and K1 with a user and no password: refused ("not authorised"), `refused`, retried every 60 s.

**A setpoint changed and changed back while the unit's line was out (17.12.2026, release 0.64):** the unit two hops down, powered throughout; its zone set from 20.0 to 23.0 and back. The tool said the unit would get it once it was back. Plugged in again, the unit showed 20.0 with no hold, and 23.0 never reached it (its log).

**The condensation guard in damp air (17.12.2026, release 0.64):** the SHT45 of a unit two hops down breathed on, at 23–26 °C. At 64 %RH the floor was 21.0 °C; from 71 to 83 %RH, where the margin asked for more than 24 °C, it stopped at `condensation_max`, 22.0 °C, with `condensation-capped` shown. Let go, the flag cleared and the floor was at 11.5 °C a minute later.

**A hold and both temperatures in Home Assistant (17.12.2026, release 0.61; the zone's unit two hops down):** with a hold of 24.0 °C for an hour begun at the wall, the thermostat set to 22.0 changed the hold and kept its end; the normal temperature set to 21.5 left the hold alone; "End hold" returned the zone to 21.5, at the wall too.

**Over TLS (16.12.2026, releases 0.34 and 0.35; K1 → the owner's Mosquitto, TLS 1.3 on 8883, a Let's Encrypt ECDSA certificate under ISRG Root X2):**

- Release 0.34, built for size, never finished a handshake: each attempt left the bus unanswered for about 10 s (the executor blocked by the signature checks, in pieces shorter than the watchdog's 5 s), then counted the broker unreachable.
- Release 0.35, with the crypto crates built for speed: online within 4 s of `mqtt-tls=on`. A forced reconnect (TLS off and on) left 13 reads in a row unanswered, about 1.7 s, read every 120 ms from the PC, and none after; online again.
- Release 0.39, the network on core 1: three reconnects online each time; across a reconnect after the rollout, 251 reads in 20 s, none missed (376 of 376 in 30 s before it). Core 1's stack peaked at 41.5 KB of 64 KB.
- Release 0.40 (the certificate check a switch, a root of one's own): the broker by its IP address refused with the check on (`tls_failed`: no name to match) and online with `mqtt-tls-check=off`; by name online, with a test root added beside ISRG Root X2 too; an RSA root refused by `heatbus network` before it is sent. During 0.40's transfer to K1 (127 s, TLS on) K1's log showed no MQTT disconnect; its polls of K2 meanwhile had 9 malformed replies and 2 timeouts, all retried, no failed poll (a reply arriving during a sector's 34 ms erase).
- Release 0.42, the image gathered in RAM and a sector written only while the port waits for no reply: during 0.42's transfer to K1 (131 s, 905 KB, TLS on) K1's poll counters did not move (no retry, timeout or garbled reply), and its log reported 0 sectors forced. MQTT stayed online. 0.37 (a 32 KB stack, the shared state under a critical section) hard-faulted core 1 on its second handshake, and deadlocked on flash writes: see `firmware/CLAUDE.md`.

## The admin page's HTTPS server

On the root, the admin page on port 443 (`admin-page/`, built into the image by `build.rs`, which needs Node.js and npm; `docs/notes/admin-page.md`), under the board's own self-signed certificate; plain HTTP on port 80 redirects to it. The root makes its key once; `heatbus network` shows the certificate's fingerprint, which a browser shows too when it asks whether to trust the page:

```bash
heatbus -d PATH network                                          # admin: https://ADDRESS/, the fingerprint
echo | openssl s_client -connect ADDRESS:443 | openssl x509 > heatbus.pem   # check it matches, then trust it:
curl --cacert heatbus.pem --resolve heatbus:443:ADDRESS https://heatbus/
heatbus -d PATH network admin-frame=https://ha.example.com       # let Home Assistant frame the page
heatbus -d PATH network --renew-certificate                      # a new key and certificate; one of your own uploaded goes too
```

Behind a reverse proxy, point it at `https://ADDRESS` with the server name `heatbus`, trusting `heatbus.pem` (or skipping the check), and set `admin-frame` to the origin Home Assistant is reached at. What such a proxy needs (24.12.2026):

- **`Host` as the browser sent it,** or `X-Forwarded-Host` with it: the root checks `Origin` against it and refuses a login otherwise.
- **No more than two connections to the root,** which serves two: a browser's burst of HTTP/2 requests then waits in the proxy instead of meeting the root's 503. A third load while two pages are open waits there too; the page's service worker gives it up after 10 s and says so.
- **An idle connection dropped before the root drops it,** which is after 1 s: 750 ms, say. Else a request now and then goes into a connection just closed.
- **No login of its own by HTTP Basic auth:** the page's service worker asks for the page in the browser's place, and the browser then is expected not to ask for the password (review, 24.12.2026; not tried). One by a cookie is fine.
- **HTTP/1.1 to the root,** the only one it speaks.
- **WebSockets kept across the proxy's own reload** where it can; else every page's feed is lost for a moment and opens again.

With a certificate the browser trusts on the proxy, the page can be installed as an app on a phone, with a page of its own for when the root cannot be reached; under the root's self-signed certificate a browser offers neither.

The login, the session and the feed (`docs/notes/admin-page.md`, "The server as built"), from a PC on the root's network, trusting `heatbus.pem` as above:

```bash
heatbus -d PATH network --admin-password                         # asks for it; the log: "admin: the password hashed in N ms"
H=(--cacert heatbus.pem --resolve heatbus:443:ADDRESS -H 'Origin: https://heatbus')
curl "${H[@]}" -i -c jar -d 'password=…' https://heatbus/login  # 204 and Set-Cookie: __Host-heatbus=…; a wrong one 401, the sixth 429
curl "${H[@]}" -i -b jar https://heatbus/session                 # 204; without the cookie 401
curl "${H[@]}" -i -b jar -X POST https://heatbus/logout-everywhere   # 204; the old cookie then 401
heatbus -d PATH network --log-out-everywhere                     # the same over the bus
curl "${H[@]}" -sI https://heatbus/                              # 200, Content-Encoding: gzip, Cache-Control: no-store
curl "${H[@]}" -s --compressed https://heatbus/ | head -c 200    # the page's entry; its assets under /assets/, kept a year
curl "${H[@]}" -sI https://heatbus/nothing                       # 404
```

The page itself is tried in a browser: open `https://ADDRESS/`, accept the certificate after checking its fingerprint, log in. Developing it against this root without flashing: `admin-page/`'s `npm run dev` (`docs/notes/admin-page.md`, "Development against the bench").

The feed is a WebSocket at `wss://heatbus/feed`, which needs the cookie and the `Origin`; `curl` cannot speak it, a browser's console or a short script can. It sends `{"type":"hello",…}`, then `{"type":"clock",…}` each second.

**On the bench (16.12.2026, releases 0.44–0.50, K1 on Wi-Fi):**

- A handshake takes 180 ms at the median, 256 ms at the 95th percentile, at most 0.9 s, in which core 1 works and core 0 keeps the bus; a client offering only X25519 takes about 0.47 s, its HelloRetryRequest included.
- 3,600 requests, two at a time, with 200 handshakes cut off and 3 clients connecting and saying nothing: every request answered, the heap back to 460 B afterwards, core 0's stack at 52 KB of 94 KB. Code grew by about 210 KB (to 1.04 MB of the 1.79 MB partition), RAM by the 160 KB heap and 32 KB of socket buffers.
- Three, four and five clients at once, each sending a full 16 KB record: two served at a time, the rest served once a slot freed within 2 s; the heap peaked at 94 KB of the 134 KB reserved. Release 0.47, which took connections by the heap's measured free space, ran out with two such clients and reset.
- Both slots held and a third client: the busy page (503, `Retry-After: 5`) after 2 s, and served again once a slot freed.

**On the bench (20.12.2026, releases 0.108 and 0.109):** the login, its limit on wrong passwords, the session through a restart, both ways of logging out everywhere, and the feed, two at once with a third connection told busy, as `docs/notes/admin-page.md` lists. A login answers 0.60 s after its handshake, the password's hash 0.59 s of it; a session check 0.01 s. With 0.109 core 0's stack had 7.8 KB of 43.6 KB never used (`heatbus_rp::stack`, in the log every 30 s).
- Release 0.52, the board's own certificate (16.12.2026): the fingerprint `heatbus network` shows is the served certificate's (openssl), the same after a reboot, and a new one within seconds of `--renew-certificate`; curl, trusting it, follows `http://heatbus/` to HTTPS with every header, and refuses another name. 200 plain requests in a row, all 301; a `Host` that would lead elsewhere redirects to the board's address. `admin-frame` reaches the CSP header; a value with `;` is refused (03). With a single certificate in place of the test chain, handshakes are quicker, and the soak, now 3,600 requests in under two minutes, had 15 refused or reset, 13 of them in one burst: at that pace every listening socket was at times serving or closing, and embassy-net keeps no backlog. Far past what a browser asks; more sockets would close the gap at 8 KB of RAM each. The heap back to 833 B after (the configuration under the board's certificate), its peak 94 KB; core 0's stack at 52 KB of 81 KB; no failed poll.
- Releases 0.56–0.58 (17.12.2026): a 10 KB `ClientHello` with 5000 protocol names is refused in 10 ms, several in a row, MQTT online throughout and the heap's peak at 25 KB; until 0.55 it crashed core 1. A client sending a byte every 2 s is cut off after 10 s, in its handshake and in its request alike. `Connection: close` ends the connection with the response.
- **Core 1 killed on purpose** (a test build of 0.57 whose page panics when asked): the board reset 39 s later and was on the network again 12 s after that. Killed again within a minute, it reset and ran without its network, `wifi_state` failed, both zones regulated and every device polled; `cmd = reboot` brought the network back in 7 s.
- Release 0.49 hung both cores on the first such test: the heap's own `free()`, which the log called, walked past the heap's end inside the lock both cores share (`firmware/CLAUDE.md`). 0.50 counts what it hands out itself.

## When it does not work

- **`hot block: Timeout` from the start, and the room unit logs nothing:**
  - A and B are swapped;
  - DI and RO are swapped on the coordinator's 4777;
  - the room unit is not running.
- **`Incompatible { protocol_version: 1, … }`:** the room unit still runs the old firmware. Reflash it.
- **`Crc` or `Malformed` on the coordinator, or `frame dropped` on the room unit:** look on the analyser for both RSE lines high at once, or for edges on an idle bus (see **Bias** above).
- **probe-rs reports more than one probe:** set `PROBE_RS_PROBE`, as in section 3.
- **`Connecting to the chip was unsuccessful … Target device did not respond`:** the probe works, but nothing answers on SWD. `probe-rs info --probe <serial> --speed 100` failing as well rules out the clock speed. Check:
  - that the target Pico is powered;
  - the cable on the probe Pico: GND on pin 3, SWCLK (orange) on pin 4 = GP2, SWDIO (yellow) on pin 5 = GP3;
  - the JST plug seated fully in the target's DEBUG connector.

  To tell the target from the cable, move the Debug Probe's cable to the same Pico. If that probe answers, the target is fine.

## The actuator chain (B3)

The channels' outputs go to a chain of 74HC595s (`src/shift.rs`), what drives them is `heatbus_node::outputs` (`docs/notes/tree.md`, "What drives the channels"). On the bench, one 74HC595 with an LED on each output stands in for 8 channels:

| Pico | 74HC595 |
| --- | --- |
| GP18 | SER (14) |
| GP19 | SRCLK (11) |
| GP20 | RCLK (12) |
| GP21 | OE (13), and 4.7 kΩ to 3V3: the outputs stay off while the pin floats at reset |
| GP22 | SRCLR (10) |
| 3V3, GND | VCC (16), GND (8) |

Q0 is channel 0. With the notch on top, the pins run 1–8 down the left and 9–16 **up** the right: VCC is beside the notch.

To check the chip alone, without the firmware's timing, drive the pins through the probe: IO_BANK0's `GPIOn_CTRL` (`0x40028004 + 8n`) set to `0xF005` forces the pin high, `0xE005` low, `0x0005` gives it back (`probe-rs write --chip RP235x --probe … b32 ADDR VALUE`). OE low, SRCLR high, eight shifts of 0 and a latch clear it; then SER high, one shift and a latch light Q0, and each further shift and latch moves the light on.

To check the firmware's: put a zone's actuators on the board (`heatbus zone NAME board=1 channels=0 nc=0`, channel 0 normally closed), move its setpoint above and below the room, and watch the LED; the log says `channels fed: …` at each change. Clear them after with `actuators=none`, then `actuators=default`: a restore alone lets the parent learn them back from the child.

On the bench (19.12.2026, release 0.98): the probe's walk went Q0 to Q7; Bedroom on channel 0 as NC lit Q0 while heating and put it out at once below the room; with two zones, the second channel came on 30 s after the first (`channels fed: 00000100`, then `00000001` 30 s later).
