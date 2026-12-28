use super::git_updates::GitUpdates;
use super::layout::{SharedLayout, appearance, update_appearance, update_layout};
use super::theme::*;
use super::prompt::{self, Prompt};
use super::widgets::{button, closes_from_title_bar, empty_state, icon, search_field};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px, relative, rgb,
};
use gpui_component::WindowExt as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::InputState;
use mx_git_viewer::settings::{ActionsPlace, Appearance, Layout, RepositorySwitcher};
use std::rc::Rc;

const ERASE_WARNING: &str = "These are deleted for good:\n\n\
    • settings, and the list of open repositories\n\
    • history caches\n\
    • changelists of the repositories without a JetBrains project, and edits waiting for your IDE\n\n\
    Repositories, their files, commits and JetBrains changelists are left alone.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Appearance,
    Git,
    Reset,
}

impl Page {
    const ALL: [Self; 3] = [Self::Appearance, Self::Git, Self::Reset];

    fn name(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Git => "Git",
            Self::Reset => "Reset",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Appearance => "palette",
            Self::Git => "git-branch",
            Self::Reset => "rotate-ccw",
        }
    }

    /// What the search finds the page by, in lowercase.
    fn keywords(self) -> &'static str {
        match self {
            Self::Appearance => "appearance design interface simple simplified complete mode layout repositories repository tabs menu dropdown git actions center right panels size shared same own",
            Self::Git => "git version update release installer download",
            Self::Reset => "reset restore default clear erase delete all data cache settings",
        }
    }

    fn matches(self, query: &str) -> bool {
        query.to_lowercase().split_whitespace().all(|word| self.keywords().contains(word))
    }
}

type Erase = dyn Fn(&mut Window, &mut App);

