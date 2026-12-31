use super::branch_picker::BranchPicker;
use super::clone_dialog::CloneDialog;
use super::drops::{self, Answer};
use super::init_dialog::InitDialog;
use super::layout::{SharedLayout, appearance, chosen_layout, is_expert, is_simple, update_appearance, update_layout};
use super::model::{CHECKING_OUT, Document, ForcePush, ModelEvent, RepoModel};
use super::motion::{self, CHECKOUT, Counter, Cue, FETCH, Glyph, Motion, PULL, PUSH, beating, unfolding};
use super::operation::{self, conflicts};
use super::prompt::{self, Prompt};
use super::repo_view::RepoView;
use super::git_dialog::{GitDialog, GitVersions};
use super::help_dialog::HelpDialog;
use super::push_dialog::ask_push;
use super::rewriting::ask_force_push;
use super::settings_dialog::{SettingsDialog, notice_dot};
use super::scale;
use super::shortcuts::{ChosenShortcuts, Shortcut};
use super::tab_strip::{Behavior, TabStrip, move_item};
use super::theme::*;
use super::tips::{is_explained, tip, tip_with};
use super::updates::{Product, Updates};
use super::welcome_dialog::WelcomeDialog;
use super::widgets::{
    button, close_button, closes_dialogs_from_title_bar, dragged_label, icon, icon_button, menu_button, notify, tell_crash,
};
use anyhow::Result;
use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use futures::channel::oneshot::Receiver;
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, DismissEvent, Div, DragMoveEvent, Entity, ExternalPaths,
    Focusable as _, InputPreference, InteractiveElement as _, IntoElement, Keystroke, KeystrokeEvent, MouseButton, ParentElement as _, Pixels, Rgba,
    PathPromptOptions, Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Svg, Task,
    WeakEntity, Window, WindowBounds, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::popover::Popover;
use gpui_component::tooltip::Tooltip;
use gpui_component::{TitleBar, WindowExt as _};
use mx_git_viewer::git::releases::Version;
use mx_git_viewer::git::status::Operation;
use mx_git_viewer::git::trust::Untrusted;
use mx_git_viewer::language::{english, tr};
use mx_git_viewer::text;
use mx_git_viewer::logs;
use mx_git_viewer::settings::{ActionsPlace, Appearance, Interface, Layout, RepositorySwitcher, Scale, Settings};
use rustc_hash::FxHashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const TITLE_ICON: Pixels = px(14.);
const SAVE_DELAY: Duration = Duration::from_millis(500);

/// Width of the window buttons, less the space left before the title bar.
const WINDOW_BUTTONS_WIDTH: f32 = 90.;

/// Position of the repository being moved.
#[derive(Clone, Copy)]
struct DraggedTab(usize);

/// Programs of an untrusted repository that the question names.
const MAX_THREATS: usize = 6;

/// Flight of the arrow once a push is done.
const PUSHED: &str = "pushed";

struct Tab {
    path: PathBuf,
    name: SharedString,
    /// Opened on first display, so that startup only loads one repository.
    view: Option<Entity<RepoView>>,
    observers: Vec<Subscription>,
}

impl Tab {
    fn new(path: PathBuf) -> Self {
        let name: SharedString = repository_name(&path);
        Self { path, name, view: None, observers: Vec::new() }
    }
}

/// Keys to write in the logs, None for what is typed.
fn shortcut_name(event: &KeystrokeEvent) -> Option<String> {
    const MOVES: [&str; 12] =
        ["enter", "delete", "space", "up", "down", "left", "right", "tab", "pageup", "pagedown", "home", "end"];
    // the right Alt key of many keyboards is Ctrl and Alt together, to type characters
    if event.input_preference == InputPreference::CharacterInput { return None; }
    let Keystroke { key, modifiers, .. } = &event.keystroke;
    let is_in_text = || ["Input", "Textarea"].iter().any(|name| event.context_stack.iter().any(|context| context.contains(name)));
    let is_shortcut: bool = modifiers.control || modifiers.alt || modifiers.platform;
    let is_function: bool = key == "escape" || (key.starts_with('f') && key.len() > 1);
    if !is_shortcut && !is_function && (!MOVES.contains(&key.as_str()) || is_in_text()) { return None; }
    let held = [(modifiers.control, "ctrl+"), (modifiers.alt, "alt+"), (modifiers.shift, "shift+"), (modifiers.platform, "win+")];
    Some(held.into_iter().filter(|(is_held, _)| *is_held).map(|(_, name)| name).chain([key.as_str()]).collect())
}

fn repository_name(path: &Path) -> SharedString {
    path.file_name().map_or_else(|| "repository".into(), |name| name.to_string_lossy().into_owned().into())
}

