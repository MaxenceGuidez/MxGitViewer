use super::host_logos::address_field;
use super::theme::*;
use super::widgets::{button, field, icon_button};
use anyhow::Result;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Disableable as _, WindowExt as _};
use mx_git_viewer::git::clone;
use mx_git_viewer::git::explain::Problem;
use mx_git_viewer::git::hosts;
use mx_git_viewer::language::{tr, tr_error};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// One clone at a time: its dialog covers the window.
static IS_CLONING: AtomicBool = AtomicBool::new(false);

type Done = dyn Fn(PathBuf, &mut Window, &mut App);

/// Asks for an address and a folder, then clones there.
pub struct CloneDialog {
    url: Entity<InputState>,
    directory: Entity<InputState>,
    /// Folder the repository is created in.
    parent: PathBuf,
    status: Option<(SharedString, bool)>,
    /// Raised to stop the running clone.
    running: Option<Arc<AtomicBool>>,
    on_done: Rc<Done>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for CloneDialog {
    fn drop(&mut self) {
        self.cancel();
        IS_CLONING.store(false, Ordering::Relaxed);
    }
}

pub fn is_cloning() -> bool {
    IS_CLONING.load(Ordering::Relaxed)
}

impl CloneDialog {
    pub fn open(parent: PathBuf, window: &mut Window, cx: &mut App, on_done: impl Fn(PathBuf, &mut Window, &mut App) + 'static) {
        let dialog: Entity<Self> = cx.new(|cx| Self::new(parent, Rc::new(on_done), window, cx));
        let url: Entity<InputState> = dialog.read(cx).url.clone();
        window.open_dialog(cx, move |view, _, _| {
            let started: Entity<Self> = dialog.clone();
            view.title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Clone repository")))
                .w(px(560.))
                // a click outside must not cancel a clone
                .overlay_closable(false)
                .on_ok(move |_, window, cx| {
                    started.update(cx, |dialog, cx| dialog.start(window, cx));
                    // closes by itself once the clone is done
                    false
                })
                .bg(rgb(RAISED))
                .child(dialog.clone())
        });
        url.update(cx, |url, cx| url.focus(window, cx));
    }

    fn new(parent: PathBuf, on_done: Rc<Done>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url: Entity<InputState> =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://github.com/owner/repository.git"));
        let directory: Entity<InputState> =
            cx.new(|cx| InputState::new(window, cx).default_value(parent.to_string_lossy().into_owned()));
        let subscriptions: Vec<Subscription> = [&url, &directory]
            .map(|input| {
                cx.subscribe_in(input, window, |this, input, event, window, cx| match event {
                    InputEvent::Change if *input == this.url => this.name_directory(window, cx),
                    _ => cx.notify(),
                })
            })
            .into();
        Self { url, directory, parent, status: None, running: None, on_done, _subscriptions: subscriptions }
    }

    /// Keeps the folder in line with the address.
    fn name_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target: PathBuf = self.parent.join(clone::directory_name(&self.url.read(cx).value()));
        let target: String = target.to_string_lossy().into_owned();
        self.directory.update(cx, |directory, cx| directory.set_value(target, window, cx));
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options: PathPromptOptions = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Clone into this folder").into()),
        };
        let answer = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = answer.await else { return };
            let Some(parent) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.parent = parent;
                this.name_directory(window, cx);
            });
        })
        .detach();
    }

    fn request(&self, cx: &App) -> Option<(String, PathBuf)> {
        let url: String = hosts::completed(&self.url.read(cx).value());
        let directory: PathBuf = PathBuf::from(self.directory.read(cx).value().trim());
        let is_valid: bool = self.running.is_none() && !url.is_empty() && directory.is_absolute();
        is_valid.then_some((url, directory))
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((url, directory)) = self.request(cx) else { return };
        let is_cancelled: Arc<AtomicBool> = Arc::default();
        self.running = Some(is_cancelled.clone());
        IS_CLONING.store(true, Ordering::Relaxed);
        self.status = Some((tr("Connecting…").into(), false));
        cx.notify();
        let (sender, mut progress) = mpsc::unbounded::<String>();
        let target: PathBuf = directory.clone();
        let work: Task<Result<()>> = cx.background_executor().spawn(async move {
            clone::clone(&url, &target, &is_cancelled, |line| {
                let _ = sender.unbounded_send(line);
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Some(line) = progress.next().await {
                let _ = this.update(cx, |this, cx| {
                    this.status = Some((line.into(), false));
                    cx.notify();
                });
            }
            let result: Result<()> = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.running = None;
                IS_CLONING.store(false, Ordering::Relaxed);
                cx.notify();
                match result {
                    Ok(()) => {
                        window.close_dialog(cx);
                        let on_done: Rc<Done> = this.on_done.clone();
                        // the workspace may be the one updating this dialog
                        window.defer(cx, move |window, cx| on_done(directory, window, cx));
                    }
                    Err(error) => this.status = Some((tr_error(&format!("{error:#}")).into(), true)),
                }
            });
        })
        .detach();
    }

    fn cancel(&self) {
        if let Some(is_cancelled) = &self.running {
            is_cancelled.store(true, Ordering::Relaxed);
        }
    }
}

impl Render for CloneDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_running: bool = self.running.is_some();
        let can_start: bool = self.request(cx).is_some();
        let label = |text: &'static str| div().flex_none().w(px(70.)).text_color(rgb(TEXT_DIM)).child(text);
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(12.))
            .occlude()
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(label("URL"))
                    .child(div().flex_1().min_w_0().child(address_field(&self.url, cx).disabled(is_running))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(label(tr("Directory")))
                    .child(div().flex_1().min_w_0().child(field(&self.directory).disabled(is_running)))
                    .child(
                        icon_button("browse-directory", "folder-open", tr("Choose the parent folder"), !is_running)
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            )
            .children(self.status.clone().map(|(text, is_error)| {
                let problem: Option<Problem> = if is_error { Problem::of(&text) } else { None };
                let is_explained: bool = problem.is_some();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .children(problem.map(|problem| {
                        div()
                            .child(div().text_color(rgb(RED)).child(tr(problem.title())))
                            .child(div().text_color(rgb(TEXT_DIM)).child(tr(problem.advice())))
                    }))
                    .child(
                        div()
                            .max_h(px(160.))
                            .overflow_hidden()
                            .text_color(rgb(if is_error && !is_explained { RED } else { TEXT_DIM }))
                            .when(is_explained, |text| text.font_family(MONO_FONT).text_size(SMALL_FONT_SIZE))
                            .child(text),
                    )
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("cancel-clone", tr("Cancel")).outline().on_click(cx.listener(|this, _, window, cx| {
                        this.cancel();
                        window.close_dialog(cx);
                    })))
                    .child(
                        button("clone", if is_running { tr("Cloning…") } else { tr("Clone") })
                            .primary()
                            .disabled(!can_start)
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    ),
            )
    }
}
