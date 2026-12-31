//! Page of the settings with every shortcut: a box turns each one off, and a click on its keys gives it others.

use super::shortcuts::{ChosenShortcuts, Refusal, Shortcut};
use super::theme::*;
use super::tips::tip;
use super::widgets::{checkbox, icon_button, notify};
use gpui::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement, Keystroke, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::Scrollbar;
use mx_git_viewer::language::{later, tr};
use mx_git_viewer::{logs, text};
use std::borrow::Cow;

/// What the search finds the whole page by, in lowercase.
const WORDS: &str = later("shortcuts shortcut keys keyboard");

#[derive(Clone, Copy)]
enum Keys {
    Fixed(&'static [&'static str]),
    Chosen(Shortcut),
}

struct Topic {
    keys: Keys,
    name: &'static str,
    text: &'static str,
}

struct Section {
    title: &'static str,
    topics: &'static [Topic],
}

const fn topic(keys: Keys, name: &'static str, text: &'static str) -> Topic {
    Topic { keys, name, text }
}

const SHORTCUTS: &[Section] = &[
    Section {
        title: "Everywhere",
        topics: &[
            topic(Keys::Chosen(Shortcut::Help), "Help", ""),
            topic(Keys::Chosen(Shortcut::Files), "Files", "Show or hide them"),
            topic(Keys::Chosen(Shortcut::Changes), "Changes", "Show or hide them"),
            topic(Keys::Chosen(Shortcut::History), "History", "Show or hide it"),
            topic(Keys::Chosen(Shortcut::FindFiles), "Find files", ""),
            topic(Keys::Chosen(Shortcut::FindText), "Search in every file", "Finds a text in the files of the repository. It is not in the simple interface"),
            topic(Keys::Chosen(Shortcut::Commit), "Commit", "While you write the message"),
            topic(Keys::Chosen(Shortcut::Refresh), "Refresh", "Reads the files, the changes and the history on this computer again, as every Refresh button does. It runs by itself when something changes there. Only Fetch asks the server"),
            topic(Keys::Chosen(Shortcut::SwitchInterface), "Switch interface", "Between the simple and the complete one. The expert one is under Appearance"),
            topic(Keys::Chosen(Shortcut::Larger), "Larger interface", "Everything grows, texts and buttons. The size is also under Appearance"),
            topic(Keys::Chosen(Shortcut::Smaller), "Smaller interface", ""),
            topic(Keys::Chosen(Shortcut::ActualSize), "Usual size", "The one that Windows asks for"),
        ],
    },
    Section {
        title: "Open file or diff",
        topics: &[
            topic(Keys::Chosen(Shortcut::Search), "Search", "In the history when it has the focus, or when no file is open"),
            topic(Keys::Chosen(Shortcut::Results), "Next or previous result", ""),
            topic(Keys::Chosen(Shortcut::Replace), "Replace", ""),
            topic(Keys::Chosen(Shortcut::Save), "Save now", "Edits are saved by themselves after a short pause"),
            topic(Keys::Chosen(Shortcut::Close), "Close", "A middle click on a tab closes it too"),
        ],
    },
    Section {
        title: "Files and history",
        topics: &[
            topic(Keys::Fixed(&["Ctrl", "Shift"]), "Select several files", "With a click, in the files and in the changes"),
            topic(Keys::Chosen(Shortcut::SelectAll), "Select everything", "In the files"),
            topic(Keys::Chosen(Shortcut::Rename), "Rename", "In the files"),
            topic(Keys::Chosen(Shortcut::Delete), "Delete", "In the files. They go to the recycle bin"),
            topic(Keys::Chosen(Shortcut::Clipboard), "Copy, cut or paste", "In the files, also from and to the Explorer"),
            topic(Keys::Chosen(Shortcut::Duplicate), "Duplicate", "In the files. The copy goes beside the original"),
            topic(Keys::Chosen(Shortcut::OpenChange), "Open the change", "In the history of a file"),
        ],
    },
];

