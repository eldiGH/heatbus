# What is left to do

The one list of everything still to do: what heatbus cannot run a house without, improvements, and ideas. Each session starts here (`CLAUDE.md`, "How a session goes"). What each step has shown so far is in [`status.md`](status.md), the context of most items in the topic notes beside this file. `§` and `B` numbers refer to the design document, "the owner" is the project's owner.

Take an item off in the branch that finishes it, add what the work leaves open, and put the list under "Next" right again: the next session starts from it.

## Next

Claude's suggestion, best first; the owner chooses. Updated 2026-12-21, after the rooms' groups on the admin page (`admin-page.md`, "The rooms' groups as built").

1. **The admin page, in the structure's order** ([`admin-page.md`](admin-page.md), "The structure"): its sections are built (rooms, a room, devices, a device, updates as versions, the session), a room is controlled from its page (setpoint, hold, normal temperature, mode; 21.12.2026), its week edited there (21.12.2026), a coordinator's page shows its actuator channels, a reading how fresh it is (21.12.2026), and Updates a release's rollout as it goes, with its pause and retry, and the upload of one (21.12.2026). Settings holds the rooms' groups (21.12.2026). Next **the rest of the settings**: a zone's name, limits and guard, the house's language and formats, the network, the password.
2. **The failsafe relay and the 74HC165 readback** ("Heating", B5), once the relay is on the bench: the last firmware-side part of the actuators before real heads.
3. **Protocol 1.1 released** ("Before anything is installed"): the provisional registers and open proposals once more, then the `update` block never moves.

Small ones to fill a session: the tool's broken pipe, `find_zone`, the actions' versions, the dead code.

## Needed before it can run a house

### Heating

