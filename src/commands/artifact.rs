//! Download into a private, non-numeric folder. A failed transfer must
//! never be offered to install or replace another session's files.

use crate::proc;
use anyhow::{bail, ensure, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) struct Artifact {
    path: PathBuf,
    temporary: bool,
}

impl Artifact {
    pub(super) fn new(parent: &Path) -> Result<Self> {
        let mut bytes = [0; 16];
        getrandom::getrandom(&mut bytes)
            .map_err(|error| anyhow::anyhow!("cannot name the temporary download: {error}"))?;
        let path = parent.join(format!(".sb-{:032x}", u128::from_le_bytes(bytes)));
        let builder = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&path)
            .context("cannot create the download folder")?;
        Ok(Self {
            path,
            temporary: true,
        })
    }

    pub(super) fn fetch(
        parent: &Path,
        slug: &str,
        run: &str,
        name: &str,
        tries: u32,
        pause: Duration,
    ) -> Result<Self> {
        let mut last_error = String::new();
        // An artifact can take a few seconds to appear. Never extract the
        // next attempt over a partial copy left behind by a previous one.
        for attempt in 0..tries {
            if attempt > 0 {
                std::thread::sleep(pause);
            }
            let download = Self::new(parent)?;
            let target = download
                .path
                .to_str()
                .context("cannot read the download folder name")?;
            let out = proc::exec(
                "gh",
                &[
                    "run", "download", run, "--repo", slug, "--name", name, "--dir", target,
                ],
                None,
            )?;
            if out.ok {
                return Ok(download);
            }
            last_error = out.stderr;
        }
        bail!("could not download {name}: {last_error}")
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// Keep a previous run with the same number as a sibling. This also
    /// leaves files the developer may have added to that folder intact.
    pub(super) fn keep(mut self, number: u64) -> Result<Option<PathBuf>> {
        let target = self.path.with_file_name(number.to_string());
        let mut previous = None;
        if target.try_exists()? {
            ensure!(
                target.symlink_metadata()?.is_dir(),
                "Check the results folder at {}.",
                target.display()
            );
            let suffix = self.path.file_name().unwrap().to_string_lossy();
            let backup = self
                .path
                .with_file_name(format!("{number}-previous{suffix}"));
            fs::rename(&target, &backup).context("cannot move the previous results aside")?;
            previous = Some(backup);
        }
        if let Err(error) = fs::rename(&self.path, &target) {
            if let Some(backup) = &previous {
                fs::rename(backup, &target).with_context(|| {
                    format!(
                        "could not replace the results. The previous files are at {}",
                        backup.display()
                    )
                })?;
            }
            return Err(error).context("cannot save the build results");
        }
        self.temporary = false;
        Ok(previous)
    }
}

impl Drop for Artifact {
    fn drop(&mut self) {
        if self.temporary {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_replacement_restores_the_original_build() {
        let builds = Artifact::new(&std::env::temp_dir()).unwrap();
        let original = builds.path().join("17");
        fs::create_dir(&original).unwrap();
        fs::write(original.join("notes"), "keep").unwrap();
        let download = Artifact::new(builds.path()).unwrap();
        // Simulate the temporary folder disappearing just before the
        // final rename, after the download has been checked.
        fs::remove_dir(download.path()).unwrap();
        assert!(download.keep(17).is_err());
        assert_eq!(fs::read_to_string(original.join("notes")).unwrap(), "keep");
        assert_eq!(builds.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn a_file_in_the_place_of_a_build_folder_is_never_replaced() {
        let builds = Artifact::new(&std::env::temp_dir()).unwrap();
        let original = builds.path().join("2");
        fs::write(&original, "keep").unwrap();
        let download = Artifact::new(builds.path()).unwrap();
        fs::write(download.path().join("new.ipa"), "partial").unwrap();
        assert!(download.keep(2).is_err());
        assert_eq!(fs::read_to_string(original).unwrap(), "keep");
        assert_eq!(builds.path().read_dir().unwrap().count(), 1);
    }
}
