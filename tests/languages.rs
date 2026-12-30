//! Every text of the interface has its translation, with the same values in it.

use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// What comes right before a text that is translated.
static TRANSLATED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)(?:(?:\b(?:tr|later|bail!|anyhow!|NotEditable)|\btext!|\.context)\(\s*|\bensure!\([^;"]*,\s*|with_context\(\|\| (?:format!\()?|title: |\b(?:counted|many)\([^"]*,\s*|\b(?:counted|many)\([^"]*,\s*"[^"]*",\s*)$"#).unwrap()
});

/// Errors that nobody sees: on another system, or when the code itself is wrong.
static HIDDEN: LazyLock<Regex> = LazyLock::new(|| Regex::new("is piped$|only available on Windows$|^[{}a-z]*$").unwrap());

/// Texts of a source file, outside of its comments and its tests, with where they start.
fn literals(source: &str) -> Vec<(usize, String)> {
    let source: &str = source.split("#[cfg(test)]\nmod tests").next().unwrap_or_default();
    let bytes: &[u8] = source.as_bytes();
    let mut found: Vec<(usize, String)> = Vec::new();
    let mut index: usize = 0;
    while index < bytes.len() {
        let rest: &str = &source[index..];
        if rest.starts_with("//") {
            index += rest.find('\n').unwrap_or(rest.len());
        } else if let Some(raw) = rest.strip_prefix("r#\"") {
            index += 3 + raw.find("\"#").map_or(raw.len(), |end| end + 2);
        } else if let Some(raw) = rest.strip_prefix("r\"") {
            index += 2 + raw.find('"').map_or(raw.len(), |end| end + 1);
        } else if rest.starts_with("'\"'") || rest.starts_with("'\\\"'") {
            index += rest[1..].find('\'').map_or(1, |end| end + 2);
        } else if rest.starts_with('"') {
            let start: usize = index;
            index += 1;
            while bytes[index] != b'"' {
                index += if bytes[index] == b'\\' { 2 } else { 1 };
            }
            index += 1;
            found.push((start, unescape(&source[start + 1..index - 1])));
        } else {
            index += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    found
}

fn unescape(text: &str) -> String {
    static CONTINUED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\\n\s*").unwrap());
    CONTINUED.replace_all(text, "").replace("\\n", "\n").replace("\\\"", "\"").replace("\\\\", "\\")
}

fn sources(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path: PathBuf = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

fn values(text: &str) -> BTreeSet<&str> {
    static VALUE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{(\w*)[^}]*\}").unwrap());
    VALUE.captures_iter(text).map(|value| value.get(1).unwrap().as_str()).collect()
}

/// Names do not matter in the errors of the engine, which are recognized once they are written.
fn unnamed(text: &str) -> String {
    static VALUES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{[^}]*\}(?:/\{[^}]*\})*").unwrap());
    VALUES.replace_all(text, "{}").into_owned()
}

#[test]
fn every_text_is_translated() {
    let table: BTreeMap<String, String> = serde_json::from_str(include_str!("../assets/languages/french.json")).unwrap();
    let known: BTreeSet<String> = table.keys().map(|text| unnamed(text)).collect();
    let mut files: Vec<PathBuf> = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let (mut missing, mut used): (Vec<String>, BTreeSet<String>) = (Vec::new(), BTreeSet::new());
    for file in files {
        let source: String = std::fs::read_to_string(&file).unwrap().replace("\r\n", "\n");
        for (start, text) in literals(&source) {
            used.insert(unnamed(&text));
            let before: &str = &source[source.floor_char_boundary(start.saturating_sub(300))..start];
            let is_translated: bool = TRANSLATED.is_match(before) && text.chars().any(char::is_alphabetic);
            let is_known: bool = table.contains_key(&text) || text.contains('{') && known.contains(&unnamed(&text));
            if is_translated && !is_known && !HIDDEN.is_match(&text) {
                missing.push(format!("{}: {text}", file.file_name().unwrap().display()));
            }
        }
    }
    assert!(missing.is_empty(), "without a translation:\n{}", missing.join("\n"));
    let unused: Vec<&String> = table.keys().filter(|text| !used.contains(&unnamed(text))).collect();
    assert!(unused.is_empty(), "translated for nothing: {unused:#?}");
}

#[test]
fn translations_have_the_same_values() {
    let table: BTreeMap<String, String> = serde_json::from_str(include_str!("../assets/languages/french.json")).unwrap();
    for (english, french) in &table {
        assert_eq!(values(english), values(french), "{english}");
    }
}
