# The coordinator: writes to its units, its registers, its LED

`§` numbers refer to the design document, "the owner" is the project's owner, and a proposal stands until the owner confirms it (see `CLAUDE.md`, "Ground rules").

## The write path to the room units

**The coordinator's write path (§4.5, §4.6, §9.1), `heatbus_node::poll::writes`, built 2026-12-14:** the coordinator keeps on each unit what it is told to keep, in four groups: the policy (`setpoint_min`, `setpoint_max`, `override_duration`, `override_permanent`), the appearance (`language` to `accent`), the condensation floor, and the clock. Proposals:

- after each cycle's reads, every group whose registers differ from the mirror is written, one 0x10 request per run of adjacent registers. The full block is then read once more in the same cycle, so the mirror shows what the device holds (§4.6: until then the write is pending, and the mirror keeps the device's value);
- a write refused with an exception is not tried again until what is wanted changes; one accepted but not held is tried again after 30 s at the soonest; both are events;
- nothing is written to a unit that is stale or not yet read in full, nor registers its minor lacks;
- **`pending_flags` (§5.7)**: one bit per group, for the selected device, in the order above, then a fifth for a setpoint command on its way (`writes::Pending::bits`). The register is itemised with the coordinator's slave side.

The setpoint is not kept, which would undo every change made at the wall (§9.1): HA's and the schedule's changes go down once, as commands (`heatbus_node::poll::commands`, built 2026-12-14): a new baseline, a hold (value and length in one request), or the end of a hold.

Proposals: a command is written after the kept groups (so new limits apply first) and read back in the same cycle; it waits while the unit cannot be reached, a newer one of its kind replacing it; one that waited is dropped, as an event, if a full read shows the unit's setpoint changed meanwhile (`setpoint_version` moved: the wall, a hold ending, a restart), since the coordinator cannot tell which came later and the unit holds the authority; one whose reply was lost ends when a full read shows it applied, or is sent again. `modbus-cli poll --setpoint`, `--hold`, `--end-hold` pass them on. The coordinator firmware has no source of commands until its uplink.

The coordinator firmware keeps its configuration (the house's appearance, the zone's policy), as its parent sets it, plus the floor. On the bench (2026-12-14) a build keeping English and blue switched the unit over with one write, read back in the same cycle, and the default build switched it back (`firmware/coordinator/README.md`).

## The slave side

**The coordinator's slave side (§4.4, §4.5, §5.7), `heatbus_node::coordinator`, started 2026-12-14:** the owner chose it as the configuration's first writer, since the production board may have no USB port (14.12.2026). Built and host-tested: the header, `uptime`, `cmd`, and the selector with the window onto the selected device's mirror, served from RAM; and the configuration. The firmware serves them on its upstream port (PIO1, GP11–13, a second 4777).

On the bench (2026-12-14) reads, the window, house and zone writes, a refused crossing, a reboot that keeps them, and resets behave as below; the reply comes 4.8 ms after a request (t3.5 3.65 ms), and the room unit's polling stays at 1000.1 ms meanwhile (`firmware/coordinator/README.md`). The owner left the register design to Claude (14.12.2026), so the layout does not wait for confirmation; its registers stay `provisional` until the slave side is complete, since addresses may still move before 1.1 is released. The choices (provisional registers in 1.1):

