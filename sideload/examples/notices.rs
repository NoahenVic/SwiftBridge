//! Writes NOTICES.md: the licences of everything the helper is built from.
//!
//!   cargo run --example notices
//!
//! Run it again whenever Cargo.lock changes; a test fails until it has been.
//! The file is built into the program, which shows it with `licenses`, so
//! the notices its libraries ask for go wherever the program goes.
//!
//! What is listed is what ends up inside the Windows program: the libraries
//! it depends on for that system, and theirs, and so on. Libraries that only
//! help with building (build scripts, macros) leave nothing in the program
//! and are left out.
//!
//! Most of the libraries come with the same few texts, so each text is
//! printed once:
//!
//! - Copies that differ only in their spacing are one text.
//! - Copies that differ only in their copyright lines are one text too. It
//!   is printed with a mark where those lines stood, and every copy's lines
//!   are listed with the libraries that carry them, so none is lost.
//! - A copy of the Apache License 2.0 is checked against the text Apache
//!   publishes (`licenses/Apache-2.0.txt`). When it says the same, that text
//!   is printed for it.
//! - Anything that differs in another way is printed as it came.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The system the helper is published for.
const TARGET: &str = "x86_64-pc-windows-msvc";
/// The one library under the LGPL, which asks for more than a notice.
const LGPL_LIBRARY: &str = "apple-codesign-quick";
/// Where the helper's own source is.
const REPOSITORY: &str = "https://github.com/NoahenVic/SwiftBridge";
/// Where every library is expected to come from.
const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";
/// Where a library may be used under one licence or another, the program
/// takes it under the first of these that is offered.
const PREFERRED: [&str; 2] = ["MIT", "Apache-2.0"];
/// What is printed in a shared text where each copy has its copyright lines.
const MARK: &str = "[Each library's own copyright lines stood here. They are listed above.]";
/// How wide the lists of libraries are.
const WIDTH: usize = 78;

/// One library that is in the program.
struct Library {
    name: String,
    version: String,
    /// The licence its Cargo.toml names, spelled one way.
    licence: String,
    source: String,
    folder: PathBuf,
    /// A licence file its Cargo.toml names, when it names one.
    named_file: Option<String>,
}

impl Library {
    fn label(&self) -> String {
        format!("{} {}", self.name, self.version)
    }
}

/// One licence text as it is printed, and the libraries it came with.
struct Text {
    /// What the text is, when that is known for certain.
    name: Option<&'static str>,
    body: String,
    /// The libraries, under the copyright lines their copy has in the
    /// marked place. Under no lines at all: the libraries whose copy has
    /// none there, or all of them when the text is printed as it came.
    with: BTreeMap<Vec<String>, BTreeSet<String>>,
    /// The file it was in, when it came with one library only.
    file: Option<String>,
}

impl Text {
    fn libraries(&self) -> BTreeSet<&String> {
        self.with.values().flatten().collect()
    }
}

/// One library's copy of a text.
struct Copy {
    library: String,
    file: String,
    text: String,
    /// The text with a mark in place of each run of copyright lines.
    marked: String,
    /// Those lines, without the ones that are only a form to fill in.
    lines: Vec<String>,
}

