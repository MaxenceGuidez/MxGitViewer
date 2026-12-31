//! Keeps `assets/licenses.json` the same as what the application is made of. `UPDATE_LICENSES=1` writes it again.

use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const TARGET: &str = "x86_64-pc-windows-msvc";
/// When a library lets people choose, the first of these that it offers.
const PREFERRED: [&str; 12] = [
    "MIT", "MIT-0", "ISC", "Zlib", "BSD-2-Clause", "BSD-3-Clause", "0BSD", "CC0-1.0", "Unlicense", "Apache-2.0", "BSL-1.0",
    "MPL-2.0",
];
const MIT: &str = include_str!("licenses/MIT.txt");

struct Package {
    name: String,
    version: String,
    license: String,
    authors: String,
    url: String,
    directory: PathBuf,
}

/// Libraries that end up in the executable: neither the ones that only build it, nor the ones of other systems.
fn linked() -> Vec<Package> {
    let output: Output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version=1", "--locked", "--filter-platform", TARGET])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let packages: HashMap<String, Value> =
        list(&metadata["packages"]).into_iter().map(|package| (text(&package["id"]), package)).collect();
    let nodes: HashMap<String, Value> =
        list(&metadata["resolve"]["nodes"]).into_iter().map(|node| (text(&node["id"]), node)).collect();
    let root: String = text(&metadata["resolve"]["root"]);
    let mut seen: HashSet<String> = HashSet::from([root.clone()]);
    let mut queue: VecDeque<String> = VecDeque::from([root.clone()]);
    while let Some(id) = queue.pop_front() {
        for dependency in list(&nodes[&id]["deps"]) {
            let is_linked: bool = list(&dependency["dep_kinds"]).iter().any(|kind| kind["kind"].is_null());
            let id: String = text(&dependency["pkg"]);
            let is_macro: bool = list(&packages[&id]["targets"])
                .iter()
                .any(|target| list(&target["kind"]).iter().any(|kind| kind == "proc-macro"));
            if is_linked && !is_macro && seen.insert(id.clone()) {
                queue.push_back(id);
            }
        }
    }
    seen.remove(&root);
    let mut linked: Vec<Package> = seen
        .iter()
        .map(|id| &packages[id])
        .map(|package| {
            let (name, version): (String, String) = (text(&package["name"]), text(&package["version"]));
            let manifest: PathBuf = PathBuf::from(text(&package["manifest_path"]));
            Package {
                url: match package["repository"].as_str() {
                    Some(repository) => repository.to_owned(),
                    None => format!("https://crates.io/crates/{name}/{version}"),
                },
                license: text(&package["license"]).replace('/', " OR ").split_whitespace().collect::<Vec<_>>().join(" "),
                authors: list(&package["authors"]).iter().map(|author| without_address(&text(author))).collect::<Vec<_>>().join(", "),
                directory: manifest.parent().unwrap().to_owned(),
                name,
                version,
            }
        })
        .collect();
    linked.sort_by(|left, right| (&left.name, &left.version).cmp(&(&right.name, &right.version)));
    linked
}

fn without_address(author: &str) -> String {
    author.split('<').next().unwrap_or(author).trim().to_owned()
}

/// Licenses to follow, out of the ones that a library offers. One that comes with its text goes first.
fn chosen(license: &str, files: &[LegalFile]) -> Vec<String> {
    let has_text = |license: &str| files.iter().any(|file| file.is_own && is_text_of(license, &file.name, &file.text));
    let mut every: Vec<String> = Vec::new();
    for part in license.split(" AND ") {
        let offered: Vec<&str> = part.trim_matches(['(', ')']).split(" OR ").map(str::trim).collect();
        let mut wanted = PREFERRED.into_iter().filter(|name| offered.contains(name));
        let best: Option<&str> = wanted.clone().find(|name| has_text(name)).or_else(|| wanted.next());
        every.push(best.unwrap_or(offered[0]).to_owned());
    }
    every.dedup();
    every
}

/// How the text of a license starts, whatever its file is named.
fn is_text_of(license: &str, name: &str, text: &str) -> bool {
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    match license {
        "MIT" | "MIT-0" => text.contains("permission is hereby granted, free of charge") && !text.contains("apache license version 2.0"),
        "Apache-2.0" => text.contains("apache license") && text.contains("version 2.0"),
        "ISC" | "0BSD" => text.contains("permission to use, copy, modify, and"),
        "Zlib" => text.contains("this software is provided 'as-is'") || text.contains("this software is provided “as-is”"),
        "BSD-2-Clause" | "BSD-3-Clause" => text.contains("redistribution and use in source and binary forms"),
        "MPL-2.0" => text.contains("mozilla public license"),
        "BSL-1.0" => text.contains("boost software license"),
        "CC0-1.0" => text.contains("cc0") || text.contains("creative commons"),
        "Unlicense" => text.contains("public domain"),
        "Unicode-3.0" => text.contains("unicode license"),
        _ => name.to_lowercase().contains(&license.to_lowercase()),
    }
}

struct LegalFile {
    name: String,
    text: String,
    /// Beside the manifest, not with a C library that the package carries along.
    is_own: bool,
}

/// Files that can hold a license or a notice.
fn legal_files(directory: &Path, depth: usize) -> Vec<LegalFile> {
    const NAMES: [&str; 6] = ["license", "licence", "copying", "copyright", "notice", "unlicense"];
    const OTHERS: [&str; 6] = ["src", "tests", "benches", "examples", "fuzz", "target"];
    let Ok(entries) = std::fs::read_dir(directory) else { return Vec::new() };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    let mut files: Vec<LegalFile> = Vec::new();
    for path in paths {
        let name: String = path.file_name().unwrap().to_string_lossy().to_lowercase();
        if path.is_dir() {
            if depth < 3 && !OTHERS.contains(&name.as_str()) {
                files.extend(legal_files(&path, depth + 1));
            }
        } else if NAMES.iter().any(|start| name.starts_with(start)) && let Ok(text) = std::fs::read_to_string(&path) {
            files.push(LegalFile { name, text: tidy(&text), is_own: depth == 0 });
        }
    }
    files
}

