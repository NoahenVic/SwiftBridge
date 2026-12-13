//! Stop builds and simulator reloads before a signing file reaches GitHub.
use crate::{proc, ui};
use anyhow::{Context, Result};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

const FILES: &[&str] = &[
    ":(icase)*.p12",
    ":(icase)*.pfx",
    ":(icase)*.p8",
    ":(icase)*.key",
    ":(icase)*.mobileprovision",
    ":(icase)*.pem",
];

// A PEM can contain a public chain, a private key, or both. Never print its contents.
fn private_pem(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.replace('\0', "").to_ascii_uppercase();
        line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----")
    })
}

fn is_pem(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pem"))
}

fn private_blob(dir: &Path, id: &str) -> Result<bool> {
    let blob = proc::run(
        "git",
        &["--no-replace-objects", "cat-file", "blob", id],
        Some(dir),
    )?;
    Ok(private_pem(&blob))
}

pub(super) fn check_files(dir: &Path) -> Result<()> {
    // -t distinguishes untracked paths from index entries. A staged key
    // must still be caught if the file on disk has since been replaced.
    let mut args = vec![
        "ls-files",
        "-tz",
        "--stage",
        "--cached",
        "--others",
        "--exclude-standard",
        "--",
    ];
    args.extend(FILES);
    let files = proc::run("git", &args, Some(dir))?;
    for entry in files.split_terminator('\0') {
        let (path, staged) = if let Some(path) = entry.strip_prefix("? ") {
            (path, None)
        } else {
            let (info, path) = entry
                .split_once('\t')
                .context("cannot read the Git index")?;
            (
                path,
                Some(
                    info.split_whitespace()
                        .nth(2)
                        .context("missing Git object ID")?,
                ),
            )
        };
        if is_pem(path) {
            let file = dir.join(path);
            let private = match file.symlink_metadata() {
                Ok(meta) if meta.is_file() => {
                    let bytes = fs::read(&file).with_context(|| format!("cannot check {path}"))?;
                    private_pem(&String::from_utf8_lossy(&bytes))
                }
                Ok(_) => false,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
                Err(err) => return Err(err).with_context(|| format!("cannot check {path}")),
            };
            if !private
                && !staged
                    .map(|id| private_blob(dir, id))
                    .transpose()?
                    .unwrap_or(false)
            {
                continue;
            }
        }
        return Err(ui::hinted(
            format!("Stopped before syncing a signing file ({path})"),
            "Keep signing files outside the project. If you already added one to Git, remove it from the index as well.",
        ));
    }
    Ok(())
}

// Only consult the server when there is a historical match. Local tracking
// branches can belong to a previous origin. Never assume a first push is safe.
fn published_tip(dir: &Path, branch: &str) -> Option<String> {
    let fetch = proc::run("git", &["remote", "get-url", "origin"], Some(dir)).ok()?;
    let push = proc::run(
        "git",
        &["remote", "get-url", "--push", "--all", "origin"],
        Some(dir),
    )
    .ok()?;
    if fetch != push {
        return None;
    }
    let reference = format!("refs/heads/{branch}");
    let listing = proc::run(
        "git",
        &[
            "-c",
            "credential.helper=",
            "-c",
            "credential.helper=!gh auth git-credential",
            "ls-remote",
            "--refs",
            "origin",
            &reference,
        ],
        Some(dir),
    )
    .ok()?;
    let (id, name) = listing.split_once('\t')?;
    (name == reference && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| id.to_owned())
}

