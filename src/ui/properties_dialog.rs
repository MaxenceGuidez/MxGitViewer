use super::file_icons::file_icon;
use super::layout::update_layout;
use super::model::{RepoModel, native_path};
use super::theme::*;
use super::time;
use super::widgets::{button, copy, icon, icon_button, weight};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::WindowExt as _;
use mx_git_viewer::filesystem::properties::{self, Content, Properties, Total};
use mx_git_viewer::filesystem::shell;
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::files::{self, LastCommit};
use mx_git_viewer::git::status::{ChangeKind, FileChange};
use mx_git_viewer::language::{Language, fill_in, tr, tr_error};
use mx_git_viewer::text;
use mx_git_viewer::settings::Panel;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// What Git knows, read apart since it takes longer.
struct Tracking {
    is_ignored: bool,
    last: Option<LastCommit>,
}

/// Shows what there is to know about a file or a folder.
pub struct PropertiesDialog {
    model: Entity<RepoModel>,
    /// Ends with a slash for a folder, and is empty for the one of the repository.
    path: String,
    place: PathBuf,
    properties: Option<Result<Properties, String>>,
    /// Content of a folder, and whether all of it was seen.
    total: Option<(Total, bool)>,
    tracking: Option<Tracking>,
    _reads: Vec<Task<()>>,
}

impl PropertiesDialog {
    pub fn open(model: &Entity<RepoModel>, path: &str, window: &mut Window, cx: &mut App) {
        let dialog: Entity<Self> = cx.new(|cx| Self::new(model.clone(), path.to_owned(), cx));
        window.open_dialog(cx, move |view, _, _| {
            view.title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Properties")))
                .w(px(520.))
                .bg(rgb(RAISED))
                .child(dialog.clone())
        });
    }

