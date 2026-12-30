//! Hides passwords and tokens before anything is written.

use regex::{Regex, RegexSet};
use std::borrow::Cow;
use std::sync::LazyLock;

/// What to look for, with what is left of it. Words end as in ASCII: the others are much slower to find.
const SECRETS: [(&str, &str); 7] = [
    // https://name:password@server
    (r#"(?i)(?-u:\b)([a-z][a-z0-9+.-]*://[^\s/@:'"]*):[^\s/'"]+@"#, "$1:•••@"),
    // https://token@server, where a name would be shorter
    (r#"(?i)(?-u:\b)(https?://)[^\s/@:'"]{20,}@"#, "$1•••@"),
    (r"(?-u:\b)(gh[pousr]_|github_pat_|glpat-|xox[abeprs]-|AKIA|ATATT|ATCTT|ATBB|npm_|dckr_pat_)[A-Za-z0-9_=.-]{10,}", "$1•••"),
    (r"(?i)(?-u:\b)(authorization\s*[:=]\s*(?:basic|bearer|token)\s+)[^\s'\x22]+", "$1•••"),
    (r"(?i)(?-u:\b)(bearer\s+)[a-z0-9._~+/=-]{16,}", "$1•••"),
    (
        r#"(?i)([a-z0-9_.-]*(?:password|passwd|passphrase|pwd|secret|token|api[_-]?key|access[_-]?key)['"]?\s*[=:]\s*)("[^"]*"|'[^']*'|[^\s&'",;•]+)"#,
        "$1•••",
    ),
    (r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*-----|$)", "•••"),
];

static ANY: LazyLock<RegexSet> = LazyLock::new(|| RegexSet::new(SECRETS.map(|(secret, _)| secret)).expect("valid patterns"));
static EACH: LazyLock<Vec<Regex>> =
    LazyLock::new(|| SECRETS.iter().map(|(secret, _)| Regex::new(secret).expect("valid patterns")).collect());

pub fn masked(text: &str) -> Cow<'_, str> {
    if !ANY.is_match(text) { return Cow::Borrowed(text); }
    let mut hidden: String = text.to_owned();
    for (secret, (_, left)) in EACH.iter().zip(SECRETS) {
        hidden = secret.replace_all(&hidden, left).into_owned();
    }
    Cow::Owned(hidden)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_and_tokens_are_hidden() {
        let cases: [(&str, &str); 13] = [
            ("clone https://ada:pa:ss@example.com/a.git x", "clone https://ada:•••@example.com/a.git x"),
            ("https://ada:p@ss@example.com/a", "https://ada:•••@example.com/a"),
            ("https://0123456789abcdef0123456789@example.com/a", "https://•••@example.com/a"),
            ("Cloning ghp_0123456789abcdefABCD now", "Cloning ghp_••• now"),
            ("github_pat_11ABCDEFG0123456789_abc", "github_pat_•••"),
            ("http.extraHeader=Authorization: Basic YWRhOnBhc3M=", "http.extraHeader=Authorization: Basic •••"),
            ("curl -H 'Bearer abcdefghijklmnop1234'", "curl -H 'Bearer •••'"),
            ("password=hunter2 host=example.com", "password=••• host=example.com"),
            ("{\"api_key\": \"a b\", \"id\": 3}", "{\"api_key\": •••, \"id\": 3}"),
            ("DB_PASSWORD: 'x y'", "DB_PASSWORD: •••"),
            ("https://example.com/a?access_token=abc&page=2", "https://example.com/a?access_token=•••&page=2"),
            ("-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----", "•••"),
            ("a\nhttps://b:c@d/e\nf", "a\nhttps://b:•••@d/e\nf"),
        ];
        for (text, expected) in cases {
            assert_eq!(masked(text), expected);
            assert_eq!(masked(expected), expected, "nothing is hidden twice");
        }
    }

    #[test]
    fn everything_else_is_left_as_it_is() {
        let texts: [&str; 7] = [
            "git@github.com:ada/engine.git",
            "ssh://git@example.com:22/a.git",
            "https://ada@example.com/a.git",
            "git log --format=%H -- src/token.rs",
            "Password for 'https://ada@example.com': ",
            "C:\\Users\\ada\\secrets\\file.txt",
            "10:14 fatal: Authentication failed for 'https://example.com/a.git/'",
        ];
        for text in texts {
            assert_eq!(masked(text), text);
        }
    }
}
