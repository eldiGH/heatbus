# Regulation, schedules and setpoint limits

`§` numbers refer to the design document, "the owner" is the project's owner, and a proposal stands until the owner confirms it (see `CLAUDE.md`, "Ground rules").

## Regulation

**Regulation (§10.3, §10.4, §10.5), `heatbus_node::regulate`, built 2026-12-15:** the coordinator regulates each zone with a room unit, phase 1: hysteresis of ±0.3 °C around the target, at least 15 minutes open. The target is the unit's effective setpoint, or the condensation floor the coordinator keeps on the unit where that is higher. The failsafe ladder: no valid reading (a mirror under 10 s old holding a temperature and a setpoint) for 5 minutes, the last one is held (`holding`); for 30 minutes, or none since boot, a fixed 30 % duty over a 30-minute cycle, its phase staggered by zone (`lost`); every regulated zone open until each room-unit port has been read in full or found unreachable (`boot`). A port's unit is the zone whose `zone_unit` is that port. The zone state at 0x0400 (proposals): `zone_state_version`, then 5 registers a zone from 0x0404 (`ZoneFlags`, target, temperature, duty %, reserved), the version moving with flags, target or duty; `modbus-cli zones` shows it. The outputs are only that state and a log line until the 74HC595 chain (B3): actuator types, the staggered switch-on and the minimum open length (§10.6) come with it.

On the bench (2026-12-15, release 0.8) the room unit, which has no sensors, put zone 0 at level 2: open, `lost`, 30 %.

## Schedules

**Schedules (§8.2, §8.6; owner, 2026-12-11), slice 1 built 2026-12-15 (below):** fine control, each zone a setpoint for every hour of every day of the week, possibly every half hour, kept by the coordinators; and the glass always tells the truth: during a hold, POTEM (then) is the setpoint when the hold ends, not now's, and the home screen shows the next scheduled change if it fits. Proposals in the design document:

- half-hour cells, one byte each (0–250 = 5.0–30.0 °C);
- the coordinator writes each unit the next 24 h as 48 such cells, plus `setpoint_source`;
- in an Auto zone a wall change is never a baseline change, but a hold, until the next scheduled change where the default is for good;
- once schedules run, the hold button at the baseline lights where a scheduled change falls within the hold, and a tap there still means "apply normally";
- the next change as one dim line under the setpoint ("18,0° OD 22:00").

Until the coordinator has schedules the baseline does not move on its own, so today's display is true.