- **The actuators (step 4, B3; §6.2, §10.1, §10.3, §10.6).** The zones' state drives the 74HC595 chain, NC and NO, switched on one channel every 30 s, on whichever board a zone's actuators are, with the minimum open pipe length on each board (`tree.md`, "What drives the channels" and after); on the bench LEDs stand in for them. Missing:
  - `L_min` itself (§10.6 `[TODO]`): from the bypass valve's setting and the boiler's minimum, generous to start; and whether the owner wants a fixed order of zones rather than the longest first;
  - **`min_open_length` below the root cannot be set from it** (found on the bench, 19.12.2026): it is the board's own, as its ports' modes are, and the tool writes only to the coordinator at its port, so the upper manifold's coordinator needs the PC on its own line. Either keep it on each board from the root, as the zones' actuators are (a board's settings held by board path), or let the tool write through the window;
  - travel times (0x00C6–0x00CF reserved): the chosen actuator's;
  - `heatbus channels COORDINATOR` shows a child's mapping only, not its channels' valve and feed (they are on the child's own page; since 21.12.2026 also in its own block, 0x0061–0x006A, which the root's mirror holds, and the admin page shows them: the tool could read them there);
  - on the bench: the actuator itself, once the manifold's thread is measured, then inrush and travel times, NO and NC, with the INA226, and the MOSFETs behind the 74HC595.
- **The failsafe relay and the detection of an actuator's type (B5; §6.2, §6.3).** Nothing built: the kick from software, what the relay does when it stops, the 74HC165 readback.
- **Regulation's second phase (§10.3).** Hysteresis runs; of the TPI in `heatbus-control`, only the fixed safe duty uses anything.
- **The power supply with every actuator at once (B4), and the clock's holdover on its capacitor (B6).**
- **The 30 m cable beside a loaded 230 V cord (B2's second half).**

### The room unit

- **The unit's board (§7):** the bare panel, RS-485, 24 V to 3.3 V, the ring's input, sensors away from the warm parts. Before it: the buck converter through the SCD41's peaks with the display lit (B7), the panel at 5 % brightness and touch through a real front (B8).
- **The case and the ring (§7.3):** the ring prototype (B11), the temperature error from the unit's own heat in the case (B9), the particle sensor's noise (B10), which decides whether it is fitted at all; it has no driver and no registers.

### The coordinator

- **Its board (§6):** the RP2350B, ports with their protection and switched 24 V, the shift registers, the relay, the clock chip. To decide with it: whether it has a USB port.
  - **More flash and RAM for the root** (owner, 20.12.2026: the right solution, to settle with the board; a proposal, §6.8): the RP2350 stays, with 16 MB of flash instead of the Pico 2 W's 4 MB and a PSRAM chip on the memory bus's second chip select for the admin page's TLS heap. Its chip select can only be GPIO 0, 8, 19 or 47, so the pin plan reserves one. What it rests on and what to check first: [`network.md`](network.md), "The root at the edge of its flash and RAM".
- **The root's button and recovery AP (§4.9).** Root is a flag set over the bus for now. With the button: root mode, the AP, the factory reset, two roots wired together raising an error.
- **The root finding its own ports.** The design has the root probe its unconfigured ports; the code (`Coordinator::may_probe`) wants a parent heard within 5 minutes and does not count the root flag. On the bench the PC plays that parent. Without it, set the mode: `write port_2_mode=room_unit`.

### The network

- **The admin page itself (§4.9).** Its HTTPS server, certificate and redirect work, and since 20.12.2026 its server side ([`admin-page.md`](admin-page.md), "The server as built"): the login with its limit, the signed session in a cookie, `Origin` checked, the WebSocket with its first messages. The app's first step too ([`admin-page.md`](admin-page.md), "The app as built"): the login, the live connection, the root's card. The page's sections, read-only, the same day ("The sections as built"). A room's control the day after ("Control as built"): its setpoint, a hold, its normal temperature, its mode; and its week ("The week's editor as built"). A coordinator's actuator channels and how fresh a reading is the same day ("Freshness and actuators as built"), and a release's rollout as it goes ("The rollout as built"), and the upload of one ("The upload as built"), and the rooms' groups ("The rooms' groups as built"). Missing: the rest of the configuration (zones, ports, the network), a certificate of the owner's own uploaded, backups through it, the feed's rollout and the page's own messages, and the first password through the recovery AP.
  - **Built since** (20.12.2026): the rooms and the devices live ("The tree and readings as built"), and node-sim's simulated house serving the feed.
  - **A board's `min_open_length` on its page** (21.12.2026): it lies outside what a parent mirrors; to show, and to set, with the item under "Heating".
  - **The feed's volume in a full house** is not measured: about 0.7 KB a second a room unit, as every reading moves a little (`admin-page.md`, "Open").
  - **K1 has a bench password** (20.12.2026, owner: temporary, for the bench only), kept outside the repo.
- **An update that goes wrong, tried on the bench and read on the page** (owner, 21.12.2026): the page's failure path has run on the simulator alone (`admin-page.md`, "The rollout as built"). To try properly on the bench, with builds that fail on purpose (0.66–0.68, 0.70 and 0.72 did): an image the root refuses (unsigned, a wrong signature); the root's own trial failing and its return to the old image; a child coordinator's and a room unit's trial failing and their rollbacks; a device that never answers again; a transfer cut by a pulled line; a halt, then "Try again". For each, every status the page passes through, on Updates, on the device's row and its page, and the question that decides it: would someone who only glances at the page know for sure that something went wrong, what, and what to do. Known weak spots to look at: the page is gone for about 40 s while the root restarts, so its trial and its return happen unseen; a root back on its old image cannot name the image's version; why a device below a child failed is known only for the child's last offer; nothing outside Updates and Devices says that a rollout is halted.
- **A new version of the page, said on the page** (owner, 21.12.2026, for later): a page left open through a firmware update goes on running the old app against the new root. It should notice and say that a new version is there, with a button to load it. What it can go by: `hello` carries the root's firmware, so a `hello` with another version than the one the page was loaded under is the sign (the entry is `no-store`, the assets carry their hash, so a reload takes the new app).
- **What was set, said** (owner, 21.12.2026, for later): some sign for the user that a setting was applied and worked. The week's editor says "Saved"; a setpoint shows warm until the room has it, and says nothing once it has; the mode and the normal temperature likewise. To design as one thing for every control: taken by the root, then held by the room's coordinator and unit (`down_pending` tells when the bottom of the tree has it), and what went wrong where it did not.
- **A week's draft, or the groups', is dropped without a word** when its page is left: "‹ Rooms", the browser's back or a reload (review, 21.12.2026). To design with "What was set, said": a question on leaving, or the draft kept a room until the page is closed.
- **A room's graph says its values** (owner, 21.12.2026): the temperature's graph on a room's page has no scale and no value under the pointer, so nobody can tell what a point was. A y axis with a few marked temperatures, and on hover or touch the value and its time.
- **The admin page over plain HTTP, as an option** (owner, 20.12.2026): HTTPS stays the default, as now, but a setting turns TLS off and serves the page over plain HTTP on port 80, for a network where the certificate's warning or a proxy that ends TLS itself makes HTTPS a nuisance. To decide when it is built: where the switch lives (a `network` register, `heatbus network --plain-http`), that the session cookie then drops `Secure` and the `__Host-` prefix (a browser refuses both over HTTP), that `same_origin` takes `http://`, and that the page says it is unencrypted. Until then port 80 only redirects.
- **The admin panel: devices and updates in view** (owner, 2026-12-15): a status page with every device (path, type, firmware version, link health and counters, errors, age), and during a firmware update what exactly happens and what the rollout waits for: which device is being updated, the transfer's progress, the trial and its outcome, the coordinator's healthy minutes still to go (`Rollout::stable_in_ms`), a device that failed the image and why, and the health period between devices once there is more than one. The data is in the registers (the inventory, the `update` block, error and link counters, and the rollout page at 0x0800, built 2026-12-15). Shown since 20.12.2026: every device's path, type, firmware, whether it answers and its errors, on a page of its own; since 21.12.2026 an update as it goes: which devices are sent the image and how far, which hold it for the go, their trial, a device that failed and why, the pause and the retry. Not yet: a device's link counters, age or uptime, how long the root's trial still takes, the health period between devices.
- **The release key's keeping** (built 20.12.2026, `updates.md`, "Signed releases"): the bench's key was made on the PC that builds the releases, `~/.config/heatbus/release-key.pem`. Before a root is installed, the owner decides where the key lives (the PC, or offline and brought out for a release) and keeps a copy offline: a lost key means every root updated by hand. A passphrase on the key file is not built.
- **An upload while the devices are being updated** (review, 21.12.2026): the page does not offer it, but the root takes one, from an old tab or a script, and restarts in the middle of a child's transfer, which then begins again; the line allows the same. Whether the root should refuse is the owner's.
- **An upload takes the second of the root's two connections** (21.12.2026): for its minute, another browser, or a second tab, finds the root busy. To weigh with the root's RAM (`network.md`, "The root at the edge of its flash and RAM").

### Before anything is installed

- **Safe mode's retry after an hour** has run on the host only, not on the bench.
- **A parent that restarts before a manual setpoint went down loses it** (bench, 17.12.2026): K1, changed 0.2 s before `cmd = reboot`, came back with 18.0 °C and took K2's 19.5 ten seconds later, as a parent just started takes its child's. A change normally goes down within a second, so this needs an unlucky moment, or a child out of reach. Keeping in flash what both last agreed on would end it.
- **What crashed a device, kept for the next start** (an idea, 17.12.2026): the kept RAM (`heatbus_rp::kept`) has room for a panic's file and line, which a register could show, so a crash in a wall is not only counted.
- **A wrong sensor noticed** (review, 17.12.2026; a proposal). A temperature that is plausible but wrong keeps a room hot or cold all winter, with no error. The unit has two more thermometers (SCD41, BMP390): raise an error where they disagree by about 3 K for an hour, or where the reading has not moved by one step in a day, and treat the zone as lost (§10.4).
- **An independent limit on the flow temperature** (review, 17.12.2026; a proposal). heatbus opens and closes loops and does not control the water's temperature, so nothing of it can protect a floor from a boiler that sends water too hot. That takes a thermostat on the supply pipe, wired to the boiler by its installer. Not a software blocker.
- **Touch and the sensors on one I²C bus for an hour,** on the unit's own board if they share one there: on the 1.43" board they share I²C1, on the 1.75" board's header the sensors have I²C0 to themselves.
- **Protocol 1.1 released.** Claude goes through the provisional registers (`docs/registers.md` lists them) and the open proposals in the notes once more, and drops the marks; the owner does not review them one by one (17.12.2026). After it the `update` block never moves.
- **The release archive's keeping** (built 20.12.2026, `updates.md`, "A release in one command"): `~/.local/share/heatbus/releases` is on the PC alone, and it is also the record of the numbers used. A copy offline with the key, or the archive in a place that is backed up, before a root is installed. A rebuild from a fresh clone, or on another PC, to see that the kept `Cargo.lock` and toolchain give the same bytes, is not tried.
- **Bench checks still open:** the DS3231 through a power cut, and its drift; a power cut during a flash save; a flash that fails; the touch at the glass's edge; a subtree of many devices.
- **A card for the cabinet** (review, 17.12.2026): that pulling the plug heats the house as before, which loop is which zone, where the design is, what the LED's blinks mean. The cheapest failsafe there is.

## Improvements

### Heating and the tree

- **The dew point averaged over hours,** so that a shower does not heat the floor (§10.5).
- **A lost zone's duty from its own last days,** bounded, instead of 30 % for every room in every season (§10.4).
- **A floor of its own against frost** (§8.5); today the lowest setpoint, 5.0 °C, is the only one.
- **Overlap the zones' openings rather than spread them** (review, 17.12.2026), once the TPI runs: a boiler whose minimum is far above the average load then starts less often. Test both in the first season.
- **How many devices one link takes:** a parent needs about 0.35 s of line to read one device in full, so about 20 fit behind one child at 9600 baud, not the 48 zones a house may have. Say so in §18.3, or let the sweep grow with their number.
- **Child coordinators (§4.5):** `refresh_now` past the child; a child that knows its parent (`uplink_slave` written by the parent at configuration) raising "parent silent".
- **Link speed (§5.1):** 9600 stays every device's start and fallback. Later, a speed per link: a parent raises a link (19200 or 38400 for traffic, 115200 for transfers) and drops back to 9600 after repeated failures; measured on the 30 m cable with B2's 230 V part. Load at 9600 today: ~5 % on a room-unit link, ~25 % on a parent's link to a child of 6 units, ~70 % at 20. **A faster link changes the clock's timing:** `child::CLOCK_LEAD_MS` is the clock write's frame time at 9600 baud (14 ms), asserted at 9600; at another speed it must become the link's own (about 1.2 ms at 115200), or each hop's clock lands that far off. Re-measure the hop on the bench then.
- **A hold "until the next change" ends an hour off** on the night the clocks change (found by reading, not confirmed).
- **The time from the network is taken whatever it says:** refuse a jump of more than a day once the clock is valid.

### Updates

- **A release takes 2 minutes 12 s on the bench** (18.12.2026). The owner, the same day: the trials and the go stay as they are in a house, on the bench too, since a bench release that differs from a real one tests something else; releases go over the bus, not through the probes, and whoever sends one works on meanwhile instead of waiting (`heatbus rollout wait`); every device takes every release, as one version for the whole house is worth more than the erase cycles (one a sector every second release, of about 100,000). Of the time, 36 s is the PC's transfer and the rest two trials in a row, the root's and then everyone else's. What could still go, Claude's guess at the gain first:
  - the room unit's image sent before its coordinator boots the release, so the unit boots at the go with its coordinator and confirms about 15 s sooner; the root's "done" does not move. It lies inside the coordinator's image as a static the linker places, where a coordinator that only holds the image cannot find it. A trailer at the release file's end (a magic word, the unit image's offset and length) would say where; that is a format every later release must keep, and the unit would get its image from a coordinator that has never run it. To weigh with `tools/release`, which would write it (owner, 18.12.2026: not now);
  - a smaller image: the build is 695 KB of code, 394 KB of read-only data (the Wi-Fi chip's firmware 231 KB, the room unit's image 98 KB; since 18.12.2026 also the AMOLED unit's, 215 KB, a release of 1.45 MB) and 47 KB of initialised data, nearly all of it the pollers' static, mostly zeros; one TLS library in place of two is the only large part. The crypto crates at `opt-level = "s"` were measured on 16.12.2026: 16 KB larger and six times slower (`firmware/CLAUDE.md`);
  - compression (gzip 734 KB, zstd 665 KB, xz 602 KB of 1.22 MB): 20 s at 1 Mbaud, for a decompressor in the update path and a change to the `update` block. Not worth it now.
- **1 Mbaud on the 30 m cable and through transceivers on both ends** is not tried: the bench's fast hops are the PC's adapter through one 4777 and a plain UART link between K1 and K2. A line that fails falls back to 115200 by itself.
- **The logic analyser cannot show a 1 Mbaud line** (its captures stopped early at 2 MHz): a fault there is found from counters and logs.
- a health period between devices once a coordinator has more than one; the pause stored;
- the LED showing `update_failed` (no blink code for it yet);
- a staged switch-over (send everywhere, then apply together), if an incompatible change ever needs one: `ready` lives only in RAM, so a device that restarts in between needs the image again;
- the room unit confirmed a trial image 13 s after its reboot on the second rollout, against 3 s on the first: harmless within the 60 s trial, cause not looked into.
- a transfer that ends early leaves the device at 115200 baud for 10 s, stale for that long; then it comes back by itself;
- while an image was sent on at 115200, about every second long reply from the child came cut short and was read again (17.12.2026). Since 18.12.2026 a PIO line above 9600 receives by DMA, and K1's log of a transfer at 1 Mbaud shows none; not looked for at 115200;
- after a root restarts, children offer an image that failed again, as the design says; worth weighing.
- **The PC's line to K1 during a transfer (owner, 16.12.2026: check later):** K1 dropped 1 and 3 truncated frames from the PC during the 0.40 and 0.42 transfers at 115200 baud, each retried. Not the flash (the PC waits for a reply while a sector is written); suspect the FTDI adapter at 115200. Capture the line with the logic analyser during a transfer. Not seen at 1 Mbaud, where K1 receives by DMA (18.12.2026: no reply lost in two timed transfers).

### MQTT and Home Assistant

- **MQTT's deadbands as settings (§13.4);** fixed in code today.
- **Check whether MQTT needs throttling (owner, 2026-12-17),** as sensor values may change fast. What limits it today (`heatbus_node::mqtt::publish`): CO₂, pressure, light and the other measurements go out every 30 s whatever they do; a zone's state goes out on a change past its deadband (0.05 °C, 0.5 % humidity, 2 % duty; anything else at any change), with no minimum time between two messages. Since the same day a change of a setpoint is published at once, at most as often as the looks find one (four times a second, `tree.md`); a measurement still waits for the publisher's second. So the case to measure is a zone whose temperature or humidity keeps crossing its band, such as a draught or a hand on the sensor: count the messages a minute, for one zone and for all, and what Home Assistant's recorder stores. If it is too much, a minimum interval a zone for the measured values; a setpoint, mode or output change should still go out at once.
- **MQTT discovery (owner, 16.12.2026):** announce only the sensors a unit has (its `sensor_flags`), so HA shows no humidity or CO₂ entity for a unit without that sensor, rather than one reading unknown; withdraw and announce again when a unit's sensors change.
- **The Home Assistant card, second version** (owner, 17.12.2026: fine for now, to revisit): the card works on the owner's dashboard, but it cannot start a hold. And in Manual with no hold running, "Now" and "Normal" set the same value: two inputs for one thing, to design away, on the card and for the standard entities.
- **MQTT without TLS sends its password in the clear:** the tool should say so when it is set up that way.

### The room unit's glass

- **Custom date and time templates** (owner, 2026-12-10: keep the presets for now): a template such as "%a %d %b" in place of `date_format`'s presets. It needs a string register type in the spec and its generator, a length limit, and validation on write.
- **ADJUST's way in and out** (owner, 2026-12-14): ADJUST fades in and out like other screens (200 ms). That is fine, but something smoother would be nicer. One idea to start from: home's setpoint grows into ADJUST's figure on the first detent, and the applied value shrinks back into its place on home, instead of a cross-fade. The scenes already animate figures and fades (`heatbus_display`), so the motion would be a new transition between two scenes.
- **An update shown on the glass** (owner, 18.12.2026): while the unit receives an image, the glass says so, with its progress where it can (`update_received` of the image's size), and that it will restart.
- **The restart into a new image, smoother** (owner, 18.12.2026, after release 0.97): the unit goes dark at once, and as it starts the temperature seems drawn already while the board still sets up, lagging. An out animation before the reboot; after it, a simple graphic or loader until the link, sensors and settings are ready, then the home screen's own entrance, the first frame drawn only once the unit can be touched. Check first what the glass shows during start-up, and how long.
- **CO₂ from 20000 ppm is drawn over the ring** (found by reading, not confirmed).

### The tools

- **The tool's network-only reset** (`heatbus`): forget the network's settings and nothing else.
- **A board's port modes set in one step** at installation.
- **`heatbus … | head` panics** on the closed pipe. Harmless, and ugly.
- **`heatbus zone Bath`** finds "Bathroom", which is in use, before an unused zone named exactly "Bath".
- **node-sim saves after 5 s,** as §12.3 says; the devices after 2 s. One of the two is to change.

### The code

- **A room unit's reply wakes core 0 hundreds of times** (18.12.2026, the AMOLED unit: about 390 times a second with its link polled, 15 without): most likely `heatbus_rp::rs485::Port::transmit`, which waits for the UART to drain by polling every eighth of a character, up to 32 characters. Not looked into; any change there is measured on the analyser, as the direction pin's timing depends on it.
- **A poller answered in no time can be due again at the same millisecond** (node-sim's house, 20.12.2026): with the root's and its child's pollers each run until nothing was due, the house hung. The house now runs one transaction a port a step; a real line takes 12 ms at least. Worth a look: which poller, and whether a write that the child takes only at its next advance is sent again at once.
- **Lossy-line tests for more:** 20 to 48 devices below a child, and replies lost at random. Nearly every bug the review found in the pollers was "two replies lost".
- **`coordinator/mod.rs` split** into the bank, the advance and the inventory, and the child poller's tests moved out of it.
- **About 125 `pub` items of `heatbus-node`** that nothing outside uses made `pub(crate)`, so that the compiler finds dead code. Already known to be used by tests alone, or by nothing: `condensation::floor`, `condensation::guard_active`, `failsafe::zone_duty`, `time::last_sunday`, `Errors::is_set`, `DeciCelsius::to_centi`, `timing::t15_us`, `pdu::MAX_PDU`, `Regulator::word`, `Config::port_of`.
- **CI:** GitHub's actions at versions that run on a current Node.js (a warning today); `cargo audit` once a week.
- **Dependencies:** embedded-tls's two panics reported upstream, so that the copy in `third-party/` can go; `crypto-bigint` 0.5.5 (RUSTSEC-2026-0387, timing) goes with the release of it that takes a newer one; the yanked `serde` 1.0.229.
- **"A register added after 1.0 must default to 0":** the generator checks only registers that state a default. Check the others, or say less.

## To design with the owner

- **Auto and Manual, designed as a whole** (owner, 2026-12-15: "we will have to come up with some design for the automatic/manual modes, but probably later"): how a zone's mode is chosen and shown (at the wall, in HA, the admin panel), what ∞ means in each (§8.3's pause of the schedule; owner: pausing a schedule is just Manual, so ∞ may not be needed at all, or Manual is the UX for it, to weigh then), and what a `set` equal to the base does. Schedules live on the coordinators and run without HA; their main editor is the admin panel, HA reads them (whether it writes them is open). HA is a convenience layer: it sets the current setpoint, for a hold or for good, perhaps entering Manual with it (owner, 2026-12-15).
- **The admin page in Polish, beside English** (owner, 21.12.2026: an idea; where the choice lives is open). Three ways: a language setting of the page's own in the root; the house's language, which the room units' glass already takes; or the browser's alone, in `localStorage`. Claude's suggestion: the house's language as the default, so a new browser opens in what the glass speaks, with a choice on the page kept in `localStorage` for that browser; no new register. The page's words would move out of the modules into one table a language, as `heatbus_display::words` has them.
- **What the room unit shows without its coordinator** (owner, 2026-12-17: to discuss): the glass's appearance (language, time and date formats) kept in flash, so a unit that restarts while its link is down does not fall back to the defaults and show the wrong language (done 18.12.2026: the AMOLED unit stores its NVM registers, the appearance among them, as the Pico 2 unit did); and an RTC on the room unit, so it keeps the time through a restart without its coordinator (aesthetic more than functional). Neither unit has a clock of its own, so after a restart the clock waits for the coordinator's `local_time`.
