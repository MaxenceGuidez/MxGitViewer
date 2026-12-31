use super::clone_dialog;
use super::layout::{LanguageChanged, appearance};
use super::file_icons::file_icon;
use super::model::{RepoModel, native_path};
use super::motion::{self, Asker, Cue, LiveIcon, Motion, REFRESH};
use super::properties_dialog::PropertiesDialog;
use super::theme::*;
use super::tips::{self, Hint};
use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, DispatchPhase, Div, ElementId, Entity, Hsla, InteractiveElement as _, IntoElement,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, ParentElement as _, Pixels, Render, RenderOnce, Rgba, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled, Svg, TimedTransformation, Transformation, WeakEntity, Window, canvas, div, prelude::FluentBuilder as _, px, rems,
    svg,
};
use gpui_base::SelectableText;
use gpui_component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_component::input::{Input, InputState, TextareaState};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::notification::Notification;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable, IconName, WindowExt as _};
use mx_git_viewer::git::explain::Problem;
use mx_git_viewer::git::status::{ChangeKind, FileChange, split_path};
use mx_git_viewer::language::{decimal, english, later, tr, tr_error};
use mx_git_viewer::text;
use mx_git_viewer::logs::{self, Kind, Noted as _};
use mx_git_viewer::settings::TitleBarPress;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Why nothing can be done with a file.
pub const NOT_ON_DISK: &str = later("It is not on the disk anymore");

/// Files that a message names.
const MAX_FILES: usize = 5;

const FADE: Duration = Duration::from_millis(220);

pub fn icon(name: &str, size: impl Into<Pixels>, color: impl Into<Hsla>) -> Svg {
    svg().path(format!("icons/{name}.svg")).size(size.into()).flex_none().text_color(color.into())
}

pub fn icon_button(id: impl Into<ElementId>, name: &str, tooltip: impl Into<Hint>, is_enabled: bool) -> Stateful<Div> {
    let color: Rgba = rgb(if is_enabled { TEXT } else { DISABLED });
    let id: ElementId = id.into();
    let drawing: LiveIcon = LiveIcon { id: id.clone(), name: name.to_owned(), size: px(15.), color, is_enabled };
    drawn_button(id, drawing, tooltip, is_enabled)
}

/// Icon button as thin as the line of text it ends.
pub fn small_button(id: impl Into<ElementId>, name: &str, tooltip: impl Into<Hint>) -> Stateful<Div> {
    let id: ElementId = id.into();
    let drawing: LiveIcon =
        LiveIcon { id: id.clone(), name: name.to_owned(), size: px(13.), color: rgb(TEXT_DIM), is_enabled: true };
    drawn_button(id, drawing, tooltip, true).size(px(20.)).rounded(px(3.))
}

/// Reads the files, the changes and the history again. The same button in every panel.
pub fn refresh_button(id: &'static str, motion: &Motion, model: &Entity<RepoModel>) -> Stateful<Div> {
    let model: Entity<RepoModel> = model.clone();
    running_button(id, motion, tr("Refresh (F5)"), move |_, cx| model.update(cx, RepoModel::refresh))
}

/// Button that is greyed out while what it asks for is on its way, whoever asked.
pub fn running_button(
    id: &'static str,
    motion: &Motion,
    tooltip: &'static str,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let is_enabled: bool = !motion.is_on();
    let color: Color = if is_enabled { TEXT } else { DISABLED };
    drawn_button(id, motion.draw(&REFRESH, px(15.), rgb(color)), tooltip, is_enabled)
        .when(is_enabled, |button| button.on_click(move |_, window, cx| run(window, cx)))
}

/// Button of a drawing that already moves.
pub fn drawn_button(id: impl Into<ElementId>, drawing: impl IntoElement, tooltip: impl Into<Hint>, is_enabled: bool) -> Stateful<Div> {
    let tooltip: Hint = tooltip.into();
    let name: SharedString = tooltip.title.clone();
    div()
        .id(id)
        .on_click(move |_, _, _| match is_enabled {
            true => logs::action(format_args!("Button “{}”", english(&name))),
            false => logs::action(format_args!("Button “{}”, greyed out", english(&name))),
        })
        .flex()
        .flex_none()
        .size(CONTROL_HEIGHT)
        .items_center()
        .justify_center()
        .rounded(CONTROL_RADIUS)
        .when(is_enabled, |button| {
            button.hover(|style| style.bg(rgb(CONTROL_HOVER))).active(|style| style.bg(rgb(CONTROL_ACTIVE)))
        })
        .tooltip(move |window, cx| tooltip.show(window, cx))
        .child(drawing)
}

