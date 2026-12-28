use super::branches_panel::BranchesPanel;
use super::commit_panel::CommitPanel;
use super::details_panel::DetailsPanel;
use super::files_panel::FilesPanel;
use super::layout::{self, Divider, DraggedDivider, GAP, Resize, SharedLayout, layout, update_layout};
use super::log_panel::LogPanel;
use super::model::{ModelEvent, RepoModel};
use super::theme::*;
use super::viewer_panel::ViewerPanel;
use super::widgets::{dragged_label, empty_state, icon, panel_header};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, DragMoveEvent, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Pixels, Render, Size, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, prelude::FluentBuilder as _, px, relative, rgb,
};
use gpui_component::WindowExt as _;
use gpui_component::notification::Notification;
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::settings::{Layout, Panel};

const RAIL_WIDTH: f32 = 44.;
const TITLE_BAR_HEIGHT: f32 = 40.;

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
    resize: Option<Resize>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl RepoView {
    pub fn new(model: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe_in(&model, window, |this, _, event, window, cx| match event {
                ModelEvent::Open(document) => {
                    this.viewer.update(cx, |viewer, cx| viewer.open(document.clone(), cx));
                    update_layout(cx, |layout| layout.set_open(Panel::Viewer, true));
                }
                ModelEvent::Reveal => update_layout(cx, |layout| layout.set_open(Panel::History, true)),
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
            cx.observe_global::<SharedLayout>(Self::follow_layout),
        ];
        let mut view: Self = Self {
            log: cx.new(|cx| LogPanel::new(model.clone(), window, cx)),
            branches: cx.new(|cx| BranchesPanel::new(model.clone(), window, cx)),
            details: cx.new(|cx| DetailsPanel::new(model.clone(), cx)),
            commit: cx.new(|cx| CommitPanel::new(model.clone(), window, cx)),
            files: cx.new(|cx| FilesPanel::new(model.clone(), cx)),
            viewer: cx.new(|_| ViewerPanel::new(model.clone())),
            model,
            resize: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        view.follow_layout(cx);
        view
    }

    fn follow_layout(&mut self, cx: &mut Context<Self>) {
        let (has_files, has_viewer): (bool, bool) =
            (layout(cx).is_open(Panel::Files), layout(cx).is_open(Panel::Viewer));
        self.files.update(cx, |files, cx| files.set_visible(has_files, cx));
        self.viewer.update(cx, |viewer, cx| viewer.set_visible(has_viewer, cx));
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke: &gpui::Keystroke = &event.keystroke;
        let is_alt: bool = keystroke.modifiers.alt && !keystroke.modifiers.control;
        let is_secondary: bool = keystroke.modifiers.secondary(cx);
        match keystroke.key.as_str() {
            "f" if is_secondary => {
                update_layout(cx, |layout| layout.set_open(Panel::History, true));
                self.log.update(cx, |log, cx| log.focus_search(window, cx));
            }
            "w" if is_secondary => self.viewer.update(cx, |viewer, cx| viewer.close_active(cx)),
            // digits need shift on an AZERTY keyboard
            "1" | "&" if is_alt => toggle(Panel::Files, cx),
            "2" | "é" if is_alt => toggle(Panel::Viewer, cx),
            "0" | "à" if is_alt => toggle(Panel::Changes, cx),
            "9" | "ç" if is_alt => toggle(Panel::History, cx),
            "f5" => self.model.update(cx, |model, cx| model.refresh(cx)),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn rail_button(&self, panel: Panel, is_on: bool) -> impl IntoElement + use<> {
        let (glyph, name, tooltip): (&str, &'static str, &'static str) = match panel {
            Panel::Files => ("folder", "Files", "Files (Alt+1)"),
            Panel::Changes => ("git-commit-horizontal", "Changes", "Changes (Alt+0)"),
            Panel::History => ("git-graph", "History", "History (Alt+9)"),
            Panel::Viewer => ("file-code", "Viewer", "Viewer (Alt+2)"),
        };
        div()
            .id(name)
            .flex()
            .size(px(32.))
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .when(is_on, |button| button.bg(rgb(ACCENT)))
            .when(!is_on, |button| button.hover(|style| style.bg(rgb(CONTROL_HOVER))))
            .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
            .child(icon(glyph, px(18.), rgb(if is_on { 0xffffff } else { TEXT })))
            .on_click(move |_, _, cx| toggle(panel, cx))
            .on_drag(DraggedPanel(panel), move |_, _, _, cx| cx.new(|_| dragged_label(name)))
            .drag_over::<DraggedPanel>(|style, _, _, _| style.bg(rgb(SELECTION)))
            .on_drop(move |moved: &DraggedPanel, _, cx| {
                let moved: Panel = moved.0;
                update_layout(cx, |layout| layout.move_panel(moved, panel));
            })
    }

    fn begin_resize(&mut self, resize: Resize) {
        self.resize = Some(resize);
    }

    fn render_history(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let (branches, details): (f32, f32) = layout::history_widths(layout(cx), width);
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
                row.child(column(branches).border_r_1().border_color(rgb(BORDER)).child(self.branches.clone()))
            })
            .child(div().flex_1().min_w_0().h_full().child(self.log.clone()))
            .child(column(details).border_l_1().border_color(rgb(BORDER)).child(self.details.clone()));
        if branches > 0. {
            content = content.child(handle(branches, layout::divider(Divider::Branches, branches, cx, Self::begin_resize)));
        }
        content = content.child(handle(width - details, layout::divider(Divider::Details, details, cx, Self::begin_resize)));
        div().flex().flex_col().size_full().child(panel_header("History")).child(content).into_any_element()
    }

    /// History and viewer, one above the other when both are open.
    fn render_main(&self, panels: &[Panel], width: f32, cx: &mut Context<Self>) -> AnyElement {
        let share: f32 = layout(cx).history_share;
        let is_history_first: bool = panels.first() == Some(&Panel::History);
        let mut stack: Div = div().flex().flex_col().size_full();
        for (index, panel) in panels.iter().enumerate() {
            let content: AnyElement = match panel {
                Panel::History => self.render_history(width, cx),
                _ => self.viewer.clone().into_any_element(),
            };
            if index > 0 {
                let divider: Divider = Divider::Stack { is_history_first };
                stack = stack.child(layout::divider(divider, share, cx, Self::begin_resize).flex_none());
            }
            let is_sized: bool = index == 0 && panels.len() > 1;
            let first: f32 = if is_history_first { share } else { 1. - share };
            stack = stack.child(
                island()
                    .when(is_sized, |island| island.flex_none().h(relative(first)))
                    .when(!is_sized, |island| island.flex_1().min_h_0())
                    .child(content),
            );
        }
        stack.into_any_element()
    }

    fn render_panels(&self, available: f32, cx: &mut Context<Self>) -> AnyElement {
        let shared: Layout = layout(cx).clone();
        let open: Vec<Panel> = shared.order.iter().copied().filter(|&panel| shared.is_open(panel)).collect();
        let main: Vec<Panel> = open.iter().copied().filter(|panel| !panel.is_column()).collect();
        // the history and the viewer stand where the first of them is
        let slots: Vec<Panel> =
            open.iter().copied().filter(|panel| panel.is_column() || main.first() == Some(panel)).collect();
        let Some(last) = slots.last().copied() else {
            return island().child(empty_state("Open a panel from the bar on the left")).into_any_element();
        };
        let width = layout::column_widths(&shared, available);
        let flexible: Panel = main.first().copied().unwrap_or(last);
        let columns: f32 = slots.iter().filter(|&&panel| panel != flexible).map(|&panel| width(panel) + GAP).sum();
        let mut row: Div = div().flex().size_full();
        let mut is_after: bool = false;
        for (index, &panel) in slots.iter().enumerate() {
            if index > 0 {
                let resized: Panel = if is_after { panel } else { slots[index - 1] };
                let divider: Divider = Divider::Column { panel: resized, is_after };
                row = row.child(layout::divider(divider, width(resized), cx, Self::begin_resize).flex_none());
            }
            let content: AnyElement = match panel {
                Panel::Files => island().child(self.files.clone()).into_any_element(),
                Panel::Changes => island().child(self.commit.clone()).into_any_element(),
                _ => self.render_main(&main, available - columns, cx),
            };
            let slot: Div = div().h_full().child(content);
            row = row.child(if panel == flexible {
                is_after = true;
                slot.flex_1().min_w_0()
            } else {
                slot.flex_none().w(px(width(panel)))
            });
        }
        row.into_any_element()
    }
}

fn toggle(panel: Panel, cx: &mut App) {
    update_layout(cx, |layout| layout.set_open(panel, !layout.is_open(panel)));
}

fn island() -> Div {
    div().flex().flex_col().size_full().overflow_hidden().rounded(px(9.)).bg(rgb(ISLAND))
}

impl Focusable for RepoView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for RepoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport: Size<Pixels> = window.viewport_size();
        let available: f32 = f32::from(viewport.width) - RAIL_WIDTH - GAP;
        let height: f32 = f32::from(viewport.height) - TITLE_BAR_HEIGHT - GAP;
        let buttons: Vec<AnyElement> = layout(cx)
            .order
            .iter()
            .map(|&panel| self.rail_button(panel, layout(cx).is_open(panel)).into_any_element())
            .collect();
        div()
            .flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DraggedDivider>, _, cx| {
                if let Some(resize) = this.resize {
                    resize.follow(event.event.position, height, cx);
                }
            }))
            .child(
                div().flex().flex_col().flex_none().items_center().w(px(RAIL_WIDTH)).pt(px(4.)).gap(px(8.)).children(buttons),
            )
            .child(
                div().flex_1().min_w_0().h_full().pb(px(GAP)).pr(px(GAP)).child(self.render_panels(available, cx)),
            )
    }
}
