//! The search of the viewer: one bar to find, one to replace, the same over every kind of text. What is on screen does
//! the finding, with a `SearchMatcher`; these bars only tell what to look for.

use super::layout::is_simple;
use super::theme::*;
use super::widgets::{button, field, field_toggle, icon_button, search_field, toolbar};
use gpui::{
    AppContext as _, Context, Div, Entity, EventEmitter, IntoElement, ParentElement as _, Pixels, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_base::input::SearchMatcher;
use gpui_component::Disableable as _;
use gpui_component::input::{InputEvent, InputState, Rope};

const FIELD_WIDTH: Pixels = px(420.);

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

pub struct SearchBar {
    words: Entity<InputState>,
    replacement: Entity<InputState>,
    criteria: Criteria,
    found: Found,
    /// The text can be edited.
    can_replace: bool,
    /// The second bar was asked for.
    is_replacing: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SearchEvent> for SearchBar {}

impl SearchBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let words: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let replacement: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).placeholder("Replace with"));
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
            _subscriptions: subscriptions,
        }
    }

    pub fn criteria(&self) -> &Criteria {
        &self.criteria
    }

    pub fn replacement(&self, cx: &gpui::App) -> String {
        self.replacement.read(cx).value().to_string()
    }

    /// Puts the cursor in the bar, with the words to look for if there are some.
    pub fn focus(&mut self, words: Option<String>, is_replacing: bool, window: &mut Window, cx: &mut Context<Self>) {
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
    pub fn show(&mut self, found: Found, can_replace: bool, cx: &mut Context<Self>) {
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

    fn render_options(&self, cx: &mut Context<Self>) -> Div {
        let Criteria { has_case, is_whole_word, is_pattern, .. } = self.criteria;
        let is_simple: bool = is_simple(cx);
        // an option that is on stays there to be turned off
        let is_shown = |is_on: bool| is_on || !is_simple;
        div()
            .flex()
            .gap(px(2.))
            // as far from the side as from the top and bottom of the field
            .mr(px(-10.))
            .when(is_shown(has_case), |options| {
                options.child(field_toggle("search-case", "case-sensitive", "Match case", has_case).on_click(
                    cx.listener(|this, _, _, cx| this.change(|criteria| criteria.has_case = !criteria.has_case, cx)),
                ))
            })
            .when(is_shown(is_whole_word), |options| {
                options.child(field_toggle("search-words", "whole-word", "Whole words", is_whole_word).on_click(
                    cx.listener(|this, _, _, cx| this.change(|criteria| criteria.is_whole_word = !criteria.is_whole_word, cx)),
                ))
            })
            .when(is_shown(is_pattern), |options| {
                options.child(field_toggle("search-regex", "regex", "Regular expression", is_pattern).on_click(
                    cx.listener(|this, _, _, cx| this.change(|criteria| criteria.is_pattern = !criteria.is_pattern, cx)),
                ))
            })
    }

    fn render_search(&self, cx: &mut Context<Self>) -> Div {
        let Found { current, count, is_invalid } = self.found;
        let has_words: bool = !self.criteria.words.is_empty();
        let label: String = match current {
            _ if !has_words => String::new(),
            _ if is_invalid => "Not a valid expression".into(),
            Some(current) => format!("{current} of {count}"),
            None => "No results".into(),
        };
        let glyph: &str = if self.is_replacing { "chevron-down" } else { "chevron-right" };
        toolbar()
            .overflow_hidden()
            .when(self.can_replace, |bar| {
                bar.child(icon_button("toggle-replace", glyph, "Replace (Ctrl+R)", true).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.is_replacing = !this.is_replacing;
                        cx.notify();
                    },
                )))
            })
            .child(self.field_box().child(search_field(&self.words).suffix(self.render_options(cx))))
            .child(
                icon_button("previous-match", "arrow-up", "Previous match (Shift+F3)", current.is_some())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SearchEvent::Step { is_back: true }))),
            )
            .child(
                icon_button("next-match", "arrow-down", "Next match (F3)", current.is_some())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SearchEvent::Step { is_back: false }))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .px(px(4.))
                    .text_color(rgb(if has_words && current.is_none() { RED } else { TEXT_DIM }))
                    .child(label),
            )
            .child(
                icon_button("close-search", "x", "Close (Esc)", true)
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
                button("replace", "Replace")
                    .outline()
                    .disabled(!has_match)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SearchEvent::Replace))),
            )
            .child(
                button("replace-all", "Replace all")
                    .outline()
                    .disabled(!has_match)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SearchEvent::ReplaceAll))),
            )
    }

    fn field_box(&self) -> Div {
        div().w(FIELD_WIDTH).min_w(px(140.))
    }
}

impl Render for SearchBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .font_family(UI_FONT)
            .child(self.render_search(cx))
            .when(self.can_replace && self.is_replacing, |bars| bars.child(self.render_replace(cx)))
    }
}