pub struct Workspace {
    settings: Settings,
    tabs: Vec<Tab>,
    active: usize,
    /// Versions of Git and of the application.
    updates: [Entity<Updates>; 2],
    is_git_missing: bool,
    /// Open while it exists.
    branch_picker: Option<(Entity<BranchPicker>, Subscription)>,
    is_repository_menu_open: bool,
    /// Of the button that fetches.
    fetch: Motion,
    pull: Motion,
    push: Motion,
    checkout: Motion,
    strip: TabStrip<Self>,
    save_task: Option<Task<()>>,
    /// Last ones written in the logs.
    noted: (Layout, Appearance),
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(settings: Settings, requested: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let updates: [Entity<Updates>; 2] = [Product::Git, Product::Application].map(|product| cx.new(|cx| Updates::new(product, cx)));
        cx.set_global(GitVersions(updates[0].clone()));
        match settings.is_welcomed {
            true => Self::look_for_git(window, cx),
            // the window has no layer for dialogs yet
            false => cx.defer_in(window, |_, window, cx| Self::welcome(window, cx)),
        }
        let subscriptions: Vec<Subscription> = vec![
            cx.observe(&updates[0], |this, git, cx| {
                cx.notify();
                let was_missing: bool = std::mem::replace(&mut this.is_git_missing, git.read(cx).is_missing());
                if was_missing && !this.is_git_missing {
                    this.refresh_all(cx);
                }
                // the changes tell about it
                if was_missing != this.is_git_missing {
                    cx.refresh_windows();
                }
            }),
            cx.observe(&updates[1], |_, _, cx| cx.notify()),
            cx.observe_global::<SharedLayout>(Self::keep_layout),
            cx.observe_global::<ChosenShortcuts>(|this, cx| {
                let ChosenShortcuts { disabled, keys } = cx.global::<ChosenShortcuts>().clone();
                (this.settings.disabled_shortcuts, this.settings.shortcuts) = (disabled, keys);
                this.remember_tabs();
            }),
            // works on the page without any repository, where nothing has the focus
            cx.intercept_keystrokes(|event, _, _| {
                if let Some(name) = shortcut_name(event) {
                    logs::action(format_args!("Key {name}"));
                }
            }),
            cx.observe_keystrokes(|_, event, window, cx| {
                let keystroke: &gpui::Keystroke = &event.keystroke;
                match Shortcut::ALL.into_iter().find(|shortcut| shortcut.is_pressed(keystroke, cx)) {
                    Some(Shortcut::Help) => HelpDialog::open(window, cx),
                    Some(Shortcut::SwitchInterface) => switch_interface(window, cx),
                    Some(Shortcut::Larger) => update_appearance(cx, |appearance| appearance.scale = appearance.scale.step(true)),
                    Some(Shortcut::Smaller) => update_appearance(cx, |appearance| appearance.scale = appearance.scale.step(false)),
                    Some(Shortcut::ActualSize) => update_appearance(cx, |appearance| appearance.scale = Scale::default()),
                    _ => {}
                }
            }),
            // what had the focus is gone, as a menu that opened a dialog: the shortcuts need it somewhere
            cx.on_focus_lost(window, |this, window, cx| {
                if window.has_active_dialog(cx) { return; }
                if let Some(view) = this.active_view() {
                    view.focus_handle(cx).focus(window, cx);
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                let is_active: bool = window.is_window_active();
                logs::info(if is_active { "The window comes to the front" } else { "The window goes to the back" });
                this.set_active_visible(window.is_visible(), cx);
                this.set_active_focused(is_active, cx);
                if !is_active {
                    this.save(window);
                }
            }),
            cx.observe_window_visibility(window, |this, _, window, cx| this.set_active_visible(window.is_visible(), cx)),
            cx.on_release(|this, _| {
                let _ = this.settings.save();
            }),
        ];
        let mut seen: FxHashSet<PathBuf> = FxHashSet::default();
        let tabs: Vec<Tab> = settings
            .open
            .iter()
            .filter(|path| path.exists() && seen.insert((*path).clone()))
            .cloned()
            .map(Tab::new)
            .collect();
        let active: usize = settings.active.min(tabs.len().saturating_sub(1));
        let noted: (Layout, Appearance) = (chosen_layout(cx).clone(), appearance(cx));
        let mut workspace: Self = Self {
            noted,
            settings,
            tabs,
            active,
            updates,
            is_git_missing: false,
            branch_picker: None,
            is_repository_menu_open: false,
            fetch: Motion::default(),
            pull: Motion::default(),
            push: Motion::default(),
            checkout: Motion::default(),
            strip: TabStrip::new(Behavior {
                id: "repository-tabs",
                background: WINDOW,
                strip: |workspace| &mut workspace.strip,
                describe: Self::describe_tab,
                activate: Self::activate,
            }),
            save_task: None,
            _subscriptions: subscriptions,
        };
        match requested {
            Some(path) => workspace.open(&path, window, cx),
            None => workspace.activate(active, window, cx),
        }
        workspace
    }

    /// Opens the folders that applications started later were asked for, in this window.
    pub fn follow(mut folders: UnboundedReceiver<Option<PathBuf>>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            while let Some(folder) = folders.next().await {
                let updated = this.update_in(cx, |this, window, cx| {
                    window.activate_window();
                    logs::info("Started once more, which brings this window to the front");
                    if let Some(folder) = folder {
                        this.open(&folder, window, cx);
                    }
                });
                if updated.is_err() { break; }
            }
        })
        .detach();
    }

    /// One question at a time: the one about Git comes after.
    fn welcome(window: &mut Window, cx: &mut Context<Self>) {
        let workspace: WeakEntity<Self> = cx.weak_entity();
        WelcomeDialog::open(window, cx, move |window, cx| {
            let _ = workspace.update(cx, |this, cx| {
                this.settings.is_welcomed = true;
                this.save(window);
                Self::look_for_git(window, cx);
            });
        });
    }

    fn refresh_all(&self, cx: &mut Context<Self>) {
        for view in self.tabs.iter().filter_map(|tab| tab.view.as_ref()) {
            view.read(cx).model.clone().update(cx, RepoModel::refresh);
        }
    }

    /// Offers to install Git at every start, as long as it is missing.
    fn look_for_git(window: &mut Window, cx: &mut Context<Self>) {
        let version: Task<Option<Version>> = cx.background_executor().spawn(async { Version::installed() });
        cx.spawn_in(window, async move |_, cx| match version.await {
            Some(version) => logs::info(format_args!("Git {version}")),
            None => {
                logs::warning("Git is not installed");
                let _ = cx.update(GitDialog::open);
            }
        })
        .detach();
    }

    /// Tells that the last session closed unexpectedly.
    pub fn tell_crash(has_crashed: Receiver<bool>, window: &mut Window, cx: &mut App) {
        window
            .spawn(cx, async move |cx| {
                if !has_crashed.await.unwrap_or_default() { return; }
                let _ = cx.update(tell_crash);
            })
            .detach();
    }

    /// Saves the layout once it stops changing.
    fn keep_layout(&mut self, cx: &mut Context<Self>) {
        let (layout, appearance): (Layout, Appearance) = (chosen_layout(cx).clone(), appearance(cx));
        self.list_open();
        self.settings.set_appearance(appearance, &layout);
        let repository: Option<&Path> = self.tabs.get(self.active).map(|tab| tab.path.as_path());
        self.settings.keep_layout(repository, &layout);
        cx.notify();
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                this.note_layout(cx);
                this.remember_tabs();
            });
        }));
    }

    fn note_layout(&mut self, cx: &App) {
        let (layout, appearance): (Layout, Appearance) = (chosen_layout(cx).clone(), appearance(cx));
        for change in logs::differences(&self.noted.0, &layout).into_iter().chain(logs::differences(&self.noted.1, &appearance)) {
            logs::info(format_args!("Changed {change}"));
        }
        if self.noted.1.logs != appearance.logs {
            logs::keep(appearance.logs.days());
        }
        self.noted = (layout, appearance);
    }

    fn save(&mut self, window: &Window) {
        let bounds: WindowBounds = window.window_bounds();
        let (WindowBounds::Windowed(area) | WindowBounds::Maximized(area) | WindowBounds::Fullscreen(area)) = bounds;
        self.settings.window = Some(
            [area.origin.x, area.origin.y, area.size.width, area.size.height].map(|length| scale::unscaled(length.into())),
        );
        self.settings.maximized = !matches!(bounds, WindowBounds::Windowed(_));
        self.remember_tabs();
    }

    fn list_open(&mut self) {
        self.settings.open = self.tabs.iter().map(|tab| tab.path.clone()).collect();
        self.settings.active = self.active;
    }

    fn remember_tabs(&mut self) {
        self.list_open();
        let _ = self.settings.save();
    }

    fn set_active_visible(&self, is_visible: bool, cx: &mut Context<Self>) {
        if let Some(view) = self.active_view() {
            view.read(cx).model.clone().update(cx, |model, cx| model.set_visible(is_visible, cx));
        }
    }

    fn set_active_focused(&self, is_focused: bool, cx: &mut Context<Self>) {
        if let Some(view) = self.active_view() {
            view.read(cx).model.clone().update(cx, |model, cx| model.set_focused(is_focused, cx));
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
                    tab.observers = vec![
                        cx.observe(&model, |_, _, cx| cx.notify()),
                        cx.subscribe_in(&model, window, |this, model, event, window, cx| match event {
                            ModelEvent::RepositoryChanged => this.reopen(model, window, cx),
                            ModelEvent::Activity => this.follow_remotes(cx),
                            ModelEvent::OpenRepository(path) => this.open(path, window, cx),
                            ModelEvent::WorktreeRemoved(path) => {
                                if let Some(index) = this.tabs.iter().position(|tab| tab.path == *path) {
                                    this.close(index, window, cx);
                                }
                            }
                            ModelEvent::Pushed => motion::play(PUSHED, Cue::Done, cx.entity_id(), cx),
                            _ => {}
                        }),
                    ];
                    let is_repository: bool = model.read(cx).is_repository();
                    tab.view = Some(cx.new(|cx| RepoView::new(model, window, cx)));
                    if is_repository {
                        self.settings.remember(&self.tabs[index].path);
                    }
                }
                Err(error) => failure = Some(error),
            }
            if let Some(error) = failure {
                self.tabs.remove(index);
                self.active = index.saturating_sub(1);
                let workspace: Entity<Self> = cx.entity();
                // at startup, the window cannot show anything yet
                window.defer(cx, move |window, cx| match error.downcast::<Untrusted>() {
                    Ok(untrusted) => ask_trust(&workspace, untrusted, window, cx),
                    Err(error) => notify(format!("{error:#}"), true, window, cx),
                });
                // the next one may not be open either
                if !self.tabs.is_empty() { return self.activate(self.active, window, cx); }
            }
        }
        if let Some(tab) = self.tabs.get(self.active) {
            logs::info(format_args!("Repository on screen: {}", tab.path.display()));
            let own: Layout = self.settings.layout_of(&tab.path);
            if own != *chosen_layout(cx) {
                update_layout(cx, |layout| *layout = own);
            }
        }
        if let Some(view) = self.active_view() {
            view.read(cx).settle(cx);
        }
        self.set_active_visible(true, cx);
        self.set_active_focused(window.is_window_active(), cx);
        self.follow_remotes(cx);
        if let Some(view) = self.active_view() {
            view.focus_handle(cx).focus(window, cx);
        }
        self.strip.show(self.active);
        self.remember_tabs();
        cx.notify();
    }

    fn follow_remotes(&mut self, cx: &mut Context<Self>) {
        let (is_asking, is_pulling, is_pushing, is_moving): (bool, bool, bool, bool) =
            self.active_view().map_or_default(|view| {
                let model: &RepoModel = view.read(cx).model.read(cx);
                (model.is_asking_remotes(), model.is_pulling(), model.is_pushing(), model.is_running(CHECKING_OUT))
            });
        self.fetch.follow(is_asking, |this| &mut this.fetch, cx);
        self.pull.follow(is_pulling, |this| &mut this.pull, cx);
        self.push.follow(is_pushing, |this| &mut this.push, cx);
        self.checkout.follow(is_moving, |this| &mut this.checkout, cx);
    }

    /// Shows a folder again once it became a repository, or stopped being one.
    fn reopen(&mut self, model: &Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) {
        let is_of_model = |tab: &Tab| tab.view.as_ref().is_some_and(|view| view.read(cx).model == *model);
        let Some(index) = self.tabs.iter().position(is_of_model) else { return };
        let documents: Vec<Document> =
            self.tabs[index].view.take().map_or_else(Vec::new, |view| view.read(cx).documents(cx));
        let folder: PathBuf = self.tabs[index].path.clone();
        // the others are opened once they are shown
        if index != self.active { return; }
        self.activate(index, window, cx);
        // it can have become a part of the repository above it
        let Some(view) = self.active_view().filter(|view| view.read(cx).model.read(cx).workdir == folder).cloned() else {
            return;
        };
        let is_repository: bool = view.read(cx).model.read(cx).is_repository();
        let is_shown = |document: &Document| is_repository || matches!(document, Document::File { .. });
        let documents: Vec<Document> = documents.into_iter().filter(is_shown).collect();
        view.update(cx, |view, cx| view.open_documents(documents, window, cx));
    }

    pub fn open(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        logs::action(format_args!("Open {}", path.display()));
        let index: usize = match self.tabs.iter().position(|tab| tab.path == path) {
            Some(index) => index,
            None => {
                self.tabs.push(Tab::new(path.to_owned()));
                self.strip.opened(self.tabs.len() - 1);
                self.tabs.len() - 1
            }
        };
        self.activate(index, window, cx);
    }

    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        logs::action(format_args!("Close {}", self.tabs[index].path.display()));
        self.strip.closed([index]);
        self.tabs.remove(index);
        let active: usize = if index < self.active { self.active - 1 } else { self.active };
        self.activate(active.min(self.tabs.len().saturating_sub(1)), window, cx);
    }

    fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        logs::action(format_args!("Move the repository {from} to {to}"));
        self.active = move_item(&mut self.tabs, self.active, from, to);
        self.remember_tabs();
        cx.notify();
    }

    fn clone_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // next to the repository used last
        let parent: PathBuf = self
            .settings
            .known
            .first()
            .and_then(|path| path.parent())
            .map(Path::to_owned)
            .or_else(std::env::home_dir)
            .unwrap_or_default();
        let workspace: Entity<Self> = cx.entity();
        CloneDialog::open(parent, window, cx, move |path, window, cx| {
            workspace.update(cx, |workspace, cx| {
                // git wrote its configuration a moment ago
                workspace.settings.trust(&path);
                workspace.open(&path, window, cx);
            });
        });
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options: PathPromptOptions = PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(tr("Open folder").into()),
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

    /// Tab in the list of the ones out of sight.
    fn describe_tab(&self, index: usize, _: &App) -> AnyElement {
        let Some(tab) = self.tabs.get(index) else { return div().into_any_element() };
        div().flex_1().min_w_0().truncate().child(tab.name.clone()).into_any_element()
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
            .when(is_active, |tab| tab.bg(rgb(TAB_ACTIVE)))
            .when(!is_active, |tab| tab.text_color(rgb(TEXT_DIM)).hover(|style| style.bg(rgb(TAB_HOVER))))
            .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx))
            .child(div().max_w(px(240.)).truncate().child(tab.name.clone()))
            .child(
                close_button(("close-tab", index))
                    .when(!is_active, |close| close.invisible().group_hover("tab", |style| style.visible()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(index, window, cx);
                    })),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                logs::action(format_args!("Tab {}", this.tabs[index].path.display()));
                this.activate(index, window, cx);
            }))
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
        let mut repositories: Vec<PathBuf> = self.settings.known.clone();
        repositories.extend(self.tabs.drain(..).map(|tab| tab.path));
        self.settings = Settings::first();
        self.activate(0, window, cx);
        update_appearance(cx, |appearance| *appearance = Settings::first().appearance);
        update_layout(cx, |layout| *layout = Layout::default());
        let work: Task<Result<()>> = cx.background_executor().spawn(async move { Settings::erase(&repositories) });
        cx.spawn_in(window, async move |this, cx| {
            let result: Result<()> = work.await;
            let _ = this.update_in(cx, |_, window, cx| {
                match result {
                    Ok(()) => notify(tr("Everything was cleared"), false, window, cx),
                    Err(error) => notify(format!("{error:#}"), true, window, cx),
                }
                Self::welcome(window, cx);
            });
        })
        .detach();
    }

    /// Name of the repository with every other one under it, or a "+" that only opens new ones.
    fn render_repository_menu(&self, has_list: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let workspace: Entity<Self> = cx.entity();
        let label: AnyElement = if has_list {
            let name: SharedString =
                self.tabs.get(self.active).map_or_else(|| tr("Open a folder").into(), |tab| tab.name.clone());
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
                    logs::action(if *is_open { "Open the repositories" } else { "Close the repositories" });
                    this.is_repository_menu_open = *is_open;
                    cx.notify();
                }))
                .p(px(6.))
                .content(move |_, window, cx| {
                    let list: AnyElement = workspace.update(cx, |workspace, cx| workspace.render_repositories(has_list, cx));
                    unfolding("repositories-menu", list, window, cx)
                }),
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
                            .tooltip(|window, cx| Tooltip::new(tr("Close")).build(window, cx))
                            .invisible()
                            .group_hover("repository", |style| style.visible())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close(index, window, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        logs::action(format_args!("Pick {}", this.tabs[index].path.display()));
                        this.is_repository_menu_open = false;
                        this.activate(index, window, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        let action = |index: usize, glyph: &str, label: &'static str, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            row(("repository-action", index)).child(icon(glyph, px(16.), rgb(TEXT_DIM))).child(label).on_click(cx.listener(
                move |this, _, window, cx| {
                    logs::action(format_args!("Menu “{}”", english(label)));
                    this.is_repository_menu_open = false;
                    run(this, window, cx);
                    cx.notify();
                },
            ))
        };
        div()
            .id("repository-list")
            .flex()
            .flex_col()
            .w(px(if has_list { 460. } else { 220. }))
            .max_h(px(560.))
            .overflow_y_scroll()
            .child(action(0, "folder-open", tr("Open folder"), Self::browse))
            .child(action(1, "folder-down", tr("Clone repository"), Self::clone_repository))
            .when(has_list, |list| {
                list.child(div().flex_none().h(px(1.)).my(px(5.)).bg(rgb(CONTROL_BORDER))).children(open)
            })
            .into_any_element()
    }

    fn render_actions(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model: Entity<RepoModel> = self.active_view()?.read(cx).model.clone();
        let state: &RepoModel = model.read(cx);
        if !state.is_repository() {
            let is_idle: bool = state.busy.is_none();
            let create: Stateful<Div> = title_button(tr("Create repository"), title_icon("folder-git-2"), TEXT, is_idle, window)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(is_idle, |button| button.on_click(move |_, window, cx| InitDialog::open(model.clone(), window, cx)));
            return Some(create.flex_none().into_any_element());
        }
        let branch: String = operation::branch_label(state);
        let (operation, is_editing): (Option<Operation>, bool) = (state.status.operation, state.status.is_editing);
        let conflicts: usize = conflicts(&state.status).count();
        let (ahead, behind) = (state.status.ahead, state.status.behind);
        let is_idle: bool = state.busy.is_none();
        let in_progress: Option<&'static str> = state.in_progress();
        // a merge leaves the branch as it was, a rebase is on none
        let rebasing: Option<&'static str> = in_progress.filter(|_| operation == Some(Operation::Rebase));
        // a plain push would be refused
        let is_forced: bool = is_expert(cx) && ahead > 0 && behind > 0;
        let forced: Option<ForcePush> = state
            .snapshot
            .refs
            .head_target()
            .filter(|_| is_forced)
            .and_then(|head| state.force_push_over(Some(&head)));
        let flight: Option<f32> = motion::playing(&PUSHED.into(), window).map(|(_, part)| part);
        let draw = |motion: &Motion, glyph: &'static Glyph, color: Rgba| match flight {
            Some(part) if std::ptr::eq(glyph, &PUSH) => motion::flight(glyph, TITLE_ICON, color, part),
            _ => motion.draw(glyph, TITLE_ICON, color),
        };
        // each repository has its own numbers, known once its status is read
        let (repository, is_known): (String, bool) = (state.workdir.to_string_lossy().into_owned(), state.has_status);
        let counter = |name: &str, count: u32, is_news: bool| {
            let key: SharedString = format!("{name} {is_known} {repository}").into();
            Counter { key: key.into(), count, is_news }
        };
        let action = |name: &'static str, motion: &Motion, glyph: &'static Glyph, count: u32, tooltip: &'static str, refusal: Option<&'static str>, run: fn(&Entity<RepoModel>, &mut Window, &mut App)| {
            let is_enabled: bool = is_idle && !motion.is_on() && refusal.is_none();
            let (model, asked): (Entity<RepoModel>, Entity<RepoModel>) = (model.clone(), model.clone());
            title_button(name, |color| draw(motion, glyph, color), TEXT, is_enabled, window)
                .child(counter(name, count, name == tr("Pull")))
                .tooltip(move |window, cx| {
                    let state: String = freshness(asked.read(cx).fetched_at);
                    tip_with(refusal.unwrap_or(tooltip), Some(state), window, cx)
                })
                .when(is_enabled, |button| button.on_click(move |_, window, cx| run(&model, window, cx)))
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(self.render_branch(branch, operation.is_some(), conflicts > 0, &model, cx))
                .children(render_ways_out(&model, operation, conflicts, is_editing, is_idle, window))
                // remotes are checked in the background anyway
                .when(!is_simple(cx), |bar| {
                    bar.child(action(tr("Fetch"), &self.fetch, &FETCH, 0, tr("Fetch every remote"), None, |model, _, cx| model.update(cx, RepoModel::fetch)))
                })
                .child(action(tr("Pull"), &self.pull, &PULL, behind, tr("Pull the current branch"), in_progress, |model, _, cx| model.update(cx, RepoModel::pull)))
                .child(match forced {
                    Some(push) => title_button(tr("Force push"), |color| draw(&self.push, &PUSH, color), EXPERT, is_idle, window)
                        .child(counter(tr("Force push"), ahead, false))
                        .tooltip(|window, cx| {
                            Tooltip::new(tr("The server has commits that this branch does not. Pull to bring them, or replace them"))
                                .build(window, cx)
                        })
                        .when(is_idle, |button| {
                            let model: Entity<RepoModel> = model.clone();
                            button.on_click(move |_, window, cx| ask_force_push(&model, push.clone(), window, cx))
                        })
                        .into_any_element(),
                    None => action(tr("Push"), &self.push, &PUSH, ahead, tr("Push the current branch"), rebasing, |model, window, cx| {
                        ask_push(model, None, Vec::new(), window, cx);
                    })
                        .into_any_element(),
                })
                .into_any_element(),
        )
    }

    fn render_branch(
        &self,
        branch: String,
        is_busy: bool,
        has_conflicts: bool,
        model: &Entity<RepoModel>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let label: Stateful<Div> = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .child(match is_busy {
                true if has_conflicts => beating("title-conflicts", icon("triangle-alert", px(14.), rgb(YELLOW))),
                true => icon("triangle-alert", px(14.), rgb(YELLOW)).into_any_element(),
                false => self.checkout.draw(&CHECKOUT, px(14.), rgb(TEXT_DIM)).into_any_element(),
            })
            .child(
                div()
                    .max_w(px(280.))
                    .truncate()
                    .text_size(FONT_SIZE)
                    .when(is_busy, |label| label.text_color(rgb(YELLOW)))
                    .child(branch),
            )
            .child(icon("chevron-down", px(14.), rgb(TEXT_DIM)))
            .id("branch-label")
            // it would cover the list
            .when(is_explained("Current branch") && self.branch_picker.is_none(), |label| {
                label.tooltip(|window, cx| tip(tr("Current branch"), window, cx))
            });
        let picker: Option<Entity<BranchPicker>> = self.branch_picker.as_ref().map(|(picker, _)| picker.clone());
        let model: Entity<RepoModel> = model.clone();
        Popover::new("branches")
            .trigger(menu_button("branch", label))
            .open(picker.is_some())
            .on_open_change(cx.listener(move |this, is_open: &bool, window, cx| {
                logs::action(if *is_open { "Open the branches" } else { "Close the branches" });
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
                popover.track_focus(&picker.focus_handle(cx)).content(move |_, window, cx| {
                    unfolding("branches-menu", picker.clone(), window, cx)
                })
            })
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let updates: [Entity<Updates>; 2] = self.updates.clone();
        let workspace: Entity<Self> = cx.entity();
        let notice: Option<String> = updates.iter().find_map(|updates| updates.read(cx).notice());
        let tooltip: String = notice.as_ref().map_or_else(|| tr("Settings").to_owned(), |notice| text!("Settings: {notice}", notice));
        div()
            .relative()
            .flex()
            .flex_none()
            .mr(px(6.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                icon_button("help", "circle-question-mark", tr("Help (F1)"), true)
                    .on_click(|_, window, cx| HelpDialog::open(window, cx)),
            )
            .child(
                icon_button("settings", "settings", tooltip, true)
                    .on_click(move |_, window, cx| {
                        let workspace: Entity<Self> = workspace.clone();
                        SettingsDialog::open(updates.clone(), window, cx, move |window, cx| {
                            workspace.update(cx, |workspace, cx| workspace.erase(window, cx));
                        });
                    }),
            )
            .when(notice.is_some(), |button| button.child(notice_dot().absolute().top(px(3.)).right(px(3.))))
    }

    fn render_title_bar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let repositories: Div = div().flex().min_w_0().items_center().gap(px(4.));
        let repositories: Div = match appearance(cx).repository_switcher {
            // the page in the middle offers everything there is to do
            _ if self.tabs.is_empty() => repositories,
            RepositorySwitcher::Menu => repositories.child(self.render_repository_menu(true, cx)),
            RepositorySwitcher::Tabs => {
                let tabs: Vec<AnyElement> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(index, tab)| self.render_tab(index, tab, cx).into_any_element())
                    .collect();
                repositories
                    .h_full()
                    .child(self.strip.render(tabs, self.active, window, cx))
                    .children(self.strip.render_hidden_tabs(self.tabs.len(), cx).map(|button| {
                        div().flex_none().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(button)
                    }))
                    .child(self.render_repository_menu(false, cx))
            }
        };
        let bar: Div = div().flex().items_center().size_full().gap(px(4.));
        let actions: Option<AnyElement> = self.render_actions(window, cx);
        match appearance(cx).actions_place {
            ActionsPlace::Right => bar
                .child(repositories)
                .child(div().flex_1().min_w(px(48.)))
                .children(actions)
                .child(self.render_settings(cx)),
            // equal sides, once the window buttons are counted
            ActionsPlace::Center => bar
                .child(repositories.flex_1().overflow_hidden())
                .child(div().flex_none().w(px(WINDOW_BUTTONS_WIDTH)))
                .children(actions)
                .child(div().flex().flex_1().items_center().justify_end().child(self.render_settings(cx))),
        }
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(18.))
            .on_drag_move(|event: &DragMoveEvent<ExternalPaths>, _, cx| {
                if !event.bounds.contains(&event.event.position) { return; }
                drops::answer(match event.drag(cx).paths().iter().any(|path| path.is_dir()) {
                    true => Answer::Open,
                    false => Answer::Refused(tr("Only a folder can be opened here").into()),
                });
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                for path in paths.paths().iter().filter(|path| path.is_dir()) {
                    this.open(path, window, cx);
                }
            }))
            .child(div().text_size(px(22.)).font_weight(gpui::FontWeight::SEMIBOLD).child("MxGitViewer"))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        button("browse", tr("Open folder"))
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    )
                    .child(
                        button("clone", tr("Clone repository"))
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| this.clone_repository(window, cx))),
                    ),
            )
            .child(div().text_color(rgb(TEXT_FAINT)).child(tr("or drop a folder here")))
    }
}