/// Turns by itself, without the view that holds it being drawn again.
pub fn spinner(size: impl Into<Pixels>, color: impl Into<Hsla>) -> Svg {
    icon("loader", size, color).with_timed_transformation(TimedTransformation::rotation(TURN, Transformation::default()))
}

/// What every entry of a menu has.
pub trait MenuEntry {
    /// Same as `on_click`, written in the logs.
    fn on_choose(self, run: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self;

    /// Greys the entry out when there is a reason, and tells it to the mouse that stays over it.
    fn unless(self, reason: Option<&'static str>) -> Self;

    /// In red, as everything that loses something for good, or that is hard to take back.
    fn destructive(label: impl Into<SharedString>) -> Self;
}

impl MenuEntry for PopupMenuItem {
    fn on_choose(self, run: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        let name: SharedString = match &self {
            Self::Item { label, .. } => label.clone(),
            Self::ElementItem { accessibility_label, .. } => accessibility_label.clone().unwrap_or_default(),
            _ => SharedString::default(),
        };
        self.on_click(move |event, window, cx| {
            logs::action(format_args!("Menu “{}”", english(&name)));
            run(event, window, cx);
        })
    }

    fn unless(self, reason: Option<&'static str>) -> Self {
        let Some(reason) = reason else { return self };
        let label: SharedString = match self {
            Self::Item { label, .. } | Self::ElementItem { accessibility_label: Some(label), .. } => label,
            other => return other.disabled(true),
        };
        let name: SharedString = label.clone();
        Self::element(move |_, _| {
            div()
                .id("refused")
                .flex_1()
                .child(label.clone())
                .tooltip(move |window, cx| Tooltip::new(tr(reason)).build(window, cx))
        })
        .accessibility_label(name)
        .disabled(true)
    }

    fn destructive(label: impl Into<SharedString>) -> Self {
        let label: SharedString = label.into();
        let name: SharedString = label.clone();
        Self::element(move |window, cx| {
            // the text cannot follow the background with a style alone
            let is_hovered: Entity<bool> = window.use_keyed_state(label.clone(), cx, |_, _| false);
            let is_on: bool = *is_hovered.read(cx);
            div()
                .id(label.clone())
                .flex()
                .flex_1()
                .items_center()
                .min_h(rems(1.625))
                // over the sides of the row too, that the menu keeps for itself
                .mx(rems(-0.5))
                .px(rems(0.5))
                .rounded(px(5.))
                .text_color(rgb(if is_on { ON_ACCENT } else { RED }))
                .when(is_on, |entry| entry.bg(rgb(DANGER)))
                .on_hover(move |is_on, _, cx| is_hovered.write(cx, *is_on))
                .child(label.clone())
        })
        .accessibility_label(name)
    }
}

/// Entry of a menu whose color warns.
pub fn colored_entry(label: SharedString, color: Color) -> PopupMenuItem {
    let name: SharedString = label.clone();
    PopupMenuItem::element(move |_, _| div().flex_1().text_color(rgb(color)).child(label.clone())).accessibility_label(name)
}

/// How something was clicked, for the logs.
pub fn clicks(count: usize) -> &'static str {
    if count == 2 { "Double click on" } else { "Click on" }
}

/// Icon button that stays lit while its option is on.
pub fn toggle_button(id: impl Into<ElementId>, name: &str, tooltip: impl Into<Hint>, is_on: bool) -> Stateful<Div> {
    icon_button(id, name, tooltip, true).when(is_on, |button| button.bg(rgb(SELECTION)))
}

/// Option at the end of a field.
pub fn field_toggle(id: &'static str, name: &str, tooltip: &'static str, is_on: bool) -> Stateful<Div> {
    toggle_button(id, name, tooltip, is_on).size(px(22.)).rounded(px(4.))
}

/// Text button. Color it with a variant such as `primary` or `outline`.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> TextButton {
    let (id, label): (ElementId, SharedString) = (id.into(), label.into());
    let button: Button =
        Button::new(id.clone()).h(CONTROL_HEIGHT).px(px(0.)).accessibility_label(label.clone());
    TextButton { id, label, button, glyph: None, filled: None, is_disabled: false }
}

