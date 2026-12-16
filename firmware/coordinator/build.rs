//! Puts `memory.x` on the linker search path and adds the cortex-m-rt and
//! defmt linker scripts.
//!
//! It also embeds the room unit's image of the same release, which the
//! coordinator passes down to its units (§12.7: one release file). The image
//! is the binary that `HEATBUS_ROOM_UNIT_BIN` names, made by
//! `rust-objcopy -O binary` from the room unit's ELF, as it is: the firmware
//! flags it for try before you buy and hashes it at start-up
//! (`heatbus_node::update::image::Image`). Without the variable the
//! coordinator carries no image, and updates no unit.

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

    println!("cargo:rerun-if-env-changed=HEATBUS_ROOM_UNIT_BIN");
    let image = match env::var_os("HEATBUS_ROOM_UNIT_BIN") {
        Some(path) => {
            let path = PathBuf::from(path);
            println!("cargo:rerun-if-changed={}", path.display());
            fs::read(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
        }
        None => Vec::new(),
    };
    fs::write(out.join("room-unit.bin"), &image).expect("writing room-unit.bin");
}
