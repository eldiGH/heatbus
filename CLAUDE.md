# heatbus — project orientation

**heatbus** is firmware and host tools for zoned underfloor heating. **Coordinators** sit at the manifolds: they drive the actuators and run the control loop and the schedule. **Room units** sit in the wall boxes: sensors, a setpoint knob, a display. Every link is point-to-point RS-485 carrying **Modbus RTU, 9600 8N1**. Coordinators form a tree; the root one publishes to MQTT for Home Assistant. Heating never depends on HA: every coordinator regulates on its own NVM setpoints and schedule.

## Ground rules

- **This repository is public, and everything in it is in English**: code, comments, commit messages, docs, this file. The one exception is the words the room unit shows on its glass, which are Polish (owner, 2026-12-10) or English, as the coordinator chooses: all of them live in `heatbus_display::words`, each Polish word with its English meaning.
- **Only code lives here.** The design document is in the owner's private repo (its path is in `CLAUDE.local.md`, which is gitignored). `§` numbers in this repo refer to that document. Read the relevant section before changing behaviour it decides. The owner allows editing it (04.12.2026). Use that to record measured results and the owner's decisions, in the document's own conventions:
  - dated `[DECIDED]` and `[VERIFIED]` tags;
  - dates as dd.mm.yyyy;
  - a dated entry in the revision note.

  Choices made in code stay proposals there until the owner confirms them. Never commit in the owner's repository unless asked.