fn main() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let libraries = libraries(here);
    let read = |file: &str| {
        fs::read_to_string(here.join(file))
            .unwrap_or_else(|_| panic!("{file} is in the sideload folder"))
            .replace("\r\n", "\n")
    };
    let lock = read("Cargo.lock");
    let lgpl_text = read("licenses/LGPL-2.1.txt");
    let apache_text = read("licenses/Apache-2.0.txt");
    let lgpl = libraries
        .iter()
        .find(|library| library.name == LGPL_LIBRARY)
        .unwrap_or_else(|| {
            panic!("{LGPL_LIBRARY} is no longer among the dependencies: rewrite this part")
        });
    for library in &libraries {
        let free_of_conditions = !library.licence.contains("GPL") || library.name == LGPL_LIBRARY;
        assert!(
            free_of_conditions,
            "{} is under {}: say in NOTICES.md what that asks for",
            library.label(),
            library.licence
        );
    }

    let (texts, without) = texts(&libraries, &apache_text);
    // Which texts each library came with, by their numbers.
    let mut numbers: HashMap<&String, Vec<usize>> = HashMap::new();
    for (index, text) in texts.iter().enumerate() {
        for library in text.libraries() {
            numbers.entry(library).or_default().push(index + 1);
        }
    }

    let mut out = String::new();
    out.push_str(&format!(
        "# Licences of what swiftbridge-sideload is built from\n\
         \n\
         swiftbridge-sideload's own source is under the MIT licence, like the rest of\n\
         SwiftBridge ({REPOSITORY}/blob/main/LICENSE). The program as it is\n\
         built and published is also made from the {} libraries listed here, each\n\
         under its own licence.\n\
         \n\
         This file is written by `cargo run --example notices` and is not edited by\n\
         hand. It lists what cargo names for the program built for\n\
         {TARGET}. That errs on the side of too many: a library that is\n\
         an optional part of another, and not switched on in this build, is listed\n\
         all the same.\n\
         \n\
         Cargo.lock sha256: {}\n\
         \n",
        libraries.len(),
        hex(&Sha256::digest(lock.as_bytes()))
    ));

    out.push_str(&format!(
        "## A library under the LGPL: {name}\n\
         \n\
         {name} {version} ({source}) does the code signing. It is under the GNU\n\
         Lesser General Public License, version 2.1 or later, and it is built into\n\
         swiftbridge-sideload. The library and its use are covered by that licence,\n\
         whose text closes this section. No other library in the program is under a\n\
         licence of that kind.\n\
         \n\
         What the licence gives you, and where to find it:\n\
         \n\
         - The library's source. It is used as published, with no changes:\n\
           https://crates.io/crates/{name}/{version}. The same archive is among the files\n\
           of each SwiftBridge release that has this program, as\n\
           `{name}-{version}-source.tar.gz`.\n\
         - This program's source, so that you can build it again with a copy of the\n\
           library that you changed: the `sideload` folder of {REPOSITORY},\n\
           at the tag of the version you have (the \"Source code\" archives of the same\n\
           release hold it too). Unpack the library next to that folder, change it, add\n\
           these two lines to `sideload/Cargo.toml`, and run `cargo build --release` in\n\
           the `sideload` folder:\n\
         \n\
         ```toml\n\
         [patch.crates-io]\n\
         {name} = {{ path = \"../{name}-{version}\" }}\n\
         ```\n\
         \n\
         - You may change this program for your own use, and take it apart to debug\n\
           such changes. Its own source is under the MIT licence, which allows that\n\
           and more.\n\
         \n\
         ````text\n\
         {text}\n\
         ````\n\
         \n",
        name = lgpl.name,
        version = lgpl.version,
        source = lgpl.source,
        text = lgpl_text.trim_end(),
    ));

    out.push_str(&format!(
        "## The libraries, by licence\n\
         \n\
         All {} come from crates.io as published: `name version` is at\n\
         https://crates.io/crates/name/version, which leads to its source. The\n\
         numbers in brackets are the texts further down that the library came with.\n\
         Where a library may be used under one licence or another, the heading says\n\
         which one this program takes it under: {} where that is offered, and\n\
         otherwise {}. The texts of the other licences are kept all the same.\n",
        libraries.len(),
        PREFERRED[0],
        PREFERRED[1..].join(", then "),
    ));
    let mut by_licence: BTreeMap<&str, Vec<&Library>> = BTreeMap::new();
    for library in &libraries {
        by_licence
            .entry(&library.licence)
            .or_default()
            .push(library);
    }
    // The licence most libraries are under first.
    let mut by_licence: Vec<(&str, Vec<&Library>)> = by_licence.into_iter().collect();
    by_licence.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(b.0)));
    for (licence, under) in &by_licence {
        let taken = taken(licence);
        let choice = if taken == *licence {
            String::new()
        } else {
            format!(", taken under {taken}")
        };
        let count = if under.len() == 1 {
            "1 library".to_string()
        } else {
            format!("{} libraries", under.len())
        };
        let names: Vec<String> = under
            .iter()
            .map(|library| match numbers.get(&library.label()) {
                Some(numbers) => {
                    let numbers: Vec<String> = numbers.iter().map(usize::to_string).collect();
                    format!("{} [{}]", library.label(), numbers.join(", "))
                }
                None => library.label(),
            })
            .collect();
        out.push_str(&format!(
            "\n### {licence}{choice} ({count})\n\n{}\n",
            wrapped(&names, "")
        ));
    }

    out.push_str(
        "\n## The licence texts\n\
         \n\
         Each text is printed once, under the libraries it came with. Many libraries\n\
         come with the same text and differ only in their copyright lines. Such a\n\
         text is printed with a mark where those lines stood, and above it every\n\
         library is listed with the lines of its own copy. A text that differs in\n\
         any other way than its spacing is printed apart, as it came.\n",
    );
    for (index, text) in texts.iter().enumerate() {
        let number = index + 1;
        let all = text.libraries();
        let heading = match (text.name, &text.file) {
            (Some(name), _) => format!("Text {number}: {name}"),
            (None, Some(file)) if all.len() == 1 => {
                format!(
                    "Text {number}: `{file}` of {}",
                    all.iter().next().expect("one library")
                )
            }
            _ => format!("Text {number}"),
        };
        out.push_str(&format!("\n### {heading}\n\n"));
        let plain = text.with.get(&Vec::new());
        // The libraries whose copy has copyright lines of its own.
        for (lines, libraries) in text.with.iter().filter(|(lines, _)| !lines.is_empty()) {
            out.push_str(&format!("- {}\n", wrapped(&owned(libraries), "  ")));
            for line in lines {
                out.push_str(&format!("  - {line}\n"));
            }
        }
        if let Some(libraries) = plain {
            if text.with.len() > 1 {
                out.push_str(&format!(
                    "- {}\n  - no copyright line of their own in that place\n",
                    wrapped(&owned(libraries), "  ")
                ));
            } else if all.len() > 1 {
                out.push_str(&format!("Came with {}.\n", wrapped(&owned(libraries), "")));
            }
        }
        if all.len() > 1 {
            out.push('\n');
        }
        out.push_str(&format!(
            "````text\n{}\n````\n",
            text.body.trim_matches('\n').trim_end()
        ));
    }
    if !without.is_empty() {
        out.push_str(
            "\n## Libraries that came without a licence text\n\n\
             These carry no licence file of their own. Each is under the licence it is\n\
             listed under above, whose usual text is among the texts here.\n\n",
        );
        for library in without {
            out.push_str(&format!("- {} ({})\n", library.label(), library.licence));
        }
    }

    // Nothing may fall out on the way: every library is in the list by its
    // name and version, and every copyright line found is in the file.
    for library in &libraries {
        let label = library.label();
        // In the list by licence a name is followed by its texts' numbers,
        // or by a comma or the end of the line when it came with none.
        let listed = [" [", ",", "\n"]
            .iter()
            .any(|end| out.contains(&format!("{label}{end}")));
        assert!(listed, "{label} is missing from NOTICES.md");
        for (_, text) in licence_files(library) {
            for line in text
                .lines()
                .filter(|line| is_copyright(line) && !is_form(line))
            {
                assert!(
                    out.contains(line.trim()),
                    "a copyright line of {label} is missing: {line}"
                );
            }
        }
    }

    let file = here.join("NOTICES.md");
    fs::write(&file, &out).expect("NOTICES.md can be written");
    println!(
        "Wrote {}: {} libraries, {} licence texts, {} bytes.",
        file.display(),
        libraries.len(),
        texts.len(),
        out.len()
    );
}

