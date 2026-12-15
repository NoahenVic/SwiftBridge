//! `swiftbridge update`: replaces the program with the newest published version.
//!
//! Versions are published as releases on GitHub. This asks GitHub which is
//! newest, downloads the programs for this system over HTTPS, checks each
//! against the release's SHA-256 list, and only then puts them in place of
//! the ones installed. If anything goes wrong after that point, the previous
//! programs are put back.
//!
//! Only the programs are touched. What the user has set and what is
//! remembered between runs lives elsewhere and is left alone.
//!
//! The sideload helper is an optional third program, downloaded only when the
//! user asks for it (see `install.rs`). An update brings it along when it is
//! installed, and never installs it when it is not.
//!
//! An update can be cut off at any moment: the terminal is closed, the
//! machine loses power. That must never leave the user without a program, so
//! every step leaves something that runs. A download goes to a file of its
//! own. The new program takes the installed one's name in a single step,
//! while the installed one is kept under a second name. What an interrupted
//! update leaves behind is cleared away at the next start, and a pair of
//! programs left at two different versions is brought level by the next
//! `swiftbridge update`.
//!
//! While an update is at work it holds a file open in the folder. A copy of
//! the program that starts in the meantime, the new one being tried out
//! among them, sees that and keeps its hands off the update's files.

use crate::cli::UpdateArgs;
use crate::{memory, ui};
use anyhow::{anyhow, bail, Context, Result};
use console::style;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The repository whose releases are the published versions.
const REPO: &str = "NoahenVic/SwiftBridge";
/// The list of checksums every release carries.
const CHECKSUMS: &str = "SHA256SUMS";
/// The programs an installation consists of.
const PROGRAMS: [&str; 2] = ["swiftbridge", "sb"];
/// The optional part that puts an app on an iPhone. It is in an installation
/// only when the user asked for it.
pub(crate) const HELPER: &str = "swiftbridge-sideload";
/// The largest program that is accepted.
const MAX_PROGRAM: u64 = 100 * 1024 * 1024;
/// The largest answer to a question about releases, and the largest list of
/// checksums.
const MAX_ANSWER: u64 = 4 * 1024 * 1024;
/// How often the menu asks GitHub whether there is a newer version.
const CHECK_EVERY: u64 = 24 * 60 * 60;

/// A version number as releases are tagged: `0.3.0`, or `0.3.0-beta.1` for a
/// version that is not final yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    numbers: [u64; 3],
    /// The parts after the hyphen. Empty for a final version.
    pre: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Number(u64),
    Word(String),
}

impl Version {
    /// Reads a version, with or without a leading `v`. Anything that is not
    /// three numbers, optionally followed by a hyphen and more, is refused.
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let text = text
            .split_once('+')
            .map_or(text, |(version, _build)| version);
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut numbers = [0u64; 3];
        let mut parts = core.split('.');
        for number in &mut numbers {
            let part = parts.next()?;
            if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            *number = part.parse().ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        let mut found = Vec::new();
        for part in pre.into_iter().flat_map(|pre| pre.split('.')) {
            if part.is_empty() || !part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return None;
            }
            found.push(match part.parse::<u64>() {
                Ok(number) => Part::Number(number),
                Err(_) => Part::Word(part.to_string()),
            });
        }
        if pre.is_some() && found.is_empty() {
            return None;
        }
        Some(Version {
            numbers,
            pre: found,
        })
    }

    /// The version of the program that is running.
    pub fn current() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).expect("the program's own version is valid")
    }

    /// Whether this is a version that is not final yet.
    pub fn is_beta(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.numbers;
        write!(f, "{major}.{minor}.{patch}")?;
        for (index, part) in self.pre.iter().enumerate() {
            f.write_str(if index == 0 { "-" } else { "." })?;
            match part {
                Part::Number(number) => write!(f, "{number}")?,
                Part::Word(word) => f.write_str(word)?,
            }
        }
        Ok(())
    }
}

