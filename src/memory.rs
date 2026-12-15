//! What SwiftBridge remembers on this machine between runs: the apps it has
//! worked on, where new apps go, the simulators the Mac offered last, and
//! whether the user agreed to the sideload helper's warnings.
//!
//! It is a convenience and nothing depends on it. A file that is missing
//! counts as empty, and a file that cannot be written is left alone. For the
//! sideload helper that means being asked again, never being taken to agree.
//!
//! An update of the program must never cost the user what is kept here. The
//! file lives outside the program's folder, so replacing the program does not
//! touch it. Entries this version does not know, written by a newer one, are
//! carried along unchanged. And a file that cannot be understood is set aside
//! under another name instead of being overwritten.

use crate::config::{self, Config};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// How many apps are remembered.
const MAX_APPS: usize = 20;
/// How many simulators are kept from what a Mac reports.
const MAX_SIMULATORS: usize = 80;
/// How many folders are looked into when searching for apps nearby.
const MAX_SEARCHED: usize = 400;

#[derive(Default, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(default)]
pub struct Memory {
    /// Folders of apps that were created, opened, built or run, newest first.
    pub apps: Vec<PathBuf>,
    /// The folder the last new app was created in.
    pub projects: Option<PathBuf>,
    /// The start of the last new app's bundle identifier, such as `com.you`.
    pub bundle_prefix: Option<String>,
    /// The simulators the Mac had at the last build or session.
    pub simulators: Vec<String>,
    /// The iOS version those simulators run, such as `iOS 26.5`.
    pub runtime: String,
    /// When GitHub was last asked for a newer version, in seconds since 1970.
    pub update_checked: u64,
    /// The newest version GitHub had then, such as `0.3.0`.
    pub update_latest: Option<String>,
    /// The number of the sideload helper's warning text the user agreed to,
    /// or 0 when they have not agreed to any. A text that has changed since
    /// carries another number, and is then shown and asked about again.
    pub sideload_notice: u32,
    /// Manual signing with local files has its own notice.
    pub developer_notice: u32,
    /// Publishing settings by project folder. Never contains private key data.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub publishing: std::collections::BTreeMap<PathBuf, Value>,
    /// Whatever else the file holds: entries from a newer version of the
    /// program, kept so that this one does not drop them.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

/// An app that can be opened.
#[derive(Debug, PartialEq)]
pub struct KnownApp {
    pub name: String,
    pub dir: PathBuf,
}

impl Memory {
    /// Puts an app's folder at the front of the list.
    pub fn touch_app(&mut self, dir: &Path) {
        self.apps.retain(|known| !same_folder(known, dir));
        self.apps.insert(0, dir.to_path_buf());
        self.apps.truncate(MAX_APPS);
    }

    /// Takes over the simulators a Mac reported. Names that could not be sent
    /// back to a Mac later are left out.
    pub fn learn_simulators(&mut self, names: &[String], runtime: &str) {
        let mut kept: Vec<String> = Vec::new();
        for name in names {
            let name = name.trim();
            if config::validate_device(name).is_ok() && !kept.iter().any(|known| known == name) {
                kept.push(name.to_string());
            }
        }
        kept.truncate(MAX_SIMULATORS);
        if kept.is_empty() {
            return;
        }
        self.simulators = kept;
        self.runtime = runtime.trim().chars().take(40).collect();
    }
}

/// Windows does not tell `C:\Apps` and `c:\apps` apart, so neither does this.
fn same_folder(a: &Path, b: &Path) -> bool {
    let plain = |path: &Path| {
        let text = path.to_string_lossy();
        let text = text.trim_end_matches(['/', '\\']);
        if cfg!(windows) {
            text.replace('/', "\\").to_lowercase()
        } else {
            text.to_string()
        }
    };
    plain(a) == plain(b)
}

/// Where the file is kept: `SWIFTBRIDGE_HOME` when set, otherwise the place
/// this system keeps a program's settings.
pub(crate) fn directory() -> Option<PathBuf> {
    let from = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    from("SWIFTBRIDGE_HOME")
        .or_else(|| {
            from("APPDATA")
                .filter(|_| cfg!(windows))
                .map(|base| base.join("SwiftBridge"))
        })
        .or_else(|| from("XDG_CONFIG_HOME").map(|base| base.join("swiftbridge")))
        .or_else(|| from("HOME").map(|base| base.join(".config").join("swiftbridge")))
}

fn file() -> Option<PathBuf> {
    Some(directory()?.join("memory.json"))
}

/// Reads the file. `None` means it is there but cannot be understood, which
/// is different from not being there at all.
fn read(path: &Path) -> Option<Memory> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).ok(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some(Memory::default()),
        Err(_) => None,
    }
}

