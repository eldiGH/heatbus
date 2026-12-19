//! `heatbus-release`: the release key, and a coordinator's image signed
//! with it (§12.7).

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use heatbus_modbus_cli::{fw_version, signature_path};
use heatbus_node::update::signature::{RELEASE_KEY, Signed};
use heatbus_release::{PUBLIC_KEY_FILE, default_key, new_key, public, public_hex, read_key, sign, verify, write_key};

/// The release key, and a coordinator's image signed with it: the root
/// takes no image without its signature (§12.7).
#[derive(Parser)]
#[command(version, after_help = EXAMPLES)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Make a new release key: the private one in KEY, readable by you
    /// alone and never written over, the public one into the repository
    /// for the firmware. Releases from then on take it; a house whose root
    /// runs an older key gets it in a release signed with that one.
    Keygen {
        /// The private key (default: `$HEATBUS_RELEASE_KEY`, else
        /// `~/.config/heatbus/release-key.pem`).
        #[arg(long)]
        key: Option<PathBuf>,
        /// The public key's file.
        #[arg(long, default_value = PUBLIC_KEY_FILE)]
        public: PathBuf,
    },
    /// Sign IMAGE, a coordinator's release as `rust-objcopy -O binary`
    /// makes it, whose `fw_version` is VERSION: writes IMAGE.sig.
    Sign {
        image: PathBuf,
        /// Its `fw_version`, major.minor.
        #[arg(long)]
        fw_version: String,
        /// The private key (default: `$HEATBUS_RELEASE_KEY`, else
        /// `~/.config/heatbus/release-key.pem`).
        #[arg(long)]
        key: Option<PathBuf>,
    },
    /// Check IMAGE.sig against IMAGE and the key the firmware takes.
    Verify { image: PathBuf },
}

const EXAMPLES: &str = "Examples:
  heatbus-release keygen
  heatbus-release sign coordinator.bin --fw-version 1.0
  heatbus-release verify coordinator.bin
  modbus-cli update coordinator.bin            # sends coordinator.bin.sig with it";

fn main() -> Result<()> {
    match Args::parse().command {
        Command::Keygen { key, public: public_file } => {
            let path = key.map_or_else(default_key, Ok)?;
            let new = new_key();
            write_key(&path, &new)?;
            let hex = public_hex(&public(&new));
            fs::write(&public_file, &hex).with_context(|| format!("writing {}", public_file.display()))?;
            println!(
                "private key: {} (keep it offline, and a copy of it: a lost key takes a new one by hand)",
                path.display()
            );
            println!("public key:  {} ({})", public_file.display(), hex.trim());
            println!("rebuild the firmware: releases from then on take this key");
        }
        Command::Sign { image, fw_version: version, key } => {
            let version = fw_version(&version)?;
            let path = key.map_or_else(default_key, Ok)?;
            let key = read_key(&path)?;
            let bytes = fs::read(&image).with_context(|| format!("reading {}", image.display()))?;
            let signed = sign(&bytes, version, &key, &RELEASE_KEY)?;
            let out = signature_path(&image);
            fs::write(&out, signed.to_string()).with_context(|| format!("writing {}", out.display()))?;
            println!("{}: {} bytes as sent, signed", out.display(), signed.image.size);
        }
        Command::Verify { image } => {
            let bytes = fs::read(&image).with_context(|| format!("reading {}", image.display()))?;
            let path = signature_path(&image);
            let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
            let signed = Signed::parse(&text).with_context(|| path.display().to_string())?;
            verify(&bytes, &signed, &RELEASE_KEY)?;
            let [major, minor] = signed.image.version.to_be_bytes();
            println!("{}: the release key's signature of {major}.{minor}", path.display());
        }
    }
    Ok(())
}
