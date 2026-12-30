//! Language of the interface. Texts are written in English in the code, and found in a table for the other ones.

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    English,
    French,
}

type Table = FxHashMap<&'static str, &'static str>;

static IS_FRENCH: AtomicBool = AtomicBool::new(false);
/// Only read by the ones who use it.
static FRENCH: LazyLock<Table> = LazyLock::new(|| {
    let texts: std::collections::HashMap<String, String> =
        serde_json::from_str(include_str!("../assets/languages/french.json")).expect("the table is valid");
    let kept = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
    texts.into_iter().map(|(english, french)| (kept(english), kept(french))).collect()
});

impl Language {
    pub fn current() -> Self {
        if IS_FRENCH.load(Ordering::Relaxed) { Self::French } else { Self::English }
    }

    pub fn apply(self) {
        IS_FRENCH.store(self == Self::French, Ordering::Relaxed);
    }

    /// The one of Windows, or English when there is no table for it.
    #[cfg(windows)]
    pub fn of_system() -> Self {
        const FRENCH: u16 = 0x0c;
        // SAFETY: it only reads a setting
        let id: u16 = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        // the rest of the number is the country
        if id & 0x3ff == FRENCH { Self::French } else { Self::English }
    }

    #[cfg(not(windows))]
    pub fn of_system() -> Self {
        Self::English
    }

    /// In its own language, for the ones who do not read the current one.
    pub fn name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::French => "Français",
        }
    }
}

/// The text in the language of the interface, or itself when it is not in the table.
pub fn tr(text: &str) -> &str {
    if Language::current() == Language::English { return text; }
    FRENCH.get(text).copied().unwrap_or(text)
}

/// Whether every language has the text.
pub fn is_translated(text: &str) -> bool {
    FRENCH.contains_key(text)
}

/// Marks a text that `tr` translates later, where it is shown.
pub const fn later(text: &'static str) -> &'static str {
    text
}

/// Text of the code that a translated one comes from, for the logs, which are always in English.
pub fn english(text: &str) -> Cow<'_, str> {
    static ENGLISH: LazyLock<Table> = LazyLock::new(|| FRENCH.iter().map(|(english, french)| (*french, *english)).collect());
    if Language::current() == Language::English { return text.into(); }
    matching(&ENGLISH, text).map_or(Cow::Borrowed(text), Cow::Owned)
}

/// Same as `format!` for a text of the interface: `text!("Delete {name}?", name)`, or `name = value`.
#[macro_export]
macro_rules! text {
    (@value $name:ident) => { $name.to_string() };
    (@value $name:ident = $value:expr) => { ($value).to_string() };
    ($text:literal $(, $name:ident $(= $value:expr)?)* $(,)?) => {
        $crate::language::fill_in($crate::language::tr($text), &[$((stringify!($name), $crate::text!(@value $name $(= $value)?))),*])
    };
}

pub fn fill_in(text: &str, values: &[(&str, String)]) -> String {
    let mut filled: String = String::with_capacity(text.len() + 16);
    let mut rest: &str = text;
    while let Some((before, after)) = rest.split_once('{') {
        let Some((name, after)) = after.split_once('}') else { break };
        filled.push_str(before);
        if let Some((_, value)) = values.iter().find(|(known, _)| *known == name) {
            filled.push_str(value);
        }
        rest = after;
    }
    filled.push_str(rest);
    filled
}

/// `counted(3, "1 file", "{count} files")`
pub fn counted(count: usize, one: &'static str, many: &'static str) -> String {
    // nothing is singular in French
    if count == 0 && Language::current() == Language::French { return tr(one).replacen('1', "0", 1); }
    if count == 1 { tr(one).to_owned() } else { fill_in(tr(many), &[("count", count.to_string())]) }
}

/// Number with its digits after the point, or the comma.
pub fn decimal(value: f64, digits: usize) -> String {
    let text: String = format!("{value:.digits$}");
    if Language::current() == Language::French { text.replace('.', ",") } else { text }
}

