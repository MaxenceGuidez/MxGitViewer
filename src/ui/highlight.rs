//! Tiny language-agnostic lexer: comments, strings, numbers and keywords.
//!
//! Runs in one pass over a file, so opening a diff never waits for a grammar.

use gpui::{HighlightStyle, rgb};
use std::ops::Range;

const KEYWORD: u32 = 0xcf8e6d;
const STRING: u32 = 0x6aab73;
const NUMBER: u32 = 0x2aacb8;
const COMMENT: u32 = 0x7a7e85;
const TYPE: u32 = 0xc7a65d;
const FUNCTION: u32 = 0x56a8f5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    Plain,
    /// Without colors, but its titles make blocks.
    Markdown,
    /// `//` and `/* */` comments.
    CLike,
    /// `#` comments.
    Hash,
    /// `<!-- -->` comments.
    Markup,
}

impl Syntax {
    pub fn of(path: &str) -> Self {
        let name: &str = path.rsplit('/').next().unwrap_or(path);
        let extension: &str = name.rsplit_once('.').map_or(name, |(_, extension)| extension);
        match extension {
            "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cs" | "java" | "kt" | "kts" | "c" | "h" | "cpp"
            | "hpp" | "cc" | "go" | "swift" | "php" | "css" | "scss" | "less" | "json" | "shader" | "hlsl" | "cginc" | "dart" => Self::CLike,
            "py" | "rb" | "sh" | "yml" | "yaml" | "toml" | "ps1" | "env" | "gitignore" | "Dockerfile" | "Makefile" | "ini" => Self::Hash,
            "html" | "xml" | "svg" | "vue" | "svelte" | "csproj" | "uxml" => Self::Markup,
            "md" | "markdown" | "mdown" | "mkd" => Self::Markdown,
            _ => Self::Plain,
        }
    }

    pub fn is_prose(self) -> bool {
        matches!(self, Self::Plain | Self::Markdown)
    }

    /// Marks around a comment of several lines.
    pub fn block_comment(self) -> (&'static str, &'static str) {
        if self == Self::Markup { ("<!--", "-->") } else { ("/*", "*/") }
    }

    pub fn has_blocks(self) -> bool {
        matches!(self, Self::CLike | Self::Markup)
    }

    /// Of a block of code, by the name or the extension of its language.
    pub fn of_language(language: &str) -> Self {
        let language: String = language.to_lowercase();
        match language.as_str() {
            "rust" | "typescript" | "javascript" | "csharp" | "c#" | "c++" | "kotlin" | "golang" | "jsonc" | "json5"
            | "objective-c" => Self::CLike,
            "python" | "ruby" | "bash" | "shell" | "zsh" | "console" | "powershell" | "pwsh" | "dockerfile" | "makefile"
            | "properties" => Self::Hash,
            language => Self::of(&format!(".{language}")),
        }
    }
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "abstract" | "as" | "async" | "await" | "base" | "bool" | "break" | "byte" | "case" | "catch" | "char" | "class"
            | "const" | "continue" | "crate" | "def" | "default" | "del" | "delete" | "do" | "double" | "dyn" | "elif"
            | "else" | "enum" | "except" | "export" | "extends" | "extern" | "false" | "final" | "finally" | "float" | "fn"
            | "for" | "foreach" | "from" | "func" | "function" | "get" | "if" | "impl" | "implements" | "import" | "in"
            | "instanceof" | "int" | "interface" | "internal" | "is" | "lambda" | "let" | "long" | "loop" | "match" | "mod"
            | "mut" | "namespace" | "new" | "nil" | "None" | "not" | "null" | "object" | "of" | "or" | "and" | "out"
            | "override" | "package" | "params" | "pass" | "private" | "protected" | "pub" | "public" | "raise"
            | "readonly" | "ref" | "return" | "sealed" | "self" | "Self" | "set" | "static" | "string" | "struct" | "super"
            | "switch" | "this" | "throw" | "trait" | "True" | "true" | "False" | "try" | "type" | "typeof" | "undefined"
            | "unsafe" | "use" | "using" | "var" | "virtual" | "void" | "volatile" | "where" | "while" | "with" | "yield"
    )
}

pub type Spans = Vec<(Range<usize>, HighlightStyle)>;

/// Keeps block comments open from one line to the next.
#[derive(Clone, Copy)]
pub struct Highlighter {
    syntax: Syntax,
    in_block: bool,
}

impl Highlighter {
    pub fn new(syntax: Syntax) -> Self {
        Self { syntax, in_block: false }
    }

    /// Starts in the middle of a file, where a block comment can already be open.
    pub fn resume(syntax: Syntax, in_block: bool) -> Self {
        Self { syntax, in_block }
    }

    pub fn is_in_block(&self) -> bool {
        self.in_block
    }

