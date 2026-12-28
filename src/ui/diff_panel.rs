use super::highlight::{Highlighter, Spans, Syntax};
use super::model::{ModelEvent, RepoModel};
use super::theme::*;
use super::widgets::{empty_state, file_icon, icon_button, separator, toolbar};
use anyhow::Result;
use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, HighlightStyle, InteractiveElement as _, IntoElement, Pixels,
    ParentElement as _, Render, ScrollStrategy, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task, UniformListScrollHandle,
    Window, combine_highlights, div, prelude::FluentBuilder as _, px, rgb, uniform_list,
};
use gpui_component::scroll::Scrollbar;
use mx_git_viewer::git::diff::{self, DiffRow, DiffSource, FileDiff, Line, RowKind};
use mx_git_viewer::git::status::FileChange;
use std::ops::Range;
use std::sync::Arc;

const LINE_HEIGHT: Pixels = px(20.);

/// Advance of a character of the mono font at the interface size.
const CHARACTER_WIDTH: f32 = 7.8;

struct Loaded {
    diff: FileDiff,
    widest: usize,
    left: Vec<Spans>,
    right: Vec<Spans>,
}

pub struct DiffPanel {
    model: Entity<RepoModel>,
    pub change: FileChange,
    source: DiffSource,
    loaded: Option<Arc<Loaded>>,
    error: Option<String>,
    horizontal: Pixels,
    block: usize,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    task: Option<Task<()>>,
    _subscription: Subscription,
}

impl DiffPanel {
    pub fn new(model: Entity<RepoModel>, source: DiffSource, change: FileChange, cx: &mut Context<Self>) -> Self {
        let subscription: Subscription = cx.subscribe(&model, |this, _, event, cx| {
            if matches!(event, ModelEvent::StatusChanged) && this.source == DiffSource::Worktree {
                this.load(false, cx);
            }
        });
        let mut panel: Self = Self {
            model,
            change,
            source,
            loaded: None,
            error: None,
            horizontal: px(0.),
            block: 0,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            task: None,
            _subscription: subscription,
        };
        panel.load(true, cx);
        panel
    }

    pub fn show(&mut self, source: DiffSource, change: FileChange, cx: &mut Context<Self>) {
        if self.source == source && self.change == change { return; }
        self.source = source;
        self.change = change;
        self.horizontal = px(0.);
        self.load(true, cx);
    }

    fn load(&mut self, is_new_file: bool, cx: &mut Context<Self>) {
        let model: &RepoModel = self.model.read(cx);
        let workdir: std::path::PathBuf = model.workdir.clone();
        let has_head: bool = model.has_head();
        let source: DiffSource = self.source.clone();
        let change: FileChange = self.change.clone();
        let read: Task<Result<Loaded>> = cx.background_executor().spawn(async move {
            let diff: FileDiff = diff::read(&workdir, &source, &change, has_head)?;
            let syntax: Syntax = Syntax::of(&change.path);
            let side = |line: fn(&DiffRow) -> Option<&Line>| -> Vec<Spans> {
                let mut highlighter: Highlighter = Highlighter::new(syntax);
                diff.rows.iter().map(|row| line(row).map_or_else(Vec::new, |line| highlighter.line(&line.text))).collect()
            };
            let left: Vec<Spans> = side(|row| row.left.as_ref());
            let right: Vec<Spans> = side(|row| row.right.as_ref());
            let widest: usize = diff
                .rows
                .iter()
                .flat_map(|row| row.left.iter().chain(&row.right))
                .map(|line| line.text.chars().count())
                .max()
                .unwrap_or_default();
            Ok(Loaded { diff, widest, left, right })
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result: Result<Loaded> = read.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(loaded) => {
                        this.loaded = Some(Arc::new(loaded));
                        this.error = None;
                    }
                    Err(error) => {
                        this.loaded = None;
                        this.error = Some(format!("{error:#}"));
                    }
                }
                if is_new_file {
                    this.go_to_block(0, cx);
                }
                cx.notify();
            });
        }));
    }

    fn go_to_block(&mut self, block: usize, cx: &mut Context<Self>) {
        let Some(loaded) = &self.loaded else { return };
        let Some(&row) = loaded.diff.blocks.get(block) else { return };
        self.block = block;
        self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        cx.notify();
    }

    fn render_rows(&mut self, range: Range<usize>, _window: &mut Window, _cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(loaded) = self.loaded.clone() else { return Vec::new() };
        let horizontal: Pixels = self.horizontal;
        range
            .filter_map(|index| Some((index, loaded.diff.rows.get(index)?)))
            .map(|(index, row)| {
                let is_one_sided: bool = matches!(row.kind, RowKind::Added | RowKind::Removed);
                let (background, word): (Option<u32>, u32) = match row.kind {
                    RowKind::Context => (None, 0),
                    RowKind::Changed => (Some(DIFF_CHANGED), DIFF_CHANGED_WORD),
                    RowKind::Added => (Some(DIFF_ADDED), DIFF_ADDED_WORD),
                    RowKind::Removed => (Some(DIFF_REMOVED), DIFF_REMOVED_WORD),
                };
                let side = |line: &Option<Line>, spans: &Spans| {
                    let background: Option<u32> =
                        if line.is_none() && is_one_sided { Some(DIFF_EMPTY) } else { background };
                    half(line.as_ref(), spans, background, word, horizontal)
                };
                div()
                    .flex()
                    .w_full()
                    .h(LINE_HEIGHT)
                    .child(side(&row.left, &loaded.left[index]).border_r_1().border_color(rgb(BORDER)))
                    .child(side(&row.right, &loaded.right[index]))
                    .into_any_element()
            })
            .collect()
    }
}

