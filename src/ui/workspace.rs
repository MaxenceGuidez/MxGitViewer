use super::clone_dialog::CloneDialog;
use super::git_updates::GitUpdates;
use super::layout::{SharedLayout, layout};
use super::model::RepoModel;
use super::repo_view::RepoView;
use super::settings_dialog::{SettingsDialog, notice_dot};
use super::theme::*;
use super::widgets::{button, close_button, dragged_label, icon, icon_button, menu_button};
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Div, Entity, Focusable as _, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    PathPromptOptions, Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, WindowBounds, div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::notification::Notification;
use gpui_component::tooltip::Tooltip;
use gpui_component::{TitleBar, WindowExt as _};
use mx_git_viewer::settings::Settings;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SAVE_DELAY: Duration = Duration::from_millis(500);

/// Position of the project being moved.
#[derive(Clone, Copy)]
struct DraggedTab(usize);

struct Tab {
    path: PathBuf,
    name: SharedString,
    /// Opened on first display, so that startup only loads one repository.
    view: Option<Entity<RepoView>>,
    observer: Option<Subscription>,
}

impl Tab {
    fn new(path: PathBuf) -> Self {
        let name: SharedString =
            path.file_name().map_or_else(|| "repository".into(), |name| name.to_string_lossy().into_owned().into());
        Self { path, name, view: None, observer: None }
    }
}

pub struct Workspace {
    settings: Settings,
    tabs: Vec<Tab>,
    active: usize,
    updates: Entity<GitUpdates>,
    save_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(settings: Settings, requested: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let updates: Entity<GitUpdates> = cx.new(GitUpdates::new);
        let subscriptions: Vec<Subscription> = vec![
            cx.observe(&updates, |_, _, cx| cx.notify()),
            cx.observe_global::<SharedLayout>(Self::keep_layout),
            cx.observe_window_activation(window, |this, window, cx| {
                let is_active: bool = window.is_window_active();
                this.set_active_visible(is_active, cx);
                if !is_active {
                    this.save(window);
                }
            }),
            cx.on_release(|this, _| {
                let _ = this.settings.save();
            }),
        ];
        let tabs: Vec<Tab> = settings.open.iter().filter(|path| path.exists()).cloned().map(Tab::new).collect();
        let active: usize = settings.active.min(tabs.len().saturating_sub(1));
        let mut workspace: Self = Self { settings, tabs, active, updates, save_task: None, _subscriptions: subscriptions };
        match requested {
            Some(path) => workspace.open(&path, window, cx),
            None => workspace.activate(active, window, cx),
        }
        workspace
    }

