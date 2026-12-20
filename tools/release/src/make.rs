//! A release made in one step (§12.7): the steps
//! `firmware/coordinator/README.md` used to list by hand, and what keeps a
//! release rebuildable in years.
//!
//! 1. The version is checked against the archive ([`Archive::check_new`])
//!    and the key against the one the firmware takes, before anything is
//!    built.
//! 2. Both room units' firmwares are built with `HEATBUS_FW_VERSION` set
//!    (`heatbus_rp::fw_version!`), and made binary images by
//!    `rust-objcopy -O binary`.
//! 3. The coordinator is built with the same version and those images
//!    inside (`firmware/coordinator/build.rs`), and made the release file,
//!    `heatbus-<version>.bin`.
//! 4. The release is signed, `heatbus-<version>.bin.sig` beside it.
//! 5. The archive keeps, beside them, the room units' images, the three
//!    ELF files (a device's defmt log is read with its own), the firmware's
//!    `Cargo.lock`, `rust-toolchain.toml`, the toolchain's versions and the
//!    commit, in `BUILD`; with changes not committed, only where allowed,
//!    their diff too.
//!
//! The commands run in the repository's `firmware/` workspace; `cargo`
//! and `rust-objcopy` (cargo-binutils) are taken from the `PATH`.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use heatbus_node::update::signature::{ReleaseKey, Signed};
use p256::ecdsa::SigningKey;

use crate::archive::{Archive, version_name};
use crate::key::{self, PUBLIC_KEY_FILE};

/// The firmware's target.
pub const TARGET: &str = "thumbv8m.main-none-eabihf";

/// The coordinator's firmware: the release.
pub const COORDINATOR: &str = "heatbus-coordinator";

/// The room units' firmwares a release carries: each one's crate, and the
/// variable and file name `firmware/coordinator/build.rs` takes its image
/// by.
pub const ROOM_UNITS: [RoomUnit; 2] = [
    RoomUnit { package: "heatbus-room-unit", variable: "HEATBUS_ROOM_UNIT_BIN", file: "room-unit-pico2.bin" },
    RoomUnit {
        package: "heatbus-room-unit-amoled",
        variable: "HEATBUS_ROOM_UNIT_AMOLED_BIN",
        file: "room-unit-amoled-175.bin",
    },
];

/// A room unit's firmware in a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomUnit {
    /// Its crate in `firmware/`, and its ELF's name.
    pub package: &'static str,
    /// The variable the coordinator's build takes its image's path from.
    pub variable: &'static str,
    /// Its image's file name in the archive, as the coordinator's build
    /// names it.
    pub file: &'static str,
}

/// The release file of `version`, as the archive names it.
pub fn release_file(version: u16) -> String {
    format!("heatbus-{}.bin", version_name(version))
}

/// What a release is made from.
#[derive(Clone, Copy, Debug)]
pub struct Plan<'a> {
    /// The repository's root.
    pub repo: &'a Path,
    /// Its `fw_version`.
    pub version: u16,
    /// The release key.
    pub key: &'a SigningKey,
    /// The key the firmware takes, which `key` must be.
    pub trusted: &'a ReleaseKey,
    /// Where it is kept.
    pub archive: &'a Archive,
    /// Whether changes not committed are built too, their diff kept.
    pub allow_dirty: bool,
}

/// A release made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    /// The release file, in the archive, its `.sig` beside it.
    pub release: PathBuf,
    /// Its signature.
    pub signed: Signed,
}

