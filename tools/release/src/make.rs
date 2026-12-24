//! A release made in one step (§12.7): the steps
//! `firmware/coordinator/README.md` used to list by hand, and what keeps a
//! release rebuildable in years.
//!
//! 1. The version is checked against the archive ([`Archive::check_new`])
//!    and the key against the one the firmware of this repository takes,
//!    its `release-key.pub` (not the one this tool was built with), before
//!    anything is built.
//! 2. Both room units' firmwares are built with `HEATBUS_FW_VERSION` set
//!    (`heatbus_rp::fw_version!`), and made binary images by
//!    `rust-objcopy -O binary`.
//! 3. The coordinator is built with the same version and those images
//!    inside (`firmware/coordinator/build.rs`), and made the release file,
//!    `heatbus-<version>.bin`.
//! 4. The release is signed, `heatbus-<version>.bin.sig` beside it, and
//!    both are put in one file for the admin page to upload
//!    ([`upload_file`]), `heatbus-<version>.release`.
//! 5. The archive keeps, beside them, the room units' images, the three
//!    ELF files (a device's defmt log is read with its own), the firmware's
//!    `Cargo.lock`, `rust-toolchain.toml`, the toolchain's versions and the
//!    commit, in `BUILD`; with changes not committed, only where allowed,
//!    their diff too.
//!
//! The commands run in the repository's `firmware/` workspace, with
//! `--locked`, so that the release is built from the committed
//! `Cargo.lock` or not at all, and with this PC's directories taken out of
//! its texts; `cargo` and `rust-objcopy` (cargo-binutils)
//! are taken from the `PATH`.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::os::unix::ffi::OsStrExt;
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

/// The file the admin page uploads, beside the release file `release`:
/// `heatbus-0.128.release` for `heatbus-0.128.bin`.
pub fn upload_path(release: &Path) -> PathBuf {
    release.with_extension("release")
}

/// The release `bytes`, signed as `signed`, as the one file the admin page
/// uploads (`heatbus_node::update::upload`): the signature's text, a blank
/// line, and the image as it is sent.
pub fn upload_file(bytes: &[u8], signed: &Signed) -> Result<Vec<u8>> {
    let image = heatbus_modbus_cli::firmware_image(bytes)?;
    let mut file = format!("{signed}\n").into_bytes();
    file.extend((0..image.len()).map(|i| image.byte(i)));
    Ok(file)
}

