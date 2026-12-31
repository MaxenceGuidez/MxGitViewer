//! What the application is made of, with its licenses. `tests/licenses.rs` writes the list.

use anyhow::Result;
use serde::Deserialize;

const LIST: &str = include_str!("../assets/licenses.json");
const OWN: &str = include_str!("../LICENSE");

/// Written without the names of its fields, in this order.
#[derive(Deserialize)]
pub struct Library {
    pub name: String,
    pub version: String,
    pub license: String,
    pub url: String,
    /// Where they are in the list.
    texts: Vec<usize>,
}

#[derive(Deserialize)]
pub struct Licenses {
    /// The application itself, then the others by name.
    pub libraries: Vec<Library>,
    texts: Vec<String>,
}

impl Licenses {
    pub fn read() -> Result<Self> {
        let mut licenses: Self = serde_json::from_str(LIST)?;
        let own: Library = Library {
            name: "MxGitViewer".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            license: env!("CARGO_PKG_LICENSE").into(),
            url: env!("CARGO_PKG_REPOSITORY").into(),
            texts: vec![licenses.texts.len()],
        };
        licenses.libraries.insert(0, own);
        licenses.texts.push(OWN.trim().replace("\r\n", "\n"));
        Ok(licenses)
    }

    pub fn text(&self, library: &Library) -> String {
        let texts: Vec<&str> = library.texts.iter().filter_map(|index| Some(self.texts.get(*index)?.as_str())).collect();
        texts.join("\n\n\n")
    }
}

impl Library {
    /// Whether a search in lowercase finds it.
    pub fn matches(&self, query: &str) -> bool {
        let words: String = format!("{} {}", self.name, self.license).to_lowercase();
        query.split_whitespace().all(|word| words.contains(word))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_library_has_its_text() {
        let licenses: Licenses = Licenses::read().unwrap();
        assert_eq!(licenses.libraries[0].name, "MxGitViewer");
        assert!(licenses.libraries.iter().all(|library| licenses.text(library).len() > 200));
        assert!(licenses.libraries.iter().any(|library| library.matches("jetbrains ofl")));
    }
}
