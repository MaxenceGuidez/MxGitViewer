//! Text files, read so that they can be written back without any other change.

use anyhow::{Context as _, Result};
use rustc_hash::FxHasher;
use std::borrow::Cow;
use std::hash::Hasher as _;
use std::path::Path;

/// Larger files are only displayed.
const MAX_SIZE: usize = 4 * 1024 * 1024;
/// The editor lays out whole lines.
const MAX_LINE: usize = 50_000;

/// What shows that a line goes on.
const CUT: &str = "…";

const UTF8_MARK: &[u8] = b"\xef\xbb\xbf";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Utf8,
    /// With a mark at its start.
    Utf8Marked,
    Utf16Little,
    Utf16Big,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineEndings {
    Lf,
    CrLf,
    /// The text keeps the ones it has.
    Mixed,
}

/// How a text is stored on the disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    encoding: Encoding,
    endings: LineEndings,
}

/// Tells two contents apart.
pub type Fingerprint = u64;

#[derive(Clone, Debug)]
pub struct TextFile {
    /// Lines end with `\n`, except in files that mix several endings.
    pub text: String,
    pub format: Format,
    /// Of the file on the disk.
    pub fingerprint: Fingerprint,
}

/// A file that is not edited, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotEditable(pub &'static str);

pub enum Saved {
    Done(Fingerprint),
    /// Something else wrote the file meanwhile, so it was left alone.
    Changed,
}

fn fingerprint_of(content: &[u8]) -> Fingerprint {
    let mut hasher: FxHasher = FxHasher::default();
    hasher.write(content);
    hasher.write_usize(content.len());
    hasher.finish()
}

fn decode(content: &[u8]) -> Option<(String, Encoding)> {
    let units = |read: fn([u8; 2]) -> u16| -> Option<String> {
        let (pairs, rest): (&[[u8; 2]], &[u8]) = content[2..].as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|pair| read(*pair)).collect();
        String::from_utf16(&units).ok().filter(|_| rest.is_empty())
    };
    if content.starts_with(b"\xff\xfe") { return Some((units(u16::from_le_bytes)?, Encoding::Utf16Little)); }
    if content.starts_with(b"\xfe\xff") { return Some((units(u16::from_be_bytes)?, Encoding::Utf16Big)); }
    let (content, encoding): (&[u8], Encoding) = match content.strip_prefix(UTF8_MARK) {
        Some(content) => (content, Encoding::Utf8Marked),
        None => (content, Encoding::Utf8),
    };
    Some((std::str::from_utf8(content).ok()?.to_owned(), encoding))
}

pub fn parse(content: &[u8]) -> Result<TextFile, NotEditable> {
    if content.len() > MAX_SIZE { return Err(NotEditable("This file is too large to be edited here")); }
    let (text, encoding): (String, Encoding) =
        decode(content).ok_or(NotEditable("This file is not in Unicode, so it cannot be edited here"))?;
    if text.contains('\0') { return Err(NotEditable("This file is not a text")); }
    let lines: usize = text.matches('\n').count();
    let (returns, pairs): (usize, usize) = (text.matches('\r').count(), text.matches("\r\n").count());
    let (text, endings): (String, LineEndings) = match returns {
        0 => (text, LineEndings::Lf),
        _ if returns == pairs && pairs == lines => (text.replace("\r\n", "\n"), LineEndings::CrLf),
        _ => (text, LineEndings::Mixed),
    };
    if text.split('\n').any(|line| line.len() > MAX_LINE) {
        return Err(NotEditable("The lines of this file are too long to be edited here"));
    }
    Ok(TextFile { text, format: Format { encoding, endings }, fingerprint: fingerprint_of(content) })
}

impl TextFile {
    /// Text that is only displayed.
    pub fn shown(text: String) -> Self {
        let fingerprint: Fingerprint = fingerprint_of(text.as_bytes());
        Self { text, format: Format { encoding: Encoding::Utf8, endings: LineEndings::Lf }, fingerprint }
    }

    /// Same as `shown`, for a content that `parse` refused.
    pub fn show(content: &[u8]) -> Self {
        let lines: Vec<Cow<'_, str>> =
            content.split(|&byte| byte == b'\n').enumerate().map(|(index, line)| shown_line(line, index == 0)).collect();
        Self::shown(lines.join("\n"))
    }
}

/// Line as it is displayed, without its ending.
pub fn shown_line(line: &[u8], is_first: bool) -> Cow<'_, str> {
    let line: &[u8] = if is_first { line.strip_prefix(UTF8_MARK).unwrap_or(line) } else { line };
    let line: Cow<'_, str> = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line));
    if line.len() <= MAX_LINE { return line; }
    Cow::Owned(format!("{}{CUT}", &line[..line.floor_char_boundary(MAX_LINE)]))
}

impl std::fmt::Display for Format {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let encoding: &str = match self.encoding {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Marked => "UTF-8 with BOM",
            Encoding::Utf16Little => "UTF-16 LE",
            Encoding::Utf16Big => "UTF-16 BE",
        };
        let endings: &str = match self.endings {
            LineEndings::Lf => "LF",
            LineEndings::CrLf => "CRLF",
            LineEndings::Mixed => "mixed line endings",
        };
        write!(formatter, "{encoding}, {endings}")
    }
}

