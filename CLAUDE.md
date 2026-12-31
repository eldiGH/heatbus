# heatbus — project orientation

**heatbus** is firmware and host tools for zoned underfloor heating. **Coordinators** sit at the manifolds: they drive the actuators and run the control loop and the schedule. **Room units** sit in the wall boxes: sensors, a setpoint knob, a display. Every link is point-to-point RS-485 carrying **Modbus RTU, 9600 8N1**. Coordinators form a tree; the root one publishes to MQTT for Home Assistant. Heating never depends on HA: every coordinator regulates on its own NVM setpoints and schedule. HA is a convenience on top (owner, 20.12.2026): everything can be set from the root's admin page, and nothing is built so that HA is required or the better way.

## Ground rules

- **This repository is public, and everything in it is in English**: code, comments, commit messages, docs, this file. The one exception is the words the room unit shows on its glass, which are Polish (owner, 2026-12-10) or English, as the coordinator chooses: all of them live in `heatbus_display::words`, each Polish word with its English meaning.
- **Only code lives here.** The design document is in the owner's private repo (its path is in `CLAUDE.local.md`, which is gitignored). `§` numbers in this repo refer to that document. Read the relevant section before changing behaviour it decides. The owner allows editing it (04.12.2026). Use that to record measured results and the owner's decisions, in the document's own conventions:
  - dated `[DECIDED]` and `[VERIFIED]` tags;
  - dates as dd.mm.yyyy;
  - a dated entry in the revision note.

  Choices made in code stay proposals there until the owner confirms them. Commit and push what a session changes in the owner's repository, in the same session and without asking (owner, 31.12.2026): the design document and any other file our work comes to change there, but only our own changes. Other uncommitted files and changes there are left alone.
