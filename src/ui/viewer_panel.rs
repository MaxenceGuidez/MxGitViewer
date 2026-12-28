use super::diff_panel::DiffPanel;
use super::layout::is_simple;
use super::model::{Document, ModelEvent, RepoModel};
use super::theme::*;
use super::widgets::{Presence, close_button, file_icon, icon, menu_button, path_menus, toolbar};
use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, fill,
    linear_color_stop, linear_gradient, point, prelude::FluentBuilder as _, px, rgb, rgba, size,
};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::popover::Popover;
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::status::FileChange;
use std::path::PathBuf;

/// Width of the shade that tabs disappear in.
const SHADE_WIDTH: Pixels = px(28.);
const SCROLLBAR_HEIGHT: Pixels = px(2.);

/// Background of the application: open files and diffs, one tab each.
pub struct ViewerPanel {
    model: Entity<RepoModel>,
    tabs: Vec<Entity<DiffPanel>>,
    active: usize,
    /// Tab the context menu is about.
    context: usize,
    /// Tab whose tooltip would cover its menu, until the mouse leaves it.
    quiet: Option<usize>,
    scroll: ScrollHandle,
    /// Some tabs are out of sight.
    is_overflowing: bool,
    /// The list of tabs out of sight is open.
    is_listing: bool,
    /// Mouse over the bar of tabs.
    presence: Presence,
}

impl ViewerPanel {
    pub fn new(model: Entity<RepoModel>) -> Self {
        Self {
            model,
            tabs: Vec::new(),
            active: 0,
            context: 0,
            quiet: None,
            scroll: ScrollHandle::new(),
            is_overflowing: false,
            is_listing: false,
            presence: Presence::default(),
        }
    }

    /// Path of the document on screen, from the root of the repository.
    pub fn path(&self, cx: &App) -> Option<String> {
        self.tabs.get(self.active).map(|tab| tab.read(cx).document.path().to_owned())
    }

    pub fn is_loading(&self, cx: &App) -> bool {
        self.tabs.get(self.active).is_some_and(|tab| tab.read(cx).is_loading())
    }

    /// Only the tab on screen follows the working tree.
    fn sync(&mut self, cx: &mut Context<Self>) {
        for (index, tab) in self.tabs.iter().enumerate() {
            let is_visible: bool = index == self.active;
            tab.update(cx, |tab, cx| tab.set_visible(is_visible, cx));
        }
        cx.notify();
    }

    pub fn open(&mut self, document: Document, cx: &mut Context<Self>) {
        let known: Option<usize> = self.tabs.iter().position(|tab| tab.read(cx).document.is_same(&document));
        self.active = known.unwrap_or_else(|| {
            let model: Entity<RepoModel> = self.model.clone();
            let position: usize = (self.active + 1).min(self.tabs.len());
            let tab: Entity<DiffPanel> = cx.new(|cx| DiffPanel::new(model, document, cx));
            cx.observe(&tab, |_, _, cx| cx.notify()).detach();
            self.tabs.insert(position, tab);
            position
        });
        self.scroll.scroll_to_item(self.active);
        self.sync(cx);
    }

    fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        self.active = index;
        self.scroll.scroll_to_item(index);
        self.sync(cx);
    }

    fn close(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() { return; }
        self.tabs.remove(index);
        if index < self.active || self.active == self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.sync(cx);
    }

    pub fn close_active(&mut self, cx: &mut Context<Self>) {
        self.close(self.active, cx);
    }

    fn close_all(&mut self, except: Option<usize>, cx: &mut Context<Self>) {
        let kept: Option<Entity<DiffPanel>> = except.and_then(|index| self.tabs.get(index).cloned());
        self.tabs = kept.into_iter().collect();
        self.active = 0;
        self.sync(cx);
    }

    fn tab_menu(menu: PopupMenu, panel: &Entity<Self>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
        let viewer: &Self = panel.read(cx);
        let Some(tab) = viewer.tabs.get(viewer.context) else { return menu };
        let document: Document = tab.read(cx).document.clone();
        let is_only: bool = viewer.tabs.len() == 1;
        let model: Entity<RepoModel> = viewer.model.clone();
        let state: &RepoModel = model.read(cx);
        let path: String = document.path().to_owned();
        let workdir: PathBuf = state.workdir.clone();
        let change: Option<FileChange> = state.change_of(&path).cloned();
        let has_file: bool = workdir.join(&path).is_file();
        let open = |label: &'static str, document: Option<Document>| {
            let model: Entity<RepoModel> = model.clone();
            PopupMenuItem::new(label).disabled(document.is_none()).on_click(move |_, _, cx| {
                let Some(document) = document.clone() else { return };
                model.update(cx, |_, cx| cx.emit(ModelEvent::Open(document)));
            })
        };
        let other: PopupMenuItem = match document {
            Document::File { .. } => {
                open("Show diff", change.map(|change| Document::Diff { source: DiffSource::Worktree, change }))
            }
            Document::Diff { .. } => open("Show file", has_file.then(|| Document::File { path: path.clone() })),
        };
        let entry = |label: &'static str, run: fn(&mut Self, &mut Context<Self>)| {
            let panel: Entity<Self> = panel.clone();
            PopupMenuItem::new(label).on_click(move |_, _, cx| panel.update(cx, run))
        };
        let history: PopupMenuItem = {
            let model: Entity<RepoModel> = model.clone();
            let path: String = path.clone();
            PopupMenuItem::new("Show history")
                .on_click(move |_, _, cx| model.update(cx, |model, cx| model.show_history(path.clone(), cx)))
        };
        let menu: PopupMenu = menu
            .item(entry("Close", |panel, cx| panel.close(panel.context, cx)))
            .item(entry("Close others", |panel, cx| panel.close_all(Some(panel.context), cx)).disabled(is_only))
            .item(entry("Close all", |panel, cx| panel.close_all(None, cx)))
            .separator()
            .item(other)
            .item(history)
            .separator();
        path_menus(menu, workdir, vec![path], window, cx)
    }

    /// Tabs cut off on the left and on the right of the bar.
    fn hidden_tabs(&self) -> [Vec<usize>; 2] {
        let area: Bounds<Pixels> = self.scroll.bounds();
        let offset: Pixels = self.scroll.offset().x;
        let bounds = |index: &usize| self.scroll.bounds_for_item(*index);
        let is_left = |index: &usize| bounds(index).is_some_and(|tab| tab.left() + offset < area.left() - px(1.));
        let is_right = |index: &usize| bounds(index).is_some_and(|tab| tab.right() + offset > area.right() + px(1.));
        let left: Vec<usize> = (0..self.tabs.len()).filter(is_left).collect();
        let right: Vec<usize> = (0..self.tabs.len()).filter(|index| is_right(index) && !is_left(index)).collect();
        [left, right]
    }

    fn render_hidden_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let panel: Entity<Self> = cx.entity();
        Popover::new("hidden-tabs-list")
            .trigger(menu_button("hidden-tabs", icon("chevron-down", px(15.), rgb(TEXT))).tooltip("Show hidden tabs"))
            .anchor(gpui::Anchor::TopRight)
            .open(self.is_listing)
            .on_open_change(cx.listener(|this, is_open: &bool, _, cx| {
                this.is_listing = *is_open;
                cx.notify();
            }))
            .p(px(6.))
            // made again on every frame, so that it follows the bar while it scrolls
            .content(move |_, _, cx| panel.update(cx, |panel, cx| panel.render_hidden_list(cx)))
    }

    fn render_hidden_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let [left, right] = self.hidden_tabs();
        let has_both: bool = !left.is_empty() && !right.is_empty();
        let mut row = |index: usize| {
            let document: Document = self.tabs[index].read(cx).document.clone();
            div()
                .id(("hidden-tab", index))
                .flex()
                .flex_none()
                .items_center()
                .h(CONTROL_HEIGHT)
                .px(px(8.))
                .gap(px(7.))
                .rounded(px(5.))
                .hover(|style| style.bg(rgb(CONTROL_HOVER)))
                .child(glyph_of(&document))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(self.color_of(&document, cx))
                        .child(document.file_name().to_owned()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.is_listing = false;
                    this.activate(index, cx);
                }))
                .into_any_element()
        };
        let left: Vec<AnyElement> = left.into_iter().map(&mut row).collect();
        let right: Vec<AnyElement> = right.into_iter().map(&mut row).collect();
        div()
            .id("hidden-list")
            .flex()
            .flex_col()
            .w(px(280.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .children(left)
            .when(has_both, |list| list.child(div().flex_none().h(px(1.)).my(px(5.)).bg(rgb(CONTROL_BORDER))))
            .children(right)
            .into_any_element()
    }

    /// Thin bar above the tabs, telling where the ones on screen are.
    fn render_scrollbar(&self) -> gpui::Div {
        let scroll: ScrollHandle = self.scroll.clone();
        let bar = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let (limit, hidden): (Pixels, Pixels) = (scroll.max_offset().x, -scroll.offset().x);
                if limit <= px(0.) { return; }
                let width: Pixels = bounds.size.width;
                let factor: f32 = width / (width + limit);
                let thumb: Bounds<Pixels> = Bounds::new(
                    point(bounds.left() + hidden * factor, bounds.top()),
                    size(width * factor, SCROLLBAR_HEIGHT),
                );
                window.paint_quad(fill(thumb, rgb(0x4b4d52)));
            },
        );
        div().absolute().inset_0().child(bar.size_full())
    }

    /// Shades over the ends of the bar.
    fn render_overflow(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let scroll: ScrollHandle = self.scroll.clone();
        let measured: ScrollHandle = self.scroll.clone();
        let (active, was_overflowing): (usize, bool) = (self.active, self.is_overflowing);
        let panel: gpui::WeakEntity<Self> = cx.weak_entity();
        canvas(
            move |_, window, cx| {
                // sizes are only known once the tabs are laid out
                let is_overflowing: bool = measured.max_offset().x > px(0.);
                if is_overflowing == was_overflowing { return; }
                window.defer(cx, move |_, cx| {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.is_overflowing = is_overflowing;
                        panel.scroll.scroll_to_item(active);
                        cx.notify();
                    });
                });
            },
            move |bounds, (), window, _| {
                let (limit, hidden): (Pixels, Pixels) = (scroll.max_offset().x, -scroll.offset().x);
                if limit <= px(0.) { return; }
                let shade = |left: Pixels| Bounds::new(point(left, bounds.top()), size(SHADE_WIDTH, bounds.size.height));
                let (solid, clear) = (rgb(ISLAND), rgba(ISLAND << 8));
                if hidden > px(0.) {
                    let fade = linear_gradient(90., linear_color_stop(solid, 0.), linear_color_stop(clear, 1.));
                    window.paint_quad(fill(shade(bounds.left()), fade));
                }
                if hidden < limit {
                    let fade = linear_gradient(90., linear_color_stop(clear, 0.), linear_color_stop(solid, 1.));
                    window.paint_quad(fill(shade(bounds.right() - SHADE_WIDTH), fade));
                }
            },
        )
        .absolute()
        .inset_0()
    }

    fn color_of(&self, document: &Document, cx: &App) -> gpui::Rgba {
        match document {
            Document::Diff { source: DiffSource::Commit { .. }, change } => change_color(change.kind),
            _ => self.model.read(cx).change_of(document.path()).map_or(rgb(TEXT), |change| change_color(change.kind)),
        }
    }

    fn render_tab(&self, index: usize, tab: &Entity<DiffPanel>, cx: &mut Context<Self>) -> AnyElement {
        let document: &Document = &tab.read(cx).document;
        let is_active: bool = index == self.active;
        let name: String = document.file_name().to_owned();
        let glyph: AnyElement = glyph_of(document);
        let tooltip: String = match document {
            Document::File { path } => path.clone(),
            Document::Diff { source, change } => {
                let origin: String = match source {
                    DiffSource::Worktree => "local changes".into(),
                    DiffSource::Commit { id, .. } => format!("commit {}", &id.to_string()[..10]),
                };
                format!("{}, {origin}", change.path)
            }
        };
        let color: gpui::Rgba = self.color_of(document, cx);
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
            .when(self.quiet != Some(index), |tab| {
                tab.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            })
            .on_hover(cx.listener(|this, is_hovered: &bool, _, cx| {
                if !is_hovered && this.quiet.take().is_some() {
                    cx.notify();
                }
            }))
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
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                this.context = index;
                this.quiet = Some(index);
                cx.notify();
            }))
            .into_any_element()
    }
}

