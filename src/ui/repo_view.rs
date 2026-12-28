use super::branches_panel::BranchesPanel;
use super::commit_panel::CommitPanel;
use super::details_panel::DetailsPanel;
use super::diff_panel::DiffPanel;
use super::files_panel::FilesPanel;
use super::log_panel::{BranchesToggled, LogPanel};
use super::model::{Document, ModelEvent, RepoModel};
use super::theme::*;
use super::widgets::{empty_state, file_icon, icon};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::notification::Notification;
use gpui_component::tooltip::Tooltip;
use gpui_component::{WindowExt as _, h_resizable, resizable_panel};

/// Panels that the left bar shows and hides. Files and changes share the same place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Panel {
    Files,
    Changes,
    History,
}

pub struct RepoView {
    pub model: Entity<RepoModel>,
    log: Entity<LogPanel>,
    branches: Entity<BranchesPanel>,
    details: Entity<DetailsPanel>,
    commit: Entity<CommitPanel>,
    files: Entity<FilesPanel>,
    viewer: Option<Entity<DiffPanel>>,
    is_viewer_shown: bool,
    side: Option<Panel>,
    has_history: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl RepoView {
    pub fn new(model: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let log: Entity<LogPanel> = cx.new(|cx| LogPanel::new(model.clone(), window, cx));
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe_in(&model, window, |this, _, event, window, cx| match event {
                ModelEvent::Open(document) => this.open(document.clone(), cx),
                ModelEvent::Reveal => this.show_history(cx),
                ModelEvent::Notice { message, is_error } => {
                    let notification: Notification = if *is_error {
                        Notification::error(message.clone())
                    } else {
                        Notification::info(message.clone())
                    };
                    window.push_notification(notification, cx);
                }
                _ => {}
            }),
            cx.subscribe(&log, |_, _, _: &BranchesToggled, cx| cx.notify()),
        ];
        Self {
            log,
            branches: cx.new(|cx| BranchesPanel::new(model.clone(), window, cx)),
            details: cx.new(|cx| DetailsPanel::new(model.clone(), cx)),
            commit: cx.new(|cx| CommitPanel::new(model.clone(), window, cx)),
            files: cx.new(|cx| FilesPanel::new(model.clone(), cx)),
            model,
            viewer: None,
            is_viewer_shown: false,
            side: Some(Panel::Changes),
            has_history: true,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn open(&mut self, document: Document, cx: &mut Context<Self>) {
        let path: String = document.path().to_owned();
        self.files.update(cx, |files, cx| files.set_current(Some(path), cx));
        match &self.viewer {
            Some(viewer) => viewer.update(cx, |viewer, cx| viewer.show(document, cx)),
            None => {
                let model: Entity<RepoModel> = self.model.clone();
                self.viewer = Some(cx.new(|cx| DiffPanel::new(model, document, cx)));
            }
        }
        self.is_viewer_shown = true;
        cx.notify();
    }

    fn close_viewer(&mut self, cx: &mut Context<Self>) {
        self.viewer = None;
        self.is_viewer_shown = false;
        self.files.update(cx, |files, cx| files.set_current(None, cx));
        cx.notify();
    }

    fn show_history(&mut self, cx: &mut Context<Self>) {
        self.has_history = true;
        self.is_viewer_shown = false;
        cx.notify();
    }

    fn toggle(&mut self, panel: Panel, cx: &mut Context<Self>) {
        match panel {
            Panel::Files | Panel::Changes => {
                self.side = (self.side != Some(panel)).then_some(panel);
                let has_files: bool = self.side == Some(Panel::Files);
                self.files.update(cx, |files, cx| files.set_visible(has_files, cx));
            }
            // behind a file, the button brings the history forward
            Panel::History if self.has_history && self.is_viewer_shown => self.is_viewer_shown = false,
            Panel::History => {
                self.has_history = !self.has_history;
                self.is_viewer_shown = !self.has_history && self.viewer.is_some();
            }
        }
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke: &gpui::Keystroke = &event.keystroke;
        let is_alt: bool = keystroke.modifiers.alt && !keystroke.modifiers.control;
        match keystroke.key.as_str() {
            "f" if keystroke.modifiers.secondary(cx) => {
                self.show_history(cx);
                self.log.update(cx, |log, cx| log.focus_search(window, cx));
            }
            // digits need shift on an AZERTY keyboard
            "1" | "&" if is_alt => self.toggle(Panel::Files, cx),
            "0" | "à" if is_alt => self.toggle(Panel::Changes, cx),
            "9" | "ç" if is_alt => self.toggle(Panel::History, cx),
            "f5" => self.model.update(cx, |model, cx| model.refresh(cx)),
            "escape" if self.is_viewer_shown && self.has_history => self.is_viewer_shown = false,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn rail_button(&self, panel: Panel, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (glyph, tooltip, is_on): (&str, &'static str, bool) = match panel {
            Panel::Files => ("folder", "Files (Alt+1)", self.side == Some(panel)),
            Panel::Changes => ("git-commit-horizontal", "Changes (Alt+0)", self.side == Some(panel)),
            Panel::History => ("git-graph", "History (Alt+9)", self.has_history),
        };
        div()
            .id(tooltip)
            .flex()
            .size(px(32.))
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .when(is_on, |button| button.bg(rgb(ACCENT)))
            .when(!is_on, |button| button.hover(|style| style.bg(rgb(CONTROL_HOVER))))
            .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
            .child(icon(glyph, px(18.), rgb(if is_on { 0xffffff } else { TEXT })))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(panel, cx)))
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = |id: &'static str, is_active: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(CONTROL_HEIGHT)
                .px(px(10.))
                .rounded(CONTROL_RADIUS)
                .border_1()
                .map(|tab| {
                    if is_active {
                        tab.bg(rgb(TAB_ACTIVE)).border_color(rgb(0x35538f))
                    } else {
                        tab.border_color(gpui::transparent_black()).hover(|style| style.bg(rgb(0x2b2d30)))
                    }
                })
        };
        let history_tab: Option<AnyElement> = self.has_history.then(|| {
            tab("history-tab", !self.is_viewer_shown)
                .child(icon("git-graph", px(14.), rgb(TEXT_DIM)))
                .child("History")
                .on_click(cx.listener(|this, _, _, cx| this.show_history(cx)))
                .into_any_element()
        });
        let viewer_tab: Option<AnyElement> = self.viewer.as_ref().map(|viewer| {
            let document: &Document = &viewer.read(cx).document;
            tab("viewer-tab", self.is_viewer_shown)
                .child(file_icon(document.file_name()))
                .child(div().max_w(px(260.)).truncate().child(document.file_name().to_owned()))
                .child(
                    div()
                        .id("close-viewer")
                        .rounded(px(3.))
                        .hover(|style| style.bg(rgb(CONTROL_ACTIVE)))
                        .child(icon("x", px(13.), rgb(TEXT_DIM)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_viewer(cx);
                        })),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.is_viewer_shown = true;
                    cx.notify();
                }))
                .into_any_element()
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(TOOLBAR_HEIGHT)
            .px(px(6.))
            .gap(px(6.))
            .border_b_1()
            .border_color(rgb(BORDER))
            .children(history_tab)
            .children(viewer_tab)
    }