    pub fn line(&mut self, text: &str) -> Spans {
        let mut spans: Spans = Vec::new();
        self.scan(text, |range, color| spans.push((range, rgb(color).into())), |_, _| {});
        spans
    }

    /// Goes over a line that is not displayed.
    pub fn skip(&mut self, text: &str) {
        self.scan(text, |_, _| {}, |_, _| {});
    }

    /// Goes over the brackets of a line, by their place. The ones of its texts and comments are left out.
    pub fn brackets(&mut self, text: &str, mut found: impl FnMut(usize, u8)) {
        if !self.syntax.is_prose() { return self.scan(text, |_, _| {}, found); }
        text.bytes().enumerate().filter(|(_, byte)| is_bracket(*byte)).for_each(|(place, byte)| found(place, byte));
    }

    fn scan(&mut self, text: &str, mut push: impl FnMut(Range<usize>, u32), mut bracket: impl FnMut(usize, u8)) {
        // minified lines cost a lot and nobody reads them
        if self.syntax.is_prose() || text.len() > 2_000 { return; }
        let (open, close): (&str, &str) = self.syntax.block_comment();
        let bytes: &[u8] = text.as_bytes();
        let mut position: usize = 0;
        while position < bytes.len() {
            let rest: &str = &text[position..];
            if self.in_block {
                let end: usize = rest.find(close).map_or(text.len(), |end| position + end + close.len());
                self.in_block = !rest.contains(close);
                push(position..end, COMMENT);
                position = end;
                continue;
            }
            if self.syntax != Syntax::Hash && rest.starts_with(open) {
                self.in_block = true;
                continue;
            }
            let is_line_comment: bool = match self.syntax {
                Syntax::CLike => rest.starts_with("//"),
                Syntax::Hash => bytes[position] == b'#',
                _ => false,
            };
            if is_line_comment {
                push(position..text.len(), COMMENT);
                break;
            }
            let byte: u8 = bytes[position];
            match byte {
                b'"' | b'\'' | b'`' => {
                    let end: usize = string_end(bytes, position);
                    // a lone quote is a lifetime or an apostrophe
                    let is_string: bool = end > position + 1 && bytes[end - 1] == byte;
                    if is_string {
                        push(position..end, STRING);
                        position = end;
                    } else {
                        position += 1;
                    }
                }
                b'0'..=b'9' => {
                    let end: usize = word_end(bytes, position);
                    push(position..end, NUMBER);
                    position = end;
                }
                _ if byte.is_ascii_alphabetic() || byte == b'_' => {
                    let end: usize = word_end(bytes, position);
                    let word: &str = &text[position..end];
                    let color: Option<u32> = if is_keyword(word) {
                        Some(KEYWORD)
                    } else if bytes.get(end) == Some(&b'(') {
                        Some(FUNCTION)
                    } else if byte.is_ascii_uppercase() && self.syntax == Syntax::CLike {
                        Some(TYPE)
                    } else {
                        None
                    };
                    if let Some(color) = color {
                        push(position..end, color);
                    }
                    position = end;
                }
                _ if is_bracket(byte) => {
                    bracket(position, byte);
                    position += 1;
                }
                _ => position += rest.chars().next().map_or(1, char::len_utf8),
            }
        }
    }
}

fn is_bracket(byte: u8) -> bool {
    matches!(byte, b'(' | b')' | b'[' | b']' | b'{' | b'}')
}

fn word_end(bytes: &[u8], start: usize) -> usize {
    bytes[start..]
        .iter()
        .position(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_')
        .map_or(bytes.len(), |length| start + length)
}

fn string_end(bytes: &[u8], start: usize) -> usize {
    let quote: u8 = bytes[start];
    let mut position: usize = start + 1;
    while position < bytes.len() {
        match bytes[position] {
            b'\\' => position += 2,
            byte if byte == quote => return position + 1,
            _ => position += 1,
        }
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colored(syntax: Syntax, lines: &[&str]) -> Vec<Vec<String>> {
        let mut highlighter: Highlighter = Highlighter::new(syntax);
        lines
            .iter()
            .map(|line| highlighter.line(line).into_iter().map(|(range, _)| line[range].to_owned()).collect())
            .collect()
    }

    #[test]
    fn block_comments_span_lines() {
        let spans: Vec<Vec<String>> = colored(Syntax::CLike, &["let a /* é", "still", "end */ let b"]);
        assert_eq!(spans, [vec!["let", "/* é"], vec!["still"], vec!["end */", "let"]]);
    }

    #[test]
    fn odd_quotes_and_unicode_do_not_break() {
        let spans: Vec<Vec<String>> = colored(Syntax::CLike, &["fn f<'a>(x: &'a str) // l'été", r#"say("a\"b", 12)"#, r#"""#, r#""\"#]);
        assert_eq!(spans[0].last().unwrap(), "// l'été");
        assert_eq!(spans[1], ["say", r#""a\"b""#, "12"]);
    }
}