/// Field whose hint follows the language, for the ones that stay while it changes.
pub fn hinted(hint: &'static str, window: &mut Window, cx: &mut Context<InputState>) -> InputState {
    cx.observe_global_in::<LanguageChanged>(window, move |field, window, cx| field.set_placeholder(tr(hint), window, cx)).detach();
    InputState::new(window, cx).placeholder(tr(hint))
}

/// Same one for several lines.
pub fn hinted_text(hint: &'static str, window: &mut Window, cx: &mut Context<TextareaState>) -> TextareaState {
    cx.observe_global_in::<LanguageChanged>(window, move |field, window, cx| field.set_placeholder(tr(hint), window, cx)).detach();
    TextareaState::new(window, cx).placeholder(tr(hint))
}

/// Goes down when it is pressed, shakes its head when it refuses, and shows a check once its work is done.
#[derive(IntoElement)]
pub struct TextButton {
    id: ElementId,
    label: SharedString,
    button: Button,
    /// Drawn before the name.
    glyph: Option<AnyElement>,
    /// Part of its work that is done, from 0 to 1.
    filled: Option<f32>,
    is_disabled: bool,
}

impl TextButton {
    pub fn glyph(mut self, glyph: impl IntoElement) -> Self {
        self.glyph = Some(glyph.into_any_element());
        self
    }

    pub fn filled(mut self, part: Option<f32>) -> Self {
        self.filled = part;
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.button = self.button.tooltip(tooltip);
        self
    }

    pub fn on_click(mut self, run: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        let label: SharedString = self.label.clone();
        self.button = self.button.on_click(move |event, window, cx| {
            logs::action(format_args!("Button “{}”", english(&label)));
            run(event, window, cx);
        });
        self
    }
}

impl ButtonVariants for TextButton {
    fn with_variant(mut self, variant: ButtonVariant) -> Self {
        self.button = self.button.with_variant(variant);
        self
    }
}

impl TextButton {
    pub fn outline(mut self) -> Self {
        self.button = self.button.outline();
        self
    }
}

impl Disableable for TextButton {
    fn disabled(mut self, is_disabled: bool) -> Self {
        self.is_disabled = is_disabled;
        self.button = self.button.disabled(is_disabled);
        self
    }
}

impl RenderOnce for TextButton {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let name: SharedString = self.label.clone();
        let played: Option<(Cue, f32)> = motion::playing(&self.id, window);
        let place: gpui::Point<Pixels> = motion::nudge(played);
        let cover = || div().absolute().inset_0().overflow_hidden().rounded(CONTROL_RADIUS);
        let done: Option<Div> = played.filter(|(cue, _)| *cue == Cue::Done).map(|(_, part)| {
            // comes from below, waits to be seen, then leaves by the top
            let top: f32 = if part < 0.5 { (1. - part / 0.16).max(0.).powi(3) } else { -((part - 0.84) / 0.16).max(0.).powi(3) };
            let check: Div = div().flex().size_full().items_center().justify_center().rounded(CONTROL_RADIUS).bg(rgb(DONE));
            cover().child(check.relative().top(CONTROL_HEIGHT * top).child(icon("check", px(16.), rgb(ON_ACCENT))))
        });
        self.button
            .children(self.filled.map(|part| {
                cover().child(div().h_full().w(gpui::relative(part.clamp(0., 1.))).rounded(CONTROL_RADIUS).bg(rgba(FILLED)))
            }))
            .child(
                div()
                    .id("label")
                    // a reason to be greyed out is the tooltip of the button itself
                    .when(!self.is_disabled && tips::is_explained(&name), |label| {
                        label.tooltip(move |window, cx| tips::tip(name.clone(), window, cx))
                    })
                    .relative()
                    .left(place.x)
                    .top(place.y)
                    .flex()
                    .items_center()
                    // the space around the name is here, so that what covers the button covers all of it
                    .h(CONTROL_HEIGHT)
                    .px(px(12.))
                    .gap(px(6.))
                    .text_size(FONT_SIZE)
                    .children(self.glyph)
                    .child(self.label),
            )
            .child(motion::pressing(self.id, !self.is_disabled, window))
            .children(done)
    }
}

