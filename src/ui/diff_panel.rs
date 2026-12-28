use super::highlight::{Highlighter, Spans, Syntax};
use super::image_view::{self, Picture, Pictures};
use super::inclusion::Inclusion;
use super::layout::is_simple;
use super::markdown_view::{Pages, Source, is_markdown};
use super::model::{Document, ModelEvent, RepoModel};
use super::theme::*;
use super::widgets::{checkbox, empty_state, icon, icon_button, separator, toolbar};
use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, HighlightStyle, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, ScrollStrategy, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription,
    Task, UniformListScrollHandle, Window, combine_highlights, div, prelude::FluentBuilder as _, px, rgb, uniform_list,
};
use gpui_component::scroll::Scrollbar;
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::contents::{self, Version};
use mx_git_viewer::git::diff::{self, DiffRow, DiffSource, FileDiff, Line, RowKey, RowKind};
use mx_git_viewer::git::status::{ChangeKind, FileChange};
use mx_git_viewer::images;
use std::ops::Range;
use std::sync::Arc;

const LINE_HEIGHT: Pixels = px(20.);

/// Advance of a character of the mono font at the interface size.
const CHARACTER_WIDTH: f32 = 7.8;

/// Empty rows that let the last line leave the bottom of the panel.
const END_GAP_ROWS: usize = 5;

struct Loaded {
    diff: FileDiff,
    /// Changed rows, in order.
    keys: Vec<RowKey>,
    widest: usize,
    left: Vec<Spans>,
    right: Vec<Spans>,
}

/// What a document is read as.
enum Content {
    Text(Loaded),
    Images(Pictures),
    Pages([Option<Source>; 2]),
}

/// Tab of the viewer: a side-by-side diff, or a file of the working tree.
pub struct DiffPanel {
    model: Entity<RepoModel>,
    pub document: Document,
    loaded: Option<Arc<Loaded>>,
    /// In place of `loaded` for images.
    pictures: Option<Pictures>,
    /// In place of `loaded` for formatted texts.
    pages: Option<Pages>,
    /// Shows the text that a vector image or a formatted page is made of.
    is_source: bool,
    error: Option<String>,
    horizontal: Pixels,
    block: usize,
    /// Last row toggled, where a shift click starts from.
    anchor: Option<usize>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    task: Option<Task<()>>,
    is_visible: bool,
    /// The working tree changed while the tab was hidden.
    is_stale: bool,
    _subscriptions: Vec<Subscription>,
}

