# Commands: host tools and bench

The everyday build and test commands are in `CLAUDE.md`. `PATH` is node-sim's pty, or `/dev/ttyUSB0` for a real device.

**One program on the adapter at a time.** Two collide without an error: on 17.12.2026 a script left polling slowed an update from 115200 to 9600 baud, 14 minutes instead of 2. Check with `pgrep -a heatbus` first. An update started again goes on from where it stood.

**The adapter's latency timer.** An FTDI adapter hands a short reply to the PC only when its latency timer runs out, 16 ms as Linux leaves it; every command is slower for it, and a firmware transfer at 1 Mbaud several times slower (`docs/notes/updates.md`). `modbus-cli update` sets it to 1 ms where it may write it, and warns where it may not. To have it at 1 ms for every FTDI adapter from the moment it is plugged in, once, as root:

```bash
echo 'ACTION=="add", SUBSYSTEM=="usb-serial", DRIVER=="ftdi_sio", ATTR{latency_timer}="1"' | sudo tee /etc/udev/rules.d/99-ftdi-latency.rules
sudo udevadm control --reload && sudo udevadm trigger --subsystem-match=usb-serial   # or plug the adapter in again
cat /sys/bus/usb-serial/devices/ttyUSB0/latency_timer                                # 1
```

**A release from a script:** `modbus-cli update` returns once the device at the port has confirmed the image; `heatbus rollout wait` then follows the rollout until the devices on that coordinator's ports run it, and fails where it halted. Devices further down follow within about a minute: `heatbus status` lists each one's version.

