//! Window that looks for a text in every file of the repository. It keeps its words from one time to the next.

use super::details_panel::count_label;
use super::layout::{appearance, update_appearance};
use super::model::{Document, ModelEvent, RepoModel};
use super::search_bar::{Criteria, criteria_toggles};
use super::theme::*;
use super::widgets::{empty_state, hinted, icon, ignored_toggle, path_icon, running_search_field};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, HighlightStyle, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription,
    Task, UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::WindowExt as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::Scrollbar;
use mx_git_viewer::filesystem::search::{self, FoundFile, Listing};
use mx_git_viewer::git::status::split_path;
use mx_git_viewer::language::{counted, later, tr, tr_error};
use mx_git_viewer::logs;
use mx_git_viewer::text;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Leaves the time to write a word.
const PAUSE: Duration = Duration::from_millis(150);
/// A longer selection is not something to look for.
const MAX_WORDS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    File(usize),
    Line { file: usize, line: usize },
}

pub struct TextSearch {
    model: Entity<RepoModel>,
    words: Entity<InputState>,
    criteria: Criteria,
    /// In the order of their paths.
    files: Vec<FoundFile>,
    rows: Vec<Row>,
    /// Path and number of the line that Enter opens.
    selected: Option<(String, usize)>,
    /// There are more than what is listed.
    is_cut: bool,
    is_searching: bool,
    /// What is listed was found by the search before the one that is running.
    is_old: bool,
    /// Read once for as long as the window is open.
    listing: Arc<Listing>,
    error: Option<SharedString>,
    scroll: UniformListScrollHandle,
    /// Tells the search that is running that nobody waits for it.
    stop: Arc<AtomicBool>,
    task: Option<Task<()>>,
    _subscription: Subscription,
}

impl TextSearch {
    pub fn new(model: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let words: Entity<InputState> = cx.new(|cx| hinted(later("Text to look for"), window, cx));
        let subscription: Subscription = cx.subscribe(&words, |this, words, event, cx| {
            if matches!(event, InputEvent::Change) {
                let words: String = words.read(cx).value().to_string();
                this.change(|criteria| criteria.words = words, cx);
            }
        });
        Self {
            model,
            words,
            criteria: Criteria::default(),
            files: Vec::new(),
            rows: Vec::new(),
            selected: None,
            is_cut: false,
            is_searching: false,
            is_old: false,
            listing: Arc::default(),
            error: None,
            scroll: UniformListScrollHandle::new(),
            stop: Arc::default(),
            task: None,
            _subscription: subscription,
        }
    }