/// Nothing of the repository runs before the answer.
fn ask_trust(workspace: &Entity<Workspace>, untrusted: Untrusted, window: &mut Window, cx: &mut App) {
    let Untrusted { workdir, threats } = untrusted;
    let shown: Vec<(String, String)> =
        threats.iter().take(MAX_THREATS).map(|threat| (threat.name.clone(), threat.program.clone())).collect();
    let prompt: Prompt = Prompt::new(text!("Do you trust “{value}”?", value = repository_name(&workdir)), tr("Trust and open"))
        .message(
            tr("This repository can start programs on your computer without asking. Trust it only if you know who it comes \
             from. Nothing has run yet."),
        )
        .folder(workdir.clone())
        .programs(shown, threats.len().saturating_sub(MAX_THREATS))
        .cancel(tr("Do not open"))
        .danger();
    let workspace: Entity<Workspace> = workspace.clone();
    prompt::open(prompt, window, cx, move |_, window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.settings.trust(&workdir);
            workspace.open(&workdir, window, cx);
        });
    });
}

fn switch_interface(window: &mut Window, cx: &mut App) {
    update_appearance(cx, |appearance| {
        // the settings are the only way to the expert one
        let is_simple: bool = appearance.interface == Interface::Simple;
        appearance.interface = if is_simple { Interface::Complete } else { Interface::Simple };
    });
    let message: &str = match is_simple(cx) {
        true => tr("Simple interface. Ctrl+Shift+M brings everything back."),
        false => tr("Complete interface. Ctrl+Shift+M makes it simple again."),
    };
    notify(message, false, window, cx);
}

