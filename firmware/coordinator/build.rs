//! Puts `memory.x` on the linker search path and adds the cortex-m-rt and
//! defmt linker scripts.
//!
//! It also embeds the room unit's image of the same release, which the
//! coordinator passes down to its units (§12.7: one release file). The image
//! is the binary that `HEATBUS_ROOM_UNIT_BIN` names, made by
//! `rust-objcopy -O binary` from the room unit's ELF; it is flagged here for
//! try before you buy, padded to an even length, and hashed. Without the
//! variable the coordinator carries no image, and updates no unit.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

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
            let mut image = fs::read(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
            if image.len() % 2 == 1 {
                image.push(0xFF);
            }
            heatbus_node::update::image::try_before_you_buy(&mut image)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            image
        }
        None => Vec::new(),
    };
    let sha256: [u8; 32] = Sha256::digest(&image).into();
    fs::write(out.join("room-unit.bin"), &image).expect("writing room-unit.bin");
    let mut consts = String::from("/// The room unit's image's SHA-256.\npub const SHA256: [u8; 32] = [");
    for b in sha256 {
        write!(consts, "{b:#04x}, ").expect("writing to a string");
    }
    consts.push_str("];\n");
    fs::write(out.join("room_unit_image.rs"), consts).expect("writing room_unit_image.rs");
}
