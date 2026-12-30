//! First question of the application: which language and which interface to start with.

use super::layout::update_appearance;
use super::settings_dialog::{choice, hint, language_menu, promise};
use super::theme::*;
use super::widgets::{button, closes_from_title_bar};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window,
    div, px, rgb,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{Disableable as _, WindowExt as _};
use mx_git_viewer::language::tr;
use mx_git_viewer::logs;
use mx_git_viewer::settings::Interface;

type Done = dyn FnOnce(&mut Window, &mut App);

pub struct WelcomeDialog {
    /// Nothing is chosen for the user, who would not read otherwise.
    interface: Option<Interface>,
    /// Taken by the first way out.
    on_done: Option<Box<Done>>,
}

impl WelcomeDialog {
    /// Every way out calls `on_done`.
    pub fn open(window: &mut Window, cx: &mut App, on_done: impl FnOnce(&mut Window, &mut App) + 'static) {
        logs::info("Question “Welcome to MxGitViewer”");
        let dialog: Entity<Self> = cx.new(|_| Self { interface: None, on_done: Some(Box::new(on_done)) });
        window.open_dialog(cx, move |view, _, _| {
            let closed: Entity<Self> = dialog.clone();
            // drawn again with the window, once the language is another one
            view.title(div().text_size(px(16.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Welcome to MxGitViewer")))
                .w(px(546.))
                .bg(rgb(RAISED))
                .on_ok(|_, _, _| false)
                .on_close(move |_, window, cx| closed.update(cx, |dialog, cx| dialog.finish(window, cx)))
                .child(dialog.clone())
        });
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(on_done) = self.on_done.take() else { return };
        // once the dialog is gone, since another one can come next
        window.defer(cx, on_done);
    }

    fn pick(&mut self, interface: Interface, cx: &mut Context<Self>) {
        self.interface = Some(interface);
        cx.notify();
        // shown behind the dialog at once
        update_appearance(cx, |appearance| appearance.interface = interface);
    }
}

impl Render for WelcomeDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = |label: &'static str, interface: Interface| {
            let view: Entity<Self> = cx.entity();
            choice(label, self.interface == Some(interface), move |cx| view.update(cx, |this, cx| this.pick(interface, cx)))
                .child(hint(promise(interface)))
        };
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(14.))
            .occlude()
            .child(closes_from_title_bar())
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Language")))
            .child(div().flex().child(language_menu()))
            .child(div().pt(px(6.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Which interface do you want?")))
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .child(card(tr("Simple"), Interface::Simple))
                    .child(card(tr("Complete"), Interface::Complete)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(14.))
                    .child(div().text_color(rgb(TEXT_DIM)).child(tr("You can change this at any time in the settings.")))
                    .child(
                        button("start", tr("Start"))
                            .primary()
                            .disabled(self.interface.is_none())
                            .on_click(cx.listener(|this, _, window, cx| {
                                window.close_dialog(cx);
                                this.finish(window, cx);
                            })),
                    ),
            )
    }
}
