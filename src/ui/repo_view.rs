use super::branches_panel::BranchesPanel;
use super::commit_panel::CommitPanel;
use super::details_panel::DetailsPanel;
use super::files_panel::{FilesPanel, find_files};
use super::git_dialog::GitDialog;
use super::identity_dialog::IdentityDialog;
use super::layout::{self, Divider, DraggedDivider, GAP, Resize, SharedLayout, is_simple, layout, update_layout};
use super::log_panel::LogPanel;
use super::model::{Document, ModelEvent, RepoModel, native_path};
use super::motion::Slide;
use super::operation;
use super::push_dialog::ask_push;
use super::remotes_dialog::RemotesDialog;
use super::shortcuts::Shortcut;
use super::status_bar::StatusBar;
use super::text_search::TextSearch;
use super::theme::*;
use super::tips::tip;
use super::viewer_panel::ViewerPanel;
use super::widgets::{self, MenuEntry as _, Presence, dragged_label, icon, icon_button, notify, panel_header};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, DragMoveEvent, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Pixels, Render, SharedString, Size,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px, relative, size,
};
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use mx_git_viewer::git::command;
use mx_git_viewer::git::explain::{Problem, Remedy};
use mx_git_viewer::language::{later, tr};
use mx_git_viewer::logs;
use mx_git_viewer::settings::{Layout, Panel, Zone};
use std::borrow::Cow;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const RAIL_WIDTH: f32 = 44.;

#[derive(Clone, Copy)]
struct DraggedPanel(Panel);

