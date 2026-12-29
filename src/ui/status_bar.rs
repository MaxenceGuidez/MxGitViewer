use super::files_panel::FilesPanel;
use super::layout::{GAP, is_simple};
use super::model::{ModelEvent, RepoModel};
use super::theme::*;
use super::viewer_panel::ViewerPanel;
use super::widgets::icon;
use gpui::{
    AnyElement, App, Context, Div, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, Window,
    div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::Sizable as _;
use gpui_component::spinner::Spinner;
use std::path::Path;
use std::time::Duration;

/// What ends before this is not worth telling.
const PATIENCE: Duration = Duration::from_millis(250);

/// Bottom of a repository: the file on screen, and whatever is loading. The simple interface only has the latter,
/// over the corner of the panels.
pub struct StatusBar {
    model: Entity<RepoModel>,
    files: Entity<FilesPanel>,
    viewer: Entity<ViewerPanel>,
    is_loading: bool,
    patience: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl StatusBar {
    pub fn new(
        model: Entity<RepoModel>,
        files: Entity<FilesPanel>,
        viewer: Entity<ViewerPanel>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe(&model, |this, _, event, cx| {
                if matches!(event, ModelEvent::Activity) {
                    this.follow(cx);
                }
            }),
            cx.observe(&files, |this, _, cx| this.follow(cx)),
            cx.observe(&viewer, |this, _, cx| {
                this.follow(cx);
                cx.notify();
            }),
        ];
        let mut bar: Self = Self { model, files, viewer, is_loading: false, patience: None, _subscriptions: subscriptions };
        bar.follow(cx);
        bar
    }

    fn activity(&self, cx: &App) -> Option<SharedString> {
        let model: &RepoModel = self.model.read(cx);
        let is_opening: bool = self.viewer.read(cx).is_loading(cx);
        let is_blaming: bool = self.viewer.read(cx).is_blaming(cx);
        let is_listing: bool = self.files.read(cx).is_loading();
        model
            .busy
            .clone()
            .or_else(|| is_opening.then(|| "Opening the file…".into()))
            .or_else(|| is_blaming.then(|| "Reading the blame…".into()))
            .or_else(|| model.activity())
            .or_else(|| is_listing.then(|| "Reading files…".into()))
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.activity(cx).is_none() {
            self.patience = None;
            if self.is_loading {
                self.is_loading = false;
                cx.notify();
            }
        } else if self.is_loading || self.model.read(cx).busy.is_some() {
            self.is_loading = true;
            cx.notify();
        } else if self.patience.is_none() {
            self.patience = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PATIENCE).await;
                let _ = this.update(cx, |this, cx| {
                    this.patience = None;
                    this.is_loading = this.activity(cx).is_some();
                    cx.notify();
                });
            }));
        }
    }

    /// Path of the file on screen, from the root of the repository if it is there.
    fn render_path(&self, cx: &App) -> Option<AnyElement> {
        let path: String = self.viewer.read(cx).path(cx)?;
        let is_outside: bool = Path::new(&path).is_absolute();
        let root: Option<String> = (!is_outside).then(|| self.model.read(cx).name.to_string());
        let parts: Vec<String> = root.into_iter().chain(path.split('/').map(str::to_owned)).collect();
        let last: usize = parts.len() - 1;
        Some(
            div()
                .flex()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .gap(px(3.))
                .children(parts.into_iter().enumerate().map(|(index, part)| {
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(3.))
                        .when(index > 0, |step| step.child(icon("chevron-right", px(12.), rgb(TEXT_FAINT))))
                        .when(index == last, |step| step.text_color(rgb(TEXT)))
                        .child(part)
                }))
                .into_any_element(),
        )
    }
}

impl Render for StatusBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let activity: Option<SharedString> = self.is_loading.then(|| self.activity(cx)).flatten();
        let activity: Option<Div> = activity.map(|label| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .text_size(SMALL_FONT_SIZE)
                .text_color(rgb(LINK))
                .child(Spinner::new().with_size(px(12.)).color(rgb(LINK).into()))
                .child(label)
        });
        if is_simple(cx) {
            return div().absolute().right(px(GAP + 8.)).bottom(px(GAP + 8.)).children(activity.map(|activity| {
                activity
                    .h(CONTROL_HEIGHT)
                    .px(px(10.))
                    .rounded(CONTROL_RADIUS)
                    .border_1()
                    .border_color(rgb(CONTROL_BORDER))
                    .bg(rgb(RAISED))
            }));
        }
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(STATUS_BAR_HEIGHT)
            .w_full()
            .px(px(12.))
            .gap(px(16.))
            .text_size(SMALL_FONT_SIZE)
            .text_color(rgb(TEXT_DIM))
            .child(div().flex().flex_1().min_w_0().children(self.render_path(cx)))
            .children(activity)
    }
}
