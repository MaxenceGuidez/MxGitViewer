use super::layout::is_expert;
use super::theme::*;
use super::tips::tip;
use super::widgets::{TextButton, button, closes_from_title_bar, field, icon, notify, open_folder, text_link};
use gpui::{
    AnyElement, App, AppContext as _, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::WindowExt as _;
use gpui_component::input::{InputState, Textarea, TextareaState};
use mx_git_viewer::language::{english, tr};
use mx_git_viewer::text;
use mx_git_viewer::logs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

type Answer = dyn Fn(String, &mut Window, &mut App);
type Submit = dyn Fn(&mut Window, &mut App) -> bool;
type Check = fn(&str) -> anyhow::Result<()>;
type Icon = fn(&str) -> AnyElement;

/// A modal question with an optional text field.
pub struct Prompt {
    title: SharedString,
    confirm: SharedString,
    message: Option<SharedString>,
    input: Option<(SharedString, String)>,
    /// The answer can have several lines.
    is_text: bool,
    /// The one that the question is about, which opens to look at it.
    folder: Option<PathBuf>,
    /// Short hash and subject of the commits that the question is about, with how many others there are.
    commits: (Vec<(String, String)>, usize),
    /// The subjects take as many lines as they need.
    is_whole: bool,
    cancel: SharedString,
    alternative: Option<(SharedString, Rc<Answer>)>,
    is_danger: bool,
    /// What others may already have, in color under the message.
    warning: Option<SharedString>,
    allows_empty: bool,
    selected: Option<Range<usize>>,
    check: Option<Check>,
    icon: Option<Icon>,
}

impl Prompt {
    pub fn new(title: impl Into<SharedString>, confirm: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            confirm: confirm.into(),
            message: None,
            input: None,
            is_text: false,
            folder: None,
            commits: (Vec::new(), 0),
            is_whole: false,
            cancel: tr("Cancel").into(),
            alternative: None,
            is_danger: false,
            warning: None,
            allows_empty: false,
            selected: None,
            check: None,
            icon: None,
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

    /// Same as `input`, for an answer of several lines.
    pub fn text(mut self, placeholder: impl Into<SharedString>, value: impl Into<String>) -> Self {
        self.is_text = true;
        self.input(placeholder, value)
    }

    pub fn folder(mut self, folder: PathBuf) -> Self {
        self.folder = Some(folder);
        self
    }

    pub fn commits(mut self, commits: Vec<(String, String)>, hidden: usize) -> Self {
        self.commits = (commits, hidden);
        self
    }

    /// Same frame, for programs: what they run must be read whole.
    pub fn programs(mut self, programs: Vec<(String, String)>, hidden: usize) -> Self {
        self.is_whole = true;
        self.commits(programs, hidden)
    }

    pub fn cancel(mut self, label: impl Into<SharedString>) -> Self {
        self.cancel = label.into();
        self
    }

    pub fn warning(mut self, warning: impl Into<SharedString>) -> Self {
        self.warning = Some(warning.into());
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

    /// Bytes of the value to select, for the user to type over them.
    pub fn select(mut self, range: Range<usize>) -> Self {
        self.selected = Some(range);
        self
    }

    /// The question stays until its answer passes. The reason why it does not is shown.
    pub fn check(mut self, check: Check) -> Self {
        self.check = Some(check);
        self
    }

    /// Drawn in the field, for the value in it.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn allow_empty(mut self) -> Self {
        self.allows_empty = true;
        self
    }
}

pub fn open(prompt: Prompt, window: &mut Window, cx: &mut App, on_confirm: impl Fn(String, &mut Window, &mut App) + 'static) {
    logs::info(format_args!("Question “{}”", english(&prompt.title)));
    let input: Option<Field> = prompt.input.map(|(placeholder, value)| match prompt.is_text {
        true => Field::Text(cx.new(|cx| {
            let mut text: TextareaState = TextareaState::new(window, cx).placeholder(placeholder);
            text.set_value(value, window, cx);
            text
        })),
        false => {
            Field::Line(cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value)))
        }
    });
    let check: Option<Check> = prompt.check;
    let allows_empty: bool = prompt.allows_empty || input.is_none();
    let submitting = |answer: Rc<Answer>| -> Rc<Submit> {
        let input: Option<Field> = input.clone();
        Rc::new(move |window, cx| {
            let value: String = input.as_ref().map(|input| input.value(cx)).unwrap_or_default();
            if value.is_empty() && !allows_empty { return false; }
            if let Some(Err(error)) = check.map(|check| check(&value)) {
                notify(format!("{error:#}"), true, window, cx);
                return false;
            }
            answer(value, window, cx);
            true
        })
    };
    let submit: Rc<Submit> = submitting(Rc::new(on_confirm));
    // names of three buttons are longer in other languages
    let width: f32 = match prompt.alternative {
        _ if prompt.is_text => 560.,
        Some(_) => 540.,
        None => 420.,
    };
    let alternative: Option<(SharedString, Rc<Submit>)> =
        prompt.alternative.map(|(label, answer)| (label, submitting(answer)));
    let focused: Option<Field> = input.clone();
    let body: FocusHandle = cx.focus_handle();
    // enter confirms, unless something would be lost
    let is_confirmed_by_enter: bool = input.is_none() && !prompt.is_danger;
    let tracked: FocusHandle = body.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let on_ok = submit.clone();
        let submitted_by = |button: TextButton, submit: Rc<Submit>| {
            button.on_click(move |_, window, cx| {
                if submit(window, cx) {
                    window.close_dialog(cx);
                }
            })
        };
        let confirm: TextButton = submitted_by(button("confirm", prompt.confirm.clone()), submit.clone());
        let confirm: TextButton = if prompt.is_danger { confirm.danger() } else { confirm.primary() };
        dialog
            .title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(prompt.title.clone()))
            .w(px(width))
            .bg(rgb(RAISED))
            // enter starts a new line there
            .on_ok(move |_, window, cx| !prompt.is_text && on_ok(window, cx))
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
                    .when_some(prompt.warning.clone(), |body, warning| {
                        let color: u32 = if is_expert(cx) { EXPERT } else { YELLOW };
                        body.child(div().text_color(rgb(color)).child(warning))
                    })
                    .children(prompt.folder.as_deref().map(folder_link))
                    .when(!prompt.commits.0.is_empty(), |body| body.child(commit_list(&prompt.commits, prompt.is_whole)))
                    .when_some(input.clone(), |body, input| {
                        let icon: Option<AnyElement> = prompt.icon.map(|icon| icon(&input.value(cx)));
                        body.child(match input {
                            Field::Line(input) => {
                                field(&input).when_some(icon, |field, icon| field.prefix(icon)).into_any_element()
                            }
                            Field::Text(input) => {
                                Textarea::new(&input).h(px(180.)).text_size(FONT_SIZE).into_any_element()
                            }
                        })
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                button("cancel", prompt.cancel.clone()).outline().on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .children(alternative.clone().map(|(label, submit)| {
                                submitted_by(button("alternative", label).outline(), submit)
                            }))
                            .child(confirm),
                    )
                    .into_any_element(),
            )
    });
    match focused {
        Some(Field::Line(input)) => input.update(cx, |input, cx| {
            input.focus(window, cx);
            if let Some(range) = prompt.selected {
                input.set_selected_range(range, cx);
            }
        }),
        Some(Field::Text(input)) => input.update(cx, |input, cx| input.focus(window, cx)),
        None if is_confirmed_by_enter => body.focus(window, cx),
        None => {}
    }
}