pub struct RepoView {
    pub model: Entity<RepoModel>,
    log: Entity<LogPanel>,
    branches: Entity<BranchesPanel>,
    details: Entity<DetailsPanel>,
    commit: Entity<CommitPanel>,
    files: Entity<FilesPanel>,
    viewer: Entity<ViewerPanel>,
    status: Entity<StatusBar>,
    /// Kept once closed, with its words.
    text_search: Option<Entity<TextSearch>>,
    /// Mouse over each panel, in the order of `Panel::ALL`.
    presences: [Presence; Panel::ALL.len()],
    resize: Option<Resize>,
    /// Branches of the history, beside or above it.
    branches_slide: Slide,
    /// Panels that open and close, each one from its border of the window.
    passages: [Passage; 3],
    /// Whether the files of a plain folder are shown. It has no other panel, so the arrangement does not apply.
    has_files: bool,
    /// A button of a panel is being dragged.
    is_moving: bool,
    /// Button whose tooltip would cover its menu, until the mouse leaves it.
    quiet: Option<Panel>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl RepoView {
    pub fn new(model: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe_in(&model, window, |this, _, event, window, cx| match event {
                ModelEvent::Open(document) => {
                    this.viewer.update(cx, |viewer, cx| viewer.open(document.clone(), window, cx));
                }
                ModelEvent::OpenAt(document, line) => {
                    this.viewer.update(cx, |viewer, cx| viewer.open_at(document.clone(), *line, window, cx));
                }
                ModelEvent::TextSearch => this.search_text(window, cx),
                ModelEvent::Blame(path) => {
                    this.viewer.update(cx, |viewer, cx| viewer.open_blame(path.clone(), window, cx));
                }
                ModelEvent::Moved { from, to } => {
                    match to {
                        Some(to) => logs::info(format_args!("Moved {from} to {to}")),
                        None => logs::info(format_args!("Deleted {from}")),
                    }
                    this.viewer.update(cx, |viewer, cx| viewer.follow(from, to.as_deref(), cx));
                }
                ModelEvent::Reveal | ModelEvent::FileHistory => update_layout(cx, |layout| layout.set_open(Panel::History, true)),
                ModelEvent::Locate(_) => this.set_open(Panel::Files, true, cx),
                ModelEvent::RemoteNeeded => RemotesDialog::open(this.model.clone(), true, window, cx),
                ModelEvent::Created(paths) => logs::info(format_args!("Created {}", paths.join(", "))),
                ModelEvent::Notice { message, is_error } => {
                    if !is_error {
                        widgets::forget_problem(window, cx);
                    }
                    notify(message.clone(), *is_error, window, cx);
                }
                ModelEvent::Failed { problem, error, is_asked } => this.explain(problem, error, *is_asked, window, cx),
                _ => {}
            }),
            cx.observe(&model, |this, _, cx| this.refresh_panels(cx)),
            cx.observe_global::<SharedLayout>(Self::follow_layout),
        ];
        let files: Entity<FilesPanel> = cx.new(|cx| FilesPanel::new(model.clone(), cx));
        let viewer: Entity<ViewerPanel> = cx.new(|_| ViewerPanel::new(model.clone()));
        let mut view: Self = Self {
            log: cx.new(|cx| LogPanel::new(model.clone(), window, cx)),
            branches: cx.new(|cx| BranchesPanel::new(model.clone(), window, cx)),
            details: cx.new(|cx| DetailsPanel::new(model.clone(), cx)),
            commit: cx.new(|cx| CommitPanel::new(model.clone(), window, cx)),
            text_search: None,
            status: cx.new(|cx| StatusBar::new(model.clone(), viewer.clone(), cx)),
            files,
            viewer,
            presences: Default::default(),
            model,
            resize: None,
            branches_slide: Slide::new(layout(cx).has_branches),
            passages: Default::default(),
            is_moving: false,
            has_files: true,
            quiet: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        view.follow_layout(cx);
        view.settle(cx);
        view
    }

    fn follow_layout(&mut self, cx: &mut Context<Self>) {
        let has_files: bool = self.arrangement(cx).is_open(Panel::Files);
        self.files.update(cx, |files, cx| files.set_visible(has_files, cx));
        self.refresh_panels(cx);
        cx.notify();
    }

    fn explain(&self, problem: &Problem, error: &SharedString, is_asked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let log = || logs::error(format_args!("{}\n{error}", problem.title()));
        match problem.remedy() {
            Some(Remedy::InstallGit) => {
                log();
                // it was already offered at the start
                if is_asked {
                    GitDialog::open(window, cx);
                }
            }
            Some(Remedy::Introduce) => {
                log();
                let commit: Option<bool> = self.commit.read(cx).waiting();
                let panel: Entity<CommitPanel> = self.commit.clone();
                IdentityDialog::open(if commit.is_some() { tr("Save and commit") } else { tr("Save") }, window, cx, move |window, cx| {
                    let Some(then_push) = commit else { return };
                    panel.update(cx, |panel, cx| panel.commit(then_push, window, cx));
                });
            }
            remedy => {
                let action = remedy.map(|remedy| {
                    let (label, model): (&'static str, Entity<RepoModel>) = (remedy_name(&remedy), self.model.clone());
                    let run: widgets::Action = Rc::new(move |window, cx| apply(&remedy, &model, window, cx));
                    (label, run)
                });
                widgets::explain(problem, error, action, window, cx);
            }
        }
    }

    /// Puts every panel in place at once, before the repository comes on screen.
    pub fn settle(&self, cx: &App) {
        let arrangement: Cow<'_, Layout> = self.arrangement(cx);
        for (passage, zone) in self.passages.iter().zip(Zone::ALL) {
            passage.slide.snap(arrangement.shown_in(zone).is_some());
        }
        self.branches_slide.snap(layout(cx).has_branches);
        self.commit.read(cx).settle(cx);
        self.files.read(cx).settle(cx);
        self.details.read(cx).settle(cx);
    }

    /// Opens files again, after the view of a plain folder and the one of its repository took the place of each other.
    pub fn open_documents(&self, documents: Vec<Document>, window: &mut Window, cx: &mut Context<Self>) {
        self.viewer.update(cx, |viewer, cx| {
            documents.into_iter().for_each(|document| viewer.open(document, window, cx));
        });
    }

    pub fn documents(&self, cx: &App) -> Vec<Document> {
        self.viewer.read(cx).documents(cx)
    }

    /// The arrangement on screen, reduced to its files for a plain folder.
    fn arrangement<'a>(&self, cx: &'a App) -> Cow<'a, Layout> {
        if self.model.read(cx).is_repository() { return Cow::Borrowed(layout(cx)); }
        let shown: Vec<Panel> = if self.has_files { vec![Panel::Files] } else { Vec::new() };
        Cow::Owned(Layout { shown, ..layout(cx).clone() })
    }