fn half(line: Option<&Line>, spans: &Spans, background: Option<u32>, word: u32, horizontal: Pixels) -> gpui::Div {
    let number: String = line.map(|line| line.number.to_string()).unwrap_or_default();
    let text: Option<StyledText> = line.map(|line| {
        let emphasis = line.emphasis.clone().map(|range| {
            (range, HighlightStyle { background_color: Some(rgb(word).into()), ..HighlightStyle::default() })
        });
        StyledText::new(line.text.clone()).with_highlights(combine_highlights(spans.iter().cloned(), emphasis))
    });
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .when_some(background, |half, color| half.bg(rgb(color)))
        .child(
            div()
                .flex()
                .flex_none()
                .justify_end()
                .w(px(48.))
                .pr(px(10.))
                .text_color(rgb(0x5a5d63))
                .child(number),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .child(div().ml(-horizontal).whitespace_nowrap().line_height(LINE_HEIGHT).children(text)),
        )
}

impl Focusable for DiffPanel {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DiffPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let blocks: usize = self.loaded.as_ref().map_or(0, |loaded| loaded.diff.blocks.len());
        let count: usize = self.loaded.as_ref().map_or(0, |loaded| loaded.diff.rows.len());
        let notice: Option<String> = match (&self.error, &self.loaded) {
            (Some(error), _) => Some(error.clone()),
            (None, Some(loaded)) => loaded.diff.notice.map(str::to_owned),
            (None, None) => None,
        };
        let position: String = match blocks {
            0 => String::new(),
            1 => "1 change".to_owned(),
            _ => format!("Change {} of {blocks}", self.block + 1),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .track_focus(&self.focus)
            .child(
                toolbar()
                    .child(
                        icon_button("previous-change", "arrow-up", "Previous change", self.block > 0).on_click(cx.listener(
                            |this, _, _, cx| {
                                if this.block > 0 {
                                    this.go_to_block(this.block - 1, cx);
                                }
                            },
                        )),
                    )
                    .child(
                        icon_button("next-change", "arrow-down", "Next change", self.block + 1 < blocks)
                            .on_click(cx.listener(|this, _, _, cx| this.go_to_block(this.block + 1, cx))),
                    )
                    .child(separator())
                    .child(file_icon(&self.change))
                    .child(div().pl(px(4.)).truncate().text_color(change_color(self.change.kind)).child(self.change.path.clone()))
                    .child(div().flex_1())
                    .child(div().pr(px(8.)).text_color(rgb(TEXT_DIM)).child(position)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .font_family(MONO_FONT)
                    .text_size(FONT_SIZE)
                    .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                        let delta: gpui::Point<Pixels> = event.delta.pixel_delta(LINE_HEIGHT);
                        let amount: Pixels = if event.modifiers.shift && delta.x == px(0.) { delta.y } else { delta.x };
                        if amount != px(0.) {
                            let widest: usize = this.loaded.as_ref().map_or(0, |loaded| loaded.widest);
                            let limit: Pixels = px(widest.saturating_sub(20) as f32 * CHARACTER_WIDTH);
                            this.horizontal = (this.horizontal - amount).clamp(px(0.), limit);
                            cx.notify();
                        }
                    }))
                    .map(|body| match notice {
                        Some(notice) => body.child(empty_state(notice)),
                        None => body
                            .child(
                                uniform_list("diff-rows", count, cx.processor(Self::render_rows))
                                    .size_full()
                                    .track_scroll(&self.scroll),
                            )
                            .child(Scrollbar::vertical(&self.scroll)),
                    }),
            )
    }
}
