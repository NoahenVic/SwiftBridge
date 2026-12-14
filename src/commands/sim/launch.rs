//! A repository has one session secret, even across branches and checkouts.
//! Keep simultaneous dispatches apart. Once the run is known the lock is
//! released, so --fresh can replace a queued run. A late cleanup or retry
//! must still check which CLI last stored the secret.

use super::{proc, ui, SECRET};
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

fn path(home: &Path, dir: &Path, slug: &str) -> Option<PathBuf> {
    let home = home.canonicalize().ok()?;
    if home.starts_with(dir.canonicalize().ok()?) {
        return None;
    }
    let key = Sha256::digest(slug.to_ascii_lowercase());
    Some(home.join("sessions").join(format!("{key:x}.owner")))
}

pub(super) struct Launch {
    // The file holds only a process ID. Keep the same file across launches
    // so two processes cannot hold locks on different copies of it.
    file: Option<File>,
}

impl Launch {
    pub(super) fn acquire(dir: &Path, slug: &str) -> Result<Self> {
        let location = crate::memory::directory().and_then(|home| path(&home, dir, slug));
        Self::at(location.as_deref())
    }

    fn at(location: Option<&Path>) -> Result<Self> {
        let Some(location) = location else {
            // Like viewer registration, leave sessions usable without a
            // settings directory. Never create coordination files in source.
            return Ok(Self { file: None });
        };
        fs::create_dir_all(location.parent().unwrap())?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(location)
            .context("could not open the simulator launch lock")?;
        match file.try_lock() {
            Ok(()) => Ok(Self { file: Some(file) }),
            Err(fs::TryLockError::WouldBlock) => Err(ui::hinted(
                "Another terminal is starting or closing a simulator for this repository",
                "Wait for it to finish the request, then use 'sb sim --resume' to reopen the viewer.",
            )),
            Err(fs::TryLockError::Error(err)) => Err(err.into()),
        }
    }

    /// Send only through stdin. Keep the previous owner's record intact
    /// when GitHub refuses the replacement.
    pub(super) fn store(&mut self, slug: &str, token: &str) -> Result<()> {
        let out = proc::exec_with_input("gh", &["secret", "set", SECRET, "--repo", slug], token)?;
        if !out.ok {
            return Err(ui::hinted(
                "Could not store the session's secret token on GitHub",
                out.stderr,
            ));
        }
        if let Err(error) = self.claim(std::process::id()) {
            self.remove(slug);
            return Err(error.context("could not register the simulator launch"));
        }
        Ok(())
    }

    fn claim(&mut self, pid: u32) -> Result<()> {
        if let Some(file) = &mut self.file {
            file.rewind()?;
            file.write_all(&pid.to_le_bytes())?;
            file.set_len(4)?;
        }
        Ok(())
    }

    pub(super) fn belongs_to(&mut self, pid: u32) -> bool {
        let Some(file) = &mut self.file else {
            return true;
        };
        let mut bytes = [0; 4];
        file.rewind()
            .and_then(|_| file.read_exact(&mut bytes))
            .is_ok()
            && u32::from_le_bytes(bytes) == pid
    }

    pub(super) fn remove(&mut self, slug: &str) {
        if delete_secret(slug) {
            self.clear();
        }
    }

    fn clear(&mut self) {
        if let Some(file) = &self.file {
            let _ = file.set_len(0);
        }
    }
}

/// During dispatch the caller already holds the launch lock.
pub(super) fn delete_secret(slug: &str) -> bool {
    proc::exec("gh", &["secret", "delete", SECRET, "--repo", slug], None).is_ok_and(|out| out.ok)
}

/// Cancellation always targets a specific run, even if --fresh has since
/// replaced its secret. Only the current owner may delete that secret.
pub(crate) fn release(dir: &Path, slug: &str, cancel: Option<&str>, pid: u32) {
    if let Some(id) = cancel {
        let _ = proc::exec("gh", &["run", "cancel", id, "--repo", slug], None);
    }
    if let Ok(mut launch) = Launch::acquire(dir, slug) {
        if launch.belongs_to(pid) {
            launch.remove(slug);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkouts_share_a_launch_lock_and_only_the_latest_owner_can_clean_up_or_retry() {
        let home = std::env::temp_dir().join(format!(
            "sb-launch-{}",
            super::super::random_hex(10).unwrap()
        ));
        let dir = home.join("app");
        let other = home.join("clone");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&other).unwrap();
        let key = path(&home, &dir, "Author/Demo").unwrap();
        assert_eq!(path(&home, &other, "author/demo").unwrap(), key);
        assert_ne!(path(&home, &dir, "someone/Demo").unwrap(), key);
        assert!(path(&dir, &dir, "Author/Demo").is_none());
        let lock = || Launch::at(Some(&key));
        let mut first = lock().unwrap();
        assert!(!first.belongs_to(1));
        first.claim(1).unwrap();
        assert!(lock().is_err());
        drop(first);
        let mut next = lock().unwrap();
        assert!(next.belongs_to(1));
        next.claim(2).unwrap();
        drop(next);
        let mut late = lock().unwrap();
        assert!(!late.belongs_to(1));
        assert!(late.belongs_to(2));
        late.clear();
        assert!(!late.belongs_to(2));
        drop(late);
        fs::remove_dir_all(home).unwrap();
    }
}
