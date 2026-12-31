//! Every shortcut of the keyboard. The user can turn each one off in the help, or give it other keys.

use gpui::{App, BorrowAppContext as _, Global, Keystroke, Modifiers};
use mx_git_viewer::logs;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// What the user changed, by the names of the shortcuts, as the settings keep it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChosenShortcuts {
    pub disabled: BTreeSet<String>,
    /// As "Ctrl+K".
    pub keys: BTreeMap<String, String>,
}

impl Global for ChosenShortcuts {}

/// Nothing is changed until the settings are read.
static UNCHANGED: ChosenShortcuts = ChosenShortcuts { disabled: BTreeSet::new(), keys: BTreeMap::new() };

fn chosen(cx: &App) -> &ChosenShortcuts {
    cx.try_global::<ChosenShortcuts>().unwrap_or(&UNCHANGED)
}

/// Why a shortcut cannot have some keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// They write something, or do nothing by themselves.
    NotShortcut,
    /// Windows or the fields where people write do something with them.
    Used,
    Taken(Shortcut),
}

/// Keys pressed together.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Keys {
    has_control: bool,
    has_alt: bool,
    has_shift: bool,
    /// In lowercase, as the ones of a `Keystroke`.
    key: String,
}

impl Keys {
    fn of(key: &str, modifiers: &Modifiers) -> Self {
        let Modifiers { control, alt, shift, .. } = *modifiers;
        Self { has_control: control, has_alt: alt, has_shift: shift, key: key.to_owned() }
    }

    fn parse(text: &str) -> Option<Self> {
        let mut rest: &str = text;
        let mut take = |name: &str| match rest.strip_prefix(name) {
            Some(end) => {
                rest = end;
                true
            }
            None => false,
        };
        let (has_control, has_alt, has_shift): (bool, bool, bool) = (take("Ctrl+"), take("Alt+"), take("Shift+"));
        (!rest.is_empty()).then(|| Self { has_control, has_alt, has_shift, key: rest.to_lowercase() })
    }

    /// Function keys work alone. Ctrl and Alt together write characters on many keyboards.
    fn is_shortcut(&self) -> bool {
        let is_function: bool = self.key.strip_prefix('f').is_some_and(|number| number.parse::<u8>().is_ok());
        if self.has_control && self.has_alt { return false; }
        self.has_control || self.has_alt || is_function
    }

    fn is_of_windows(&self) -> bool {
        self.has_alt && matches!(self.key.as_str(), "f4" | "space" | "tab" | "escape")
    }
}

impl fmt::Display for Keys {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (is_held, name) in [(self.has_control, "Ctrl+"), (self.has_alt, "Alt+"), (self.has_shift, "Shift+")] {
            if is_held { formatter.write_str(name)?; }
        }
        let mut letters: std::str::Chars<'_> = self.key.chars();
        match letters.next() {
            Some(first) if first.to_uppercase().count() == 1 => write!(formatter, "{}{}", first.to_uppercase(), letters.as_str()),
            _ => formatter.write_str(&self.key),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    Help,
    Files,
    Changes,
    History,
    FindFiles,
    FindText,
    Refresh,
    SwitchInterface,
    Larger,
    Smaller,
    ActualSize,
    Commit,
    Search,
    Results,
    Replace,
    Save,
    Close,
    SelectAll,
    Rename,
    Delete,
    Clipboard,
    Duplicate,
    OpenChange,
}

impl Shortcut {
    pub const ALL: [Self; 23] = [
        Self::Help, Self::Files, Self::Changes, Self::History, Self::FindFiles, Self::FindText, Self::Refresh,
        Self::SwitchInterface, Self::Larger, Self::Smaller, Self::ActualSize, Self::Commit, Self::Search, Self::Results,
        Self::Replace, Self::Save, Self::Close, Self::SelectAll, Self::Rename, Self::Delete, Self::Clipboard, Self::Duplicate,
        Self::OpenChange,
    ];

    /// The ones that it has at first, as the application writes them.
    pub fn keys(self) -> &'static [&'static str] {
        match self {
            Self::Help => &["F1"],
            Self::Files => &["Alt+1"],
            Self::Changes => &["Alt+0"],
            Self::History => &["Alt+9"],
            Self::FindFiles => &["Ctrl+P"],
            Self::FindText => &["Ctrl+Shift+F"],
            Self::Refresh => &["F5"],
            Self::SwitchInterface => &["Ctrl+Shift+M"],
            Self::Larger => &["Ctrl++"],
            Self::Smaller => &["Ctrl+-"],
            Self::ActualSize => &["Ctrl+0"],
            Self::Commit => &["Ctrl+Enter"],
            Self::Search => &["Ctrl+F"],
            Self::Results => &["F3", "Shift+F3"],
            Self::Replace => &["Ctrl+R"],
            Self::Save => &["Ctrl+S"],
            Self::Close => &["Ctrl+W"],
            Self::SelectAll => &["Ctrl+A"],
            Self::Rename => &["F2"],
            Self::Delete => &["Delete"],
            Self::Clipboard => &["Ctrl+C", "Ctrl+X", "Ctrl+V"],
            Self::Duplicate => &["Ctrl+D"],
            Self::OpenChange => &["Enter"],
        }
    }

