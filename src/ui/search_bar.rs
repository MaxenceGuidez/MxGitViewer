//! The search of the viewer: one bar to find, one to replace, the same over every kind of text. Each text on screen has
//! its own, and does the finding with a `SearchMatcher`: it only has to be `Searchable`.

use super::layout::is_simple;
use super::motion::Slide;
use super::shortcuts::Shortcut;
use super::theme::*;
use super::widgets::{button, field, field_toggle, icon_button, hinted, search_field, toolbar};
use gpui::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, IntoElement, KeyDownEvent, Keystroke, ParentElement as _, Pixels, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::SearchMatcher;
use gpui_component::Disableable as _;
use gpui_component::input::{InputEvent, InputState, Rope};
use mx_git_viewer::language::{later, tr};
use mx_git_viewer::text;

const FIELD_WIDTH: Pixels = px(420.);
/// A longer selection is not something to look for.
const MAX_WORDS: usize = 200;

/// What to look for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Criteria {
    pub words: String,
    pub has_case: bool,
    pub is_whole_word: bool,
    pub is_pattern: bool,
}

impl Criteria {
    /// Looks for it in a text. The current match keeps its rank.
    pub fn find(&self, matcher: &mut SearchMatcher, text: &Rope) {
        let rank: usize = matcher.current_match_index();
        matcher.set_regex(self.is_pattern);
        matcher.set_whole_word(self.is_whole_word);
        matcher.update(text);
        matcher.update_query(&self.words, !self.has_case);
        for _ in 0..rank.min(matcher.len().saturating_sub(1)) {
            matcher.next();
        }
    }
}

/// Buttons at the end of the field, for how its words are looked for.
pub fn criteria_toggles(criteria: &Criteria, is_simple: bool, change: impl Fn(fn(&mut Criteria), &mut App) + Clone + 'static) -> Div {
    type Change = fn(&mut Criteria);
    let toggles: [(&'static str, &str, &'static str, bool, Change); 3] = [
        ("search-case", "case-sensitive", tr("Match case"), criteria.has_case, |criteria| criteria.has_case = !criteria.has_case),
        ("search-words", "whole-word", tr("Whole words"), criteria.is_whole_word, |criteria| {
            criteria.is_whole_word = !criteria.is_whole_word;
        }),
        ("search-regex", "regex", tr("Regular expression"), criteria.is_pattern, |criteria| {
            criteria.is_pattern = !criteria.is_pattern;
        }),
    ];
    // an option that is on stays there to be turned off
    let shown = toggles.into_iter().filter(|(.., is_on, _)| *is_on || !is_simple);
    div()
        .flex()
        .gap(px(2.))
        // as far from the side as from the top and bottom of the field
        .mr(px(-10.))
        .children(shown.map(|(id, glyph, name, is_on, toggle)| {
            let change = change.clone();
            field_toggle(id, glyph, name, is_on).on_click(move |_, _, cx| change(toggle, cx))
        }))
}

/// How it went, for the counter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// Rank of the current match, from one. None without any match.
    current: Option<usize>,
    count: usize,
    is_invalid: bool,
}

impl Found {
    pub fn of(matcher: &SearchMatcher) -> Self {
        let current: Option<usize> = matcher.current().map(|index| index + 1);
        Self { current, count: matcher.len(), is_invalid: matcher.is_invalid() }
    }
}

pub enum SearchEvent {
    /// There is something else to look for.
    Changed,
    Step { is_back: bool },
    Replace,
    ReplaceAll,
    Closed,
}

/// Search of a text. Its bar is kept once closed, for the next time.
#[derive(Default)]
pub struct Finder {
    bar: Option<(Entity<SearchBar>, Subscription)>,
    is_open: bool,
    slide: Slide,
}

impl Finder {
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// Bar to search with.
    pub fn bar(&self) -> Option<&Entity<SearchBar>> {
        self.bar.as_ref().map(|(bar, _)| bar).filter(|_| self.is_open)
    }

    /// Room of the bar, even on its way in and out.
    pub fn height(&self, cx: &App) -> Pixels {
        let part: f32 = self.slide.aim(self.is_open, cx);
        self.bar.as_ref().map_or(px(0.), |(bar, _)| bar.read(cx).height(cx) * part)
    }

    /// The bar comes down from the top, and pushes the text.
    pub fn render(&self, window: &Window, cx: &App) -> Option<Div> {
        let part: f32 = self.slide.toward(self.is_open, window, cx);
        let (bar, _) = self.bar.as_ref().filter(|_| part > 0.)?;
        let height: Pixels = bar.read(cx).height(cx);
        let place: Div = div().relative().flex_none().w_full().h(height * part).overflow_hidden();
        Some(place.child(div().absolute().bottom_0().left_0().right_0().h(height).child(bar.clone())))
    }
}

