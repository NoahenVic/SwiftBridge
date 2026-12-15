//! Wake the live watcher on local Windows edits. The notification is only
//! a hint. Git still decides which branch and files have changed, including
//! after an editor replaces a file or writes several times in one save.

use super::WATCH_EVERY;
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, Prefix};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    GetDriveTypeW, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

/// Reconcile even if an event did not reach this directory handle.
const RESCAN: Duration = Duration::from_secs(3);

pub(super) struct Changes {
    signal: Option<Notification>,
    last: Option<Instant>,
}

impl Changes {
    pub(super) fn new(dir: &Path) -> Self {
        Self {
            signal: Notification::open(dir),
            last: None,
        }
    }

    pub(super) fn wait(&mut self, watching: &AtomicBool) {
        if let Some(signal) = &self.signal {
            // Check once immediately for saves made during startup.
            let Some(last) = self.last else {
                self.last = Some(Instant::now());
                return;
            };
            while watching.load(Ordering::Relaxed) {
                match signal.wait(WATCH_EVERY) {
                    Some(false) if last.elapsed() < RESCAN => continue,
                    Some(_) => {
                        // Editor scratch files, ignored folders and Git's
                        // own writes must not cause a tight polling loop.
                        thread::sleep(WATCH_EVERY.saturating_sub(last.elapsed()));
                        self.last = Some(Instant::now());
                        return;
                    }
                    None => {
                        // The handle stopped working. Resume ordinary
                        // polling for the remainder of this session.
                        self.signal = None;
                        break;
                    }
                }
            }
        }
        if watching.load(Ordering::Relaxed) {
            thread::sleep(WATCH_EVERY);
        }
    }
}

/// A change notification has its own close operation, distinct from
/// CloseHandle. Keep it on the watcher thread for its entire lifetime.
struct Notification(HANDLE);

impl Notification {
    fn open(dir: &Path) -> Option<Self> {
        let Component::Prefix(prefix) = dir.components().next()? else {
            return None;
        };
        if !dir.is_absolute() || !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        {
            return None;
        }
        let wide = |path: &Path| {
            path.as_os_str()
                .encode_wide()
                .chain([0])
                .collect::<Vec<_>>()
        };
        let root = wide(dir.ancestors().last()?);
        // SAFETY: root is a NUL-terminated drive root, live for this call.
        if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
            return None;
        }
        let path = wide(dir);
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SIZE;
        // SAFETY: path is absolute and NUL-terminated. Windows does not
        // retain the pointer. The returned handle is owned only by Self.
        let handle = unsafe { FindFirstChangeNotificationW(path.as_ptr(), 1, filter) };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return None;
        }
        Some(Self(handle))
    }

    /// Some(true) means signalled and rearmed. None means the caller must
    /// close this handle and switch to polling.
    fn wait(&self, timeout: Duration) -> Option<bool> {
        let ms = u32::try_from(timeout.as_millis()).ok()?;
        // SAFETY: the handle is valid for this borrow and cannot be closed
        // by another thread. Only rearm after a successful wait.
        match unsafe { WaitForSingleObject(self.0, ms) } {
            WAIT_OBJECT_0 => (unsafe { FindNextChangeNotification(self.0) } != 0).then_some(true),
            WAIT_TIMEOUT => Some(false),
            _ => None,
        }
    }
}

impl Drop for Notification {
    fn drop(&mut self) {
        // SAFETY: self uniquely owns a successful notification handle.
        unsafe {
            FindCloseChangeNotification(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_single_handle_wakes_for_nested_edits_and_editor_replacements() {
        let project = std::env::temp_dir().join(format!(
            "sb-änderung-{}",
            super::super::random_hex(12).unwrap()
        ));
        let sources = project.join("Sources");
        fs::create_dir_all(&sources).unwrap();
        let file = sources.join("Demo.swift");
        fs::write(&file, "red").unwrap();
        let signal = Notification::open(&project).expect("temporary Windows folder is local");
        let check = || {
            assert_eq!(signal.wait(Duration::from_secs(2)), Some(true));
            // A single save can issue multiple notifications.
            for _ in 0..10 {
                if signal.wait(Duration::from_millis(25)) == Some(false) {
                    return;
                }
            }
            panic!("notification never returned to idle");
        };
        fs::write(&file, "tan").unwrap();
        check();
        let staged = sources.join("copy.tmp");
        fs::write(&staged, "green").unwrap();
        check();
        fs::rename(staged, &file).unwrap();
        check();
        fs::remove_file(file).unwrap();
        check();
        drop(signal);
        fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn unsupported_paths_use_the_existing_poll_and_can_stop_immediately() {
        for path in [Path::new("relative"), Path::new(r"\\server\share\project")] {
            let mut changes = Changes::new(path);
            assert!(changes.signal.is_none());
            changes.wait(&AtomicBool::new(false));
        }
    }
}
