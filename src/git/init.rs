use super::command;
use anyhow::{Context as _, Result};
use std::io::Write as _;
use std::path::Path;

/// What to do when a folder becomes a repository.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub branch: String,
    /// Content of the `.gitignore` to add.
    pub ignored: Option<String>,
    /// Address of the remote to add, as `origin`.
    pub remote: Option<String>,
    /// Message of a first commit with every file.
    pub message: Option<String>,
}

/// Looks for a repository in a folder and in the ones above it.
pub fn is_in_repository(folder: &Path) -> bool {
    folder.ancestors().any(|folder| folder.join(".git").exists())
}

/// Turns a folder into a repository.
pub fn create(folder: &Path, options: &Options) -> Result<()> {
    let head: String = format!("refs/heads/{}", options.branch);
    // before anything is written
    command::read(folder, &["check-ref-format", &head])
        .with_context(|| format!("\"{}\" is not a valid branch name", options.branch))?;
    command::run(folder, &["init", "--quiet"])?;
    set_up(folder, &head, options).context("The repository was created, but not everything could be done")
}

fn set_up(folder: &Path, head: &str, options: &Options) -> Result<()> {
    command::run(folder, &["symbolic-ref", "HEAD", head])?;
    if let Some(ignored) = &options.ignored {
        // never over a file that is there
        let mut file: std::fs::File = std::fs::File::create_new(folder.join(".gitignore")).context("Cannot create .gitignore")?;
        file.write_all(ignored.as_bytes())?;
    }
    if let Some(remote) = &options.remote {
        command::run(folder, &["remote", "add", "--", "origin", remote])?;
    }
    if let Some(message) = &options.message {
        command::run(folder, &["add", "--all"])?;
        command::run(folder, &["commit", "--quiet", "--message", message])?;
    }
    Ok(())
}

/// Name that Git gives to the first branch of a repository.
pub fn default_branch(folder: &Path) -> String {
    command::read(folder, &["config", "--get", "init.defaultBranch"])
        .map(|name| String::from_utf8_lossy(&name).trim().to_owned())
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "main".to_owned())
}

struct Kind {
    name: &'static str,
    /// Files and folders that give it away, any of them. `*` starts an extension.
    markers: &'static [&'static str],
    ignored: &'static [&'static str],
}

const KINDS: &[Kind] = &[
    Kind {
        name: "Unity",
        markers: &["ProjectSettings"],
        ignored: &[
            "/[Ll]ibrary/", "/[Tt]emp/", "/[Oo]bj/", "/[Bb]uild/", "/[Bb]uilds/", "/[Ll]ogs/", "/[Uu]ser[Ss]ettings/",
            "/[Mm]emoryCaptures/", "/[Rr]ecordings/", "*.csproj", "*.sln", "*.slnx", "*.pidb", "*.unityproj", "*.apk", "*.aab",
        ],
    },
    Kind { name: "Node.js", markers: &["package.json"], ignored: &["node_modules/", "npm-debug.log*", "yarn-error.log*", ".env", ".env.local"] },
    Kind { name: "Rust", markers: &["Cargo.toml"], ignored: &["/target/"] },
    Kind {
        name: "Python",
        markers: &["pyproject.toml", "requirements.txt", "setup.py", "Pipfile", "*.py"],
        ignored: &["__pycache__/", "*.py[cod]", ".venv/", "venv/", "*.egg-info/", ".env"],
    },
    Kind { name: ".NET", markers: &["*.sln", "*.slnx", "*.csproj"], ignored: &["[Bb]in/", "[Oo]bj/", ".vs/", "*.user"] },
    Kind { name: "Java", markers: &["pom.xml", "build.gradle", "build.gradle.kts"], ignored: &["/build/", "/target/", ".gradle/", "*.class"] },
    Kind { name: "PHP", markers: &["composer.json"], ignored: &["/vendor/", ".env"] },
    Kind { name: "JetBrains IDEs", markers: &[".idea"], ignored: &[".idea/"] },
    Kind { name: "Visual Studio Code", markers: &[".vscode"], ignored: &[".vscode/"] },
];

const SYSTEM_FILES: &[&str] = &["Thumbs.db", "desktop.ini", ".DS_Store"];

/// A `.gitignore` made for what a folder holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    /// What was recognized.
    pub kinds: Vec<&'static str>,
    pub content: String,
}

/// None when the folder already has a `.gitignore`.
pub fn suggest_ignored(folder: &Path) -> Option<Suggestion> {
    let names: Vec<String> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    if names.iter().any(|name| name == ".gitignore") { return None; }
    Some(suggest(&names))
}

fn suggest(names: &[String]) -> Suggestion {
    let is_there = |marker: &&str| {
        names.iter().any(|name| match marker.strip_prefix('*') {
            Some(extension) => name.ends_with(extension),
            None => name == marker,
        })
    };
    let mut found: Vec<&Kind> = KINDS.iter().filter(|kind| kind.markers.iter().any(|marker| is_there(marker))).collect();
    // Unity makes the files that .NET is recognized by
    if found.iter().any(|kind| kind.name == "Unity") {
        found.retain(|kind| kind.name != ".NET");
    }
    let mut content: String = String::new();
    let mut known: Vec<&str> = Vec::new();
    let system: (&str, &[&str]) = ("System", SYSTEM_FILES);
    for (name, ignored) in found.iter().map(|kind| (kind.name, kind.ignored)).chain([system]) {
        let new: Vec<&str> = ignored.iter().copied().filter(|line| !known.contains(line)).collect();
        if !content.is_empty() {
            content.push('\n');
        }
        content.push_str(&format!("# {name}\n{}\n", new.join("\n")));
        known.extend(new);
    }
    Suggestion { kinds: found.iter().map(|kind| kind.name).collect(), content }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignored_files_depend_on_what_the_folder_holds() {
        let suggest = |names: &[&str]| suggest(&names.iter().map(|name| (*name).to_owned()).collect::<Vec<String>>());
        assert_eq!(suggest(&["notes.txt"]).content, "# System\nThumbs.db\ndesktop.ini\n.DS_Store\n");
        assert_eq!(suggest(&["Assets", "ProjectSettings", "Game.sln", ".idea"]).kinds, ["Unity", "JetBrains IDEs"]);
        let both: Suggestion = suggest(&["package.json", "main.py"]);
        assert_eq!(both.kinds, ["Node.js", "Python"]);
        assert_eq!(both.content.matches(".env\n").count(), 1);
    }

    #[test]
    fn a_folder_becomes_a_repository() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        std::fs::write(folder.path().join("a.txt"), "text")?;
        let wrong: Options = Options { branch: "not valid".into(), ..Options::default() };
        assert!(create(folder.path(), &wrong).is_err());
        assert!(!folder.path().join(".git").exists());
        let options: Options = Options {
            branch: "trunk".into(),
            ignored: Some("*.log\n".into()),
            remote: Some("https://example.com/a.git".into()),
            message: None,
        };
        create(folder.path(), &options)?;
        let read = |args: &[&str]| command::read(folder.path(), args).map(|output| String::from_utf8_lossy(&output).trim().to_owned());
        assert_eq!(read(&["symbolic-ref", "HEAD"])?, "refs/heads/trunk");
        assert_eq!(read(&["remote", "get-url", "origin"])?, "https://example.com/a.git");
        assert_eq!(std::fs::read_to_string(folder.path().join(".gitignore"))?, "*.log\n");
        assert!(is_in_repository(&folder.path().join("below")));
        Ok(())
    }
}