    pub fn is_on(self, cx: &App) -> bool {
        self.is_on_with(chosen(cx))
    }

    fn is_on_with(self, chosen: &ChosenShortcuts) -> bool {
        !chosen.disabled.contains(&self.name())
    }

    pub fn toggle(self, cx: &mut App) {
        logs::action(format_args!("Shortcut {self:?} is {}", if self.is_on(cx) { "off" } else { "on" }));
        change(cx, |chosen| {
            if !chosen.disabled.remove(&self.name()) {
                chosen.disabled.insert(self.name());
            }
        });
    }

    /// The ones of the clipboard are the same in every application, and in the fields of this one.
    pub fn can_change(self) -> bool {
        self != Self::Clipboard
    }

    fn chosen_keys(self, chosen: &ChosenShortcuts) -> Option<Keys> {
        Keys::parse(chosen.keys.get(&self.name())?)
    }

    pub fn is_changed(self, cx: &App) -> bool {
        self.chosen_keys(chosen(cx)).is_some()
    }

    /// Keys that it has now, to show them.
    pub fn shown_keys(self, cx: &App) -> Vec<Cow<'static, str>> {
        self.shown_keys_with(chosen(cx))
    }

    fn shown_keys_with(self, chosen: &ChosenShortcuts) -> Vec<Cow<'static, str>> {
        match self.chosen_keys(chosen) {
            None => self.keys().iter().map(|&keys| keys.into()).collect(),
            Some(keys) if self == Self::Results => {
                [false, true].map(|has_shift| Keys { has_shift, ..keys.clone() }.to_string().into()).into()
            }
            Some(keys) => vec![keys.to_string().into()],
        }
    }

    /// Gives it other keys, unless something else has them. Its first ones come back with themselves.
    pub fn assign(self, keystroke: &Keystroke, cx: &mut App) -> Result<(), Refusal> {
        let is_bound: bool = !cx.all_bindings_for_input(std::slice::from_ref(keystroke)).is_empty();
        let keys: Option<String> = self.accept(keystroke, is_bound, chosen(cx))?;
        logs::action(format_args!("Shortcut {self:?} is {}", keys.as_deref().unwrap_or("the first one again")));
        change(cx, |chosen| {
            chosen.disabled.remove(&self.name());
            match keys {
                Some(keys) => chosen.keys.insert(self.name(), keys),
                None => chosen.keys.remove(&self.name()),
            };
        });
        Ok(())
    }

    /// How the settings keep these keys, or nothing when they are its first ones. `is_bound` tells that a field or a dialog
    /// does something with them.
    fn accept(self, keystroke: &Keystroke, is_bound: bool, chosen: &ChosenShortcuts) -> Result<Option<String>, Refusal> {
        let (key, modifiers): (&str, &Modifiers) = (&keystroke.key, &keystroke.modifiers);
        let is_first: bool = self.has_first_keys(key, modifiers);
        let mut keys: Keys = Keys::of(key, modifiers);
        if !is_first && (!keys.is_shortcut() || modifiers.platform) { return Err(Refusal::NotShortcut); }
        // one of ours tells more than its field
        if let Some(other) = self.rival(keystroke, chosen) { return Err(Refusal::Taken(other)); }
        if !is_first && (is_bound || keys.is_of_windows()) { return Err(Refusal::Used); }
        if self == Self::Results {
            // it goes back with shift
            keys.has_shift = false;
        }
        Ok((!is_first).then(|| keys.to_string()))
    }

    /// Gives it back its first keys, unless another one took them.
    pub fn restore(self, cx: &mut App) -> Result<(), Refusal> {
        self.can_restore(chosen(cx))?;
        logs::action(format_args!("Shortcut {self:?} has its first keys again"));
        change(cx, |chosen| drop(chosen.keys.remove(&self.name())));
        Ok(())
    }

    fn can_restore(self, chosen: &ChosenShortcuts) -> Result<(), Refusal> {
        let first = self.keys().iter().filter_map(|keys| Keys::parse(keys)).map(|keys| {
            let Keys { has_control: control, has_alt: alt, has_shift: shift, key } = keys;
            Keystroke { modifiers: Modifiers { control, alt, shift, ..Modifiers::default() }, key, key_char: None }
        });
        let rival: Option<Self> = first.filter_map(|keystroke| self.rival(&keystroke, chosen)).next();
        rival.map_or(Ok(()), |other| Err(Refusal::Taken(other)))
    }

    /// Another shortcut with the same keys, even when it is off: it could come back.
    fn rival(self, keystroke: &Keystroke, chosen: &ChosenShortcuts) -> Option<Self> {
        let with_shift = |shift: bool| Modifiers { shift, ..keystroke.modifiers };
        let asked: Vec<Modifiers> = match self {
            Self::Results => [false, true].map(with_shift).into(),
            _ => vec![keystroke.modifiers],
        };
        Self::ALL.into_iter().find(|&other| {
            other != self && asked.iter().any(|modifiers| other.matches(&keystroke.key, modifiers, chosen))
        })
    }

    /// Whether these keys ask for it, unless it is off. Whoever asks knows whether it means something there.
    pub fn is_pressed(self, keystroke: &Keystroke, cx: &App) -> bool {
        self.matches(&keystroke.key, &keystroke.modifiers, chosen(cx)) && self.is_on(cx)
    }

    fn matches(self, key: &str, modifiers: &Modifiers, chosen: &ChosenShortcuts) -> bool {
        let Some(chosen) = self.chosen_keys(chosen) else { return self.has_first_keys(key, modifiers) };
        let mut keys: Keys = Keys::of(key, modifiers);
        if self == Self::Results {
            keys.has_shift = false;
        }
        keys == chosen && !modifiers.platform
    }

    fn has_first_keys(self, key: &str, modifiers: &Modifiers) -> bool {
        let is_secondary: bool = modifiers.control && !modifiers.alt;
        let is_command: bool = is_secondary && !modifiers.shift;
        let is_alt: bool = modifiers.alt && !modifiers.control;
        match self {
            // digits need shift on an AZERTY keyboard
            Self::Files => is_alt && matches!(key, "1" | "&"),
            Self::Changes => is_alt && matches!(key, "0" | "à"),
            Self::History => is_alt && matches!(key, "9" | "ç"),
            Self::ActualSize => is_secondary && matches!(key, "0" | "à"),
            Self::Larger => is_secondary && matches!(key, "=" | "+"),
            Self::Smaller => is_secondary && matches!(key, "-" | "_"),
            Self::Help => key == "f1",
            Self::Refresh => key == "f5",
            Self::Results => key == "f3",
            Self::Rename => key == "f2",
            Self::Delete => key == "delete",
            Self::OpenChange => key == "enter" && !is_secondary,
            Self::Commit => key == "enter" && is_command,
            Self::SwitchInterface => key == "m" && is_secondary && modifiers.shift,
            Self::FindText => key == "f" && is_secondary && modifiers.shift,
            Self::Search => key == "f" && is_command,
            Self::FindFiles => key == "p" && is_command,
            Self::Close => key == "w" && is_command,
            Self::Replace => key == "r" && is_command,
            Self::Save => key == "s" && is_command,
            Self::SelectAll => key == "a" && is_command,
            Self::Duplicate => key == "d" && is_command,
            Self::Clipboard => is_command && matches!(key, "c" | "x" | "v"),
        }
    }

    fn name(self) -> String {
        format!("{self:?}")
    }
}