impl DiffPanel {
    pub fn new(model: Entity<RepoModel>, document: Document, cx: &mut Context<Self>) -> Self {
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe(&model, |this, _, event, cx| {
                if matches!(event, ModelEvent::StatusChanged) {
                    this.follow_worktree(cx);
                }
            }),
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.on_release(|this, cx| {
                if let Some(pictures) = this.pictures.take() {
                    image_view::release(&pictures, None, cx);
                }
                if let Some(pages) = this.pages.take() {
                    pages.release(cx);
                }
            }),
        ];
        // changes are easier to tell from the source
        let is_source: bool = is_markdown(document.path()) && matches!(document, Document::Diff { .. });
        let mut panel: Self = Self {
            model,
            document,
            loaded: None,
            pictures: None,
            pages: None,
            is_source,
            error: None,
            horizontal: px(0.),
            block: 0,
            anchor: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            task: None,
            is_visible: true,
            is_stale: false,
            _subscriptions: subscriptions,
        };
        panel.load(true, cx);
        panel
    }

    pub fn set_visible(&mut self, is_visible: bool, cx: &mut Context<Self>) {
        self.is_visible = is_visible;
        if is_visible && self.is_stale {
            self.follow_worktree(cx);
        }
    }

    fn follow_worktree(&mut self, cx: &mut Context<Self>) {
        self.is_stale = !self.is_visible;
        if self.is_stale { return; }
        match &mut self.document {
            Document::Diff { source: DiffSource::Worktree, change } => {
                *change = self.model.read(cx).change_of(&change.path).cloned().unwrap_or_else(|| FileChange {
                    // committed or rolled back
                    path: change.path.clone(),
                    old_path: None,
                    kind: ChangeKind::Modified,
                });
            }
            Document::Diff { .. } => return,
            Document::File { .. } => {}
        }
        self.load(false, cx);
    }

    fn load(&mut self, is_new_file: bool, cx: &mut Context<Self>) {
        let model: &RepoModel = self.model.read(cx);
        let workdir: std::path::PathBuf = model.workdir.clone();
        let has_head: bool = model.has_head();
        let document: Document = self.document.clone();
        let known: Vec<Arc<Picture>> = self.pictures.iter().flat_map(Pictures::all).cloned().collect();
        let is_image: bool = images::is_image(document.path()) && !self.is_source;
        let is_page: bool = is_markdown(document.path()) && !self.is_source;
        let svg: gpui::SvgRenderer = cx.svg_renderer();
        let read: Task<Result<Content>> = cx.background_executor().spawn(async move {
            if is_image { return read_images(&workdir, &document, &known, &svg).map(Content::Images); }
            if is_page { return read_pages(&workdir, &document).map(Content::Pages); }
            read(&workdir, &document, has_head).map(Content::Text)
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result: Result<Content> = read.await;
            let _ = this.update(cx, |this, cx| {
                let old: Option<Pictures> = this.pictures.take();
                let mut old_pages: Option<Pages> = this.pages.take();
                this.loaded = None;
                this.error = None;
                match result {
                    Ok(Content::Text(loaded)) => {
                        this.loaded = Some(Arc::new(loaded));
                        this.drop_missing_rows(cx);
                    }
                    Ok(Content::Images(pictures)) => this.pictures = Some(pictures),
                    Ok(Content::Pages(sources)) => {
                        this.pages = Some(match old_pages.take() {
                            Some(mut pages) => {
                                pages.update(sources, cx);
                                pages
                            }
                            None => {
                                let is_change: bool = matches!(this.document, Document::Diff { .. });
                                Pages::new(this.model.clone(), this.document.path().to_owned(), sources, is_change, cx)
                            }
                        });
                    }
                    Err(error) => this.error = Some(format!("{error:#}")),
                }
                if let Some(old) = old {
                    image_view::release(&old, this.pictures.as_ref(), cx);
                }
                if let Some(old) = old_pages {
                    old.release(cx);
                }
                if is_new_file {
                    this.block = 0;
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    this.go_to_block(0, cx);
                }
                cx.notify();
            });
        }));
    }

    pub fn is_loading(&self) -> bool {
        self.loaded.is_none() && self.pictures.is_none() && self.pages.is_none() && self.error.is_none()
    }

    /// Changed file whose rows can be picked for the next commit.
    fn divisible(&self) -> Option<(&FileChange, &Arc<Loaded>)> {
        let Document::Diff { source: DiffSource::Worktree, change } = &self.document else { return None };
        self.loaded.as_ref().filter(|loaded| loaded.diff.is_divisible).map(|loaded| (change, loaded))
    }

    /// Same as `divisible`, for what is on screen: the simple interface commits whole files.
    fn pickable(&self, cx: &App) -> Option<(&FileChange, &Arc<Loaded>)> {
        self.divisible().filter(|_| !is_simple(cx))
    }

    /// Rows edited since they were picked are not part of the commit anymore.
    fn drop_missing_rows(&mut self, cx: &mut Context<Self>) {
        let Some((change, loaded)) = self.divisible() else { return };
        let path: String = change.path.clone();
        let loaded: Arc<Loaded> = loaded.clone();
        self.model.update(cx, |model, cx| {
            let inclusion: &Inclusion = model.inclusion(&path);
            if !matches!(inclusion, Inclusion::Rows(_)) { return; }
            let valid: Inclusion = inclusion.with_rows(&loaded.keys, &[], true);
            if valid != *inclusion {
                model.include([path], &valid, cx);
            }
        });
    }

    fn include_rows(&mut self, rows: Range<usize>, is_included: bool, cx: &mut Context<Self>) {
        let Some((change, loaded)) = self.divisible() else { return };
        let path: String = change.path.clone();
        let keys: Vec<RowKey> =
            loaded.diff.rows.get(rows).unwrap_or_default().iter().filter_map(|row| row.key).collect();
        let loaded: Arc<Loaded> = loaded.clone();
        self.model.update(cx, |model, cx| {
            let inclusion: Inclusion = model.inclusion(&path).with_rows(&loaded.keys, &keys, is_included);
            model.include([path], &inclusion, cx);
        });
    }

    fn go_to_block(&mut self, block: usize, cx: &mut Context<Self>) {
        let Some(loaded) = &self.loaded else { return };
        let Some(rows) = loaded.diff.blocks.get(block) else { return };
        self.block = block;
        self.scroll.scroll_to_item(rows.start, ScrollStrategy::Center);
        cx.notify();
    }

    fn render_rows(&mut self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(loaded) = self.loaded.clone() else { return Vec::new() };
        let horizontal: Pixels = self.horizontal;
        let is_file: bool = matches!(self.document, Document::File { .. });
        let inclusion: Option<Inclusion> =
            self.pickable(cx).map(|(change, _)| self.model.read(cx).inclusion(&change.path).clone());
        range
            .filter_map(|index| Some((index, loaded.diff.rows.get(index)?)))
            .map(|(index, row)| {
                let line: Div = div().flex().w_full().h(LINE_HEIGHT);
                if is_file {
                    return line.child(half(row.right.as_ref(), &loaded.right[index], None, 0, horizontal)).into_any_element();
                }
                let is_one_sided: bool = matches!(row.kind, RowKind::Added | RowKind::Removed);
                let (background, word): (Option<u32>, u32) = match row.kind {
                    RowKind::Context => (None, 0),
                    RowKind::Changed => (Some(DIFF_CHANGED), DIFF_CHANGED_WORD),
                    RowKind::Added => (Some(DIFF_ADDED), DIFF_ADDED_WORD),
                    RowKind::Removed => (Some(DIFF_REMOVED), DIFF_REMOVED_WORD),
                };
                let is_left_out: bool = match (&inclusion, &row.key) {
                    (Some(inclusion), Some(key)) => !inclusion.contains(key),
                    _ => false,
                };
                let side = |line: &Option<Line>, spans: &Spans| {
                    let background: Option<u32> =
                        if line.is_none() && is_one_sided { Some(DIFF_EMPTY) } else { background };
                    half(line.as_ref(), spans, background, word, horizontal).when(is_left_out, |half| half.opacity(0.5))
                };
                line.child(side(&row.left, &loaded.left[index]))
                    .child(match &inclusion {
                        Some(inclusion) => self.render_picker(index, row, inclusion, &loaded, cx),
                        None => div().flex_none().w(px(1.)).h_full().bg(rgb(BORDER)).into_any_element(),
                    })
                    .child(side(&row.right, &loaded.right[index]))
                    .into_any_element()
            })
            .collect()
    }

    /// Middle column: a box for the block on its first row, then a box per line.
    fn render_picker(
        &self,
        index: usize,
        row: &DiffRow,
        inclusion: &Inclusion,
        loaded: &Loaded,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let column: Div = div()
            .flex()
            .flex_none()
            .items_center()
            .w(px(46.))
            .h_full()
            .px(px(6.))
            .gap(px(5.))
            .border_x_1()
            .border_color(rgb(BORDER));
        let Some(key) = &row.key else { return column.into_any_element() };
        let is_included: bool = inclusion.contains(key);
        let blocks: &[Range<usize>] = &loaded.diff.blocks;
        let block: Option<Range<usize>> = blocks
            .binary_search_by_key(&index, |block| block.start)
            .ok()
            .map(|position| blocks[position].clone())
            .filter(|block| block.len() > 1);
        let block_box: AnyElement = match block {
            Some(block) => {
                let mut rows = loaded.diff.rows[block.clone()].iter().filter_map(|row| row.key.as_ref());
                let is_all: bool = rows.clone().all(|key| inclusion.contains(key));
                let is_any: bool = rows.any(|key| inclusion.contains(key));
                checkbox(("block", index), is_any, !is_all)
                    .on_click(cx.listener(move |this, _, _, cx| this.include_rows(block.clone(), !is_all, cx)))
                    .into_any_element()
            }
            None => div().flex_none().size(px(15.)).into_any_element(),
        };
        column
            .child(block_box)
            .child(checkbox(("line", index), is_included, false).size(px(13.)).on_click(cx.listener(
                move |this, event: &ClickEvent, _, cx| {
                    let anchor: usize = this.anchor.filter(|_| event.modifiers().shift).unwrap_or(index);
                    this.anchor = Some(index);
                    this.include_rows(anchor.min(index)..anchor.max(index) + 1, !is_included, cx);
                },
            )))
            .into_any_element()
    }

    /// End of the bar of tabs: how to see the document another way.
    pub fn render_views(&self, cx: &mut Context<Self>) -> Div {
        let model: &RepoModel = self.model.read(cx);
        let change: Option<FileChange> = match &self.document {
            Document::Diff { change, .. } => Some(change.clone()),
            Document::File { path } => model.change_of(path).cloned(),
        };
        let is_file: bool = matches!(self.document, Document::File { .. });
        let is_worktree: bool = matches!(&self.document, Document::Diff { source: DiffSource::Worktree, .. });
        let other: Option<(&str, &str, Document)> = match &change {
            Some(change) if is_file => {
                let diff: Document = Document::Diff { source: DiffSource::Worktree, change: change.clone() };
                Some(("diff-arrows", "Show diff", diff))
            }
            Some(change) if is_worktree && change.kind != ChangeKind::Deleted => {
                Some(("file-text", "Show file", Document::File { path: change.path.clone() }))
            }
            _ => None,
        };
        let is_source: bool = self.is_source;
        let is_page: bool = is_markdown(self.document.path());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .when(is_page || images::is_vector(self.document.path()), |bar| {
                let (glyph, tooltip): (&str, &str) = match is_source {
                    false => ("code-xml", "Show source"),
                    true if is_page => ("book-open-text", "Show formatted"),
                    true => ("image", "Show image"),
                };
                bar.child(icon_button("source", glyph, tooltip.to_owned(), true).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.is_source = !is_source;
                        this.load(true, cx);
                    },
                )))
            })
            .when(!is_simple(cx), |bar| {
                bar.child(icon("lock", px(13.), rgb(TEXT_DIM)))
                    .child(div().flex_none().pr(px(8.)).text_color(rgb(TEXT_DIM)).child("Read-only"))
            })
            .when_some(other, |bar, (glyph, tooltip, document)| {
                bar.child(icon_button("other-view", glyph, tooltip.to_owned(), true).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let document: Document = document.clone();
                        this.model.update(cx, |_, cx| cx.emit(ModelEvent::Open(document)));
                    },
                )))
            })
    }

    /// Bar of a diff, under the tabs.
    fn render_tools(&self, cx: &mut Context<Self>) -> Div {
        let blocks: usize = self.loaded.as_ref().map_or(0, |loaded| loaded.diff.blocks.len());
        let position: String = match blocks {
            0 => String::new(),
            1 => "1 change".to_owned(),
            _ => format!("Change {} of {blocks}", self.block + 1),
        };
        let model: &RepoModel = self.model.read(cx);
        let picked: Option<(usize, usize)> = self.pickable(cx).map(|(change, loaded)| {
            let inclusion: &Inclusion = model.inclusion(&change.path);
            (loaded.keys.iter().filter(|key| inclusion.contains(key)).count(), loaded.keys.len())
        });
        toolbar()
            .overflow_hidden()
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
            .when_some(picked, |bar, (included, count)| {
                let is_all: bool = included == count;
                let label: String = match included {
                    0 => "Not in the commit".into(),
                    _ if is_all => "In the commit".into(),
                    _ => format!("{included} of {count} lines in the commit"),
                };
                bar.child(separator()).child(
                    div()
                        .id("pick-file")
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(CONTROL_HEIGHT)
                        .px(px(8.))
                        .gap(px(8.))
                        .rounded(CONTROL_RADIUS)
                        .hover(|style| style.bg(rgb(CONTROL_HOVER)))
                        .child(checkbox("pick-file-box", included > 0, !is_all))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let rows: usize = this.loaded.as_ref().map_or(0, |loaded| loaded.diff.rows.len());
                            this.include_rows(0..rows, !is_all, cx);
                        })),
                )
            })
            .child(div().flex_1())
            .child(div().flex_none().pr(px(8.)).text_color(rgb(TEXT_DIM)).child(position))
    }
}