fn glyph_of(document: &Document) -> AnyElement {
    match document {
        Document::File { .. } => file_icon(document.file_name()),
        Document::Diff { .. } => icon("diff-arrows", px(15.), rgb(TEXT_DIM)).into_any_element(),
    }
}

fn render_empty(is_simple: bool) -> gpui::Div {
    let shortcut = |label: &'static str, keys: &'static str| {
        div()
            .flex()
            .w(px(230.))
            .justify_between()
            .child(div().text_color(rgb(TEXT_FAINT)).child(label))
            .child(div().text_color(rgb(LINK)).child(keys))
    };
    let page: gpui::Div = div()
        .flex()
        .flex_col()
        .size_full()
        .overflow_hidden()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(div().pb(px(8.)).text_color(rgb(TEXT_DIM)).child("Open a file or pick a change to see its diff"));
    if is_simple { return page; }
    page
        .child(shortcut("Files", "Alt+1"))
        .child(shortcut("Changes", "Alt+0"))
        .child(shortcut("History", "Alt+9"))
        .child(shortcut("Find files", "Ctrl+P"))
        .child(shortcut("Search the history", "Ctrl+F"))
        .child(shortcut("Simple interface", "Ctrl+Shift+M"))
}

impl Render for ViewerPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view: gpui::Div = div().flex().flex_col().size_full();
        let Some(active) = self.tabs.get(self.active).cloned() else { return view.child(render_empty(is_simple(cx))) };
        let views: AnyElement = active.update(cx, |tab, cx| tab.render_views(cx).into_any_element());
        let tabs: Vec<AnyElement> =
            self.tabs.iter().enumerate().map(|(index, tab)| self.render_tab(index, tab, cx)).collect();
        let panel: Entity<Self> = cx.entity();
        view.child(
            toolbar()
                .relative()
                .overflow_hidden()
                .child(self.presence.watch(cx.weak_entity(), |this: &mut Self| &mut this.presence))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w(px(120.))
                        .h_full()
                        .child(
                            div()
                                .id("file-tabs")
                                .flex()
                                .size_full()
                                .items_center()
                                .gap(px(4.))
                                .overflow_x_scroll()
                                .track_scroll(&self.scroll)
                                .children(tabs)
                                .context_menu(move |menu, window, cx| Self::tab_menu(menu, &panel, window, cx)),
                        )
                        .child(self.render_overflow(cx))
                        .children(self.presence.reveal(self.render_scrollbar(), window)),
                )
                .when(self.is_overflowing, |bar| bar.child(self.render_hidden_tabs(cx)))
                .child(views),
        )
        .child(div().flex_1().min_h_0().child(active))
    }
}