    /// Saves the layout once it stops changing.
    fn keep_layout(&mut self, cx: &mut Context<Self>) {
        self.settings.layout = layout(cx).clone();
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = this.update(cx, |this, _| this.remember_tabs());
        }));
    }

    fn save(&mut self, window: &Window) {
        let bounds: WindowBounds = window.window_bounds();
        let (WindowBounds::Windowed(area) | WindowBounds::Maximized(area) | WindowBounds::Fullscreen(area)) = bounds;
        self.settings.window = Some(
            [area.origin.x, area.origin.y, area.size.width, area.size.height].map(f32::from),
        );
        self.settings.maximized = !matches!(bounds, WindowBounds::Windowed(_));
        self.remember_tabs();
    }

    fn remember_tabs(&mut self) {
        self.settings.open = self.tabs.iter().map(|tab| tab.path.clone()).collect();
        self.settings.active = self.active;
        let _ = self.settings.save();
    }

    fn set_active_visible(&self, is_visible: bool, cx: &mut Context<Self>) {
        if let Some(view) = self.active_view() {
            view.read(cx).model.clone().update(cx, |model, cx| model.set_visible(is_visible, cx));
        }
    }

    fn active_view(&self) -> Option<&Entity<RepoView>> {
        self.tabs.get(self.active)?.view.as_ref()
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.set_active_visible(false, cx);
        self.active = index;
        let Some(tab) = self.tabs.get_mut(index) else {
            cx.notify();
            return;
        };
        if tab.view.is_none() {
            let mut failure: Option<anyhow::Error> = None;
            let path: PathBuf = tab.path.clone();
            match RepoModel::create(&path, cx) {
                Ok(model) => {
                    tab.name = model.read(cx).name.clone();
                    tab.path = model.read(cx).workdir.clone();
                    tab.observer = Some(cx.observe(&model, |_, _, cx| cx.notify()));
                    tab.view = Some(cx.new(|cx| RepoView::new(model, window, cx)));
                    self.settings.remember(&self.tabs[index].path);
                }
                Err(error) => failure = Some(error),
            }
            if let Some(error) = failure {
                self.tabs.remove(index);
                self.active = index.saturating_sub(1);
                window.push_notification(Notification::error(format!("{error:#}")), cx);
            }
        }
        self.set_active_visible(true, cx);
        if let Some(view) = self.active_view() {
            view.focus_handle(cx).focus(window, cx);
        }
        self.remember_tabs();
        cx.notify();
    }

    pub fn open(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let index: usize = match self.tabs.iter().position(|tab| tab.path == path) {
            Some(index) => index,
            None => {
                self.tabs.push(Tab::new(path.to_owned()));
                self.tabs.len() - 1
            }
        };
        self.activate(index, window, cx);
    }

    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.remove(index);
        let active: usize = if index < self.active { self.active - 1 } else { self.active };
        self.activate(active.min(self.tabs.len().saturating_sub(1)), window, cx);
    }

    fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from >= self.tabs.len() || to >= self.tabs.len() { return; }
        let tab: Tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = match self.active {
            active if active == from => to,
            active if from < active && active <= to => active - 1,
            active if to <= active && active < from => active + 1,
            active => active,
        };
        self.remember_tabs();
        cx.notify();
    }

    fn clone_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // next to the repository used last
        let parent: PathBuf = self
            .settings
            .recent
            .first()
            .and_then(|path| path.parent())
            .map(Path::to_owned)
            .or_else(std::env::home_dir)
            .unwrap_or_default();
        let workspace: Entity<Self> = cx.entity();
        CloneDialog::open(parent, window, cx, move |path, window, cx| {
            workspace.update(cx, |workspace, cx| workspace.open(&path, window, cx));
        });
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options: PathPromptOptions = PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Open repository".into()),
        };
        let answer = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = answer.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                for path in &paths {
                    this.open(path, window, cx);
                }
            });
        })
        .detach();
    }

    fn render_tab(&self, index: usize, tab: &Tab, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_active: bool = index == self.active;
        let path: SharedString = tab.path.to_string_lossy().into_owned().into();
        let name: SharedString = tab.name.clone();
        div()
            .id(("tab", index))
            .group("tab")
            .flex()
            .flex_none()
            .items_center()
            .h(CONTROL_HEIGHT)
            .pl(px(10.))
            .pr(px(5.))
            .gap(px(5.))
            .rounded(px(6.))
            .when(is_active, |tab| tab.bg(rgb(0x3b3e44)))
            .when(!is_active, |tab| tab.text_color(rgb(TEXT_DIM)).hover(|style| style.bg(rgb(0x313338))))
            .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx))
            .child(tab.name.clone())
            .child(
                close_button(("close-tab", index))
                    .when(!is_active, |close| close.invisible().group_hover("tab", |style| style.visible()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(index, window, cx);
                    })),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| this.activate(index, window, cx)))
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.is_middle_click() {
                    this.close(index, window, cx);
                }
            }))
            .on_drag(DraggedTab(index), move |_, _, _, cx| cx.new(|_| dragged_label(name.clone())))
            .drag_over::<DraggedTab>(|style, _, _, _| style.bg(rgb(SELECTION)))
            .on_drop(cx.listener(move |this, moved: &DraggedTab, _, cx| this.move_tab(moved.0, index, cx)))
    }

    fn render_open_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let workspace: Entity<Self> = cx.entity();
        let recent: Vec<PathBuf> = self
            .settings
            .recent
            .iter()
            .filter(|path| !self.tabs.iter().any(|tab| tab.path == **path))
            .cloned()
            .collect();
        menu_button("open", icon("plus", px(15.), rgb(TEXT))).dropdown_menu(move |menu, _, _| {
            let browse: Entity<Self> = workspace.clone();
            let clone: Entity<Self> = workspace.clone();
            let menu: PopupMenu = menu
                .item(PopupMenuItem::new("Open Repository…").on_click(move |_, window, cx| {
                    browse.update(cx, |workspace, cx| workspace.browse(window, cx));
                }))
                .item(PopupMenuItem::new("Clone Repository…").on_click(move |_, window, cx| {
                    clone.update(cx, |workspace, cx| workspace.clone_repository(window, cx));
                }));
            recent.iter().fold(menu.separator(), |menu, path| {
                let workspace: Entity<Self> = workspace.clone();
                let path: PathBuf = path.clone();
                menu.item(PopupMenuItem::new(path.to_string_lossy().into_owned()).on_click(move |_, window, cx| {
                    workspace.update(cx, |workspace, cx| workspace.open(&path, window, cx));
                }))
            })
        })
    }

    fn render_actions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model: Entity<RepoModel> = self.active_view()?.read(cx).model.clone();
        let state: &RepoModel = model.read(cx);
        let branch: String = state.snapshot.refs.current_branch().map_or_else(|| "detached".to_owned(), str::to_owned);
        let (ahead, behind) = (state.status.ahead, state.status.behind);
        let busy: Option<SharedString> = state.busy.clone();
        let is_idle: bool = busy.is_none();
        let action = |id: &'static str, glyph: &str, label: String, tooltip: &'static str, run: fn(&mut RepoModel, &mut Context<RepoModel>)| {
            let model: Entity<RepoModel> = model.clone();
            title_button(id, glyph, label, tooltip, is_idle)
                .when(is_idle, |button| button.on_click(move |_, _, cx| model.update(cx, run)))
        };
        let count = |label: &str, count: u32| if count > 0 { format!("{label} {count}") } else { label.to_owned() };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(busy.map(|busy| div().pr(px(8.)).text_color(rgb(TEXT_DIM)).child(busy)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .pr(px(8.))
                        .child(icon("git-branch", px(14.), rgb(TEXT_DIM)))
                        .child(div().max_w(px(240.)).truncate().child(branch)),
                )
                .child(action("fetch", "refresh-cw", "Fetch".into(), "Fetch every remote", RepoModel::fetch))
                .child(action("pull", "arrow-down-left", count("Pull", behind), "Pull the current branch", RepoModel::pull))
                .child(action("push", "arrow-up-right", count("Push", ahead), "Push the current branch", RepoModel::push))
                .into_any_element(),
        )
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let updates: Entity<GitUpdates> = self.updates.clone();
        let notice: Option<&'static str> = match updates.read(cx) {
            updates if !updates.needs_attention() => None,
            updates if updates.installed.is_none() => Some("Settings: Git was not found on this computer"),
            _ => Some("Settings: a new version of Git is available"),
        };
        div()
            .relative()
            .flex_none()
            .mr(px(6.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                icon_button("settings", "settings", notice.unwrap_or("Settings"), true)
                    .on_click(move |_, window, cx| SettingsDialog::open(updates.clone(), window, cx)),
            )
            .when(notice.is_some(), |button| button.child(notice_dot().absolute().top(px(3.)).right(px(3.))))
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let recent: Vec<PathBuf> = self.settings.recent.iter().take(10).cloned().collect();
        div()
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(18.))
            .child(div().text_size(px(22.)).font_weight(gpui::FontWeight::SEMIBOLD).child("MxGitViewer"))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        button("browse", "Open Repository…")
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    )
                    .child(
                        button("clone", "Clone Repository…")
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| this.clone_repository(window, cx))),
                    ),
            )
            .child(div().text_color(rgb(TEXT_FAINT)).child("or drop a folder here"))
            .child(div().flex().flex_col().children(recent.into_iter().enumerate().map(|(index, path)| {
                let name: String = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let location: String = path.to_string_lossy().into_owned();
                div()
                    .id(("recent", index))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .w(px(520.))
                    .h(px(30.))
                    .px(px(12.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(0x313338)))
                    .child(icon("folder-git-2", px(16.), rgb(TEXT_DIM)))
                    .child(div().flex_none().child(name))
                    .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_FAINT)).child(location))
                    .on_click(cx.listener(move |this, _, window, cx| this.open(&path, window, cx)))
            })))
    }
}