fn read_images(
    workdir: &std::path::Path,
    document: &Document,
    known: &[Arc<Picture>],
    svg: &gpui::SvgRenderer,
) -> Result<Pictures> {
    let (versions, is_change): ([Option<Version>; 2], bool) = match document {
        Document::Diff { source, change } => (contents::versions(workdir, source, change)?, true),
        Document::File { path } => {
            let version: Version = Version::on_disk(workdir, path).context("This file is not there anymore")?;
            ([None, Some(version)], false)
        }
    };
    Ok(Pictures::read(workdir, document.path(), versions, is_change, known, svg))
}

fn read_pages(workdir: &std::path::Path, document: &Document) -> Result<[Option<Source>; 2]> {
    let (versions, commits) = match document {
        Document::Diff { source, change } => {
            (contents::versions(workdir, source, change)?, contents::commits(workdir, source)?)
        }
        Document::File { path } => {
            let version: Version = Version::on_disk(workdir, path).context("This file is not there anymore")?;
            ([None, Some(version)], [None, None])
        }
    };
    let [before, after] = versions;
    let read = |version: Option<Version>, commit: Option<ObjectId>| {
        version.map(|version| Source::read(workdir, &version, commit)).transpose()
    };
    Ok([read(before, commits[0])?, read(after, commits[1])?])
}

