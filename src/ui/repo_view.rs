use super::branches_panel::BranchesPanel;
use super::commit_panel::CommitPanel;
use super::details_panel::DetailsPanel;
use super::diff_panel::DiffPanel;
use super::log_panel::LogPanel;
use super::model::{ModelEvent, RepoModel};
use super::theme::*;
use super::widgets::{file_icon, icon};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::notification::Notification;
use gpui_component::tooltip::Tooltip;
use gpui_component::{WindowExt as _, h_resizable, resizable_panel};

pub struct RepoView {
    pub model: Entity<RepoModel>,
    log: Entity<LogPanel>,
    branches: Entity<BranchesPanel>,
    details: Entity<DetailsPanel>,
    commit: Entity<CommitPanel>,
    diff: Option<Entity<DiffPanel>>,
    is_diff_shown: bool,
    has_commit_panel: bool,
    has_branches: bool,
    focus: FocusHandle,
    _subscription: Subscription,
}

impl RepoView {
    pub fn new(model: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription: Subscription = cx.subscribe_in(&model, window, |this, _, event, window, cx| match event {
            ModelEvent::OpenDiff { source, change } => {
                match &this.diff {
                    Some(diff) => diff.update(cx, |diff, cx| diff.show(source.clone(), change.clone(), cx)),
                    None => {
                        let model: Entity<RepoModel> = this.model.clone();
                        this.diff = Some(cx.new(|cx| DiffPanel::new(model, source.clone(), change.clone(), cx)));
                    }
                }
                this.is_diff_shown = true;
                cx.notify();
            }
            ModelEvent::Reveal => {
                this.is_diff_shown = false;
                cx.notify();
            }
            ModelEvent::Notice { message, is_error } => {
                let notification: Notification =
                    if *is_error { Notification::error(message.clone()) } else { Notification::info(message.clone()) };
                window.push_notification(notification, cx);
            }
            _ => {}
        });
        Self {
            log: cx.new(|cx| LogPanel::new(model.clone(), window, cx)),
            branches: cx.new(|cx| BranchesPanel::new(model.clone(), window, cx)),
            details: cx.new(|cx| DetailsPanel::new(model.clone(), cx)),
            commit: cx.new(|cx| CommitPanel::new(model.clone(), window, cx)),
            model,
            diff: None,
            is_diff_shown: false,
            has_commit_panel: true,
            has_branches: true,
            focus: cx.focus_handle(),
            _subscription: subscription,
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke: &gpui::Keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "f" if keystroke.modifiers.secondary(cx) => {
                self.is_diff_shown = false;
                self.log.update(cx, |log, cx| log.focus_search(window, cx));
            }
            "f5" => self.model.update(cx, |model, cx| model.refresh(cx)),
            "escape" if self.is_diff_shown => self.is_diff_shown = false,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn rail_button(&self, id: &'static str, glyph: &str, tooltip: &'static str, is_on: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .flex()
            .size(px(32.))
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .when(is_on, |button| button.bg(rgb(ACCENT)))
            .when(!is_on, |button| button.hover(|style| style.bg(rgb(0x393b40))))
            .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
            .child(icon(glyph, px(18.), rgb(if is_on { 0xffffff } else { TEXT })))
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = |id: &'static str, is_active: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(26.))
                .px(px(9.))
                .rounded(px(6.))
                .border_1()
                .map(|tab| {
                    if is_active {
                        tab.bg(rgb(TAB_ACTIVE)).border_color(rgb(0x35538f))
                    } else {
                        tab.border_color(gpui::transparent_black()).hover(|style| style.bg(rgb(0x2b2d30)))
                    }
                })
        };
        let diff_tab: Option<AnyElement> = self.diff.as_ref().map(|diff| {
            let change = &diff.read(cx).change;
            tab("diff-tab", self.is_diff_shown)
                .child(file_icon(change))
                .child(div().max_w(px(260.)).truncate().child(change.file_name().to_owned()))
                .child(
                    div()
                        .id("close-diff")
                        .rounded(px(3.))
                        .hover(|style| style.bg(rgb(0x43454a)))
                        .child(icon("x", px(13.), rgb(TEXT_DIM)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.diff = None;
                            this.is_diff_shown = false;
                            cx.notify();
                        })),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.is_diff_shown = true;
                    cx.notify();
                }))
                .into_any_element()
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(40.))
            .px(px(14.))
            .gap(px(6.))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(div().pr(px(10.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Git"))
            .child(tab("log-tab", !self.is_diff_shown).child("Log").on_click(cx.listener(|this, _, _, cx| {
                this.is_diff_shown = false;
                cx.notify();
            })))
            .children(diff_tab)
    }
}

fn island() -> gpui::Div {
    div().flex().flex_col().size_full().overflow_hidden().rounded(px(9.)).bg(rgb(ISLAND))
}

impl Focusable for RepoView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for RepoView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let log = h_resizable("log-layout")
            .child(
                resizable_panel()
                    .size(px(220.))
                    .size_range(px(140.)..px(500.))
                    .visible(self.has_branches)
                    .child(self.branches.clone()),
            )
            .child(resizable_panel().child(self.log.clone()))
            .child(resizable_panel().size(px(320.)).size_range(px(200.)..px(700.)).child(self.details.clone()));
        let content: AnyElement = match &self.diff {
            Some(diff) if self.is_diff_shown => diff.clone().into_any_element(),
            _ => log.into_any_element(),
        };
        let main = island().child(self.render_tabs(cx)).child(div().flex_1().min_h_0().child(content));
        div()
            .flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_center()
                    .w(px(44.))
                    .pt(px(4.))
                    .gap(px(8.))
                    .child(
                        self.rail_button("toggle-commit", "git-commit-horizontal", "Commit", self.has_commit_panel).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.has_commit_panel = !this.has_commit_panel;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(self.rail_button("toggle-branches", "git-branch", "Branches", self.has_branches).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.has_branches = !this.has_branches;
                            cx.notify();
                        }),
                    )),
            )
            .child(
                div().flex_1().min_w_0().h_full().pb(px(6.)).pr(px(6.)).child(
                    h_resizable("main-layout")
                        .child(
                            resizable_panel()
                                .size(px(350.))
                                .size_range(px(260.)..px(700.))
                                .visible(self.has_commit_panel)
                                .child(div().size_full().pr(px(5.)).child(island().child(self.commit.clone()))),
                        )
                        .child(resizable_panel().child(main)),
                ),
            )
    }
}
