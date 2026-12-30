//! Column beside a text that tells who wrote each line, when and in which commit. It follows the edits: lines that are
//! not committed have nothing.

use super::model::RepoModel;
use super::theme::*;
use super::time;
use super::widgets::{MenuEntry as _, copy};
use anyhow::Result;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, ContentMask, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    MouseMoveEvent, ParentElement as _, Pixels, Point, Render, ScrollEvent, SharedString, Size, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TextAlign, TextRun, TruncateFrom, Window, anchored, canvas, deferred, div, fill, point,
    prelude::FluentBuilder as _, px, rgb, rgba, size,
};
use gpui_component::input::EditorState;
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::blame::{self, Blame, Findings, Origin, Target};
use mx_git_viewer::git::line_changes::{LineChange, line_before};
use mx_git_viewer::language::tr;
use mx_git_viewer::text;
use mx_git_viewer::logs;
use rustc_hash::FxHashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

pub const WIDTH: Pixels = px(200.);
const DATE_LEFT: Pixels = px(10.);
const NAME_LEFT: Pixels = px(86.);
/// Between the column and the text.
const GAP: Pixels = px(4.);
/// Time on a commit after which it is described.
const CARD_DELAY: Duration = Duration::from_millis(350);
/// Strength of the background of the oldest commit, compared with the latest.
const FAINTEST: f32 = 0.1;

/// Scroll of a text, and its rows on screen.
type Place = (Point<Pixels>, Option<Range<usize>>);

fn place_of(state: &EditorState) -> Place {
    (state.scroll_offset(), state.visible_row_range())
}

pub enum BlameEvent {
    /// The commits started or stopped being looked for.
    Activity,
    Closed,
}

pub struct BlameColumn {
    model: Entity<RepoModel>,
    state: Entity<EditorState>,
    /// Where the text was when it last told something.
    place: Place,
    blame: Blame,
    /// From the version that is looked at to the text.
    changes: Vec<LineChange>,
    /// Commit of that version, when it was read.
    commit: Option<ObjectId>,
    /// On the right of the text.
    is_after: bool,
    task: Option<Task<()>>,
    /// Rank of the commit under the mouse.
    hovered: Option<u32>,
    /// Commit described, and where.
    card: Option<(u32, Point<Pixels>)>,
    card_task: Option<Task<()>>,
    /// Names of the authors, as long as the column lets them be.
    names: FxHashMap<u32, SharedString>,
    _subscription: Subscription,
}

impl EventEmitter<BlameEvent> for BlameColumn {}

impl BlameColumn {
    pub fn new(
        model: Entity<RepoModel>,
        state: Entity<EditorState>,
        target: Target,
        changes: Vec<LineChange>,
        is_after: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        // the lines move along with the text
        let subscription: Subscription = cx.observe(&state, |this, state, cx| {
            // the blinking cursor notifies too
            let place: Place = place_of(state.read(cx));
            if this.place != place {
                this.place = place;
                this.close_card();
            }
            cx.notify();
        });
        let mut column: Self = Self {
            model,
            place: place_of(state.read(cx)),
            state,
            blame: Blame::default(),
            changes,
            commit: None,
            is_after,
            task: None,
            hovered: None,
            card: None,
            card_task: None,
            names: FxHashMap::default(),
            _subscription: subscription,
        };
        column.read(target, cx);
        column
    }

    pub fn is_reading(&self) -> bool {
        self.task.is_some()
    }

    pub fn set_changes(&mut self, changes: Vec<LineChange>, cx: &mut Context<Self>) {
        if self.changes == changes { return; }
        self.changes = changes;
        self.close_card();
        cx.notify();
    }

    fn commit_of(&self, target: &Target, cx: &App) -> Option<ObjectId> {
        target.commit.or_else(|| self.model.read(cx).snapshot.refs.head_target())
    }

    /// Reads again after a commit, or once the commits were rewritten.
    pub fn follow(&mut self, target: Target, cx: &mut Context<Self>) {
        let commit: Option<ObjectId> = self.commit_of(&target, cx);
        if commit.is_some() && commit != self.commit {
            self.read(target, cx);
        }
    }

    /// The committed version is another one: the lines known so far are not its own.
    pub fn start_over(&mut self, target: Target, cx: &mut Context<Self>) {
        self.set_blame(Blame::default(), cx);
        self.read(target, cx);
    }

    fn set_blame(&mut self, blame: Blame, cx: &mut Context<Self>) {
        self.blame = blame;
        self.names.clear();
        self.hovered = None;
        self.close_card();
        cx.notify();
    }

