use super::branch_picker::BranchPicker;
use super::clone_dialog::CloneDialog;
use super::git_updates::GitUpdates;
use super::layout::{SharedLayout, layout, update_layout};
use super::model::RepoModel;
use super::repo_view::RepoView;
use super::settings_dialog::{SettingsDialog, notice_dot};
use super::theme::*;
use super::widgets::{button, close_button, dragged_label, icon, icon_button, menu_button, notify};
use anyhow::Result;
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, DismissEvent, Div, Entity, Focusable as _, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    PathPromptOptions, Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, WindowBounds, div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::popover::Popover;
use gpui_component::tooltip::Tooltip;
use gpui_component::TitleBar;
use mx_git_viewer::settings::{ActionsPlace, Layout, RepositorySwitcher, Settings};
use std::path::{Path, PathBuf};
use std::time::Duration;

const SAVE_DELAY: Duration = Duration::from_millis(500);

/// Width of the window buttons, less the space left before the title bar.
const WINDOW_BUTTONS_WIDTH: f32 = 90.;

/// Position of the repository being moved.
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
        let name: SharedString = repository_name(&path);
        Self { path, name, view: None, observer: None }
    }
}

fn repository_name(path: &Path) -> SharedString {
    path.file_name().map_or_else(|| "repository".into(), |name| name.to_string_lossy().into_owned().into())
}

