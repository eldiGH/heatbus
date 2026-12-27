//! `heatbus-release`: a release built, signed and kept in one step; the
//! release key, and a coordinator's image signed with it (§12.7).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use heatbus_modbus_cli::{fw_version, signature_path};
use heatbus_node::update::signature::{RELEASE_KEY, Signed};
use heatbus_release::archive::{self, Archive, version_name};
use heatbus_release::key::{
    PUBLIC_KEY_FILE, default_key, new_key, public, public_hex, read_key, sign, verify, write_key,
};
use heatbus_release::make::{self, Plan};

/// A release built, signed and kept; the release key, and a coordinator's
/// image signed with it: the root takes no image without its signature
/// (§12.7).
#[derive(Parser)]
#[command(version, after_help = EXAMPLES)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Make release VERSION: build both room units' firmwares and the
    /// coordinator's with their images inside, all as VERSION, sign it, and
    /// keep it in the archive with what it was built from. Refused where
    /// VERSION is not above every release in the archive, or with changes
    /// not committed. Run from the repository.
    Build {
        /// Its `fw_version`, major.minor: above every release made.
        #[arg(long)]
        fw_version: String,
        /// The private key (default: `$HEATBUS_RELEASE_KEY`, else
        /// `~/.config/heatbus/release-key.pem`).
        #[arg(long)]
        key: Option<PathBuf>,
        /// The archive (default: `$HEATBUS_RELEASES`, else
        /// `~/.local/share/heatbus/releases`).
        #[arg(long)]
        archive: Option<PathBuf>,
        /// Build changes not committed too, and keep their diff with it.
        #[arg(long)]
        allow_dirty: bool,
    },
    /// The releases in the archive, and the next version.
    List {
        /// The archive (default: `$HEATBUS_RELEASES`, else
        /// `~/.local/share/heatbus/releases`).
        #[arg(long)]
        archive: Option<PathBuf>,
    },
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
    /// Write the public half of the private key KEY that exists, as
    /// `keygen` would have: for a `release-key.pub` lost, or one `keygen`
    /// could not write.
    Public {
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
    /// Put IMAGE and its IMAGE.sig in one file, as `build` does, for the
    /// admin page to upload: `heatbus-0.127.release` beside
    /// `heatbus-0.127.bin`. For a release made before `build` wrote it.
    Pack { image: PathBuf },
    /// Check IMAGE.sig against IMAGE and the key the firmware takes.
    Verify { image: PathBuf },
    /// Name the source file a panic of release VERSION crashed in, from
    /// its `crash_place` (a device's page shows both): searched for in the
    /// release the archive keeps, which holds every device's image.
    Place {
        /// The `fw_version` that crashed, major.minor.
        #[arg(long)]
        fw_version: String,
        /// `crash_place`, in hex.
        place: String,
        /// The archive (default: `$HEATBUS_RELEASES`, else
        /// `~/.local/share/heatbus/releases`).
        #[arg(long)]
        archive: Option<PathBuf>,
    },
}

const EXAMPLES: &str = "Examples:
  heatbus-release build --fw-version 0.106      # ~/.local/share/heatbus/releases/0.106/heatbus-0.106.bin
  heatbus-release list
  heatbus-release keygen
  heatbus-release public                       # release-key.pub again, from the key there
  heatbus-release sign coordinator.bin --fw-version 1.0
  heatbus-release verify coordinator.bin
  heatbus-release pack heatbus-0.127.bin       # heatbus-0.127.release, for the admin page
  heatbus-release place --fw-version 0.244 9c3a12f0   # the file a panic of 0.244 crashed in
  heatbus-modbus-cli update coordinator.bin    # sends coordinator.bin.sig with it";

/// Write `key`'s public half to `file`, as the firmware reads it; the hex.
fn write_public(key: &p256::ecdsa::SigningKey, file: &Path) -> Result<String> {
    let hex = public_hex(&public(key));
    fs::write(file, &hex)
        .with_context(|| format!("writing {} (run from the repository's root, or give --public)", file.display()))?;
    Ok(hex)
}

