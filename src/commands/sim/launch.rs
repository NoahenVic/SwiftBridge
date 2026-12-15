//! A repository has one session secret, even across branches and checkouts.
//! Keep simultaneous dispatches apart. Once the run is known the lock is
//! released, so --fresh can replace a queued run. A late cleanup or retry
//! must still check which CLI last stored the secret.

use super::{build, proc, ui, SECRET, WORKFLOW};
use anyhow::{bail, Context, Result};
use serde_json::Value;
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
    // The file holds a process ID and, only during dispatch, a request ID.
    // It never holds the secret. Keep the same file across launches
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
        // A killed CLI may never have seen the run URL. The repository lock
        // means no other dispatch from these settings can still be in flight.
        if let Some(request) = self.request()? {
            if let Err(error) = cancel_request(slug, &request) {
                ui::warn(error);
            }
        }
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

    pub(super) fn track(&mut self, request: &str) -> Result<()> {
        if let Some(file) = &mut self.file {
            file.seek(std::io::SeekFrom::Start(4))?;
            file.write_all(request.as_bytes())?;
            file.set_len(4 + request.len() as u64)?;
            file.flush()?;
        }
        Ok(())
    }

    fn request(&mut self) -> Result<Option<String>> {
        let Some(file) = &mut self.file else {
            return Ok(None);
        };
        file.seek(std::io::SeekFrom::Start(4))?;
        let mut id = String::new();
        file.take(96).read_to_string(&mut id)?;
        Ok(id
            .strip_prefix("sb-")
            .is_some_and(|s| {
                let (nonce, commit) = s.split_once('-').unwrap_or((s, ""));
                !nonce.is_empty()
                    && nonce.len() <= 16
                    && nonce.bytes().all(|b| b.is_ascii_hexdigit())
                    && matches!(commit.len(), 0 | 40 | 64)
                    && commit.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .then_some(id))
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
        } else {
            ui::warn(secret_warning(slug));
        }
    }

    pub(super) fn abandon(&mut self, slug: &str, request: &str) -> Result<()> {
        let result = cancel_request(slug, request);
        if result.is_ok() {
            self.remove(slug);
        } else if !delete_secret(slug) {
            ui::warn(secret_warning(slug));
        }
        // On an outage, leave the ID in place for recovery at the next start.
        result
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

pub(super) fn secret_warning(slug: &str) -> String {
    format!("Could not confirm removal of {SECRET}. Check https://github.com/{slug}/settings/secrets/actions")
}

fn cancel(slug: &str, id: &str) -> Result<()> {
    if proc::exec("gh", &["run", "cancel", id, "--repo", slug], None).is_ok_and(|out| out.ok) {
        return Ok(());
    }
    // A job that has already finished rejects cancellation.
    let path = format!("repos/{slug}/actions/runs/{id}");
    if proc::exec("gh", &["api", &path, "--jq", ".status"], None)
        .is_ok_and(|out| out.ok && out.stdout == "completed")
    {
        return Ok(());
    }
    bail!("Could not confirm cancellation. Check https://github.com/{slug}/actions/runs/{id}")
}

fn matching_run(data: &Value, request: &str) -> Option<(u64, bool)> {
    let mut matched = data["workflow_runs"].as_array()?.iter().filter(|run| {
        run["event"] == "workflow_dispatch"
            && run["display_title"]
                .as_str()
                .is_some_and(|s| build::matches_request(s, request))
    });
    let run = matched.next()?;
    let id = run["id"].as_u64()?;
    (id != 0 && matched.next().is_none()).then_some((id, run["status"] == "completed"))
}

/// This also works if gh's list view is stale or a POST reply was lost.
/// Never pick a run by age or by branch, and never redispatch on a lost reply.
pub(super) fn cancel_request(slug: &str, request: &str) -> Result<()> {
    let path = format!(
        "repos/{slug}/actions/workflows/{WORKFLOW}/runs?event=workflow_dispatch&per_page=100"
    );
    for delay in [0, 1, 2] {
        std::thread::sleep(std::time::Duration::from_secs(delay));
        let Some((id, completed)) = proc::exec("gh", &["api", &path], None)
            .ok()
            .filter(|out| out.ok)
            .and_then(|out| serde_json::from_str::<Value>(&out.stdout).ok())
            .and_then(|data| matching_run(&data, request))
        else {
            continue;
        };
        return if completed {
            Ok(())
        } else {
            cancel(slug, &id.to_string())
        };
    }
    bail!("Run status unknown. Check request {request} at https://github.com/{slug}/actions/workflows/{WORKFLOW}")
}

/// Cancellation always targets a specific run, even if --fresh has since
/// replaced its secret. Only the current owner may delete that secret.
pub(crate) fn release(dir: &Path, slug: &str, run: Option<&str>, pid: u32) -> Result<()> {
    let result = run.map_or(Ok(()), |id| cancel(slug, id));
    let mut launch = Launch::acquire(dir, slug)?;
    if launch.belongs_to(pid) {
        if run.is_none() {
            if let Some(request) = launch.request()? {
                return launch.abandon(slug, &request);
            }
        }
        if !delete_secret(slug) {
            result?;
            bail!("{}", secret_warning(slug));
        }
        launch.clear();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_never_cancels_the_latest_or_a_similar_request() {
        let mut data = serde_json::json!({"workflow_runs": [
            {"event":"workflow_dispatch","display_title":"session [sb-1234]","id":9},
            {"event":"push","display_title":"session [sb-123]","id":8},
            {"event":"workflow_dispatch","display_title":"session [sb-123]","id":7}
        ]});
        assert_eq!(matching_run(&data, "sb-123"), Some((7, false)));
        assert_eq!(matching_run(&data, "sb-12"), None);
        data["workflow_runs"][2]["status"] = "completed".into();
        assert_eq!(matching_run(&data, "sb-123"), Some((7, true)));
        data["workflow_runs"][0]["display_title"] = "session [sb-123]".into();
        assert_eq!(matching_run(&data, "sb-123"), None);
    }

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
        let id = build::new_request_id(&"a".repeat(40));
        first.track(&id).unwrap();
        assert!(lock().is_err());
        drop(first);
        let mut next = lock().unwrap();
        assert!(next.belongs_to(1));
        assert_eq!(next.request().unwrap().as_ref(), Some(&id));
        next.claim(2).unwrap();
        assert!(next.request().unwrap().is_none());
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