- **Keep house-specific facts out of the repo**: street address, people's names, host names, network addresses, the location's altitude. Anything like that becomes configuration, supplied at run time or in NVM.
- **The design decides, and the code follows.** Where the code needs something the design leaves open, make the smallest reasonable choice, mark it `provisional = true` in `spec/registers.toml` (or say so in a doc comment), and tell the owner. Do not fill gaps silently: add it to its topic's file in `docs/notes/` and to the design document as a proposal, and drop the mark once it is confirmed. The owner does not review registers and proposals one by one, and trusts Claude's choice until something gets in the way (17.12.2026): choose, record it, go on, and ask only where a wrong choice would block work or be hard to undo.
- Licence: **MIT OR Apache-2.0** (owner's decision, 2026-12-04; closes the `[TODO]` in §12.2). It is set once per workspace (`[workspace.package] license`), and every crate inherits it with `license.workspace = true`, new crates included. The copyright holder is "The heatbus authors", with no personal names. The one exception is `crates/sensors/src/gas_index.rs`, a port of Sensirion's gas index algorithm, which keeps Sensirion's BSD-3-Clause notice; that crate's licence is therefore `(MIT OR Apache-2.0) AND BSD-3-Clause`. The Pico 2 W's Wi-Fi chip's firmware in `firmware/cyw43-firmware/` is Infineon's, committed as embassy distributes it, under the Permissive Binary License in its `LICENSE` (owner, 16.12.2026: commit it); it is data, not our code. `third-party/embedded-tls/` is a patched copy of that crate, Apache-2.0 (17.12.2026, a proposal). The admin page's bundle holds `smol-toml`, BSD-3-Clause, its notice at the bundle's head (21.12.2026, a proposal). The admin page's font, `admin-page/src/fonts/`, is Inter cut down, under the SIL Open Font License beside it (20.12.2026, a proposal).

- Git: keep the history clean. Commit at meaningful milestones, each commit building and passing `cargo test`, with a message saying what and why.

## How a session goes (owner, 17.12.2026; the review loop, 20.12.2026)

1. **Start** from `docs/notes/next.md`: suggest what to take, the owner chooses. Branch from an up-to-date `main`, one branch a session, named after its topic.
2. **Work** on the branch, in commits as above. Finish with everything under "Done means" passing, the notes and `next.md` updated, and what can be tried on the bench without hands tried. Then say that the branch is ready for review, what it changes, and what still needs the owner's hands.
3. **Review:** the working session (`heatbus-worker`) sends "ready for review: <branch> at <commit>" to the review session (`heatbus-reviewer`, another model; "In a review session", below), with what the branch changes, and ends its turn. Where no such session is listed, it tells the owner, who runs `/code-review` in a separate session.
4. **Fix** in the working session, on the review session's "review is in": read the file, check each finding first, then fix it (a bug gets a regression test first), or say there why not. Then send "ready for re-review: <branch> at <commit>", with a line per finding. This repeats, without the owner relaying, until the verdict is "ready to merge". Then the working session tells the owner what the branch changes, what the reviews found and what needs the owner's hands, and those tests follow.
   **Claude tests by itself** (owner, 21.12.2026): what a browser can show is tried by Claude, not left for the owner's hands: the admin page from the root on the bench, in the owner's browser (Claude in Chrome), with the session the browser already has, and put back after. Claude asks the owner for the password only where the browser is not logged in. Left for the owner is only what needs hands or eyes at the hardware.
5. **Merge** once the review is positive and the tests passed, without asking again: fast-forward `main` (merge `main` into the branch first where it moved), push, and see CI pass. The next session takes the next item.

**In a review session,** one named `heatbus-reviewer` or where the owner runs `/code-review`, do this without being told:

- A "ready for review" or "ready for re-review" message from the working session starts a review, without the owner asking. After a small fix, look at its commit only, and say so in the file.
- Review the whole branch against `main`, not only its last commit or what is uncommitted, unless the owner names another target.
- Change no code, commit nothing, and leave the bench alone, unless the owner asks for fixes (`--fix`).
- Save the findings to `notes.local/reviews/<branch>.md` (a `/` in the branch's name becomes `-`), besides showing them. First the commit reviewed and the verdict: ready to merge, or not yet. Then each finding, worst first: the file and line, what goes wrong and when, how sure you are, and a suggested fix. Write the file also where nothing was found. A second review of the branch goes below the first, with its date.
- End by sending "review is in" to the working session, with the commit, the verdict and a line per finding, and by telling the owner the verdict. Where the working session cannot be reached, the owner says "review is in" there.
- Between the two sessions only "ready for review" and "review is in" are a go-ahead: anything else one asks of the other goes to the owner. A session takes a role by its name (`/rename`).

## Notes by topic: read before you change

What was built, decided, proposed and measured is in `docs/notes/`, one file a topic. **Before working on a topic, read its file**; after, update it in the same commit. This file holds only what every task needs, and stays under 40,000 characters: details, bench results and new proposals go into the notes, never here.

| File | Read it before touching |
| --- | --- |
| [`docs/notes/coordinator.md`](docs/notes/coordinator.md) | what a coordinator writes to its units (`poll::writes`, `poll::commands`), its register bank, selector and window, inventory, error registers, the status LED |
| [`docs/notes/tree.md`](docs/notes/tree.md) | port modes and discovery, zone mapping, actuator channels, child coordinators (`poll::child`), what travels up and down, `down_pending`, root mode and the button |
| [`docs/notes/regulation.md`](docs/notes/regulation.md) | hysteresis, the failsafe ladder, the zone state, schedules, modes, setpoint limits |
| [`docs/notes/storage.md`](docs/notes/storage.md) | `heatbus-store`, flash regions, tags, what counts as set |
| [`docs/notes/clock.md`](docs/notes/clock.md) | the DS3231, time zones, how the time travels down, the unit's `local_time` |
| [`docs/notes/updates.md`](docs/notes/updates.md) | the `update` block, trials, the rollout and its go, halts and retries, RAM kept across a reset, the safe mode |
| [`docs/notes/network.md`](docs/notes/network.md) | Wi-Fi, NTP, the HTTPS admin page, MQTT, TLS, Home Assistant discovery |
| [`docs/notes/room-unit.md`](docs/notes/room-unit.md) | the interaction state machine, screens, words, colours, the condensation guard on the glass, sensors, the case |
| [`docs/notes/admin-page.md`](docs/notes/admin-page.md) | the admin page's app (Svelte), its WebSocket feed, the login and sessions, how the bundle is built |
| [`firmware/CLAUDE.md`](firmware/CLAUDE.md) | anything in `firmware/`: what the bench taught about the RP2350, embassy, flash, both cores, probes |
| [`docs/notes/status.md`](docs/notes/status.md) | the order of work (§16) and what each bench step showed |
| [`docs/notes/next.md`](docs/notes/next.md) | choosing what to do next: the one list of everything left, improvements and ideas included, with a suggested order |
| [`docs/notes/commands.md`](docs/notes/commands.md) | running the host tools against a device, flashing and logging on the bench |

The owner's decisions of 04.12.2026 on the first design gaps (how a room-unit port is polled, how versions work, how releases spread) are in the design document: §4.5, §5.2, §5.4, §5.6, §5.7, §12.4, §12.7, §13.11.

**State (19.12.2026):** on the bench, nothing installed. Steps 1 and 3 are done (the Modbus slave, the coordinator as master), step 5's 30 m cable passed without its 230 V part, step 2 (the room unit's interface and sensors) runs on the AMOLED boards, and step 4 has begun: the zones' state drives a 74HC595 with LEDs, with no actuators or failsafe relay yet. Child coordinators, schedules, updates, Wi-Fi, MQTT over TLS and the admin page's HTTPS server run on the bench; the admin page shows the house in its sections (20.12.2026), controls a room (21.12.2026: setpoint, hold, normal temperature, and its week's editor; 25.12.2026: a slider, a typed value, a hold until an hour), shows each coordinator's actuator channels and how fresh a reading is (21.12.2026), and a release's rollout as it goes, with its pause and retry, and takes a new release (21.12.2026); its settings hold the rooms' groups and what the room units' glass shows, and change the password, the Wi-Fi, the time server, the MQTT broker, the time zone and the actuators' type, take and restore backups, and put the page under a certificate of the owner's own, a room's page its name, limits, guard and what a change at the wall does, and its room unit (21.12.2026), a coordinator's page its manifold (each channel's room, actuators and loop length, the least open length) and its ports' modes (22.12.2026); Devices shows the house as one wiring tree, a room unit has its own page with the choice of its room, and rooms are added and removed (23.12.2026), a device's page says its last start, last error and failed polls and restarts it, a room unit's its sensors with their calibration (24.12.2026), and a coordinator has a name, its place's in the tree (24.12.2026); a room meant to have no unit runs a duty cycle instead (24.12.2026); a channel, or all of a room's loops, is opened or closed by hand until a time, from its coordinator's or the room's page (25.12.2026); it can be installed on a phone as an app, with an offline page (24.12.2026); a hold is kept by its zone's coordinator through a restart of either and may last days (27.12.2026, the first task of levels, §8.7); a room's week is of up to eight levels, each a temperature with its colour in the page's editor, in the weekly grid's place (27.12.2026, its third task), and a zone has no modes, Manual being a week of one level (27.12.2026, its fourth); a change at the wall, or of the setpoint from the page or MQTT, is for good the temperature of the level in force, which travels up and down the tree, and the page says where each level was last changed from (27.12.2026, its fifth); a room's limits bound everything and the wall has a range of its own inside them, and a change at the wall stays, or goes back after a set time or at the week's next change (27.12.2026, its sixth); Away holds every room at one temperature until a time, begun and ended at once from the page or MQTT, and commands over MQTT can be switched off (27.12.2026, its seventh); a room's week can be copied to other rooms (27.12.2026, its eighth); rooms can follow one of eight weeks kept on the root, each at its own temperatures (27.12.2026, its tenth); the glass says until when and what then, for the week's next change as for a change by hand, and lets an end be chosen up to a month ahead, its room unit holding the zone's week (31.12.2026, its ninth); the glass has a page a level with its half hours of the week, where the ring sets that level (01.01.2027, its eleventh and last); the rest of it is read-only. What is missing: `docs/notes/next.md`.

## Layout

Two Cargo workspaces, split by target: the **host** workspace at the repo root and the **firmware** workspace in `firmware/` (`thumbv8m.main-none-eabihf`). One workspace with mixed targets confuses rust-analyzer. The `crates/*` libraries are `no_std` and build for both; the firmware workspace refers to them by path.

```text
heatbus/
├── spec/registers.toml      # SINGLE SOURCE OF TRUTH for the register map (§12.2)
├── crates/
│   ├── registers/           # heatbus-registers: generated.rs from the spec; lib.rs holds the hand-written metadata types
│   ├── protocol/            # heatbus-protocol: CRC, RTU framing, PDUs, slave dispatch, master codec, path encoding, units
│   ├── control/             # heatbus-control: pure functions: setpoint policy, levels and their week, a unit's copy of them, the grid of older releases, local time, hysteresis, TPI, failsafe
│   │                        #   ladder, condensation guard, minimum open pipe length, actuator NC/NO mapping
│   ├── node/                # heatbus-node: the device models, shared by firmware and tools: room unit (registers, interaction, a change's ends),
│   │                        #   coordinator (registers, pollers, regulation, schedules, where a level was changed from, Away, configuration, clock, uplink), a device's last crash, MQTT, NTP,
│   │                        #   HTTP and the admin page's server, updates, the LED; its crate doc lists the modules
│   ├── sensors/             # heatbus-sensors: sans-I/O drivers (SHT4x, SCD4x, SGP41, BMP390, APDS-9960), the gas index, the hub, the bus clear
│   ├── store/               # heatbus-store: settings in NOR flash across power cuts: checksummed records, tagged entries
│   ├── tls/                 # heatbus-tls: the MQTT broker's certificate checked; a release's signature checked; behind `server`, the admin page's TLS 1.3 server
│   └── display/             # heatbus-display: the room unit's screens as scenes, shapes, font, motion, transitions, the words
├── tools/
│   ├── regen/               # heatbus-regen: spec → crates/registers/src/generated.rs + docs/registers.md
│   ├── serial/              # heatbus-serial: serial ports and pseudo-terminals, shared by the host tools
│   ├── node-sim/            # heatbus-node-sim: a simulated room unit on a pseudo-terminal or a real serial port; with --root,
│   │                        #   a simulated house serving the admin page's routes and feed
│   ├── modbus-cli/          # heatbus-modbus-cli: host Modbus master, registers by name; the low-level tool
│   ├── heatbus/             # heatbus: the network in human terms from a PC on the bus; backups as TOML
│   ├── screens/             # heatbus-screens: the room unit's screens as PNG files
│   ├── release/             # heatbus-release: a release built, signed and kept in one command; the release key, a signature checked
│   └── bench/               # Python bench scripts: b1_timing.py (and its tests), ui_console.py
├── third-party/embedded-tls/ # embedded-tls 0.19.0 with two panics fixed, in place of the published crate; its README says when to drop it
├── docs/registers.md        # GENERATED register reference (do not edit)
├── docs/notes/              # design notes by topic (the table above)
├── home-assistant/          # the thermostat card for Home Assistant: one JavaScript file, no dependencies, and its tests
├── admin-page/              # the root's admin page: Svelte 5, Vite, TypeScript; the coordinator's build.rs embeds it (needs Node.js)
└── firmware/
    ├── room-unit/           # heatbus-room-unit: the bench's Pico 2 room unit, no screen: RS-485 on UART1, sensors on I²C0, a bench knob
    ├── coordinator/         # heatbus-coordinator: RP2350 coordinator: ports 1 (PIO UART) and 2 (UART0) master, port 3 (PIO UART)
    │                        #   to its parent; on a Pico 2 W, the root's network on core 1
    ├── cyw43-firmware/      # the Pico 2 W's Wi-Fi chip's firmware, from embassy (Infineon's licence)
    ├── partition-table.json # the A/B partition table every board boots from to take updates (§12.7)
    ├── rp/                  # heatbus-rp: what every firmware needs from the RP2350: executors, the cross-core lock, stack use, RAM kept across a reset, the panic and fault handlers,
    │                        #   the NVM area, the LED, updates through the boot ROM, the I²C bus clear, a room unit's sensors and its side of the bus
    │                        #   (`room_unit`: link, settings, updates, safe mode, watchdog), which both room-unit firmwares run
    ├── amoled-board/        # heatbus-amoled-board: Waveshare's RP2350-Touch-AMOLED-1.43 and -1.75: panel, touch, USB log
    ├── display-bench/       # heatbus-display-bench: step 2 bench, panel, touch, frame times (B8)
    └── room-unit-amoled/    # heatbus-room-unit-amoled: the room unit on the AMOLED board: screens, touch, ring, sensors, the link
```

`heatbus-node` is not in the §12.2 sketch. It exists so the firmware and `node-sim` run the *same* room-unit model: a simulator with its own copy of the register semantics would drift from the device, the problem the spec file exists to prevent. Firmware is a thin I/O shell around it.

`crates/sensors` departs from the §12.2 sketch in two ways: no common trait over the drivers, since a trait that performs I²C would put I/O in `crates/`; instead one hub (`Sensors`) asks the platform for one transaction at a time. And the DS3231 is the coordinator's (B6), so it is not here but in `heatbus_node::clock::ds3231`. Still to come, per §12.2: `tools/replay`, `tools/calibrate`. `tools/serial` and `tools/bench` are not in the sketch: the first holds the port code `node-sim` and `modbus-cli` share, the second the logic-analyser scripts.

## Project structure

Where code goes decides what can be tested on the host and what can drift. These rules keep it decidable:

- **`crates/`: `no_std` libraries, no I/O, no heap** (one exception: `heatbus-tls`'s `server` feature, below). Everything that both a firmware and a host tool need lives here, so it is written once and tested on the host. A model is sans-I/O: time comes in as an argument, bytes in and bytes out, and the platform keeps the contract written in the module docs (`heatbus_node::poll` is the pattern).
- **Dependencies point one way.** `registers`, `protocol`, `store` and `tls` depend on nothing of ours. `sensors` depends on `registers` only. `control` depends on `protocol` for the unit types. `node` depends on `registers`, `protocol`, `control` and `store`. `display` depends on `node` and the crates below it. Nothing in `crates/` depends on `tools/` or `firmware/`, and `protocol` (the wire) never learns the register map.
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
- `protocol_version` (`0x0000`) is major.minor, `major << 8 | minor` (`protocol_major`, `protocol_minor` in the spec; owner, 04.12.2026). Bump the major when a register moves or changes meaning, the minor when registers are added. A coordinator accepts any device of its own major (`heatbus_registers::compatible`). Each register records the minor that added it (`since_minor` in the spec, `Reg::since_minor`, `Reg::present_on`), so a coordinator knows which registers an older unit lacks: there the address is a gap and reads 0. A register added after 1.0 must therefore default to 0 and give 0 the old behaviour, which the generator checks. `local_time` (1.1) is the exception: an input the coordinator writes, whose 0 would read as midnight on an older unit, so the coordinator checks `Reg::present_on` before writing it.
- **Every release bumps `fw_version`** (§12.7, owner 04.12.2026). It is a release's number, `heatbus_registers::Release`: 4 bits of major and 12 of minor (owner, 27.12.2026), so 0.255 is followed by 0.256 (`0x0100`), and 1.0 (`0x1000`) is kept for the firmware complete and tested on the production boards. A parent updates a child whose `fw_version` differs from its own, so a release that kept the old number would never spread, and one that reused a number would be mistaken for another.
- **Never move or change** the header (`0x0000–0x0002`: `protocol_version`, `device_type`, `fw_version`) or `cmd` (`0x0060`) with its `reboot`, `bootloader` and baud values, on any device type, nor the `update` block (`0x0F00–0x0FFF`) once 1.1 is released. Every deployed device is identified and updated through them (§12.7). Tests in `crates/registers` guard both (`the_header_and_cmd_never_move`, `the_update_registers_never_move`).

## Wire conventions (also in the `heatbus-protocol` crate docs)

- Holding registers only. Function codes `0x03` read, `0x06` write single, `0x10` write multiple; anything else gets exception `01`.
- 32-bit values: **high word first** (big-endian word order). mbpoll needs `-B` to show them.
- Signed values: two's complement. "Not available" sentinels: `0xFFFF` (u16), `0x8000` (i16), `0xFFFFFFFF` (u32).
- A device block is ≤125 registers and is read in one transaction (§5.2). A read anywhere inside the block succeeds, and gaps read 0. A read past the block gets exception `02`.
- Writes are atomic: every register in the range must be writable (else `02`) and every value valid (else `03`), or nothing is written. Setpoints outside the absolute range get `03`; inside it they are **clamped** to the policy `[min, max]` (§12.3).
- Unit id 1 by default; 0 is broadcast (writes only, never answered). Links are point-to-point, so the id hardly matters (§5.2).
- **Frames are delimited by length, not by silence.** Request and response lengths follow from the function code. A silence timeout is used only to resynchronise after garbage, and to close a frame with an unknown function code. Between frames the silence is Modbus's t3.5, but 500 µs above 115200 baud, where only firmware transfers run (`timing::FAST_T35_US`, a proposal). Real transports hide the 3.5-character gap anyway: the RP2350 UART hands bytes over in FIFO bursts, FTDI adapters in 16 ms USB packets, a pty however it likes.
- Path addressing (§4.3): 4 bits per hop, **first hop in the least significant nibble**, 0 terminates. `[3,1,5]` = `0x00000513`. A parent strips its own hop with `>> 4`.
- The hot/cold short block (§5.4) is a read-only range of copies at `0x0070–0x0077`: the 1 Hz poll is one 8-register read. Copies, not a rearranged map, so adding to the hot set later is an addition, not an incompatible move.

## Build and test

```bash
cargo test                                   # host workspace: every crate, plus the freshness check of generated files
cargo clippy --workspace --all-targets       # kept warning-free, in both workspaces
cargo fmt                                    # both workspaces (run it in firmware/ too); width 120, see rustfmt.toml
cargo run -p heatbus-regen                   # regenerate after editing spec/registers.toml
cd firmware && cargo build --release         # RP2350 firmware
cd firmware && cargo run --release -p heatbus-room-unit   # flash and stream defmt over the Debug Probe (probe-rs, chip RP235x)
python3 tools/bench/test_b1_timing.py        # the timing script against synthetic captures (not part of cargo test)
cd admin-page && npm ci && npm run all       # the admin page: Prettier, ESLint, svelte-check, its tests, its build
```

- The host tools, flashing the AMOLED board and the bench consoles: `docs/notes/commands.md`.
- Toolchain pinned in `rust-toolchain.toml` (includes the `thumbv8m.main-none-eabihf` target).
- `cargo check` is not enough for firmware: `heapless` and `const` assertions fail only at codegen. Run `cargo build` before calling a firmware change done.
- Bench step 1 (wiring, mbpoll commands, what to check on the logic analyser): `firmware/room-unit/README.md`.
- Bench step 3 (second probe, wiring both boards, the tests, the two-sided analyser capture): `firmware/coordinator/README.md`. `tools/bench/b1_timing.py` measures both steps' captures.
- Bench step 2, the display (flashing over USB, the log, the checks): `firmware/display-bench/README.md`. The room unit on it (the partition table over USB, the console, the checks, frame times): `firmware/room-unit-amoled/README.md`.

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

- No heap in `crates/` or firmware. Buffers are fixed and sized from protocol constants (`MAX_ADU`, `MAX_READ`). The one exception (owner, 16.12.2026: an audited TLS library over a heap-free one of our own) is the admin page's HTTPS server: rustls needs `alloc`, so `heatbus-tls` has it behind its `server` feature, and the coordinator gives it a heap of its own on core 1, sized for the worst every connection can take at once (`firmware/coordinator/src/https.rs`). Nothing else may allocate.
- Borrow, do not copy. A received frame is read from the `Receiver` that assembled it (`Receiver::frame`).
- What the spec makes knowable at compile time is computed in a `const`, with `const` asserts for every layout assumption. Examples: `HOT_SOURCES` and the header assert in `heatbus_node::poll`. Paths run for every byte or every poll do no string lookups and no searches that could have been precomputed.
- Integers on the wire and in stored state. Floats only inside control maths; the RP2350 has an FPU.
- Firmware tasks never block. Neither does logging (defmt-rtt non-blocking, see `firmware/CLAUDE.md`).

**Docs and tests**

- Every public item has a doc comment (lint `missing_docs`). It gives units and § references, and says why when the code alone does not.
- A model's behaviour is tested on the host through the wire, master codec → `serve` → model, as the `room_unit` and `poll` tests do. A bug gets a regression test before its fix.
- Firmware glue cannot be tested on the host, so it stays thin. Its bench README says how it is verified.

**Done means**

- Both workspaces pass `cargo fmt --check`.
- `.github/workflows/checks.yml` runs these on every push and pull request.
- They show zero warnings under `cargo clippy` (host: `--workspace --all-targets`; firmware: `--release`).
- `cargo test` passes on the host, and `cargo build --release` in `firmware/`.
- `python3 tools/bench/test_b1_timing.py` passes when the bench scripts change, and `node --test` in `home-assistant/` when the card does.
- `npm run all` passes in `admin-page/` when the page changes (owner, 20.12.2026: clean TypeScript under strict static checking): Prettier, ESLint with typescript-eslint's strict type-checked rules, `svelte-check`, the tests, the build, each with no warning. The page's logic lives in plain TypeScript modules with tests beside them; the components hold only the view.
- The docs that describe the change are updated in the same commit: this file, its topic's notes in `docs/notes/`, the README, the bench READMEs, and the design document where the owner decided something.

The lint list in both workspace manifests enforces part of this:
- clippy's pedantic group, less `must_use_candidate`, `missing_errors_doc` and `missing_panics_doc`;
- from the nursery, `missing_const_for_fn`, `or_fun_call` and `useless_let_if_seq`;
- from the restriction group, `unwrap_used` (tests may unwrap, `clippy.toml`) and `allow_attributes`.

Add to the list rather than adding `#[expect]`s.
