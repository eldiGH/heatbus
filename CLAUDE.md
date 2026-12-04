# heatbus — project orientation

**heatbus** is firmware and host tools for zoned underfloor heating. **Coordinators** sit at the manifolds: they drive the actuators and run the control loop and the schedule. **Room units** sit in the wall boxes: sensors, a setpoint knob, a display. Every link is point-to-point RS-485 carrying **Modbus RTU, 9600 8N1**. Coordinators form a tree; the root one publishes to MQTT for Home Assistant. Heating never depends on HA: every coordinator regulates on its own NVM setpoints and schedule.

## Ground rules

- **This repository is public, and everything in it is in English**: code, comments, commit messages, docs, this file.
- **Only code lives here.** The design document is in the owner's private repo (its path is in `CLAUDE.local.md`, which is gitignored). `§` numbers in this repo refer to that document. Read the relevant section before changing behaviour it decides. The owner allows editing it (04.12.2026). Use that to record measured results and the owner's decisions, in the document's own conventions:
  - dated `[DECIDED]` and `[VERIFIED]` tags;
  - dates as dd.mm.yyyy;
  - a dated entry in the revision note.

  Choices made in code stay proposals there until the owner confirms them. Never commit in the owner's repository unless asked.
- **Keep house-specific facts out of the repo**: street address, people's names, host names, network addresses, the location's altitude. Anything like that becomes configuration, supplied at run time or in NVM.
- **The design decides, and the code follows.** Where the code needs something the design leaves open, make the smallest reasonable choice, mark it `provisional = true` in `spec/registers.toml` (or say so in a doc comment), and tell the owner. Do not fill gaps silently.
- Licence: **MIT OR Apache-2.0** (owner's decision, 2026-12-04; closes the `[TODO]` in §12.2). It is set once per workspace (`[workspace.package] license`), and every crate inherits it with `license.workspace = true`, new crates included. The copyright holder is "The heatbus authors", with no personal names.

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
│   └── node/                # heatbus-node — no_std device models: the room unit's register bank and behaviour, shared by firmware and node-sim;
│                            #   the coordinator's room-unit port poller (hot/cold polling, mirror, staleness, link counters)
├── tools/
│   ├── regen/               # heatbus-regen — the generator: spec → crates/registers/src/generated.rs + docs/registers.md
│   ├── serial/              # heatbus-serial — serial ports and pseudo-terminals, shared by the host tools
│   ├── node-sim/            # heatbus-node-sim — a simulated room unit on a pseudo-terminal or a real serial port
│   └── modbus-cli/          # heatbus-modbus-cli — host Modbus master: registers by name, and the coordinator's poll loop
├── docs/registers.md        # GENERATED register reference (do not edit)
└── firmware/
    └── room-unit/           # heatbus-room-unit — RP2350 room unit (step 1: Modbus RTU slave on UART1)
```

`heatbus-node` is not in the §12.2 sketch. It exists so the firmware and `node-sim` run the *same* room-unit model: a simulator with its own copy of the register semantics would drift from the device, the problem the spec file exists to prevent. Firmware is a thin I/O shell around it.

Still to come, per §12.2: `crates/sensors`, `firmware/coordinator`, `tools/replay`, `tools/calibrate`. `tools/serial` is not in the sketch: it holds the port code `node-sim` and `modbus-cli` share.

## The register map

- `spec/registers.toml` is the only place the map is written down. After editing it, run `cargo run -p heatbus-regen`; it rewrites `crates/registers/src/generated.rs` and `docs/registers.md`. `cargo test` fails while either is stale (`tools/regen/tests/fresh.rs`). Never edit the generated files by hand.
- Registers marked `provisional` are choices made in code where the design was silent. They are listed in `docs/registers.md`, and they need the owner's confirmation before anything is deployed.
- `protocol_version` (`0x0000`) is bumped on any incompatible change to the map.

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
cargo run -p heatbus-modbus-cli -- -d PATH read|write|poll   # PATH: node-sim's pty, or /dev/ttyUSB0 for a real room unit
cd firmware && cargo build --release         # RP2350 firmware
cd firmware && cargo run --release -p heatbus-room-unit   # flash and stream defmt over the Debug Probe (probe-rs, chip RP235x)
```

- Toolchain pinned in `rust-toolchain.toml` (includes the `thumbv8m.main-none-eabihf` target).
- `cargo check` is not enough for firmware: `heapless` and `const` assertions fail only at codegen. Run `cargo build` before calling a firmware change done.
- Bench step 1 (wiring, mbpoll commands, what to check on the logic analyser): `firmware/room-unit/README.md`.

## Firmware notes (embassy-rp 0.10, RP2350)

- `BufferedUart::flush()` returns once the bytes are in the TX FIFO, not on the wire. Before dropping an RS-485 direction pin, poll `busy()`.
- RX reaches software in bursts: the interrupt fires at 28 bytes in the FIFO, or after 32 bit-times of silence. A frame still arriving can look silent for 28 characters (29 ms at 9600). That is why frames end by length, and why resynchronising waits 50 ms.
- The UART init leaves the RX pad without a pull. A transceiver whose receiver is off while it transmits (DE and /RE tied) floats RO, so the firmware pulls RX up.
- `read_ready()` sees neither a pending RX error nor bytes still in the FIFO. Drain with `poll_once(read)`.
- After a software reset (`cmd = reboot`, or the watchdog), the UART reads one stray byte during init. The PC side confirmed the byte is not on the bus. Its cause is not pinned down: driving RSE low before the UART init did not stop it. Start-up drops all input for the first 5 character times.
- `probe-rs run` ends with "Exception" on any target reset unless `--no-catch-reset` is set, which the runner in `firmware/.cargo/config.toml` does.
- **defmt-rtt must not block.** probe-rs switches RTT to blocking mode when it attaches. If the probe then drops (a cable knocked loose, probe-rs killed), the 1 KiB log buffer fills and the next log call spins forever in a critical section. The bench showed it: the hang came after about 110 transactions, and the watchdog reset the unit. Every firmware enables defmt-rtt's `disable-blocking-mode`, which drops log lines instead.

## Order of work (§16) and state

1. ✅ Pico 2 as a Modbus RTU slave; `mbpoll` reads it over USB ↔ RS-485 (B1, slave side). Tranche 1. **Done on the bench (2026-12-04):** reads, writes, clamping, holds, exceptions and `cmd = reboot` behave as specified. The logic analyser shows the B1 timing passing over 122 transactions: gap before the reply 6.97–7.09 ms (≥ t3.5), driver released 10–132 µs after the last stop bit, no gaps inside replies, no echo. Results are in `firmware/room-unit/README.md`.
2. Sensors, OLED, encoder, the interaction state machine (§9.5); B7, B8, B9. Tranches 2–3.
3. Coordinator as master on a **PIO** UART at 1 Hz: short block, full block on `change_counter`, error counters (B1, master side). Tranche 4. **Moved ahead of step 2 (owner, 04.12.2026):** tranche 1 already has what it needs (a second Pico 2 H as the coordinator, the third as its debug probe, a second 4777), while step 2 waits for tranches 2–3. First the poll loop as a host-tested model developed against `node-sim` (done: `heatbus-node::poll`, run in real time by `heatbus-modbus-cli poll`), then the PIO UART on the bench.
4. 74HC595 → MOSFET → actuator, NO and NC, inrush logging (B3); failsafe relay and type detection (B5), DS3231 holdover (B6), PSU test (B4).
5. 30 m of cable beside a loaded 230 V cord for a weekend (B2).

Hardware-free groundwork (done before step 1): spec + generator, `protocol`, `control`, `node`, `node-sim`, all with host tests.

## Design gaps found while implementing

The owner decided the earlier items on 04.12.2026, and the design document records them (§4.5, §5.4, §5.6, §5.7, §12.4, §13.11), including how the room-unit port is polled. Still open:

- **`pending_flags` (§5.7):** what a bit stands for. The register layout around it is fixed (`spec/registers.toml`, coordinator range `0x0500`); the meaning is decided with the coordinator's write path.
- **Version compatibility (§5.2, §12.7), proposed to the owner 04.12.2026:**
  - `protocol_version` as major.minor (`major << 8 | minor`, like `fw_version`). Major bumps when a register moves or changes meaning, minor when one is added. The coordinator accepts its own major. A register added in a later minor than the unit's counts as absent: a gap reads 0, which would pass for a value.
  - The header (`0x0000–0x0002`) and `cmd` (`0x0060`) never move, so any coordinator can identify any unit and update it over the bus.
  - A unit of another major is incompatible: not mirrored, not written, reported once with its versions. Its zone degrades by the failsafe ladder (§10.4) until the unit is updated. No translation of older majors unless a bump ever happens.

  `heatbus-node::poll` already reads the header before anything else and treats another `protocol_version` as incompatible; the value is still a plain `1`.

When the code needs something the design leaves open, add it here and in the design document as a proposal, and remove it once the owner confirms it.