/// Text that does something, in a line too thin for a button.
pub fn text_link(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label: SharedString = label.into();
    div()
        .id(id)
        .occlude()
        .flex()
        .flex_none()
        .items_center()
        .px(px(4.))
        .rounded(px(4.))
        .cursor_pointer()
        .text_size(SMALL_FONT_SIZE)
        .text_color(rgb(LINK))
        .hover(|style| style.bg(rgba(LINK_HOVER)))
        .when(!label.is_empty(), |link| {
            link.child(label.clone()).on_click(move |_, _, _| logs::action(format_args!("Link “{}”", english(&label))))
        })
}

/// Borderless button opening a menu.
pub fn menu_button(id: impl Into<ElementId>, content: impl IntoElement) -> Button {
    Button::new(id).ghost().h(CONTROL_HEIGHT).min_w(CONTROL_HEIGHT).px(px(6.)).child(content)
}

/// Tooltip with the words of Git explained, for what has none of its own, as the buttons that open a menu.
pub fn explained(title: &'static str, content: impl IntoElement) -> ExplainedButton {
    ExplainedButton { title, content: content.into_any_element() }
}

#[derive(IntoElement)]
pub struct ExplainedButton {
    title: &'static str,
    content: AnyElement,
}

impl RenderOnce for ExplainedButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let title: &'static str = self.title;
        // it would be over the menu that a click opens
        let is_quiet: Entity<bool> = window.use_keyed_state(title, cx, |_, _| false);
        let (pressed, left): (Entity<bool>, Entity<bool>) = (is_quiet.clone(), is_quiet.clone());
        div()
            .id(title)
            .flex_none()
            .capture_any_mouse_down(move |_, _, cx| pressed.write(cx, true))
            .on_hover(move |is_hovered, _, cx| {
                if !is_hovered && *left.read(cx) {
                    left.write(cx, false);
                }
            })
            .when(!*is_quiet.read(cx), |button| button.tooltip(move |window, cx| tips::tip(title, window, cx)))
            .child(self.content)
    }
}

pub fn field(state: &Entity<InputState>) -> Input {
    Input::new(state).h(CONTROL_HEIGHT).text_size(FONT_SIZE)
}

pub fn search_field(state: &Entity<InputState>) -> Input {
    field(state).cleanable(true).prefix(icon("search", px(14.), rgb(TEXT_DIM)))
}

/// Its magnifying glass turns into a spinner for as long as something is being looked for.
pub fn running_search_field(state: &Entity<InputState>, is_running: bool, cx: &App) -> Input {
    // without animations, a spinner would look stuck
    if !is_running || cx.reduce_motion() { return search_field(state); }
    search_field(state).prefix(spinner(px(14.), rgb(LINK)))
}

/// A label of each color, one over the other.
pub fn ref_icons(colors: impl IntoIterator<Item = Color>) -> Div {
    let tags = colors.into_iter().enumerate().map(|(index, color)| {
        icon("tag", px(13.), rgb(color)).when(index > 0, |tag| tag.ml(px(-6.)))
    });
    div().flex().flex_none().children(tags)
}

/// Refs under one name.
pub fn ref_label(colors: impl IntoIterator<Item = Color>, name: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(ref_icons(colors))
        .child(div().max_w(px(200.)).truncate().child(name))
}

/// Text that the mouse selects, along with the others of the window, and that `Ctrl+C` copies.
pub fn selectable(id: impl Into<ElementId>, text: impl Into<SharedString>) -> SelectableText {
    SelectableText::new(id, text).in_paint_order()
}

