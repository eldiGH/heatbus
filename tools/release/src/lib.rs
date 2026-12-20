//! `heatbus-release`: a release of heatbus's firmware, made (§12.7). The
//! release key and signatures ([`key`]); a release built, signed and kept
//! in one step ([`make`]), into the archive of every release made, which
//! refuses a version already used ([`archive`]).
//!
//! A release is one file, the coordinator's image with the room units' of
//! the same version inside it (`firmware/coordinator/build.rs`), and its
//! signature beside it.

pub mod archive;
pub mod key;
pub mod make;

use std::path::PathBuf;

use anyhow::{Context, Result};

/// heatbus's directory in one of the user's: `$<xdg>/heatbus`, else
/// `~/<fallback>/heatbus` (the XDG base directories).
fn user_dir(xdg: &str, fallback: &str) -> Result<PathBuf> {
    let base = match std::env::var_os(xdg) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME").with_context(|| format!("neither {xdg} nor HOME is set"))?)
            .join(fallback),
    };
    Ok(base.join("heatbus"))
}