pub(super) fn check_history(dir: &Path, head: &str, branch: &str) -> Result<()> {
    // Compare merges to every parent. Treat renames as delete + add so that
    // moving an existing blob to a sensitive filename also counts.
    let mut args = vec![
        "--no-replace-objects",
        "log",
        "--format=%H",
        "--raw",
        "--no-abbrev",
        "-z",
        "--no-color",
        "--no-show-signature",
        "--no-renames",
        "--root",
        "-m",
        "--full-history",
        "--diff-filter=AMT",
        head,
        "--",
    ];
    args.extend(FILES);
    let log = proc::run("git", &args, Some(dir))?;
    let mut records = log.split_terminator('\0');
    let mut commit = "";
    let mut public = HashSet::new();
    let mut remote = None;
    while let Some(record) = records.next() {
        let record = record.trim();
        if !record.starts_with(':') {
            commit = record;
            continue;
        }
        let path = records.next().context("missing path in Git history")?;
        if is_pem(path) {
            let id = record
                .split_whitespace()
                .nth(3)
                .context("missing blob in Git history")?;
            if public.contains(id) {
                continue;
            }
            if !private_blob(dir, id)? {
                public.insert(id);
                continue;
            }
        }
        let published = remote.get_or_insert_with(|| published_tip(dir, branch));
        if let Some(tip) = published {
            if proc::exec(
                "git",
                &[
                    "--no-replace-objects",
                    "merge-base",
                    "--is-ancestor",
                    commit,
                    tip,
                ],
                Some(dir),
            )?
            .ok
            {
                continue;
            }
        }
        return Err(ui::hinted(
            format!("Stopped before pushing a signing file ({path}) in commit {commit}"),
            "Review the local commits containing this file before syncing again. Deleting the file in a later commit leaves it in Git history.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Project(PathBuf);

    impl Project {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("swiftbridge-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            let repo = Self(path);
            repo.git(&["init", "-q", "-b", "main"]);
            repo.git(&["config", "user.name", "SwiftBridge test"]);
            repo.git(&["config", "user.email", "test@example.invalid"]);
            repo.git(&["config", "commit.gpgsign", "false"]);
            repo.git(&["config", "core.hooksPath", ".git/no-hooks"]);
            fs::create_dir(repo.0.join("Keys")).unwrap();
            repo
        }

        fn git(&self, args: &[&str]) -> String {
            proc::run("git", args, Some(&self.0)).unwrap()
        }

        fn snapshot(&self) -> String {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", "Fixture"]);
            self.git(&["rev-parse", "HEAD"])
        }

        fn history(&self) -> Result<()> {
            check_history(&self.0, &self.git(&["rev-parse", "HEAD"]), "main")
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const PUBLIC: &str = "-----BEGIN CERTIFICATE-----\nfixture\n-----END CERTIFICATE-----";
    const PRIVATE: &str = "-----BEGIN ENCRYPTED PRIVATE KEY-----\nfixture";

    #[test]
    fn checks_loose_keys_and_pem_contents_in_both_disk_and_index() {
        let p = Project::new("signing-inputs");
        let key = p.0.join("Keys/Team.KEY");
        fs::write(&key, "fixture").unwrap();
        assert!(check_files(&p.0).is_err());
        fs::write(
            p.0.join(".gitignore"),
            include_str!("../../../templates/swiftui/gitignore"),
        )
        .unwrap();
        p.git(&["config", "core.ignorecase", "true"]);
        check_files(&p.0).unwrap();
        p.git(&["add", "-f", "Keys/Team.KEY"]);
        assert!(check_files(&p.0).is_err());
        p.git(&["rm", "--cached", "Keys/Team.KEY"]);
        let pem = p.0.join("Keys/Chain.PeM");
        fs::write(&pem, PUBLIC).unwrap();
        check_files(&p.0).unwrap();
        p.snapshot();
        p.history().unwrap();
        fs::write(&pem, format!("{PUBLIC}\r\n{PRIVATE}")).unwrap();
        assert!(check_files(&p.0).is_err());
        p.git(&["add", "-A"]);
        fs::write(&pem, PUBLIC).unwrap();
        assert!(check_files(&p.0).is_err());
        for label in ["RSA ", "EC ", "OPENSSH ", ""] {
            assert!(private_pem(&format!("-----BEGIN {label}PRIVATE KEY-----")));
        }
    }

    #[test]
    fn catches_an_intermediate_key_renamed_and_removed_on_a_merged_branch() {
        let p = Project::new("signing-merge");
        let first = p.0.join("file.txt");
        fs::write(&first, "fixture").unwrap();
        p.snapshot();
        p.git(&["switch", "-q", "-c", "side"]);
        fs::rename(&first, p.0.join("Keys/old.P12")).unwrap();
        let bad = p.snapshot();
        fs::remove_file(p.0.join("Keys/old.P12")).unwrap();
        p.snapshot();
        p.git(&["switch", "-q", "main"]);
        p.git(&["merge", "-q", "--no-ff", "-m", "Merge", "side"]);
        check_files(&p.0).unwrap();
        let msg = ui::plain(&p.history().unwrap_err());
        assert!(msg.contains(&bad) && msg.contains("Keys/old.P12"), "{msg}");
    }

    #[test]
    fn sync_only_sends_the_checked_snapshot_to_a_local_remote() {
        let p = Project::new("signing-local-remote");
        p.git(&["init", "-q", "--bare", ".git/destination.git"]);
        p.git(&["remote", "add", "origin", ".git/destination.git"]);
        let pem = p.0.join("Keys/public.pem");
        fs::write(&pem, PUBLIC).unwrap();
        let (branch, _, _) = super::super::commit_and_push(&p.0).unwrap();
        assert_eq!(branch, "main");
        let sent = p.git(&["rev-parse", "@{upstream}"]);
        assert_eq!(sent, p.git(&["rev-parse", "HEAD"]));
        fs::write(&pem, PRIVATE).unwrap();
        let bad = p.snapshot();
        fs::write(&pem, PUBLIC).unwrap();
        p.snapshot();
        let err = super::super::commit_and_push(&p.0).unwrap_err();
        assert!(ui::plain(&err).contains(&bad));
        assert_eq!(published_tip(&p.0, "main"), Some(sent));
    }

    #[test]
    fn checks_first_push_and_ignores_only_history_present_at_the_destination() {
        let p = Project::new("signing-history");
        let pem = p.0.join("Keys/signing.pem");
        fs::write(&pem, PRIVATE).unwrap();
        let bad = p.snapshot();
        fs::write(&pem, PUBLIC).unwrap();
        let safe = p.snapshot();
        check_files(&p.0).unwrap();
        let msg = ui::plain(&p.history().unwrap_err());
        assert!(msg.contains(&bad) && !msg.contains("BEGIN"), "{msg}");
        // Use the fixture itself as a local, read-only remote.
        p.git(&["remote", "add", "origin", "."]);
        p.history().unwrap();
        p.git(&["update-ref", "refs/remotes/origin/other", &safe]);
        assert!(check_history(&p.0, &safe, "other").is_err());
        p.git(&["switch", "-q", "-c", "more"]);
        fs::write(&pem, PRIVATE).unwrap();
        let second = p.snapshot();
        fs::write(&pem, PUBLIC).unwrap();
        let head = p.snapshot();
        assert!(ui::plain(&check_history(&p.0, &head, "main").unwrap_err()).contains(&second));
    }
}