    fn new(model: Entity<RepoModel>, path: String, cx: &mut Context<Self>) -> Self {
        let state: &RepoModel = model.read(cx);
        let place: PathBuf = native_path(&state.workdir, &path);
        let is_tracked: bool = state.is_repository() && !Path::new(&path).is_absolute();
        let workdir: PathBuf = state.workdir.clone();
        let read_place: PathBuf = place.clone();
        let (sender, mut totals) = mpsc::unbounded();
        let read = cx.background_executor().spawn(async move {
            let properties: Result<Properties, String> =
                Properties::read(&read_place).map_err(|error| tr_error(&format!("{error:#}")));
            (properties, read_place)
        });
        let read: Task<()> = cx.spawn(async move |this, cx| {
            let (properties, place): (Result<Properties, String>, PathBuf) = read.await;
            let is_folder: bool = matches!(&properties, Ok(Properties { content: Content::Folder, .. }));
            let is_shown: bool = this
                .update(cx, |this, cx| {
                    this.properties = Some(properties);
                    cx.notify();
                })
                .is_ok();
            if !is_folder || !is_shown { return; }
            // closing the dialog drops the receiver, which stops it
            cx.background_executor()
                .spawn(async move {
                    let total: Total = properties::add_up(&place, |total| sender.unbounded_send((total, false)).is_ok());
                    let _ = sender.unbounded_send((total, true));
                })
                .detach();
            while let Some(total) = totals.next().await {
                let update = this.update(cx, |this, cx| {
                    this.total = Some(total);
                    cx.notify();
                });
                if update.is_err() { return; }
            }
        });
        let tracked: String = path.clone();
        let track: Option<Task<()>> = is_tracked.then(|| {
            let read = cx.background_executor().spawn(async move {
                Tracking {
                    is_ignored: files::is_ignored(&workdir, &tracked),
                    last: files::read_last_commit(&workdir, &tracked).ok().flatten(),
                }
            });
            cx.spawn(async move |this, cx| {
                let tracking: Tracking = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.tracking = Some(tracking);
                    cx.notify();
                });
            })
        });
        let reads: Vec<Task<()>> = [read].into_iter().chain(track).collect();
        Self { model, path, place, properties: None, total: None, tracking: None, _reads: reads }
    }

    fn kind(&self, properties: &Properties) -> String {
        if let Some(target) = &properties.target { return text!("Link to {value}", value = target.display()); }
        if properties.content == Content::Folder { return tr("Folder").into(); }
        let name: &str = self.path.rsplit('/').next().unwrap_or_default();
        let extension: Option<&str> = name.rsplit_once('.').map(|(_, extension)| extension).filter(|end| !end.is_empty());
        match (extension, &properties.content) {
            (Some(extension), _) => text!("{value} file", value = extension.to_uppercase()),
            (None, Content::Text(..)) => tr("Text file").into(),
            _ => tr("File").into(),
        }
    }

    fn render_disk(&self, properties: &Properties) -> Vec<Div> {
        let mut rows: Vec<Div> = vec![row(tr("Type"), self.kind(properties))];
        match (&properties.content, self.total) {
            (Content::Folder, None) => rows.push(row(tr("Size"), tr("Adding up…"))),
            (Content::Folder, Some((total, is_whole))) => {
                let more: &str = if is_whole { "" } else { "…" };
                rows.push(row(tr("Size"), format!("{}{more}", size_of(total.size))));
                let content: String =
                    format!("{}, {}{more}", many(total.files, "1 file", "{count} files"), many(total.folders, "1 folder", "{count} folders"));
                rows.push(row(tr("Contains"), content));
            }
            _ => rows.push(row(tr("Size"), size_of(properties.size))),
        }
        match &properties.content {
            Content::Text(format, lines) => rows.push(row(tr("Text"), format!("{}, {}", format.to_string().replace("mixed line endings", tr("mixed line endings")), many(*lines, "1 line", "{count} lines")))),
            Content::Image(width, height) => rows.push(row(tr("Image"), text!("{width} × {height} pixels", width, height))),
            _ => {}
        }
        let times = [(tr("Created"), properties.created), (tr("Modified"), properties.modified)];
        rows.extend(times.into_iter().filter_map(|(label, time)| Some(row(label, date_of(time?)?))));
        let attributes: Vec<&str> = [(properties.is_read_only, tr("Read-only")), (properties.is_hidden, tr("Hidden"))]
            .into_iter()
            .filter_map(|(is_on, label)| is_on.then_some(label))
            .collect();
        if !attributes.is_empty() {
            rows.push(row(tr("Attributes"), attributes.join(", ")));
        }
        rows
    }

    /// State of the path, with its color.
    fn state(&self, tracking: &Tracking, cx: &App) -> (String, gpui::Rgba) {
        let model: &RepoModel = self.model.read(cx);
        if tracking.is_ignored { return (tr("Ignored").into(), rgb(IGNORED)); }
        if self.path.is_empty() || self.path.ends_with('/') {
            let changes = model.status.changes.iter().filter(|change| change.path.starts_with(&self.path));
            let color: gpui::Rgba = change_color(ChangeKind::Modified, cx);
            return match changes.count() {
                0 => (tr("Unchanged").into(), rgb(TEXT)),
                count => (many(count, "1 file changed", "{count} files changed"), color),
            };
        }
        let change: Option<&FileChange> = model.change_of(&self.path);
        let label: &str = match change.map(|change| change.kind) {
            None => tr("Unchanged"),
            Some(ChangeKind::Added) => tr("Added"),
            Some(ChangeKind::Modified) => tr("Modified"),
            Some(ChangeKind::Deleted) => tr("Deleted"),
            Some(ChangeKind::Untracked) => tr("Not versioned"),
            Some(ChangeKind::Conflicted) => tr("In conflict"),
            Some(ChangeKind::Renamed) => tr("Renamed"),
        };
        (label.into(), change.map_or(rgb(TEXT), |change| change_color(change.kind, cx)))
    }

    fn render_git(&self, tracking: &Tracking, cx: &mut Context<Self>) -> Vec<Div> {
        let (state, color): (String, gpui::Rgba) = self.state(tracking, cx);
        let mut rows: Vec<Div> = vec![row(tr("Git"), state).text_color(color)];
        if let Some(LastCommit { id, subject, author, time }) = tracking.last.clone() {
            rows.push(row_of(
                tr("Last commit"),
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("last-commit")
                            .text_color(rgb(LINK))
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .child(subject)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.show(id, cx);
                                window.close_dialog(cx);
                            })),
                    )
                    .child(div().text_color(rgb(TEXT_DIM)).child(text!("{author}, {value}", author, value = time::at(time)))),
            ));
        }
        rows
    }

    fn show(&self, id: ObjectId, cx: &mut Context<Self>) {
        update_layout(cx, |layout| layout.set_open(Panel::History, true));
        self.model.update(cx, |model, cx| model.reveal(id, cx));
    }
}