    fn read(&mut self, target: Target, cx: &mut Context<Self>) {
        self.commit = self.commit_of(&target, cx);
        let workdir: PathBuf = self.model.read(cx).workdir.clone();
        let (sender, mut receiver) = mpsc::unbounded::<Findings>();
        // nobody receives once the column is closed, which ends git
        let read: Task<Result<()>> = cx.background_executor().spawn(async move {
            blame::read(&workdir, &target, |findings| sender.unbounded_send(findings).is_ok())
        });
        // the old one stays until the new one is complete
        let is_shown_early: bool = self.blame.is_empty();
        self.task = Some(cx.spawn(async move |this, cx| {
            let mut whole: Blame = Blame::default();
            while let Some(findings) = receiver.next().await {
                if !is_shown_early {
                    whole.add(findings);
                    continue;
                }
                let is_open: bool = this
                    .update(cx, |this, cx| {
                        this.blame.add(findings);
                        cx.notify();
                    })
                    .is_ok();
                if !is_open { return; }
            }
            let result: Result<()> = read.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                match result {
                    Ok(()) if is_shown_early => {}
                    Ok(()) => this.set_blame(whole, cx),
                    // the committed text goes away as well, and the column with it
                    Err(_) if !is_shown_early => {}
                    Err(error) => this.model.update(cx, |model, cx| model.notice(format!("{error:#}"), true, cx)),
                }
                cx.emit(BlameEvent::Activity);
                cx.notify();
            });
        }));
        cx.emit(BlameEvent::Activity);
    }

    /// Rows on screen with the commit of their line.
    fn rows(&self, cx: &App) -> Vec<(Bounds<Pixels>, Option<u32>)> {
        let state: &EditorState = self.state.read(cx);
        let rows = state.visible_row_range().unwrap_or_default();
        rows.filter_map(|row| {
            let origin: Option<u32> = line_before(&self.changes, row).and_then(|line| self.blame.origin_of(line));
            Some((state.row_bounds(row)?, origin))
        })
        .collect()
    }

    fn close_card(&mut self) {
        self.card = None;
        self.card_task = None;
    }

    fn hover(&mut self, position: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let hovered: Option<u32> = position.and_then(|position| {
            let is_there = |bounds: &Bounds<Pixels>| position.y >= bounds.top() && position.y < bounds.bottom();
            self.rows(cx).into_iter().find(|(bounds, _)| is_there(bounds))?.1
        });
        if self.hovered == hovered && (self.card.is_some() || self.card_task.is_some()) { return; }
        let was_described: bool = self.card.is_some();
        self.hovered = hovered;
        self.close_card();
        cx.notify();
        let Some(card) = hovered.zip(position) else { return };
        if was_described {
            self.card = Some(card);
            return;
        }
        self.card_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CARD_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                this.card = Some(card);
                cx.notify();
            });
        }));
    }

    /// The column is beside the text, which does not get the wheel there.
    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta: Pixels = event.delta.pixel_delta(LINE_HEIGHT).y;
        self.state.update(cx, |state, cx| {
            let offset: Point<Pixels> = state.scroll_offset();
            state.set_scroll_offset(point(offset.x, (offset.y + delta).min(px(0.))), cx);
        });
        cx.stop_propagation();
    }

    fn show_commit(&mut self, cx: &mut Context<Self>) {
        self.close_card();
        let Some(id) = self.hovered.and_then(|rank| self.blame.origin(rank)).map(|origin| origin.id) else { return };
        logs::action(format_args!("Click on commit {id} in the blame"));
        self.model.update(cx, |model, cx| model.reveal_past_filters(id, cx));
    }

    /// Name of an author, cut where the column ends.
    fn name_of(&mut self, rank: u32, cx: &mut App) -> SharedString {
        if let Some(name) = self.names.get(&rank) { return name.clone(); }
        let Some(origin) = self.blame.origin(rank) else { return SharedString::default() };
        let author: SharedString = origin.author.clone().into();
        let mut wrapper = cx.text_system().line_wrapper(gpui::font(UI_FONT), SMALL_FONT_SIZE);
        let room: Pixels = WIDTH - GAP - NAME_LEFT - px(6.);
        let (name, _) = wrapper.truncate_line(author, room, "…", &[], TruncateFrom::End);
        self.names.insert(rank, name.clone());
        name
    }

    fn paint(&mut self, area: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let start: Pixels = area.left() + if self.is_after { GAP } else { px(0.) };
        let write = |text: SharedString, left: Pixels, row: Bounds<Pixels>, color: u32, window: &mut Window, cx: &mut App| {
            if text.is_empty() { return; }
            let run: TextRun = TextRun {
                len: text.len(),
                font: gpui::font(UI_FONT),
                color: rgb(color).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window.text_system().shape_line(text, SMALL_FONT_SIZE, &[run], None);
            let _ = line.paint(point(start + left, row.top()), row.size.height, TextAlign::Left, None, window, cx);
        };
        let rows: Vec<(Bounds<Pixels>, Option<u32>)> = self.rows(cx);
        // the lines of a commit that follow each other say it once
        for lines in rows.chunk_by(|(_, above), (_, below)| above == below) {
            let (&[(first, Some(rank)), ..], &[.., (last, _)]) = (lines, lines) else { continue };
            let is_hovered: bool = self.hovered == Some(rank);
            let tint: gpui::Rgba = match is_hovered {
                true => rgb(SELECTION),
                false => {
                    let latest: gpui::Rgba = rgba(BLAME_LATEST);
                    gpui::Rgba { a: latest.a * (FAINTEST + (1. - FAINTEST) * self.blame.freshness(rank)), ..latest }
                }
            };
            let band: Size<Pixels> = size(area.size.width - GAP, last.bottom() - first.top());
            window.paint_quad(fill(Bounds::new(point(start, first.top()), band), tint));
            // stays at the top of the text until the last line pushes it away
            let top: Pixels = first.top().max(area.top()).min(last.top());
            let row: Bounds<Pixels> = Bounds::new(point(first.left(), top), first.size);
            let Some(time) = self.blame.origin(rank).map(|origin| origin.time) else { continue };
            let color: u32 = if is_hovered { TEXT } else { TEXT_DIM };
            let name: SharedString = self.name_of(rank, cx);
            write(time::date(time).into(), DATE_LEFT, row, color, window, cx);
            write(name, NAME_LEFT, row, color, window, cx);
        }
    }

    fn render_card(&self) -> Option<AnyElement> {
        let (rank, place) = self.card?;
        let Origin { id, author, time, subject } = self.blame.origin(rank)?;
        let faint = |text: String| div().text_size(SMALL_FONT_SIZE).text_color(rgb(TEXT_DIM)).child(text);
        let card = div()
            .flex()
            .flex_col()
            .max_w(px(460.))
            .px(px(12.))
            .py(px(8.))
            .gap(px(4.))
            .rounded(CONTROL_RADIUS)
            .border_1()
            .border_color(rgb(CONTROL_BORDER))
            .bg(rgb(RAISED))
            .shadow_lg()
            .font_family(UI_FONT)
            .text_size(FONT_SIZE)
            .text_color(rgb(TEXT))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(subject.clone()))
            .child(faint(text!("{author}, {value}", author, value = time::at(*time))))
            .child(faint(text!("Commit {value}. Click to show it in the history", value = id.to_hex_with_len(8))));
        let card = anchored().position(place + point(px(14.), px(18.))).snap_to_window_with_margin(px(8.)).child(card);
        Some(deferred(card).with_priority(1).into_any_element())
    }
}