/// Writes the file in one step: to a file beside it first, which then takes
/// its place. A reader never finds half a file, and a failure halfway leaves
/// the old one as it was.
fn write(path: &Path, memory: &Memory) {
    let Ok(text) = serde_json::to_string_pretty(memory) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let draft = path.with_extension("json.new");
    if fs::write(&draft, text).is_ok() && fs::rename(&draft, path).is_err() {
        let _ = fs::remove_file(&draft);
    }
}

pub fn load() -> Memory {
    file().and_then(|path| read(&path)).unwrap_or_default()
}

/// One change at a time: the menu and the check for a newer version both
/// write here, from different threads.
static WRITING: Mutex<()> = Mutex::new(());

/// Changes what is remembered. Nothing is written when nothing changed.
pub fn update(change: impl FnOnce(&mut Memory)) {
    let Some(path) = file() else {
        return;
    };
    let _writing = WRITING.lock();
    change_file(&path, change);
}

fn change_file(path: &Path, change: impl FnOnce(&mut Memory)) {
    let before = match read(path) {
        Some(memory) => memory,
        None => {
            // Not something to overwrite: it may be the user's, damaged, or
            // from a version this one cannot read. Keep it, and start anew.
            let _ = fs::rename(path, path.with_extension("unreadable.json"));
            Memory::default()
        }
    };
    let mut after = before.clone();
    change(&mut after);
    if after != before {
        write(path, &after);
    }
}

/// Notes that the app in `dir` was worked on just now.
pub fn remember_app(dir: &Path) {
    update(|memory| memory.touch_app(dir));
}

/// The app in a folder, when the folder holds a valid project.
fn app_in(dir: &Path) -> Option<KnownApp> {
    if !dir.join(config::FILE).is_file() {
        return None;
    }
    let cfg = Config::load(dir).ok()?;
    Some(KnownApp {
        name: cfg.app.name,
        dir: dir.to_path_buf(),
    })
}

/// Apps in the folders below `here`, up to two levels down. Folders that are
/// hidden, or that only hold what a build produced, are not looked into.
fn apps_below(here: &Path) -> Vec<KnownApp> {
    const SKIPPED: [&str; 6] = [
        "node_modules",
        "build",
        "target",
        "DerivedData",
        "Pods",
        "dist",
    ];
    let folders = |dir: &Path| -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                !name.starts_with(['.', '$']) && !SKIPPED.contains(&name.as_ref())
            })
            .map(|entry| entry.path())
            .collect();
        found.sort();
        found
    };

    let mut apps = Vec::new();
    let mut searched = 0;
    for child in folders(here) {
        searched += 1;
        if let Some(app) = app_in(&child) {
            apps.push(app);
            continue;
        }
        for grandchild in folders(&child) {
            searched += 1;
            if searched > MAX_SEARCHED {
                return apps;
            }
            apps.extend(app_in(&grandchild));
        }
    }
    apps
}

