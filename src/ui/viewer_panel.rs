use super::diff_panel::DiffPanel;
use super::init_dialog::InitDialog;
use super::layout::is_simple;
use super::model::{Document, ModelEvent, RepoModel};
use super::tab_strip::{Behavior, TabStrip};
use super::theme::*;
use super::widgets::{button, close_button, file_icon, icon, path_menus, toolbar};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::Disableable as _;
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::status::FileChange;
use std::path::PathBuf;

/// Background of the application: open files and diffs, one tab each.
pub struct ViewerPanel {
    model: Entity<RepoModel>,
    tabs: Vec<Entity<DiffPanel>>,
    active: usize,
    /// Tab the context menu is about.
    context: usize,
    /// Tab whose tooltip would cover its menu, until the mouse leaves it.
    quiet: Option<usize>,
    strip: TabStrip<Self>,
}

impl ViewerPanel {
    pub fn new(model: Entity<RepoModel>) -> Self {
        Self {
            model,
            tabs: Vec::new(),
            active: 0,
            context: 0,
            quiet: None,
            strip: TabStrip::new(Behavior {
                id: "file-tabs",
                background: ISLAND,
                strip: |panel| &mut panel.strip,
                describe: Self::describe_tab,
                activate: |panel, index, _, cx| panel.activate(index, cx),
            }),
        }
    }

    /// Path of the document on screen, from the root of the repository.
    pub fn path(&self, cx: &App) -> Option<String> {
        self.tabs.get(self.active).map(|tab| tab.read(cx).document.path().to_owned())
    }

    /// Documents of the tabs, the one on screen last.
    pub fn documents(&self, cx: &App) -> Vec<Document> {
        let others = self.tabs.iter().enumerate().filter(|(index, _)| *index != self.active).map(|(_, tab)| tab);
        others.chain(self.tabs.get(self.active)).map(|tab| tab.read(cx).document.clone()).collect()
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
        self.strip.show(self.active);
        self.sync(cx);
    }

    fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        self.active = index;
        self.strip.show(index);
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
        let is_repository: bool = state.is_repository();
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
            .when(is_repository, |menu| menu.item(other).item(history).separator());
        path_menus(menu, workdir, vec![path], window, cx)
    }

    fn color_of(&self, document: &Document, cx: &App) -> gpui::Rgba {
        match document {
            Document::Diff { source: DiffSource::Commit { .. }, change } => change_color(change.kind),
            _ => self.model.read(cx).change_of(document.path()).map_or(rgb(TEXT), |change| change_color(change.kind)),
        }
    }

    /// Tab in the list of the ones out of sight.
    fn describe_tab(&self, index: usize, cx: &App) -> AnyElement {
        let Some(tab) = self.tabs.get(index) else { return div().into_any_element() };
        let document: &Document = &tab.read(cx).document;
        let name: String = document.file_name().to_owned();
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(7.))
            .child(glyph_of(document))
            .child(div().flex_1().min_w_0().truncate().text_color(self.color_of(document, cx)).child(name))
            .into_any_element()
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

/// Page of a plain folder: everything else needs a repository.
fn render_folder(model: &Entity<RepoModel>, cx: &App) -> gpui::Div {
    let text = |text: &'static str| div().text_color(rgb(TEXT_DIM)).child(text);
    let is_idle: bool = model.read(cx).busy.is_none();
    let model: Entity<RepoModel> = model.clone();
    div()
        .flex()
        .flex_col()
        .size_full()
        .overflow_hidden()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(icon("folder-git-2", px(40.), rgb(TEXT_FAINT)))
        .child(
            div()
                .pt(px(8.))
                .text_size(px(16.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("This folder is not a repository yet"),
        )
        .child(text("Its files can be read here. With a repository, you also get"))
        .child(text("their history, their changes, branches and remotes."))
        .child(
            div().pt(px(12.)).child(
                button("create-from-page", "Create repository")
                    .primary()
                    .disabled(!is_idle)
                    .on_click(move |_, window, cx| InitDialog::open(model.clone(), window, cx)),
            ),
        )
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
        let Some(active) = self.tabs.get(self.active).cloned() else {
            return view.child(match self.model.read(cx).is_repository() {
                true => render_empty(is_simple(cx)),
                false => render_folder(&self.model, cx),
            });
        };
        let views: AnyElement = active.update(cx, |tab, cx| tab.render_views(cx).into_any_element());
        let tabs: Vec<AnyElement> =
            self.tabs.iter().enumerate().map(|(index, tab)| self.render_tab(index, tab, cx)).collect();
        let panel: Entity<Self> = cx.entity();
        view.child(
            toolbar()
                .overflow_hidden()
                .child(
                    self.strip
                        .render(tabs, self.active, window, cx)
                        .id("file-strip")
                        .flex_1()
                        .min_w(px(120.))
                        .context_menu(move |menu, window, cx| Self::tab_menu(menu, &panel, window, cx)),
                )
                .children(self.strip.render_hidden_tabs(self.tabs.len(), cx))
                .child(views),
        )
        .child(div().flex_1().min_h_0().child(active))
    }
}
