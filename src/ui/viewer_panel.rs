use super::diff_panel::DiffPanel;
use super::drops::{self, Answer};
use super::file_icons::file_icon;
use super::file_menu::file_menu;
use super::files_panel::{MAX_OPENED, moved};
use super::init_dialog::InitDialog;
use super::layout::is_simple;
use super::model::{Document, RepoModel};
use super::shortcuts::Shortcut;
use super::tab_strip::{Behavior, TabStrip, move_item};
use super::theme::*;
use super::widgets::{MenuEntry as _, button, close_button, dragged_label, icon, toolbar};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, DragMoveEvent, Entity, ExternalPaths, Focusable as _,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::Disableable as _;
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::filesystem;
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::language::tr;
use mx_git_viewer::text;
use mx_git_viewer::logs;
use std::path::PathBuf;

/// Position of the tab being moved.
#[derive(Clone, Copy)]
struct DraggedFile(usize);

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
                activate: |panel, index, window, cx| panel.activate(index, window, cx),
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

    pub fn is_blaming(&self, cx: &App) -> bool {
        self.tabs.get(self.active).is_some_and(|tab| tab.read(cx).is_blaming(cx))
    }

    /// Only the tab on screen follows the working tree.
    fn sync(&mut self, cx: &mut Context<Self>) {
        for (index, tab) in self.tabs.iter().enumerate() {
            let is_visible: bool = index == self.active;
            tab.update(cx, |tab, cx| tab.set_visible(is_visible, cx));
        }
        cx.notify();
    }

    /// Same as `open`, at a line of the working tree.
    pub fn open_at(&mut self, document: Document, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open(document, window, cx);
        self.tabs[self.active].update(cx, |tab, cx| tab.go_to_line(line, window, cx));
    }

    pub fn open_blame(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Document::File { path }, window, cx);
        self.tabs[self.active].update(cx, |tab, cx| tab.show_blame(cx));
    }

    /// Keeps the tabs of files that moved, and closes the ones of files that were deleted.
    pub fn follow(&mut self, from: &str, to: Option<&str>, cx: &mut Context<Self>) {
        let mut closed: Vec<usize> = Vec::new();
        for (index, tab) in self.tabs.iter().enumerate() {
            let path: String = tab.read(cx).document.path().to_owned();
            match moved(path.clone(), from, to) {
                Some(new) if new != path => tab.update(cx, |tab, cx| tab.follow_file(new, cx)),
                None if matches!(tab.read(cx).document, Document::File { .. }) => closed.push(index),
                _ => {}
            }
        }
        closed.into_iter().rev().for_each(|index| self.close(index, cx));
        cx.notify();
    }

    pub fn open(&mut self, document: Document, window: &mut Window, cx: &mut Context<Self>) {
        logs::action(format_args!("Open {document}"));
        let known: Option<usize> = self.tabs.iter().position(|tab| tab.read(cx).document.is_same(&document));
        self.active = known.unwrap_or_else(|| {
            let model: Entity<RepoModel> = self.model.clone();
            let position: usize = (self.active + 1).min(self.tabs.len());
            let tab: Entity<DiffPanel> = cx.new(|cx| DiffPanel::new(model, document, window, cx));
            cx.observe(&tab, |_, _, cx| cx.notify()).detach();
            self.tabs.insert(position, tab);
            self.strip.opened(position);
            position
        });
        self.show_active(cx);
        self.focus_diff(window, cx);
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(index) {
            logs::action(format_args!("Tab {}", tab.read(cx).document));
        }
        self.active = index;
        self.show_active(cx);
        self.focus_diff(window, cx);
    }

    fn show_active(&mut self, cx: &mut Context<Self>) {
        self.strip.show(self.active);
        self.sync(cx);
    }

    /// Gives the focus to the diff on screen, whose cursor is always there.
    fn focus_diff(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        if matches!(tab.read(cx).document, Document::Diff { .. }) {
            tab.focus_handle(cx).focus(window, cx);
        }
    }

    fn close_from(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close(index, cx);
        self.focus_diff(window, cx);
    }

    fn close(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index).cloned() else { return };
        logs::action(format_args!("Close {}", tab.read(cx).document));
        if !tab.update(cx, |tab, cx| tab.save_now(cx)) {
            self.keep(index, cx);
            return;
        }
        self.strip.closed([index]);
        self.tabs.remove(index);
        if index < self.active || self.active == self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.sync(cx);
    }

    /// Shows a tab that cannot be closed, since its edits would be lost.
    fn keep(&mut self, index: usize, cx: &mut Context<Self>) {
        self.active = index;
        self.show_active(cx);
        let name: String = self.tabs[index].read(cx).document.file_name().to_owned();
        self.model.update(cx, |model, cx| {
            model.notice(text!("{name} could not be saved. Choose which version to keep, or undo your edits.", name), true, cx);
        });
    }

    /// Looks for some words in the file on screen. Returns whether it can.
    pub fn search(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.tabs.get(self.active).is_some_and(|tab| tab.update(cx, |tab, cx| tab.search(window, cx)))
    }

    /// What is selected in the text on screen.
    pub fn selected_words(&self, cx: &App) -> Option<String> {
        self.tabs.get(self.active)?.read(cx).selected_words(cx)
    }

    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_from(self.active, window, cx);
    }

    fn close_all(&mut self, except: Option<usize>, cx: &mut Context<Self>) {
        let excepted: Option<Entity<DiffPanel>> = except.and_then(|index| self.tabs.get(index).cloned());
        let closed = |tab: &Entity<DiffPanel>, cx: &mut Context<Self>| {
            excepted.as_ref() != Some(tab) && tab.update(cx, |tab, cx| tab.save_now(cx))
        };
        let count: usize = self.tabs.len();
        let mut places: Vec<usize> = Vec::new();
        for (index, tab) in std::mem::take(&mut self.tabs).into_iter().enumerate() {
            if closed(&tab, cx) { places.push(index) } else { self.tabs.push(tab) }
        }
        self.strip.closed(places);
        self.active = 0;
        if count > 0 && self.tabs.len() > usize::from(excepted.is_some()) {
            let index: usize = self.tabs.iter().position(|tab| Some(tab) != excepted.as_ref()).unwrap_or(0);
            self.keep(index, cx);
            return;
        }
        self.sync(cx);
    }

    fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        logs::action(format_args!("Move the tab {from} to {to}"));
        self.active = move_item(&mut self.tabs, self.active, from, to);
        cx.notify();
    }

    fn tab_menu(menu: PopupMenu, panel: &Entity<Self>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
        let viewer: &Self = panel.read(cx);
        let Some(tab) = viewer.tabs.get(viewer.context) else { return menu };
        let tab: Entity<DiffPanel> = tab.clone();
        let path: String = tab.read(cx).document.path().to_owned();
        let is_only: bool = viewer.tabs.len() == 1;
        let model: Entity<RepoModel> = viewer.model.clone();
        let entry = |label: &'static str, run: fn(&mut Self, &mut Context<Self>)| {
            let panel: Entity<Self> = panel.clone();
            PopupMenuItem::new(label).on_choose(move |_, _, cx| panel.update(cx, run))
        };
        let menu: PopupMenu = menu
            .item(entry(tr("Close"), |panel, cx| panel.close(panel.context, cx)))
            .item(entry(tr("Close others"), |panel, cx| panel.close_all(Some(panel.context), cx))
                .unless(is_only.then_some(tr("There is no other tab"))))
            .item(entry(tr("Close all"), |panel, cx| panel.close_all(None, cx)))
            .separator();
        file_menu(menu, &model, &path, Some(&tab), window, cx)
    }

    /// Color of the name of a tab. The files from outside have their own background instead.
    fn color_of(&self, tab: &DiffPanel, cx: &App) -> gpui::Rgba {
        match &tab.document {
            Document::Diff { source: DiffSource::Commit { .. }, change } => change_color(change.kind, cx),
            document if document.is_outside() => rgb(TEXT),
            _ if tab.is_ignored => rgb(IGNORED),
            document => self.model.read(cx).change_of(document.path()).map_or(rgb(TEXT), |change| change_color(change.kind, cx)),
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
            .child(div().flex_1().min_w_0().truncate().text_color(self.color_of(tab.read(cx), cx)).child(name))
            .into_any_element()
    }

    fn render_tab(&self, index: usize, tab: &Entity<DiffPanel>, cx: &mut Context<Self>) -> AnyElement {
        let document: &Document = &tab.read(cx).document;
        let is_active: bool = index == self.active;
        let name: String = document.file_name().to_owned();
        let label: String = name.clone();
        let is_outside: bool = document.is_outside();
        let dragged: Document = document.clone();
        let workdir: PathBuf = self.model.read(cx).workdir.clone();
        let glyph: AnyElement = glyph_of(document);
        let tooltip: String = document.to_string();
        let color: gpui::Rgba = self.color_of(tab.read(cx), cx);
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
            .when(is_outside, |tab| tab.bg(rgba(ORANGE_TINT)))
            .when(is_active, |tab| tab.bg(rgb(if is_outside { ORANGE_ACTIVE } else { SELECTION_INACTIVE })))
            .when(!is_active, |tab| tab.hover(|style| style.bg(if is_outside { rgba(ORANGE_HOVER) } else { rgb(HOVER) })))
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
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_from(index, window, cx);
                    })),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.activate(index, window, cx)))
            .on_drag(DraggedFile(index), move |_, _, window, cx| {
                drops::carry(vec![dragged.clone()], workdir.clone(), window, cx);
                cx.new(|_| dragged_label(label.clone()))
            })
            .drag_over::<DraggedFile>(|style, _, _, _| style.bg(rgb(SELECTION)))
            .on_drop(cx.listener(move |this, moved: &DraggedFile, _, cx| this.move_tab(moved.0, index, cx)))
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.is_middle_click() {
                    this.close_from(index, window, cx);
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                logs::action(format_args!("Right click on the tab {}", this.tabs[index].read(cx).document));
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
                .child(tr("This folder is not a repository yet")),
        )
        .child(text(tr("Its files can be opened and edited here. With a repository, you also get")))
        .child(text(tr("their history, their changes, branches and remotes.")))
        .child(
            div().pt(px(12.)).child(
                button("create-from-page", tr("Create repository"))
                    .primary()
                    .disabled(!is_idle)
                    .on_click(move |_, window, cx| InitDialog::open(model.clone(), window, cx)),
            ),
        )
}

