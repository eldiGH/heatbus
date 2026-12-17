# Backlog

Improvements and ideas. What heatbus cannot do without is in [`next.md`](next.md).

`§` numbers refer to the design document, "the owner" is the project's owner, and a proposal stands until the owner confirms it (see `CLAUDE.md`, "Ground rules").

## Later improvements (owner's wishes, not scheduled)

- **Custom date and time templates** (owner, 2026-12-10: keep the presets for now): a template such as "%a %d %b" in place of `date_format`'s presets. It needs a string register type in the spec and its generator, a length limit, and validation on write.
- **ADJUST's way in and out** (owner, 2026-12-14): ADJUST fades in and out like other screens (200 ms). That is fine, but something smoother would be nicer. One idea to start from: home's setpoint grows into ADJUST's figure on the first detent, and the applied value shrinks back into its place on home, instead of a cross-fade. The scenes already animate figures and fades (`heatbus_display`), so the motion would be a new transition between two scenes.

- **What the room unit shows without its coordinator** (owner, 2026-12-17: to discuss): the glass's appearance (language, time and date formats) kept in flash, so a unit that restarts while its link is down does not fall back to the defaults and show the wrong language; and an RTC on the room unit, so it keeps the time through a restart without its coordinator (aesthetic more than functional). Today the plain room unit stores its NVM registers, the appearance included, while the AMOLED bench stores nothing; neither has a clock of its own, so after a restart the clock waits for the coordinator's `local_time`.

- **The admin panel: devices and updates in view** (owner, 2026-12-15): a status page with every device (path, type, firmware version, link health and counters, errors, age), and during a firmware update what exactly happens and what the rollout waits for: which device is being updated, the transfer's progress, the trial and its outcome, the coordinator's healthy minutes still to go (`Rollout::stable_in_ms`), a device that failed the image and why, and the health period between devices once there is more than one. The data is in the registers (the inventory, the `update` block, error and link counters, and the rollout page at 0x0800, built 2026-12-15).

- **Auto and Manual, designed as a whole** (owner, 2026-12-15: "we will have to come up with some design for the automatic/manual modes, but probably later"): how a zone's mode is chosen and shown (at the wall, in HA, the admin panel), what ∞ means in each (§8.3's pause of the schedule; owner: pausing a schedule is just Manual, so ∞ may not be needed at all, or Manual is the UX for it, to weigh then), and what a `set` equal to the base does. Schedules live on the coordinators and run without HA; their main editor is the admin panel, HA reads them (whether it writes them is open). HA is a convenience layer: it sets the current setpoint, for a hold or for good, perhaps entering Manual with it (owner, 2026-12-15).

- **A friendly configuration tool for the whole network** (owner, 2026-12-15: "really love to have"): a Rust binary that reads, writes and configures every device of the tree in human terms (zones by name, ports, schedules, the house's settings, the rollout), a wrapper around Modbus with friendly labels rather than register names and addresses. `modbus-cli` stays the low-level tool.

  **First version built 2026-12-15, `tools/heatbus`** (on `heatbus-modbus-cli`'s library): `status`, `zones`, `zone`, `name`, `set`/`hold`/`resume`, `schedule`, `house`, `ports`/`map`, `rollout`, `clock`, `backup`/`restore` (TOML, only what was set; a restore resets what the file lacks). Verified on the bench against release 0.15. Since release 0.18 (2026-12-15): `ports 2` reads the coordinator on port 2 through the window, `map UNIT ZONE` takes the unit's path (`map 2,1 living`), checks that coordinator has the port, writes the zone's unit on the coordinator at the port, and waits until the coordinator with the port shows it; backups keep each zone's `unit`. `set`, `hold` and `resume` reach zones below a child coordinator too (2026-12-16). Since 2026-12-16: a zone's actuators are its settings (`zone NAME board=1,1 channels=0,2 other=2 loop=38.5`), `channels [COORD]` shows what each channel drives, on this board or one below, and backups keep the actuators with each zone; a change to the house, a zone or a setpoint waits until `down_pending` clears. Not yet: the network-only reset.

- **The Home Assistant card, second version** (owner, 17.12.2026: fine for now, to revisit): the card works on the owner's dashboard, but it cannot start a hold. And in Manual with no hold running, "Now" and "Normal" set the same value: two inputs for one thing, to design away, on the card and for the standard entities.

## Noted improvements (found while building, not scheduled)

Each has its context in the topic notes beside this file; this is the list to pick from.

- **Updates (§12.7):**
  - a `tools/release` packer: one command for the build, objcopy and embedding steps in `firmware/coordinator/README.md`;
  - a health period between devices once a coordinator has more than one; the pause stored;
  - the LED showing `update_failed` (no blink code for it yet);
  - signed releases, checked at the root;
  - a staged switch-over (send everywhere, then apply together), if an incompatible change ever needs one: `ready` lives only in RAM, so a device that restarts in between needs the image again;
  - the room unit confirmed a trial image 13 s after its reboot on the second rollout, against 3 s on the first: harmless within the 60 s trial, cause not looked into.
- **Child coordinators (§4.5):** `refresh_now` past the child; a child that knows its parent (`uplink_slave` written by the parent at configuration) raising "parent silent".
- **Link speed (§5.1):** 9600 stays every device's start and fallback. Later, a speed per link: a parent raises a link (19200 or 38400 for traffic, 115200 for transfers) and drops back to 9600 after repeated failures; measured on the 30 m cable with B2's 230 V part. Load at 9600 today: ~5 % on a room-unit link, ~25 % on a parent's link to a child of 6 units, ~70 % at 20. **A faster link changes the clock's timing:** `child::CLOCK_LEAD_MS` is the clock write's frame time at 9600 baud (14 ms), asserted at 9600; at another speed it must become the link's own (about 1.2 ms at 115200), or each hop's clock lands that far off. Re-measure the hop on the bench then.
- **Port modes:** a `tools/release`-style one-shot to set a board's ports at installation.
- **The PC's line to K1 during a transfer (owner, 16.12.2026: check later):** K1 dropped 1 and 3 truncated frames from the PC during the 0.40 and 0.42 transfers at 115200 baud, each retried. Not the flash (the PC waits for a reply while a sector is written); suspect the FTDI adapter at 115200. Capture the line with the logic analyser during a transfer.
- **MQTT discovery (owner, 16.12.2026):** announce only the sensors a unit has (its `sensor_flags`), so HA shows no humidity or CO₂ entity for a unit without that sensor, rather than one reading unknown; withdraw and announce again when a unit's sensors change.