/// The texts to print, the ones most libraries came with first, and the
/// libraries that came with none.
fn texts<'a>(libraries: &'a [Library], apache_text: &str) -> (Vec<Text>, Vec<&'a Library>) {
    let apache_words = words(apache_text);
    let mut apache = Text {
        name: Some("the Apache License, version 2.0, as Apache publishes it"),
        body: apache_text.to_string(),
        with: BTreeMap::new(),
        file: None,
    };
    // The other copies, by what they say once spacing and copyright lines
    // are set aside.
    let mut alike: BTreeMap<String, Vec<Copy>> = BTreeMap::new();
    let mut without = Vec::new();
    for library in libraries {
        let files = licence_files(library);
        // The LGPL library came without its licence's text too; that text
        // is in the section about it.
        if files.is_empty() && library.name != LGPL_LIBRARY {
            without.push(library);
        }
        for (file, text) in files {
            let (marked, lines) = set_aside(&text);
            if is_apache(&text, &apache_words) {
                apache
                    .with
                    .entry(lines)
                    .or_default()
                    .insert(library.label());
            } else {
                alike.entry(spaced_evenly(&marked)).or_default().push(Copy {
                    library: library.label(),
                    file,
                    text,
                    marked,
                    lines,
                });
            }
        }
    }

    let mut texts: Vec<Text> = Vec::new();
    if !apache.with.is_empty() {
        texts.push(apache);
    }
    for copies in alike.into_values() {
        let first = &copies[0];
        let same_throughout = copies
            .iter()
            .all(|copy| spaced_evenly(&copy.text) == spaced_evenly(&first.text));
        let mut with: BTreeMap<Vec<String>, BTreeSet<String>> = BTreeMap::new();
        for copy in &copies {
            // A text that is the same in every copy is printed as it came,
            // copyright lines and all, so there is nothing to list apart.
            let lines = if same_throughout {
                Vec::new()
            } else {
                copy.lines.clone()
            };
            with.entry(lines).or_default().insert(copy.library.clone());
        }
        texts.push(Text {
            name: None,
            body: if same_throughout {
                first.text.clone()
            } else {
                first.marked.clone()
            },
            with,
            file: Some(first.file.clone()),
        });
    }
    texts.sort_by(|a, b| {
        let (a, b) = (a.libraries(), b.libraries());
        b.len().cmp(&a.len()).then_with(|| a.cmp(&b))
    });
    (texts, without)
}