/// The release at `image` and its signature beside it, checked against the
/// key the firmware takes.
fn signed_release(image: &Path) -> Result<(Vec<u8>, Signed)> {
    let bytes = fs::read(image).with_context(|| format!("reading {}", image.display()))?;
    let path = signature_path(image);
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let signed = Signed::parse(&text).with_context(|| path.display().to_string())?;
    verify(&bytes, &signed, &RELEASE_KEY)?;
    Ok((bytes, signed))
}

fn main() -> Result<()> {
    match Args::parse().command {
        Command::Build { fw_version: version, key, archive: dir, allow_dirty } => {
            let version = fw_version(&version)?;
            let archive = Archive::new(dir.map_or_else(archive::default_dir, Ok)?);
            archive.check_new(version)?;
            let key = read_key(&key.map_or_else(default_key, Ok)?)?;
            let repo = std::env::current_dir().context("the current directory")?;
            let made = make::make(&Plan { repo: &repo, version, key: &key, archive: &archive, allow_dirty })?;
            println!(
                "release {}: {}, {} bytes as sent, signed",
                version_name(version),
                made.release.display(),
                made.signed.image.size
            );
            println!("upload it on the admin page: {}", make::upload_path(&made.release).display());
            println!("or send it: heatbus-modbus-cli -d /dev/ttyUSB0 update {}", made.release.display());
        }
        Command::List { archive: dir } => {
            let archive = Archive::new(dir.map_or_else(archive::default_dir, Ok)?);
            let released = archive.released()?;
            for &version in &released {
                println!("{}", archive.release_dir(version).display());
            }
            match released.last() {
                Some(last) => println!(
                    "next: {}",
                    last.checked_add(1).map_or_else(|| "none, 255.255 was the last".to_owned(), version_name)
                ),
                None => println!("no release in {} yet", archive.dir().display()),
            }
        }
        Command::Keygen { key, public: public_file } => {
            let path = key.map_or_else(default_key, Ok)?;
            ensure!(
                !path.exists(),
                "{} exists (a key there is never overwritten): `heatbus-release public` writes its public half",
                path.display()
            );
            let new = new_key();
            // The public half first: where it cannot be written, no private
            // key is left behind without it.
            let hex = write_public(&new, &public_file)?;
            write_key(&path, &new).with_context(|| {
                format!("{} now names a key that was not kept: restore it from git", public_file.display())
            })?;
            println!(
                "private key: {} (keep it offline, and a copy of it: a lost key takes a new one by hand)",
                path.display()
            );
            println!("public key:  {} ({})", public_file.display(), hex.trim());
            println!("rebuild the firmware: releases from then on take this key");
        }
        Command::Public { key, public: public_file } => {
            let path = key.map_or_else(default_key, Ok)?;
            let hex = write_public(&read_key(&path)?, &public_file)?;
            println!("public key of {}: {} ({})", path.display(), public_file.display(), hex.trim());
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
        Command::Place { fw_version: version, place, archive: dir } => {
            let version = fw_version(&version)?;
            let hash = u32::from_str_radix(place.trim_start_matches("0x"), 16)
                .with_context(|| format!("{place} is no `crash_place`: up to eight hex digits"))?;
            let archive = Archive::new(dir.map_or_else(archive::default_dir, Ok)?);
            let image = archive.release_dir(version).join(make::release_file(version));
            let bytes = fs::read(&image).with_context(|| format!("reading {}", image.display()))?;
            match heatbus_node::crash::find_file(&bytes, hash) {
                Some(path) => println!("{path}"),
                None => bail!("{} holds no source file's path of hash {hash:08x}", image.display()),
            }
        }
        Command::Pack { image } => {
            let (bytes, signed) = signed_release(&image)?;
            let out = make::upload_path(&image);
            fs::write(&out, make::upload_file(&bytes, &signed)?)
                .with_context(|| format!("writing {}", out.display()))?;
            println!("{}: release {}, for the admin page", out.display(), version_name(signed.image.version));
        }
        Command::Verify { image } => {
            let (_, signed) = signed_release(&image)?;
            let path = signature_path(&image);
            println!("{}: the release key's signature of {}", path.display(), version_name(signed.image.version));
        }
    }
    Ok(())
}
