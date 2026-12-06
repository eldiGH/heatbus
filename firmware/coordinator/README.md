# heatbus-coordinator — bench step 3

Step 3 of §16, the master side of bench question B1. A second Pico 2 polls the room unit from step 1 over RS-485, the way the coordinator will:

- the header first;
- then the hot block every second, and the full block when `change_counter` moves or every 30 s;
- one retry, staleness after three failed polls, and link counters.

The polling logic is `heatbus-node::poll`, the same code `heatbus-modbus-cli poll` runs on a PC. The line is a PIO UART, as five of the coordinator board's six ports will be (§12.4).

What the firmware does now:

- polls one room unit at unit id 1, on PIO0, at 9600 8N1;
- logs every request at debug level, failures and events (online, stale, removed, incompatible) at warn or info, and the registers each full read changed;
- logs the link counters once a minute;
- a watchdog, fed only while the port task runs.

What it does not do yet: no control loop, no outputs, no slave side, no uplink, no NVM.

## What you need

- The room unit from step 1: Pico 2 H #1, 4777 #1 and the Raspberry Pi Debug Probe. Reflash it with today's firmware first: the old one reports `protocol_version` 1, which now counts as incompatible.
- Pico 2 H #2: the coordinator.
- Pico 2 H #3: the coordinator's debug probe.
- 4777 #2.
- A push button, or a jumper wire, for the room unit's bench knob.
- The logic analyser.

The USB ↔ RS-485 adapter stays off the bus: a link has one master.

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
| 5 | Leave both running overnight. | The morning's counters line. `failed_polls` should still be 0. Any `retries` are worth writing down: retries per day is the link-quality figure of §13.8. |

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
- `hot + full` once for each knob press, and every 30 s.

**Slave side:** the same checks as step 1, now with the coordinator as master.

**Both drivers:**

- CRSE and RRSE are never high at the same time;
- the margin from one driver switching off to the other switching on is about 7 ms in one direction, and 4–5 ms or about 1 s in the other.

Record the results here and in the design document, as for step 1.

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
