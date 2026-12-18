//! Puts `memory.x` on the linker search path and adds the cortex-m-rt and
//! defmt linker scripts.
//!
//! It also embeds the room unit's images of the same release, one for each
//! board, which the coordinator passes down to its units (§12.7: one release
//! file): the binaries that `HEATBUS_ROOM_UNIT_BIN` (the Pico 2 room unit,
//! `heatbus-room-unit`) and `HEATBUS_ROOM_UNIT_AMOLED_BIN` (the AMOLED room
//! unit, `heatbus-room-unit-amoled`) name, each made by
//! `rust-objcopy -O binary` from its ELF, as it is: the firmware flags it for
//! try before you buy and hashes it at start-up
//! (`heatbus_node::update::image::Image`). Without a variable the
//! coordinator carries no image for that board, and updates no unit of it.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    fs::write(out.join("memory.x"), include_bytes!("memory.x")).expect("writing memory.x");
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory.x");

    println!("cargo:rustc-link-arg-bins=--nmagic");
    println!("cargo:rustc-link-arg-bins=-Tlink.x");
    println!("cargo:rustc-link-arg-bins=-Tdefmt.x");

    for (var, file) in
        [("HEATBUS_ROOM_UNIT_BIN", "room-unit-pico2.bin"), ("HEATBUS_ROOM_UNIT_AMOLED_BIN", "room-unit-amoled-175.bin")]
    {
        println!("cargo:rerun-if-env-changed={var}");
        let image = match env::var_os(var) {
            Some(path) => {
                let path = PathBuf::from(path);
                println!("cargo:rerun-if-changed={}", path.display());
                fs::read(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
            }
            None => Vec::new(),
        };
        fs::write(out.join(file), &image).unwrap_or_else(|e| panic!("writing {file}: {e}"));
    }
}