/// What a release is made from.
#[derive(Clone, Copy, Debug)]
pub struct Plan<'a> {
    /// The repository's root.
    pub repo: &'a Path,
    /// Its `fw_version`.
    pub version: u16,
    /// The release key, which must be the one the repository's firmware
    /// takes.
    pub key: &'a SigningKey,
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
    let firmware = plan.repo.join("firmware");
    ensure!(firmware.join("Cargo.toml").is_file(), "{}: not heatbus's repository (no firmware/)", plan.repo.display());
    let trusted = trusted_key(plan.repo)?;
    ensure!(
        key::public(plan.key) == trusted,
        "this key is not the one the firmware takes ({PUBLIC_KEY_FILE}): a root would refuse the release"
    );
    plan.archive.check_new(version)?;

    let commit = output(git(plan.repo).args(["rev-parse", "HEAD"]))?.trim().to_owned();
    let changes = changes(plan.repo)?;
    ensure!(
        changes.is_empty() || plan.allow_dirty,
        "changes not committed, which the release could not be rebuilt from:\n{changes}commit them, or give \
         --allow-dirty to keep their diff with the release"
    );
    // Taken before the build, so that it is what the check saw.
    let diff = if changes.is_empty() { None } else { Some(changes_diff(plan.repo)?) };
    let release_bins = target_dir(&firmware)?.join(TARGET).join("release");

    let staged = plan.archive.stage(version)?;
    let elf = staged.join("elf");
    fs::create_dir_all(&elf).with_context(|| format!("creating {}", elf.display()))?;

    println!("== {name}: the room units");
    // The sources' directories are known only once they are there.
    run(Command::new("cargo").args(["fetch", "--locked", "--target", TARGET]).current_dir(&firmware))?;
    let sysroot = output(Command::new("rustc").args(["--print", "sysroot"]).current_dir(&firmware))?;
    let library = Path::new(sysroot.trim_end()).join("lib/rustlib/src/rust");
    let flags = remap_flags(plan.repo, &library, &registry_sources()?);
    let mut units = cargo_build(&firmware, &name, &flags);
    for unit in &ROOM_UNITS {
        units.args(["-p", unit.package]);
    }
    run(&mut units)?;
    let mut coordinator = cargo_build(&firmware, &name, &flags);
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
    let signed = key::sign(&bytes, version, plan.key, &trusted)?;
    key::verify(&bytes, &signed, &trusted)?;
    let signature = heatbus_modbus_cli::signature_path(&release);
    fs::write(&signature, signed.to_string()).with_context(|| format!("writing {}", signature.display()))?;

    let upload = upload_path(&release);
    fs::write(&upload, upload_file(&bytes, &signed)?).with_context(|| format!("writing {}", upload.display()))?;

    copy(&firmware.join("Cargo.lock"), &staged.join("Cargo.lock"))?;
    copy(&plan.repo.join("rust-toolchain.toml"), &staged.join("rust-toolchain.toml"))?;
    if let Some(diff) = diff {
        fs::write(staged.join("changes.diff"), diff).context("writing changes.diff")?;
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

/// `cargo build --release` in `firmware` for the release `name`, for
/// [`TARGET`] whatever `CARGO_BUILD_TARGET` or a configuration says (the
/// ELF files are read from its directory, and an old one there would be
/// signed as the new release), with none of the shell's settings that
/// would change what is built, but the compiler's `flags`
/// ([`remap_flags`]).
fn cargo_build(firmware: &Path, name: &str, flags: &OsStr) -> Command {
    let mut command = Command::new("cargo");
    command
        .args(["build", "--release", "--locked", "--target", TARGET])
        .current_dir(firmware)
        .env("HEATBUS_FW_VERSION", name);
    for var in cleared(std::env::vars_os().map(|(var, _)| var)) {
        command.env_remove(var);
    }
    for unit in &ROOM_UNITS {
        command.env_remove(unit.variable);
    }
    command.env("CARGO_ENCODED_RUSTFLAGS", flags);
    command
}

/// Where cargo keeps the sources of the crates it fetched: a directory for
/// each registry.
fn registry_sources() -> Result<Vec<PathBuf>> {
    let home = match std::env::var_os("CARGO_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME").context("neither CARGO_HOME nor HOME is set")?).join(".cargo"),
    };
    let sources = home.join("registry/src");
    let read = || format!("reading {}", sources.display());
    let mut dirs = Vec::new();
    for entry in fs::read_dir(&sources).with_context(read)? {
        dirs.push(entry.with_context(read)?.path());
    }
    dirs.sort();
    Ok(dirs)
}

/// The compiler's flags, as `CARGO_ENCODED_RUSTFLAGS` takes them, that
/// leave this PC's directories out of a release: a panic's place is kept in
/// it as text, 11 KB of `/home/<user>/...`, which would tell who built it and
/// change its bytes with where the repository lies. `repo` becomes
/// `heatbus`, the standard library's sources, in `library`, `rust`, and each
/// of the `registries` nothing.
fn remap_flags(repo: &Path, library: &Path, registries: &[PathBuf]) -> OsString {
    let mut flags = OsString::new();
    let registries = registries.iter().map(|dir| (dir.as_path(), ""));
    for (from, to) in [(repo, "heatbus"), (library, "rust")].into_iter().chain(registries) {
        if !flags.is_empty() {
            flags.push("\x1f");
        }
        flags.push("--remap-path-prefix=");
        flags.push(from);
        flags.push("=");
        flags.push(to);
    }
    flags
}

/// Of the variables `vars`, those a release is built without: defmt's
/// (`firmware/.cargo/config.toml` sets them, and a shell's would win: a
/// `DEFMT_LOG` left at debug logs the Wi-Fi password), the compiler's
/// flags and cargo's profile settings. Each would change the bytes, and
/// `BUILD` would not say so.
fn cleared(vars: impl Iterator<Item = OsString>) -> Vec<OsString> {
    const PREFIXES: [&str; 3] = ["DEFMT_", "CARGO_PROFILE_", "CARGO_TARGET_THUMBV8M"];
    const NAMES: [&str; 4] = ["RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_RUSTFLAGS", "RUSTC_WRAPPER"];
    vars.filter(|var| var.to_str().is_some_and(|v| NAMES.contains(&v) || PREFIXES.iter().any(|p| v.starts_with(p))))
        .collect()
}

/// The key the repository's firmware takes: its `release-key.pub`.
fn trusted_key(repo: &Path) -> Result<ReleaseKey> {
    key::read_public(&repo.join(PUBLIC_KEY_FILE))
}

