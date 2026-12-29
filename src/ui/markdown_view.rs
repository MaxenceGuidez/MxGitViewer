use super::highlight::{Highlighter, Spans, Syntax};
use super::image_view;
use super::model::{Document, ModelEvent, RepoModel};
use super::search_bar::Criteria;
use super::theme::*;
use super::widgets::empty_state;
use anyhow::{Context as _, Result, ensure};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, ImageCacheError, ImageSource, InteractiveElement as _,
    IntoElement, ListOffset, ParentElement as _, Pixels, RenderImage, ScrollEvent, SharedString, SharedUri, StyleRefinement, Styled as _,
    Subscription, WeakEntity, Window, canvas, div, px, rgb,
};
use gpui_base::input::{Rope, SearchMatcher};
use gpui_base::text::{
    CaretAffinity, CodeBlock, MarkdownExtensions, MarkdownNode, RangeHighlight, RenderedText, markdown_ast::Node,
};
use gpui_base::{TextView, TextViewState, TextViewStyle};
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::contents::{self, Version};
use mx_git_viewer::git::line_changes::{self, LineChange};
use rustc_hash::FxHashMap;
use std::cell::Cell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

const MAX_SIZE: usize = 2 * 1024 * 1024;
const PAGE_FONT_SIZE: Pixels = px(15.);
/// Longer lines are hard to follow.
const PAGE_WIDTH: Pixels = px(860.);
const MIN_MARGIN: Pixels = px(28.);
/// Matches that are colored on each side of the current one: a page can have thousands.
const COLORED_MATCHES: usize = 1000;

/// Same room under the last line as in the source.
const END_GAP: Pixels = px(100.);
/// Stands for that room in the text, since the page has no margin that scrolls along.
const END_MARK: &str = "<mx-end>";

type Picture = Result<Arc<RenderImage>, ImageCacheError>;
/// Pictures of a page by address, empty while they are read.
type Pictures = Arc<Mutex<FxHashMap<SharedUri, Option<Picture>>>>;

pub fn is_markdown(path: &str) -> bool {
    let extension: Option<String> = path.rsplit_once('.').map(|(_, extension)| extension.to_lowercase());
    matches!(extension.as_deref(), Some("md" | "markdown" | "mdown" | "mkd"))
}

/// One version of a file, before it is laid out.
pub struct Source {
    text: String,
    /// Commit it comes from, unless it is in the working tree.
    commit: Option<ObjectId>,
}

impl Source {
    pub fn read(workdir: &Path, version: &Version, commit: Option<ObjectId>) -> Result<Self> {
        let content: Vec<u8> = version.read(workdir)?;
        ensure!(content.len() <= MAX_SIZE, "This file is too large to be formatted. Its source can still be read.");
        // pages count their places without the other half of these endings
        Ok(Self { text: String::from_utf8_lossy(&content).replace("\r\n", "\n"), commit })
    }
}

impl Source {
    /// Text of the working tree that is being edited. None when it is too large.
    pub fn edited(text: String) -> Option<Self> {
        (text.len() <= MAX_SIZE).then_some(Self { text, commit: None })
    }
}

/// Places of two versions of a text that go together.
pub struct Twins {
    texts: [String; 2],
    /// Where the lines of both start.
    starts: [Vec<usize>; 2],
    changes: Vec<LineChange>,
}

impl Twins {
    /// None unless there are two versions.
    pub fn read(sources: &[Option<Source>; 2]) -> Option<Self> {
        let [Some(before), Some(after)] = sources else { return None };
        Some(Self::new(before.text.clone(), after.text.clone()))
    }

    fn new(before: String, after: String) -> Self {
        let changes: Vec<LineChange> = line_changes::between(&before, &after);
        let starts_of = |text: &str| [0].into_iter().chain(text.match_indices('\n').map(|(end, _)| end + 1)).collect();
        Self { starts: [starts_of(&before), starts_of(&after)], texts: [before, after], changes }
    }