/// Build, sign and keep `plan`'s release.
pub fn make(plan: &Plan) -> Result<Made> {
    let version = plan.version;
    let name = version_name(version);
    ensure!(
        key::public(plan.key) == *plan.trusted,
        "this key is not the one the firmware takes ({PUBLIC_KEY_FILE}): a root would refuse the release"
    );
    plan.archive.check_new(version)?;
    let firmware = plan.repo.join("firmware");
    ensure!(firmware.join("Cargo.toml").is_file(), "{}: not heatbus's repository (no firmware/)", plan.repo.display());

    let commit = output(git(plan.repo).args(["rev-parse", "HEAD"]))?.trim().to_owned();
    let changes = output(git(plan.repo).args(["status", "--porcelain"]))?;
    ensure!(
        changes.is_empty() || plan.allow_dirty,
        "changes not committed, which the release could not be rebuilt from:\n{changes}commit them, or give \
         --allow-dirty to keep their diff with the release"
    );
    let release_bins = target_dir(&firmware)?.join(TARGET).join("release");

    let staged = plan.archive.stage(version)?;
    let elf = staged.join("elf");
    fs::create_dir_all(&elf).with_context(|| format!("creating {}", elf.display()))?;

    println!("== {name}: the room units");
    let mut units = cargo_build(&firmware, &name);
    for unit in &ROOM_UNITS {
        units.args(["-p", unit.package]);
    }
    run(&mut units)?;
    let mut coordinator = cargo_build(&firmware, &name);
    coordinator.args(["-p", COORDINATOR]);
    for unit in &ROOM_UNITS {
        let image = staged.join(unit.file);
        objcopy(&release_bins.join(unit.package), &image)?;
        copy(&release_bins.join(unit.package), &elf.join(unit.package))?;
        coordinator.env(unit.variable, &image);
    }

    println!("== {name}: the coordinator, with the room units' images inside");
    run(&mut coordinator)?;
    let release = staged.join(release_file(version));
    objcopy(&release_bins.join(COORDINATOR), &release)?;
    copy(&release_bins.join(COORDINATOR), &elf.join(COORDINATOR))?;

    let bytes = fs::read(&release).with_context(|| format!("reading {}", release.display()))?;
    let signed = key::sign(&bytes, version, plan.key, plan.trusted)?;
    key::verify(&bytes, &signed, plan.trusted)?;
    let signature = heatbus_modbus_cli::signature_path(&release);
    fs::write(&signature, signed.to_string()).with_context(|| format!("writing {}", signature.display()))?;

    copy(&firmware.join("Cargo.lock"), &staged.join("Cargo.lock"))?;
    copy(&plan.repo.join("rust-toolchain.toml"), &staged.join("rust-toolchain.toml"))?;
    if !changes.is_empty() {
        fs::write(staged.join("changes.diff"), changes_diff(plan.repo)?).context("writing changes.diff")?;
    }
    let rustc = output(Command::new("rustc").arg("-vV").current_dir(&firmware))?;
    let cargo = output(Command::new("cargo").arg("-V").current_dir(&firmware))?;
    let build = build_file(&BuildFacts {
        version,
        commit: &commit,
        changes: &changes,
        rustc: &rustc,
        cargo: &cargo,
        signed: &signed,
    });
    fs::write(staged.join("BUILD"), build).context("writing BUILD")?;

    let dir = plan.archive.keep(&staged, version)?;
    Ok(Made { release: dir.join(release_file(version)), signed })
}

/// What `BUILD` records of a release.
#[derive(Clone, Copy, Debug)]
pub struct BuildFacts<'a> {
    /// Its `fw_version`.
    pub version: u16,
    /// The commit it was built from.
    pub commit: &'a str,
    /// `git status --porcelain` then: empty where all was committed.
    pub changes: &'a str,
    /// `rustc -vV`.
    pub rustc: &'a str,
    /// `cargo -V`.
    pub cargo: &'a str,
    /// Its signature, with the size and SHA-256 of the image as sent.
    pub signed: &'a Signed,
}

/// `BUILD`, the text a release's directory says it was made from.
pub fn build_file(facts: &BuildFacts) -> String {
    let mut text = String::new();
    let name = version_name(facts.version);
    let _ = writeln!(text, "heatbus release {name} (fw_version {:#06x})", facts.version);
    let _ = writeln!(text, "built:   {}", jiff::Timestamp::now());
    let _ = writeln!(text, "commit:  {}", facts.commit);
    if facts.changes.is_empty() {
        let _ = writeln!(text, "changes: none, all committed");
    } else {
        let _ = writeln!(text, "changes: not committed, in changes.diff:");
        for line in facts.changes.lines() {
            let _ = writeln!(text, "  {line}");
        }
    }
    let hash = facts.signed.image.sha256.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    });
    let _ = writeln!(
        text,
        "release: {}, {} bytes as sent, SHA-256 {hash} (signed, {}.sig)",
        release_file(facts.version),
        facts.signed.image.size,
        release_file(facts.version)
    );
    let units = ROOM_UNITS.map(|u| u.file).join(", ");
    let _ = writeln!(text, "inside:  {units}");
    let _ = writeln!(text, "toolchain: {}; Cargo.lock and rust-toolchain.toml beside this file", facts.cargo.trim());
    for line in facts.rustc.lines() {
        let _ = writeln!(text, "  {line}");
    }
    text
}

/// `cargo build --release` in `firmware` for the release `name`.
fn cargo_build(firmware: &Path, name: &str) -> Command {
    let mut command = Command::new("cargo");
    command.args(["build", "--release"]).current_dir(firmware).env("HEATBUS_FW_VERSION", name);
    for unit in &ROOM_UNITS {
        command.env_remove(unit.variable);
    }
    command
}

