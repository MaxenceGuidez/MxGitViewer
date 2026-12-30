//! Offers to install Git, which nothing works without.

use super::theme::*;
use super::updates::Updates;
use super::widgets::{button, closes_from_title_bar, notify};
use gpui::{
    App, AppContext as _, Context, Entity, Global, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window, div, px, rgb,
};
use gpui_component::WindowExt as _;
use gpui_component::button::ButtonVariants as _;
use mx_git_viewer::language::tr;
use mx_git_viewer::text;
use mx_git_viewer::logs;

/// Versions of Git, for whatever finds out that it is missing.
pub struct GitVersions(pub Entity<Updates>);

impl Global for GitVersions {}

pub fn is_git_missing(cx: &App) -> bool {
    cx.global::<GitVersions>().0.read(cx).is_missing()
}

pub struct GitDialog {
    git: Entity<Updates>,
    _subscription: Subscription,
}

impl GitDialog {
    /// Does nothing over another dialog, which can be this one.
    pub fn open(window: &mut Window, cx: &mut App) {
        if window.has_active_dialog(cx) { return; }
        logs::info("Question “Git is not installed”");
        let git: Entity<Updates> = cx.global::<GitVersions>().0.clone();
        git.update(cx, Updates::reopen);
        let dialog: Entity<Self> = cx.new(|cx| {
            let subscription: Subscription = cx.observe_in(&git, window, |this: &mut Self, git, window, cx| {
                cx.notify();
                let Some(version) = git.read(cx).installed() else { return };
                // once: the page of the versions goes on without this dialog
                this._subscription = Subscription::new(|| {});
                window.close_dialog(cx);
                notify(text!("Git {version} is installed", version), false, window, cx);
            });
            Self { git, _subscription: subscription }
        });
        window.open_dialog(cx, move |view, _, _| {
            view.title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Git is not installed")))
                .w(px(460.))
                .bg(rgb(RAISED))
                .on_ok(|_, _, _| false)
                .child(dialog.clone())
        });
    }
}

impl Render for GitDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state: Option<SharedString> = self.git.read(cx).message();
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(14.))
            .occlude()
            .child(closes_from_title_bar())
            .child(div().text_color(rgb(TEXT_DIM)).child(tr(
                "MxGitViewer needs it for everything it does with your repositories. It is free, and its installer asks \
                 nothing that you cannot leave as it is.",
            )))
            .children(state.map(|state| div().child(state)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("later", tr("Later")).outline().on_click(|_, window, cx| window.close_dialog(cx)))
                    .children(self.git.update(cx, |git, cx| git.render_install(tr("Install Git"), window, cx)).map(|button| button.primary())),
            )
    }
}