    /// Place in the other version of a place of this one.
    fn across(&self, side: usize, place: usize) -> usize {
        let other: usize = 1 - side;
        let of = |change: &LineChange, side: usize| if side == 0 { change.before.clone() } else { change.after.clone() };
        let end: usize = self.texts[side].len();
        // room under the text, the same in both
        if place > end { return self.texts[other].len() + place - end; }
        let line: usize = self.starts[side].partition_point(|start| *start <= place) - 1;
        let start_of = |line: usize| self.starts[other].get(line).copied().unwrap_or(self.texts[other].len());
        let next: usize = self.changes.partition_point(|change| of(change, side).end <= line);
        let found: usize = match self.changes.get(next).map(|change| (of(change, side), of(change, other))) {
            Some((from, to)) if from.contains(&line) => {
                // as far in the lines that took their place
                let (first, last): (usize, usize) = (self.starts[side][from.start], self.starts[side].get(from.end).copied().unwrap_or(end));
                let (start, stop): (usize, usize) = (start_of(to.start), start_of(to.end));
                start + ((place - first) as f64 / (last - first).max(1) as f64 * (stop - start) as f64) as usize
            }
            _ => {
                let shift: Option<&LineChange> = next.checked_sub(1).map(|above| &self.changes[above]);
                let line_there: usize = shift.map_or(line, |change| line - of(change, side).end + of(change, other).end);
                start_of(line_there) + place - self.starts[side][line]
            }
        };
        self.texts[other].floor_char_boundary(found)
    }
}

/// Moves one side of a change along with the other.
struct Follow {
    twins: Twins,
    /// Side that the user scrolls.
    leader: Cell<usize>,
    /// Where it was when the other side was last put next to it.
    seen: Cell<Option<ListOffset>>,
    /// Attempts to reach a place that is out of sight.
    tries: Cell<usize>,
    /// Moves again only once the last move is drawn.
    is_moving: Cell<bool>,
}

impl Follow {
    fn new(twins: Twins) -> Rc<Self> {
        Rc::new(Self {
            twins,
            leader: Cell::new(1),
            seen: Cell::new(Some(ListOffset::default())),
            tries: Cell::new(0),
            is_moving: Cell::new(false),
        })
    }

    fn lead(&self, side: usize, seen: Option<ListOffset>) {
        if self.leader.replace(side) == side { return; }
        self.seen.set(seen);
    }

    fn is_behind(&self, texts: &[Entity<TextViewState>; 2], cx: &App) -> bool {
        self.seen.get() != Some(texts[self.leader.get()].read(cx).list_state().logical_scroll_top())
    }

    fn catch_up(&self, texts: &[Entity<TextViewState>; 2], cx: &mut App) {
        self.is_moving.set(false);
        let side: usize = self.leader.get();
        let leader: &TextViewState = texts[side].read(cx);
        let top: ListOffset = leader.list_state().logical_scroll_top();
        let is_at_end: bool = leader.list_state().is_scrolled_to_end() == Some(true);
        // the middle stays on screen on both sides, whatever the way
        let area: gpui::Bounds<Pixels> = leader.list_state().viewport_bounds();
        let anchor: Option<(usize, CaretAffinity, Pixels)> =
            leader.source_offset_for_point(area.center()).and_then(|hit| {
                let bounds: gpui::Bounds<Pixels> = leader.bounds_for_source_offset(hit.offset(), hit.affinity())?;
                Some((self.twins.across(side, hit.offset()), hit.affinity(), bounds.top() - area.top()))
            });
        texts[1 - side].update(cx, |text, cx| {
            let is_done: bool = if top == ListOffset::default() {
                text.list_state().scroll_to(top);
                true
            } else if is_at_end {
                text.list_state().scroll_to_end();
                true
            } else if let Some((place, affinity, height)) = anchor {
                match text.bounds_for_source_offset(place, affinity) {
                    Some(bounds) => {
                        let area: gpui::Bounds<Pixels> = text.list_state().viewport_bounds();
                        text.list_state().scroll_by(bounds.top() - area.top() - height);
                        true
                    }
                    // once at the top, the place can still be just above it
                    None if self.tries.get() % 2 == 1 => {
                        text.list_state().scroll_by(-height);
                        false
                    }
                    None => {
                        reveal(text, place, cx);
                        false
                    }
                }
            } else {
                false
            };
            // a picture may have no place at all
            let is_done: bool = is_done || self.tries.replace(self.tries.get() + 1) >= 3;
            if is_done {
                self.tries.set(0);
                self.seen.set(Some(top));
            }
            cx.notify();
        });
    }
}