```bash
cargo run -p heatbus-node-sim -- --help      # simulated room unit on a pty (prints the /dev/pts path) or on --device
cargo run -p heatbus-node-sim -- --root 127.0.0.1:8099   # a simulated house for the admin page (password `simulated`);
                                             # then in admin-page/: HEATBUS_ROOT=http://127.0.0.1:8099 npm run dev
                                             # --spare-ports: three ports more on each coordinator, nothing on them;
                                             # --no-room 3: that room unit is in no room, as a new one is;
                                             # --silent 0,6: those zones' room units never answer (the failsafe);
                                             # with --silent-after 30 they answer for 30 s first (silent since when);
                                             # --wrong-sensor 1,6: those answer, and do not believe their thermometer;
                                             # --rollout plays a release's rollout, --rollout-fails 1 with that unit
                                             # failing once, for the release's card on the page's Devices
cargo run -p heatbus-screens -- --out DIR    # the room unit's screens as PNG files
cargo run -p heatbus-modbus-cli -- -d PATH read|write|poll   # PATH: node-sim's pty, or /dev/ttyUSB0 for a real room unit
cargo run -p heatbus-modbus-cli -- -d PATH poll --clock --set language=english   # poll, keeping the PC's clock and the glass's language on the unit
cargo run -p heatbus-modbus-cli -- -d PATH poll --setpoint 21.5 --hold 23:2h      # pass setpoint commands on once, as HA would; a hold in s, m, h or d (16:3d)
cargo run -p heatbus-modbus-cli -- -d PATH write zone=3 setpoint_min=16 setpoint_max=24   # a coordinator at PATH: zone 3's limits
cargo run -p heatbus-modbus-cli -- -d PATH --path 1 read     # the room unit on the coordinator's port 1, from its mirror
cargo run -p heatbus-modbus-cli -- -d PATH inventory          # what the coordinator at PATH holds; `refresh 1` reads port 1 in full at once
cargo run -p heatbus-modbus-cli -- -d PATH zones              # the zones the coordinator at PATH regulates: name, open or closed, target, room, duty, source
cargo run -p heatbus-modbus-cli -- -d PATH name 0 "Living room" # zone 0's name (up to 24 bytes of UTF-8; "" clears it); without it, show it
cargo run -p heatbus-modbus-cli -- -d PATH schedule 0 WEEK.txt # zone 0's levels and week from a file ("level 1 21.0", "level 2 18.0", then "mon-fri 06:30-08:00 1  22:00-06:30 2", the rest Normal); without the file, show them
cargo run -p heatbus-modbus-cli -- -d PATH write zone=0; … write zone_unit=1   # a fresh coordinator finds its room unit once a parent talks to it (§4.9), and regulates no zone until a zone's unit is [1]
cargo run -p heatbus-modbus-cli -- -d PATH clock --set           # the coordinator's clock: set to the PC's, then how far off it is
cargo run -p heatbus-modbus-cli -- -d PATH mirror             # the PC as the parent of the coordinator at PATH: its subtree through its window
cargo run --release -p heatbus-release -- build --fw-version 0.106   # a release built, signed and kept: ~/.local/share/heatbus/releases/0.106/heatbus-0.106.bin and its .sig, and heatbus-0.106.release for the admin page (§12.7); refuses a version not above the last, and changes not committed
cargo run -p heatbus-release -- list                            # the releases kept, and the next version
cargo run -p heatbus-release -- sign IMAGE.bin --fw-version 0.2   # IMAGE.bin.sig: the release key's signature, which a root takes no image without (§12.7); the key: ~/.config/heatbus/release-key.pem
cargo run -p heatbus-release -- pack IMAGE.bin                 # the .release file the admin page takes, of a release built before it was written
cargo run -p heatbus-release -- place --fw-version 0.244 9c3a12f0   # the source file a panic of that release crashed in, from the `crash_place` a device's page shows
cargo run -p heatbus-modbus-cli -- -d PATH update IMAGE.bin   # a firmware image to the device at PATH (§12.7), with IMAGE.bin.sig and its version; unsigned, give --fw-version 0.2; building a release: firmware/coordinator/README.md
cargo run -p heatbus -- -d PATH status | zones | zone NAME [KEY=VALUE…] | house | ports [COORD] [--set PORT=MODE] | map UNIT ZONE | unit UNIT [KEY=VALUE…] | restart [DEVICE] | channels [COORD] [--min-open METRES] [--test CHANNEL|ZONE=open|closed [--for MINUTES]] | coordinator [COORD] [--name NAME] | network [root=on wifi=NAME mqtt=HOST] [--password] [--mqtt-password] | backup FILE | restore FILE | rollout [wait]   # the same in human terms; UNIT is a path, 2,1 being port 1 of the coordinator on port 2
cd firmware && PROBE_RS_PROBE=2e8a:000c:SERIAL cargo run --release -p heatbus-coordinator   # with two probes attached, pick one
probe-rs download --chip RP235x --probe 2e8a:000c:SERIAL --binary-format bin --base-address 0x10002000 RELEASE.bin   # a release into partition A through the probe; again at 0x101C1000 for B, then `probe-rs reset`. Write the same release to every board, or the rollout replaces it
cd firmware && picotool load -x target/thumbv8m.main-none-eabihf/release/heatbus-display-bench -t elf -f   # AMOLED board, over USB
cd firmware && defmt-print -e target/thumbv8m.main-none-eabihf/release/heatbus-display-bench serial --path /dev/serial/by-id/usb-heatbus_heatbus_display_bench_*-if00
cd firmware && picotool load -p 0 -v -x target/thumbv8m.main-none-eabihf/release/heatbus-room-unit-amoled -t elf -f   # the AMOLED room unit, into partition A (put on the partition table once: its README)
cd firmware && python3 ../tools/bench/ui_console.py /dev/serial/by-id/usb-heatbus_heatbus_room_unit_*-if00 | defmt-print -e target/thumbv8m.main-none-eabihf/release/heatbus-room-unit-amoled stdin   # the AMOLED room unit: type keys, read the log
```

## The admin page's certificate, renewed by a script

What a renewal's hook runs (certbot's `--deploy-hook`, for one) to give the root its new certificate: a login, then the chain and the key in one body (`admin-page.md`, "The owner's own certificate as built"). The key must be ECDSA P-256 (certbot: `--key-type ecdsa --elliptic-curve secp256r1`). The password lies alone, without a line's end, in a file only the hook's user can read. The first time, under the self-signed certificate, it needs `--cacert` with the root's own (`firmware/coordinator/README.md`) and the name `heatbus`.

```bash
#!/bin/sh
# ROOT=https://heatbus.example.com PASSWORD_FILE=... FULLCHAIN=.../fullchain.pem KEY=.../privkey.pem
set -e
jar=$(mktemp); trap 'rm -f "$jar"' EXIT
curl -fsS -c "$jar" -H "Origin: $ROOT" --data-urlencode "password@$PASSWORD_FILE" "$ROOT/login"
cat "$FULLCHAIN" "$KEY" | curl -sS --fail-with-body -b "$jar" -H "Origin: $ROOT" \
  -H "Content-Type: application/x-pem-file" --data-binary @- "$ROOT/certificate"
```

A refusal ends it with curl's 22 and says why. Tried 21.12.2026 against node-sim's house, taken and refused; not yet against a root on the bench.
