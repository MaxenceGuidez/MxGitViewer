use super::model::RepoModel;
use super::theme::*;
use super::widgets::{button, field};
use gpui::{
    App, AppContext as _, Context, Div, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Task, Window, div, px, rgb,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_component::{Disableable as _, WindowExt as _};
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::refs::RefKind;
use mx_git_viewer::git::tags;
use mx_git_viewer::language::{later, tr};
use mx_git_viewer::text;

/// Asks for the name and the message of a tag.
pub struct TagDialog {
    model: Entity<RepoModel>,
    commit: ObjectId,
    name: Entity<InputState>,
    message: Entity<TextareaState>,
    _subscriptions: Vec<Subscription>,
}

impl TagDialog {
    pub fn open(model: Entity<RepoModel>, commit: ObjectId, window: &mut Window, cx: &mut App) {
        let dialog: Entity<Self> = cx.new(|cx| Self::new(model, commit, window, cx));
        let name: Entity<InputState> = dialog.read(cx).name.clone();
        window.open_dialog(cx, move |view, _, _| {
            let accepted: Entity<Self> = dialog.clone();
            let title: String = text!("New tag on {value}", value = commit.to_hex_with_len(8));
            view.title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                .w(px(520.))
                .bg(rgb(RAISED))
                .on_ok(move |_, window, cx| {
                    accepted.update(cx, |dialog, cx| {
                        // enter starts a new line in the message
                        if dialog.name.focus_handle(cx).is_focused(window) {
                            dialog.start(window, cx);
                        }
                    });
                    // closes by itself once the tag is there
                    false
                })
                .child(dialog.clone())
        });
        name.update(cx, |name, cx| name.focus(window, cx));
    }

    fn new(model: Entity<RepoModel>, commit: ObjectId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).placeholder("v1.0.0"));
        let message: Entity<TextareaState> =
            cx.new(|cx| TextareaState::new(window, cx).placeholder(tr("What this version brings, optional")));
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe(&name, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.observe(&model, |_, _, cx| cx.notify()),
        ];
        Self { model, commit, name, message, _subscriptions: subscriptions }
    }

    fn name(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    fn is_taken(&self, cx: &App) -> bool {
        self.model.read(cx).snapshot.refs.find(RefKind::Tag, &self.name(cx)).is_some()
    }

    fn can_start(&self, cx: &App) -> bool {
        !self.name(cx).is_empty() && !self.is_taken(cx) && self.model.read(cx).busy.is_none()
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_start(cx) { return; }
        let (name, commit): (String, String) = (self.name(cx), self.commit.to_string());
        let message: String = self.message.read(cx).value().trim().to_owned();
        let success: SharedString = text!("{name} created", name).into();
        let task: Task<bool> = self.model.update(cx, |model, cx| {
            model.execute(later("Creating the tag…"), Some(success), move |workdir| tags::create(workdir, &name, &message, &commit), cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            // the message stays there when git refuses the name
            if !task.await { return; }
            let _ = this.update_in(cx, |_, window, cx| window.close_dialog(cx));
        })
        .detach();
    }
}

impl Render for TagDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |label: &'static str, content: Div| {
            div()
                .flex()
                .items_start()
                .child(div().flex().flex_none().items_center().w(px(80.)).h(CONTROL_HEIGHT).text_color(rgb(TEXT_DIM)).child(label))
                .child(content.flex_1().min_w_0())
        };
        let hint: Div = match self.is_taken(cx) {
            true => div().text_color(rgb(RED)).child(tr("There is already a tag with this name")),
            false => div()
                .text_color(rgb(TEXT_DIM))
                .child(tr("With a message, the tag also keeps your name and the date. It stays on this computer until you push it.")),
        };
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(12.))
            .occlude()
            .child(row(tr("Name"), div().child(field(&self.name))))
            .child(row(tr("Message"), div().child(Textarea::new(&self.message).h(px(140.)).text_size(FONT_SIZE))))
            .child(hint)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("cancel-tag", tr("Cancel")).outline().on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(
                        button("create-tag", tr("Create"))
                            .primary()
                            .disabled(!self.can_start(cx))
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    ),
            )
    }
}