/// Line over a content, which says something about the whole of it.
pub fn banner(glyph: &str, text: impl Into<SharedString>, color: Color, tint: Tint) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(CONTROL_HEIGHT)
        .px(px(12.))
        .gap(px(7.))
        .bg(rgba(tint))
        .text_size(SMALL_FONT_SIZE)
        .text_color(rgb(color))
        .child(icon(glyph, px(13.), rgb(color)))
        .child(text.into())
}

/// Size of a file, in the units of the Explorer.
pub fn weight(bytes: u64) -> String {
    match bytes {
        0..1_000 => text!("{bytes} B", bytes),
        1_000..1_000_000 => text!("{value} KB", value = decimal(bytes as f64 / 1e3, 1)),
        1_000_000..1_000_000_000 => text!("{value} MB", value = decimal(bytes as f64 / 1e6, 1)),
        _ => text!("{value} GB", value = decimal(bytes as f64 / 1e9, 1)),
    }
}

/// Copies a text and says so. `what` starts the sentence, "Path" for "Path copied".
pub fn copy(text: String, what: &str, window: &mut Window, cx: &mut App) {
    logs::action(format_args!("Copy “{}”", english(what)));
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    if let Some(asker) = Asker::last() {
        asker.answer(Cue::Done, cx);
    }
    notify(text!("{what} copied", what), false, window, cx);
}

/// Whether the mouse is over an area, which controls can wait for to show up.
#[derive(Clone, Copy, Debug, Default)]
pub struct Presence {
    is_inside: bool,
    left_at: Option<Instant>,
}

impl Presence {
    /// Element of the area while the mouse is in it. It fades out once the mouse has left.
    pub fn reveal<E: Styled + IntoElement>(&self, element: E, window: &Window) -> Option<AnyElement> {
        if self.is_inside { return Some(element.into_any_element()); }
        let share: f32 = self.left_at?.elapsed().div_duration_f32(FADE);
        if share >= 1. { return None; }
        window.request_animation_frame();
        Some(element.opacity(1. - share).into_any_element())
    }

    /// Invisible layer that follows the mouse over the element it is put in, whatever lies above.
    pub fn watch<T: 'static>(self, view: WeakEntity<T>, get: impl Fn(&mut T) -> &mut Self + 'static) -> impl IntoElement {
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let update = std::rc::Rc::new(move |is_inside: bool, cx: &mut App| {
                    if is_inside == self.is_inside { return; }
                    let _ = view.update(cx, |view, cx| {
                        let presence: &mut Self = get(view);
                        if presence.is_inside == is_inside { return; }
                        *presence = Self { is_inside, left_at: (!is_inside && !cx.reduce_motion()).then(Instant::now) };
                        cx.notify();
                    });
                });
                let exit = update.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        update(bounds.contains(&event.position), cx);
                    }
                });
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        exit(false, cx);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }
}

/// Goes once in the window: a click on the title bar closes the dialog on top, whatever it is, when it would otherwise start
/// moving the window. The next click moves it.
pub fn closes_dialogs_from_title_bar() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |_, (), window, _| {
            window.on_mouse_event(|event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || event.position.y >= TITLE_BAR_HEIGHT { return; }
                if appearance(cx).title_bar == TitleBarPress::MovesWindow || !window.has_active_dialog(cx) { return; }
                // closing it would cancel the clone
                if clone_dialog::is_cloning() { return; }
                cx.stop_propagation();
                window.close_dialog(cx);
            });
        },
    )
    .absolute()
}

/// Tells about the last session. The logs already know.
pub fn tell_crash(window: &mut Window, cx: &mut App) {
    show_notice(tr("MxGitViewer closed unexpectedly").into(), "circle-x", RED, true, window, cx);
}