fn title_button(id: &'static str, glyph: &str, label: String, tooltip: impl Into<SharedString>, is_enabled: bool) -> Stateful<Div> {
    let tooltip: SharedString = tooltip.into();
    let color: u32 = if is_enabled { TEXT } else { 0x5a5d63 };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(5.))
        .h(CONTROL_HEIGHT)
        .px(px(8.))
        .rounded(CONTROL_RADIUS)
        .text_color(rgb(color))
        .when(is_enabled, |button| button.hover(|style| style.bg(rgb(CONTROL_HOVER))))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .child(icon(glyph, px(14.), rgb(color)))
        .child(label)
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs: Vec<AnyElement> =
            self.tabs.iter().enumerate().map(|(index, tab)| self.render_tab(index, tab, cx).into_any_element()).collect();
        let content: AnyElement = match self.active_view() {
            Some(view) => view.clone().into_any_element(),
            None => self.render_welcome(cx).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(WINDOW))
            .font_family(UI_FONT)
            .text_size(FONT_SIZE)
            .text_color(rgb(TEXT))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                for path in paths.paths() {
                    this.open(path, window, cx);
                }
            }))
            .child(
                TitleBar::new().h(px(40.)).bg(rgb(WINDOW)).child(
                    div()
                        .flex()
                        .items_center()
                        .size_full()
                        .gap(px(4.))
                        .child(div().flex().min_w_0().overflow_hidden().gap(px(4.)).children(tabs))
                        .child(self.render_open_menu(cx))
                        .child(div().flex_1())
                        .children(self.render_actions(cx))
                        .child(self.render_settings(cx)),
                ),
            )
            .child(div().flex_1().min_h_0().child(content))
    }
}
