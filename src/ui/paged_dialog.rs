//! Dialog made of pages: their names on the left under a search field, the one on screen on the right.

use super::theme::*;
use super::widgets::{closes_from_title_bar, icon, search_field};
use gpui::{
    AnyElement, App, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::WindowExt as _;
use gpui_component::input::InputState;
use mx_git_viewer::language::{english, tr};
use mx_git_viewer::logs;

/// `title` stays in English here: the dialog translates it each time, since the language can change while it is open.
pub fn open<View: Render>(title: &'static str, view: Entity<View>, window: &mut Window, cx: &mut App) {
    logs::action(format_args!("Open “{}”", title));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr(title)))
            .w(px(980.))
            .margin_top(px(70.))
            .bg(rgb(RAISED))
            // enter belongs to the search field
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

/// Name of a page in the list.
pub fn entry(name: &'static str, glyph: &str, is_shown: bool) -> Stateful<Div> {
    div()
        .id(name)
        .on_click(move |_, _, _| logs::action(format_args!("Page “{}”", english(name))))
        .flex()
        .flex_none()
        .items_center()
        .h(CONTROL_HEIGHT)
        .px(px(10.))
        .gap(px(8.))
        .rounded(CONTROL_RADIUS)
        .when(is_shown, |row| row.bg(rgb(SELECTION)))
        .when(!is_shown, |row| row.hover(|style| style.bg(rgb(CONTROL_HOVER))))
        .child(icon(glyph, px(15.), rgb(TEXT_DIM)))
        .child(div().flex_1().child(name))
}

pub fn render(search: &Entity<InputState>, entries: Vec<AnyElement>, page: AnyElement) -> impl IntoElement + use<> {
    div()
        .flex()
        .h(px(560.))
        .pt(px(6.))
        .gap(px(16.))
        .occlude()
        .child(closes_from_title_bar())
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(190.))
                .gap(px(4.))
                .child(div().pb(px(6.)).child(search_field(search)))
                .children(entries),
        )
        .child(div().flex_none().w(px(1.)).h_full().bg(rgb(CONTROL_BORDER)))
        .child(div().flex_1().min_w_0().h_full().child(page))
}