/// Brings a place of the source that is out of sight to the top of its page.
fn reveal(text: &mut TextViewState, offset: usize, cx: &mut Context<TextViewState>) {
    let rendered = text.rendered_text();
    let end: usize = rendered.source().len();
    let Some(place) = rendered.range_for_source(offset.min(end)..end) else { return };
    // coming from below, it stops at the top
    text.list_state().scroll_to_end();
    let _ = text.reveal_range(place.start..place.start, cx);
}

struct Page {
    commit: Option<ObjectId>,
    text: Entity<TextViewState>,
    pictures: Pictures,
}

/// Search in the pages, as in one text where the version before comes first.
#[derive(Default)]
struct FoundText {
    matcher: SearchMatcher,
    /// What was searched. Pages are parsed again when their text changes.
    texts: [Option<RenderedText>; 2],
    /// Where the text of the second side starts.
    split: usize,
}

/// Formatted versions of a file, before and after a change. A file alone only has the latter.
pub struct Pages {
    model: Entity<RepoModel>,
    path: String,
    sides: [Option<Page>; 2],
    is_change: bool,
    follow: Option<Rc<Follow>>,
    found: Option<FoundText>,
    /// Kept, since another one parses the text again.
    extensions: MarkdownExtensions,
    /// Room of the page, known once it was drawn.
    width: Pixels,
}

