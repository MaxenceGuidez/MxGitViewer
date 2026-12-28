use super::git_updates::GitUpdates;
use super::theme::*;
use super::widgets::{empty_state, icon, search_field};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::WindowExt as _;
use gpui_component::input::InputState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Git,
}

impl Page {
    const ALL: [Self; 1] = [Self::Git];

    fn name(self) -> &'static str {
        match self {
            Self::Git => "Git",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Git => "git-branch",
        }
    }

    /// What the search finds the page by, in lowercase.
    fn keywords(self) -> &'static str {
        match self {
            Self::Git => "git version update release installer download",
        }
    }

    fn matches(self, query: &str) -> bool {
        query.to_lowercase().split_whitespace().all(|word| self.keywords().contains(word))
    }
}

/// Pages on the left with a search field above, content on the right.
pub struct SettingsDialog {
    search: Entity<InputState>,
    page: Page,
    updates: Entity<GitUpdates>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsDialog {
    pub fn open(updates: Entity<GitUpdates>, window: &mut Window, cx: &mut App) {
        updates.update(cx, GitUpdates::reopen);
        let dialog: Entity<Self> = cx.new(|cx| {
            let search: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
            let subscriptions: Vec<Subscription> =
                vec![cx.observe(&search, |_, _, cx| cx.notify()), cx.observe(&updates, |_, _, cx| cx.notify())];
            Self { search, page: Page::Git, updates, _subscriptions: subscriptions }
        });
        window.open_dialog(cx, move |view, _, _| {
            view.title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Settings"))
                .w(px(980.))
                .margin_top(px(70.))
                .bg(rgb(RAISED))
                // enter belongs to the search field
                .on_ok(|_, _, _| false)
                .child(dialog.clone())
        });
    }

    fn render_entry(&self, page: Page, cx: &mut Context<Self>) -> AnyElement {
        let is_shown: bool = page == self.page;
        let has_notice: bool = match page {
            Page::Git => self.updates.read(cx).needs_attention(),
        };
        div()
            .id(page.name())
            .flex()
            .flex_none()
            .items_center()
            .h(CONTROL_HEIGHT)
            .px(px(10.))
            .gap(px(8.))
            .rounded(CONTROL_RADIUS)
            .when(is_shown, |row| row.bg(rgb(SELECTION)))
            .when(!is_shown, |row| row.hover(|style| style.bg(rgb(CONTROL_HOVER))))
            .child(icon(page.icon(), px(15.), rgb(TEXT_DIM)))
            .child(div().flex_1().child(page.name()))
            .when(has_notice, |row| row.child(notice_dot()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.page = page;
                cx.notify();
            }))
            .into_any_element()
    }
}

/// Mark of something new to see.
pub fn notice_dot() -> gpui::Div {
    div().flex_none().size(px(8.)).rounded_full().bg(rgb(ACCENT))
}

impl Render for SettingsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query: String = self.search.read(cx).value().to_string();
        let found: Vec<Page> = Page::ALL.into_iter().filter(|page| page.matches(&query)).collect();
        // the search leads to the first page it finds
        if let (false, Some(first)) = (found.contains(&self.page), found.first()) {
            self.page = *first;
        }
        let content: AnyElement = match self.page {
            _ if found.is_empty() => empty_state("Nothing found").into_any_element(),
            Page::Git => self.updates.clone().into_any_element(),
        };
        let entries: Vec<AnyElement> = found.iter().map(|&page| self.render_entry(page, cx)).collect();
        div()
            .flex()
            .h(px(560.))
            .pt(px(6.))
            .gap(px(16.))
            .occlude()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(190.))
                    .gap(px(4.))
                    .child(div().pb(px(6.)).child(search_field(&self.search)))
                    .children(entries),
            )
            .child(div().flex_none().w(px(1.)).h_full().bg(rgb(CONTROL_BORDER)))
            .child(div().flex_1().min_w_0().h_full().child(content))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_found_by_what_they_contain() {
        assert!(Page::Git.matches(""));
        assert!(Page::Git.matches("Git upd"));
        assert!(!Page::Git.matches("git theme"));
    }
}