/// Error of the engine, which is written in English with its values already in it.
pub fn tr_error(error: &str) -> String {
    if Language::current() == Language::English { return error.to_owned(); }
    // the reason comes after what could not be done
    if let Some((action, reason)) = error.split_once(": ") && let Some(action) = matching(&FRENCH, action) {
        return format!("{action}: {}", tr_error(reason));
    }
    matching(&FRENCH, error).unwrap_or_else(|| error.to_owned())
}

/// Under this many characters around its values, a text such as "{current} of {count}" would match anything.
const MIN_FIXED: usize = 7;

/// Characters of a text outside of its values.
fn fixed(text: &str) -> usize {
    text.split('{').map(|part| part.split_once('}').map_or(part, |(_, after)| after).len()).sum()
}

/// Translates a text that already has its values.
fn matching(table: &Table, filled: &str) -> Option<String> {
    if let Some(known) = table.get(filled) { return Some((*known).to_owned()); }
    // the most precise one, since "Delete {name}?" is also "Delete branch {name}?"
    let (from, to): (&str, &str) = table
        .iter()
        .filter(|(from, _)| from.contains('{') && fixed(from) >= MIN_FIXED && values_of(from, filled).is_some())
        .max_by_key(|(from, _)| from.len())
        .map(|(from, to)| (*from, *to))?;
    Some(fill_in(to, &values_of(from, filled)?))
}

/// What stands for each `{name}` of a text once it is filled.
fn values_of<'a>(text: &'a str, filled: &str) -> Option<Vec<(&'a str, String)>> {
    let (start, mut rest): (&str, &str) = text.split_once('{')?;
    // one that starts with a value would match nearly anything
    if start.is_empty() && !rest.contains("} ") { return None; }
    let mut filled: &str = filled.strip_prefix(start)?;
    let mut values: Vec<(&str, String)> = Vec::new();
    loop {
        let (name, after): (&str, &str) = rest.split_once('}')?;
        let (between, next): (&str, Option<&str>) = after.split_once('{').map_or((after, None), |(text, next)| (text, Some(next)));
        let end: usize = match next {
            None => filled.strip_suffix(between)?.len(),
            Some(_) if between.is_empty() => return None,
            Some(_) => filled.find(between)?,
        };
        values.push((name, filled[..end].to_owned()));
        filled = &filled[end + between.len()..];
        match next {
            Some(next) => rest = next,
            None => return filled.is_empty().then_some(values),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_gets_its_values_in_any_order() {
        let values: [(&str, String); 2] = [("name", "a{b}".into()), ("count", "3".into())];
        assert_eq!(fill_in("{count} in {name}, {count}", &values), "3 in a{b}, 3");
        assert_eq!(fill_in("nothing", &values), "nothing");
    }

    #[test]
    fn errors_of_the_engine_are_translated() {
        assert_eq!(matching(&FRENCH, "Cannot read D:\\a.txt").as_deref(), Some("Impossible de lire D:\\a.txt"));
        // the most precise text wins
        assert_eq!(matching(&FRENCH, "Cannot create the folder of a").as_deref(), Some("Impossible de créer le dossier de a"));
        assert_eq!(matching(&FRENCH, "fatal: something of Git"), None);
    }

    #[test]
    fn values_are_found_back_in_an_error() {
        let found = |text: &'static str, filled: &str| {
            values_of(text, filled).map(|values| values.into_iter().map(|(_, value)| value).collect::<Vec<String>>())
        };
        assert_eq!(found("Cannot open {path}", "Cannot open D:\\a"), Some(vec!["D:\\a".into()]));
        assert_eq!(found("{name} is not in {place} anymore", "a is not in b anymore"), Some(vec!["a".into(), "b".into()]));
        assert_eq!(found("Cannot open {path}", "Cannot read D:\\a"), None);
        assert_eq!(found("{first}, {second}", "a, b"), None);
    }
}
