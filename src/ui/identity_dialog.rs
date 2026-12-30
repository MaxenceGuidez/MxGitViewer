//! Asks for the name and the e-mail that Git writes in the commits.

use super::theme::*;
use super::widgets::{button, field, notify};
use anyhow::Result;
use gpui::{
    App, AppContext as _, Context, Div, Entity, IntoElement, InteractiveElement as _, ParentElement as _, Render, Styled as _,
    Subscription, Task, Window, div, px, rgb,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Disableable as _, WindowExt as _};
use mx_git_viewer::git::identity::Identity;
use mx_git_viewer::language::tr;
use mx_git_viewer::logs;
use std::rc::Rc;

type Done = dyn Fn(&mut Window, &mut App);

pub struct IdentityDialog {
    name: Entity<InputState>,
    email: Entity<InputState>,
    /// What the main button says: a commit can be waiting for the answer.
    confirm: &'static str,
    on_done: Rc<Done>,
    is_saving: bool,
    _subscriptions: Vec<Subscription>,
}

impl IdentityDialog {
    pub fn open(confirm: &'static str, window: &mut Window, cx: &mut App, on_done: impl Fn(&mut Window, &mut App) + 'static) {
        logs::info("Question “Who are you?”");
        let on_done: Rc<Done> = Rc::new(on_done);
        let dialog: Entity<Self> = cx.new(|cx| {
            let name: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).placeholder("John Doe"));
            let email: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).placeholder("john.doe@example.com"));
            let subscriptions: Vec<Subscription> =
                [&name, &email].map(|input| cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify())).into();
            Self { name, email, confirm, on_done, is_saving: false, _subscriptions: subscriptions }
        });
        dialog.update(cx, |dialog, cx| dialog.read_known(window, cx));
        let name: Entity<InputState> = dialog.read(cx).name.clone();
        window.open_dialog(cx, move |view, _, _| {
            let accepted: Entity<Self> = dialog.clone();
            view.title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Who are you?")))
                .w(px(480.))
                .bg(rgb(RAISED))
                .on_ok(move |_, window, cx| {
                    accepted.update(cx, |dialog, cx| dialog.save(window, cx));
                    // closes by itself once it is saved
                    false
                })
                .child(dialog.clone())
        });
        name.update(cx, |name, cx| name.focus(window, cx));
    }

    /// Fills what Git already knows, unless something was typed meanwhile.
    fn read_known(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read: Task<Identity> = cx.background_executor().spawn(async { Identity::read() });
        cx.spawn_in(window, async move |this, cx| {
            let known: Identity = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                for (input, value) in [(&this.name, known.name), (&this.email, known.email)] {
                    if !input.read(cx).value().is_empty() { continue; }
                    input.update(cx, |input, cx| input.set_value(value, window, cx));
                }
            });
        })
        .detach();
    }

    fn answer(&self, cx: &App) -> Identity {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        Identity { name: text(&self.name), email: text(&self.email) }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let identity: Identity = self.answer(cx);
        if self.is_saving || identity.check().is_err() { return; }
        self.is_saving = true;
        cx.notify();
        let save: Task<Result<()>> = cx.background_executor().spawn(async move { identity.save() });
        cx.spawn_in(window, async move |this, cx| {
            let result: Result<()> = save.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.is_saving = false;
                cx.notify();
                if let Err(error) = result { return notify(format!("{error:#}"), true, window, cx); }
                window.close_dialog(cx);
                let on_done: Rc<Done> = this.on_done.clone();
                window.defer(cx, move |window, cx| on_done(window, cx));
            });
        })
        .detach();
    }
}

impl Render for IdentityDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |label: &'static str, input: &Entity<InputState>| -> Div {
            div()
                .flex()
                .items_center()
                .child(div().flex_none().w(px(70.)).text_color(rgb(TEXT_DIM)).child(label))
                .child(div().flex_1().min_w_0().child(field(input)))
        };
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(12.))
            .occlude()
            .child(div().text_color(rgb(TEXT_DIM)).child(
                tr("Git writes your name and your e-mail in every commit. Everyone who can see the repository can read them."),
            ))
            .child(row(tr("Name"), &self.name))
            .child(row(tr("E-mail"), &self.email))
            .child(div().text_color(rgb(TEXT_DIM)).child(
                tr("With the e-mail of your GitHub account, your commits show under your name there."),
            ))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("cancel-identity", tr("Cancel")).outline().on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(
                        button("save-identity", self.confirm)
                            .primary()
                            .disabled(self.is_saving || self.answer(cx).check().is_err())
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}