**The layers (owner, 2026-12-15; design document §8.3):** a zone stores its mode (Auto, Manual), a manual setpoint and its grid. What it heats to: a hold if any; else the base (Manual: the manual setpoint; Auto: the schedule's cell, or the manual setpoint while the time is not valid); clamped to the zone's limits, then raised to the condensation floor, which nothing overrides. In Auto a change for good at the wall or from HA is a hold until the next scheduled change (with none ahead, it sets the manual setpoint); in Manual it sets the manual setpoint. ∞ stays a hold (a pause of the schedule ended with one tap), distinct from Manual. Half-hour cells; an empty cell is the manual setpoint, the zone's normal temperature, so a schedule is "normal, except…" and an empty grid is the manual setpoint all week (owner, 2026-12-15, after first choosing that an empty cell continue the previous value: a grid shows what applies). Values outside the zone's limits are stored and clamped when applied, flagged in the zone state. A new zone is Auto with an empty grid.

**Slice 1, the coordinator runs the schedule, built 2026-12-15** (`heatbus_control::schedule`, `heatbus_node::baseline`; registers provisional in 1.1): `zone_mode` (0x0107) and `manual_setpoint` (0x0108, by default the unit's baseline default) on the zone page, stored with tags of their own; `schedule_version` (0x0109); the selected zone's grid at 0x0200–0x02A7, two cells a register, the earlier in the high byte, 255 empty, 251–254 refused, stored as written (tag 0x2004, only where a cell holds a value); `command_zone`, `setpoint_command` (set, hold, end_hold), `command_value`, `command_length` at 0x0508–0x050B in one request, 0A for a zone with no unit; the zone state's fifth register `SetpointSource` (manual, schedule, hold, no_clock) and the flags `clamped` and `no_clock`. The base reaches the unit as its baseline, sent whenever the base changes (a new cell, mode, manual setpoint or limit; a unit first seen, so after a boot the coordinator's value wins); a baseline the unit changes on its own becomes the manual setpoint in Manual, and in Auto stands until the next change of the base. A `set` is the manual setpoint in Manual and the unit's baseline in Auto. The house's time zone is its setting (CET by default). `modbus-cli schedule ZONE [FILE]` reads and writes a week as text.

On the bench (2026-12-15, releases 0.9 and 0.10) a week written from the PC set the unit's baseline to the cell's 21.0 °C; Auto with a maximum of 20.0 °C flagged `clamped` and sent 20.0 °C; Manual, set, hold and end_hold behaved as above, and the grid, the mode and the limit came back from flash after a reboot. The bench found that new limits clamping an ended hold's leftover value moved the unit's `setpoint_version`, which dropped the coordinator's baseline command as a change at the wall; fixed in the room unit (0.10), regression-tested.

**Slice 2, the unit knows the schedule ahead, built 2026-12-15** (registers provisional in 1.1): the coordinator keeps on each unit the next changes of the zone's base within 24 h, at most 7 (`ahead_1_time`…`ahead_7_value`, 0x0061–0x006E, each a local minute of the week and the clamped value; empty in Manual or without valid time; not stored, a reboot empties it), as a sixth write group and `pending_flags` bit 5 (`heatbus_control::schedule::Ahead`). The unit reads it only while the coordinator is heard and its clock is set. With it, as §8.6 decides: a change for good at the wall is a hold until the next change, where one is within a hold's reach (18 h); POTEM is the base when the hold ends, a change before then included, and is left out past the last entry of a full list; home shows the next change within 12 h outside a hold ("18,0° OD 22:00"); the hold button at the baseline leads to DURATION where a change falls within its hold. The parent's `set` in Auto is a hold until the next change too, and a `set` of the base ends a hold; in Auto with an empty grid a change for good is the manual setpoint, as in Manual (owner, 2026-12-15: confirmed; switching Auto off there would be wrong, as a schedule may be added later).

Proposals: ∞ is not offered while a change is ahead (§8.3's pause of the schedule is not built); the 7 entries and 24 h.

On the bench (2026-12-15, releases 0.11 and 0.12) a week put its four changes of the afternoon on the unit, and a `set` of 22.5 °C in Auto held until the next change, 15:30. The bench found that a unit updated from a release that refused the list was never asked again; a full read showing a restart or another `fw_version` now forgets refusals. Found while building it: a baseline command dropped as superseded (it waited while the unit could not be reached, and the unit's hold ended meanwhile) was never sent again; the keeper now resends it where the unit's baseline has not moved since it was sent (a hold ending is no change at the wall). Not yet: ∞ as a pause of the schedule, and its mark on the glass.

## Setpoint limits

**Setpoint limits (§9.3; owner, 2026-12-14: configurable, per room unit or in the coordinator?):** `setpoint_min`/`setpoint_max` are already the room unit's registers, in its NVM, and it enforces them on its own. Proposal:

- each zone's limits are kept by its coordinator, in NVM, set from the admin page or HA, and written to the unit like the schedule, which keeps its copy;
- a house-wide value is only the template for a new zone, never a second layer at run time, so no rule has to say which one wins;
- the absolute 5.0–30.0 °C stays fixed in the protocol.

The default stays 5.0–30.0 °C (owner, 2026-12-14), as `spec/registers.toml` has it; a zone is narrowed in its configuration. Open: whether the schedule keeps within the limits (§8.2). The coordinator keeps a zone's policy on its unit through the write path, as its parent configures it through the slave side (2026-12-14). On the interface bench, which has no coordinator, the console sets them.