/// When the counters were last checked against the remotes.
fn freshness(fetched_at: Option<Instant>) -> String {
    match fetched_at.map(|at| at.elapsed().as_secs() / 60) {
        None => tr("Remotes were not reached yet").to_owned(),
        Some(0) => tr("Remotes checked just now").to_owned(),
        Some(minutes) => text!("Remotes checked {minutes} min ago", minutes),
    }
}

/// Next step of what is in progress, and how to give up. Conflicts also come from a stash, which Git does not follow.
fn render_ways_out(
    model: &Entity<RepoModel>,
    operation: Option<Operation>,
    conflicts: usize,
    is_editing: bool,
    is_idle: bool,
    window: &Window,
) -> Option<Div> {
    if operation.is_none() && conflicts == 0 { return None; }
    let way = |name: &'static str, glyph: &str, count: u32, color: Color, tooltip: String, run: fn(&Entity<RepoModel>, Option<Operation>, &mut Window, &mut App)| {
        let model: Entity<RepoModel> = model.clone();
        title_button(name, title_icon(glyph), color, is_idle, window)
            .child(Counter { key: name.into(), count, is_news: false })
            .tooltip(move |window, cx| tip(tooltip.clone(), window, cx))
            .when(is_idle, |button| button.on_click(move |_, window, cx| run(&model, operation, window, cx)))
    };
    let name: String = operation.map(|operation| operation.name().to_lowercase()).unwrap_or_default();
    let going_on: String = if is_editing { tr("Go on with the rebase").to_owned() } else { text!("Finish the {name}", name) };
    let next: Stateful<Div> = match conflicts {
        0 => way(tr("Continue"), "circle-play", 0, GREEN, going_on, |model, operation, _, cx| {
            if let Some(operation) = operation {
                operation::proceed(model, operation, cx);
            }
        }),
        count => way(tr("Resolve"), "wrench", count as u32, GREEN, tr("Open the next file in conflict").to_owned(), |model, _, _, cx| {
            operation::resolve(model, cx);
        }),
    };
    let abort: Option<Stateful<Div>> = operation.map(|_| {
        way(tr("Abort"), "circle-x", 0, RED, text!("Give up the {name}", name), |model, operation, window, cx| {
            if let Some(operation) = operation {
                operation::ask_abort(model, operation, window, cx);
            }
        })
    });
    Some(div().flex().flex_none().items_center().gap(px(4.)).child(next).children(abort))
}