fn row(label: &'static str, value: impl Into<SharedString>) -> Div {
    row_of(label, div().child(value.into()))
}

fn row_of(label: &'static str, content: impl IntoElement) -> Div {
    div()
        .flex()
        .child(div().flex_none().w(px(100.)).text_color(rgb(TEXT_DIM)).child(label))
        .child(div().flex_1().min_w_0().child(content))
}

/// Same as `counted`, with digits by groups of three.
fn many(count: usize, one: &'static str, many: &'static str) -> String {
    if count == 1 { tr(one).to_owned() } else { fill_in(tr(many), &[("count", grouped(count as u64))]) }
}

/// Digits by groups of three.
fn grouped(number: u64) -> String {
    let digits: String = number.to_string();
    let mut grouped: String = String::with_capacity(digits.len() * 4 / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            // a comma would be the decimal one there
            grouped.push(if Language::current() == Language::French { '\u{a0}' } else { ',' });
        }
        grouped.push(digit);
    }
    grouped
}

fn size_of(bytes: u64) -> String {
    if bytes < 1_000 { return many(bytes as usize, "1 byte", "{count} bytes"); }
    format!("{} ({})", weight(bytes), many(bytes as usize, "1 byte", "{count} bytes"))
}

fn date_of(time: SystemTime) -> Option<String> {
    let seconds: u64 = time.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(time::at(seconds as i64))
}

impl Render for PropertiesDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name: String = self.place.file_name().unwrap_or(self.place.as_os_str()).to_string_lossy().into_owned();
        let is_folder: bool = self.path.is_empty() || self.path.ends_with('/');
        let glyph: AnyElement = match is_folder {
            true => icon("folder", px(18.), rgb(FOLDER)).into_any_element(),
            false => file_icon(&name),
        };
        let location: String = self.place.parent().unwrap_or(&self.place).to_string_lossy().into_owned();
        let (whole, shown): (String, PathBuf) = (self.place.to_string_lossy().into_owned(), self.place.clone());
        let rows: Vec<Div> = match &self.properties {
            Some(Ok(properties)) => self.render_disk(properties),
            Some(Err(error)) => vec![div().text_color(rgb(TEXT_DIM)).child(error.clone())],
            None => Vec::new(),
        };
        let tracking: Option<Vec<Div>> = self.tracking.as_ref().map(|tracking| self.render_git(tracking, cx));
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(9.))
            .occlude()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pb(px(4.))
                    .child(glyph)
                    .child(div().flex_1().min_w_0().truncate().font_weight(gpui::FontWeight::SEMIBOLD).child(name)),
            )
            .child(row_of(
                tr("Location"),
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        // the end of a path tells the most
                        div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis_start().child(location),
                    )
                    .child(icon_button("copy-place", "copy", tr("Copy the absolute path"), true).on_click(
                        move |_, window, cx| copy(whole.clone(), tr("Absolute path"), window, cx),
                    )),
            ))
            .children(rows)
            .when_some(tracking, |view, rows| {
                view.child(div().h(px(1.)).my(px(3.)).bg(rgb(CONTROL_BORDER))).children(rows)
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .pt(px(6.))
                    .child(
                        button("windows-properties", tr("Windows properties"))
                            .outline()
                            .on_click(move |_, _, _| shell::show_properties(&shown)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_digits() {
        assert_eq!([0, 999, 1_000, 1_234_567].map(grouped), ["0", "999", "1,000", "1,234,567"]);
    }
}