/// Text with a search of its own.
pub trait Searchable: Sized + 'static {
    fn finder(&mut self) -> &mut Finder;

    fn selected_words(&self, cx: &App) -> Option<String>;

    /// Looks again in the text, from the place on screen when something else `is_new`.
    fn find(&mut self, criteria: &Criteria, is_new: bool, cx: &mut Context<Self>);

    fn go_to_next(&mut self, is_back: bool, cx: &mut Context<Self>);

    fn found(&self, cx: &App) -> Found;

    /// Leaves the text without any match, and takes the focus back.
    fn end_search(&mut self, window: &mut Window, cx: &mut Context<Self>);

    /// Whether the text can be edited.
    fn can_replace(&self) -> bool {
        false
    }

    fn replace(&mut self, _replacement: &str, _is_all: bool, _window: &mut Window, _cx: &mut Context<Self>) {}

    fn open_search(&mut self, is_replacing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let words: Option<String> =
            self.selected_words(cx).filter(|words| words.len() <= MAX_WORDS && !words.contains('\n'));
        if self.finder().bar.is_none() {
            let bar: Entity<SearchBar> = cx.new(|cx| SearchBar::new(window, cx));
            let events: Subscription = cx.subscribe_in(&bar, window, Self::on_search);
            self.finder().bar = Some((bar, events));
        }
        self.finder().is_open = true;
        if let Some(bar) = self.finder().bar().cloned() {
            bar.update(cx, |bar, cx| bar.focus(words, is_replacing, window, cx));
        }
        self.search_again(true, cx);
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finder().is_open = false;
        self.end_search(window, cx);
        cx.notify();
    }

    fn search_again(&mut self, is_new: bool, cx: &mut Context<Self>) {
        let Some(bar) = self.finder().bar().cloned() else { return };
        let criteria: Criteria = bar.read(cx).criteria().clone();
        self.find(&criteria, is_new, cx);
        self.show_found(cx);
    }

    /// Tells the bar how the search went.
    fn show_found(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = self.finder().bar().cloned() else { return };
        let (found, can_replace): (Found, bool) = (self.found(cx), self.can_replace());
        bar.update(cx, |bar, cx| bar.show(found, can_replace, cx));
        cx.notify();
    }

    fn step(&mut self, is_back: bool, cx: &mut Context<Self>) {
        if self.finder().is_open {
            self.go_to_next(is_back, cx);
            self.show_found(cx);
        } else {
            // the last search goes on
            self.finder().is_open = true;
            self.search_again(true, cx);
        }
    }

    fn on_search(&mut self, bar: &Entity<SearchBar>, event: &SearchEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            SearchEvent::Changed => self.search_again(true, cx),
            SearchEvent::Step { is_back } => self.step(*is_back, cx),
            SearchEvent::Replace | SearchEvent::ReplaceAll => {
                if !self.can_replace() { return; }
                let replacement: String = bar.read(cx).replacement(cx);
                self.replace(&replacement, matches!(event, SearchEvent::ReplaceAll), window, cx);
                self.show_found(cx);
            }
            SearchEvent::Closed => self.close_search(window, cx),
        }
    }

    /// Keys of the search, for the whole section of the text.
    fn on_search_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke: &Keystroke = &event.keystroke;
        if keystroke.key == "escape" && self.finder().is_open {
            self.close_search(window, cx);
        } else if Shortcut::Results.is_pressed(keystroke, cx) && self.finder().bar.is_some() {
            self.step(keystroke.modifiers.shift, cx);
        } else if Shortcut::Replace.is_pressed(keystroke, cx) && self.can_replace() {
            self.open_search(true, window, cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }
}