fn title_icon(name: &str) -> impl FnOnce(Rgba) -> Svg {
    move |color| icon(name, TITLE_ICON, color)
}

/// Button of a Git action. The icon takes the color of the text.
fn title_button<G: IntoElement>(
    name: &'static str,
    glyph: impl FnOnce(Rgba) -> G,
    color: Color,
    is_enabled: bool,
    window: &Window,
) -> Stateful<Div> {
    let color: Color = if is_enabled { color } else { DISABLED };
    let place: gpui::Point<Pixels> = motion::nudge(motion::playing(&name.into(), window));
    div()
        .id(name)
        .relative()
        .left(place.x)
        .top(place.y)
        .flex()
        .items_center()
        .gap(px(5.))
        .h(CONTROL_HEIGHT)
        .px(px(8.))
        .rounded(CONTROL_RADIUS)
        .text_color(rgb(color))
        .child(motion::pressing(name.into(), is_enabled, window))
        .on_click(move |_, _, _| match is_enabled {
            true => logs::action(format_args!("Button “{}”", english(name))),
            false => logs::action(format_args!("Button “{}”, greyed out", english(name))),
        })
        .when(is_enabled, |button| button.hover(|style| style.bg(rgb(CONTROL_HOVER))))
        .child(glyph(rgb(color)))
        .child(name)
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar: Div = self.render_title_bar(window, cx);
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
            .child(
                TitleBar::new().h(TITLE_BAR_HEIGHT).bg(rgb(WINDOW)).child(bar),
            )
            .child(div().flex_1().min_h_0().child(content))
            .child(closes_dialogs_from_title_bar())
    }
}