fn render_empty(is_simple: bool, cx: &App) -> gpui::Div {
    let row = |(label, shortcut): (&'static str, Shortcut)| {
        div()
            .flex()
            .w(px(290.))
            .justify_between()
            .child(div().text_color(rgb(TEXT_FAINT)).child(label))
            .child(div().text_color(rgb(LINK)).child(shortcut.shown_keys(cx)[0].clone()))
    };
    let page: gpui::Div = div()
        .flex()
        .flex_col()
        .size_full()
        .overflow_hidden()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(div().pb(px(8.)).text_color(rgb(TEXT_DIM)).child(tr("Open a file or pick a change to see its diff")));
    if is_simple { return page; }
    let shortcuts: [(&str, Shortcut); 7] = [
        (tr("Files"), Shortcut::Files),
        (tr("Changes"), Shortcut::Changes),
        (tr("History"), Shortcut::History),
        (tr("Find files"), Shortcut::FindFiles),
        (tr("Search in every file"), Shortcut::FindText),
        (tr("Search the history"), Shortcut::Search),
        (tr("Simple interface"), Shortcut::SwitchInterface),
    ];
    page.children(shortcuts.into_iter().filter(|(_, shortcut)| shortcut.is_on(cx)).map(row))
}

impl Render for ViewerPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view: gpui::Div = div()
            .flex()
            .flex_col()
            .size_full()
            .on_drag_move(|event: &DragMoveEvent<ExternalPaths>, _, cx| {
                if !event.bounds.contains(&event.event.position) { return; }
                drops::answer(match event.drag(cx).paths().iter().any(|path| path.is_file()) {
                    true => Answer::Open,
                    false => Answer::Refused(tr("Only files open here. Drop folders on the list of files.").into()),
                });
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let workdir: PathBuf = this.model.read(cx).workdir.clone();
                for path in paths.paths().iter().filter(|path| path.is_file()).take(MAX_OPENED) {
                    this.open(Document::File { path: filesystem::path_in(&workdir, path) }, window, cx);
                }
            }));
        let Some(active) = self.tabs.get(self.active).cloned() else {
            return view.child(match self.model.read(cx).is_repository() {
                true => render_empty(is_simple(cx), cx),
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