#[derive(Clone)]
enum Field {
    Line(Entity<InputState>),
    Text(Entity<TextareaState>),
}

impl Field {
    fn value(&self, cx: &App) -> String {
        match self {
            Self::Line(input) => input.read(cx).value().trim().to_owned(),
            Self::Text(input) => input.read(cx).value().trim().to_owned(),
        }
    }
}

fn folder_link(folder: &Path) -> Div {
    let path: SharedString = folder.to_string_lossy().into_owned().into();
    let opened: PathBuf = folder.to_owned();
    div().flex().child(
        text_link("folder", "")
            .flex_initial()
            .min_w_0()
            .gap(px(6.))
            .child(icon("folder-open", px(14.), rgb(LINK)))
            // the end of a path tells the most
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis_start().child(path))
            .tooltip(|window, cx| tip(tr("Open in Explorer"), window, cx))
            .on_click(move |_, _, _| {
                logs::action(format_args!("Open the folder {}", opened.display()));
                open_folder(&opened);
            }),
    )
}

fn commit_list((commits, hidden): &(Vec<(String, String)>, usize), is_whole: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .px(px(10.))
        .py(px(8.))
        .gap(px(4.))
        .rounded(CONTROL_RADIUS)
        .bg(rgb(ISLAND))
        .children(commits.iter().map(|(hash, subject)| {
            div()
                .flex()
                .gap(px(10.))
                .when(is_whole, |row| row.flex_col().gap(px(2.)).pb(px(4.)))
                .child(div().flex_none().font_family(MONO_FONT).text_color(rgb(LINK)).child(hash.clone()))
                .child(div().min_w_0().when(!is_whole, |subject| subject.flex_1().truncate()).child(subject.clone()))
        }))
        .when(*hidden > 0, |list| {
            list.child(div().text_color(rgb(TEXT_DIM)).child(text!("and {hidden} more", hidden)))
        })
}