- **Keep house-specific facts out of the repo**: street address, people's names, host names, network addresses, the location's altitude. Anything like that becomes configuration, supplied at run time or in NVM.
- **The design decides, and the code follows.** Where the code needs something the design leaves open, make the smallest reasonable choice, mark it `provisional = true` in `spec/registers.toml` (or say so in a doc comment), and tell the owner. Do not fill gaps silently.
- Licence: **MIT OR Apache-2.0** (owner's decision, 2026-12-04; closes the `[TODO]` in §12.2). It is set once per workspace (`[workspace.package] license`), and every crate inherits it with `license.workspace = true`, new crates included. The copyright holder is "The heatbus authors", with no personal names. The one exception is `crates/sensors/src/gas_index.rs`, a port of Sensirion's gas index algorithm, which keeps Sensirion's BSD-3-Clause notice; that crate's licence is therefore `(MIT OR Apache-2.0) AND BSD-3-Clause`.

- Git: keep the history clean. Commit at meaningful milestones, each commit building and passing `cargo test`, with a message saying what and why.

## Layout

Two Cargo workspaces, split by target: the **host** workspace at the repo root and the **firmware** workspace in `firmware/` (`thumbv8m.main-none-eabihf`). One workspace with mixed targets confuses rust-analyzer. The `crates/*` libraries are `no_std` and build for both; the firmware workspace refers to them by path.

```text
heatbus/
├── spec/registers.toml      # SINGLE SOURCE OF TRUTH for the register map (§12.2)
├── crates/
│   ├── registers/           # heatbus-registers — src/generated.rs is generated from the spec; lib.rs holds the hand-written metadata types
│   ├── protocol/            # heatbus-protocol — no_std, no I/O: CRC, RTU framing, PDUs, slave dispatch, master codec, path encoding, units
│   ├── control/             # heatbus-control — no_std pure functions: setpoint policy/override, schedule + local time/DST, hysteresis, TPI,
│   │                        #   failsafe ladder, condensation guard, minimum open pipe length, actuator NC/NO mapping
│   ├── node/                # heatbus-node — no_std device models: the room unit's register bank and behaviour, shared by firmware and node-sim,
│   │                        #   its interaction state machine (§9.5), touch gestures and the ring's decoder; the coordinator's room-unit port poller (hot/cold polling, mirror, staleness, link counters, what changed,
│   │                        #   the writes that keep the zone's policy, the glass's appearance, the condensation floor and the clock on the unit, and setpoint commands); the coordinator's configuration (house, zones) and what each board stores (tag spaces)
│   ├── sensors/             # heatbus-sensors — no_std sans-I/O drivers for the room unit's sensors (SHT4x, SCD4x, SGP41, BMP390,
│   │                        #   APDS-9960): the I²C exchanges, their CRCs and conversions, Sensirion's gas index (VOC, NOx), and the hub
│   │                        #   that finds them at start-up and runs them on one bus
│   ├── store/               # heatbus-store — no_std settings in NOR flash across power cuts: a journal of checksummed records
│   │                        #   in two sectors (the newest whole one counts), the tagged entries they hold, and when to save
│   └── display/             # heatbus-display — no_std room unit screens: a 4-bit frame of white and an accent colour (its
│                            #   palette applied as rows are sent), anti-aliased shapes in integers, a stroke font, the layouts of
│                            #   the §9.5 states and pages as scenes (lists of what they draw, redrawn only where two differ, on one
│                            #   core or two, every other row each), figures rolling and the ring gliding, pages sliding and
│                            #   screens fading into each other (composed from two frames as they are sent), the fade on waking,
│                            #   times and dates in each format, the words on the glass (Polish and English)
├── tools/
│   ├── regen/               # heatbus-regen — the generator: spec → crates/registers/src/generated.rs + docs/registers.md
│   ├── serial/              # heatbus-serial — serial ports and pseudo-terminals, shared by the host tools
│   ├── node-sim/            # heatbus-node-sim — a simulated room unit on a pseudo-terminal or a real serial port
│   ├── modbus-cli/          # heatbus-modbus-cli — host Modbus master: registers by name, and the coordinator's poll loop (with what it keeps, `--set`, and the PC's clock, `--clock`)
│   ├── screens/             # heatbus-screens — draws the room unit's screens to PNG files, to review them without a board
│   └── bench/               # Python bench scripts: b1_timing.py (RTU timing from a sigrok VCD) and its synthetic tests;
│                            #   ui_console.py (keys to the interface bench, its log to defmt-print)
├── docs/registers.md        # GENERATED register reference (do not edit)
└── firmware/
    ├── room-unit/           # heatbus-room-unit — RP2350 room unit (step 1: Modbus RTU slave on UART1; its settings in flash)
    ├── coordinator/         # heatbus-coordinator — RP2350 coordinator (step 3: polls one room unit from a PIO UART; its
    │                        #   configuration in flash)
    ├── rp/                  # heatbus-rp — what every firmware needs from the RP2350: the executor they all run, under which
    │                        #   core 0 sleeps when its tasks wait, the die's temperature, and the NVM area of its flash
    ├── amoled-board/        # heatbus-amoled-board — board support for Waveshare's RP2350-Touch-AMOLED-1.43: the round AMOLED
    │                        #   (CO5300, quad-SPI from PIO), touch, and USB as its only link (defmt log, picotool reset; no SWD)
    ├── display-bench/       # heatbus-display-bench — step 2 bench: brings the panel and touch up, measures frame times (B8)
    └── ui-bench/            # heatbus-ui-bench — step 2 bench: the room unit's interface (§9.5) on that board, with its sensors and
                             #   ring (an EC11) wired to it, and console keys
```

`heatbus-node` is not in the §12.2 sketch. It exists so the firmware and `node-sim` run the *same* room-unit model: a simulator with its own copy of the register semantics would drift from the device, the problem the spec file exists to prevent. Firmware is a thin I/O shell around it.

`crates/sensors` departs from the §12.2 sketch in two ways: no common trait over the drivers, since a trait that performs I²C would put I/O in `crates/`; instead one hub (`Sensors`) asks the platform for one transaction at a time. And the DS3231 is the coordinator's (B6), so it is not here. Still to come, per §12.2: `tools/replay`, `tools/calibrate`. `tools/serial` and `tools/bench` are not in the sketch: the first holds the port code `node-sim` and `modbus-cli` share, the second the logic-analyser scripts.

## Project structure

Where code goes decides what can be tested on the host and what can drift. These rules keep it decidable:

- **`crates/`: `no_std` libraries, no I/O, no heap.** Everything that both a firmware and a host tool need lives here, so it is written once and tested on the host. A model is sans-I/O: time comes in as an argument, bytes in and bytes out, and the platform keeps the contract written in the module docs (`heatbus_node::poll` is the pattern).
- **Dependencies point one way.** `registers`, `protocol` and `store` depend on nothing of ours. `sensors` depends on `registers` only. `control` depends on `protocol` for the unit types. `node` depends on `registers`, `protocol`, `control` and `store`. `display` depends on `node` and the crates below it. Nothing in `crates/` depends on `tools/` or `firmware/`, and `protocol` (the wire) never learns the register map.
- **`tools/`: host only.** Binaries, and the host-only libraries they share (`serial`), use `std` and `anyhow`. A tool that tests drive is a library with a thin `main.rs` (`node-sim`), so the tests call the library, not a process.
- **`firmware/<device>/`: one thin binary per device.** `main.rs` wires peripherals and spawns tasks. Each peripheral or concern gets a module: the line driver in `rs485.rs`, the master's transaction in `port.rs`. Behaviour goes in `heatbus-node`, regulation in `heatbus-control`. Firmware holds only what cannot run on a PC. Code that two firmwares need goes into a shared crate, never into a copy.
- **One home per fact.** Register addresses, ranges, defaults and the "not available" sentinels come from `heatbus_registers` (`ru::CMD.addr`, `na::U16`), never from literals. A crate that keeps its own copy, as `heatbus-control` does with the setpoint limits, has a test pinning it to the spec (`the_control_limits_are_the_specs`). Logic that two binaries need, such as `FullReadLog` or the errors' `Display`, lives in the crate below them.
- **One path per item.** No convenience re-exports or renaming aliases. A crate re-exports only the types its own public API takes, as `heatbus-control` does with the unit types.
- **Modules:**
  - One concept per module. Its `//!` doc says what the module is, which § it implements, and the contract it expects from its caller.
  - When a file grows a second concept, split it. Related parts become a directory module, as with `poll/` (the poller) and `poll/changes.rs` (what its mirror changed).
  - Unit tests sit in the file they test, in `#[cfg(test)] mod tests`. Tests that need a pty or a process go in the crate's `tests/`.
- **A new crate** is a workspace member, takes `version`, `edition`, `rust-version`, `publish` and `license` from the workspace, takes each dependency from the workspace's `[workspace.dependencies]` (`name.workspace = true`), where its version and features are set once, and has `[lints] workspace = true` and a crate doc. It goes into the layout here, in the README and in §12.2.

## The register map

- `spec/registers.toml` is the only place the map is written down. After editing it, run `cargo run -p heatbus-regen`; it rewrites `crates/registers/src/generated.rs` and `docs/registers.md`. `cargo test` fails while either is stale (`tools/regen/tests/fresh.rs`). Never edit the generated files by hand.
- Registers marked `provisional` are choices made in code where the design was silent. They are listed in `docs/registers.md`, and they need the owner's confirmation before anything is deployed.
- `protocol_version` (`0x0000`) is major.minor, `major << 8 | minor` (`protocol_major`, `protocol_minor` in the spec; owner, 04.12.2026). Bump the major when a register moves or changes meaning, the minor when registers are added. A coordinator accepts any device of its own major (`heatbus_registers::compatible`). Each register records the minor that added it (`since_minor` in the spec, `Reg::since_minor`, `Reg::present_on`), so a coordinator knows which registers an older unit lacks: there the address is a gap and reads 0. A register added after 1.0 must therefore default to 0 and give 0 the old behaviour, which the generator checks. The first was `override_permanent` (1.1). `local_time` (1.1) is the exception: an input the coordinator writes, whose 0 would read as midnight on an older unit, so the coordinator checks `Reg::present_on` before writing it.
- **Every release bumps `fw_version`** (§12.7, owner 04.12.2026). A parent updates a child whose `fw_version` differs from its own, so a release that kept the old number would never spread, and one that reused a number would be mistaken for another.
- **Never move or change** the header (`0x0000–0x0002`: `protocol_version`, `device_type`, `fw_version`) or `cmd` (`0x0060`) with its `reboot`, `bootloader` and baud values, on any device type. Every deployed device is identified and updated through them (§12.7). A test in `crates/registers` guards this.

## Wire conventions (also in the `heatbus-protocol` crate docs)

- Holding registers only. Function codes `0x03` read, `0x06` write single, `0x10` write multiple; anything else gets exception `01`.
- 32-bit values: **high word first** (big-endian word order). mbpoll needs `-B` to show them.
- Signed values: two's complement. "Not available" sentinels: `0xFFFF` (u16), `0x8000` (i16), `0xFFFFFFFF` (u32).
- A device block is ≤125 registers and is read in one transaction (§5.2). A read anywhere inside the block succeeds, and gaps read 0. A read past the block gets exception `02`.
- Writes are atomic: every register in the range must be writable (else `02`) and every value valid (else `03`), or nothing is written. Setpoints outside the absolute range get `03`; inside it they are **clamped** to the policy `[min, max]` (§12.3).
- Unit id 1 by default; 0 is broadcast (writes only, never answered). Links are point-to-point, so the id hardly matters (§5.2).
- **Frames are delimited by length, not by silence.** Request and response lengths follow from the function code. A silence timeout is used only to resynchronise after garbage, and to close a frame with an unknown function code. Real transports hide the 3.5-character gap anyway: the RP2350 UART hands bytes over in FIFO bursts, FTDI adapters in 16 ms USB packets, a pty however it likes.
- Path addressing (§4.3): 4 bits per hop, **first hop in the least significant nibble**, 0 terminates. `[3,1,5]` = `0x00000513`. A parent strips its own hop with `>> 4`.
- The hot/cold short block (§5.4) is a read-only range of copies at `0x0070–0x0075`: the 1 Hz poll is one 6-register read. Copies, not a rearranged map, so adding to the hot set later is an addition, not an incompatible move.

## Build and test

```bash
cargo test                                   # host workspace: every crate, plus the freshness check of generated files
cargo clippy --workspace --all-targets       # kept warning-free, in both workspaces
cargo fmt                                    # both workspaces (run it in firmware/ too); width 120, see rustfmt.toml
cargo run -p heatbus-regen                   # regenerate after editing spec/registers.toml
cargo run -p heatbus-node-sim -- --help      # simulated room unit on a pty (prints the /dev/pts path) or on --device
cargo run -p heatbus-screens -- --out DIR    # the room unit's screens as PNG files
cargo run -p heatbus-modbus-cli -- -d PATH read|write|poll   # PATH: node-sim's pty, or /dev/ttyUSB0 for a real room unit
cargo run -p heatbus-modbus-cli -- -d PATH poll --clock --set language=english   # poll, keeping the PC's clock and the glass's language on the unit
cargo run -p heatbus-modbus-cli -- -d PATH poll --setpoint 21.5 --hold 23:2h      # pass setpoint commands on once, as HA would
cd firmware && cargo build --release         # RP2350 firmware
cd firmware && cargo run --release -p heatbus-room-unit   # flash and stream defmt over the Debug Probe (probe-rs, chip RP235x)
cd firmware && PROBE_RS_PROBE=2e8a:000c:SERIAL cargo run --release -p heatbus-coordinator   # with two probes attached, pick one
cd firmware && picotool load -x target/thumbv8m.main-none-eabihf/release/heatbus-display-bench -t elf -f   # AMOLED board, over USB
cd firmware && defmt-print -e target/thumbv8m.main-none-eabihf/release/heatbus-display-bench serial --path /dev/serial/by-id/usb-heatbus_heatbus_display_bench_*-if00
cd firmware && python3 ../tools/bench/ui_console.py /dev/serial/by-id/usb-heatbus_heatbus_ui_bench_*-if00 | defmt-print -e target/thumbv8m.main-none-eabihf/release/heatbus-ui-bench stdin   # interface bench: type keys, read the log
python3 tools/bench/test_b1_timing.py        # the timing script against synthetic captures (not part of cargo test)
```

- Toolchain pinned in `rust-toolchain.toml` (includes the `thumbv8m.main-none-eabihf` target).
- `cargo check` is not enough for firmware: `heapless` and `const` assertions fail only at codegen. Run `cargo build` before calling a firmware change done.
- Bench step 1 (wiring, mbpoll commands, what to check on the logic analyser): `firmware/room-unit/README.md`.
- Bench step 3 (second probe, wiring both boards, the tests, the two-sided analyser capture): `firmware/coordinator/README.md`. `tools/bench/b1_timing.py` measures both steps' captures.
- Bench step 2, the display (flashing over USB, the log, the checks): `firmware/display-bench/README.md`. The interface on it (the console, the checks, frame times): `firmware/ui-bench/README.md`.

## Code quality

The bar: idiomatic Rust, nothing duplicated, nothing a reader has to guess. Before calling a change done, reread its diff for these.

**Types and errors**

- Units are newtypes (`DeciCelsius`, `CentiCelsius`). States are enums, never bools or strings, and code matches on the enum itself, not on its name.
- Each failure domain has its own error enum. It implements `Display` and `core::error::Error` (available in `no_std`) and derives `defmt::Format` behind the `defmt` feature. Tools print errors with `Display`, so no `describe_*` string helpers. `anyhow` is for host binaries only, with `.context()` on every I/O call.
- Plain data derives `Clone, Copy, Debug, PartialEq, Eq` where it can. Make a function `const fn` when that costs nothing.

**Panics, conversions, unsafe**

- Nothing reachable from the bus, a sensor or a configuration value may panic. Return `Result` or `Option`.
  - `expect` is only for a broken invariant, and its message names the invariant.
  - `unwrap` is only for tests.
  - A configuration with invariants, such as a TPI cycle that must not be 0, gets a validating constructor before it becomes configurable.
- Conversions say what they do:
  - lossless ones are `From` (lint `cast_lossless`);
  - fallible ones are `try_from`, saturating where a saturated value is the right answer;
  - a sign reinterpretation is `cast_signed` / `cast_unsigned`;
  - a 32-bit value splits into words with `to_be_bytes`.
  - An `as` that narrows is left only where the bound is known and a check would cost (per pixel, in `const`), and it carries an `#[expect]` whose reason names the bound.
- `unsafe` is forbidden on the host. In firmware it is denied, and each site that needs it carries `#[expect(unsafe_code, reason = "…")]` and a `// SAFETY:` comment.
- A lint is set aside only by `#[expect(lint, reason = "…")]`, never `#[allow]` (lint `allow_attributes`), so one that no longer applies warns.

**Performance (the targets are microcontrollers)**

- No heap in `crates/` or firmware. Buffers are fixed and sized from protocol constants (`MAX_ADU`, `MAX_READ`).
- Borrow, do not copy. A received frame is read from the `Receiver` that assembled it (`Receiver::frame`).
- What the spec makes knowable at compile time is computed in a `const`, with `const` asserts for every layout assumption. Examples: `HOT_SOURCES` and the header assert in `heatbus_node::poll`. Paths run for every byte or every poll do no string lookups and no searches that could have been precomputed.
- Integers on the wire and in stored state. Floats only inside control maths; the RP2350 has an FPU.
- Firmware tasks never block. Neither does logging (defmt-rtt non-blocking, see below).

**Docs and tests**

- Every public item has a doc comment (lint `missing_docs`). It gives units and § references, and says why when the code alone does not.
- A model's behaviour is tested on the host through the wire, master codec → `serve` → model, as the `room_unit` and `poll` tests do. A bug gets a regression test before its fix.
- Firmware glue cannot be tested on the host, so it stays thin. Its bench README says how it is verified.

**Done means**

- Both workspaces pass `cargo fmt --check`.
- They show zero warnings under `cargo clippy` (host: `--workspace --all-targets`; firmware: `--release`).
- `cargo test` passes on the host, and `cargo build --release` in `firmware/`.
- `python3 tools/bench/test_b1_timing.py` passes when the bench scripts change.
- The docs that describe the change are updated in the same commit: this file, the README, the bench READMEs, and the design document where the owner decided something.

The lint list in both workspace manifests enforces part of this:
- clippy's pedantic group, less `must_use_candidate`, `missing_errors_doc` and `missing_panics_doc`;
- from the nursery, `missing_const_for_fn`, `or_fun_call` and `useless_let_if_seq`;
- from the restriction group, `unwrap_used` (tests may unwrap, `clippy.toml`) and `allow_attributes`.

Add to the list rather than adding `#[expect]`s.

## Firmware notes (embassy-rp 0.10, RP2350)

- `BufferedUart::flush()` returns once the bytes are in the TX FIFO, not on the wire. Before dropping an RS-485 direction pin, poll `busy()`.
- RX reaches software in bursts: the interrupt fires at 28 bytes in the FIFO, or after 32 bit-times of silence. A frame still arriving can look silent for 28 characters (29 ms at 9600). That is why frames end by length, and why resynchronising waits 50 ms.
- The UART init leaves the RX pad without a pull. A transceiver whose receiver is off while it transmits (DE and /RE tied) floats RO, so the firmware pulls RX up.
- `read_ready()` sees neither a pending RX error nor bytes still in the FIFO. Drain with `poll_once(read)`.
- After a software reset (`cmd = reboot`, or the watchdog), the UART reads one stray byte during init. The PC side confirmed the byte is not on the bus. Its cause is not pinned down: driving RSE low before the UART init did not stop it. Start-up drops all input for the first 5 character times.
- `probe-rs run` ends with "Exception" on any target reset unless `--no-catch-reset` is set, which the runner in `firmware/.cargo/config.toml` does.
- **The PIO UART (coordinator, `firmware/coordinator/src/rs485.rs`)** uses copies of embassy-rp's 8N1 programs, because the line needs their state machines:
  - The transmitter's sticky stall flag (FDEBUG TXSTALL, `tx().stalled()` reads and clears it) marks the start of the last stop bit. It is cleared once the machine holds the last byte; the direction pin drops one bit after the next stall.
  - The `pull side 1 [7]` puts one bit of idle line between RSE rising and the first start bit.
  - The receiver is disabled while transmitting, then restarted, its FIFO cleared, and jumped to its program's start.
  - A framing error sets `irq 4 rel`, which is flag 4 + the state machine's index.
  - `make_pio_pin` leaves the pad without a pull, so the RX pull-up is set through `pac::PADS_BANK0`.
  - On the bench (2026-12-07): RSE rises 107–115 µs before the first start bit, falls 8–18 µs after the last stop bit, and the receiver hears no echo.
- **Attaching probe-rs can halt the core briefly,** and the RP2350's timer stops with it. On the bench (2026-12-07), an attach in the middle of a transaction cost the coordinator one reply: a timeout, then a good retry. Do not attach during a test that counts retries.
- **defmt-rtt must not block.** probe-rs switches RTT to blocking mode when it attaches. If the probe then drops (a cable knocked loose, probe-rs killed), the 1 KiB log buffer fills and the next log call spins forever in a critical section. The bench showed it: the hang came after about 110 transactions, and the watchdog reset the unit. Every firmware that logs over RTT enables defmt-rtt's `disable-blocking-mode`. It never waits, but once its ring is full it writes over lines the host has not read yet, and the host loses everything since its last read. The first coordinator run on the bench lost its first full read's register list that way, about 2 KiB written at once into the default 1 KiB ring. The ring is therefore 8 KiB (`DEFMT_RTT_BUFFER_SIZE` in `firmware/.cargo/config.toml`), above the largest burst.
- **The ring's reader runs in an interrupt executor** (`firmware/ui-bench/src/knob.rs`, SWI_IRQ_0 at priority 2, `executor-interrupt`). In thread mode, beside frames that take up to 36 ms to draw, it missed 180 of 1,350 contact readings in a quick turn and dropped clicks (bench, 2026-12-11). It waits for each contact to leave its last level (`wait_for_low`/`wait_for_high`), which returns at once if it already has, not for an edge, which a change just before the wait would miss. The room unit's firmware should read its ring the same way.
- **embassy's thread executor never sleeps on the RP2350.** embassy-rp sets ACTLR.EXTEXCLALL, which routes exclusive accesses through the global monitor, as atomics between the cores need. Each pass of the executor's loop takes its run queue with an atomic swap, which sets the core's own event, so the `wfe` after it returns at once. On the bench (2026-12-11) such a loop woke 15 million times a second, and a spinning core slowed the other's drawing by 8 %. The interface bench's second core therefore runs no executor: it draws in a loop of plain loads and `wfe` (`firmware/ui-bench/src/painter.rs`), and the channels it takes jobs from lock with the SIO spinlock, without exclusives. Core 0 sleeps under `heatbus_rp::executor` in every firmware (`firmware/rp/src/executor.rs`): embassy's raw executor polled in thread mode, sleeping with `wfi`, which events do not end, until its pender's interrupt (`SWI_IRQ_4`) marks it woken. The mark is checked with interrupts masked, so no wake falls between the check and the sleep. Each core has its own NVIC, so a task must be woken from core 0: a waker run on core 1 would pend an interrupt core 1 never takes. On the interface bench at rest, core 0 wakes about 15 times a second (bench, 2026-12-11; die temperatures in `firmware/ui-bench/README.md`). The room unit and the coordinator run it too. On the bench (2026-12-14, after B2) they poll cleanly at protocol 1.1, and the room unit's reply comes 7.01–7.12 ms after a request, against 6.99–7.06 ms before (`firmware/coordinator/README.md`).
- **Erasing a 4 KiB flash sector stalls the chip for about 34 ms** (Pico 2, bench 2026-12-14), interrupts held off and the other core paused (embassy-rp's `Flash` runs it from RAM); a blank sector erases in 2 ms, so measure on a written one. Programming a 64-byte slot and reading it back takes 0.55 ms; a 256-byte slot, with the previous record read back first, 0.72–0.75 ms. At 9600 baud the UART's 32-byte FIFO holds 33 ms of input: a read request arriving during an erase is kept and answered late, but a longer write could overflow it. The room unit therefore saves between the coordinator's cycles (`heatbus_rp::store`).
- **Frames that two cores draw into start on 32 bytes** (`heatbus_display::frame::Frame`). The RP2350 stripes its SRAM a word to each of 8 banks, so how often the cores meet in a bank depends on how far apart their frames lie, modulo 32 bytes: a build whose frames had moved by 8 bytes drew transitions 1.5 ms slower on average (bench, 2026-12-11). A timing change after an unrelated edit may be layout, not code.
- **rp-pac's `SWI_IRQ_5` does not exist.** rp-pac numbers the RP2350's spare interrupts 47 to 52, but the chip has lines 0 to 51. Line 52's enable bit reads back 0, and pending it does nothing. An executor on it was never polled, and the board hung before its USB came up (bench, 2026-12-11). Use `SWI_IRQ_0` to `SWI_IRQ_4`.
- **The AMOLED board has only USB,** so its firmware carries the log and picotool's reset interface itself (`firmware/amoled-board`: `src/usb.rs`, `src/log.rs`). What the bench taught (2026-12-10):
  - picotool finds a running device only under 2e8a:0009 (RP2350) or 000a, and sends its reset as a *class* request to the interface (class 0xFF, subclass 0, protocol 1), not a vendor request. The reboot goes through the boot ROM with `NO_RETURN_ON_SUCCESS`, as the Pico SDK does.
  - `picotool load -f` follows the board through the reboot by its USB serial number, so the firmware's serial is the chip id in hex, as the boot ROM gives it. `-f` goes after the file name.
  - Linux reads a CDC-ACM IN endpoint only while the tty is open. A packet armed at enumeration never reached the first opener, and the start-up log was lost. The log task now arms packets only while DTR is set, from 100 ms after it rises, and ends a full 64-byte packet with a zero-length one.
  - A panic saves the unread log in `.uninit` RAM and reboots; the next run sends it first.

## Order of work (§16) and state

1. ✅ Pico 2 as a Modbus RTU slave; `mbpoll` reads it over USB ↔ RS-485 (B1, slave side). Tranche 1. **Done on the bench (2026-12-04):** reads, writes, clamping, holds, exceptions and `cmd = reboot` behave as specified. The logic analyser shows the B1 timing passing over 122 transactions: gap before the reply 6.97–7.09 ms (≥ t3.5), driver released 10–132 µs after the last stop bit, no gaps inside replies, no echo. Results are in `firmware/room-unit/README.md`.
2. Sensors, the round AMOLED with touch, encoder, the interaction state machine (§9.5); B7, B8, B9, B10. Tranches 2–3, ordered 2026-12-07. The display is a round 466×466 AMOLED (owner, 2026-12-07), 1.75" across (owner, 2026-12-14; the bench board is still the 1.43"): a full 16 bpp frame (434 KB) does not fit beside the firmware, so drawing is partial or through a 4-bit frame (§7.1, a proposal). Touch is a second input; the §9.5 state machine is unchanged. **On the bench (2026-12-10):** `firmware/display-bench` drives the panel and the touch layer of Waveshare's board, revision V2.0 (FT6146 touch at 0x38). Fills and the test pattern show, a full 16 bpp frame takes 12.8 ms at 75 MHz, and a touch leaves a dot under the finger. Results are in `firmware/display-bench/README.md`. `firmware/ui-bench` runs the room unit's model, the §9.5 state machine and the screens (`heatbus-display`) on that board, driven by touch or keys typed into its USB serial port: every state and both timeouts behave as specified from the keys, a frame takes 18–28 ms to draw and 10 ms to send. Since then (owner's review, 2026-12-10): pages of readings by swipe, TIMER for a running hold (END, ∞), and the panel fading in and out; also verified from the keys. Then holds chosen at the wall in every zone, a clock and when a hold ends; verified from the keys, and the owner's first touches work, though a swipe that starts near the side edge can read as the ring. Then (owner, the same day) a hold button in ADJUST, the first detent only showing the setpoint, half-hour hold steps, and Polish on the glass. Then (owner, the same day) motion: figures roll and the ring glides, and only what changed is drawn and sent; a detent takes about 13 frames of at most 8 ms (18 ms where every glyph slides). Then transitions: pages slide, other screens fade into each other, at 60 fps from two frames composed as they are sent; the owner finds motion and transitions phenomenal, smooth and without tearing (2026-12-10). Then (owner, the same day) the date on home, the glass's appearance chosen by the coordinator (language, clock and date shown, their formats, the accent colour), and a warning while the coordinator is silent; verified from the keys. Then (owner, the same day) readings far off in red, and the baseline never held at the wall. Then (owner, the same day) a turn left alone applies as a tap would, a change during a hold keeps the hold's end, and the hold button is a clock rather than a word; during a hold, home's setpoint reads on in two lines, until when and what then; TIMER has a button that ends the hold (ZAKOŃCZ in an outline, which the owner likes); home's ring shows the room's temperature too. Then (owner, the same day) the condensation guard on the glass: ADJUST marks its floor and warns below it, home marks a setpoint below it; verified from the keys. Results are in `firmware/ui-bench/README.md`. Then (2026-12-10) `heatbus-sensors`, the room unit's sensors as sans-I/O drivers tested on the host (the gas index against Sensirion's reference C on the same signals), read by the interface bench from the board's I²C, which the touch controller shares (`heatbus_amoled_board::i2c`); its README has the wiring. On the bench (2026-12-10) all five sensors, on a breadboard from the board's SH1.0 I²C connector (the SCD41 on 3.3 V, through its unit's own regulator), were found at once and measured for 5.5 minutes without a failure, touch working throughout; the CO₂ read 2000–3000 ppm with someone at the board and fell to 674 ppm with the window open and nobody near, so it follows the room; whether it reads true is for B9's side-by-side check. Then (2026-12-11) the ring: an EC11 on the board's UART connector, decoded by `heatbus_node::room_unit::knob`, one detent a click, 20 to the turn; read in an interrupt so that drawing cannot delay it, quick full turns count 20 (owner: "knob works perfectly now"); the drag round the glass is gone. A turn in the dark wakes straight into ADJUST (owner). With the ring, sensors and touch all in use for 3 minutes, no sensor reading was missed; frames took up to 24 ms while figures rolled in a quick turn (40–60 fps). Then (2026-12-11, owner: make it faster) the shapes without a division or a root per pixel, and both cores drawing, every other row each: a whole screen takes 8.6–10.9 ms (was 21–27 ms), and every frame of a turn or a swipe fits 60 fps. Then (owner, 2026-12-11) ADJUST shows the setpoint in effect once the candidate differs from it. Then (2026-12-11, owner: the spinning core wastes power and warms the board) core 0 sleeps when idle, in every firmware (`heatbus-rp`): it wakes about 15 times a second at rest instead of 15 million, and the die runs about 0.5 K cooler; frames draw as fast as before. Then a 16.7 h run (2026-12-11/12): every sensor summary of 6,001 on time, no sensor failure, no phantom touch overnight. **The panel becomes 1.75"** (owner, 2026-12-14; §7.1): the wall boxes' opening is about 60 mm, and the 1.43" felt small. The 1.75" keeps 466×466 and the CO5300, so the frame, the drawing and the panel code stay as they are. Its bench board, Waveshare's RP2350-Touch-AMOLED-1.75, is being ordered (owner, 2026-12-14). By Waveshare's schematic:
   - the panel is on GPIO 10–17 (CS, SCLK, D0–D3, RESET, TE) and takes only 3.3 V;
   - touch is a CST9217, which needs a driver, with INT on GPIO 22 and RESET on GPIO 23;
   - its I²C is on GPIO 6/7, shared with the board's AXP2101 PMIC, IMU, RTC and audio codec.

   `heatbus-amoled-board` gets its pins from that. Touch thresholds are in pixels, which are 1.22 times larger on the bigger glass, so the swipe's and tap's feel wants a check by finger. In production the room unit carries the bare panel on a board of its own, not a development board.
3. Coordinator as master on a **PIO** UART at 1 Hz: short block, full block on `change_counter`, error counters (B1, master side). Tranche 4. **Moved ahead of step 2 (owner, 04.12.2026):** tranche 1 already has what it needs (a second Pico 2 H as the coordinator, the third as its debug probe, a second 4777), while step 2 waits for tranches 2–3. First the poll loop as a host-tested model developed against `node-sim` (done: `heatbus-node::poll`, run in real time by `heatbus-modbus-cli poll`), then the PIO UART on the bench. **On the bench (2026-12-07):** `firmware/coordinator` polls one room unit from PIO0. The room unit has a bench knob on GP15 to move `change_counter`. Tests 1–5 and the two-sided analyser capture pass. Overnight, 24,720 polls had one retry, caused by attaching the debugger. The bench found two firmware bugs, both fixed: the defmt RTT ring was too small, and a stale device's garbled full read was not retried. The results are in `firmware/coordinator/README.md`.
4. 74HC595 → MOSFET → actuator, NO and NC, inrush logging (B3); failsafe relay and type detection (B5), DS3231 holdover (B6), PSU test (B4).
5. 30 m of cable beside a loaded 230 V cord for a weekend (B2). **Length done, 2026-12-10 to 12-14:** the coordinator and room unit of step 3 on 30 m of OWY 4×0.75, coiled, from that evening on a PC's power strip. 352,021 polls in 97.8 h, none failed. Both retries came when a debugger attached. **The 230 V part waits** (owner, 2026-12-14: no setup for it now). The cable was coiled, not laid along a loaded cord. Results are in `firmware/coordinator/README.md`.

Hardware-free groundwork (done before step 1): spec + generator, `protocol`, `control`, `node`, `node-sim`, all with host tests.

## Design gaps found while implementing

The owner decided the earlier items on 04.12.2026, and the design document records them (§4.5, §5.2, §5.4, §5.6, §5.7, §12.4, §12.7, §13.11), including how the room-unit port is polled, how versions work, and how releases spread down the tree. Still open:

- **The coordinator's write path (§4.5, §4.6, §9.1), `heatbus_node::poll::writes`, built 2026-12-14:** the coordinator keeps on each unit what it is told to keep, in four groups: the policy (`setpoint_min`, `setpoint_max`, `override_duration`, `override_permanent`), the appearance (`language` to `accent`), the condensation floor, and the clock. Proposals:
  - after each cycle's reads, every group whose registers differ from the mirror is written, one 0x10 request per run of adjacent registers. The full block is then read once more in the same cycle, so the mirror shows what the device holds (§4.6: until then the write is pending, and the mirror keeps the device's value);
  - a write refused with an exception is not tried again until what is wanted changes; one accepted but not held is tried again after 30 s at the soonest; both are events;
  - nothing is written to a unit that is stale or not yet read in full, nor registers its minor lacks;
  - **`pending_flags` (§5.7)**: one bit per group, for the selected device, in the order above, then a fifth for a setpoint command on its way (`writes::Pending::bits`). The register is itemised with the coordinator's slave side.

  The setpoint is not kept, which would undo every change made at the wall (§9.1): HA's and the schedule's changes go down once, as commands (`heatbus_node::poll::commands`, built 2026-12-14): a new baseline, a hold (value and length in one request), or the end of a hold. Proposals: a command is written after the kept groups (so new limits apply first) and read back in the same cycle; it waits while the unit cannot be reached, a newer one of its kind replacing it; one that waited is dropped, as an event, if a full read shows the unit's setpoint changed meanwhile (`setpoint_version` moved: the wall, a hold ending, a restart), since the coordinator cannot tell which came later and the unit holds the authority; one whose reply was lost ends when a full read shows it applied, or is sent again. `modbus-cli poll --setpoint`, `--hold`, `--end-hold` pass them on. The coordinator firmware has no source of commands until its uplink.

  The coordinator firmware keeps the spec's defaults until it stores a configuration of its own, plus the floor. On the bench (2026-12-14) a build keeping English and blue switched the unit over with one write, read back in the same cycle, and the default build switched it back (`firmware/coordinator/README.md`).
- **The settings in flash (§12.1, §12.3, §12.8), `heatbus-store`, built 2026-12-14:** the owner chose the microcontroller's own flash over an external EEPROM, a write that always leaves the old value, and our own journal over `sequential-storage` (14.12.2026, Q28). Each save appends a record (sequence number, length, payload, CRC-32) in a fixed slot of a two-sector region; the newest whose checksum holds counts; the other sector is erased only once the active one is full. It has no I/O, so the host tests cut the power at every byte. The owner asked for the whole shape of what both boards store first, flexible for updates (14.12.2026). Proposal, built (§12.8):
  - **NVM area:** the flash's last 256 KiB on every board (`heatbus_rp::store::AREA`, out of the image in `memory.x`), 32 regions of 8 KiB, region 0 last; a region keeps its place and slot size for good. Room unit: region 0, 256-byte slots. Coordinator: region 0 the house (1 KiB slots), region 1 + k zone k (1 KiB).
  - **Payload:** a format byte, then entries of a u16 tag, a u16 length and the value (`heatbus_store::entries`). A tag keeps its meaning for good; a value is taken only at its length and if valid. A save carries over every entry of the previous record it did not write (`Writer::carry`), so a rollback keeps a newer firmware's settings. A record of a newer format is never written over.
  - **Tag spaces** (`heatbus_node::stored`): `0x0000–0x0FFF` the device's own register by address, `0x1000–0x1FFF` a room-unit register as a coordinator keeps it, `0x2000` up items with no register (so far `CONDENSATION_MARGIN`).
  - The room unit stores its NVM registers (`room_unit::nvm`), 2 s after the last change and once the bus has been quiet 200 ms; the coordinator its house and zone 0 (`heatbus_node::config`), the defaults stored at its first start so that an update which changes a default does not change a running house. Nothing changes the coordinator's configuration yet: the USB console (§12.5) is the obvious first writer.
  - On the bench (2026-12-14): a save takes 0.55 ms in 64-byte slots, 0.72–0.75 ms in 256-byte ones with the previous record read back; an erase 34 ms; no poll was lost (`firmware/room-unit/README.md`, `firmware/coordinator/README.md`).
- **The screens (§9.5, §7.1), `heatbus-display`:** the design gives the states but not their look. The owner likes the look (2026-12-10), and asked for a clock and for the hour a hold ends. The owner also confirmed the motion (figures rolling in 180 ms, up as they rise, only the changed digits; the ring's moving end gliding in 220 ms; both easing out) and the transitions (pages sliding through a round window inside the ring in 280 ms, the ring, clock and dots fading; other screens fading in 200 ms; waking and going dark only by brightness) on the bench, 2026-12-10; not yet in the design document. The layouts, the stroke font, the colours (white for what is measured, the accent, amber by default, for what can be set or is not confirmed yet), the gauges' scales and comfortable bands, the fade's timing, the clock at the top of every lit screen, the date below it on home, during a hold "◷ DO 05:47" (until) and, dimmer, "POTEM 20,0°" (then) under the setpoint, reading on from it so that each of the three temperatures says what it is (owner, 2026-12-10: "→ 20,0°" was not explicit enough), the hold button's clock and place, TIMER's end button (its word and outline confirmed by the owner, 2026-12-10), home's ring with the room's large white dot and the setpoint's smaller amber one inside it where they meet, the small clock before the hold's end, ADJUST's setpoint in effect once the candidate differs from it (in grey under the figure, struck through as a price tag strikes out the old price, owner, 2026-12-11, after TERAZ, now, read as the room's temperature; and a grey dot just inside the ring; owner, 2026-12-11: ADJUST did not show what the setpoint was), the Polish and English words themselves, and the warning while the coordinator is silent (a sign before the clock, BRAK ŁĄCZNOŚCI on home where the date goes, after `LINK_LOST_S`, 10 s without a request) are still proposals; `cargo run -p heatbus-screens` draws them for review.
- **The glass's appearance (owner, 2026-12-10: the date on home, configurable, defaults by language; a colour scheme):** proposal: provisional registers in protocol 1.1, each 0 for the default, the coordinator writing them: `language` (Polish, English), `clock_show` (date and time, time, neither), `time_format` (the language's, 24 h, 12 h), `date_format` (the language's, or one of six presets: CZ 10 GRU, CZ 10.12, 10.12, 10.12.2026, 2026-12-10, CZ GRU 10), `accent` (amber, blue, green, rose, violet). Presets rather than custom templates, which would need a string type in the spec and its generator. - **Readings far off (owner, 2026-12-10: Claude chooses, thresholds hardcoded):** proposal: a palette per screen. A reading page whose value is far off shows its figure and dot in the accent's values, and asks for red as its accent (`heatbus_display::screen::tint`), so no colour loses anti-aliasing levels. Far off: humidity under 30 % or over 70 %, CO₂ over 1500 ppm, the VOC index over 250; pressure and NOx never. Home does not show it yet.
- **The condensation guard on the glass (§10.5; owner, 2026-12-10: a warning that the setpoint is below the dew point, and what the protection heats to; the coordinator decides; a switch, on by default, and a margin, per zone; words only on ADJUST, an icon on home, a mark on the ring, the look left to Claude):** proposal: the coordinator writes its floor, the dew point plus the zone's margin rounded up to 0,5 °C, to `condensation_floor` (0x0048, provisional, protocol 1.1, 0x8000 while its guard is off; not stored, not counted, cleared by a reboot), and regulates to the higher of that and the setpoint. The unit only shows it, and not while the coordinator is silent: ADJUST marks the floor across the ring, and a candidate below it turns ADJUST red with "💧 GRZEJE DO 19,5°" (heats to) and "RYZYKO KONDENSACJI" (condensation risk) above the figure; a setpoint below it turns home red, the setpoint dimmed and struck through and the floor after it behind a drop ("17,0°  💧19,5°"; owner: home must say what the room will be, and that the setpoint is ignored), and the mark on the ring. Rounding up to the half degree and the switch per zone differ from §10.5 (rounded to 0,1 °C, every zone always). The coordinator's side is built (2026-12-14): the floor comes from the room's temperature and humidity in the mirror (`heatbus_control::condensation::glass_floor`). It steps up at once, but down only once the dew point plus the margin is 0.1 K below the step, so a reading on a step does not make the mark flicker (a proposal). The coordinator firmware writes it with the guard on and 5,0 K, constants until it stores a configuration; the bench room unit has no sensors, so there it shows none.
- **The clock (§8.1, §9.5):** the room unit has no clock of its own. Proposal: the coordinator writes the local date and time to `local_time` (provisional, one 32-bit register, seconds since 2000-01-01 00:00 local time, 0xFFFFFFFF hides the clock), and the unit counts on from its uptime. Built with the write path (2026-12-14): it is written when a full read shows the unit's clock unset or more than 2 s off, so a unit just seen or rebooted shows the time within a cycle of its first full read, and summer time or a corrected coordinator clock reaches it within 30 s. Until 2026-12-14 it was minutes and a separate `local_date`; minutes made a coordinator wait for the start of a minute, up to a minute with no clock after a power cycle (owner: bad design). `modbus-cli poll --clock` keeps it from the PC's time; the coordinator firmware has no clock yet (the DS3231 and SNTP, §8.1), and the interface bench takes the PC's time from `ui_console.py`.
- **The interaction state machine (§9.5), `heatbus_node::room_unit::interaction`:** the owner decided on 2026-12-10, not yet in the design document: the ring always sets the temperature, on every page; a swipe turns the pages; a press on home during a hold opens TIMER, where the hold is changed or ended (END), and its button, ZAKOŃCZ (end) at the bottom, ends it, so a newcomer finds how (the owner found turning down to END and the long press hidden); a hold can be chosen at the wall in every zone (an evening's 8 h at 18 °C): ADJUST shows a hold button that leads to DURATION, a clock rather than a word (owner, 2026-12-10, who found CZASOWO odd), and a press confirms with the zone's default, for good where `override_duration` is 0; where the default is a hold, ∞ is offered only where `override_permanent` allows it (provisional, default off) and never by a timeout; the first detent from DISPLAY only shows the setpoint in ADJUST; a turn in the dark wakes straight into ADJUST, its first detent likewise only showing the setpoint, and a tap wakes to home (owner, 2026-12-11, with the real ring); left alone for 4 s (8 s until 2026-12-14, owner: too long; 5 s still a tad), ADJUST and TIMER apply what they were turned to, as a tap would (§9.5 dropped it; DURATION already applied its length), so someone who turns the ring and walks away gets what they turned to, and turning back or a long press cancels; hold lengths step by 30 min from 30 min to 12 h (§9.5 had 1 h steps above 3 h); the baseline is never held at the wall (owner, 2026-12-10, confirmed 2026-12-11): a hold is a departure from the normal temperature, so at the baseline the hold button is grey and does nothing, and a tap ends any hold (ADJUST shows KONIEC first). Still proposals, listed in the module docs: during a hold, a change at the wall is a change of the hold, its new value until the same end (the owner's leaning, 2026-12-10, who saw a turn end a hold where the default is for good): ADJUST shows that end above the figure, or KONIEC where a tap ends the hold, and the hold button starts DURATION at the time left; a long press in IDLE only wakes, to home; a long press while adjusting also drops the candidate; a detent adds 0.5 °C without rounding to the half degree first; DURATION starts at `override_duration`, or 2 h where that is 0, and its timeout applies the length shown (§9.5: the default); TIMER starts at the time left; the pages' order, wrapping round, and waking at home; a press on any other page only keeps the screen awake.

- **Schedules (§8.2, §8.6; owner, 2026-12-11), not built:** fine control, each zone a setpoint for every hour of every day of the week, possibly every half hour, kept by the coordinators; and the glass always tells the truth: during a hold, POTEM (then) is the setpoint when the hold ends, not now's, and the home screen shows the next scheduled change if it fits. Proposals in the design document:
  - half-hour cells, one byte each (0–250 = 5.0–30.0 °C);
  - the coordinator writes each unit the next 24 h as 48 such cells, plus `setpoint_source`;
  - in an Auto zone a wall change is never a baseline change, but a hold, until the next scheduled change where the default is for good;
  - once schedules run, the hold button at the baseline lights where a scheduled change falls within the hold, and a tap there still means "apply normally";
  - the next change as one dim line under the setpoint ("18,0° OD 22:00").

  Until the coordinator has schedules the baseline does not move on its own, so today's display is true.
- **Setpoint limits (§9.3; owner, 2026-12-14: configurable, per room unit or in the coordinator?):** `setpoint_min`/`setpoint_max` are already the room unit's registers, in its NVM, and it enforces them on its own. Proposal:
  - each zone's limits are kept by its coordinator, in NVM, set from the admin page or HA, and written to the unit like the schedule, which keeps its copy;
  - a house-wide value is only the template for a new zone, never a second layer at run time, so no rule has to say which one wins;
  - the absolute 5.0–30.0 °C stays fixed in the protocol.

  The default stays 5.0–30.0 °C (owner, 2026-12-14), as `spec/registers.toml` has it; a zone is narrowed in its configuration. Open: whether the schedule keeps within the limits (§8.2). The coordinator keeps a zone's policy on its unit through the write path (2026-12-14); until it stores a configuration, the spec's defaults. On the interface bench, which has no coordinator, the console sets them.
- **The room unit's case and ring (§7.3, §7.5; owner, 2026-12-14):** decided: the 1.75" panel in a slim 53 mm brushed aluminium ring that turns, set in a frame of a standard 55 mm switch series. The particle sensor, if fitted at all (its fan's noise decides, B10), shares that unit in a double frame instead of a case of its own. Proposals, to test on a printed prototype (B11): the ring on a thin 6707 bearing behind the glass, its clicks from small magnets passing steel screws, 20, 24 or 30 a turn, and two Hall sensors over the same magnets as the two contacts. A click is then half a quadrature cycle, where the EC11 has a whole one; `heatbus_node::room_unit::knob` already decodes both. The particle sensor has no driver and no registers yet.
- **The sensors (§7.2, §7.5, §11.2), `heatbus-sensors`:** proposals: the SHT45, BMP390 and APDS-9960 read every second, the SGP41 every second too (Sensirion's gas index is tuned for 1 s; its heater then stays on, about 10 mW by Sensirion's figures, against §7.5's ~5 mW for the four sensors: to measure with the INA226), the SCD41 in low-power periodic mode as §11.2 says. The SCD41 is compensated with the BMP390's pressure (`set_ambient_pressure`, which overrides the altitude) rather than the altitude §11.2 asks for, so the house's altitude stays out of the firmware and its configuration; until the first pressure it assumes sea level. A sensor is looked for four times, a second apart, before it counts as missing (`sensor_flags` low byte); a failing one is retried each second, its values hidden while it fails (high byte). Lux from the APDS-9960's channels uses Broadcom's DN40 formula with the TCS3472's coefficients, an approximation to calibrate against a lux meter. The interface bench reads them on the AMOLED board's I²C (`firmware/ui-bench/README.md`, wiring and checks 26–29); first run there 2026-12-10, results in that README.

When the code needs something the design leaves open, add it here and in the design document as a proposal, and remove it once the owner confirms it.

## Later improvements (owner's wishes, not scheduled)

- **Custom date and time templates** (owner, 2026-12-10: keep the presets for now): a template such as "%a %d %b" in place of `date_format`'s presets. It needs a string register type in the spec and its generator, a length limit, and validation on write.
- **ADJUST's way in and out** (owner, 2026-12-14): ADJUST fades in and out like other screens (200 ms). That is fine, but something smoother would be nicer. One idea to start from: home's setpoint grows into ADJUST's figure on the first detent, and the applied value shrinks back into its place on home, instead of a cross-fade. The scenes already animate figures and fades (`heatbus_display`), so the motion would be a new transition between two scenes.
