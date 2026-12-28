use super::highlight::{Highlighter, Spans, Syntax};
use super::image_view;
use super::model::{Document, ModelEvent, RepoModel};
use super::theme::*;
use super::widgets::empty_state;
use anyhow::{Context as _, Result, ensure};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, ImageCacheError, ImageSource, InteractiveElement as _,
    IntoElement, ListOffset, ParentElement as _, Pixels, RenderImage, ScrollEvent, SharedString, SharedUri, StyleRefinement, Styled as _,
    WeakEntity, Window, canvas, div, px, rgb,
};
use gpui_base::text::{CaretAffinity, CodeBlock, MarkdownExtensions, MarkdownNode, markdown_ast::Node};
use gpui_base::{TextView, TextViewState, TextViewStyle};
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::contents::{self, Version};
use rustc_hash::FxHashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const MAX_SIZE: usize = 2 * 1024 * 1024;
const PAGE_FONT_SIZE: Pixels = px(15.);
/// Longer lines are hard to follow.
const PAGE_WIDTH: Pixels = px(860.);
const MIN_MARGIN: Pixels = px(28.);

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
        Ok(Self { text: String::from_utf8_lossy(&content).into_owned(), commit })
    }
}

impl Source {
    /// Text of the working tree that is being edited. None when it is too large.
    pub fn edited(text: String) -> Option<Self> {
        (text.len() <= MAX_SIZE).then_some(Self { text, commit: None })
    }
}

struct Page {
    commit: Option<ObjectId>,
    text: Entity<TextViewState>,
    pictures: Pictures,
}

/// Formatted versions of a file, before and after a change. A file alone only has the latter.
pub struct Pages {
    model: Entity<RepoModel>,
    path: String,
    sides: [Option<Page>; 2],
    is_change: bool,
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
        Self { model, path, sides, is_change, extensions, width: px(0.) }
    }

    /// Takes other versions of the same file, without moving in the pages that go on.
    pub fn update<T: 'static>(&mut self, sources: [Option<Source>; 2], cx: &mut Context<T>) {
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
            text.set_hit_testable(true, cx);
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
            // out of sight, so its place is not known
            let rendered = text.rendered_text();
            let end: usize = rendered.source().len();
            let Some(place) = rendered.range_for_source(offset.min(end)..end) else { return };
            text.list_state().scroll_to_end();
            let _ = text.reveal_range(place.start..place.start, cx);
        });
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
        row.child(self.render_side(0, Some("Before"), cx).child(measure).border_r_1().border_color(rgb(BORDER)))
            .child(self.render_side(1, Some("After"), cx))
    }

    pub fn set_width(&mut self, width: Pixels) {
        self.width = width;
    }

    fn render_side<T: 'static>(&self, index: usize, title: Option<&'static str>, cx: &mut Context<T>) -> Div {
        let view: AnyElement = match &self.sides[index] {
            Some(page) => self.render_page(page, cx),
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

    fn render_page<T: 'static>(&self, page: &Page, cx: &mut Context<T>) -> AnyElement {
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
        div()
            .size_full()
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
        let text: Entity<TextViewState> = cx.new(|cx| TextViewState::markdown(&with_end(&source.text), cx));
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
    fn links_find_their_heading() {
        let source: &str = "# Title\n```sh\n# setup\n```\n## Set-up & run\ntext\n## Usage\n### Usage ##\n";
        let heading = |title: &str| heading_of(source, title).map(|range| &source[range]);
        assert_eq!(heading("title"), Some("# Title"));
        assert_eq!(heading("set-up--run"), Some("## Set-up & run"));
        assert_eq!(heading("usage-1"), Some("### Usage ##"));
        assert_eq!(heading("setup"), None);
    }
}
