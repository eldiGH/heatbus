# heatbus

Firmware and host tools for zoned underfloor heating.

- **Coordinators** sit at the heating manifolds. They drive the actuators and run the control loop and the schedule.
- **Room units** sit in the wall boxes, with sensors, a setpoint knob and a display.

Every link is point-to-point RS-485, carrying Modbus RTU at 9600 8N1. Coordinators form a tree, and the root one publishes to MQTT for Home Assistant. Heating never depends on Home Assistant: every coordinator regulates on its own stored setpoints and schedule.

The firmware runs on the RP2350 in Rust, with [Embassy](https://embassy.dev).

## Status

Early: on the bench, nothing installed yet.

- **Done, no hardware needed:**
  - the register map and its generator;
  - the Modbus RTU protocol crate;
  - the control functions;
  - the room unit model;
  - a simulated room unit;
  - the coordinator's poll loop for a room unit, and a command-line Modbus master that runs it.

  All of these have host tests.
- **Step 1, done on the bench:** room unit firmware that answers Modbus RTU on a Raspberry Pi Pico 2, within the RTU timing limits on a logic analyser. See [`firmware/room-unit/README.md`](firmware/room-unit/README.md).
- **Step 3, done on the bench:** coordinator firmware that polls a room unit over RS-485 from a PIO UART, once a second. Overnight, 24,720 polls needed one retry, caused by attaching the debugger. See [`firmware/coordinator/README.md`](firmware/coordinator/README.md).
- **Step 2, started:** the room unit's round AMOLED with touch, on Waveshare's RP2350 board. The panel shows colours and a test pattern, and touch works. See [`firmware/display-bench/README.md`](firmware/display-bench/README.md). The room unit's interface runs on the same board, and on the 1.75" board, with its sensors and its ring (an EC11) wired to it: [`firmware/room-unit-amoled/README.md`](firmware/room-unit-amoled/README.md).
- **B2, length done:** the same two boards on 30 m of unshielded cable. 352,021 polls in 97.8 h, none failed. The cable was coiled, so the 230 V part of the test is still to do. See [`firmware/coordinator/README.md`](firmware/coordinator/README.md).
- **Firmware updates over the bus, on the bench:** both boards take a new image over Modbus while they keep working, boot it on trial through the RP2350's boot ROM, and return to the old one unless it confirms itself. A coordinator passes its release on to its room unit. Older releases install too, so the house can be rolled back. See [`firmware/coordinator/README.md`](firmware/coordinator/README.md).
- **Next:**
  - sensors, the knob, and the display in the room unit firmware;
  - actuator outputs and the hardware failsafe.

Registers marked *provisional* in [`docs/registers.md`](docs/registers.md) are choices made in code where the design was still open. They may change before anything is deployed.

## Layout

```text
spec/registers.toml   the register map, the single source of truth
docs/registers.md     register reference, generated from the spec
docs/notes/           design notes by topic: what was built, decided, proposed and measured
crates/
  registers/          the map as Rust constants and metadata (generated + hand-written types)
  protocol/           Modbus RTU: CRC, framing by length, PDUs, slave dispatch, master codec, path addressing
  control/            setpoint policy, schedule, levels and local time, hysteresis, TPI, failsafe ladder,
                      condensation guard, minimum open pipe length, NC/NO actuator mapping
  node/               the room unit's register bank and behaviour, shared by firmware and simulator,
                      its knob-and-screen state machine, touch gestures and the ring's decoder; the coordinator's pollers for a room unit
                      and for a child coordinator,
                      its register bank as its parent sees it (selector, window, configuration), the regulation of its zones and their schedules, its configuration and its clock (DS3231);
                      what each board stores; the root's MQTT side; the status LED's blink code; firmware updates over the bus
  sensors/            the room unit's sensors as sans-I/O drivers: SHT45, SCD41, SGP41 with Sensirion's gas index,
                      BMP390, APDS-9960, found at start-up and run on one bus; the bus clear that frees a stuck slave
  store/              settings in NOR flash across power cuts: checksummed records in two sectors, the newest whole one counts,
                      holding tagged entries that survive firmware updates and rollbacks
  tls/                TLS for the root's MQTT broker: its certificate checked against trusted roots (rustls-webpki,
                      ECDSA), behind embedded-tls's TLS 1.3 client; no heap. Behind its `server` feature, the admin
                      page's TLS 1.3 server: rustls with RustCrypto, on a heap the coordinator gives it on core 1,
                      and the board's own self-signed certificate; a release's signature checked for the root
  display/            the room unit's screens: a 4-bit frame, anti-aliased shapes, a stroke font, the layouts and pages,
                      redrawn only where they change and shared between two cores, rolling figures and a gliding ring,
                      sliding pages and fading screens, the fade; Polish or English, the date and time formats, an
                      accent colour
tools/
  regen/              the generator: spec → crates/registers/src/generated.rs + docs/registers.md
  serial/             serial ports and pseudo-terminals, shared by the host tools
  node-sim/           a simulated room unit on a pseudo-terminal or a real serial port;
                      with --root, a simulated house serving the admin page
  modbus-cli/         a Modbus master: a room unit's or a coordinator's registers by name, a coordinator's inventory, zones and schedules, the coordinator's poll loop,
                      the PC as a coordinator's parent, a coordinator's clock, and firmware updates
  heatbus/            the network in human terms, from a PC on the bus: zones by name, the house, ports, weeks, updates,
                      the root's Wi-Fi and MQTT broker, backups
  screens/            draws the room unit's screens to PNG files, to review them without a board
  release/            a release built, signed and kept in one command; the release key, a signature checked
  bench/              bench scripts: B1 timing from a logic-analyser capture; the interface bench's console
firmware/
  room-unit/          the bench's Pico 2 room unit firmware: no screen, RS-485, sensors
  coordinator/        RP2350 coordinator firmware (so far: polls a room unit or a child coordinator as its port's mode says,
                      serves its parent, keeps its configuration, passes its release on to its unit; on a Pico 2 W,
                      the root's Wi-Fi, NTP and MQTT)
  cyw43-firmware/     the Pico 2 W's Wi-Fi chip's firmware, from embassy (Infineon's Permissive Binary License)
  partition-table.json  the A/B partitions every board boots from to take updates over the bus
  rp/                 what every firmware needs from the RP2350: executors under which each core sleeps, a lock both share, the die's temperature,
                      the NVM area of its flash, the reboot, the status LED, firmware updates through the boot ROM, the I²C bus clear,
                      and a room unit's side of the bus (link, settings, updates, safe mode), which both room-unit firmwares run
  amoled-board/       board support for Waveshare's RP2350 boards with the round AMOLED (1.43", 1.75"): panel, touch, USB log
  display-bench/      the round AMOLED and its touch on that board (bench step 2)
  room-unit-amoled/   the room unit on that board: screens, touch, ring, link, settings, updates
home-assistant/       a dashboard card for Home Assistant: a zone's temperature now, its normal one, and the hold running
admin-page/           the root's admin page: Svelte 5, Vite, TypeScript under ESLint and Prettier; the coordinator's build embeds it
```

The `crates/*` libraries are `no_std`, contain no I/O, and are tested on the host. There are two Cargo workspaces:

- the host workspace at the root;
- the firmware workspace in `firmware/`, for `thumbv8m.main-none-eabihf`.

## Build and test

The toolchain is pinned in `rust-toolchain.toml`; rustup installs it, including the firmware target.

```sh
cargo test                       # every host crate, and a check that the generated files are fresh
cargo run -p heatbus-regen       # regenerate after editing spec/registers.toml
```

Both workspaces stay warning-free under `cargo clippy` and formatted with `cargo fmt`. The rules for where code goes and how it is written are in [`CLAUDE.md`](CLAUDE.md), under "Project structure" and "Code quality"; what was built, decided and measured, by topic, is in [`docs/notes/`](docs/notes/).

### Look at the room unit's screens

```sh
cargo run -p heatbus-screens -- --out screens
```

It draws every state and page of the ring-and-screen interaction to a PNG file in `screens/`, exactly as the firmware draws it on the round panel.

### Talk to a simulated room unit

```sh
cargo run -p heatbus-node-sim
```

It prints a `/dev/pts/N` path. Point any Modbus RTU master at that path. With [mbpoll](https://github.com/epsilonrt/mbpoll):

```sh
mbpoll -m rtu -b 9600 -P none -a 1 -0 -1 -r 0 -c 125 /dev/pts/N
```

The simulator's console takes commands that change the simulated room (`temp 23.5`), turn the knob (`knob 21`), and inject faults (`drop 3`, `sensor scd4x fail`). Type `help` for the list.

To stand in for a room unit on a real RS-485 bus, use `--device /dev/ttyUSB0`.

`heatbus-modbus-cli` reads and writes registers by name, and polls a room unit as the coordinator will. It works against the simulator's pty, or a real room unit or coordinator behind a USB ↔ RS-485 adapter: it reads the device's header first, and names that device's registers. With `--path 1` it reads the room unit on a coordinator's port 1 from the coordinator's mirror:

```sh
cargo run -p heatbus-modbus-cli -- -d /dev/pts/N read                        # the whole block, by name
cargo run -p heatbus-modbus-cli -- -d /dev/pts/N write setpoint_baseline=21.5
cargo run -p heatbus-modbus-cli -- -d /dev/pts/N poll                        # events, changes, failures, link counters
cargo run -p heatbus-modbus-cli -- -d /dev/pts/N poll --clock --set accent=blue   # and keep the PC's clock and a blue accent on the unit
cargo run -p heatbus-modbus-cli -- -d /dev/pts/N poll --setpoint 21.5 --hold 23:2h  # and pass a new baseline and a 2 h hold on once
cargo run -p heatbus-modbus-cli -- -d /dev/ttyUSB0 write zone=3 setpoint_min=16 setpoint_max=24   # a coordinator: zone 3's limits
cargo run -p heatbus-modbus-cli -- -d /dev/ttyUSB0 --path 1 read          # the room unit on its port 1, from its mirror
cargo run -p heatbus-modbus-cli -- -d /dev/ttyUSB0 inventory              # the devices the coordinator holds; refresh 1: read port 1 now
cargo run -p heatbus-modbus-cli -- -d /dev/ttyUSB0 zones                  # the zones it regulates: open or closed, target, room, duty, source
cargo run -p heatbus-modbus-cli -- -d /dev/ttyUSB0 schedule 0 week.txt    # zone 0's week ("level 1 21.0", then "mon-fri 06:30-08:00 1", the rest Normal's); without a file, show it
```

`heatbus` does the same in human terms, for a person setting up a house: zones by number or name, settings by friendly names, values as people write them, `default` to reset one. It talks to the coordinator the adapter is plugged into, usually the root's free port, which holds the whole house's configuration:

```sh
cargo run -p heatbus -- status                          # the coordinator, its clock, problems, updates, every device below it
cargo run -p heatbus -- zones                           # the zones in use: normal temperature, port, what each does now
cargo run -p heatbus -- name 0 "Living room"            # then `zone living` finds it by the start of its name
cargo run -p heatbus -- zone living min=16 max=24 hold=2h setpoint=21.5
cargo run -p heatbus -- set living 21.5                 # as HA does; also `hold living 23 2h` (or `3d`), `resume living`
cargo run -p heatbus -- schedule living week.txt        # the week, as modbus-cli writes it; from then on the room's own, following no shared week
cargo run -p heatbus -- house language=english accent=blue utc-offset=+01:00
cargo run -p heatbus -- ports [COORD] [--set PORT=MODE] # what each port does, its zone, what is on it; `ports 2` for the coordinator on port 2
cargo run -p heatbus -- map UNIT ZONE                   # put the room unit at UNIT (1, or 2,1 below) in a zone: `map 1 living`, `map 2,1 none`
cargo run -p heatbus -- rollout pause                   # updates of the devices below; `resume`
cargo run -p heatbus -- zone bath board=1 channels=0,2 lengths=0:42.5,2:20   # the zone's actuators: channels 0 and 2 of the coordinator on port 1
cargo run -p heatbus -- channels [COORD]                # what each actuator channel drives, here or on the coordinator at COORD
cargo run -p heatbus -- backup house.toml               # the configuration as TOML; `restore house.toml` makes the coordinator hold it; the admin page takes and restores the same file
```

A change to the house, a zone, or a setpoint waits until it has reached every device it concerns, coordinators below included, as the coordinator's `down_pending` shows.

A coordinator keeps some registers on its room units: the zone's limits and hold rules, the glass's appearance, the condensation floor, and the clock. It writes them where the unit differs, and reads the block back in the same cycle. `poll --set NAME=VALUE` keeps a value as a coordinator would, and `--clock` keeps the unit's clock from the PC's local time.

The setpoint is not kept: the room unit holds it, and a change at the wall stands until the next. HA's and the schedule's changes go down once, as commands: `poll --setpoint TEMP` (a new baseline), `--hold TEMP:LENGTH` (`23:2h`, `23:90m`, `16:3d`), `--end-hold`. The unit clamps a value to its limits. A command that waited while the unit could not be reached is dropped if the unit's setpoint changed meanwhile.

### Firmware

```sh
cd firmware
cargo build --release
cargo run --release -p heatbus-room-unit     # flash over a debug probe (probe-rs) and stream the defmt log
cargo run --release -p heatbus-coordinator   # the same for the coordinator
```

With two probes attached, choose one with `PROBE_RS_PROBE=VID:PID:serial` (see `probe-rs list`).

To take updates over the bus, a board boots from the partition table in `firmware/partition-table.json`; `cargo run` writes over it. Putting a board on it, building a release, and sending it: [`firmware/coordinator/README.md`](firmware/coordinator/README.md).

The AMOLED board has no SWD: `heatbus-display-bench` and `heatbus-room-unit-amoled` are flashed with picotool and log over USB. Their READMEs have the commands.

`tools/bench/b1_timing.py` checks Modbus RTU timing in a sigrok VCD capture, on the slave side, the master side, or both. `python3 tools/bench/test_b1_timing.py` tests it against synthetic captures.

## Wire conventions

`docs/registers.md` covers these in full. In short:

- Only holding registers, through function codes `0x03`, `0x06` and `0x10`.
- 32-bit values go high word first.
- Each device's block is read in a single transaction.
- Writes are all-or-nothing.
- Setpoints are clamped to the policy limits.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

Four parts are under other licences: `crates/sensors/src/gas_index.rs` is ported from Sensirion's gas index algorithm and keeps its BSD-3-Clause notice, `firmware/cyw43-firmware/` holds Infineon's firmware for the Pico 2 W's Wi-Fi chip, as embassy distributes it, under the Permissive Binary License in its `LICENSE`; the admin page's bundle holds [smol-toml](https://github.com/squirrelchat/smol-toml), under BSD-3-Clause, its notice at the bundle's head; `third-party/embedded-tls/` is a patched copy of [embedded-tls](https://github.com/drogue-iot/embedded-tls), under Apache-2.0.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