    fn panels_in(&self, zone: Zone, cx: &App) -> Vec<Panel> {
        let is_repository: bool = self.model.read(cx).is_repository();
        layout(cx).panels_in(zone).filter(|panel| is_repository || *panel == Panel::Files).collect()
    }

    fn has_buttons(&self, zones: &[Zone], cx: &App) -> bool {
        zones.iter().any(|&zone| !self.panels_in(zone, cx).is_empty())
    }

    fn set_open(&mut self, panel: Panel, is_open: bool, cx: &mut Context<Self>) {
        if self.model.read(cx).is_repository() {
            update_layout(cx, |layout| layout.set_open(panel, is_open));
        } else if panel == Panel::Files {
            self.has_files = is_open;
            self.follow_layout(cx);
        }
    }

    fn toggle(&mut self, panel: Panel, cx: &mut Context<Self>) {
        logs::action(format_args!("Panel {panel:?}"));
        self.set_open(panel, !self.arrangement(cx).is_open(panel), cx);
    }

    /// Panels are drawn again only when told to, see `kept`. They depend on the model and on the layout.
    fn refresh_panels(&self, cx: &mut Context<Self>) {
        self.log.update(cx, |_, cx| cx.notify());
        self.branches.update(cx, |_, cx| cx.notify());
        self.commit.update(cx, |_, cx| cx.notify());
        self.files.update(cx, |_, cx| cx.notify());
    }