/// Message at the corner of the window, with a cross as large as the one of dialogs.
pub fn notify(message: impl Into<SharedString>, is_error: bool, window: &mut Window, cx: &mut App) {
    let message: SharedString = message.into();
    logs::write(if is_error { Kind::Error } else { Kind::Info }, english(&message));
    // the engine only speaks English
    let message: SharedString = if is_error { tr_error(&message).into() } else { message };
    let (glyph, color): (&'static str, Color) = if is_error { ("circle-x", RED) } else { ("info", LINK) };
    show_notice(message, glyph, color, is_error, window, cx);
}

/// What a button does, for the ones that are drawn again and again.
pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// Tells what went wrong in plain words, with the way out of it. The answer of Git stays one click away.
pub fn explain(
    problem: &Problem,
    error: &SharedString,
    remedy: Option<(&'static str, Action)>,
    window: &mut Window,
    cx: &mut App,
) {
    logs::error(format_args!("{}\n{error}", problem.title()));
    let (title, advice): (&'static str, &'static str) = (tr(problem.title()), tr(problem.advice()));
    let files: Vec<String> = problem.files().iter().take(MAX_FILES).cloned().collect();
    let hidden: usize = problem.files().len() - files.len();
    let (error, is_open): (SharedString, Rc<Cell<bool>>) = (error.clone(), Rc::default());
    let content = move |cx: &mut Context<Notification>| {
        let toggled: Rc<Cell<bool>> = is_open.clone();
        let details = text_link("details", if is_open.get() { tr("Hide details") } else { tr("Details") })
            .on_click(cx.listener(move |_, _, _, cx| {
                toggled.set(!toggled.get());
                cx.notify();
            }));
        let action = remedy.clone().map(|(label, run)| {
            button("remedy", label).primary().on_click(cx.listener(move |notice: &mut Notification, _, window, cx| {
                notice.dismiss(window, cx);
                let run: Action = run.clone();
                window.defer(cx, move |window, cx| run(window, cx));
            }))
        });
        let list: Div = div()
            .flex()
            .flex_col()
            .font_family(MONO_FONT)
            .text_size(SMALL_FONT_SIZE)
            .children(files.iter().map(|file| div().truncate().child(file.clone())))
            .when(hidden > 0, |list| list.child(text!("and {hidden} more", hidden)));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
            .child(div().text_color(rgb(TEXT_DIM)).child(advice))
            .when(!files.is_empty(), |notice| notice.child(list))
            .when(is_open.get(), |notice| {
                notice.child(
                    div()
                        .id("answer")
                        .max_h(px(180.))
                        .overflow_y_scroll()
                        .p(px(8.))
                        .rounded(CONTROL_RADIUS)
                        .bg(rgb(ISLAND))
                        .font_family(MONO_FONT)
                        .text_size(SMALL_FONT_SIZE)
                        .line_height(px(17.))
                        .child(selectable("answer-text", error.clone())),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    // the text of the link is in line with the ones above
                    .when(action.is_none(), |actions| actions.ml(px(-4.)))
                    .children(action)
                    .child(details),
            )
            .into_any_element()
    };
    // only the last problem matters
    let notice: Notification = notice(content, "circle-x", RED, true).id::<Explained>();
    window.push_notification(notice, cx);
}

struct Explained;

/// Takes away the last problem, once something worked.
pub fn forget_problem(window: &mut Window, cx: &mut App) {
    window.remove_notification::<Explained>(cx);
}

/// Tells why something cannot be done. Nothing went wrong, so the message leaves by itself.
pub fn refuse(reason: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let reason: SharedString = reason.into();
    logs::warning(format_args!("Refused: {reason}"));
    show_notice(reason, "ban", RED, false, window, cx);
}

fn show_notice(message: SharedString, glyph: &'static str, color: Color, is_kept: bool, window: &mut Window, cx: &mut App) {
    let notice: Notification = notice(move |_| message.clone().into_any_element(), glyph, color, is_kept);
    window.push_notification(notice, cx);
}

fn notice(
    content: impl Fn(&mut Context<Notification>) -> AnyElement + 'static,
    glyph: &'static str,
    color: Color,
    is_kept: bool,
) -> Notification {
    // drawn as a whole here, so that a middle click closes it from anywhere
    Notification::new()
        .closable(false)
        .autohide(!is_kept)
        .p(px(0.))
        .content(move |_, _, cx| {
            div()
                .id("notice")
                .flex()
                .gap(px(12.))
                .py(px(8.))
                .pl(px(16.))
                .pr(px(8.))
                .on_aux_click(cx.listener(|notice, event: &ClickEvent, window, cx| {
                    if event.is_middle_click() {
                        notice.dismiss(window, cx);
                    }
                }))
                .child(div().py(px(8.)).child(icon(glyph, px(16.), rgb(color))))
                .child(div().flex_1().min_w_0().py(px(6.)).line_height(px(20.)).child(content(cx)))
                .child(
                    Button::new("close-notice")
                        .icon(IconName::Close)
                        .accessibility_label(tr("Close"))
                        .ghost()
                        .on_click(cx.listener(|notice, _, window, cx| notice.dismiss(window, cx))),
                )
                .into_any_element()
        })
}

/// Small cross at the end of a tab.
pub fn close_button(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .rounded(px(3.))
        .hover(|style| style.bg(rgb(CLOSE_HOVER)))
        .child(icon("x", px(13.), rgb(TEXT_DIM)))
}

/// What follows the mouse during a drag.
pub struct DraggedLabel(SharedString);

/// Background of a selected row. Rows that follow each other share one, rounded around all of them.
pub fn selected_row(row: Stateful<Div>, is_above_selected: bool, is_below_selected: bool) -> Stateful<Div> {
    row.bg(rgb(SELECTION))
        .when(is_above_selected, |row| row.rounded_t(px(0.)))
        .when(is_below_selected, |row| row.rounded_b(px(0.)))
}

pub fn dragged_label(text: impl Into<SharedString>) -> DraggedLabel {
    DraggedLabel(text.into())
}

impl Render for DraggedLabel {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(5.))
            .bg(rgb(RAISED))
            .border_1()
            .border_color(rgb(ACCENT))
            .text_size(FONT_SIZE)
            .text_color(rgb(TEXT))
            .child(self.0.clone())
    }
}

pub fn checkbox(id: impl Into<ElementId>, is_checked: bool, is_partial: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(15.))
        .rounded(px(3.))
        .border_1()
        .border_color(rgb(if is_checked { ACCENT } else { CHECK_BORDER }))
        .bg(rgb(if is_checked { ACCENT } else { RAISED }))
        .when(is_checked, |check| check.child(icon(if is_partial { "minus" } else { "check" }, px(11.), rgb(ON_ACCENT))))
}

/// Checkbox of a toolbar, with its name.
pub fn labelled_checkbox(id: &'static str, is_any: bool, is_all: bool, label: impl IntoElement) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(CONTROL_HEIGHT)
        .px(px(8.))
        .gap(px(8.))
        .rounded(CONTROL_RADIUS)
        .hover(|style| style.bg(rgb(CONTROL_HOVER)))
        .child(checkbox((id, 0_usize), is_any, !is_all))
        .child(label)
}

/// Same choice for every search of files, beside its field.
pub fn ignored_toggle(is_on: bool) -> Stateful<Div> {
    toggle_button("ignored-files", "eye-off", tr("Include ignored files"), is_on)
}

/// Title row of a panel.
pub fn panel_header(title: &'static str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(TOOLBAR_HEIGHT)
        .px(px(14.))
        .gap(px(6.))
        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
}

pub fn separator() -> Div {
    div().flex_none().w(px(1.)).h(px(16.)).mx(px(4.)).bg(rgb(CONTROL_BORDER))
}

pub fn toolbar() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(TOOLBAR_HEIGHT)
        .px(px(6.))
        .gap(px(4.))
        .border_b_1()
        .border_color(rgb(BORDER))
}