/// Whether a line states a copyright: "Copyright (c) 2019 Someone",
/// "(c) 2024 Someone", "Copyright 2016 Someone". A sentence that merely
/// begins with the word is not one.
fn is_copyright(line: &str) -> bool {
    let line = line
        .trim_start_matches(|c: char| !c.is_alphanumeric() && c != '(' && c != '©')
        .to_lowercase();
    let dated = |rest: &str| rest.trim_start().starts_with(|c: char| c.is_ascii_digit());
    match line.strip_prefix("copyright") {
        Some(rest) => {
            let rest = rest.trim_start();
            rest.starts_with("(c)") || rest.starts_with(['©', '[', '{', '<']) || dated(rest)
        }
        None => line.starts_with('©') || line.strip_prefix("(c)").is_some_and(dated),
    }
}

/// Whether a copyright line is only a form to fill in, as in the appendix
/// of the Apache License: "Copyright [yyyy] [name of copyright owner]".
fn is_form(line: &str) -> bool {
    let line = line.to_lowercase();
    [
        "yyyy",
        "<year>",
        "[year]",
        "name of copyright owner",
        "copyright holder",
    ]
    .iter()
    .any(|blank| line.contains(blank))
}

/// A text with one mark in place of each run of copyright lines, and those
/// lines without the forms among them. "All rights reserved." right under a
/// copyright line belongs to it.
fn set_aside(text: &str) -> (String, Vec<String>) {
    let mut marked = String::new();
    let mut lines = Vec::new();
    let mut in_a_run = false;
    for line in text.lines() {
        let reserved = line
            .trim()
            .trim_end_matches('.')
            .eq_ignore_ascii_case("all rights reserved");
        if is_copyright(line) || (in_a_run && reserved) {
            if !in_a_run {
                marked.push_str(MARK);
                marked.push('\n');
            }
            if !is_form(line) {
                lines.push(line.trim().to_string());
            }
            in_a_run = true;
        } else {
            marked.push_str(line);
            marked.push('\n');
            in_a_run = false;
        }
    }
    (marked, lines)
}