    fn search_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model: Entity<RepoModel> = self.model.clone();
        let search: Entity<TextSearch> =
            self.text_search.get_or_insert_with(|| cx.new(|cx| TextSearch::new(model, window, cx))).clone();
        let words: Option<String> = self.viewer.read(cx).selected_words(cx);
        TextSearch::open(&search, words, window, cx);
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke: &gpui::Keystroke = &event.keystroke;
        let is_repository: bool = self.model.read(cx).is_repository();
        match Shortcut::ALL.into_iter().find(|shortcut| shortcut.is_pressed(keystroke, cx)) {
            Some(Shortcut::Search) => {
                let is_in_history: bool = self.log.read(cx).has_focus(window, cx);
                let is_searched: bool = !is_in_history && self.viewer.update(cx, |viewer, cx| viewer.search(window, cx));
                if is_searched || !is_repository { return cx.stop_propagation(); }
                update_layout(cx, |layout| layout.set_open(Panel::History, true));
                self.log.update(cx, |log, cx| log.focus_search(window, cx));
            }
            Some(Shortcut::FindText) if !is_simple(cx) => self.search_text(window, cx),
            Some(Shortcut::FindFiles) => find_files(&self.model, window, cx),
            Some(Shortcut::Close) => self.viewer.update(cx, |viewer, cx| viewer.close_active(window, cx)),
            Some(Shortcut::Files) => self.toggle(Panel::Files, cx),
            Some(Shortcut::Changes) => self.toggle(Panel::Changes, cx),
            Some(Shortcut::History) => self.toggle(Panel::History, cx),
            Some(Shortcut::Refresh) => self.model.update(cx, |model, cx| model.refresh(cx)),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn rail_button(&self, panel: Panel, cx: &mut Context<Self>) -> AnyElement {
        let is_on: bool = self.arrangement(cx).is_open(panel);
        let (glyph, name, tooltip): (&str, &'static str, &'static str) = match panel {
            Panel::Files => ("folder", tr("Files"), tr("Files (Alt+1)")),
            Panel::Changes => ("git-commit-horizontal", tr("Changes"), tr("Changes (Alt+0)")),
            Panel::History => ("git-graph", tr("History"), tr("History (Alt+9)")),
        };
        let view: Entity<Self> = cx.entity();
        div()
            .id(name)
            .relative()
            .flex()
            .flex_none()
            .size(px(32.))
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .when(is_on, |button| button.bg(rgb(ACCENT)))
            .when(!is_on, |button| button.hover(|style| style.bg(rgb(CONTROL_HOVER))))
            .when(self.quiet != Some(panel), |button| {
                button.tooltip(move |window, cx| tip(tooltip, window, cx))
            })
            .on_hover(cx.listener(|this, is_hovered: &bool, _, cx| {
                if !is_hovered && this.quiet.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                logs::action(format_args!("Right click on the panel {panel:?}"));
                this.quiet = Some(panel);
                cx.notify();
            }))
            .child(icon(glyph, px(18.), rgb(if is_on { ON_ACCENT } else { TEXT })))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(panel, cx)))
            .on_drag(DraggedPanel(panel), move |_, _, _, cx| {
                view.update(cx, |view, _| view.is_moving = true);
                cx.new(|_| dragged_label(name))
            })
            // the line tells on which side the button lands
            .drag_over::<DraggedPanel>(move |style, moved, _, cx| match moved.0 {
                moved if moved == panel => style,
                moved if layout(cx).goes_after(moved, panel) => style.border_b_2().border_color(rgb(ACCENT_HOVER)),
                _ => style.border_t_2().border_color(rgb(ACCENT_HOVER)),
            })
            .on_drop(move |moved: &DraggedPanel, _, cx| {
                let moved: Panel = moved.0;
                update_layout(cx, |layout| layout.move_panel(moved, layout.zone_of(panel), Some(panel)));
            })
            .context_menu(move |menu, window, cx| {
                let current: Zone = layout(cx).zone_of(panel);
                menu.submenu(tr("Move to…"), window, cx, move |menu, _, _| {
                    Zone::ALL.into_iter().fold(menu, |menu, zone| {
                        let label: &'static str = match zone {
                            Zone::LeftTop => tr("Left top"),
                            Zone::LeftBottom => tr("Left bottom"),
                            Zone::RightTop => tr("Right top"),
                        };
                        menu.item(PopupMenuItem::new(label).checked(zone == current).on_choose(move |_, _, cx| {
                            if zone != current {
                                update_layout(cx, |layout| layout.move_panel(panel, zone, None));
                            }
                        }))
                    })
                })
            })
            .into_any_element()
    }

    /// Buttons of a zone, in an area that takes the ones dropped on it.
    fn render_zone(&self, zone: Zone, cx: &mut Context<Self>) -> AnyElement {
        let panels: Vec<Panel> = self.panels_in(zone, cx);
        let buttons: Vec<AnyElement> = panels.into_iter().map(|panel| self.rail_button(panel, cx)).collect();
        div()
            .id(gpui::SharedString::from(format!("{zone:?}")))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_center()
            .when(zone == Zone::LeftBottom, |area| area.justify_end())
            .py(px(4.))
            .gap(px(8.))
            .rounded(px(7.))
            .when(self.is_moving, |area| area.bg(rgba(DROP_AREA)))
            .drag_over::<DraggedPanel>(|style, _, _, _| style.bg(rgba(DROP_TARGET)))
            .on_drop(move |moved: &DraggedPanel, _, cx| {
                let moved: Panel = moved.0;
                update_layout(cx, |layout| layout.move_panel(moved, zone, None));
            })
            .children(buttons)
            .into_any_element()
    }

    /// Bar of buttons. Without any it takes no room, and only shows up over the content during a drag.
    fn render_rail(&self, zones: &[Zone], cx: &mut Context<Self>) -> Option<AnyElement> {
        let is_empty: bool = !self.has_buttons(zones, cx);
        if is_empty && !self.is_moving { return None; }
        let areas: Vec<AnyElement> = zones.iter().map(|&zone| self.render_zone(zone, cx)).collect();
        let is_right: bool = zones.contains(&Zone::RightTop);
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(RAIL_WIDTH))
                .h_full()
                .px(px(3.))
                .gap(px(GAP))
                .when(is_empty, |rail| {
                    let rail: Div = rail.absolute().top_0().bg(rgb(WINDOW)).occlude();
                    if is_right { rail.right_0() } else { rail.left_0() }
                })
                .children(areas)
                .into_any_element(),
        )
    }

    fn begin_resize(&mut self, resize: Resize) {
        self.resize = Some(resize);
    }

    /// History in a column: branches, log and details on top of each other.
    fn render_history_column(&self, height: f32, part: f32, cx: &mut Context<Self>) -> AnyElement {
        let height: f32 = height - f32::from(TOOLBAR_HEIGHT);
        let layout: &Layout = layout(cx);
        let whole: f32 = height * layout.branches_share;
        let branches: Option<f32> = (part > 0.).then_some(layout.branches_share * part);
        let details: f32 = layout.details_share;
        self.details.update(cx, |panel, _| panel.height = height * details);
        let row = |share: f32| div().flex_none().w_full().h(relative(share)).overflow_hidden().border_color(rgb(BORDER));
        let handle = |top: f32, handle: gpui::Stateful<Div>| {
            div().absolute().left_0().right_0().top(px(top - GAP / 2.)).child(handle)
        };
        let mut content: Div = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when_some(branches, |column, share| {
                column.child(row(share).relative().border_b_1().child(
                    div().absolute().left_0().right_0().bottom_0().h(px(whole)).child(kept(&self.branches)),
                ))
            })
            .child(div().flex_1().min_h_0().w_full().child(kept(&self.log)))
            .child(row(details).border_t_1().child(self.details.clone()));
        if let Some(share) = branches {
            let divider = layout::divider(Divider::BranchesAbove, share, height, cx, Self::begin_resize);
            content = content.child(handle(height * share, divider));
        }
        let divider = layout::divider(Divider::DetailsBelow, details, height, cx, Self::begin_resize);
        content = content.child(handle(height * (1. - details), divider));
        div().flex().flex_col().size_full().child(panel_header(tr("History"))).child(content).into_any_element()
    }

    fn render_history(&self, width: f32, height: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let part: f32 = self.branches_slide.toward(layout(cx).has_branches, window, cx);
        let widths: Option<(f32, f32)> = layout::history_widths(layout(cx), width, part);
        let whole: f32 = layout::history_widths(layout(cx), width, 1.).map_or(0., |(branches, _)| branches);
        self.log.update(cx, |log, _| log.is_narrow = widths.is_none());
        let Some((branches, details)) = widths else {
            return self.render_history_column(height, part, cx);
        };
        self.details.update(cx, |panel, _| panel.height = height - f32::from(TOOLBAR_HEIGHT));
        let column = |width: f32| div().flex_none().h_full().w(px(width)).overflow_hidden();
        // borders are one pixel wide, what moves them lies over the content
        let handle = |left: f32, handle: gpui::Stateful<Div>| {
            div().absolute().top_0().bottom_0().left(px(left - GAP / 2.)).child(handle)
        };
        let mut content: Div = div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .when(branches > 0., |row| {
                row.child(column(branches).relative().border_r_1().border_color(rgb(BORDER)).child(
                    // slides as a whole, without being drawn again
                    div().absolute().top_0().bottom_0().right_0().w(px(whole)).child(kept(&self.branches)),
                ))
            })
            .child(div().flex_1().min_w_0().h_full().child(kept(&self.log)))
            .child(column(details).border_l_1().border_color(rgb(BORDER)).child(self.details.clone()));
        if branches > 0. {
            content = content.child(handle(branches, layout::divider(Divider::Branches, branches, 1., cx, Self::begin_resize)));
        }
        content = content.child(handle(width - details, layout::divider(Divider::Details, details, 1., cx, Self::begin_resize)));
        div().flex().flex_col().size_full().child(panel_header(tr("History"))).child(content).into_any_element()
    }

    fn render_panel(&self, panel: Panel, width: f32, height: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        if panel == Panel::Changes {
            self.commit.update(cx, |commit, _| commit.size = size(width, height));
        }
        let presence: Presence = self.presences[panel as usize];
        let hide = icon_button(gpui::SharedString::from(format!("hide-{panel:?}")), "minus", tr("Hide"), true)
            .absolute()
            .top(px(6.))
            .right(px(6.))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.presences[panel as usize] = Presence::default();
                this.set_open(panel, false, cx);
            }));
        island()
            .relative()
            .child(match panel {
                Panel::Files => kept(&self.files),
                Panel::Changes => kept(&self.commit),
                Panel::History => self.render_history(width, height, window, cx),
            })
            .children(presence.reveal(hide, window))
            .child(presence.watch(cx.weak_entity(), move |this: &mut Self| &mut this.presences[panel as usize]))
    }

    /// Open files in the middle, columns on their sides, and a panel under all of them.
    fn render_panels(&self, available: f32, height: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let arrangement: Cow<'_, Layout> = self.arrangement(cx);
        let [left, bottom, right] = Zone::ALL.map(|zone| arrangement.shown_in(zone));
        let (left_width, right_width): (f32, f32) = layout::column_widths(&arrangement, available);
        let share: f32 = layout(cx).bottom_share;
        let [left_way, bottom_way, right_way] = &self.passages;
        let left: Option<Passing> = left_way.follow(left, left_width, &arrangement, window, cx);
        let bottom: Option<Passing> = bottom_way.follow(bottom, height * share, &arrangement, window, cx);
        let right: Option<Passing> = right_way.follow(right, right_width, &arrangement, window, cx);
        let column_height: f32 = height - bottom.map_or(0., |bottom| (bottom.size + GAP) * bottom.part);
        // what slides keeps its size, under the border that it comes from
        let passage = |part: f32| div().relative().flex_none().when(part < 1., |passage| passage.overflow_hidden());
        let mut row: Div = div().flex().flex_1().min_h_0().w_full();
        if let Some(Passing { panel, size, part }) = left {
            let divider = layout::divider(Divider::Zone(Zone::LeftTop), size, 1., cx, Self::begin_resize);
            row = row.child(
                passage(part).h_full().w(px((size + GAP) * part)).child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .flex()
                        .child(div().flex_none().h_full().w(px(size)).child(self.render_panel(panel, size, column_height, window, cx)))
                        .child(divider.flex_none()),
                ),
            );
        }
        let viewer: Div = island().relative().child(self.viewer.clone()).child(corners());
        row = row.child(div().flex_1().min_w_0().h_full().child(viewer));
        if let Some(Passing { panel, size, part }) = right {
            let divider = layout::divider(Divider::Zone(Zone::RightTop), size, 1., cx, Self::begin_resize);
            row = row.child(
                passage(part).h_full().w(px((size + GAP) * part)).child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .flex()
                        .child(divider.flex_none())
                        .child(div().flex_none().h_full().w(px(size)).child(self.render_panel(panel, size, column_height, window, cx))),
                ),
            );
        }
        let mut stack: Div = div().flex().flex_col().size_full().child(row);
        if let Some(Passing { panel, size, part }) = bottom {
            let divider = layout::divider(Divider::Zone(Zone::LeftBottom), share, height, cx, Self::begin_resize);
            stack = stack.child(
                passage(part).w_full().h(px((size + GAP) * part)).child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top_0()
                        .flex()
                        .flex_col()
                        .child(divider.flex_none())
                        .child(div().flex_none().w_full().h(px(size)).child(self.render_panel(panel, available, size, window, cx))),
                ),
            );
        }
        stack.into_any_element()
    }
}