impl Ord for Version {
    /// The order versions come out in: by the three numbers, and among equal
    /// numbers a version that is not final comes before the final one.
    fn cmp(&self, other: &Version) -> Ordering {
        self.numbers.cmp(&other.numbers).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (mine, theirs) in self.pre.iter().zip(&other.pre) {
                        let order = match (mine, theirs) {
                            (Part::Number(a), Part::Number(b)) => a.cmp(b),
                            (Part::Number(_), Part::Word(_)) => Ordering::Less,
                            (Part::Word(_), Part::Number(_)) => Ordering::Greater,
                            (Part::Word(a), Part::Word(b)) => a.cmp(b),
                        };
                        if order != Ordering::Equal {
                            return order;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Where versions are asked for and downloaded from.
pub(crate) struct Source {
    /// The address that answers questions about the repository's releases.
    pub(crate) api: String,
    /// What the address of every download must start with. A release that
    /// points anywhere else is not trusted.
    pub(crate) downloads: String,
}

impl Source {
    pub(crate) fn github() -> Source {
        // A build made for development can be pointed at a stand-in, to try
        // an update from start to finish. A released program has no such
        // switch: it only ever asks GitHub.
        #[cfg(debug_assertions)]
        if let Ok(base) = std::env::var("SWIFTBRIDGE_UPDATE_STAND_IN") {
            return Source {
                api: format!("{base}/api"),
                downloads: format!("{base}/dl/"),
            };
        }
        Source {
            api: format!("https://api.github.com/repos/{REPO}"),
            downloads: format!("https://github.com/{REPO}/releases/download/"),
        }
    }
}

/// The system a set of programs is built for.
pub(crate) struct Platform {
    /// How its files are marked in a release, such as `windows-x64`.
    pub(crate) tag: &'static str,
    /// What its programs' names end in.
    pub(crate) suffix: &'static str,
}

impl Platform {
    /// The system this program runs on, when versions are published for it.
    pub(crate) fn this() -> Option<Platform> {
        cfg!(all(target_os = "windows", target_arch = "x86_64")).then_some(Platform {
            tag: "windows-x64",
            suffix: ".exe",
        })
    }

    /// The name of a program in a release: `swiftbridge-windows-x64.exe`.
    pub(crate) fn asset(&self, program: &str) -> String {
        format!("{program}-{}{}", self.tag, self.suffix)
    }

    /// The name of a program where it is installed: `swiftbridge.exe`.
    pub(crate) fn file(&self, program: &str) -> String {
        format!("{program}{}", self.suffix)
    }
}

/// A published version.
pub(crate) struct Release {
    pub(crate) version: Version,
    /// The page on GitHub that describes it.
    page: String,
    /// Its files: name and address.
    assets: Vec<(String, String)>,
}

impl Release {
    fn read(release: &Value) -> Option<Release> {
        if release["draft"].as_bool().unwrap_or(false) {
            return None;
        }
        let version = Version::parse(release["tag_name"].as_str()?)?;
        let assets = release["assets"]
            .as_array()
            .map(|assets| {
                assets
                    .iter()
                    .filter_map(|asset| {
                        let name = asset["name"].as_str()?;
                        let address = asset["browser_download_url"].as_str()?;
                        Some((name.to_string(), address.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Release {
            version,
            page: release["html_url"].as_str().unwrap_or_default().to_string(),
            assets,
        })
    }

    pub(crate) fn address(&self, name: &str) -> Option<&str> {
        self.assets
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, address)| address.as_str())
    }
}

/// Fetches an address. `None` means there is nothing there (status 404).
fn fetch(address: &str, limit: u64, wait: Duration) -> Result<Option<Vec<u8>>> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(wait.min(Duration::from_secs(15)))
        .timeout(wait)
        .build();
    // Only the program's name and version go along; nothing about the user.
    let response = agent
        .get(address)
        .set(
            "User-Agent",
            concat!("swiftbridge/", env!("CARGO_PKG_VERSION")),
        )
        .set(
            "Accept",
            "application/vnd.github+json, application/octet-stream",
        )
        .call();
    let response = match response {
        Ok(response) => response,
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(ureq::Error::Status(403 | 429, _)) => {
            bail!("GitHub is not answering right now (too many requests); try again later")
        }
        Err(ureq::Error::Status(status, _)) => bail!("GitHub answered with status {status}"),
        Err(ureq::Error::Transport(transport)) => {
            bail!("GitHub could not be reached: {}", transport.kind())
        }
    };
    let mut body = Vec::new();
    response
        .into_reader()
        .take(limit + 1)
        .read_to_end(&mut body)
        .context("the download was cut short")?;
    if body.len() as u64 > limit {
        bail!("the download is larger than expected");
    }
    Ok(Some(body))
}

/// Finds the newest published version: the newest final one, or with `beta`
/// the newest of all. `None` means nothing has been published yet.
fn newest(source: &Source, beta: bool, wait: Duration) -> Result<Option<Release>> {
    let address = if beta {
        format!("{}/releases?per_page=30", source.api)
    } else {
        format!("{}/releases/latest", source.api)
    };
    let Some(body) = fetch(&address, MAX_ANSWER, wait)? else {
        return Ok(None);
    };
    let answer: Value =
        serde_json::from_slice(&body).context("GitHub's answer could not be read")?;
    let releases: Vec<Release> = match &answer {
        Value::Array(all) => all.iter().filter_map(Release::read).collect(),
        one => Release::read(one).into_iter().collect(),
    };
    Ok(releases
        .into_iter()
        .max_by(|a, b| a.version.cmp(&b.version)))
}

/// Finds one published version by its number. `None` means that version was
/// never published.
pub(crate) fn release_of(
    source: &Source,
    version: &Version,
    wait: Duration,
) -> Result<Option<Release>> {
    let address = format!("{}/releases/tags/v{version}", source.api);
    let Some(body) = fetch(&address, MAX_ANSWER, wait)? else {
        return Ok(None);
    };
    let answer: Value =
        serde_json::from_slice(&body).context("GitHub's answer could not be read")?;
    Ok(Release::read(&answer).filter(|release| &release.version == version))
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Reads a list of checksums as `sha256sum` writes it: a checksum, then a
/// file's name, on each line.
fn read_checksums(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let (sum, name) = line.trim().split_once(char::is_whitespace)?;
            let name = name.trim().trim_start_matches('*');
            let valid = sum.len() == 64 && sum.chars().all(|c| c.is_ascii_hexdigit());
            valid.then(|| (name.to_string(), sum.to_lowercase()))
        })
        .collect()
}

/// Fetches the list of checksums a release carries.
fn checksums(source: &Source, release: &Release) -> Result<Vec<(String, String)>> {
    let list = release
        .address(CHECKSUMS)
        .filter(|address| address.starts_with(&source.downloads))
        .ok_or_else(|| anyhow!("version {} has no list of checksums", release.version))?;
    let list = fetch(list, MAX_ANSWER, Duration::from_secs(60))?
        .ok_or_else(|| anyhow!("version {} has no list of checksums", release.version))?;
    Ok(read_checksums(&String::from_utf8_lossy(&list)))
}

/// Downloads one of a release's files and checks it against the list.
fn download(
    source: &Source,
    release: &Release,
    name: &str,
    sums: &[(String, String)],
) -> Result<Vec<u8>> {
    let address = release
        .address(name)
        .ok_or_else(|| anyhow!("version {} has no {name}", release.version))?;
    if !address.starts_with(&source.downloads) {
        bail!(
            "version {} points to a download outside its own repository",
            release.version
        );
    }
    let expected = sums
        .iter()
        .find(|(known, _)| known == name)
        .map(|(_, sum)| sum.as_str())
        .ok_or_else(|| anyhow!("version {} lists no checksum for {name}", release.version))?;
    let bytes = fetch(address, MAX_PROGRAM, Duration::from_secs(300))?
        .ok_or_else(|| anyhow!("{name} is missing from version {}", release.version))?;
    if sha256(&bytes) != expected {
        bail!("the download of {name} does not match its checksum, so it was not installed");
    }
    Ok(bytes)
}

/// The file an update holds open for as long as it is at work in a folder.
const BUSY: &str = "swiftbridge.updating";

/// The sign that an update is at work in a folder. It is gone when the
/// update ends, however it ends: Windows closes the file for a program that
/// is cut off, and after that the file can be removed by whoever finds it.
struct Busy {
    file: Option<fs::File>,
    path: PathBuf,
}

impl Busy {
    fn take(dir: &Path) -> Result<Busy> {
        let path = dir.join(BUSY);
        let mut how = fs::OpenOptions::new();
        how.write(true).create(true).truncate(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Shared with nobody: no other program can open or remove it.
            how.share_mode(0);
        }
        match how.open(&path) {
            Ok(file) => Ok(Busy {
                file: Some(file),
                path,
            }),
            // Windows: the file is in use by another program.
            Err(err) if err.raw_os_error() == Some(32) && cfg!(windows) => {
                bail!("another update is at work in {}", dir.display())
            }
            Err(err) => Err(anyhow!(err).context(format!("cannot write in {}", dir.display()))),
        }
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = fs::remove_file(&self.path);
    }
}

/// Waits here for a while when a test asks for it, so that the test can cut
/// the update off at exactly this point. Only in a debug build.
fn pause(_at: &str) {
    #[cfg(debug_assertions)]
    if std::env::var("SWIFTBRIDGE_UPDATE_PAUSE").as_deref() == Ok(_at) {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// One program being replaced.
struct Swap {
    /// Where it is installed.
    file: PathBuf,
    /// The new one, downloaded and checked, waiting beside it.
    fresh: PathBuf,
    /// Where the installed one is set aside.
    aside: PathBuf,
    /// Whether the new one has taken its place.
    done: bool,
}

/// Puts every program back as it was, and removes what was downloaded.
fn put_back(swaps: &[Swap]) {
    for swap in swaps.iter().rev() {
        if swap.done {
            // In one step where that is possible, so there is a program
            // under this name at every moment.
            if fs::rename(&swap.aside, &swap.file).is_err() {
                let _ = fs::remove_file(&swap.file);
                let _ = fs::rename(&swap.aside, &swap.file);
            }
        }
        let _ = fs::remove_file(&swap.fresh);
    }
}

/// Lets the new program take the installed one's place, keeping the installed
/// one under the name in `aside`.
///
/// Windows does not let a running program be overwritten or removed. But once
/// the program has a second name, its first name can be handed to another
/// file in a single step. So the installed program is given a second name
/// first, and the new one then takes over the first. At no moment is there
/// no program: if this is cut off before the takeover, the installed one is
/// simply still there.
///
/// Where a second name cannot be made (some drives do not support it), the
/// installed program is renamed out of the way and the new one moved in. That
/// takes two steps, and being cut off between them leaves no program under
/// its name; `recover` puts the old one back at the next start.
fn replace(swap: &Swap) -> std::io::Result<()> {
    if fs::hard_link(&swap.file, &swap.aside).is_ok() {
        if fs::rename(&swap.fresh, &swap.file).is_ok() {
            return Ok(());
        }
        let _ = fs::remove_file(&swap.aside);
    }
    fs::rename(&swap.file, &swap.aside)?;
    fs::rename(&swap.fresh, &swap.file).inspect_err(|_| {
        let _ = fs::rename(&swap.aside, &swap.file);
    })
}

/// Installs a release over the programs in `dir`.
///
/// Nothing installed is touched until every download has arrived and matches
/// its checksum. The programs are then replaced, and `works` is asked whether
/// the new one runs. If replacing fails halfway, or the new one does not run,
/// everything is put back as it was.
fn install(
    source: &Source,
    release: &Release,
    platform: &Platform,
    dir: &Path,
    works: impl Fn(&Path) -> Result<()>,
) -> Result<Vec<String>> {
    let mut programs: Vec<&str> = PROGRAMS
        .into_iter()
        .filter(|program| dir.join(platform.file(program)).is_file())
        .collect();
    if programs.is_empty() {
        bail!(
            "there is no SwiftBridge program in {} to update",
            dir.display()
        );
    }
    // The helper goes along when the user has it, and stays away when not.
    if helper_goes_along(release, platform, dir) {
        programs.push(HELPER);
    }

    let sums = checksums(source, release)?;

    let _busy = Busy::take(dir)?;

    // The names of the files on disk are this program's own. Nothing a
    // release says decides where anything is written.
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or(0);
    let mut swaps: Vec<Swap> = Vec::new();
    for program in &programs {
        let file = dir.join(platform.file(program));
        let named = |kind: &str| dir.join(format!("{}.{kind}-{stamp}", platform.file(program)));
        let swap = Swap {
            fresh: named("new"),
            aside: named("old"),
            file,
            done: false,
        };
        let written =
            download(source, release, &platform.asset(program), &sums).and_then(|bytes| {
                fs::write(&swap.fresh, bytes)
                    .with_context(|| format!("cannot write in {}", dir.display()))
            });
        swaps.push(swap);
        if let Err(err) = written {
            put_back(&swaps);
            return Err(err);
        }
        pause("downloading");
    }

    for index in 0..swaps.len() {
        match replace(&swaps[index]) {
            Ok(()) => {
                swaps[index].done = true;
                if index == 0 {
                    pause("halfway");
                }
            }
            Err(err) => {
                put_back(&swaps);
                return Err(anyhow!(err).context(format!(
                    "could not replace {}; the previous version was kept",
                    swaps[index].file.display()
                )));
            }
        }
    }

    pause("verifying");
    if let Err(err) = swaps.iter().try_for_each(|swap| works(&swap.file)) {
        put_back(&swaps);
        return Err(err.context("the new version did not start; the previous version was put back"));
    }

    // The old programs are done with. One that is still running cannot be
    // removed yet, and is cleared away the next time the program starts.
    for swap in &swaps {
        let _ = fs::remove_file(&swap.aside);
    }
    Ok(programs
        .iter()
        .map(|program| platform.file(program))
        .collect())
}

/// Whether an update replaces the helper too: when it is installed, and the
/// release has one. A release without it still updates the two programs.
fn helper_goes_along(release: &Release, platform: &Platform, dir: &Path) -> bool {
    dir.join(platform.file(HELPER)).is_file() && release.address(&platform.asset(HELPER)).is_some()
}

/// Adds one program of a release to the folder the others are installed in,
/// or replaces the one that is there. This is how the sideload helper
/// arrives, when the user has asked for it.
///
/// The download is checked against the release's SHA-256 list before the
/// folder is touched, and `works` is asked whether the program runs. If it
/// does not, the folder is left as it was.
pub(crate) fn add(
    source: &Source,
    release: &Release,
    platform: &Platform,
    dir: &Path,
    program: &str,
    works: impl Fn(&Path) -> Result<()>,
) -> Result<PathBuf> {
    let name = platform.asset(program);
    if release.address(&name).is_none() {
        bail!("version {} has no {name}", release.version);
    }
    let sums = checksums(source, release)?;
    let bytes = download(source, release, &name, &sums)?;

    let _busy = Busy::take(dir)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or(0);
    let file = dir.join(platform.file(program));
    let named = |kind: &str| dir.join(format!("{}.{kind}-{stamp}", platform.file(program)));
    let mut swap = Swap {
        fresh: named("new"),
        aside: named("old"),
        file,
        done: false,
    };
    fs::write(&swap.fresh, bytes).with_context(|| format!("cannot write in {}", dir.display()))?;

    let was_there = swap.file.is_file();
    let placed = if was_there {
        replace(&swap)
    } else {
        fs::rename(&swap.fresh, &swap.file)
    };
    if let Err(err) = placed {
        let _ = fs::remove_file(&swap.fresh);
        return Err(anyhow!(err).context(format!("could not write {}", swap.file.display())));
    }
    swap.done = was_there;

    if let Err(err) = works(&swap.file) {
        if was_there {
            put_back(&[swap]);
        } else {
            let _ = fs::remove_file(&swap.file);
        }
        return Err(err.context(format!(
            "the downloaded {} did not start, so it was not kept",
            platform.file(program)
        )));
    }
    let _ = fs::remove_file(&swap.aside);
    Ok(swap.file)
}

/// Checks that a newly installed program starts and is the version expected.
pub(crate) fn starts_as(file: &Path, version: &Version) -> Result<()> {
    let out = Command::new(file)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("cannot run {}", file.display()))?;
    let said = String::from_utf8_lossy(&out.stdout);
    let said = said.split_whitespace().last().unwrap_or_default();
    if !out.status.success() || Version::parse(said).as_ref() != Some(version) {
        bail!("it reported `{said}` where {version} was expected");
    }
    Ok(())
}

/// The folder this program runs from.
pub(crate) fn home() -> Result<PathBuf> {
    let program = std::env::current_exe().context("cannot find where this program is installed")?;
    program
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("cannot find where this program is installed"))
}

/// Whether this copy was built from the source code, in Cargo's `target`
/// folder. Such a copy is updated by building it again.
pub(crate) fn built_from_source(dir: &Path) -> bool {
    let parts: Vec<String> = dir
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    parts
        .windows(2)
        .any(|pair| pair[0] == "target" && (pair[1] == "debug" || pair[1] == "release"))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or(0)
}

pub fn run(args: UpdateArgs) -> Result<()> {
    let current = Version::current();
    ui::title("update", &format!("you have {current}"));
    println!();

    // Someone on a beta keeps getting betas; everyone else only when asked.
    let beta = args.beta || current.is_beta();
    let spinner = ui::spinner("Asking GitHub for the newest version");
    let found = newest(&Source::github(), beta, Duration::from_secs(30));
    spinner.finish_and_clear();
    let Some(release) = found? else {
        ui::info("No version has been published yet");
        println!();
        return Ok(());
    };
    memory::update(|memory| {
        memory.update_checked = now();
        memory.update_latest = Some(release.version.to_string());
    });

    // An update that was cut off can leave one of the two programs at the
    // older version. That is found here and put right.
    let behind = match (Platform::this(), home()) {
        (Some(platform), Ok(dir)) if release.version == current && !built_from_source(&dir) => {
            behind(&dir, &platform, &current, &release)
        }
        _ => Vec::new(),
    };
    if release.version <= current && behind.is_empty() {
        let kind = if beta {
            "newest version, betas included"
        } else {
            "newest version"
        };
        ui::ok(format!("You have the {kind}  {}", style(&current).dim()));
        println!();
        return Ok(());
    }
    if behind.is_empty() {
        let what = if release.version.is_beta() {
            "Beta version"
        } else {
            "Version"
        };
        ui::info(format!(
            "{what} {} is out  {}",
            style(&release.version).bold(),
            style(&release.page).dim()
        ));
    } else {
        ui::warn(format!(
            "{} is not at {current} yet; an earlier update did not finish",
            behind.join(" and ")
        ));
    }
    if args.check {
        ui::hint("Install it with `swiftbridge update`.");
        println!();
        return Ok(());
    }

    let Some(platform) = Platform::this() else {
        return Err(ui::hinted(
            "Versions are only published for Windows (x64) so far",
            "On this system, update by building from source.",
        ));
    };
    let dir = home()?;
    if built_from_source(&dir) {
        return Err(ui::hinted(
            format!("This copy was built from source, in {}", dir.display()),
            "Update it with `git pull` and `cargo build`.",
        ));
    }

    // A release made without the helper leaves the one installed as it is.
    let helper_stays =
        dir.join(platform.file(HELPER)).is_file() && !helper_goes_along(&release, &platform, &dir);

    let spinner = ui::spinner(format!("Downloading {}", release.version));
    let installed = install(&Source::github(), &release, &platform, &dir, |file| {
        starts_as(file, &release.version)
    });
    spinner.finish_and_clear();
    let installed = installed?;

    memory::update(|memory| memory.update_latest = None);
    ui::ok(format!(
        "Updated to {}  {}",
        style(&release.version).bold(),
        style(installed.join(" and ")).dim()
    ));
    ui::hint("Checked against the release's SHA-256 list. Your settings were not touched.");
    ui::hint("A window that is still running keeps the old version until it is restarted.");
    if helper_stays {
        ui::warn(format!(
            "Version {} was published without the sideload helper, so the one you have was left as it is",
            release.version
        ));
    }
    println!();
    Ok(())
}

/// The installed programs that do not report `version`: left behind by an
/// update that was cut off, or not able to start at all.
fn behind(dir: &Path, platform: &Platform, version: &Version, release: &Release) -> Vec<String> {
    let helper = helper_goes_along(release, platform, dir).then_some(HELPER);
    PROGRAMS
        .into_iter()
        .chain(helper)
        .map(|program| platform.file(program))
        .filter(|file| dir.join(file).is_file() && starts_as(&dir.join(file), version).is_err())
        .collect()
}

/// Puts right what an earlier update left beside the program, whether it
/// finished or was cut off. Called at every start, and silent whatever
/// happens.
pub fn recover() {
    if let Ok(dir) = home() {
        recover_in(&dir, std::env::consts::EXE_SUFFIX);
    }
}

fn recover_in(dir: &Path, suffix: &str) {
    // An update at work holds this file, and then nothing here is to be
    // touched: what looks left behind is what it is working with. An update
    // that was cut off left the file behind, and then it can be removed.
    let busy = dir.join(BUSY);
    if busy.exists() && fs::remove_file(&busy).is_err() {
        return;
    }
    let names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    for program in PROGRAMS.into_iter().chain([HELPER]) {
        let file = format!("{program}{suffix}");
        // Newest last: the number at the end is the time it was made.
        let left = |kind: &str| -> Vec<&String> {
            let start = format!("{file}.{kind}-");
            let mut found: Vec<&String> = names
                .iter()
                .filter(|name| name.starts_with(&start))
                .collect();
            found.sort_by_key(|name| name[start.len()..].parse::<u128>().unwrap_or(0));
            found
        };
        let (old, new) = (left("old"), left("new"));

        // An update cut off between moving the program aside and moving the
        // new one in left no program under its name. The one set aside is
        // the last that was known to work, so it goes back.
        if !dir.join(&file).exists() {
            if let Some(aside) = old.last() {
                let _ = fs::rename(dir.join(aside), dir.join(&file));
            }
        }
        // What was downloaded but never installed is of no use. The old
        // programs are of no use either, once there is one under the name.
        for name in new {
            let _ = fs::remove_file(dir.join(name));
        }
        if dir.join(&file).exists() {
            for name in old {
                let _ = fs::remove_file(dir.join(name));
            }
        }
    }
}

/// The newer version GitHub was last seen to have, if any. For the menu.
pub fn waiting(memory: &memory::Memory) -> Option<Version> {
    let latest = Version::parse(memory.update_latest.as_deref()?)?;
    let usable = Platform::this().is_some() && !home().is_ok_and(|dir| built_from_source(&dir));
    (usable && latest > Version::current()).then_some(latest)
}

/// How this copy stands against what has been published.
#[derive(Debug, PartialEq)]
pub enum Standing {
    /// Built from source, so it is brought up to date by building it again.
    FromSource,
    /// Looking for a newer version is switched off.
    NotAsked,
    /// GitHub did not answer.
    Unknown,
    Newest,
    Behind(Version),
}

/// Asks GitHub now whether a newer version is out, for `swiftbridge doctor`.
/// The answer is noted for the menu as well, the way the check in the
/// background notes it. `SWIFTBRIDGE_NO_UPDATE_CHECK` switches this off too.
pub fn standing() -> Standing {
    if Platform::this().is_none() || home().is_ok_and(|dir| built_from_source(&dir)) {
        return Standing::FromSource;
    }
    if std::env::var_os("SWIFTBRIDGE_NO_UPDATE_CHECK").is_some() {
        return Standing::NotAsked;
    }
    let standing = standing_at(
        &Source::github(),
        &Version::current(),
        Duration::from_secs(8),
    );
    memory::update(|memory| match &standing {
        Standing::Behind(newer) => {
            memory.update_checked = now();
            memory.update_latest = Some(newer.to_string());
        }
        Standing::Newest => {
            memory.update_checked = now();
            memory.update_latest = None;
        }
        // No answer is no reason to put off the next check in the background.
        _ => {}
    });
    standing
}

fn standing_at(source: &Source, current: &Version, wait: Duration) -> Standing {
    // Someone on a beta is told of betas; everyone else only of final ones.
    match newest(source, current.is_beta(), wait) {
        Ok(Some(release)) if release.version > *current => Standing::Behind(release.version),
        Ok(_) => Standing::Newest,
        Err(_) => Standing::Unknown,
    }
}

/// Asks GitHub for the newest version in the background, at most once a day,
/// and notes the answer for the menu to show. It never holds anything up and
/// never complains. `SWIFTBRIDGE_NO_UPDATE_CHECK` switches it off.
pub fn check_quietly() {
    if std::env::var_os("SWIFTBRIDGE_NO_UPDATE_CHECK").is_some() || Platform::this().is_none() {
        return;
    }
    if home().is_ok_and(|dir| built_from_source(&dir)) {
        return;
    }
    let last = memory::load().update_checked;
    if now().saturating_sub(last) < CHECK_EVERY {
        return;
    }
    std::thread::spawn(|| {
        let beta = Version::current().is_beta();
        let found = newest(&Source::github(), beta, Duration::from_secs(8));
        memory::update(|memory| {
            // A failed attempt counts too, so a machine that is offline does
            // not try again at every start.
            memory.update_checked = now();
            if let Ok(Some(release)) = found {
                memory.update_latest = Some(release.version.to_string());
            }
        });
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;

    pub(crate) fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text} should be a version"))
    }

    #[test]
    fn versions_are_read_strictly() {
        assert_eq!(version("v1.2.3").to_string(), "1.2.3");
        assert_eq!(version("0.3.0-beta.1").to_string(), "0.3.0-beta.1");
        assert_eq!(version("1.0.0+build5").to_string(), "1.0.0");
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "1.x.3",
            "v",
            "1.2.3-",
            "1.2.3-be ta",
            "latest",
            "1.-2.3",
        ] {
            assert!(Version::parse(bad).is_none(), "{bad} should be refused");
        }
    }

    #[test]
    fn versions_are_ordered_the_way_releases_are() {
        let ordered = [
            "0.1.0",
            "0.2.0-alpha",
            "0.2.0-beta.1",
            "0.2.0-beta.2",
            "0.2.0-beta.10",
            "0.2.0-rc.1",
            "0.2.0",
            "0.2.1",
            "0.10.0",
            "1.0.0",
        ];
        for pair in ordered.windows(2) {
            assert!(
                version(pair[0]) < version(pair[1]),
                "{} < {}",
                pair[0],
                pair[1]
            );
        }
        assert_eq!(version("v0.2.0"), version("0.2.0"));
        assert!(version("0.2.0-beta.1").is_beta());
        assert!(!version("0.2.0").is_beta());
    }

    #[test]
    fn checksum_lists_are_read_in_both_spellings() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let text = format!("{a}  one.exe\n{b} *two.exe\nnot a line\nshort  three.exe\n");
        assert_eq!(
            read_checksums(&text),
            [
                ("one.exe".to_string(), a),
                ("two.exe".to_string(), "b".repeat(64))
            ]
        );
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_copy_in_cargos_folder_counts_as_built_from_source() {
        let sep = std::path::MAIN_SEPARATOR;
        assert!(built_from_source(Path::new(&format!(
            "work{sep}SwiftBridge{sep}target{sep}debug"
        ))));
        assert!(built_from_source(Path::new(&format!(
            "work{sep}Target{sep}Release"
        ))));
        assert!(!built_from_source(Path::new(&format!(
            "home{sep}.cargo{sep}bin"
        ))));
        assert!(!built_from_source(Path::new(&format!(
            "apps{sep}target{sep}SwiftBridge"
        ))));
    }

    /// A stand-in for GitHub on this machine, serving what it is given.
    pub(crate) struct Stand {
        pub(crate) source: Source,
        pub(crate) base: String,
    }

    pub(crate) fn stand(build: impl FnOnce(&str) -> HashMap<String, Vec<u8>>) -> Stand {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.server_addr());
        let pages = Arc::new(build(&base));
        std::thread::spawn(move || {
            for request in server.incoming_requests() {
                let _ = match pages.get(request.url()) {
                    Some(body) => request.respond(tiny_http::Response::from_data(body.clone())),
                    None => request.respond(tiny_http::Response::empty(404)),
                };
            }
        });
        Stand {
            source: Source {
                api: format!("{base}/api"),
                downloads: format!("{base}/dl/"),
            },
            base,
        }
    }

    pub(crate) const PLATFORM: Platform = Platform {
        tag: "test-os",
        suffix: ".bin",
    };

    /// The pages of a stand-in that has published the given versions, each
    /// with both programs and a list of checksums.
    pub(crate) fn published(base: &str, versions: &[&str]) -> HashMap<String, Vec<u8>> {
        published_with(base, versions, &PROGRAMS)
    }

    /// The same, for releases that carry the sideload helper as well.
    pub(crate) fn published_with_helper(base: &str, versions: &[&str]) -> HashMap<String, Vec<u8>> {
        published_with(base, versions, &[PROGRAMS[0], PROGRAMS[1], HELPER])
    }

    fn published_with(
        base: &str,
        versions: &[&str],
        programs: &[&str],
    ) -> HashMap<String, Vec<u8>> {
        let mut pages = HashMap::new();
        let mut all = Vec::new();
        for tag in versions {
            let mut sums = String::new();
            let mut assets = Vec::new();
            for program in programs {
                let name = PLATFORM.asset(program);
                let body = format!("{program} {tag}").into_bytes();
                sums.push_str(&format!("{}  {name}\n", sha256(&body)));
                assets.push(serde_json::json!({
                    "name": name, "browser_download_url": format!("{base}/dl/{tag}/{name}"),
                }));
                pages.insert(format!("/dl/{tag}/{name}"), body);
            }
            assets.push(serde_json::json!({
                "name": CHECKSUMS, "browser_download_url": format!("{base}/dl/{tag}/{CHECKSUMS}"),
            }));
            pages.insert(format!("/dl/{tag}/{CHECKSUMS}"), sums.into_bytes());
            let release = serde_json::json!({
                "tag_name": tag, "draft": false, "prerelease": tag.contains('-'),
                "html_url": format!("{base}/page/{tag}"), "assets": assets,
            });
            pages.insert(
                format!("/api/releases/tags/{tag}"),
                release.to_string().into_bytes(),
            );
            all.push(release);
        }
        let finals: Vec<&Value> = all.iter().filter(|r| r["prerelease"] == false).collect();
        if let Some(latest) = finals
            .iter()
            .max_by_key(|r| version(r["tag_name"].as_str().unwrap()))
        {
            pages.insert(
                "/api/releases/latest".to_string(),
                latest.to_string().into_bytes(),
            );
        }
        pages.insert(
            "/api/releases?per_page=30".to_string(),
            Value::Array(all).to_string().into_bytes(),
        );
        pages
    }

    pub(crate) fn installed(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "swiftbridge-test-update-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for program in PROGRAMS {
            fs::write(dir.join(PLATFORM.file(program)), format!("{program} old")).unwrap();
        }
        fs::write(dir.join("settings.json"), "mine").unwrap();
        dir
    }

    pub(crate) fn contents(dir: &Path) -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().to_string();
                (name, fs::read_to_string(entry.path()).unwrap())
            })
            .collect();
        found.sort();
        found
    }

    pub(crate) fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    pub(crate) const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn a_copy_is_told_whether_a_newer_version_is_out() {
        let github = stand(|base| published(base, &["v0.2.0", "v0.3.0", "v0.4.0-beta.1"]));
        let ask = |current: &str| standing_at(&github.source, &version(current), WAIT);
        assert_eq!(ask("0.2.0"), Standing::Behind(version("0.3.0")));
        assert_eq!(ask("0.3.0"), Standing::Newest);
        // A beta is only news to someone who is on one.
        assert_eq!(
            ask("0.3.1-beta.1"),
            Standing::Behind(version("0.4.0-beta.1"))
        );
        // Ahead of everything published, as a copy being worked on is.
        assert_eq!(ask("9.0.0"), Standing::Newest);

        // Nothing published yet is not something to report.
        let empty = stand(|_| HashMap::new());
        assert_eq!(
            standing_at(&empty.source, &version("0.2.0"), WAIT),
            Standing::Newest
        );

        // Nobody answers at an address that was just let go of.
        let gone = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let nowhere = Source {
            api: format!("http://{gone}/api"),
            downloads: format!("http://{gone}/dl/"),
        };
        assert_eq!(
            standing_at(&nowhere, &version("0.2.0"), WAIT),
            Standing::Unknown
        );
    }

    #[test]
    fn the_newest_final_version_is_found_and_betas_only_when_asked() {
        let github =
            stand(|base| published(base, &["v0.2.0", "v0.3.0", "v0.4.0-beta.1", "v0.2.5"]));
        let stable = newest(&github.source, false, WAIT).unwrap().unwrap();
        assert_eq!(stable.version, version("0.3.0"));
        assert_eq!(stable.page, format!("{}/page/v0.3.0", github.base));
        let beta = newest(&github.source, true, WAIT).unwrap().unwrap();
        assert_eq!(beta.version, version("0.4.0-beta.1"));

        let empty = stand(|_| HashMap::new());
        assert!(newest(&empty.source, false, WAIT).unwrap().is_none());
    }

    #[test]
    fn a_bad_helper_rolls_back_both_commands_too() {
        let github = stand(|base| published_with_helper(base, &["v0.8.0"]));
        let release = newest(&github.source, false, WAIT).unwrap().unwrap();
        let dir = installed("helper-rollback");
        let helper = dir.join(PLATFORM.file(HELPER));
        fs::write(&helper, "swiftbridge-sideload v0.7.0").unwrap();
        let before = contents(&dir);
        let error = install(&github.source, &release, &PLATFORM, &dir, |file| {
            if file == helper {
                bail!("helper version mismatch");
            }
            Ok(())
        })
        .unwrap_err();
        assert!(format!("{error:#}").contains("helper version mismatch"));
        assert_eq!(contents(&dir), before);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_update_replaces_the_programs_and_nothing_else() {
        let github = stand(|base| published(base, &["v0.3.0"]));
        let release = newest(&github.source, false, WAIT).unwrap().unwrap();
        let dir = installed("replace");

        let done = install(&github.source, &release, &PLATFORM, &dir, |_| Ok(())).unwrap();
        assert_eq!(done, ["swiftbridge.bin", "sb.bin"]);
        assert_eq!(
            contents(&dir),
            pairs(&[
                ("sb.bin", "sb v0.3.0"),
                ("settings.json", "mine"),
                ("swiftbridge.bin", "swiftbridge v0.3.0")
            ])
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn only_the_programs_that_are_installed_are_replaced() {
        let github = stand(|base| published(base, &["v0.3.0"]));
        let release = newest(&github.source, false, WAIT).unwrap().unwrap();
        let dir = installed("partial");
        fs::remove_file(dir.join("sb.bin")).unwrap();

        let done = install(&github.source, &release, &PLATFORM, &dir, |_| Ok(())).unwrap();
        assert_eq!(done, ["swiftbridge.bin"]);
        assert_eq!(
            contents(&dir),
            pairs(&[
                ("settings.json", "mine"),
                ("swiftbridge.bin", "swiftbridge v0.3.0")
            ])
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_update_brings_the_helper_along_only_where_it_is_installed() {
        let github = stand(|base| published_with_helper(base, &["v0.3.0"]));
        let release = newest(&github.source, false, WAIT).unwrap().unwrap();

        // Someone who never asked for the helper does not get it.
        let dir = installed("no-helper");
        let done = install(&github.source, &release, &PLATFORM, &dir, |_| Ok(())).unwrap();
        assert_eq!(done, ["swiftbridge.bin", "sb.bin"]);
        assert!(!dir.join("swiftbridge-sideload.bin").exists());
        let _ = fs::remove_dir_all(dir);

        // Someone who has it gets the new one, at the same version.
        let dir = installed("with-helper");
        fs::write(
            dir.join("swiftbridge-sideload.bin"),
            "swiftbridge-sideload old",
        )
        .unwrap();
        let done = install(&github.source, &release, &PLATFORM, &dir, |_| Ok(())).unwrap();
        assert_eq!(
            done,
            ["swiftbridge.bin", "sb.bin", "swiftbridge-sideload.bin"]
        );
        assert_eq!(
            contents(&dir),
            pairs(&[
                ("sb.bin", "sb v0.3.0"),
                ("settings.json", "mine"),
                ("swiftbridge-sideload.bin", "swiftbridge-sideload v0.3.0"),
                ("swiftbridge.bin", "swiftbridge v0.3.0"),
            ])
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_release_without_the_helper_still_updates_the_programs() {
        let github = stand(|base| published(base, &["v0.3.0"]));
        let release = newest(&github.source, false, WAIT).unwrap().unwrap();
        let dir = installed("helper-left");
        fs::write(
            dir.join("swiftbridge-sideload.bin"),
            "swiftbridge-sideload old",
        )
        .unwrap();

        let done = install(&github.source, &release, &PLATFORM, &dir, |_| Ok(())).unwrap();
        assert_eq!(done, ["swiftbridge.bin", "sb.bin"]);
        assert_eq!(
            fs::read_to_string(dir.join("swiftbridge-sideload.bin")).unwrap(),
            "swiftbridge-sideload old"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_tampered_helper_stops_the_whole_update() {
        let github = stand(|base| {
            let mut pages = published_with_helper(base, &["v0.3.0"]);
            pages.insert(
                format!("/dl/v0.3.0/{}", PLATFORM.asset(HELPER)),
                b"something else".to_vec(),
            );
            pages
        });
        let release = newest(&github.source, false, WAIT).unwrap().unwrap();
        let dir = installed("helper-tampered");
        fs::write(
            dir.join("swiftbridge-sideload.bin"),
            "swiftbridge-sideload old",
        )
        .unwrap();
        let before = contents(&dir);

        let err = install(&github.source, &release, &PLATFORM, &dir, |_| Ok(())).unwrap_err();
        assert!(
            err.to_string().contains("does not match its checksum"),
            "{err:#}"
        );
        assert_eq!(contents(&dir), before);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn one_version_is_found_by_its_number() {
        let github = stand(|base| published(base, &["v0.2.0", "v0.3.0", "v0.4.0-beta.1"]));
        let found = release_of(&github.source, &version("0.2.0"), WAIT)
            .unwrap()
            .unwrap();
        assert_eq!(found.version, version("0.2.0"));
        let beta = release_of(&github.source, &version("0.4.0-beta.1"), WAIT)
            .unwrap()
            .unwrap();
        assert_eq!(beta.version, version("0.4.0-beta.1"));
        assert!(release_of(&github.source, &version("0.9.0"), WAIT)
            .unwrap()
            .is_none());
    }

    #[test]
    fn a_download_that_does_not_match_its_checksum_changes_nothing() {
        let github = stand(|base| {
            let mut pages = published(base, &["v0.3.0"]);
            // The second program was tampered with after the list was made.
            pages.insert(
                format!("/dl/v0.3.0/{}", PLATFORM.asset("sb")),
                b"something else".to_vec(),
            );
            pages
        });
        let release = newest(&github.source, false, WAIT).unwrap().unwrap();
        let dir = installed("tampered");
        let before = contents(&dir);

        let err = install(&github.source, &release, &PLATFORM, &dir, |_| Ok(())).unwrap_err();
        assert!(
            err.to_string().contains("does not match its checksum"),
            "{err:#}"
        );
        assert_eq!(contents(&dir), before);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_release_without_checksums_or_pointing_elsewhere_is_refused() {
        let github = stand(|base| {
            let mut pages = published(base, &["v0.3.0"]);
            pages.remove(&format!("/dl/v0.3.0/{CHECKSUMS}"));
            pages
        });
        let release = newest(&github.source, false, WAIT).unwrap().unwrap();
        let dir = installed("unlisted");
        let before = contents(&dir);
        let err = install(&github.source, &release, &PLATFORM, &dir, |_| Ok(())).unwrap_err();
        assert!(err.to_string().contains("no list of checksums"), "{err:#}");
        assert_eq!(contents(&dir), before);

        // The same release, but trusted only for downloads from another place.
        let elsewhere = Source {
            api: github.source.api.clone(),
            downloads: "https://github.com/someone/else/releases/download/".to_string(),
        };
        let err = install(&elsewhere, &release, &PLATFORM, &dir, |_| Ok(())).unwrap_err();
        assert!(err.to_string().contains("no list of checksums"), "{err:#}");
        assert_eq!(contents(&dir), before);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_version_that_does_not_start_is_rolled_back() {
        let github = stand(|base| published(base, &["v0.3.0"]));
        let release = newest(&github.source, false, WAIT).unwrap().unwrap();
        let dir = installed("rollback");
        let before = contents(&dir);

        let err = install(&github.source, &release, &PLATFORM, &dir, |file| {
            // By now the new program is in place.
            assert_eq!(fs::read_to_string(file).unwrap(), "swiftbridge v0.3.0");
            bail!("it crashed")
        })
        .unwrap_err();
        assert!(
            format!("{err:#}").contains("the previous version was put back"),
            "{err:#}"
        );
        assert_eq!(contents(&dir), before);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn something_that_is_not_a_program_is_left_alone() {
        let github = stand(|base| published(base, &["v0.3.0"]));
        let release = newest(&github.source, false, WAIT).unwrap().unwrap();
        let dir = installed("folder");
        fs::remove_file(dir.join("sb.bin")).unwrap();
        fs::create_dir(dir.join("sb.bin")).unwrap();

        let done = install(&github.source, &release, &PLATFORM, &dir, |_| Ok(())).unwrap();
        assert_eq!(done, ["swiftbridge.bin"]);
        assert!(dir.join("sb.bin").is_dir());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn what_an_update_left_behind_is_cleared_away_at_the_next_start() {
        let dir = installed("leftovers");
        // The last one is what an update that was cut off leaves behind.
        for name in [
            "swiftbridge.bin.old-5",
            "swiftbridge.bin.new-9",
            "sb.bin.new-9",
            "swiftbridge-sideload.bin.new-9",
            "sbx.bin.old-1",
            BUSY,
        ] {
            fs::write(dir.join(name), "left").unwrap();
        }
        recover_in(&dir, ".bin");
        assert_eq!(
            contents(&dir),
            pairs(&[
                ("sb.bin", "sb old"),
                // Not one of the two programs, so not this program's to remove.
                ("sbx.bin.old-1", "left"),
                ("settings.json", "mine"),
                ("swiftbridge.bin", "swiftbridge old"),
            ])
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_program_that_went_missing_halfway_is_put_back() {
        let dir = installed("missing");
        // Cut off after the program was moved aside, before the new one was
        // moved in. Two earlier updates left their own traces too.
        fs::remove_file(dir.join("swiftbridge.bin")).unwrap();
        fs::write(dir.join("swiftbridge.bin.old-200"), "the last that worked").unwrap();
        fs::write(dir.join("swiftbridge.bin.old-30"), "an older one").unwrap();
        fs::write(dir.join("swiftbridge.bin.new-200"), "half a download").unwrap();

        recover_in(&dir, ".bin");
        assert_eq!(
            contents(&dir),
            pairs(&[
                ("sb.bin", "sb old"),
                ("settings.json", "mine"),
                ("swiftbridge.bin", "the last that worked"),
            ])
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn replacing_never_leaves_the_name_without_a_program() {
        let dir = installed("onestep");
        let swap = Swap {
            file: dir.join("swiftbridge.bin"),
            fresh: dir.join("swiftbridge.bin.new-1"),
            aside: dir.join("swiftbridge.bin.old-1"),
            done: false,
        };
        fs::write(&swap.fresh, "swiftbridge new").unwrap();
        replace(&swap).unwrap();
        assert_eq!(fs::read_to_string(&swap.file).unwrap(), "swiftbridge new");
        assert_eq!(fs::read_to_string(&swap.aside).unwrap(), "swiftbridge old");
        assert!(!swap.fresh.exists());

        // And back again, as a failed update does.
        put_back(&[Swap { done: true, ..swap }]);
        assert_eq!(
            contents(&dir),
            pairs(&[
                ("sb.bin", "sb old"),
                ("settings.json", "mine"),
                ("swiftbridge.bin", "swiftbridge old")
            ])
        );
        let _ = fs::remove_dir_all(dir);
    }

    /// The new program is started once to see that it runs, and like every
    /// start that one looks for leftovers. It must not take the old programs
    /// for leftovers: they are what a failed update goes back to.
    #[cfg(windows)]
    #[test]
    fn a_copy_that_starts_during_an_update_leaves_its_files_alone() {
        let github = stand(|base| published(base, &["v0.3.0"]));
        let release = newest(&github.source, false, WAIT).unwrap().unwrap();
        let dir = installed("meanwhile");
        let before = contents(&dir);

        let err = install(&github.source, &release, &PLATFORM, &dir, |_| {
            recover_in(&dir, ".bin");
            bail!("it crashed")
        })
        .unwrap_err();
        assert!(
            format!("{err:#}").contains("the previous version was put back"),
            "{err:#}"
        );
        assert_eq!(contents(&dir), before);

        // And two updates do not run in one folder at the same time.
        let first = Busy::take(&dir).unwrap();
        let err = install(&github.source, &release, &PLATFORM, &dir, |_| Ok(())).unwrap_err();
        assert!(
            err.to_string().contains("another update is at work"),
            "{err:#}"
        );
        drop(first);
        assert_eq!(contents(&dir), before);
        let _ = fs::remove_dir_all(dir);
    }

    /// On Windows a file that another program holds open for itself cannot be
    /// renamed, which is how replacing a program fails in practice.
    #[cfg(windows)]
    #[test]
    fn a_program_that_cannot_be_replaced_leaves_the_others_as_they_were() {
        use std::os::windows::fs::OpenOptionsExt;

        let github = stand(|base| published(base, &["v0.3.0"]));
        let release = newest(&github.source, false, WAIT).unwrap().unwrap();
        let dir = installed("held");
        let before = contents(&dir);

        // The first program is replaced, then the second one refuses.
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dir.join("sb.bin"))
            .unwrap();
        let err = install(&github.source, &release, &PLATFORM, &dir, |_| Ok(())).unwrap_err();
        drop(held);

        assert!(
            format!("{err:#}").contains("the previous version was kept"),
            "{err:#}"
        );
        assert_eq!(contents(&dir), before);
        let _ = fs::remove_dir_all(dir);
    }
}