/// Every app that can be opened from `here`: the ones worked on before,
/// newest first, then any others found in the folders below. The app in
/// `here` itself is left out, and so are apps whose folder is gone.
pub fn known_apps(memory: &Memory, here: &Path) -> Vec<KnownApp> {
    let mut apps: Vec<KnownApp> = Vec::new();
    let remembered = memory.apps.iter().filter_map(|dir| app_in(dir));
    for app in remembered.chain(apps_below(here)) {
        let seen = apps.iter().any(|known| same_folder(&known.dir, &app.dir));
        if !seen && !same_folder(&app.dir, here) {
            apps.push(app);
        }
    }
    apps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("swiftbridge-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_app(dir: &Path, name: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(
            dir.join(config::FILE),
            format!("[app]\nname = \"{name}\"\n"),
        )
        .unwrap();
    }

    #[test]
    fn the_app_worked_on_last_comes_first_and_only_once() {
        let mut memory = Memory::default();
        memory.touch_app(Path::new("/apps/One"));
        memory.touch_app(Path::new("/apps/Two"));
        memory.touch_app(Path::new("/apps/One/"));
        assert_eq!(
            memory.apps,
            [PathBuf::from("/apps/One/"), PathBuf::from("/apps/Two")]
        );

        for number in 0..40 {
            memory.touch_app(Path::new(&format!("/apps/App{number}")));
        }
        assert_eq!(memory.apps.len(), MAX_APPS);
    }

    #[test]
    fn only_simulators_that_can_be_asked_for_are_kept() {
        let mut memory = Memory::default();
        let reported = [
            "iPhone 17 Pro",
            "iPhone 17 Pro",
            "iPad Pro 13-inch (M5)",
            "bad; name",
            "",
        ];
        memory.learn_simulators(&reported.map(String::from), "iOS 26.5");
        assert_eq!(
            memory.simulators,
            ["iPhone 17 Pro", "iPad Pro 13-inch (M5)"]
        );
        assert_eq!(memory.runtime, "iOS 26.5");

        // A report with nothing usable does not wipe what was known.
        memory.learn_simulators(&[String::from("?")], "iOS 99");
        assert_eq!(memory.simulators.len(), 2);
        assert_eq!(memory.runtime, "iOS 26.5");
    }

    #[test]
    fn what_is_remembered_survives_being_written_and_read() {
        let dir = scratch("memory");
        let path = dir.join("deep").join("memory.json");
        assert_eq!(read(&path), Some(Memory::default()));

        let mut memory = Memory::default();
        memory.touch_app(Path::new("/apps/One"));
        memory.projects = Some(PathBuf::from("/apps"));
        memory.bundle_prefix = Some("com.you".to_string());
        write(&path, &memory);
        assert_eq!(read(&path), Some(memory));
        assert!(!path.with_extension("json.new").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn entries_from_a_newer_version_are_carried_along() {
        let dir = scratch("newer");
        let path = dir.join("memory.json");
        fs::write(
            &path,
            r#"{"apps": ["/apps/One"], "theme": "dark", "later": {"a": 1}}"#,
        )
        .unwrap();

        change_file(&path, |memory| memory.touch_app(Path::new("/apps/Two")));

        let kept: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(kept["theme"], "dark");
        assert_eq!(kept["later"]["a"], 1);
        assert_eq!(kept["apps"].as_array().unwrap().len(), 2);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_cannot_be_understood_is_set_aside_not_overwritten() {
        let dir = scratch("unreadable");
        let path = dir.join("memory.json");
        fs::write(&path, "not json at all").unwrap();
        assert_eq!(read(&path), None);

        change_file(&path, |memory| memory.touch_app(Path::new("/apps/One")));

        let aside = fs::read_to_string(path.with_extension("unreadable.json")).unwrap();
        assert_eq!(aside, "not json at all");
        assert_eq!(read(&path).unwrap().apps.len(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn apps_are_found_nearby_and_from_before_without_repeats() {
        let dir = scratch("apps");
        make_app(&dir.join("Here"), "Here");
        make_app(&dir.join("Here").join("Inner"), "Inner");
        make_app(&dir.join("Here").join("group").join("Deep"), "Deep");
        make_app(&dir.join("Here").join(".hidden").join("Ghost"), "Ghost");
        make_app(&dir.join("Elsewhere"), "Elsewhere");

        let mut memory = Memory::default();
        memory.touch_app(&dir.join("Gone"));
        memory.touch_app(&dir.join("Here").join("Inner"));
        memory.touch_app(&dir.join("Elsewhere"));
        memory.touch_app(&dir.join("Here"));

        let names: Vec<String> = known_apps(&memory, &dir.join("Here"))
            .into_iter()
            .map(|app| app.name)
            .collect();
        assert_eq!(names, ["Elsewhere", "Inner", "Deep"]);
        let _ = fs::remove_dir_all(dir);
    }
}