/// A text with every run of spaces and line ends made one space, for telling
/// whether two copies say the same.
fn spaced_evenly(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The words of a copy of the Apache License, for comparing it with the
/// published text. Left out of the comparison is only what Apache's own
/// copies vary in: the copyright line of the appendix, `http` or `https` and
/// the page in the licence's address, and which brackets the appendix shows.
fn words(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| !is_copyright(line))
        .flat_map(str::split_whitespace)
        .map(|word| {
            if word.contains("://www.apache.org/licenses/") {
                "apache.org/licenses".to_string()
            } else {
                word.replace('{', "[").replace('}', "]")
            }
        })
        .collect()
}

/// Whether a copy is the Apache License 2.0 as published: the same words
/// from the title to "END OF TERMS AND CONDITIONS", and after that nothing
/// but the published appendix, or the start of it, or nothing.
fn is_apache(text: &str, published: &[String]) -> bool {
    const END: [&str; 5] = ["END", "OF", "TERMS", "AND", "CONDITIONS"];
    let terms = published
        .windows(END.len())
        .position(|window| window == END)
        .expect("licenses/Apache-2.0.txt is the Apache License")
        + END.len();
    let copy = words(text);
    copy.len() >= terms && copy.len() <= published.len() && copy[..] == published[..copy.len()]
}

/// A licence as Cargo.toml gives it, spelled one way: `MIT/Apache-2.0` and
/// `Apache-2.0 OR MIT` are the same choice.
fn tidy(licence: &str) -> String {
    let licence = licence.replace('/', " OR ");
    let licence = spaced_evenly(&licence);
    if licence.contains('(') || licence.contains(" AND ") || licence.contains(" WITH ") {
        return licence;
    }
    let choices: BTreeSet<&str> = licence.split(" OR ").map(str::trim).collect();
    choices.into_iter().collect::<Vec<_>>().join(" OR ")
}

