use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::fmt;
use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

const FEED: &str = "https://api.github.com/repos/git-for-windows/git/releases?per_page=100";
/// About six years of versions, more when the installed one is older.
const MIN_PAGES: usize = 2;
const MAX_PAGES: usize = 4;
const DOWNLOADS: &str = "https://github.com/git-for-windows/git/releases/download/";
const CACHE_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// `2.56.1.windows.2` is stored as `[2, 56, 1, 2]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Version([u32; 4]);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text: &str = text.trim().trim_start_matches("git version ").trim_start_matches('v');
        let text: &str = text.split_whitespace().next()?;
        let mut numbers: [u32; 4] = [0; 4];
        let parts = text.split('.').filter_map(|part| part.parse::<u32>().ok());
        numbers.iter_mut().zip(parts).for_each(|(number, part)| *number = part);
        (numbers[0] > 0).then_some(Self(numbers))
    }

    pub fn installed() -> Option<Self> {
        let output: Output = hidden("git").arg("--version").output().ok()?;
        Self::parse(&String::from_utf8_lossy(&output.stdout))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch, build] = self.0;
        write!(formatter, "{major}.{minor}.{patch}")?;
        if build > 1 { write!(formatter, " ({build})") } else { Ok(()) }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installer {
    pub url: String,
    pub size: u64,
    sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    /// `2026-11-30`
    pub date: String,
    pub page: String,
    pub notes: String,
    pub installer: Option<Installer>,
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    html_url: String,
    prerelease: bool,
    published_at: Option<String>,
    body: Option<String>,
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

/// Stable releases of Git for Windows, latest first, down to the installed one. Asks the network at most once a day unless forced.
pub fn read(cache: &Path, installed: Option<Version>, is_forced: bool) -> Result<Vec<Release>> {
    let is_fresh: bool = std::fs::metadata(cache)
        .and_then(|metadata| metadata.modified())
        .is_ok_and(|time| time.elapsed().is_ok_and(|age| age < CACHE_AGE));
    let cached = || -> Result<Vec<Release>> { Ok(serde_json::from_slice(&std::fs::read(cache)?)?) };
    if is_fresh && !is_forced && let Ok(releases) = cached() { return Ok(releases); }
    let releases: Vec<Release> = match fetch(installed) {
        Ok(releases) => releases,
        Err(error) if is_forced => return Err(error),
        Err(error) => return cached().map_err(|_| error),
    };
    crate::changelists::write_atomically(cache, &serde_json::to_vec(&releases)?)?;
    Ok(releases)
}

fn fetch(installed: Option<Version>) -> Result<Vec<Release>> {
    let mut releases: Vec<Release> = Vec::new();
    for page in 1..=MAX_PAGES {
        let feed: Vec<u8> = curl(&["--max-time", "30", "--compressed", &format!("{FEED}&page={page}")])?;
        let older: Vec<Release> = parse(&feed)?;
        if older.is_empty() { break; }
        releases.extend(older);
        let is_covered: bool =
            installed.is_none_or(|installed| releases.iter().any(|release| release.version <= installed));
        if page >= MIN_PAGES && is_covered { break; }
    }
    releases.sort_by_key(|release| std::cmp::Reverse(release.version));
    Ok(releases)
}

fn parse(feed: &[u8]) -> Result<Vec<Release>> {
    let suffix: &str = if cfg!(target_arch = "aarch64") { "-arm64.exe" } else { "-64-bit.exe" };
    let mut releases: Vec<Release> = serde_json::from_slice::<Vec<RawRelease>>(feed)?
        .into_iter()
        .filter(|release| !release.prerelease)
        .filter_map(|release| {
            let installer: Option<Installer> = release
                .assets
                .into_iter()
                .find(|asset| asset.name.starts_with("Git-") && asset.name.ends_with(suffix))
                .filter(|asset| asset.browser_download_url.starts_with(DOWNLOADS))
                .and_then(|asset| {
                    let sha256: String = asset.digest?.strip_prefix("sha256:")?.to_lowercase();
                    Some(Installer { url: asset.browser_download_url, size: asset.size, sha256 })
                });
            Some(Release {
                version: Version::parse(&release.tag_name)?,
                date: release.published_at.unwrap_or_default().chars().take(10).collect(),
                page: release.html_url,
                notes: release.body.unwrap_or_default().replace("\r\n", "\n"),
                installer,
            })
        })
        .collect();
    releases.sort_by_key(|release| std::cmp::Reverse(release.version));
    Ok(releases)
}

/// Downloads an installer and checks it against the digest published with the release.
pub fn download(installer: &Installer, file: &Path) -> Result<()> {
    if let Some(directory) = file.parent() {
        std::fs::create_dir_all(directory)?;
    }
    curl(&["--max-time", "1800", "--output", &file.to_string_lossy(), &installer.url])?;
    if sha256(file)? != installer.sha256 {
        let _ = std::fs::remove_file(file);
        bail!("The downloaded installer does not match its published checksum and was deleted");
    }
    Ok(())
}

fn sha256(file: &Path) -> Result<String> {
    let mut file: std::fs::File = std::fs::File::open(file)?;
    let mut hasher: Sha256 = Sha256::new();
    let mut buffer: Vec<u8> = vec![0; 1 << 20];
    loop {
        let length: usize = file.read(&mut buffer)?;
        if length == 0 { break; }
        hasher.update(&buffer[..length]);
    }
    Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

fn curl(args: &[&str]) -> Result<Vec<u8>> {
    let output: Output = hidden("curl")
        .args(["--fail", "--silent", "--show-error", "--location", "--proto", "=https"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("Cannot start curl")?;
    if output.status.success() { return Ok(output.stdout); }
    bail!("Cannot reach GitHub\n{}", String::from_utf8_lossy(&output.stderr).trim())
}

fn hidden(program: &str) -> Command {
    let mut command: Command = Command::new(program);
    super::command::hide_console(&mut command);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_and_ordered() {
        let installed: Version = Version::parse("git version 2.47.1.windows.2\n").unwrap();
        let latest: Version = Version::parse("v2.56.1.windows.1").unwrap();
        assert!(installed < latest);
        assert_eq!((installed.to_string(), latest.to_string()), ("2.47.1 (2)".into(), "2.56.1".into()));
        assert_eq!(Version::parse("unknown"), None);
    }

    #[test]
    fn keeps_stable_releases_with_a_checked_installer() {
        let asset = |name: &str| {
            format!(r#"{{"name":"{name}","browser_download_url":"{DOWNLOADS}x/{name}","size":5,"digest":"sha256:AB"}}"#)
        };
        let release = |tag: &str, prerelease: bool| {
            let assets: String =
                ["PortableGit-1-64-bit.exe", "Git-1-64-bit.exe", "Git-1-arm64.exe"].map(asset).join(",");
            format!(
                r#"{{"tag_name":"{tag}","html_url":"p","prerelease":{prerelease},"published_at":"2026-11-30T18:16:21Z","body":null,"assets":[{assets}]}}"#
            )
        };
        let feed: String = format!(
            "[{},{},{}]",
            release("v2.98.0-rc1.windows.1", true),
            release("v2.56.0.windows.4", false),
            release("v2.56.1.windows.1", false)
        );
        let releases: Vec<Release> = parse(feed.as_bytes()).unwrap();
        let versions: Vec<String> = releases.iter().map(|release| release.version.to_string()).collect();
        assert_eq!(versions, ["2.56.1", "2.56.0 (4)"]);
        let installer: &Installer = releases[0].installer.as_ref().unwrap();
        assert!(installer.url.contains("/Git-1-"));
        assert_eq!((releases[0].date.as_str(), installer.sha256.as_str()), ("2026-11-30", "ab"));
    }
}