/// Way of a panel in and out of its zone.
#[derive(Default)]
struct Passage {
    slide: Slide,
    /// Panel to draw until it is gone, with its size.
    last: Cell<Option<(Panel, f32)>>,
}

/// Panel on screen, whole or on its way. `size` is the one that it has once it is in place.
#[derive(Clone, Copy)]
struct Passing {
    panel: Panel,
    size: f32,
    part: f32,
}

impl Passage {
    fn follow(&self, shown: Option<Panel>, size: f32, arrangement: &Layout, window: &Window, cx: &App) -> Option<Passing> {
        // a panel cannot be drawn twice: the one that moved to another zone is already there
        if shown.is_none() && self.last.get().is_some_and(|(panel, _)| arrangement.is_open(panel)) {
            self.slide.snap(false);
        }
        let part: f32 = self.slide.toward(shown.is_some(), window, cx);
        if let Some(panel) = shown {
            self.last.set(Some((panel, size)));
        }
        if part == 0. { self.last.set(None); }
        self.last.get().map(|(panel, size)| Passing { panel, size, part })
    }
}

/// Panel that keeps what it drew while the others change, until something notifies it or its size changes.
fn kept<V: Render>(panel: &Entity<V>) -> AnyElement {
    panel.clone().cached(StyleRefinement::default().size_full()).into_any_element()
}