impl Render for BlameColumn {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (drawn, column): (Entity<Self>, Entity<Self>) = (cx.entity(), cx.entity());
        let marks = canvas(
            |_, _, _| (),
            move |area, (), window, cx| {
                window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
                    drawn.update(cx, |this, cx| this.paint(area, window, cx));
                });
            },
        );
        div()
            .id("blame")
            .relative()
            .flex_none()
            .w(WIDTH)
            .h_full()
            .when(self.hovered.is_some(), |column| column.cursor_pointer())
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| this.hover(Some(event.position), cx)))
            .on_hover(cx.listener(|this, is_inside: &bool, _, cx| {
                if !is_inside {
                    this.hover(None, cx);
                }
            }))
            .on_scroll(cx.listener(Self::scroll))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show_commit(cx)))
            .child(marks.size_full())
            .children(self.render_card())
            .context_menu(move |menu, _, cx| {
                let origin: Option<Origin> = column.update(cx, |this, _| {
                    this.close_card();
                    this.blame.origin(this.hovered?).cloned()
                });
                let closed: Entity<Self> = column.clone();
                let model: Entity<RepoModel> = column.read(cx).model.clone();
                menu.when_some(origin, |menu, origin| {
                    let id: ObjectId = origin.id;
                    menu.item(PopupMenuItem::new(tr("Show commit")).on_choose(move |_, _, cx| {
                        model.update(cx, |model, cx| model.reveal_past_filters(id, cx));
                    }))
                    .item(PopupMenuItem::new(tr("Copy full hash")).on_choose(move |_, window, cx| copy(id.to_string(), tr("Full hash"), window, cx)))
                    .separator()
                })
                .item(PopupMenuItem::new(tr("Hide blame")).on_choose(move |_, _, cx| {
                    closed.update(cx, |_, cx| cx.emit(BlameEvent::Closed));
                }))
            })
    }
}