impl Pages {
    pub fn new<T: 'static>(
        model: Entity<RepoModel>,
        path: String,
        sources: [Option<Source>; 2],
        twins: Option<Twins>,
        is_change: bool,
        cx: &mut Context<T>,
    ) -> Self {
        let sides: [Option<Page>; 2] = sources.map(|source| source.map(|source| Page::new(source, cx)));
        let extensions: MarkdownExtensions = MarkdownExtensions::default()
            .frontmatter()
            .block_parser(|node, _| match node {
                Node::Html(html) if html.value == END_MARK => Some(MarkdownNode::new("end", ())),
                _ => None,
            })
            .block_renderer("end", |_, _, _| div().h(END_GAP));
        Self { model, path, sides, is_change, follow: twins.map(Follow::new), found: None, extensions, width: px(0.) }
    }

    /// Takes other versions of the same file, without moving in the pages that go on.
    pub fn update<T: 'static>(&mut self, sources: [Option<Source>; 2], twins: Option<Twins>, cx: &mut Context<T>) {
        let leader: usize = self.follow.take().map_or(1, |follow| follow.leader.get());
        self.follow = twins.map(Follow::new);
        if let Some(follow) = &self.follow {
            follow.lead(leader, None);
        }
        for (side, source) in self.sides.iter_mut().zip(sources) {
            match (side.as_mut(), source) {
                (Some(page), Some(source)) if page.commit == source.commit => {
                    page.text.update(cx, |text, cx| text.set_text(&with_end(&source.text), cx));
                }
                (_, source) => {
                    if let Some(old) = std::mem::replace(side, source.map(|source| Page::new(source, cx))) {
                        old.release(cx);
                    }
                }
            }
        }
    }

    /// Brings what a place of the source gives to the top of the page.
    pub fn scroll_to_source(&self, offset: usize, cx: &mut App) {
        let Some(page) = &self.sides[1] else { return };
        page.text.update(cx, |text, cx| {
            if offset == 0 {
                text.list_state().scroll_to(ListOffset::default());
                cx.notify();
                return;
            }
            if let Some(place) = text.bounds_for_source_offset(offset, CaretAffinity::Downstream) {
                text.list_state().scroll_by(place.top() - text.bounds().top());
                cx.notify();
                return;
            }
            // its place is not known
            reveal(text, offset, cx);
        });
    }

    fn texts(&self, cx: &App) -> [Option<RenderedText>; 2] {
        self.sides.each_ref().map(|side| side.as_ref().map(|page| page.text.read(cx).rendered_text()))
    }

    /// Tells when a page changes, or only moves.
    pub fn observe<T: 'static>(&self, on_change: fn(&mut T, &mut Context<T>), cx: &mut Context<T>) -> Vec<Subscription> {
        let sides = self.sides.iter().flatten();
        sides.map(|page| cx.observe(&page.text, move |view, _, cx| on_change(view, cx))).collect()
    }

    /// Whether the pages have another text than the one that was searched.
    pub fn is_search_outdated(&self, cx: &App) -> bool {
        self.found.as_ref().is_some_and(|found| found.texts != self.texts(cx))
    }

    /// Looks for something in the pages, from the place on screen when it `is_new`.
    pub fn find(&mut self, criteria: &Criteria, is_new: bool, cx: &mut App) {
        let texts: [Option<RenderedText>; 2] = self.texts(cx);
        let [before, after] = texts.each_ref().map(|text| text.as_ref().map_or("", |text| searchable(text.as_str())));
        let mut found: FoundText = self.found.take().unwrap_or_default();
        found.split = before.len() + 1;
        criteria.find(&mut found.matcher, &Rope::from(format!("{before}\n{after}").as_str()));
        found.texts = texts;
        if is_new {
            let side: usize = self.follow.as_ref().map_or(1, |follow| follow.leader.get());
            let place: usize = self.sides[side].as_ref().and_then(|page| place_on_screen(page.text.read(cx))).unwrap_or(0);
            found.matcher.update_cursor_by_offset(place + if side == 1 { found.split } else { 0 });
        }
        self.found = Some(found);
        self.show_found(is_new, cx);
    }

    pub fn step(&mut self, is_back: bool, cx: &mut App) {
        let Some(found) = &mut self.found else { return };
        if is_back { found.matcher.next_back() } else { found.matcher.next() };
        self.show_found(true, cx);
    }

    pub fn matcher(&self) -> Option<&SearchMatcher> {
        self.found.as_ref().map(|found| &found.matcher)
    }

    pub fn close_search(&mut self, cx: &mut App) {
        if self.found.take().is_none() { return; }
        for page in self.sides.iter().flatten() {
            page.text.update(cx, |text, cx| text.clear_range_highlights(cx));
        }
    }

    /// Words selected in a page.
    pub fn selected_words(&self, cx: &App) -> Option<String> {
        self.sides.iter().flatten().map(|page| page.text.read(cx).selected_text()).find(|words| !words.is_empty())
    }

    /// Colors the matches, and scrolls to the current one if asked to.
    fn show_found(&self, is_revealed: bool, cx: &mut App) {
        let Some(FoundText { matcher, split, .. }) = &self.found else { return };
        let (ranges, current): (Rc<Vec<Range<usize>>>, Option<usize>) = (matcher.matched_ranges(), matcher.current());
        let first: usize = current.unwrap_or(0).saturating_sub(COLORED_MATCHES);
        for (side, page) in self.sides.iter().enumerate() {
            let Some(page) = page else { continue };
            // a pattern can take the end of a side with it
            let here = |range: &Range<usize>| match side {
                0 => (range.end < *split).then(|| range.clone()),
                _ => (range.start >= *split).then(|| range.start - split..range.end - split),
            };
            let highlights: Vec<RangeHighlight> = ranges
                .iter()
                .enumerate()
                .skip(first)
                .take(2 * COLORED_MATCHES)
                .filter_map(|(index, range)| {
                    let color: u32 = if current == Some(index) { FOUND_CURRENT } else { FOUND };
                    Some(RangeHighlight::new(here(range)?, rgb(color)))
                })
                .collect();
            let shown: Option<Range<usize>> =
                current.filter(|_| is_revealed).and_then(|index| ranges.get(index)).and_then(here);
            if let (Some(_), Some(follow)) = (&shown, &self.follow) {
                follow.lead(side, Some(page.text.read(cx).list_state().logical_scroll_top()));
            }
            page.text.update(cx, |text, cx| {
                let _ = text.set_range_highlights(highlights, cx);
                if let Some(shown) = shown {
                    let _ = text.reveal_range(shown, cx);
                }
            });
        }
    }

    /// Gives back the room that the pictures take on the graphics card.
    pub fn release(self, cx: &mut App) {
        self.sides.into_iter().flatten().for_each(|page| page.release(cx));
    }

    /// `set_width` keeps the room of a page in these pages.
    pub fn render<T: 'static>(&self, set_width: fn(&mut T, Pixels), cx: &mut Context<T>) -> Div {
        let (view, known): (WeakEntity<T>, Pixels) = (cx.weak_entity(), self.width);
        // the margins depend on the room, only known while drawing
        let measure = canvas(
            move |bounds, window, cx| {
                let width: Pixels = bounds.size.width;
                if width == known { return; }
                window.defer(cx, move |_, cx| {
                    let _ = view.update(cx, |view, cx| {
                        set_width(view, width);
                        cx.notify();
                    });
                });
            },
            |_, (), _, _| (),
        );
        let measure: Div = div().absolute().inset_0().child(measure.size_full());
        let row: Div = div().flex().size_full();
        if !self.is_change { return row.child(self.render_side(1, None, cx).child(measure)); }
        // before the texts, which keep the wheel for themselves
        row.children(self.render_follow())
            .child(self.render_side(0, Some("Before"), cx).child(measure).border_r_1().border_color(rgb(BORDER)))
            .child(self.render_side(1, Some("After"), cx))
    }

    /// Compares both sides once they are drawn.
    fn render_follow(&self) -> Option<Div> {
        let follow: Rc<Follow> = self.follow.clone()?;
        let texts: [Entity<TextViewState>; 2] = [self.sides[0].as_ref()?.text.clone(), self.sides[1].as_ref()?.text.clone()];
        let compare = canvas(
            |_, _, _| (),
            move |_, (), window, cx| {
                let (wheeled, sides) = (follow.clone(), texts.clone());
                window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
                    if !phase.capture() { return; }
                    let areas: [gpui::Bounds<Pixels>; 2] =
                        sides.each_ref().map(|text| text.read(cx).list_state().viewport_bounds());
                    if event.position.y < areas[1].top() || event.position.y > areas[1].bottom() { return; }
                    // their margins count too
                    let middle: Pixels = (areas[0].center().x + areas[1].center().x) / 2.;
                    let side: usize = usize::from(event.position.x > middle);
                    wheeled.lead(side, Some(sides[side].read(cx).list_state().logical_scroll_top()));
                });
                if follow.is_behind(&texts, cx) && !follow.is_moving.replace(true) {
                    window.defer(cx, move |_, cx| follow.catch_up(&texts, cx));
                }
            },
        );
        Some(div().absolute().child(compare))
    }

    pub fn set_width(&mut self, width: Pixels) {
        self.width = width;
    }

    fn render_side<T: 'static>(&self, index: usize, title: Option<&'static str>, cx: &mut Context<T>) -> Div {
        let view: AnyElement = match &self.sides[index] {
            Some(page) => self.render_page(index, page, cx),
            None => empty_state(if index == 0 { "New file" } else { "Deleted file" }).into_any_element(),
        };
        let header: Option<Div> = title.map(|title| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(TOOLBAR_HEIGHT)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(title)
        });
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .font_family(UI_FONT)
            .children(header)
            .child(div().flex_1().min_h_0().child(view))
    }

    fn render_page<T: 'static>(&self, index: usize, page: &Page, cx: &mut Context<T>) -> AnyElement {
        let margin: Pixels = ((self.width - PAGE_WIDTH) / 2.).max(MIN_MARGIN);
        let width: Pixels = self.width;
        let scrolled: Entity<TextViewState> = page.text.clone();
        let (model, path, text) = (self.model.clone(), self.path.clone(), page.text.downgrade());
        let view: TextView = TextView::new(&page.text)
            .style(style())
            .markdown_extensions(self.extensions.clone())
            .code_block_highlighter(highlight)
            .selectable(true)
            .scrollable(true)
            .image_source(page.resolver(self.model.read(cx).workdir.clone(), self.path.clone()))
            .on_link_click(move |link, event, window, cx| follow(link, event, &path, &model, &text, window, cx))
            .px(margin)
            .pt(px(12.))
            .text_size(PAGE_FONT_SIZE)
            .line_height(gpui::relative(1.6));
        let dragged: Option<Rc<Follow>> = self.follow.clone();
        let clicked: Entity<TextViewState> = page.text.clone();
        div()
            .size_full()
            .capture_any_mouse_down(move |_, _, cx| {
                if let Some(follow) = &dragged {
                    follow.lead(index, Some(clicked.read(cx).list_state().logical_scroll_top()));
                }
            })
            // the text only scrolls by itself where it is
            .on_scroll(move |event: &ScrollEvent, window, cx| {
                let state: &TextViewState = scrolled.read(cx);
                let bounds: gpui::Bounds<Pixels> = state.bounds();
                let is_beside: bool = event.position.x < bounds.left() || event.position.x > bounds.right();
                if width == px(0.) || !is_beside { return; }
                state.list_state().scroll_by(-event.delta.pixel_delta(window.line_height()).y);
                window.refresh();
            })
            .child(view)
            .into_any_element()
    }
}