fn island() -> Div {
    div().flex().flex_col().size_full().overflow_hidden().rounded(ISLAND_RADIUS).bg(rgb(ISLAND))
}

/// Rounds the corners again over what fills an island up to its sides: content is only cut along straight lines.
fn corners() -> Div {
    let outside: Pixels = px(8.);
    div()
        .absolute()
        .top(-outside)
        .bottom(-outside)
        .left(-outside)
        .right(-outside)
        .border(outside)
        .border_color(rgb(WINDOW))
        .rounded(ISLAND_RADIUS + outside)
}

impl Focusable for RepoView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for RepoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // a drag can end anywhere
        self.is_moving &= cx.has_active_drag();
        let viewport: Size<Pixels> = window.viewport_size();
        const LEFT: [Zone; 2] = [Zone::LeftTop, Zone::LeftBottom];
        const RIGHT: [Zone; 1] = [Zone::RightTop];
        let (has_left, has_right): (bool, bool) = (self.has_buttons(&LEFT, cx), self.has_buttons(&RIGHT, cx));
        let side = |has_buttons: bool| if has_buttons { RAIL_WIDTH } else { GAP };
        let (left_side, right_side): (f32, f32) = (side(has_left), side(has_right));
        let available: f32 = f32::from(viewport.width) - left_side - right_side;
        let is_simple: bool = is_simple(cx);
        let bottom: Pixels = if is_simple { px(GAP) } else { STATUS_BAR_HEIGHT };
        let height: f32 = f32::from(viewport.height - TITLE_BAR_HEIGHT - bottom);
        let rail: Option<AnyElement> = self.render_rail(&LEFT, cx);
        let (rail, floating): (Option<AnyElement>, Option<AnyElement>) =
            if has_left { (rail, None) } else { (None, rail) };
        let row: Div = div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .when(!has_left, |view| view.pl(px(GAP)))
            .when(!has_right, |view| view.pr(px(GAP)))
            .children(rail)
            .child(div().flex_1().min_w_0().h_full().child(self.render_panels(available, height, window, cx)))
            .children(floating)
            .children(self.render_rail(&RIGHT, cx));
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .when(is_simple, |view| view.pb(bottom))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<DraggedDivider>, _, cx| {
                if let Some(resize) = this.resize {
                    resize.follow(event, cx);
                }
            }))
            .child(row)
            .child(self.status.clone())
    }
}

