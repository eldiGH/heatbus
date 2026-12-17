# What is missing

The pieces heatbus still needs before it can run a house, not in order. Ideas and improvements to what already works are in [`backlog.md`](backlog.md); what each step has shown so far is in [`status.md`](status.md). `§` and `B` numbers refer to the design document, "the owner" is the project's owner.

Take a piece off this list in the commit that finishes it. Written 2026-12-17, against `main`.

## Heating

- **The actuators (step 4, B3; §6.2, §10.1, §10.3, §10.6).** Regulation works out each zone's state and drives nothing: the outputs are registers and a log line. Missing: the driver for the 74HC595 chain, the NC/NO mapping applied to it (`heatbus_control` has it), the staggered switch-on, the minimum open pipe length. The channels and loop lengths can already be configured. On the bench: inrush and travel times of the chosen actuator, NO and NC, with the INA226.
- **The failsafe relay and the detection of an actuator's type (B5; §6.2, §6.3).** Nothing built: the kick from software, what the relay does when it stops, the 74HC165 readback.
- **Regulation's second phase (§10.3).** Hysteresis runs; of the TPI in `heatbus-control`, only the fixed safe duty uses anything.
- **The power supply with every actuator at once (B4), and the clock's holdover on its capacitor (B6).**
- **The 30 m cable beside a loaded 230 V cord (B2's second half).**

## The room unit

- **One firmware for the real unit.** Today there are two halves. `heatbus-room-unit` has the settings in flash, updates over the bus, the RS-485 direction pin and real sensors, and no screen. `heatbus-ui-bench` has the screen, touch and ring, and answers its coordinator, but stores nothing and takes no updates. The product is both in one, on the 1.75" board first.
- **Updates for more than one kind of room unit.** A coordinator carries only the Pico 2 unit's image and offers it only to that board (`board`, 0x0024; a proposal). The AMOLED unit is flashed over USB. Missing: an image a board in the release, and the AMOLED board booting from a partition table.
- **The unit's board (§7):** the bare panel, RS-485, 24 V to 3.3 V, the ring's input, sensors away from the warm parts. Before it: the buck converter through the SCD41's peaks with the display lit (B7), the panel at 5 % brightness and touch through a real front (B8).
- **The case and the ring (§7.3):** the ring prototype (B11), the temperature error from the unit's own heat in the case (B9), the particle sensor's noise (B10), which decides whether it is fitted at all; it has no driver and no registers.

## The coordinator

- **Its board (§6):** the RP2350B, ports with their protection and switched 24 V, the shift registers, the relay, the clock chip. To decide with it: whether it has a USB port.
- **The root's button and recovery AP (§4.9).** Root is a flag set over the bus for now. With the button: root mode, the AP, the factory reset, two roots wired together raising an error.
- **The root finding its own ports.** The design has the root probe its unconfigured ports; the code (`Coordinator::may_probe`) wants a parent heard within 5 minutes and does not count the root flag. On the bench the PC plays that parent. Without it, set the mode: `write port_2_mode=room_unit`.
- **A failed trial's reason does not survive a change of release.** The trial leaves it in RAM at an address the linker chooses (`RECORD` in `firmware/rp/src/update.rs`), and the old image reads it at its own: `0x2006c324` in 0.52, `0x2007255c` in 0.53. So K1's rollbacks from 0.53 and 0.54 said `none`, and the cause took a probe to find. The record needs an address fixed for good.

## The network

- **The admin page itself (§4.9).** Its HTTPS server, certificate and redirect work and serve a placeholder. Missing: the login, a certificate of the owner's own uploaded, the page (zones, schedules, ports, devices, updates), backups through it.
- **Signed releases (§4.9, §12.7),** before the page takes an upload: the key, the signature, its check at the root.
- **MQTT's deadbands as settings (§13.4);** fixed in code today.
- **Check whether MQTT needs throttling (owner, 2026-12-17),** as sensor values may change fast. What limits it today (`heatbus_node::mqtt::publish`): CO₂, pressure, light and the other measurements go out every 30 s whatever they do; a zone's state goes out on a change past its deadband (0.05 °C, 0.5 % humidity, 2 % duty; anything else at any change), with no minimum time between two messages. Since the same day a change of a setpoint is published at once, at most as often as the looks find one (four times a second, `tree.md`); a measurement still waits for the publisher's second. So the case to measure is a zone whose temperature or humidity keeps crossing its band, such as a draught or a hand on the sensor: count the messages a minute, for one zone and for all, and what Home Assistant's recorder stores. If it is too much, a minimum interval a zone for the measured values; a setpoint, mode or output change should still go out at once.

## Before anything is installed

- **An independent limit on the flow temperature** (review, 17.12.2026; a proposal). heatbus opens and closes loops and does not control the water's temperature, so nothing of it can protect a floor from a boiler that sends water too hot. That takes a thermostat on the supply pipe, wired to the boiler by its installer. Not a software blocker.
- **Touch and the sensors on one I²C bus for an hour,** once the sensors are on an AMOLED unit: the touch driver and the sensor task share it there.
- **The embedded-tls fixes reported upstream,** so that the copy in `third-party/` can go.
- **Protocol 1.1 released:** the owner confirms the provisional registers (`docs/registers.md` lists them), after which the `update` block never moves.
- **The open proposals** in the notes beside this file, confirmed or changed.
- **A release made by one command** instead of the steps in `firmware/coordinator/README.md`, so that no release goes out under a number already used.

## What Claude would take next

Suggestions of 2026-12-17, the owner chooses:

1. The trial record at a fixed address: small, and every later failed update then explains itself.
2. The actuator chain (B3) once it is wired: the largest step towards heating a room.
3. One room-unit firmware for the 1.75" board, which also settles the settings it loses at a restart (`backlog.md`, "What the room unit shows without its coordinator").