impl Section {
    /// Topics with every word of a search in lowercase. The title counts for all of them.
    fn matching(&self, query: &str) -> Vec<&'static Topic> {
        let title: String = tr(self.title).to_lowercase();
        let is_found = |topic: &&Topic| {
            let keys: &[&str] = match &topic.keys {
                Keys::Fixed(keys) => keys,
                Keys::Chosen(shortcut) => shortcut.keys(),
            };
            // the words of the tooltips and of the logs are found in every language
            let names: String = format!("{} {}", topic.name, tr(topic.name));
            let words: String = format!("{title} {names} {} {}", tr(topic.text), keys.join(" ")).to_lowercase();
            query.split_whitespace().all(|word| is_about_all(word) || words.contains(word))
        };
        self.topics.iter().filter(is_found).collect()
    }
}

fn is_about_all(word: &str) -> bool {
    WORDS.contains(word) || tr(WORDS).contains(word)
}

/// Whether a search in lowercase finds something in the page.
pub fn has(query: &str) -> bool {
    SHORTCUTS.iter().any(|section| !section.matching(query).is_empty())
}

pub struct ShortcutsPage {
    /// What is searched, in lowercase.
    query: String,
    scroll: ScrollHandle,
    /// Shortcut that waits for its new keys. No other one works meanwhile.
    changing: Option<(Shortcut, Subscription)>,
    _subscription: Subscription,
}

impl ShortcutsPage {
    pub fn new(query: &str, cx: &mut Context<Self>) -> Self {
        Self {
            query: query.to_owned(),
            scroll: ScrollHandle::new(),
            changing: None,
            _subscription: cx.observe_global::<ChosenShortcuts>(|_, cx| cx.notify()),
        }
    }

    pub fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        // the blinking cursor of the field notifies too
        if self.query == query { return; }
        self.query = query.to_owned();
        self.scroll.set_offset(gpui::Point::default());
        cx.notify();
    }

    /// The next keys that are pressed are the ones of the shortcut. Escape leaves it as it was.
    fn change_keys(&mut self, shortcut: Shortcut, cx: &mut Context<Self>) {
        let page: WeakEntity<Self> = cx.weak_entity();
        let keys: Subscription = cx.intercept_keystrokes(move |event, window, cx| {
            cx.stop_propagation();
            let keystroke: &Keystroke = &event.keystroke;
            let is_done: bool = keystroke.key == "escape" || !refused(shortcut.assign(keystroke, cx), window, cx);
            if is_done {
                let _ = page.update(cx, |page, cx| page.keep_keys(cx));
            }
        });
        self.changing = Some((shortcut, keys));
        cx.notify();
    }

    fn keep_keys(&mut self, cx: &mut Context<Self>) {
        if self.changing.take().is_some() {
            cx.notify();
        }
    }

    fn render_shortcut(&self, shortcut: Shortcut, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let is_on: bool = shortcut.is_on(cx);
        let is_changing: bool = self.changing.as_ref().is_some_and(|(changing, _)| *changing == shortcut);
        let row: Div = div().flex().items_center().gap(px(4.)).child(
            div()
                .id(("shortcut", index))
                .pr(px(6.))
                .child(checkbox("shortcut-box", is_on, false))
                .on_click(move |_, _, cx| shortcut.toggle(cx)),
        );
        if is_changing {
            let waiting: Div = div()
                .px(px(6.))
                .py(px(1.))
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(LINK))
                .text_size(SMALL_FONT_SIZE)
                .text_color(rgb(LINK))
                .child(tr("Press the new keys"))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.keep_keys(cx)));
            return row.child(waiting).into_any_element();
        }
        let keys: Div = render_keys(shortcut.shown_keys(cx), is_on);
        if !shortcut.can_change() { return row.child(keys.pl(px(3.))).into_any_element(); }
        row.child(
            keys.id(("keys", index))
                .p(px(2.))
                .rounded(px(5.))
                .border_1()
                .border_color(gpui::transparent_black())
                .hover(|style| style.border_color(rgb(LINK)))
                .tooltip(move |window, cx| tip(tr("Change the keys"), window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    logs::action(format_args!("Change the keys of {shortcut:?}"));
                    this.change_keys(shortcut, cx);
                })),
        )
        .when(shortcut.is_changed(cx), |row| {
            let keys: String = shortcut.keys().join(", ");
            let first: String = text!("Back to {keys}", keys);
            row.child(icon_button(("first-keys", index), "undo-2", first, true).on_click(move |_, window, cx| {
                refused(shortcut.restore(cx), window, cx);
            }))
        })
        .into_any_element()
    }
}