impl Page {
    fn new(source: Source, cx: &mut App) -> Self {
        let text: Entity<TextViewState> = cx.new(|cx| TextViewState::markdown(&with_end(&source.text), cx).hit_testable(true));
        Self { commit: source.commit, text, pictures: Pictures::default() }
    }

    fn release(self, cx: &mut App) {
        let pictures: Vec<Arc<RenderImage>> = match self.pictures.lock() {
            Ok(mut pictures) => pictures.drain().filter_map(|(_, picture)| picture?.ok()).collect(),
            Err(_) => return,
        };
        for picture in pictures {
            cx.drop_image(picture, None);
        }
    }

    /// Finds pictures in the repository. The ones on the web are never downloaded, and leave their name.
    fn resolver(&self, workdir: PathBuf, document: String) -> impl Fn(&SharedUri) -> ImageSource + Send + Sync + 'static {
        let (pictures, commit): (Pictures, Option<ObjectId>) = (self.pictures.clone(), self.commit);
        let text: WeakEntity<TextViewState> = self.text.downgrade();
        move |address| {
            if address.starts_with("data:") { return address.clone().into(); }
            let (address, pictures, text) = (address.clone(), pictures.clone(), text.clone());
            let (workdir, document): (PathBuf, String) = (workdir.clone(), document.clone());
            ImageSource::from(move |_: &mut Window, cx: &mut App| {
                let mut known = pictures.lock().ok()?;
                if let Some(picture) = known.get(&address) { return picture.clone(); }
                let Some(path) = target_of(&document, &address) else {
                    return Some(Err(ImageCacheError::Asset("not in the repository".into())));
                };
                known.insert(address.clone(), None);
                let (workdir, svg): (PathBuf, gpui::SvgRenderer) = (workdir.clone(), cx.svg_renderer());
                let read = cx.background_executor().spawn(async move { read_picture(&workdir, commit, &path, &svg) });
                let (address, pictures, text) = (address.clone(), Arc::downgrade(&pictures), text.clone());
                cx.spawn(async move |cx| {
                    let picture: Picture =
                        read.await.map_err(|error| ImageCacheError::Asset(format!("{error:#}").into()));
                    // the page can be closed since then
                    let Some(pictures) = pictures.upgrade() else { return };
                    if let Ok(mut pictures) = pictures.lock() {
                        pictures.insert(address, Some(picture));
                    }
                    let _ = text.update(cx, |text, cx| text.invalidate_inline_layout(cx));
                })
                .detach();
                None
            })
        }
    }
}