fn remedy_name(remedy: &Remedy) -> &'static str {
    match remedy {
        Remedy::Pull => tr("Pull"),
        Remedy::Push => tr("Push"),
        Remedy::Fetch => tr("Fetch"),
        Remedy::Resolve => tr("Resolve"),
        Remedy::ShowChanges => tr("Show changes"),
        Remedy::Introduce => tr("Save"),
        Remedy::InstallGit => tr("Install Git"),
        Remedy::TrustOwner(_) => tr("Trust this folder"),
        Remedy::ManageRemotes => tr("Manage remotes"),
        Remedy::OpenSubmodule(_) => tr("Open the submodule"),
        Remedy::OpenWorktree(_) => tr("Open the worktree"),
    }
}

fn apply(remedy: &Remedy, model: &Entity<RepoModel>, window: &mut Window, cx: &mut App) {
    match remedy {
        Remedy::Pull => model.update(cx, RepoModel::pull),
        Remedy::Push => ask_push(model, None, Vec::new(), window, cx),
        Remedy::Fetch => model.update(cx, RepoModel::fetch),
        Remedy::Resolve => operation::resolve(model, cx),
        Remedy::ShowChanges => update_layout(cx, |layout| layout.set_open(Panel::Changes, true)),
        Remedy::Introduce => IdentityDialog::open(tr("Save"), window, cx, |_, _| {}),
        Remedy::InstallGit => GitDialog::open(window, cx),
        Remedy::ManageRemotes => RemotesDialog::open(model.clone(), false, window, cx),
        Remedy::OpenSubmodule(path) => model.update(cx, |model, cx| {
            cx.emit(ModelEvent::OpenRepository(native_path(&model.workdir, path)));
        }),
        Remedy::OpenWorktree(folder) => {
            let folder: PathBuf = Path::new(folder).components().collect();
            model.update(cx, |_, cx| cx.emit(ModelEvent::OpenRepository(folder)));
        }
        Remedy::TrustOwner(folder) => {
            let folder: String = folder.clone();
            model.update(cx, |model, cx| {
                let job = move |workdir: &Path| {
                    command::run(workdir, &["config", "--global", "--add", "safe.directory", &folder]).map(drop)
                };
                model.execute(later("Trusting the folder…"), None, job, cx).detach();
            });
        }
    }
}