- `selector_status` (0x0502: unknown path, ready), `data_age` (0x0503, s, from the device's last answered read, 0xFFFF with none), `pending_flags` (0x0506, the bits of `writes::Pending`); 0 is the coordinator itself; a path deeper than a port is unknown until child coordinators are polled; the window is read-only, and answers exception 0A (gateway path unavailable) while the selector names no device; a malformed path gets 03.
- **The configuration's registers:** the house's settings at 0x0040–0x004A (`language` to `accent`, then the time zone) and `house_set` (0x004F, after 0x004B–0x004E reserved for settings to come); one zone's at a time, chosen by `zone` (0x0100, 0–47), at 0x0101–0x0106 (`setpoint_min`, `setpoint_max`, `override_duration`, `override_permanent`, `condensation_guard`, `condensation_margin`) and `zone_set` (0x011E, after 0x0107–0x011D reserved; 0x011F reserved for the bits past 16), so a parent chooses a zone and sets it in one request. The zone's name at 0x0112–0x011D (built 2026-12-15, `heatbus_node::name`): up to 24 bytes of UTF-8, two a register, padded with 0 bytes, all 0 for none; a write must leave a valid name (else 03), and it is stored where it has one. A range of bytes, as the grid is, rather than a text type in the spec and its generator. A setting reads the value in effect; a write sets it, even at the value it holds; writing its "not available" value resets it to the firmware's default (hence `override_duration` 0–65534 here); `*_set` shows what is set. A zone whose limits would cross gets 03, whole. `config_version` (0x0005) moves once a request that changed anything. One page selected by `zone` rather than a block per zone: 48 zones would take 0x0100–0x03FF of the schedule range, which the weekly grids need.
- The zone's guard is a switch, a margin (owner, 2026-12-10) and a limit (`condensation_max`, owner, 17.12.2026), three settings, so a reset of one does not touch the others. The limit is at 0x010C, apart from the others, with `zone_set` bit 8, which was free; `setpoint_max` wins over it (`regulation.md`).

## The register review

**The register review (owner, 2026-12-15: "agree on all counts"):** `window_base` (0x0507): the window shows the selected device's registers from it, and what the coordinator holds no copy of answers 0A, so a parent can reach any page of a child coordinator, not only its first 125 registers; whoever reads through a window sets it (the child poller after identifying a child, `modbus-cli --path`). A hot block on the coordinator, as on a room unit (0x0070–0x0074: `config_version`, `inventory_version`, `zone_state_version`, `error_flags`, `clock_status`), which the child poller reads every second. `zone_state_version` (0x0400) and `uplink_port` (0x0006). The house's and the zone's pages reserved for what is to come. Reserved, not itemised: the room unit's schedule ahead (0x0061–0x006F, up to 7 changes, §8.6), each port's possible modes (0x0080–0x008F).

On the bench (2026-12-15, release 0.7) all read as specified, the room unit's hot block through `window_base` = 0x0070, and 0A one register past its block.

## The inventory and `refresh_now`

**The inventory and `refresh_now` (§4.6), built 2026-12-15:** `inventory_count` (0x0700) and `inventory_version` (0x0701, moves when a device joins, leaves, or turns stale or fresh; not with ages), then an entry of 4 registers per device from 0x0704 (path, `InventoryStatus`: stale, coordinator; age in s), room for 63, in path order; the devices `selector` can name, stale ones included. `refresh_now` (0x0504, a path) reads that device's full block at once (the port's task is woken); 0A for a path it does not hold, 03 for a malformed one, 0 does nothing. On the bench (2026-12-15) the inventory listed port 1, and each refresh's full read ended 281 ms after the request, the block's own time on the wire.

## The error registers

**The error registers (§13.7), built 2026-12-15:** at a room unit's addresses (0x0050–0x0053, `heatbus_node::errors`, shared by both device types): `nvm_fault` while a save fails, `bus_errors` for a malformed frame from the parent (held 60 s), and two new conditions and codes, `port_link` while a port's device is stale and `port_incompatible` while one cannot be used; each rising edge counts once. A unit never found on a port raises nothing, since the coordinator does not yet know which ports are fitted. On the bench (2026-12-15) a bad CRC from the PC and a room unit held halted raised and cleared them (`firmware/coordinator/README.md`).

## The status LED

**The status LED (owner, 2026-12-15: the green LED only blinked with traffic, unsynchronised between boards; "come up with something useful", with more coordinators and perhaps more status LEDs to come), `heatbus_node::led`, `heatbus_rp::led`:** proposal: a blink code repeated every 2 s, the same on every board: one 60 ms flash while all is well (which also shows the firmware runs: a hung board's light stays on or off); otherwise as many 200 ms blinks as the worst fault says: 2 a link (a coordinator: a port's unit missing or stale; a room unit: no coordinator for 10 s), 3 an incompatible device on a port, 4 a save to flash that failed (until a save succeeds). On the bench (2026-12-15) both boards showed no fault, and the room unit raised its link fault while the coordinator was held halted, and cleared it once it ran again.
