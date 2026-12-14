//! Use a real local bare repository. A receive hook drops the first push
//! with the same message Git for Windows prints on a lost connection.

use super::*;
use std::path::PathBuf;

struct Project(PathBuf);

impl Project {
    fn new() -> Self {
        let project =
            Self(std::env::temp_dir().join(format!("sb-watch-{}", random_hex(12).unwrap())));
        fs::create_dir(&project.0).unwrap();
        project.git(&["init", "-q", "-b", "main"]);
        project.git(&["config", "user.name", "SwiftBridge test"]);
        project.git(&["config", "user.email", "test@example.invalid"]);
        project.git(&["config", "commit.gpgsign", "false"]);
        project.git(&["config", "core.hooksPath", ".git/no-hooks"]);
        project.git(&["init", "-q", "--bare", ".git/destination.git"]);
        project.git(&[
            "--git-dir=.git/destination.git",
            "config",
            "core.hooksPath",
            "hooks",
        ]);
        project.git(&["remote", "add", "origin", ".git/destination.git"]);
        project.save("initial");
        build::commit_and_push(&project.0).unwrap();
        let hook = project.0.join(".git/destination.git/hooks/pre-receive");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(
            &hook,
            r#"#!/bin/sh
if test ! -f disconnected; then
  echo "Recv failure: Connection was reset" >&2
  echo offline > disconnected
  exit 1
fi
"#,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(hook, fs::Permissions::from_mode(0o700)).unwrap();
        }
        project
    }

    fn git(&self, args: &[&str]) -> String {
        proc::run("git", args, Some(&self.0)).unwrap()
    }

    fn save(&self, value: &str) {
        fs::write(self.0.join("Demo.swift"), value).unwrap();
    }

    fn current(&self) -> String {
        self.git(&[
            "--git-dir=.git/destination.git",
            "show",
            "refs/heads/main:Demo.swift",
        ])
    }

    fn reconnect(&self, during_outage: impl FnOnce()) -> Synced {
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Relaxed);
            }
        }
        let (tell, updates) = mpsc::channel();
        let (send, receive) = mpsc::channel();
        let watching = AtomicBool::new(true);
        let source = LiveSource::new(&self.0, "main".into()).unwrap();
        self.save("first");
        thread::scope(|scope| {
            scope.spawn(|| watch_saves(&self.0, &source, &watching, &tell, send));
            let _stop = Stop(&watching);
            let limit = Duration::from_secs(12);
            let start = Instant::now();
            while !self.0.join(".git/destination.git/disconnected").exists() {
                assert!(
                    start.elapsed() < limit,
                    "first push never reached the local remote"
                );
                thread::sleep(Duration::from_millis(25));
            }
            during_outage();
            let sync = receive
                .recv_timeout(limit)
                .expect("saved edit was stranded after a connection reset");
            for update in updates.try_iter() {
                if let Update::Line(line) = update {
                    assert!(!line.contains("Could not update"), "{line}");
                }
            }
            assert!(receive.try_recv().is_err());
            sync
        })
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_connection_reset_retries_the_checked_commit_without_another_save() {
    let project = Project::new();
    let synced = project.reconnect(|| {});
    assert_eq!(project.current(), "first");
    assert_eq!(project.git(&["rev-list", "--count", "HEAD"]), "2");
    assert_eq!(
        synced.revision.1,
        project.git(&["rev-parse", "--short", "HEAD"])
    );
    assert!(synced.timings["saved_at_ms"].is_u64());
}

#[test]
fn saves_during_a_push_outage_send_only_the_newest_revision_to_the_mac() {
    let project = Project::new();
    let synced = project.reconnect(|| {
        project.save("second");
        project.save("latest");
    });
    assert_eq!(project.current(), "latest");
    assert_eq!(project.git(&["rev-list", "--count", "HEAD"]), "3");
    assert_eq!(
        synced.revision.1,
        project.git(&["rev-parse", "--short", "HEAD"])
    );
}

#[test]
fn a_retry_cannot_publish_to_a_new_destination() {
    let project = Project::new();
    let source = LiveSource::new(&project.0, "main".into()).unwrap();
    project.git(&["init", "-q", "--bare", ".git/other.git"]);
    project.save("private edit");
    let error = build::sync_on_branch(&project.0, Some(&source), |message| {
        assert!(transient_push(message));
        project.git(&["remote", "set-url", "--push", "origin", ".git/other.git"]);
        true
    })
    .unwrap_err();
    assert!(error.to_string().contains("destination changed"));
    assert_eq!(project.current(), "initial");
    assert!(project
        .git(&["--git-dir=.git/other.git", "for-each-ref"])
        .is_empty());
    let before = project.git(&["rev-parse", "HEAD"]);
    project.save("another edit");
    assert!(build::sync_on_branch(&project.0, Some(&source), |_| false).is_err());
    assert_eq!(before, project.git(&["rev-parse", "HEAD"]));
    assert!(project.git(&["diff", "--cached", "--name-only"]).is_empty());
}

#[test]
fn a_branch_switch_during_a_retry_does_not_send_the_previous_branch() {
    let project = Project::new();
    let source = LiveSource::new(&project.0, "main".into()).unwrap();
    project.save("another edit");
    let error = build::sync_on_branch(&project.0, Some(&source), |message| {
        assert!(transient_push(message));
        project.git(&["switch", "-q", "-c", "another"]);
        true
    })
    .unwrap_err();
    assert!(error.to_string().contains("changed branches"));
    assert_eq!(project.current(), "initial");
}