impl Format {
    fn encode(self, text: &str) -> Vec<u8> {
        let converted: String = match self.endings {
            // pasted text can bring its own endings
            LineEndings::CrLf => text.replace("\r\n", "\n").replace('\n', "\r\n"),
            LineEndings::Lf => text.replace("\r\n", "\n"),
            LineEndings::Mixed => text.to_owned(),
        };
        match self.encoding {
            Encoding::Utf8 => converted.into_bytes(),
            Encoding::Utf8Marked => [UTF8_MARK, converted.as_bytes()].concat(),
            Encoding::Utf16Little => {
                [0xfeff].into_iter().chain(converted.encode_utf16()).flat_map(u16::to_le_bytes).collect()
            }
            Encoding::Utf16Big => {
                [0xfeff].into_iter().chain(converted.encode_utf16()).flat_map(u16::to_be_bytes).collect()
            }
        }
    }

    /// Writes a text over the content that `known` was read from. Without any, over whatever is there.
    pub fn save(self, path: &Path, text: &str, known: Option<Fingerprint>) -> Result<Saved> {
        if let Some(known) = known {
            let is_known: bool = std::fs::read(path).is_ok_and(|content| fingerprint_of(&content) == known);
            if !is_known { return Ok(Saved::Changed); }
        }
        let content: Vec<u8> = self.encode(text);
        std::fs::write(path, &content).with_context(|| format!("Cannot save {}", path.display()))?;
        Ok(Saved::Done(fingerprint_of(&content)))
    }
}

/// Unit of indentation of a text: spaces, or none for tabs.
pub fn indentation(text: &str) -> Option<usize> {
    const READ_LINES: usize = 1_000;
    let mut tabs: usize = 0;
    let mut widths: [usize; 9] = [0; 9];
    let mut previous: usize = 0;
    for line in text.lines().take(READ_LINES).filter(|line| !line.trim().is_empty()) {
        if line.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let width: usize = line.len() - line.trim_start_matches(' ').len();
        let step: usize = width.abs_diff(previous);
        // one space is the middle of a block comment
        if (2..widths.len()).contains(&step) {
            widths[step] += 1;
        }
        previous = width;
    }
    let (width, &count) = widths.iter().enumerate().rev().max_by_key(|(_, count)| **count).unwrap_or((4, &0));
    if tabs > count { return None; }
    Some(if count == 0 { 4 } else { width })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_written_back_as_they_were() {
        let utf16 = |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
        let contents: [Vec<u8>; 7] = [
            b"a\nb\n".to_vec(),
            b"a\r\nb".to_vec(),
            b"a\r\nb\nc\r\n".to_vec(),
            b"\xef\xbb\xbf\xc3\xa9\r\n".to_vec(),
            utf16("\u{feff}é\r\nb"),
            Vec::new(),
            b"a\rb\n".to_vec(),
        ];
        for content in contents {
            let file: TextFile = parse(&content).unwrap();
            assert_eq!(file.format.encode(&file.text), content);
        }
    }

    #[test]
    fn edited_lines_take_the_endings_of_the_file() {
        let file: TextFile = parse(b"a\r\nb\r\n").unwrap();
        assert_eq!(file.text, "a\nb\n");
        assert_eq!(file.format.encode("a\nnew\r\nb\n"), b"a\r\nnew\r\nb\r\n");
    }

    #[test]
    fn what_is_not_a_text_is_left_alone() {
        assert!(parse(b"caf\xe9").is_err());
        assert!(parse(b"a\0b").is_err());
        assert!(parse("x".repeat(MAX_LINE + 1).as_bytes()).is_err());
    }

    #[test]
    fn a_file_written_by_something_else_is_not_replaced() -> Result<()> {
        let folder: tempfile::TempDir = tempfile::tempdir()?;
        let path: std::path::PathBuf = folder.path().join("a.txt");
        std::fs::write(&path, "one")?;
        let file: TextFile = parse(b"one").unwrap();
        let Saved::Done(known) = file.format.save(&path, "two", Some(file.fingerprint))? else { panic!() };
        std::fs::write(&path, "theirs")?;
        assert!(matches!(file.format.save(&path, "three", Some(known))?, Saved::Changed));
        assert_eq!(std::fs::read_to_string(&path)?, "theirs");
        assert!(matches!(file.format.save(&path, "three", None)?, Saved::Done(_)));
        Ok(())
    }

    #[test]
    fn indentation_is_the_one_of_the_file() {
        assert_eq!(indentation("fn a() {\n    b\n    if c {\n        d\n    }\n}"), Some(4));
        assert_eq!(indentation("a:\n  b:\n    c\n  d"), Some(2));
        assert_eq!(indentation("a {\n\tb\n\t\tc\n}"), None);
        assert_eq!(indentation("plain"), Some(4));
    }
}