/// The licence the program takes a library under, where its own offers a
/// choice.
fn taken(licence: &str) -> String {
    licence
        .split(" AND ")
        .map(|part| {
            let part = part.trim();
            let part = part
                .strip_prefix('(')
                .and_then(|part| part.strip_suffix(')'))
                .unwrap_or(part);
            assert!(
                !part.contains(['(', ')']),
                "say by hand which licence of `{licence}` is taken"
            );
            let choices: Vec<&str> = part.split(" OR ").map(str::trim).collect();
            match choices[..] {
                [only] => only.to_string(),
                _ => PREFERRED
                    .iter()
                    .find(|preferred| choices.contains(preferred))
                    .unwrap_or_else(|| {
                        panic!("`{licence}` offers none of {PREFERRED:?}: add the one to take")
                    })
                    .to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn owned(libraries: &BTreeSet<String>) -> Vec<String> {
    libraries.iter().cloned().collect()
}

/// A list with commas between its items, broken into lines of no more than
/// `WIDTH`, each after the first starting with `indent`.
fn wrapped(items: &[String], indent: &str) -> String {
    let mut out = String::new();
    let mut width = indent.len();
    for (index, item) in items.iter().enumerate() {
        let item = if index + 1 < items.len() {
            format!("{item},")
        } else {
            item.clone()
        };
        if index > 0 {
            if width + 1 + item.len() > WIDTH {
                out.push('\n');
                out.push_str(indent);
                width = indent.len();
            } else {
                out.push(' ');
                width += 1;
            }
        }
        out.push_str(&item);
        width += item.len();
    }
    out
}

/// The libraries that end up in the program, by name and version.
fn libraries(here: &Path) -> Vec<Library> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let answer = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--filter-platform",
            TARGET,
        ])
        .current_dir(here)
        .output()
        .expect("cargo can be run");
    assert!(
        answer.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&answer.stderr)
    );
    let metadata: Value =
        serde_json::from_slice(&answer.stdout).expect("cargo metadata answers in JSON");

    let packages: HashMap<&str, &Value> = metadata["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .map(|package| (package["id"].as_str().expect("id"), package))
        .collect();
    let nodes: HashMap<&str, &Value> = metadata["resolve"]["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .map(|node| (node["id"].as_str().expect("id"), node))
        .collect();
    let is_macro = |id: &str| {
        packages[id]["targets"].as_array().is_some_and(|targets| {
            targets
                .iter()
                .any(|target| target["kind"].to_string().contains("proc-macro"))
        })
    };

    let root = metadata["resolve"]["root"].as_str().expect("root");
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut waiting = vec![root];
    while let Some(id) = waiting.pop() {
        for dependency in nodes[id]["deps"].as_array().into_iter().flatten() {
            // Only what the code itself uses: a kind of `null`, not "build"
            // and not "dev".
            let used = dependency["dep_kinds"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|kind| kind["kind"].is_null()));
            let dependency = dependency["pkg"].as_str().expect("pkg");
            if used && !is_macro(dependency) && seen.insert(dependency) {
                waiting.push(dependency);
            }
        }
    }

    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let mut found: Vec<Library> = seen
        .into_iter()
        .map(|id| {
            let package = packages[id];
            let name = text(&package["name"]);
            let version = text(&package["version"]);
            let repository = text(&package["repository"]);
            // The file says once where all of them are; that has to be true.
            assert_eq!(
                text(&package["source"]),
                CRATES_IO,
                "{name} {version} does not come from crates.io: say in NOTICES.md where it is from"
            );
            Library {
                source: if repository.is_empty() {
                    format!("https://crates.io/crates/{name}/{version}")
                } else {
                    repository
                },
                licence: match text(&package["license"]) {
                    none if none.is_empty() => "see its licence file".to_string(),
                    licence => tidy(&licence),
                },
                folder: Path::new(package["manifest_path"].as_str().expect("manifest_path"))
                    .parent()
                    .expect("a manifest is in a folder")
                    .to_path_buf(),
                named_file: package["license_file"].as_str().map(str::to_string),
                name,
                version,
            }
        })
        .collect();
    found.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    found
}

/// The licence texts a library came with and the files they were in, in the
/// order of the file names.
fn licence_files(library: &Library) -> Vec<(String, String)> {
    const STARTS: [&str; 6] = [
        "LICENSE",
        "LICENCE",
        "COPYING",
        "NOTICE",
        "UNLICENSE",
        "COPYRIGHT",
    ];
    let mut files: BTreeSet<PathBuf> = fs::read_dir(&library.folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_uppercase();
            STARTS.iter().any(|start| name.starts_with(start))
        })
        .map(|entry| entry.path())
        .collect();
    if let Some(named) = &library.named_file {
        files.insert(library.folder.join(named));
    }
    files
        .into_iter()
        .filter_map(|file| {
            let name = file.file_name()?.to_string_lossy().into_owned();
            let text = String::from_utf8_lossy(&fs::read(file).ok()?).replace("\r\n", "\n");
            (!text.trim().is_empty()).then_some((name, text))
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