fn tidy(text: &str) -> String {
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().map(str::trim_end).collect();
    lines.join("\n").trim_matches('\n').to_owned()
}

/// Text of a license for a package that left it out.
fn missing_text(license: &str, package: &Package, every: &[(Package, Vec<LegalFile>)]) -> String {
    let texts = |is_wanted: &dyn Fn(&Package) -> bool| -> Vec<&String> {
        every
            .iter()
            .filter(|(other, _)| is_wanted(other))
            .flat_map(|(_, files)| files)
            .filter(|file| file.is_own && is_text_of(license, &file.name, &file.text))
            .map(|file| &file.text)
            .collect()
    };
    // the libraries of a repository share their license
    let siblings: Vec<&String> = texts(&|other| other.url == package.url && other.license == package.license);
    if let Some(text) = siblings.first() { return (*text).clone(); }
    if license == "MIT" {
        let authors: &str = if package.authors.is_empty() { &package.name } else { &package.authors };
        return MIT.replace("{authors}", authors).trim().to_owned();
    }
    // the others do not name their authors
    assert!(matches!(license, "Apache-2.0" | "MPL-2.0" | "CC0-1.0" | "BSL-1.0"), "no text of {license} for {}", package.name);
    let shortest: Option<&String> = texts(&|_| true).into_iter().filter(|text| text.len() > 1_000).min_by_key(|text| text.len());
    shortest.unwrap_or_else(|| panic!("no text of {license} for {}", package.name)).clone()
}

/// Texts that go with a package: its licenses, their notices, and the ones of what it carries along.
fn texts_of(package: &Package, files: &[LegalFile], every: &[(Package, Vec<LegalFile>)]) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for license in chosen(&package.license, files) {
        let matching = |is_own: bool| {
            let is_wanted = move |file: &&LegalFile| file.is_own == is_own;
            files.iter().filter(is_wanted).filter(|file| is_text_of(&license, &file.name, &file.text)).map(|file| file.text.clone())
        };
        kept.extend(matching(true));
        if matching(true).next().is_none() {
            kept.push(missing_text(&license, package, every));
        }
        kept.extend(matching(false));
        if license == "Apache-2.0" {
            kept.extend(files.iter().filter(|file| file.name.starts_with("notice")).map(|file| file.text.clone()));
        }
    }
    let mut seen: HashSet<String> = HashSet::new();
    kept.retain(|text| seen.insert(text.clone()));
    kept
}

/// What is in the executable without being a library: name, version, license, address, text.
fn others(packages: &[(Package, Vec<LegalFile>)]) -> Vec<[String; 5]> {
    let fonts: String = tidy(include_str!("../assets/fonts/OFL.txt"));
    let is_icons = |(package, _): &&(Package, Vec<LegalFile>)| package.name == "gpui-kit-assets";
    let icons: &LegalFile = packages.iter().find(is_icons).unwrap().1.iter().find(|file| file.name.contains("lucide")).unwrap();
    let rust: String = MIT.replace("{authors}", "The Rust Project Contributors").trim().to_owned();
    [
        ["Inter", "", "OFL-1.1", "https://github.com/rsms/inter", &fonts],
        ["JetBrains Mono", "", "OFL-1.1", "https://github.com/JetBrains/JetBrainsMono", &fonts],
        ["Lucide", "", "ISC", "https://lucide.dev", &icons.text],
        ["Rust", env!("CARGO_PKG_RUST_VERSION"), "MIT OR Apache-2.0", "https://github.com/rust-lang/rust", &rust],
    ]
    .map(|other| other.map(str::to_owned))
    .into()
}

#[test]
fn licenses_are_the_ones_of_the_libraries() {
    let packages: Vec<(Package, Vec<LegalFile>)> =
        linked().into_iter().map(|package| (legal_files(&package.directory, 0), package)).map(|(files, package)| (package, files)).collect();
    let mut texts: Vec<String> = Vec::new();
    let mut place = |text: String| {
        texts.iter().position(|known| *known == text).unwrap_or_else(|| {
            texts.push(text);
            texts.len() - 1
        })
    };
    let mut libraries: Vec<Value> = others(&packages)
        .into_iter()
        .map(|[name, version, license, url, text]| json!([name, version, license, url, [place(text)]]))
        .collect();
    libraries.extend(packages.iter().map(|(package, files)| {
        let own: Vec<usize> = texts_of(package, files, &packages).into_iter().map(&mut place).collect();
        json!([package.name, package.version, package.license, package.url, own])
    }));
    libraries.sort_by_key(|library| library[0].as_str().unwrap().to_lowercase());
    let lines = |values: Vec<String>| values.join(",\n");
    let written: String = format!(
        "{{\"libraries\":[\n{}\n],\"texts\":[\n{}\n]}}\n",
        lines(libraries.iter().map(Value::to_string).collect()),
        lines(texts.iter().map(|text| Value::from(text.as_str()).to_string()).collect()),
    );
    let file: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/licenses.json");
    if std::env::var_os("UPDATE_LICENSES").is_some() {
        return std::fs::write(file, written).unwrap();
    }
    let known: String = std::fs::read_to_string(file).unwrap_or_default().replace("\r\n", "\n");
    assert!(known == written, "the libraries changed: run this test again with UPDATE_LICENSES=1");
}