/// Text of a page without the mark of its end.
fn searchable(text: &str) -> &str {
    text.rfind(END_MARK).map_or(text, |end| &text[..end])
}

/// Place in the text of what is at the top of a page.
fn place_on_screen(text: &TextViewState) -> Option<usize> {
    let hit = text.source_offset_for_point(text.list_state().viewport_bounds().origin)?;
    let rendered: RenderedText = text.rendered_text();
    let end: usize = rendered.source().len();
    rendered.range_for_source(hit.offset().min(end)..end).map(|range| range.start)
}

/// Text of a page, followed by the room under it.
fn with_end(text: &str) -> String {
    let mut fence: Option<&str> = None;
    for line in text.lines() {
        let line: &str = line.trim_start_matches(' ');
        let mark: &str = &line[..line.len() - line.trim_start_matches(['`', '~']).len()];
        match fence {
            Some(open) if line.trim_end() == mark && mark.starts_with(open) => fence = None,
            None if mark.starts_with("```") || mark.starts_with("~~~") => fence = Some(mark),
            _ => {}
        }
    }
    // a block of code left open goes on until the end
    format!("{text}\n{}\n\n{END_MARK}\n", fence.unwrap_or_default())
}

fn read_picture(
    workdir: &Path,
    commit: Option<ObjectId>,
    path: &str,
    svg: &gpui::SvgRenderer,
) -> Result<Arc<RenderImage>> {
    let version: Version = contents::version_at(workdir, commit, path)?.context("This image is not there")?;
    image_view::read_inline(path, &version.read(workdir)?, svg)
}