pub struct SearchBar {
    words: Entity<InputState>,
    replacement: Entity<InputState>,
    criteria: Criteria,
    found: Found,
    /// The text can be edited.
    can_replace: bool,
    /// The second bar was asked for.
    is_replacing: bool,
    replacing: Slide,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SearchEvent> for SearchBar {}

impl SearchBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let words: Entity<InputState> = cx.new(|cx| hinted(later("Search"), window, cx));
        let replacement: Entity<InputState> = cx.new(|cx| hinted(later("Replace with"), window, cx));
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe(&words, |this, words, event, cx| match event {
                InputEvent::Change => {
                    let words: String = words.read(cx).value().to_string();
                    this.change(|criteria| criteria.words = words, cx);
                }
                InputEvent::PressEnter { shift, .. } => cx.emit(SearchEvent::Step { is_back: *shift }),
                _ => {}
            }),
            cx.subscribe(&replacement, |_, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    cx.emit(SearchEvent::Replace);
                }
            }),
        ];
        Self {
            words,
            replacement,
            criteria: Criteria::default(),
            found: Found::default(),
            can_replace: false,
            is_replacing: false,
            replacing: Slide::default(),
            _subscriptions: subscriptions,
        }
    }

    fn criteria(&self) -> &Criteria {
        &self.criteria
    }

    fn has_replacement(&self) -> bool {
        self.can_replace && self.is_replacing
    }

    fn height(&self, cx: &App) -> Pixels {
        TOOLBAR_HEIGHT * (1. + self.replacing.aim(self.has_replacement(), cx))
    }

    fn replacement(&self, cx: &App) -> String {
        self.replacement.read(cx).value().to_string()
    }

    /// Puts the cursor in the bar, with the words to look for if there are some.
    fn focus(&mut self, words: Option<String>, is_replacing: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.is_replacing |= is_replacing;
        self.words.update(cx, |input, cx| {
            if let Some(words) = &words {
                input.set_value(words.clone(), window, cx);
            }
            input.focus(window, cx);
            let end: usize = input.value().len();
            input.set_selected_range(0..end, cx);
        });
        if let Some(words) = words {
            self.change(|criteria| criteria.words = words, cx);
        }
        cx.notify();
    }

    /// Tells what was found, and whether it can be replaced.
    fn show(&mut self, found: Found, can_replace: bool, cx: &mut Context<Self>) {
        if (self.found, self.can_replace) == (found, can_replace) { return; }
        (self.found, self.can_replace) = (found, can_replace);
        cx.notify();
    }

    fn change(&mut self, change: impl FnOnce(&mut Criteria), cx: &mut Context<Self>) {
        let old: Criteria = self.criteria.clone();
        change(&mut self.criteria);
        if self.criteria == old { return; }
        cx.emit(SearchEvent::Changed);
        cx.notify();
    }

    fn render_search(&self, cx: &mut Context<Self>) -> Div {
        let Found { current, count, is_invalid } = self.found;
        let has_words: bool = !self.criteria.words.is_empty();
        let view: Entity<Self> = cx.entity();
        let toggles: Div =
            criteria_toggles(&self.criteria, is_simple(cx), move |change, cx| view.update(cx, |bar, cx| bar.change(change, cx)));
        let label: String = match current {
            _ if !has_words => String::new(),
            _ if is_invalid => tr("Not a valid expression").into(),
            Some(current) => text!("{current} of {count}", current, count),
            None => tr("No results").into(),
        };
        let glyph: &str = if self.is_replacing { "chevron-down" } else { "chevron-right" };
        toolbar()
            .overflow_hidden()
            .when(self.can_replace, |bar| {
                bar.child(icon_button("toggle-replace", glyph, tr("Replace (Ctrl+R)"), true).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.is_replacing = !this.is_replacing;
                        cx.notify();
                    },
                )))
            })
            .child(self.field_box().child(search_field(&self.words).suffix(toggles)))
            .child(
                icon_button("previous-match", "arrow-up", tr("Previous match (Shift+F3)"), current.is_some())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SearchEvent::Step { is_back: true }))),
            )
            .child(
                icon_button("next-match", "arrow-down", tr("Next match (F3)"), current.is_some())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SearchEvent::Step { is_back: false }))),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(4.))
                    .text_color(rgb(if has_words && current.is_none() { RED } else { TEXT_DIM }))
                    .child(label),
            )
            .child(div().flex_1())
            .child(
                icon_button("close-search", "x", tr("Close (Esc)"), true)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SearchEvent::Closed))),
            )
    }

    fn render_replace(&self, cx: &mut Context<Self>) -> Div {
        let has_match: bool = self.found.current.is_some();
        toolbar()
            .overflow_hidden()
            // under the field above
            .child(div().flex_none().size(CONTROL_HEIGHT))
            .child(self.field_box().child(field(&self.replacement)))
            .child(
                button("replace", tr("Replace"))
                    .outline()
                    .disabled(!has_match)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SearchEvent::Replace))),
            )
            .child(
                button("replace-all", tr("Replace all"))
                    .outline()
                    .disabled(!has_match)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SearchEvent::ReplaceAll))),
            )
    }

    fn field_box(&self) -> Div {
        // gives its room up before the others
        div().w(FIELD_WIDTH).min_w(px(120.))
    }
}

impl Render for SearchBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let part: f32 = self.replacing.toward(self.has_replacement(), window, cx);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .font_family(UI_FONT)
            .child(self.render_search(cx))
            .when(part > 0., |bars| {
                bars.child(div().flex_none().h(TOOLBAR_HEIGHT * part).overflow_hidden().child(self.render_replace(cx)))
            })
    }
}
