use super::diff_panel::DiffPanel;
use super::layout::update_layout;
use super::model::{Document, RepoModel};
use super::theme::*;
use super::widgets::{close_button, empty_state, file_icon, icon, panel_header, toolbar};
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::settings::Panel;

/// Files and diffs, one tab each.
pub struct ViewerPanel {
    model: Entity<RepoModel>,
    tabs: Vec<Entity<DiffPanel>>,
    active: usize,
    is_visible: bool,
    /// Tab the context menu is about.
    context: usize,
    scroll: ScrollHandle,
}

impl ViewerPanel {
    pub fn new(model: Entity<RepoModel>) -> Self {
        Self { model, tabs: Vec::new(), active: 0, is_visible: false, context: 0, scroll: ScrollHandle::new() }
    }

    pub fn set_visible(&mut self, is_visible: bool, cx: &mut Context<Self>) {
        if self.is_visible == is_visible { return; }
        self.is_visible = is_visible;
        self.sync(cx);
    }

    /// Only the tab on screen follows the working tree.
    fn sync(&mut self, cx: &mut Context<Self>) {
        for (index, tab) in self.tabs.iter().enumerate() {
            let is_visible: bool = self.is_visible && index == self.active;
            tab.update(cx, |tab, cx| tab.set_visible(is_visible, cx));
        }
        cx.notify();
    }

    pub fn open(&mut self, document: Document, cx: &mut Context<Self>) {
        let known: Option<usize> = self.tabs.iter().position(|tab| tab.read(cx).document.is_same(&document));
        self.active = known.unwrap_or_else(|| {
            let model: Entity<RepoModel> = self.model.clone();
            let position: usize = (self.active + 1).min(self.tabs.len());
            self.tabs.insert(position, cx.new(|cx| DiffPanel::new(model, document, cx)));
            position
        });
        self.scroll.scroll_to_item(self.active);
        self.sync(cx);
    }

    fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        self.active = index;
        self.sync(cx);
    }

    fn close(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() { return; }
        self.tabs.remove(index);
        if index < self.active || self.active == self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.after_close(cx);
    }

    pub fn close_active(&mut self, cx: &mut Context<Self>) {
        self.close(self.active, cx);
    }

    fn close_all(&mut self, except: Option<usize>, cx: &mut Context<Self>) {
        let kept: Option<Entity<DiffPanel>> = except.and_then(|index| self.tabs.get(index).cloned());
        self.tabs = kept.into_iter().collect();
        self.active = 0;
        self.after_close(cx);
    }

    fn after_close(&mut self, cx: &mut Context<Self>) {
        self.sync(cx);
        if self.tabs.is_empty() {
            update_layout(cx, |layout| layout.set_open(Panel::Viewer, false));
        }
    }

    fn render_tab(&self, index: usize, tab: &Entity<DiffPanel>, cx: &mut Context<Self>) -> AnyElement {
        let document: &Document = &tab.read(cx).document;
        let is_active: bool = index == self.active;
        let name: String = document.file_name().to_owned();
        let (glyph, tooltip): (AnyElement, String) = match document {
            Document::File { path } => (file_icon(&name), path.clone()),
            Document::Diff { source, change } => {
                let origin: String = match source {
                    DiffSource::Worktree => "local changes".into(),
                    DiffSource::Commit { id, .. } => format!("commit {}", &id.to_string()[..10]),
                };
                let glyph: AnyElement = icon("git-compare", px(14.), rgb(TEXT_DIM)).into_any_element();
                (glyph, format!("{}, {origin}", change.path))
            }
        };
        let color: gpui::Rgba = match document {
            Document::Diff { source: DiffSource::Commit { .. }, change } => change_color(change.kind),
            _ => self.model.read(cx).change_of(document.path()).map_or(rgb(TEXT), |change| change_color(change.kind)),
        };
        div()
            .id(("file-tab", tab.entity_id()))
            .group("file-tab")
            .flex()
            .flex_none()
            .items_center()
            .h(CONTROL_HEIGHT)
            .pl(px(8.))
            .pr(px(5.))
            .gap(px(6.))
            .rounded(CONTROL_RADIUS)
            .when(is_active, |tab| tab.bg(rgb(SELECTION_INACTIVE)))
            .when(!is_active, |tab| tab.hover(|style| style.bg(rgb(HOVER))))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .child(glyph)
            .child(div().max_w(px(240.)).truncate().text_color(color).child(name))
            .child(
                close_button(("close-file", index))
                    .when(!is_active, |close| close.invisible().group_hover("file-tab", |style| style.visible()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.close(index, cx);
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.activate(index, cx)))
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.is_middle_click() {
                    this.close(index, cx);
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, _| this.context = index))
            .into_any_element()
    }
}

impl Render for ViewerPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tools: Option<AnyElement> =
            self.tabs.get(self.active).cloned().map(|tab| tab.update(cx, |tab, cx| tab.render_tools(cx).into_any_element()));
        let header: gpui::Div = panel_header("Viewer").overflow_hidden().child(div().flex_1()).children(tools);
        let view: gpui::Div = div().flex().flex_col().size_full().child(header);
        let Some(active) = self.tabs.get(self.active) else {
            return view.child(empty_state("Select a file to see it here"));
        };
        let tabs: Vec<AnyElement> =
            self.tabs.iter().enumerate().map(|(index, tab)| self.render_tab(index, tab, cx)).collect();
        let panel: Entity<Self> = cx.entity();
        view.child(
            toolbar().child(
                div()
                    .id("file-tabs")
                    .flex()
                    .size_full()
                    .items_center()
                    .gap(px(4.))
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .children(tabs)
                    .context_menu(move |menu, _, _| {
                        let entry = |label: &'static str, run: fn(&mut Self, &mut Context<Self>)| {
                            let panel: Entity<Self> = panel.clone();
                            PopupMenuItem::new(label).on_click(move |_, _, cx| panel.update(cx, run))
                        };
                        menu.item(entry("Close", |panel, cx| panel.close(panel.context, cx)))
                            .item(entry("Close Others", |panel, cx| panel.close_all(Some(panel.context), cx)))
                            .item(entry("Close All", |panel, cx| panel.close_all(None, cx)))
                    }),
            ),
        )
        .child(div().flex_1().min_h_0().child(active.clone()))
    }
}