fn style() -> TextViewStyle {
    let mut code: StyleRefinement = StyleRefinement::default().bg(rgb(RAISED)).text_size(FONT_SIZE);
    code.corner_radii.top_left = Some(CONTROL_RADIUS.into());
    code.corner_radii.top_right = Some(CONTROL_RADIUS.into());
    code.corner_radii.bottom_left = Some(CONTROL_RADIUS.into());
    code.corner_radii.bottom_right = Some(CONTROL_RADIUS.into());
    let mut table: StyleRefinement = StyleRefinement::default();
    table.overflow.x = Some(gpui::Overflow::Scroll);
    TextViewStyle::default()
        .with_dark(true)
        .with_foreground(rgb(TEXT).into())
        .with_muted_foreground(rgb(TEXT_DIM).into())
        .with_link(rgb(LINK).into())
        .with_selection(rgb(0x2e4d89).into())
        .with_border(rgb(CONTROL_BORDER).into())
        .with_code_background(rgb(RAISED).into())
        .with_code_block(code)
        .with_inline_code(gpui::HighlightStyle { background_color: Some(rgb(RAISED).into()), ..Default::default() })
        .with_table(table)
        .with_table_head(StyleRefinement::default().bg(rgb(RAISED)))
}

/// Colors a block of code with the lexer of the source view.
fn highlight(block: &CodeBlock) -> Spans {
    let Some(language) = block.lang() else { return Spans::new() };
    let mut highlighter: Highlighter = Highlighter::new(Syntax::of_language(&language));
    let code: SharedString = block.code();
    let mut start: usize = 0;
    let mut spans: Spans = Spans::new();
    for line in code.split_inclusive('\n') {
        let shifted = |(range, style): (Range<usize>, gpui::HighlightStyle)| (range.start + start..range.end + start, style);
        spans.extend(highlighter.line(line.trim_end_matches(['\n', '\r'])).into_iter().map(shifted));
        start += line.len();
    }
    spans
}

fn follow(
    link: &SharedString,
    event: &ClickEvent,
    document: &str,
    model: &Entity<RepoModel>,
    text: &WeakEntity<TextViewState>,
    _window: &mut Window,
    cx: &mut App,
) {
    if event.is_right_click() { return; }
    if let Some(title) = link.strip_prefix('#') {
        let _ = text.update(cx, |text, cx| {
            let rendered = text.rendered_text();
            let Some(heading) = heading_of(rendered.source(), title) else { return };
            let Some(place) = rendered.range_for_source(heading) else { return };
            // coming from below, it stops at the top of the page
            text.list_state().scroll_to_end();
            let _ = text.reveal_range(place.start..place.start, cx);
        });
        return;
    }
    // other kinds of addresses could start anything on this computer
    if ["http://", "https://", "mailto:"].iter().any(|scheme| link.to_lowercase().starts_with(scheme)) {
        cx.open_url(link);
        return;
    }
    let path: Option<String> = target_of(document, link);
    model.update(cx, |model, cx| match path.filter(|path| model.workdir.join(path).is_file()) {
        Some(path) => cx.emit(ModelEvent::Open(Document::File { path })),
        None => model.notice(format!("{link} does not lead to any file here"), true, cx),
    });
}

/// File of the repository that a relative address of a document leads to.
fn target_of(document: &str, address: &str) -> Option<String> {
    let address: &str = address.split(['#', '?']).next().unwrap_or_default();
    // a scheme or a drive
    if address.is_empty() || address.contains(':') || address.starts_with("//") { return None; }
    let address: String = decoded(address).replace('\\', "/");
    let mut parts: Vec<&str> = match address.starts_with('/') {
        true => Vec::new(),
        false => document.rsplit_once('/').map_or_else(Vec::new, |(directory, _)| directory.split('/').collect()),
    };
    for part in address.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()?),
            _ => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Replaces `%20` and the like.