pub struct Workspace {
    settings: Settings,
    tabs: Vec<Tab>,
    active: usize,
    updates: Entity<GitUpdates>,
    /// Open while it exists.
    branch_picker: Option<(Entity<BranchPicker>, Subscription)>,
    is_repository_menu_open: bool,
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
        let mut workspace: Self = Self {
            settings,
            tabs,
            active,
            updates,
            branch_picker: None,
            is_repository_menu_open: false,
            save_task: None,
            _subscriptions: subscriptions,
        };
        match requested {
            Some(path) => workspace.open(&path, window, cx),
            None => workspace.activate(active, window, cx),
        }
        workspace
    }

    /// Saves the layout once it stops changing.
    fn keep_layout(&mut self, cx: &mut Context<Self>) {
        self.settings.layout = layout(cx).clone();
        cx.notify();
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
        self.branch_picker = None;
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
                notify(format!("{error:#}"), true, window, cx);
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

    /// Starts over, as if the application had never been opened.
    fn erase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut repositories: Vec<PathBuf> = self.settings.recent.clone();
        repositories.extend(self.tabs.drain(..).map(|tab| tab.path));
        self.settings = Settings::default();
        self.activate(0, window, cx);
        update_layout(cx, |layout| *layout = Layout::default());
        let work: Task<Result<()>> = cx.background_executor().spawn(async move { Settings::erase(&repositories) });
        cx.spawn_in(window, async move |_, cx| {
            let result: Result<()> = work.await;
            let _ = cx.update(|window, cx| match result {
                Ok(()) => notify("Everything was cleared", false, window, cx),
                Err(error) => notify(format!("{error:#}"), true, window, cx),
            });
        })
        .detach();
    }

    /// Recent repositories without the open ones.
    fn closed_recent(&self) -> Vec<PathBuf> {
        let is_open = |path: &Path| self.tabs.iter().any(|tab| tab.path == path);
        self.settings.recent.iter().filter(|path| !is_open(path)).cloned().collect()
    }

    /// Name of the repository with every other one under it, or a "+" that only opens new ones.
    fn render_repository_menu(&self, has_list: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let workspace: Entity<Self> = cx.entity();
        let label: AnyElement = if has_list {
            let name: SharedString =
                self.tabs.get(self.active).map_or_else(|| "Open a repository".into(), |tab| tab.name.clone());
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().max_w(px(260.)).truncate().text_size(FONT_SIZE).child(name))
                .child(icon("chevron-down", px(14.), rgb(TEXT_DIM)))
                .into_any_element()
        } else {
            icon("plus", px(15.), rgb(TEXT)).into_any_element()
        };
        div().flex_none().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(
            Popover::new("repositories")
                .trigger(menu_button("repository", label))
                .open(self.is_repository_menu_open)
                .on_open_change(cx.listener(|this, is_open: &bool, _, cx| {
                    this.is_repository_menu_open = *is_open;
                    cx.notify();
                }))
                .p(px(6.))
                .content(move |_, _, cx| workspace.update(cx, |workspace, cx| workspace.render_repositories(has_list, cx))),
        )
    }

    fn render_repositories(&self, has_list: bool, cx: &mut Context<Self>) -> AnyElement {
        let row = |id: (&'static str, usize)| {
            div()
                .id(id)
                .group("repository")
                .flex()
                .flex_none()
                .items_center()
                .h(px(30.))
                .px(px(8.))
                .gap(px(9.))
                .rounded(px(5.))
                .hover(|style| style.bg(rgb(CONTROL_HOVER)))
        };
        let title = |title: &'static str| {
            div().flex_none().px(px(8.)).py(px(5.)).text_size(SMALL_FONT_SIZE).text_color(rgb(TEXT_FAINT)).child(title)
        };
        let name = |name: SharedString| div().flex_none().max_w(px(220.)).truncate().child(name);
        let location = |path: &Path| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(SMALL_FONT_SIZE)
                .text_color(rgb(TEXT_FAINT))
                .child(path.to_string_lossy().into_owned())
        };
        let open: Vec<AnyElement> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                row(("open-repository", index))
                    .when(index == self.active, |row| row.bg(rgb(SELECTION)))
                    .child(name(tab.name.clone()))
                    .child(location(&tab.path))
                    .child(
                        close_button(("close-repository", index))
                            .tooltip(|window, cx| Tooltip::new("Close, it stays in the recent ones").build(window, cx))
                            .invisible()
                            .group_hover("repository", |style| style.visible())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close(index, window, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.is_repository_menu_open = false;
                        this.activate(index, window, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        let recent: Vec<AnyElement> = self
            .closed_recent()
            .into_iter()
            .enumerate()
            .map(|(index, path)| {
                let forgotten: PathBuf = path.clone();
                row(("recent-repository", index))
                    .child(name(repository_name(&path)))
                    .child(location(&path))
                    .child(
                        close_button(("forget-repository", index))
                            .tooltip(|window, cx| Tooltip::new("Remove from this list").build(window, cx))
                            .invisible()
                            .group_hover("repository", |style| style.visible())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.settings.recent.retain(|recent| *recent != forgotten);
                                this.remember_tabs();
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.is_repository_menu_open = false;
                        this.open(&path, window, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        let action = |index: usize, glyph: &str, label: &'static str, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            row(("repository-action", index)).child(icon(glyph, px(16.), rgb(TEXT_DIM))).child(label).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.is_repository_menu_open = false;
                    run(this, window, cx);
                    cx.notify();
                },
            ))
        };
        let is_empty: bool = open.is_empty() && recent.is_empty();
        div()
            .id("repository-list")
            .flex()
            .flex_col()
            .w(px(if has_list { 460. } else { 220. }))
            .max_h(px(560.))
            .overflow_y_scroll()
            .child(action(0, "folder-open", "Open Repository…", Self::browse))
            .child(action(1, "folder-down", "Clone Repository…", Self::clone_repository))
            .when(has_list && !is_empty, |list| {
                list.child(div().flex_none().h(px(1.)).my(px(5.)).bg(rgb(CONTROL_BORDER)))
                    .when(!open.is_empty(), |list| list.child(title("Open Repositories")).children(open))
                    .when(!recent.is_empty(), |list| list.child(title("Recent Repositories")).children(recent))
            })
            .into_any_element()
    }

    fn render_actions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model: Entity<RepoModel> = self.active_view()?.read(cx).model.clone();
        let state: &RepoModel = model.read(cx);
        let branch: String = state.snapshot.refs.current_branch().map_or_else(|| "detached".to_owned(), str::to_owned);
        let (ahead, behind) = (state.status.ahead, state.status.behind);
        let is_idle: bool = state.busy.is_none();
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
                .child(self.render_branch(branch, &model, cx))
                .child(action("fetch", "refresh-cw", "Fetch".into(), "Fetch every remote", RepoModel::fetch))
                .child(action("pull", "arrow-down-left", count("Pull", behind), "Pull the current branch", RepoModel::pull))
                .child(action("push", "arrow-up-right", count("Push", ahead), "Push the current branch", RepoModel::push))
                .into_any_element(),
        )
    }

    /// What Git is doing.
    fn render_busy(&self, cx: &App) -> Option<Div> {
        let busy: SharedString = self.active_view()?.read(cx).model.read(cx).busy.clone()?;
        Some(div().flex_none().px(px(8.)).text_color(rgb(TEXT_DIM)).child(busy))
    }

    fn render_branch(&self, branch: String, model: &Entity<RepoModel>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let label: Div = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .child(icon("git-branch", px(14.), rgb(TEXT_DIM)))
            .child(div().max_w(px(240.)).truncate().text_size(FONT_SIZE).child(branch))
            .child(icon("chevron-down", px(14.), rgb(TEXT_DIM)));
        let picker: Option<Entity<BranchPicker>> = self.branch_picker.as_ref().map(|(picker, _)| picker.clone());
        let model: Entity<RepoModel> = model.clone();
        Popover::new("branches")
            .trigger(menu_button("branch", label))
            .open(picker.is_some())
            .on_open_change(cx.listener(move |this, is_open: &bool, window, cx| {
                this.branch_picker = is_open.then(|| {
                    let picker: Entity<BranchPicker> = cx.new(|cx| BranchPicker::new(model.clone(), window, cx));
                    // the popover only knows about it once it is drawn
                    picker.focus_handle(cx).focus(window, cx);
                    let closing: Subscription = cx.subscribe(&picker, |this, _, _: &DismissEvent, cx| {
                        this.branch_picker = None;
                        cx.notify();
                    });
                    (picker, closing)
                });
                cx.notify();
            }))
            .p(px(6.))
            .when_some(picker, |popover, picker| {
                popover.track_focus(&picker.focus_handle(cx)).content(move |_, _, _| picker.clone())
            })
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let updates: Entity<GitUpdates> = self.updates.clone();
        let workspace: Entity<Self> = cx.entity();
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
                    .on_click(move |_, window, cx| {
                        let workspace: Entity<Self> = workspace.clone();
                        SettingsDialog::open(updates.clone(), window, cx, move |window, cx| {
                            workspace.update(cx, |workspace, cx| workspace.erase(window, cx));
                        });
                    }),
            )
            .when(notice.is_some(), |button| button.child(notice_dot().absolute().top(px(3.)).right(px(3.))))
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> Div {
        let repositories: Div = div().flex().min_w_0().items_center().gap(px(4.));
        let repositories: Div = match layout(cx).repository_switcher {
            RepositorySwitcher::Menu => repositories.child(self.render_repository_menu(true, cx)),
            RepositorySwitcher::Tabs => {
                let tabs: Vec<AnyElement> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(index, tab)| self.render_tab(index, tab, cx).into_any_element())
                    .collect();
                repositories
                    .child(div().flex().min_w_0().overflow_hidden().gap(px(4.)).children(tabs))
                    .child(self.render_repository_menu(false, cx))
            }
        };
        let bar: Div = div().flex().items_center().size_full().gap(px(4.));
        let actions: Option<AnyElement> = self.render_actions(cx);
        let end: Div = div().flex().flex_none().items_center().justify_end().children(self.render_busy(cx));
        match layout(cx).actions_place {
            ActionsPlace::Right => bar
                .child(repositories)
                .child(div().flex_1())
                .child(end)
                .children(actions)
                .child(self.render_settings(cx)),
            // equal sides, once the window buttons are counted
            ActionsPlace::Center => bar
                .child(repositories.flex_1().overflow_hidden())
                .child(div().flex_none().w(px(WINDOW_BUTTONS_WIDTH)))
                .children(actions)
                .child(end.flex_1().child(self.render_settings(cx))),
        }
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
        let bar: Div = self.render_title_bar(cx);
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
                TitleBar::new().h(px(40.)).bg(rgb(WINDOW)).child(bar),
            )
            .child(div().flex_1().min_h_0().child(content))
    }
}