/// The changes not committed as one diff against `HEAD`, the files git
/// does not track yet included (`git apply` takes it on the commit).
fn changes_diff(repo: &Path) -> Result<String> {
    let mut diff = output(git(repo).args(["diff", "HEAD", "--binary"]))?;
    let untracked = output(git(repo).args(["ls-files", "--others", "--exclude-standard", "-z"]))?;
    for file in untracked.split('\0').filter(|f| !f.is_empty()) {
        // `--no-index` exits 1 where the files differ, as these always do.
        let out = git(repo)
            .args(["diff", "--binary", "--no-index", "--", "/dev/null", file])
            .output()
            .with_context(|| format!("git diff of {file}"))?;
        ensure!(out.status.code() == Some(1), "git diff of {file}: {}", String::from_utf8_lossy(&out.stderr));
        diff.push_str(&String::from_utf8_lossy(&out.stdout));
    }
    Ok(diff)
}

/// `git` in the repository.
fn git(repo: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo);
    command
}

/// The firmware workspace's target directory, as cargo sees it.
fn target_dir(firmware: &Path) -> Result<PathBuf> {
    let metadata =
        output(Command::new("cargo").args(["metadata", "--format-version", "1", "--no-deps"]).current_dir(firmware))?;
    target_dir_of(&metadata)
}

/// The target directory from `cargo metadata`'s JSON.
fn target_dir_of(metadata: &str) -> Result<PathBuf> {
    let value: serde_json::Value = serde_json::from_str(metadata).context("reading cargo metadata")?;
    let dir = value["target_directory"].as_str().context("cargo metadata names no target_directory")?;
    Ok(PathBuf::from(dir))
}

/// `rust-objcopy -O binary elf bin`.
fn objcopy(elf: &Path, bin: &Path) -> Result<()> {
    run(Command::new("rust-objcopy").args(["-O", "binary"]).arg(elf).arg(bin))
        .context("rust-objcopy is cargo-binutils': `cargo install cargo-binutils`")
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    fs::copy(from, to).with_context(|| format!("copying {} to {}", from.display(), to.display()))?;
    Ok(())
}

/// Run `command`, its output to the terminal; an error unless it
/// succeeds.
fn run(command: &mut Command) -> Result<()> {
    let status = command.status().with_context(|| format!("running {command:?}"))?;
    ensure!(status.success(), "{command:?}: {status}");
    Ok(())
}

/// Run `command` for its output.
fn output(command: &mut Command) -> Result<String> {
    let out = command.output().with_context(|| format!("running {command:?}"))?;
    ensure!(out.status.success(), "{command:?}: {}\n{}", out.status, String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).with_context(|| format!("{command:?}: its output is not UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_node::update::Announced;

    #[test]
    fn the_target_directory_is_cargos() {
        let json = r#"{"packages":[],"target_directory":"/x/firmware/target","version":1}"#;
        assert_eq!(target_dir_of(json).unwrap(), Path::new("/x/firmware/target"));
        assert!(target_dir_of("{}").is_err());
    }

    #[test]
    fn the_room_units_are_the_ones_the_coordinators_build_embeds() {
        let build = include_str!("../../../firmware/coordinator/build.rs");
        for unit in &ROOM_UNITS {
            assert!(build.contains(&format!("(\"{}\", \"{}\")", unit.variable, unit.file)), "{unit:?}");
        }
    }

    #[test]
    fn build_says_what_a_release_was_made_from() {
        let signed = Signed {
            image: Announced { size: 1234, version: 0x006A, sha256: [0xAB; 32] },
            signature: [0; heatbus_node::update::signature::SIGNATURE_LEN],
        };
        let facts = BuildFacts {
            version: 0x006A,
            commit: "a278ae2",
            changes: "",
            rustc: "rustc 1.95.0\nhost: x86_64-unknown-linux-gnu\n",
            cargo: "cargo 1.95.0\n",
            signed: &signed,
        };
        let text = build_file(&facts);
        assert!(text.starts_with("heatbus release 0.106 (fw_version 0x006a)\n"), "{text}");
        assert!(text.contains("commit:  a278ae2\n"));
        assert!(text.contains("changes: none"));
        assert!(text.contains(&format!("heatbus-0.106.bin, 1234 bytes as sent, SHA-256 {}", "ab".repeat(32))));
        assert!(text.contains("  host: x86_64-unknown-linux-gnu\n"));
        let dirty = build_file(&BuildFacts { changes: " M crates/node/src/lib.rs\n", ..facts });
        assert!(dirty.contains("changes.diff"));
        assert!(dirty.contains("   M crates/node/src/lib.rs\n"));
    }
}