fn decoded(address: &str) -> String {
    let bytes: &[u8] = address.as_bytes();
    let mut decoded: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut position: usize = 0;
    while let Some(&byte) = bytes.get(position) {
        let code: Option<u8> = (byte == b'%')
            .then(|| std::str::from_utf8(bytes.get(position + 1..position + 3)?).ok())
            .flatten()
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        decoded.push(code.unwrap_or(byte));
        position += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// Place in the source of the heading that a link such as `#getting-started` leads to.
fn heading_of(source: &str, title: &str) -> Option<Range<usize>> {
    let title: String = decoded(title).to_lowercase();
    let mut seen: FxHashMap<String, usize> = FxHashMap::default();
    let mut is_code: bool = false;
    let mut start: usize = 0;
    for line in source.split_inclusive('\n') {
        let place: usize = start;
        start += line.len();
        if line.trim_start().starts_with("```") {
            is_code = !is_code;
        }
        let text: &str = line.trim_start_matches('#');
        let level: usize = line.len() - text.len();
        if is_code || !(1..=6).contains(&level) || !text.starts_with(' ') { continue; }
        let text: &str = text.trim().trim_end_matches('#').trim_end();
        let name: String = text
            .to_lowercase()
            .chars()
            .filter(|letter| letter.is_alphanumeric() || matches!(letter, ' ' | '-' | '_'))
            .map(|letter| if letter == ' ' { '-' } else { letter })
            .collect();
        let count: &mut usize = seen.entry(name.clone()).or_default();
        let name: String = if *count == 0 { name } else { format!("{name}-{count}") };
        *count += 1;
        if name == title { return Some(place..place + line.trim_end().len()); }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_stay_in_the_repository() {
        let target = |address: &str| target_of("docs/guide/README.md", address);
        assert_eq!(target("images/a%20b.png").as_deref(), Some("docs/guide/images/a b.png"));
        assert_eq!(target("../OTHER.md#title").as_deref(), Some("docs/OTHER.md"));
        assert_eq!(target("/LICENSE").as_deref(), Some("LICENSE"));
        assert_eq!(target("../../../secret"), None);
        assert_eq!(target("https://example.com/a.png"), None);
        assert_eq!(target("C:/Windows/a.png"), None);
        assert_eq!(target("//server/share"), None);
        assert_eq!(target("100%"), Some("docs/guide/100%".to_owned()));
    }

    #[test]
    fn places_go_together() {
        let (before, after): (&str, &str) = ("a\nsame\nold\nend", "a\nnew\nnew\nsame\n\u{e9}t\u{e9}s\nend");
        let twins: Twins = Twins::new(before.into(), after.into());
        assert_eq!(twins.across(0, 0), 0);
        // the lines that do not change
        assert_eq!(twins.across(0, before.find("me").unwrap()), after.find("me").unwrap());
        assert_eq!(twins.across(1, after.find("me").unwrap()), before.find("me").unwrap());
        assert_eq!(twins.across(0, before.find("nd").unwrap()), after.find("nd").unwrap());
        // the ones that only one side has
        assert_eq!(twins.across(1, after.rfind("new").unwrap()), before.find("same").unwrap());
        assert_eq!(twins.across(0, before.len() + 3), after.len() + 3);
        for side in [0, 1] {
            let text: &str = [before, after][side];
            let places: Vec<usize> = (0..=text.len()).filter(|&place| text.is_char_boundary(place)).collect();
            let found: Vec<usize> = places.iter().map(|&place| twins.across(side, place)).collect();
            assert!(found.is_sorted() && found.iter().all(|&place| [after, before][side].is_char_boundary(place)));
        }
    }

    #[test]
    fn links_find_their_heading() {
        let source: &str = "# Title\n```sh\n# setup\n```\n## Set-up & run\ntext\n## Usage\n### Usage ##\n";
        let heading = |title: &str| heading_of(source, title).map(|range| &source[range]);
        assert_eq!(heading("title"), Some("# Title"));
        assert_eq!(heading("set-up--run"), Some("## Set-up & run"));
        assert_eq!(heading("usage-1"), Some("### Usage ##"));
        assert_eq!(heading("setup"), None);
    }
}