/// Pages on the left with a search field above, content on the right.
pub struct SettingsDialog {
    search: Entity<InputState>,
    page: Page,
    updates: Entity<GitUpdates>,
    on_erase: Rc<Erase>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsDialog {
    pub fn open(
        updates: Entity<GitUpdates>,
        window: &mut Window,
        cx: &mut App,
        on_erase: impl Fn(&mut Window, &mut App) + 'static,
    ) {
        updates.update(cx, GitUpdates::reopen);
        let dialog: Entity<Self> = cx.new(|cx| {
            let search: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
            let subscriptions: Vec<Subscription> =
                vec![
                cx.observe(&search, |_, _, cx| cx.notify()),
                cx.observe(&updates, |_, _, cx| cx.notify()),
                cx.observe_global::<SharedLayout>(|_, cx| cx.notify()),
            ];
            // a notice leads to its page
            let page: Page = if updates.read(cx).needs_attention() { Page::Git } else { Page::Appearance };
            Self { search, page, updates, on_erase: Rc::new(on_erase), _subscriptions: subscriptions }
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
            Page::Appearance | Page::Reset => false,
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

    fn render_reset(&self) -> AnyElement {
        let on_erase: Rc<Erase> = self.on_erase.clone();
        let section = |title: &'static str, text: &'static str, button: Button| {
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(10.))
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                .child(div().text_color(rgb(TEXT_DIM)).child(text))
                .child(button)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(26.))
            .child(section(
                "Default settings",
                "Appearance, place and size of the panels go back to what they were at first. Repositories stay open.",
                button("reset", "Reset to defaults").outline().on_click(|_, window, cx| {
                    let prompt: Prompt = Prompt::new("Reset to defaults?", "Reset")
                        .message("Appearance, place and size of the panels go back to what they were at first.");
                    prompt::open(prompt, window, cx, |_, _, cx| {
                        update_appearance(cx, |appearance| *appearance = Appearance::default());
                        update_layout(cx, |layout| *layout = Layout::default());
                    });
                }),
            ))
            .child(section(
                "All data",
                "Starts over as if MxGitViewer had never been opened. Your repositories, their files and their commits are left alone.",
                button("erase", "Clear everything").danger().on_click(move |_, window, cx| {
                    let on_erase: Rc<Erase> = on_erase.clone();
                    let prompt: Prompt = Prompt::new("Clear everything?", "Clear everything")
                        .message(ERASE_WARNING)
                        .danger();
                    prompt::open(prompt, window, cx, move |_, window, cx| {
                        let on_erase: Rc<Erase> = on_erase.clone();
                        window.defer(cx, move |window, cx| {
                            window.close_all_dialogs(cx);
                            on_erase(window, cx);
                        });
                    });
                }),
            ))
            .into_any_element()
    }
}

fn render_appearance(cx: &App) -> AnyElement {
    let (switcher, place): (RepositorySwitcher, ActionsPlace) =
        (appearance(cx).repository_switcher, appearance(cx).actions_place);
    let Appearance { has_own_layouts, is_simple, .. } = appearance(cx);
    let block = |width: f32, color: u32| div().flex_none().h(px(8.)).w(px(width)).rounded(px(3.)).bg(rgb(color));
    let bar = || div().flex().items_center().size_full().px(px(10.)).gap(px(5.));
    let actions = || div().flex().gap(px(5.)).children([ACCENT; 3].map(|color| block(22., color)));
    let section = |title: &'static str, choices: [AnyElement; 2]| {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
            .child(div().flex().gap(px(14.)).children(choices))
    };
    div()
        .id("appearance")
        .flex()
        .flex_col()
        .size_full()
        .overflow_y_scroll()
        .gap(px(22.))
        .child(section("Interface (Ctrl+Shift+M)", [
            choice("Complete", !is_simple, |cx| {
                update_appearance(cx, |appearance| appearance.is_simple = false);
            })
            .child(hint("Every tool of Git and of your changelists"))
            .into_any_element(),
            choice("Simple", is_simple, |cx| {
                update_appearance(cx, |appearance| appearance.is_simple = true);
            })
            .child(hint("Commit, pull, push and rollback"))
            .into_any_element(),
        ]))
        .child(section("Repositories", [
            choice("Tabs", switcher == RepositorySwitcher::Tabs, |cx| {
                update_appearance(cx, |appearance| appearance.repository_switcher = RepositorySwitcher::Tabs);
            })
            .child(preview(bar().child(block(44., ACCENT)).children([block(44., TEXT_FAINT), block(44., TEXT_FAINT)])))
            .into_any_element(),
            choice("Dropdown", switcher == RepositorySwitcher::Menu, |cx| {
                update_appearance(cx, |appearance| appearance.repository_switcher = RepositorySwitcher::Menu);
            })
            .child(preview(bar().child(block(60., ACCENT)).child(icon("chevron-down", px(12.), rgb(TEXT_DIM)))))
            .into_any_element(),
        ]))
        .child(section("Git actions", [
            choice("Center", place == ActionsPlace::Center, |cx| {
                update_appearance(cx, |appearance| appearance.actions_place = ActionsPlace::Center);
            })
            .child(preview(bar().justify_center().child(actions())))
            .into_any_element(),
            choice("Right", place == ActionsPlace::Right, |cx| {
                update_appearance(cx, |appearance| appearance.actions_place = ActionsPlace::Right);
            })
            .child(preview(bar().justify_end().child(actions())))
            .into_any_element(),
        ]))
        .child(section("Open panels and their sizes", [
            choice("Same for every repository", !has_own_layouts, |cx| {
                update_appearance(cx, |appearance| appearance.has_own_layouts = false);
            })
            .child(div().flex().gap(px(8.)).children([miniature(0.35, 0.), miniature(0.35, 0.)]))
            .into_any_element(),
            choice("Own to each repository", has_own_layouts, |cx| {
                update_appearance(cx, |appearance| appearance.has_own_layouts = true);
            })
            .child(div().flex().gap(px(8.)).children([miniature(0.35, 0.), miniature(0.2, 0.45)]))
            .into_any_element(),
        ]))
        .into_any_element()
}

/// Window in miniature, with a panel on the left and one at the bottom.
fn miniature(left: f32, bottom: f32) -> Div {
    let block = || div().rounded(px(2.)).bg(rgb(TEXT_FAINT));
    div()
        .flex()
        .flex_col()
        .flex_1()
        .h(px(46.))
        .p(px(5.))
        .gap(px(3.))
        .rounded(px(5.))
        .bg(rgb(WINDOW))
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .gap(px(3.))
                .child(block().h_full().w(relative(left)).bg(rgb(ACCENT)))
                .child(block().h_full().flex_1()),
        )
        .when(bottom > 0., |window| window.child(block().w_full().h(relative(bottom)).bg(rgb(ACCENT))))
}

fn hint(text: &'static str) -> Div {
    div().text_size(SMALL_FONT_SIZE).text_color(rgb(TEXT_DIM)).child(text)
}

/// Title bar in miniature.
fn preview(bar: Div) -> Div {
    div().h(px(30.)).w_full().rounded(px(5.)).bg(rgb(WINDOW)).child(bar)
}

/// Option of a setting, shown as a card with its preview.
fn choice(label: &'static str, is_on: bool, pick: fn(&mut App)) -> Stateful<Div> {
    div()
        .id(label)
        .flex()
        .flex_col()
        .w(px(250.))
        .p(px(10.))
        .gap(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(if is_on { ACCENT } else { CONTROL_BORDER }))
        .when(!is_on, |card| card.hover(|style| style.bg(rgb(CONTROL_HOVER))))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(16.))
                .child(label)
                .when(is_on, |row| row.child(icon("check", px(14.), rgb(LINK)))),
        )
        .on_click(move |_, _, cx| pick(cx))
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
            Page::Appearance => render_appearance(cx),
            Page::Git => self.updates.clone().into_any_element(),
            Page::Reset => self.render_reset(),
        };
        let entries: Vec<AnyElement> = found.iter().map(|&page| self.render_entry(page, cx)).collect();
        div()
            .flex()
            .h(px(560.))
            .pt(px(6.))
            .gap(px(16.))
            .occlude()
            .child(closes_from_title_bar())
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
        assert!(Page::Appearance.matches("repositories drop"));
    }
}