fn change(cx: &mut App, change: impl FnOnce(&mut ChosenShortcuts)) {
    cx.default_global::<ChosenShortcuts>();
    cx.update_global::<ChosenShortcuts, ()>(|chosen, _| change(chosen));
    // tooltips and pages tell them
    cx.refresh_windows();
}

/// Everything as at first.
pub fn reset(cx: &mut App) {
    change(cx, |chosen| *chosen = ChosenShortcuts::default());
}

/// Whether the user turned one off or gave it other keys.
pub fn are_changed(cx: &App) -> bool {
    *chosen(cx) != UNCHANGED
}

/// Title with the keys that its shortcut has now, and without any when it is off, as "Refresh" for "Refresh (F5)".
pub fn with_keys<'a>(title: &'a str, cx: &App) -> Cow<'a, str> {
    titled(title, chosen(cx))
}

fn titled<'a>(title: &'a str, chosen: &ChosenShortcuts) -> Cow<'a, str> {
    let found = title.strip_suffix(')').and_then(|title| title.rsplit_once(" (")).and_then(|(name, keys)| {
        let place = |shortcut: &Shortcut| shortcut.keys().iter().position(|&other| other == keys);
        Shortcut::ALL.into_iter().find_map(|shortcut| Some((name, shortcut, place(&shortcut)?)))
    });
    match found {
        Some((name, shortcut, _)) if !shortcut.is_on_with(chosen) => name.into(),
        Some((name, shortcut, place)) if shortcut.chosen_keys(chosen).is_some() => {
            shortcut.shown_keys_with(chosen).get(place).map_or(title.into(), |keys| format!("{name} ({keys})").into())
        }
        _ => title.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read_as_they_are_written() {
        for text in ["Ctrl+K", "Ctrl+Shift+F", "Alt+1", "F5", "Shift+F3", "Ctrl++", "Ctrl+Enter", "Alt+É"] {
            assert_eq!(Keys::parse(text).unwrap().to_string(), text);
        }
        assert_eq!(Keys::parse("Ctrl+"), None);
        assert!(Shortcut::ALL.iter().flat_map(|shortcut| shortcut.keys()).all(|keys| Keys::parse(keys).is_some()));
    }

    #[test]
    fn keys_that_write_are_no_shortcut() {
        let is_shortcut = |text: &str| Keys::parse(text).unwrap().is_shortcut();
        assert!(["Ctrl+K", "Alt+K", "F8", "Shift+F8"].iter().all(|text| is_shortcut(text)));
        assert!(["K", "F", "Shift+K", "Ctrl+Alt+E", "Enter"].iter().all(|text| !is_shortcut(text)));
    }

    fn press(text: &'static str) -> Keystroke {
        Keystroke::parse(text).unwrap()
    }

    fn assign(shortcut: Shortcut, keys: &'static str, chosen: &mut ChosenShortcuts) -> Result<(), Refusal> {
        match shortcut.accept(&press(keys), false, chosen)? {
            Some(keys) => chosen.keys.insert(shortcut.name(), keys),
            None => chosen.keys.remove(&shortcut.name()),
        };
        Ok(())
    }

    fn is_pressed(shortcut: Shortcut, keys: &'static str, chosen: &ChosenShortcuts) -> bool {
        let keystroke: Keystroke = press(keys);
        shortcut.matches(&keystroke.key, &keystroke.modifiers, chosen)
    }

    #[test]
    fn a_shortcut_takes_free_keys() {
        let mut chosen: ChosenShortcuts = ChosenShortcuts::default();
        assert_eq!(assign(Shortcut::FindFiles, "ctrl-f", &mut chosen), Err(Refusal::Taken(Shortcut::Search)));
        assert_eq!(assign(Shortcut::FindFiles, "k", &mut chosen), Err(Refusal::NotShortcut));
        assert_eq!(assign(Shortcut::FindFiles, "alt-f4", &mut chosen), Err(Refusal::Used));
        assert_eq!(Shortcut::FindFiles.accept(&press("ctrl-z"), true, &chosen), Err(Refusal::Used));
        assert_eq!(assign(Shortcut::FindFiles, "ctrl-k", &mut chosen), Ok(()));
        assert!(is_pressed(Shortcut::FindFiles, "ctrl-k", &chosen));
        assert!(!is_pressed(Shortcut::FindFiles, "ctrl-p", &chosen));
        assert_eq!(titled("Find files (Ctrl+P)", &chosen), "Find files (Ctrl+K)");

        // its first keys are free for another one, and it cannot take them back
        assert_eq!(assign(Shortcut::Search, "ctrl-p", &mut chosen), Ok(()));
        assert_eq!(Shortcut::FindFiles.can_restore(&chosen), Err(Refusal::Taken(Shortcut::Search)));
        assert_eq!(assign(Shortcut::Search, "ctrl-f", &mut chosen), Ok(()));
        assert_eq!(Shortcut::FindFiles.can_restore(&chosen), Ok(()));
        assert_eq!(assign(Shortcut::FindFiles, "ctrl-p", &mut chosen), Ok(()));
        assert_eq!(chosen, UNCHANGED);
    }

    #[test]
    fn results_go_back_with_shift() {
        let mut chosen: ChosenShortcuts = ChosenShortcuts::default();
        // free alone, but not with shift
        assert_eq!(assign(Shortcut::Results, "ctrl-m", &mut chosen), Err(Refusal::Taken(Shortcut::SwitchInterface)));
        assert_eq!(assign(Shortcut::Results, "f8", &mut chosen), Ok(()));
        assert!(["f8", "shift-f8"].iter().all(|keys| is_pressed(Shortcut::Results, keys, &chosen)));
        assert_eq!(titled("Previous match (Shift+F3)", &chosen), "Previous match (Shift+F8)");
    }

    #[test]
    fn no_shortcut_has_the_keys_of_another_one() {
        assert!(Shortcut::ALL.iter().all(|shortcut| shortcut.can_restore(&UNCHANGED).is_ok()));
    }
}
