//! The archive of every release made (§12.7): a directory a release, named
//! after its version (`0.106`), holding what was sent and what it was
//! built from (`make`). It is also the record of the versions used: every
//! release bumps `fw_version`, and a parent tells releases apart by it
//! alone, so a new release must be above every one made before
//! ([`Archive::check_new`]), never a number used again.
//!
//! A release is built into a staging directory beside the others
//! (`.0.106.partial`), which becomes its own only once it is whole
//! ([`Archive::keep`]): a build that fails uses no number.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

/// The directory of the archive, where none is named: `HEATBUS_RELEASES`,
/// else `releases` in heatbus's directory of the user's data
/// (`$XDG_DATA_HOME/heatbus`, or `~/.local/share/heatbus`).
pub fn default_dir() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("HEATBUS_RELEASES") {
        return Ok(PathBuf::from(path));
    }
    Ok(crate::user_dir("XDG_DATA_HOME", ".local/share")?.join("releases"))
}

/// `version` as a release is named: `major.minor`, `0.106`.
pub fn version_name(version: u16) -> String {
    heatbus_registers::Release(version).to_string()
}

/// The archive in a directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Archive {
    dir: PathBuf,
}

impl Archive {
    /// The archive in `dir`, which need not exist yet.
    pub const fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Its directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The versions released, lowest first: each entry whose name is a
    /// version, whatever it is. Nothing where the archive does not exist
    /// yet.
    pub fn released(&self) -> Result<Vec<u16>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", self.dir.display())),
        };
        let mut versions = Vec::new();
        for entry in entries {
            let entry = entry.with_context(|| format!("reading {}", self.dir.display()))?;
            // Whatever it is: a link to a release kept elsewhere, one out of
            // reach meanwhile, or a directory that cannot be read, its
            // number is used.
            if let Some(version) = entry.file_name().to_str().and_then(heatbus_node::parse_fw_version) {
                versions.push(version);
            }
        }
        versions.sort_unstable();
        Ok(versions)
    }

    /// Refuse `version` unless it is above every release made: one used
    /// before, or below the last, would be taken for another release.
    pub fn check_new(&self, version: u16) -> Result<()> {
        if let Some(&last) = self.released()?.last() {
            ensure!(
                version > last,
                "{} is not above {}, the last release in {}: every release takes a new number, the next is {}",
                version_name(version),
                version_name(last),
                self.dir.display(),
                last.checked_add(1).map_or_else(|| "beyond 15.4095".to_owned(), version_name)
            );
        }
        Ok(())
    }

    /// The directory of `version`'s release, once kept.
    pub fn release_dir(&self, version: u16) -> PathBuf {
        self.dir.join(version_name(version))
    }

    /// An empty staging directory for `version`'s release, whatever a
    /// build that failed left there before, as an absolute path.
    pub fn stage(&self, version: u16) -> Result<PathBuf> {
        self.check_new(version)?;
        // Absolute, since the coordinator's build reads the units' images
        // from it, in a directory of its own.
        let dir = std::path::absolute(self.dir.join(format!(".{}.partial", version_name(version))))
            .context("the archive's directory")?;
        if dir.exists() {
            fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
        }
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        Ok(dir)
    }

    /// Make `staged`, from [`stage`](Self::stage), `version`'s release:
    /// from then on the number is used.
    pub fn keep(&self, staged: &Path, version: u16) -> Result<PathBuf> {
        self.check_new(version)?;
        let dir = self.release_dir(version);
        if dir.exists() {
            bail!("{} exists", dir.display());
        }
        fs::rename(staged, &dir).with_context(|| format!("renaming {} to {}", staged.display(), dir.display()))?;
        Ok(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive(name: &str) -> Archive {
        let dir = std::env::temp_dir().join(format!("heatbus-archive-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Archive::new(dir)
    }

    #[test]
    fn a_release_is_named_by_its_version() {
        assert_eq!(version_name(0x006A), "0.106");
        assert_eq!(version_name(0x0100), "0.256");
        assert_eq!(version_name(0x1000), "1.0");
    }

    #[test]
    fn an_archive_not_made_yet_takes_any_version() {
        let archive = archive("empty");
        assert!(archive.released().unwrap().is_empty());
        archive.check_new(1).unwrap();
    }

    #[test]
    fn a_release_must_be_above_every_one_made() {
        let archive = archive("above");
        let staged = archive.stage(0x006A).unwrap();
        fs::write(staged.join("x"), b"x").unwrap();
        assert!(archive.released().unwrap().is_empty(), "a staged release uses no number");
        let kept = archive.keep(&staged, 0x006A).unwrap();
        assert_eq!(kept, archive.dir().join("0.106"));
        assert!(kept.join("x").exists());
        fs::create_dir(archive.dir().join("0.9")).unwrap();
        fs::create_dir(archive.dir().join("notes")).unwrap();
        fs::write(archive.dir().join("0.50"), b"a file named as a release: its number is used").unwrap();
        assert_eq!(archive.released().unwrap(), [0x0009, 0x0032, 0x006A]);

        for used in [0x006A, 0x0064, 0x0001] {
            let error = archive.check_new(used).unwrap_err().to_string();
            assert!(error.contains("the next is 0.107"), "{error}");
            assert!(archive.stage(used).is_err());
        }
        archive.check_new(0x006B).unwrap();
        archive.check_new(0x0100).unwrap();
        fs::remove_dir_all(archive.dir()).unwrap();
    }

    #[test]
    fn a_release_moved_away_and_linked_back_is_still_counted() {
        let archive = archive("link");
        let elsewhere = std::env::temp_dir().join(format!("heatbus-archive-elsewhere-{}", std::process::id()));
        let _ = fs::remove_dir_all(&elsewhere);
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(archive.dir()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, archive.dir().join("0.106")).unwrap();
        assert_eq!(archive.released().unwrap(), [0x006A]);
        assert!(archive.check_new(0x006A).is_err());
        fs::remove_dir_all(archive.dir()).unwrap();
        fs::remove_dir_all(&elsewhere).unwrap();
    }

    #[test]
    fn a_link_to_a_release_out_of_reach_is_still_counted() {
        let archive = archive("dangling");
        fs::create_dir_all(archive.dir()).unwrap();
        std::os::unix::fs::symlink("/nonexistent/heatbus/0.107", archive.dir().join("0.107")).unwrap();
        assert_eq!(archive.released().unwrap(), [0x006B]);
        assert!(archive.check_new(0x006A).is_err());
        fs::remove_dir_all(archive.dir()).unwrap();
    }

    #[test]
    fn a_relative_archive_stages_at_an_absolute_path() {
        let name = format!("heatbus-archive-relative-{}", std::process::id());
        let archive = Archive::new(PathBuf::from(&name));
        let staged = archive.stage(5).unwrap();
        assert!(staged.is_absolute(), "{}", staged.display());
        assert!(staged.starts_with(std::env::current_dir().unwrap()));
        fs::remove_dir_all(&name).unwrap();
    }

    #[test]
    fn a_failed_build_is_staged_again_from_nothing() {
        let archive = archive("again");
        let staged = archive.stage(5).unwrap();
        fs::write(staged.join("half"), b"").unwrap();
        let again = archive.stage(5).unwrap();
        assert_eq!(again, staged);
        assert!(!again.join("half").exists());
        fs::remove_dir_all(archive.dir()).unwrap();
    }
}
