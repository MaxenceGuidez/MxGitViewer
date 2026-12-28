use super::theme::*;
use super::widgets::{button, closes_from_title_bar, field};
use gpui::{
    App, AppContext as _, FocusHandle, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::WindowExt as _;
use gpui_component::input::InputState;
use std::rc::Rc;

type Answer = dyn Fn(String, &mut Window, &mut App);
type Submit = dyn Fn(&mut Window, &mut App) -> bool;

/// A modal question with an optional text field.
pub struct Prompt {
    title: SharedString,
    confirm: SharedString,
    message: Option<SharedString>,
    input: Option<(SharedString, String)>,
    alternative: Option<(SharedString, Rc<Answer>)>,
    is_danger: bool,
    allows_empty: bool,
}

impl Prompt {
    pub fn new(title: impl Into<SharedString>, confirm: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            confirm: confirm.into(),
            message: None,
            input: None,
            alternative: None,
            is_danger: false,
            allows_empty: false,
        }
    }

    pub fn message(mut self, message: impl Into<SharedString>) -> Self {
        self.message = Some(message.into());
        self
    }

    pub fn input(mut self, placeholder: impl Into<SharedString>, value: impl Into<String>) -> Self {
        self.input = Some((placeholder.into(), value.into()));
        self
    }

    /// Second way to answer, next to the main button.
    pub fn alternative(mut self, label: impl Into<SharedString>, answer: impl Fn(String, &mut Window, &mut App) + 'static) -> Self {
        self.alternative = Some((label.into(), Rc::new(answer)));
        self
    }

    pub fn danger(mut self) -> Self {
        self.is_danger = true;
        self
    }

    pub fn allow_empty(mut self) -> Self {
        self.allows_empty = true;
        self
    }
}

pub fn open(prompt: Prompt, window: &mut Window, cx: &mut App, on_confirm: impl Fn(String, &mut Window, &mut App) + 'static) {
    let input: Option<Entity<InputState>> = prompt.input.map(|(placeholder, value)| {
        cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
    });
    let allows_empty: bool = prompt.allows_empty || input.is_none();
    let submitting = |answer: Rc<Answer>| -> Rc<Submit> {
        let input: Option<Entity<InputState>> = input.clone();
        Rc::new(move |window, cx| {
            let value: String =
                input.as_ref().map(|input| input.read(cx).value().trim().to_owned()).unwrap_or_default();
            if value.is_empty() && !allows_empty { return false; }
            answer(value, window, cx);
            true
        })
    };
    let submit: Rc<Submit> = submitting(Rc::new(on_confirm));
    let alternative: Option<(SharedString, Rc<Submit>)> =
        prompt.alternative.map(|(label, answer)| (label, submitting(answer)));
    let focused: Option<Entity<InputState>> = input.clone();
    let body: FocusHandle = cx.focus_handle();
    // enter confirms, unless something would be lost
    let is_confirmed_by_enter: bool = input.is_none() && !prompt.is_danger;
    let tracked: FocusHandle = body.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let on_ok = submit.clone();
        let submitted_by = |button: Button, submit: Rc<Submit>| {
            button.on_click(move |_, window, cx| {
                if submit(window, cx) {
                    window.close_dialog(cx);
                }
            })
        };
        let confirm: Button = submitted_by(button("confirm", prompt.confirm.clone()), submit.clone());
        let confirm: Button = if prompt.is_danger { confirm.danger() } else { confirm.primary() };
        dialog
            .title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(prompt.title.clone()))
            .w(px(420.))
            .bg(rgb(RAISED))
            .on_ok(move |_, window, cx| on_ok(window, cx))
            .child(
                div()
                    .track_focus(&tracked)
                    .flex()
                    .flex_col()
                    .pt(px(6.))
                    .gap(px(14.))
                    .occlude()
                    .child(closes_from_title_bar())
                    .when_some(prompt.message.clone(), |body, message| {
                        body.child(div().text_color(rgb(TEXT_DIM)).child(message))
                    })
                    .when_some(input.clone(), |body, input| body.child(field(&input)))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                button("cancel", "Cancel").outline().on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .children(alternative.clone().map(|(label, submit)| {
                                submitted_by(button("alternative", label).outline(), submit)
                            }))
                            .child(confirm),
                    )
                    .into_any_element(),
            )
    });
    if let Some(input) = focused {
        input.update(cx, |input, cx| input.focus(window, cx));
    } else if is_confirmed_by_enter {
        body.focus(window, cx);
    }
}