fn render_keys(keys: Vec<Cow<'static, str>>, is_on: bool) -> Div {
    div().flex().gap(px(5.)).children(keys.into_iter().map(|key| {
        div()
            .px(px(6.))
            .py(px(1.))
            .rounded(px(4.))
            .bg(rgb(CONTROL_HOVER))
            .text_size(SMALL_FONT_SIZE)
            .when(!is_on, |key| key.text_color(rgb(TEXT_FAINT)))
            .child(key)
    }))
}

/// Tells why a shortcut cannot have some keys. Returns whether it cannot.
fn refused(result: Result<(), Refusal>, window: &mut Window, cx: &mut App) -> bool {
    let Err(refusal) = result else { return false };
    let text: String = match refusal {
        Refusal::NotShortcut => tr("Hold Ctrl or Alt with a key, or press one from F1 to F12").into(),
        Refusal::Used => tr("Windows or the text fields already use these keys").into(),
        Refusal::Taken(other) => {
            let name: &str = tr(name_of(other));
            text!("“{name}” already has these keys", name)
        }
    };
    notify(text, true, window, cx);
    true
}

fn name_of(shortcut: Shortcut) -> &'static str {
    let mut topics = SHORTCUTS.iter().flat_map(|section| section.topics);
    let is_named = |topic: &&Topic| matches!(topic.keys, Keys::Chosen(other) if other == shortcut);
    topics.find(is_named).map_or("", |topic| topic.name)
}

impl Render for ShortcutsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut index: usize = 0;
        let mut sections: Vec<Div> = Vec::new();
        for section in SHORTCUTS {
            let topics: Vec<&Topic> = section.matching(&self.query);
            if topics.is_empty() { continue; }
            let title: Div = div().pb(px(5.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr(section.title));
            sections.push(div().flex().flex_col().gap(px(3.)).child(title).children(topics.into_iter().map(|topic| {
                index += 1;
                let keys: AnyElement = match topic.keys {
                    Keys::Chosen(shortcut) => self.render_shortcut(shortcut, index, cx),
                    // in line with the ones that have a box
                    Keys::Fixed(keys) => {
                        render_keys(keys.iter().map(|&key| key.into()).collect(), true).pl(px(29.)).into_any_element()
                    }
                };
                div()
                    .flex()
                    .items_center()
                    .min_h(px(26.))
                    .gap(px(12.))
                    .child(div().flex().flex_none().items_center().w(px(210.)).child(keys))
                    .child(div().flex_none().w(px(160.)).child(tr(topic.name)))
                    .child(div().flex_1().min_w_0().text_color(rgb(TEXT_DIM)).child(tr(topic.text)))
            })));
        }
        let explanation: &str = tr("Uncheck the shortcuts that you do not want, or click on their keys to change them.");
        let content = div()
            .id("shortcuts")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .pr(px(14.))
            .gap(px(20.))
            .child(div().text_color(rgb(TEXT_DIM)).child(explanation))
            .children(sections);
        div().relative().size_full().child(content).child(Scrollbar::vertical(&self.scroll))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mx_git_viewer::language::is_translated;

    #[test]
    fn topics_are_translated() {
        for section in SHORTCUTS {
            let texts = section.topics.iter().flat_map(|topic| [topic.name, topic.text]).filter(|text| !text.is_empty());
            for text in texts.chain([section.title]) {
                assert!(is_translated(text), "{text}");
            }
        }
    }

    #[test]
    fn shortcuts_are_found_by_their_keys_and_words() {
        let found = |query: &str| SHORTCUTS.iter().map(|section| section.matching(query).len()).sum::<usize>();
        assert_eq!(found("shift+f3"), 1);
        assert_eq!(found("shortcut shift+f3"), 1);
        assert_eq!(found("keyboard"), found(""));
        assert!(!has("nothing like this"));
    }
}