    /// `words` are the ones that are selected somewhere.
    pub fn open(search: &Entity<Self>, words: Option<String>, window: &mut Window, cx: &mut App) {
        logs::info(format_args!("Search in every file"));
        let view: Entity<Self> = search.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let (accepted, closed): (Entity<Self>, Entity<Self>) = (view.clone(), view.clone());
            dialog
                .title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Search in every file")))
                .w(px(820.))
                .margin_top(px(70.))
                .bg(rgb(RAISED))
                .on_ok(move |_, window, cx| {
                    accepted.update(cx, |search, cx| search.open_selected(window, cx));
                    false
                })
                .on_close(move |_, _, cx| closed.update(cx, |search, cx| search.end(cx)))
                .child(view.clone())
        });
        let words: Option<String> =
            words.filter(|words| !words.trim().is_empty() && !words.contains('\n') && words.len() <= MAX_WORDS);
        search.update(cx, |search, cx| {
            search.words.update(cx, |input, cx| {
                if let Some(words) = &words {
                    input.set_value(words.clone(), window, cx);
                }
                input.focus(window, cx);
                let end: usize = input.value().len();
                input.set_selected_range(0..end, cx);
            });
            if let Some(words) = words {
                search.criteria.words = words;
            }
            // files changed since the last time
            search.start(cx);
        });
    }

    fn change(&mut self, change: impl FnOnce(&mut Criteria), cx: &mut Context<Self>) {
        let old: Criteria = self.criteria.clone();
        change(&mut self.criteria);
        if self.criteria != old {
            self.start(cx);
        }
    }

    fn clear(&mut self) {
        (self.files, self.rows, self.is_cut) = Default::default();
    }

    /// Stops what is running, and forgets what was found: it can be large.
    fn end(&mut self, cx: &mut Context<Self>) {
        self.listing = Arc::default();
        self.stop(cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.stop.store(true, Ordering::Relaxed);
        self.task = None;
        self.is_searching = false;
        self.clear();
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::default();
        self.error = None;
        let Criteria { words, has_case, is_whole_word, is_pattern } = &self.criteria;
        let pattern = match words.is_empty() {
            true => None,
            false => match search::pattern(words, *has_case, *is_whole_word, *is_pattern) {
                Ok(pattern) => Some(pattern),
                Err(_) => {
                    self.error = Some(tr("Not a valid expression").into());
                    None
                }
            },
        };
        let Some(pattern) = pattern else {
            self.stop(cx);
            return;
        };
        (self.is_searching, self.is_old) = (true, true);
        cx.notify();
        let has_ignored: bool = appearance(cx).searches_ignored;
        let (workdir, stop): (PathBuf, Arc<AtomicBool>) = (self.model.read(cx).workdir.clone(), self.stop.clone());
        let listing: Arc<Listing> = self.listing.clone();
        let (sender, mut found) = mpsc::unbounded::<FoundFile>();
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let search: Task<anyhow::Result<bool>> = cx.background_executor().spawn(async move {
                search::search(&workdir, &listing, &pattern, has_ignored, &stop, |file| drop(sender.unbounded_send(file)))
            });
            let mut is_first: bool = true;
            while let Some(file) = found.next().await {
                let mut files: Vec<FoundFile> = vec![file];
                while let Ok(file) = found.try_recv() {
                    files.push(file);
                }
                // what was there stays until something takes its place, so that nothing blinks
                let is_new: bool = std::mem::take(&mut is_first);
                if this.update(cx, |this, cx| this.add(files, is_new, cx)).is_err() { return; }
            }
            let result: anyhow::Result<bool> = search.await;
            let _ = this.update(cx, |this, cx| {
                this.is_searching = false;
                if is_first {
                    this.add(Vec::new(), true, cx);
                }
                match result {
                    Ok(is_cut) => this.is_cut = is_cut,
                    Err(error) => this.error = Some(tr_error(&format!("{error:#}")).into()),
                }
                cx.notify();
            });
        }));
    }

    fn add(&mut self, files: Vec<FoundFile>, is_first: bool, cx: &mut Context<Self>) {
        if is_first {
            self.clear();
            self.is_old = false;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        self.files.extend(files);
        self.files.sort_by(|left, right| left.path.split('/').cmp(right.path.split('/')));
        self.rows = (0..self.files.len())
            .flat_map(|file| {
                let lines = (0..self.files[file].lines.len()).map(move |line| Row::Line { file, line });
                std::iter::once(Row::File(file)).chain(lines)
            })
            .collect();
        if self.selected_row().is_none() {
            self.selected = None;
        }
        cx.notify();
    }

    /// Path and number of the line of a row, none for the name of a file.
    fn place(&self, row: usize) -> Option<(&str, usize)> {
        let Row::Line { file, line } = *self.rows.get(row)? else { return None };
        let file: &FoundFile = &self.files[file];
        Some((&file.path, file.lines[line].number))
    }

    fn selected_row(&self) -> Option<usize> {
        let (path, number): (&str, usize) = self.selected.as_ref().map(|(path, number)| (path.as_str(), *number))?;
        (0..self.rows.len()).find(|&row| self.place(row) == Some((path, number)))
    }

    /// Goes to another line from the keyboard, which stays in the field.
    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let is_back: bool = match event.keystroke.key.as_str() {
            "up" => true,
            "down" => false,
            _ => return,
        };
        cx.stop_propagation();
        let current: Option<usize> = self.selected_row();
        let is_line = |row: &usize| self.place(*row).is_some();
        let next: Option<usize> = match (current, is_back) {
            (Some(current), true) => (0..current).rev().find(is_line),
            (Some(current), false) => (current + 1..self.rows.len()).find(is_line),
            (None, _) => (0..self.rows.len()).find(is_line),
        };
        let Some(row) = next else { return };
        self.selected = self.place(row).map(|(path, number)| (path.to_owned(), number));
        self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row: Option<usize> = self.selected_row().or_else(|| (0..self.rows.len()).find(|&row| self.place(row).is_some()));
        if let Some(row) = row {
            self.open_row(row, window, cx);
        }
    }

    fn open_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let place: Option<(String, usize)> = match self.rows.get(row) {
            Some(Row::File(file)) => Some((self.files[*file].path.clone(), 0)),
            _ => self.place(row).map(|(path, number)| (path.to_owned(), number)),
        };
        let Some((path, number)) = place else { return };
        logs::action(format_args!("Open {path} at line {} from the search", number + 1));
        self.selected = Some((path.clone(), number));
        window.close_dialog(cx);
        self.end(cx);
        self.model.update(cx, |_, cx| cx.emit(ModelEvent::OpenAt(Document::File { path }, number)));
    }

    fn render_rows(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let selected: Option<usize> = self.selected_row();
        range.filter_map(|index| Some(self.render_row(index, *self.rows.get(index)?, selected == Some(index), cx))).collect()
    }

    fn render_row(&self, index: usize, row: Row, is_selected: bool, cx: &mut Context<Self>) -> AnyElement {
        let base = div()
            .id(index)
            .flex()
            .items_center()
            .h(TREE_ROW_HEIGHT)
            .w_full()
            .px(px(8.))
            .gap(px(8.))
            .rounded(px(5.))
            .when(is_selected, |row| row.bg(rgb(SELECTION)))
            .when(!is_selected, |row| row.hover(|style| style.bg(rgb(CONTROL_HOVER))))
            .on_click(cx.listener(move |this, _, window, cx| this.open_row(index, window, cx)));
        match row {
            Row::File(file) => {
                let file: &FoundFile = &self.files[file];
                let (directory, name): (&str, &str) = split_path(&file.path);
                base.child(path_icon(&file.path))
                    .child(div().flex_none().font_weight(gpui::FontWeight::SEMIBOLD).child(name.to_owned()))
                    .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_FAINT)).child(directory.to_owned()))
                    .child(div().flex_none().text_color(rgb(TEXT_FAINT)).child(file.lines.len().to_string()))
                    .into_any_element()
            }
            Row::Line { file, line } => {
                let line: &search::FoundLine = &self.files[file].lines[line];
                let style: HighlightStyle = HighlightStyle {
                    background_color: Some(rgb(DIFF_CHANGED_WORD).into()),
                    ..HighlightStyle::default()
                };
                let styles: Vec<(Range<usize>, HighlightStyle)> =
                    line.ranges.iter().map(|range| (range.clone(), style)).collect();
                base.font_family(MONO_FONT)
                    .text_size(SMALL_FONT_SIZE)
                    .child(div().flex_none().w(px(46.)).text_right().text_color(rgb(TEXT_FAINT)).child((line.number + 1).to_string()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(StyledText::new(line.text.clone()).with_highlights(styles)),
                    )
                    .into_any_element()
            }
        }
    }

    fn summary(&self) -> String {
        let count: usize = self.rows.len() - self.files.len();
        if self.is_searching && (self.is_old || count == 0) { return tr("Searching…").into(); }
        if count == 0 { return String::new(); }
        let lines: String = counted(count, "1 line", "{count} lines");
        let files: String = count_label(self.files.len());
        match self.is_cut {
            _ if self.is_searching => text!("Searching… {lines} in {files} so far", lines, files),
            true => text!("{lines} in {files}, and there are more", lines, files),
            false => text!("{lines} in {files}", lines, files),
        }
    }
}