/// `git status --porcelain` of every change not committed, every file git
/// does not track included, whatever git's configuration hides: empty
/// where all is committed.
fn changes(repo: &Path) -> Result<String> {
    output(git(repo).args(["status", "--porcelain", "--untracked-files=all"]))
}

/// The changes not committed as one diff against `HEAD`, the files git
/// does not track yet included (`git apply` takes it on the commit), as
/// bytes, since a file need not be UTF-8.
fn changes_diff(repo: &Path) -> Result<Vec<u8>> {
    let mut diff = output_bytes(plain_diff(repo).args(["HEAD", "--"]))?;
    let untracked = output_bytes(git(repo).args(["ls-files", "--others", "--exclude-standard", "-z"]))?;
    for file in untracked.split(|&b| b == 0).filter(|f| !f.is_empty()) {
        let file = Path::new(OsStr::from_bytes(file));
        ensure!(
            !repo.join(file).join(".git").exists(),
            "{}: a git repository of its own, which a diff cannot keep: commit it apart, or move it away",
            file.display()
        );
        // `--no-index` exits 1 where the files differ, as these always do.
        let out = plain_diff(repo)
            .args(["--no-index", "--", "/dev/null"])
            .arg(file)
            .output()
            .with_context(|| format!("git diff of {}", file.display()))?;
        ensure!(
            out.status.code() == Some(1),
            "git diff of {}: {}",
            file.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        diff.extend_from_slice(&out.stdout);
    }
    Ok(diff)
}

/// `git diff` as `git apply` takes it, whatever the user's configuration
/// says: no external tool, conversion or colour, the `a/` and `b/`
/// prefixes, binary files in full.
fn plain_diff(repo: &Path) -> Command {
    let mut command = git(repo);
    command.args(["-c", "diff.noprefix=false", "-c", "diff.mnemonicPrefix=false", "-c", "core.quotePath=true"]).args([
        "diff",
        "--binary",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
    ]);
    command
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

/// Run `command` for its output, as text.
fn output(command: &mut Command) -> Result<String> {
    let out = output_bytes(command)?;
    String::from_utf8(out).with_context(|| format!("{command:?}: its output is not UTF-8"))
}

/// Run `command` for its output.
fn output_bytes(command: &mut Command) -> Result<Vec<u8>> {
    let out = command.output().with_context(|| format!("running {command:?}"))?;
    ensure!(out.status.success(), "{command:?}: {}\n{}", out.status, String::from_utf8_lossy(&out.stderr));
    Ok(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heatbus_node::update::Announced;

    /// A git repository in a directory of its own, one file committed.
    fn repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("heatbus-make-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for args in [&["init", "-q"][..], &["config", "user.email", "a@b"], &["config", "user.name", "a"]] {
            output(git(&dir).args(args)).unwrap();
        }
        fs::write(dir.join("a.txt"), b"one\n").unwrap();
        output(git(&dir).args(["add", "a.txt"])).unwrap();
        output(git(&dir).args(["commit", "-q", "-m", "one"])).unwrap();
        dir
    }

    #[test]
    fn an_untracked_file_is_a_change_whatever_git_is_told_to_show() {
        let dir = repo("untracked");
        assert!(changes(&dir).unwrap().is_empty());
        output(git(&dir).args(["config", "status.showUntrackedFiles", "no"])).unwrap();
        fs::write(dir.join("new.txt"), b"new\n").unwrap();
        assert_eq!(changes(&dir).unwrap(), "?? new.txt\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn changes_not_in_utf8_are_kept_byte_for_byte() {
        let dir = repo("bytes");
        fs::write(dir.join("a.txt"), b"caf\xe9\n").unwrap();
        fs::write(dir.join("b.txt"), b"na\xefve\n").unwrap();
        let diff = changes_diff(&dir).unwrap();
        assert!(diff.windows(4).any(|w| w == b"caf\xe9"), "the tracked file's byte");
        assert!(diff.windows(4).any(|w| w == b"na\xefv"), "the untracked file's byte");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_diff_is_gits_own_whatever_it_is_told_to_show() {
        let dir = repo("config");
        for (key, value) in [("diff.noprefix", "true"), ("color.ui", "always"), ("diff.external", "false")] {
            output(git(&dir).args(["config", key, value])).unwrap();
        }
        fs::write(dir.join("a.txt"), b"two\n").unwrap();
        fs::write(dir.join("b.txt"), b"new\n").unwrap();
        let diff = String::from_utf8(changes_diff(&dir).unwrap()).unwrap();
        assert!(diff.contains("--- a/a.txt\n+++ b/a.txt\n"), "{diff}");
        assert!(diff.contains("+++ b/b.txt\n"), "{diff}");
        assert!(!diff.contains('\x1b'), "no colour: {diff}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_untracked_name_not_in_utf8_is_kept_and_a_nested_repository_refused() {
        use std::os::unix::ffi::OsStrExt;
        let dir = repo("names");
        fs::write(dir.join(std::ffi::OsStr::from_bytes(b"caf\xe9.txt")), b"x\n").unwrap();
        let diff = changes_diff(&dir).unwrap();
        // Quoted as git quotes such a name, which `git apply` reads.
        let text = String::from_utf8(diff).unwrap();
        assert!(text.contains("+++ \"b/caf\\351.txt\"\n"), "{text}");
        let nested = dir.join("nested");
        fs::create_dir(&nested).unwrap();
        output(git(&nested).args(["init", "-q"])).unwrap();
        fs::write(nested.join("x"), b"x").unwrap();
        let error = changes_diff(&dir).unwrap_err().to_string();
        assert!(error.contains("nested"), "{error}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_shells_build_settings_stay_out_of_a_release() {
        let vars =
            ["DEFMT_LOG", "DEFMT_RTT_BUFFER_SIZE", "RUSTFLAGS", "CARGO_PROFILE_RELEASE_OPT_LEVEL", "PATH", "HOME"];
        let cleared = cleared(vars.iter().map(std::ffi::OsString::from));
        assert_eq!(cleared, ["DEFMT_LOG", "DEFMT_RTT_BUFFER_SIZE", "RUSTFLAGS", "CARGO_PROFILE_RELEASE_OPT_LEVEL"]);
    }

    #[test]
    fn the_firmware_is_built_for_the_target_its_elf_files_are_read_from() {
        let command = cargo_build(Path::new("firmware"), "0.106", OsStr::new("--flag"));
        let args: Vec<_> = command.get_args().collect();
        let at = args.iter().position(|a| *a == "--target").expect("--target given");
        assert_eq!(args[at + 1], TARGET, "whatever CARGO_BUILD_TARGET or the config says");
        let flags = command.get_envs().find(|(var, _)| *var == "CARGO_ENCODED_RUSTFLAGS");
        assert_eq!(flags.unwrap().1, Some(OsStr::new("--flag")), "the release's own, not the shell's");
    }

    #[test]
    fn a_release_does_not_say_where_it_was_built() {
        let flags = remap_flags(
            Path::new("/home/a/heatbus"),
            Path::new("/home/a/.rustup/rust"),
            &["/home/a/.cargo/registry/src/x".into()],
        );
        assert_eq!(
            flags.to_str().unwrap().split('\x1f').collect::<Vec<_>>(),
            [
                "--remap-path-prefix=/home/a/heatbus=heatbus",
                "--remap-path-prefix=/home/a/.rustup/rust=rust",
                "--remap-path-prefix=/home/a/.cargo/registry/src/x=",
            ]
        );
    }

    #[test]
    fn the_key_is_checked_against_the_repositorys_public_key() {
        let dir = std::env::temp_dir().join(format!("heatbus-make-pub-{}", std::process::id()));
        let file = dir.join(PUBLIC_KEY_FILE);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mine = key::public(&key::new_key());
        fs::write(&file, key::public_hex(&mine)).unwrap();
        assert_eq!(trusted_key(&dir).unwrap(), mine);
        fs::write(&file, "not a key\n").unwrap();
        assert!(trusted_key(&dir).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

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
    fn the_uploaded_file_is_read_back_by_the_root_as_what_was_signed() {
        use heatbus_node::update::upload::file_head;
        let key = key::new_key();
        let bytes = key::tests::image(5001);
        let signed = key::sign(&bytes, 0x0080, &key, &key::public(&key)).unwrap();
        let file = upload_file(&bytes, &signed).unwrap();
        let (head, len) = file_head(&file).unwrap().unwrap();
        assert_eq!(head, signed);
        let image = &file[len..];
        assert_eq!(image.len(), 5002, "padded to even");
        assert_eq!(image[..4], bytes[..4]);
        // Announced again as it lies in the file, it is the same image:
        // flagged and padded already.
        assert_eq!(key::announced(image, 0x0080).unwrap(), signed.image);
        assert_eq!(upload_path(Path::new("0.128/heatbus-0.128.bin")), Path::new("0.128/heatbus-0.128.release"));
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