    fn render_main(&self, cx: &mut Context<Self>) -> gpui::Div {
        let content: AnyElement = match &self.viewer {
            Some(viewer) if self.is_viewer_shown => viewer.clone().into_any_element(),
            _ if self.has_history => h_resizable("log-layout")
                .child(
                    resizable_panel()
                        .size(px(210.))
                        .size_range(px(140.)..px(500.))
                        .visible(self.log.read(cx).has_branches)
                        .child(self.branches.clone()),
                )
                .child(resizable_panel().child(self.log.clone()))
                .child(resizable_panel().size(px(290.)).size_range(px(200.)..px(700.)).child(self.details.clone()))
                .into_any_element(),
            _ => return island().child(empty_state("Select a file, or show the history with Alt+9")),
        };
        island().child(self.render_tabs(cx)).child(div().flex_1().min_h_0().child(content))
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
        let side: AnyElement = match self.side {
            Some(Panel::Files) => self.files.clone().into_any_element(),
            _ => self.commit.clone().into_any_element(),
        };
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
                    .child(self.rail_button(Panel::Files, cx))
                    .child(self.rail_button(Panel::Changes, cx))
                    .child(self.rail_button(Panel::History, cx)),
            )
            .child(
                div().flex_1().min_w_0().h_full().pb(px(6.)).pr(px(6.)).child(
                    h_resizable("main-layout")
                        .child(
                            resizable_panel()
                                .size(px(350.))
                                .size_range(px(280.)..px(700.))
                                .visible(self.side.is_some())
                                .child(div().size_full().pr(px(5.)).child(island().child(side))),
                        )
                        .child(resizable_panel().child(self.render_main(cx))),
                ),
            )
    }
}
