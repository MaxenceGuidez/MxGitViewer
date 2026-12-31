use super::host_logos::address_field;
use super::layout::update_layout;
use super::model::RepoModel;
use super::theme::*;
use super::widgets::{button, checkbox, field};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Disableable as _, WindowExt as _};
use mx_git_viewer::git::hosts;
use mx_git_viewer::git::init::{self, Options, Suggestion};
use mx_git_viewer::language::{later, tr};
use mx_git_viewer::text;
use mx_git_viewer::logs;
use mx_git_viewer::settings::Panel;
use std::path::PathBuf;

/// Asks how to turn a folder into a repository.
pub struct InitDialog {
    model: Entity<RepoModel>,
    branch: Entity<InputState>,
    remote: Entity<InputState>,
    message: Entity<InputState>,
    suggestion: Option<Suggestion>,
    is_ignoring: bool,
    is_committing: bool,
    _look: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl InitDialog {
    pub fn open(model: Entity<RepoModel>, window: &mut Window, cx: &mut App) {
        let dialog: Entity<Self> = cx.new(|cx| Self::new(model, window, cx));
        window.open_dialog(cx, move |view, _, _| {
            let accepted: Entity<Self> = dialog.clone();
            view.title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Create repository")))
                .w(px(520.))
                .on_ok(move |_, _, cx| accepted.update(cx, |dialog, cx| dialog.start(cx)))
                .bg(rgb(RAISED))
                .child(dialog.clone())
        });
    }

    fn new(model: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |placeholder: &'static str, value: &'static str| -> Entity<InputState> {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
        };
        let branch: Entity<InputState> = input("main", "main");
        let remote: Entity<InputState> = input("https://github.com/owner/repository.git, optional", "");
        let message: Entity<InputState> = input(tr("Commit message"), tr("Initial commit"));
        let subscriptions: Vec<Subscription> =
            [&branch, &message].map(|input| cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify())).into();
        let folder: PathBuf = model.read(cx).workdir.clone();
        let look = cx
            .background_executor()
            .spawn(async move { (init::default_branch(&folder), init::suggest_ignored(&folder)) });
        let look: Task<()> = cx.spawn_in(window, async move |this, cx| {
            let (name, suggestion): (String, Option<Suggestion>) = look.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.suggestion = suggestion;
                if this.branch.read(cx).value() == "main" {
                    this.branch.update(cx, |branch, cx| branch.set_value(name, window, cx));
                }
                cx.notify();
            });
        });
        Self {
            model,
            branch,
            remote,
            message,
            suggestion: None,
            is_ignoring: true,
            is_committing: false,
            _look: look,
            _subscriptions: subscriptions,
        }
    }

    fn options(&self, cx: &App) -> Option<Options> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let (branch, remote, message): (String, String, String) = (text(&self.branch), hosts::completed(&text(&self.remote)), text(&self.message));
        if branch.is_empty() || (self.is_committing && message.is_empty()) { return None; }
        Some(Options {
            branch,
            ignored: self.suggestion.as_ref().filter(|_| self.is_ignoring).map(|suggestion| suggestion.content.clone()),
            remote: (!remote.is_empty()).then_some(remote),
            message: self.is_committing.then_some(message),
        })
    }

    /// Tells whether the dialog can close.
    fn start(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(options) = self.options(cx) else { return false };
        let has_commit: bool = options.message.is_some();
        let task: Task<bool> = self.model.update(cx, |model, cx| {
            let success: SharedString = text!("{value} is now a repository", value = model.name).into();
            model.execute(later("Creating the repository…"), Some(success), move |folder| init::create(folder, &options), cx)
        });
        cx.spawn(async move |_, cx| {
            if !task.await { return; }
            // what comes next: the files to commit, or the first commit
            let next: Panel = if has_commit { Panel::History } else { Panel::Changes };
            cx.update(|cx| update_layout(cx, |layout| layout.set_open(next, true)));
        })
        .detach();
        true
    }
}

impl Render for InitDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let can_start: bool = self.options(cx).is_some();
        let row = |label: &'static str, content: AnyElement| -> Div {
            div()
                .flex()
                .items_center()
                .child(div().flex_none().w(px(70.)).text_color(rgb(TEXT_DIM)).child(label))
                .child(div().flex_1().min_w_0().child(content))
        };
        let option = |id: &'static str, is_on: bool, label: String, details: Option<String>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .child(checkbox((id, 0usize), is_on, false))
                .child(div().flex_none().child(label))
                .children(details.map(|details| div().min_w_0().truncate().text_color(rgb(TEXT_FAINT)).child(details)))
        };
        let ignored = self.suggestion.as_ref().map(|suggestion| {
            let kinds: Option<String> = (!suggestion.kinds.is_empty()).then(|| text!("for {value}", value = suggestion.kinds.join(", ")));
            option("add-ignored", self.is_ignoring, tr("Add a .gitignore").into(), kinds).on_click(cx.listener(|this, _, _, cx| {
                this.is_ignoring = !this.is_ignoring;
                logs::action(format_args!("Add a .gitignore: {}", this.is_ignoring));
                cx.notify();
            }))
        });
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(12.))
            .occlude()
            .child(
                div()
                    .text_color(rgb(TEXT_DIM))
                    .child(tr("Git will keep every version of the files of this folder. Nothing leaves this computer until you push.")),
            )
            .child(row(tr("Branch"), field(&self.branch).into_any_element()))
            .child(row(tr("Remote"), address_field(&self.remote, cx).into_any_element()))
            .children(ignored)
            .child(
                option("commit-files", self.is_committing, tr("Commit every file right away").into(), None).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.is_committing = !this.is_committing;
                        logs::action(format_args!("Commit every file right away: {}", this.is_committing));
                        cx.notify();
                    },
                )),
            )
            .when(self.is_committing, |form| form.child(row(tr("Message"), field(&self.message).into_any_element())))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        button("cancel-creation", tr("Cancel")).outline().on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(button("create-repository", tr("Create repository")).primary().disabled(!can_start).on_click(
                        cx.listener(|this, _, window, cx| {
                            if this.start(cx) {
                                window.close_dialog(cx);
                            }
                        }),
                    )),
            )
    }
}