impl Render for TextSearch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_ignored: bool = appearance(cx).searches_ignored;
        let count: usize = self.rows.len();
        let is_done: bool = !self.is_searching && count > 0;
        let notice: Option<SharedString> = match &self.error {
            Some(error) => Some(error.clone()),
            None if count > 0 => None,
            None if self.is_searching => Some(tr("Searching…").into()),
            None if self.criteria.words.is_empty() => Some(tr("Write what to look for").into()),
            None => Some(tr("No results").into()),
        };
        let view: Entity<Self> = cx.entity();
        let toggles: Div = criteria_toggles(&self.criteria, false, move |change, cx| {
            view.update(cx, |search, cx| search.change(change, cx));
        });
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(12.))
            .occlude()
            .capture_key_down(cx.listener(Self::on_key))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().min_w_0().child(running_search_field(&self.words, self.is_searching, cx).suffix(toggles)))
                    .child(ignored_toggle(has_ignored).on_click(cx.listener(move |this, _, _, cx| {
                        update_appearance(cx, |appearance| appearance.searches_ignored = !has_ignored);
                        this.start(cx);
                    }))),
            )
            .child(
                div()
                    .relative()
                    .h(px(460.))
                    .p(px(4.))
                    .rounded(CONTROL_RADIUS)
                    .border_1()
                    .border_color(rgb(CONTROL_BORDER))
                    .bg(rgb(ISLAND))
                    .map(|list| match notice {
                        Some(notice) => list.child(empty_state(notice)),
                        None => list
                            .child(
                                uniform_list("found-lines", count, cx.processor(Self::render_rows))
                                    .size_full()
                                    .track_scroll(&self.scroll),
                            )
                            .child(Scrollbar::vertical(&self.scroll)),
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    // the same height with and without a text
                    .h(px(20.))
                    .pl(px(8.))
                    .gap(px(7.))
                    .text_color(rgb(TEXT_DIM))
                    .when(is_done, |line| line.child(icon("check", px(14.), rgb(GREEN))))
                    .child(self.summary()),
            )
    }
}
