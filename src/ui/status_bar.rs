use super::layout::{GAP, is_simple};
use super::model::{ModelEvent, RepoModel, native_path};
use super::theme::*;
use super::tips::{tip, tip_with};
use super::viewer_panel::ViewerPanel;
use super::widgets::{icon, open_folder, open_in_explorer, spinner};
use gpui::{
    AnyElement, App, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, px, rgb,
};
use mx_git_viewer::language::{later, tr};
use mx_git_viewer::logs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What ends before this is not worth telling. A refresh and what the user runs are told at once.
const PATIENCE: Duration = Duration::from_millis(250);

/// Bottom of a repository: its name, the file on screen, and whatever is loading. The simple interface only has the latter,
/// over the corner of the panels.
pub struct StatusBar {
    model: Entity<RepoModel>,
    viewer: Entity<ViewerPanel>,
    is_loading: bool,
    patience: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl StatusBar {
    pub fn new(
        model: Entity<RepoModel>,
        viewer: Entity<ViewerPanel>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe(&model, |this, _, event, cx| {
                if matches!(event, ModelEvent::Activity) {
                    this.follow(cx);
                }
            }),
            cx.observe(&viewer, |this, _, cx| {
                this.follow(cx);
                cx.notify();
            }),
        ];
        let mut bar: Self = Self { model, viewer, is_loading: false, patience: None, _subscriptions: subscriptions };
        bar.follow(cx);
        bar
    }

    fn activity(&self, cx: &App) -> Option<SharedString> {
        let model: &RepoModel = self.model.read(cx);
        let is_opening: bool = self.viewer.read(cx).is_loading(cx);
        let is_blaming: bool = self.viewer.read(cx).is_blaming(cx);
        model
            .busy
            .clone()
            .or_else(|| model.is_refreshing().then(|| model.activity()).flatten())
            .or_else(|| is_opening.then(|| later("Opening the file…").into()))
            .or_else(|| is_blaming.then(|| later("Reading the blame…").into()))
            .or_else(|| model.activity())
            .map(|label| tr(&label).to_owned().into())
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.activity(cx).is_none() {
            self.patience = None;
            if self.is_loading {
                self.is_loading = false;
                cx.notify();
            }
        } else if self.is_loading || self.model.read(cx).busy.is_some() || self.model.read(cx).is_refreshing() {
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

    /// The repository, then the path of the file on screen. A file from somewhere else only has its own path.
    fn render_path(&self, cx: &App) -> Div {
        let path: String = self.viewer.read(cx).path(cx).unwrap_or_default();
        let is_outside: bool = Path::new(&path).is_absolute();
        let root: Option<Stateful<Div>> = (!is_outside).then(|| self.render_repository(cx));
        let last: usize = path.trim_end_matches('/').rfind('/').map_or(0, |end| end + 1);
        let steps = path.split_inclusive('/').scan(0, |end, name| {
            let start: usize = *end;
            *end += name.len();
            Some((start, &path[..*end], name.trim_end_matches('/')))
        });
        let steps = steps.filter(|(_, _, name)| !name.is_empty()).map(|(start, place, name)| {
            let step: Stateful<Div> = step(start + 1, name.to_owned().into()).when(start == last, |step| step.text_color(rgb(TEXT)));
            let place: String = place.to_owned();
            if is_outside {
                return step.tooltip(|window, cx| tip(tr("Open in Explorer"), window, cx)).on_click(move |_, _, _| {
                    logs::action(format_args!("Open in the Explorer {place}"));
                    let native: PathBuf = native_path(Path::new(""), &place);
                    // a drive needs its slash
                    if place.ends_with('/') { open_folder(&native.join("")) } else { open_in_explorer(&native) }
                });
            }
            let model: Entity<RepoModel> = self.model.clone();
            step.tooltip(|window, cx| tip(tr("Show in the files"), window, cx)).on_click(move |_, _, cx| {
                logs::action(format_args!("Show in the files {place}"));
                model.update(cx, |_, cx| cx.emit(ModelEvent::Locate(place.clone())));
            })
        });
        let steps: Vec<AnyElement> = root.into_iter().chain(steps).enumerate().map(|(index, step)| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .when(index > 0, |place| place.child(icon("chevron-right", px(12.), rgb(TEXT_FAINT))))
                .child(step)
                .into_any_element()
        }).collect();
        div().flex().flex_1().min_w_0().overflow_hidden().items_center().children(steps)
    }

    fn render_repository(&self, cx: &App) -> Stateful<Div> {
        let model: &RepoModel = self.model.read(cx);
        let workdir: PathBuf = model.workdir.clone();
        let shown: String = workdir.display().to_string();
        step(0, model.name.clone())
            .when(self.viewer.read(cx).path(cx).is_none(), |step| step.text_color(rgb(TEXT)))
            .tooltip(move |window, cx| tip_with(tr("Open in Explorer"), Some(shown.clone()), window, cx))
            .on_click(move |_, _, _| {
                logs::action(format_args!("Open the folder {}", workdir.display()));
                open_folder(&workdir);
            })
    }
}

/// Part of a path that can be clicked. Its place in the path is its identity.
fn step(place: usize, name: SharedString) -> Stateful<Div> {
    div()
        .id(place)
        .flex()
        .flex_none()
        .items_center()
        .h(px(18.))
        .px(px(4.))
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(CONTROL_HOVER)).text_color(rgb(TEXT)))
        .child(name)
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
                // still, it would look stuck
                .when(!cx.reduce_motion(), |label| label.child(spinner(px(12.), rgb(LINK))))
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
            // names have some room around them
            .pl(px(8.))
            .pr(px(12.))
            .gap(px(16.))
            .text_size(SMALL_FONT_SIZE)
            .text_color(rgb(TEXT_DIM))
            .child(self.render_path(cx))
            .children(activity)
    }
}