fn read(workdir: &std::path::Path, document: &Document, has_head: bool) -> Result<Loaded> {
    let diff: FileDiff = match document {
        Document::Diff { source, change } => diff::read(workdir, source, change, has_head)?,
        Document::File { path } => diff::read_file(workdir, path)?,
    };
    let syntax: Syntax = Syntax::of(document.path());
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
    let keys: Vec<RowKey> = diff.rows.iter().filter_map(|row| row.key).collect();
    Ok(Loaded { diff, keys, widest, left, right })
}

fn half(line: Option<&Line>, spans: &Spans, background: Option<u32>, word: u32, horizontal: Pixels) -> Div {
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
        if let Some(pictures) = &self.pictures {
            return div().size_full().track_focus(&self.focus).child(pictures.render());
        }
        if let Some(pages) = &self.pages {
            let set_width = |this: &mut Self, width: Pixels| {
                if let Some(pages) = &mut this.pages {
                    pages.set_width(width);
                }
            };
            return div().size_full().track_focus(&self.focus).child(pages.render(set_width, cx));
        }
        let count: usize = self.loaded.as_ref().map_or(0, |loaded| loaded.diff.rows.len());
        let notice: Option<String> = match (&self.error, &self.loaded) {
            (Some(error), _) => Some(error.clone()),
            (None, Some(loaded)) => loaded.diff.notice.map(str::to_owned),
            (None, None) => None,
        };
        let tools: Option<Div> = matches!(self.document, Document::Diff { .. }).then(|| self.render_tools(cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .track_focus(&self.focus)
            .children(tools)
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
                                uniform_list("diff-rows", count + END_GAP_ROWS, cx.processor(Self::render_rows))
                                    .size_full()
                                    .track_scroll(&self.scroll),
                            )
                            .child(Scrollbar::vertical(&self.scroll)),
                    }),
            )
    }
}