pub fn chevron(is_open: bool) -> Svg {
    icon(if is_open { "chevron-down" } else { "chevron-right" }, px(14.), rgb(TEXT_DIM))
}

pub fn empty_state(message: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .size_full()
        .items_center()
        .justify_center()
        .p(px(16.))
        .text_center()
        .text_color(rgb(TEXT_FAINT))
        .child(div().min_w_0().child(message.into()))
}

/// Icon of a file, or of a repository inside of this one.
pub fn path_icon(path: &str) -> AnyElement {
    if path.ends_with('/') { return icon("folder-git-2", px(14.), rgb(FOLDER)).into_any_element(); }
    file_icon(split_path(path).1)
}

pub fn change_icon(change: &FileChange) -> AnyElement {
    if change.submodule.is_some() { return icon("folder-git-2", px(14.), rgb(FOLDER)).into_any_element(); }
    path_icon(&change.path)
}

pub fn file_label(change: &FileChange, cx: &App) -> Div {
    div()
        .flex_none()
        .text_color(change_color(change.kind, cx))
        .when(change.kind == ChangeKind::Deleted, |label| label.line_through())
        .child(change.file_name().to_owned())
}

/// "Open in…" and "Copy…" submenus of files, given by their relative path. The first one is opened.
pub fn path_menus(
    menu: PopupMenu,
    model: &Entity<RepoModel>,
    paths: Vec<String>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let workdir: PathBuf = model.read(cx).workdir.clone();
    let files: Vec<PathBuf> = paths.iter().map(|path| native_path(&workdir, path)).collect();
    let Some(first) = files.first().cloned() else { return menu };
    let join = |lines: Vec<String>| lines.join("\n");
    let names: String =
        join(files.iter().filter_map(|file| Some(file.file_name()?.to_string_lossy().into_owned())).collect());
    let absolutes: String = join(files.iter().map(|file| file.to_string_lossy().into_owned()).collect());
    let has_relatives: bool = !paths.iter().any(|path| Path::new(path).is_absolute());
    let relatives: String = join(paths.iter().map(|path| path.trim_end_matches('/').to_owned()).collect());
    // only of what is there, one at a time
    let properties: Option<PopupMenuItem> = (paths.len() == 1).then(|| {
        let (model, path): (Entity<RepoModel>, String) = (model.clone(), paths[0].clone());
        PopupMenuItem::new(tr("Properties"))
            .on_choose(move |_, window, cx| PropertiesDialog::open(&model, &path, window, cx))
            .unless((!first.exists()).then_some(NOT_ON_DISK))
    });
    menu.submenu(tr("Open in…"), window, cx, move |menu, _, _| {
        let (shown, entered): (PathBuf, PathBuf) = (first.clone(), first.clone());
        menu.item(PopupMenuItem::new(tr("Explorer")).on_choose(move |_, _, _| open_in_explorer(&shown)))
            .item(PopupMenuItem::new(tr("Terminal")).on_choose(move |_, _, _| open_in_terminal(&entered)))
    })
    .submenu(tr("Copy…"), window, cx, move |menu, _, _| {
        let entry = |label: &'static str, text: &String| {
            let text: String = text.clone();
            PopupMenuItem::new(label).on_choose(move |_, window, cx| copy(text.clone(), label, window, cx))
        };
        menu.item(entry(tr("Name"), &names))
            .item(entry(tr("Absolute path"), &absolutes))
            .when(has_relatives, |menu| menu.item(entry(tr("Relative path"), &relatives)))
    })
    .when_some(properties, |menu, properties| menu.separator().item(properties))
}

/// Opens a terminal in a directory, or in the one of a file.
fn open_in_terminal(path: &Path) {
    // a deleted file can have lost its directory too
    let Some(directory) = path.ancestors().find(|path| path.is_dir()) else { return };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NEW_CONSOLE: u32 = 0x10;
        let is_open: bool =
            std::process::Command::new("wt.exe").args(["-d", "."]).current_dir(directory).spawn().is_ok();
        if !is_open {
            let mut shell: std::process::Command = std::process::Command::new("powershell.exe");
            let _ = shell.arg("-NoLogo").current_dir(directory).creation_flags(CREATE_NEW_CONSOLE).spawn();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("open").args(["-a", "Terminal"]).arg(directory).spawn();
    }
}

/// Shows what is in a folder, where the other one shows the folder itself.
pub fn open_folder(path: &Path) {
    let explorer: &str = if cfg!(windows) { "explorer.exe" } else { "open" };
    let _ = std::process::Command::new(explorer).arg(path).spawn().noted("Cannot open the folder");
}

/// Shows a file or a folder, selected in the one that has it.
pub fn open_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg("/select,").arg(path).spawn().noted("Cannot open the Explorer");
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
    }
}
