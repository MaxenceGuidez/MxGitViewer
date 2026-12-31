use super::branches_panel::ask_new_branch;
use super::commit_panel::{NO_NEW_FILE, NOTHING_TO_ROLL_BACK, ask_delete_new, ask_roll_back_all, new_files, tracked};
use super::details_panel::count_label;
use super::graph_view::{GraphDecoration, Uncommitted, last_lane, rows_around, text_offset};
use super::layout::{is_simple, layout, update_layout};
use super::file_picker::{FilePicker, Files};
use super::model::{CHECKING_OUT, Document, ModelEvent, RepoModel};
use super::motion::{Arrival, Motion};
use super::prompt::{self, Prompt};
use super::rewriting::{ask_drop, ask_reset, ask_reword, entry, open_rebase, refusal, restore, revert_args, undo_commit, NOT_IN_BRANCH};
use super::tag_dialog::TagDialog;
use super::theme::*;
use super::time;
use super::widgets::{MenuEntry as _, clicks, close_button, copy, empty_state, field_toggle, icon, menu_button, ref_icons, ref_label, refresh_button, hinted, search_field, toggle_button, toolbar};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, Render, ScrollHandle, ScrollStrategy, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, UniformListScrollHandle, Window, div,
    point, prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::button::Button;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::log::{Commit, Filter, Scope, Snapshot};
use mx_git_viewer::git::refs::{Head, RefKind, Reference, Refs};
use mx_git_viewer::git::sent_tags::SentTags;
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::language::{later, tr};
use mx_git_viewer::text;
use mx_git_viewer::logs;
use mx_git_viewer::settings::Panel;
use std::ops::Range;

const AUTHOR_WIDTH: f32 = 140.;
const DATE_WIDTH: f32 = 128.;
const HASH_WIDTH: f32 = 62.;
/// Narrower lists drop the author, then the names of the refs, then the date, to keep the subjects readable.
const HASH_MIN_LIST_WIDTH: f32 = 700.;
const AUTHOR_MIN_LIST_WIDTH: f32 = 560.;
const REFS_MIN_LIST_WIDTH: f32 = 480.;
const DATE_MIN_LIST_WIDTH: f32 = 400.;
const REFS_MAX_WIDTH: f32 = 360.;
/// Part of the list that the refs of a commit can take.
const REFS_MAX_SHARE: f32 = 0.4;
const PAGE: isize = 20;
const DAY: i64 = 24 * 60 * 60;

pub struct LogPanel {
    model: Entity<RepoModel>,
    search: Entity<InputState>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    since_label: Option<&'static str>,
    motion: Motion,
    arrival: Arrival,
    /// First row, above the commits.
    uncommitted: Option<Uncommitted>,
    /// Shown in a column, where the filters need a row of their own.
    pub is_narrow: bool,
    _subscriptions: Vec<Subscription>,
}

impl LogPanel {
    pub fn new(model: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search: Entity<InputState> = cx.new(|cx| hinted(later("Text or hash"), window, cx));
        let subscriptions: Vec<Subscription> = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe_in(&model, window, |this, _, event, window, cx| match event {
                ModelEvent::LogChanged => {
                    let head: Option<ObjectId> = this.model.read(cx).snapshot.refs.head_target();
                    this.arrival.follow(head);
                    this.place_changes(cx);
                }
                ModelEvent::StatusChanged => this.place_changes(cx),
                ModelEvent::Committed => this.arrival.expect(),
                ModelEvent::Activity => {
                    let is_on: bool = this.model.read(cx).is_refreshing();
                    this.motion.follow(is_on, |this| &mut this.motion, cx);
                }
                ModelEvent::Reveal => this.scroll_to_selection(ScrollStrategy::Center, cx),
                ModelEvent::FilterReplaced => {
                    this.since_label = None;
                    this.search.update(cx, |search, cx| search.set_value("", window, cx));
                }
                ModelEvent::FileHistory => {
                    this.since_label = None;
                    this.search.update(cx, |search, cx| search.set_value("", window, cx));
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    this.focus.focus(window, cx);
                }
                _ => {}
            }),
            cx.subscribe_in(&search, window, |this, search, event, window, cx| match event {
                InputEvent::Change => {
                    let text: String = search.read(cx).value().trim().to_owned();
                    this.update_filter(cx, |filter| filter.text = text);
                }
                InputEvent::PressEnter { .. } => {
                    this.go_to_hash(cx);
                    this.focus.focus(window, cx);
                }
                _ => {}
            }),
        ];
        Self {
            model,
            search,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            since_label: None,
            motion: Motion::default(),
            arrival: Arrival::default(),
            uncommitted: None,
            is_narrow: false,
            _subscriptions: subscriptions,
        }
    }

    /// Whether the keyboard goes to this panel.
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx) || self.search.focus_handle(cx).contains_focused(window, cx)
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.focus(window, cx));
    }

    fn update_filter(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Filter)) {
        let mut filter: Filter = self.model.read(cx).filter.clone();
        change(&mut filter);
        self.model.update(cx, |model, cx| model.set_filter(filter, cx));
    }

    fn go_to_hash(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            let text: &str = &model.filter.text;
            if text.len() < 4 { return; }
            let Some(row) = model.snapshot.row_of_prefix(text) else { return };
            let id: ObjectId = model.snapshot.commit_at(row).id;
            model.reveal(id, cx);
        });
    }

    /// Finds the place of the changes that are not committed yet. A filtered history only has commits.
    fn place_changes(&mut self, cx: &mut Context<Self>) {
        let model: &RepoModel = self.model.read(cx);
        let snapshot: &Snapshot = &model.snapshot;
        let head_row: Option<usize> = snapshot
            .refs
            .head_target()
            .filter(|_| model.rows.is_none() && !model.status.changes.is_empty())
            .and_then(|id| snapshot.row_of(&id));
        let uncommitted: Option<Uncommitted> = head_row.map(|row| Uncommitted::place(snapshot, row));
        if self.uncommitted.is_some() != uncommitted.is_some() {
            // the commits on screen stay where they are
            let list: ScrollHandle = self.scroll.0.borrow().base_handle.clone();
            let offset: Point<Pixels> = list.offset();
            if offset.y < px(0.) {
                let shift: Pixels = if uncommitted.is_some() { -ROW_HEIGHT } else { ROW_HEIGHT };
                list.set_offset(point(offset.x, (offset.y + shift).min(px(0.))));
            }
        }
        self.uncommitted = uncommitted;
        cx.notify();
    }

    /// Rows above the commits.
    fn shift(&self) -> usize {
        usize::from(self.uncommitted.is_some())
    }

    fn selected_row(&self, cx: &App) -> Option<usize> {
        let model: &RepoModel = self.model.read(cx);
        if model.is_on_changes { return self.uncommitted.map(|_| 0); }
        model.selected.and_then(|id| model.visible_row_of(&id)).map(|row| row + self.shift())
    }

    fn scroll_to_selection(&self, strategy: ScrollStrategy, cx: &App) {
        if let Some(row) = self.selected_row(cx) {
            self.scroll.scroll_to_item(row, strategy);
        }
    }

    fn select_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let visible: Option<usize> = row.checked_sub(self.shift());
        self.model.update(cx, |model, cx| {
            let Some(visible) = visible else {
                model.select_changes(cx);
                return;
            };
            if visible >= model.row_count() { return; }
            let id: ObjectId = model.snapshot.commit_at(model.log_row(visible)).id;
            model.select(id, cx);
        });
    }

    /// In the history of a file, shows what the selected commit did to it.
    fn open_filtered_file(&self, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            let Some(details) = model.details.clone().filter(|details| model.selected == Some(details.id)) else { return };
            let Some(path) = model.filtered_file_in(&details.id) else { return };
            let Some(change) = details.changes.iter().find(|change| change.path == path).cloned() else { return };
            let source: DiffSource = DiffSource::Commit { id: details.id, parent: details.parents.first().copied() };
            cx.emit(ModelEvent::Open(Document::Diff { source, change }));
        });
    }

    fn on_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let count: isize = (self.model.read(cx).row_count() + self.shift()) as isize;
        if count == 0 { return; }
        if event.keystroke.key == "enter" {
            match self.model.read(cx).is_on_changes {
                true => open_changes(cx),
                false => self.open_filtered_file(cx),
            }
            cx.stop_propagation();
            return;
        }
        let current: isize = self.selected_row(cx).map_or(-1, |row| row as isize);
        let target: isize = match event.keystroke.key.as_str() {
            "down" => current + 1,
            "up" => current - 1,
            "pagedown" => current + PAGE,
            "pageup" => current - PAGE,
            "home" => 0,
            "end" => count - 1,
            _ => return,
        };
        let target: usize = target.clamp(0, count - 1) as usize;
        self.select_row(target, cx);
        self.scroll.scroll_to_item(target, ScrollStrategy::Nearest);
        cx.stop_propagation();
    }

    /// Opens the choices of a filter. Once one is made, the arrow is replaced by a cross that clears it.
    fn filter_button(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        is_active: bool,
        clear: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> Button {
        let color: Color = if is_active { LINK } else { TEXT_DIM };
        let end: AnyElement = if is_active {
            close_button((id, 0_usize))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    clear(this, cx);
                }))
                .into_any_element()
        } else {
            icon("chevron-down", px(12.), rgb(color)).into_any_element()
        };
        menu_button(
            id,
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(FONT_SIZE)
                .text_color(rgb(color))
                .child(div().max_w(px(140.)).truncate().child(label.into()))
                .child(end),
        )
    }

    fn branch_filter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let model: Entity<RepoModel> = self.model.clone();
        let scope: &Scope = &model.read(cx).scope;
        let label: String = if scope.branches.is_empty() { tr("Branch").into() } else { scope.branches.join(", ") };
        let is_active: bool = !scope.branches.is_empty();
        let clear = |this: &mut Self, cx: &mut Context<Self>| {
            this.model.update(cx, |model, cx| model.set_scope(Scope::default(), cx));
        };
        self.filter_button("filter-branch", label, is_active, clear, cx).dropdown_menu(move |menu, _, cx| {
            let current: Vec<String> = model.read(cx).scope.branches.clone();
            let snapshot: Snapshot = model.read(cx).snapshot.clone();
            let entry = |label: String, branches: Vec<String>| {
                let model: Entity<RepoModel> = model.clone();
                PopupMenuItem::new(label).checked(current == branches).on_choose(move |_, _, cx| {
                    let branches: Vec<String> = branches.clone();
                    model.update(cx, |model, cx| model.set_scope(Scope { branches }, cx));
                })
            };
            let mut menu: PopupMenu = menu
                .scrollable(true)
                .max_h(px(420.))
                .item(entry(tr("All branches").into(), Vec::new()))
                .item(entry(tr("HEAD (current branch)").into(), vec!["HEAD".into()]))
                .separator();
            for reference in snapshot.refs.all.iter().filter(|reference| matches!(reference.kind, RefKind::Local | RefKind::Remote)) {
                menu = menu.item(entry(reference.name.clone(), vec![reference.name.clone()]));
            }
            menu
        })
    }

    fn author_filter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let model: Entity<RepoModel> = self.model.clone();
        let author: Option<String> = model.read(cx).filter.author.clone();
        let is_active: bool = author.is_some();
        let clear = |this: &mut Self, cx: &mut Context<Self>| this.update_filter(cx, |filter| filter.author = None);
        let label: String = author.unwrap_or_else(|| tr("User").into());
        self.filter_button("filter-user", label, is_active, clear, cx).dropdown_menu(move |menu, _, cx| {
            let current: Option<String> = model.read(cx).filter.author.clone();
            let entry = |label: String, author: Option<String>| {
                let model: Entity<RepoModel> = model.clone();
                PopupMenuItem::new(label).checked(current == author).on_choose(move |_, _, cx| {
                    let author: Option<String> = author.clone();
                    model.update(cx, |model, cx| {
                        let filter: Filter = Filter { author, ..model.filter.clone() };
                        model.set_filter(filter, cx);
                    });
                })
            };
            let mut menu: PopupMenu =
                menu.scrollable(true).max_h(px(420.)).item(entry(tr("Everyone").into(), None)).separator();
            for name in authors_by_activity(&model.read(cx).snapshot) {
                menu = menu.item(entry(name.clone(), Some(name)));
            }
            menu
        })
    }

    fn date_filter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        const CHOICES: [(&str, i64); 4] =
            [(later("Last 24 hours"), DAY), (later("Last 7 days"), 7 * DAY), (later("Last 30 days"), 30 * DAY), (later("Last year"), 365 * DAY)];
        let panel: Entity<Self> = cx.entity();
        let label: Option<&'static str> = self.since_label;
        let clear = |this: &mut Self, cx: &mut Context<Self>| {
            this.since_label = None;
            this.update_filter(cx, |filter| filter.since = None);
        };
        self.filter_button("filter-date", tr(label.unwrap_or(later("Date"))), label.is_some(), clear, cx).dropdown_menu(move |menu, _, _| {
            let entry = |text: &'static str, choice: Option<(&'static str, i64)>| {
                let panel: Entity<Self> = panel.clone();
                PopupMenuItem::new(tr(text)).checked(label == choice.map(|(label, _)| label)).on_choose(move |_, _, cx| {
                    panel.update(cx, |panel, cx| {
                        panel.since_label = choice.map(|(label, _)| label);
                        let since: Option<i64> =
                            choice.map(|(_, seconds)| jiff::Timestamp::now().as_second() - seconds);
                        panel.update_filter(cx, |filter| filter.since = since);
                    });
                })
            };
            let menu: PopupMenu = menu.item(entry(later("Any time"), None)).separator();
            CHOICES.into_iter().fold(menu, |menu, choice| menu.item(entry(choice.0, Some(choice))))
        })
    }

    fn path_filter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paths: Vec<String> = self.model.read(cx).filter.paths.clone();
        let label: String = match paths.as_slice() {
            [] => tr("Paths").into(),
            [path] => path.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned(),
            paths => text!("{value} paths", value = paths.len()),
        };
        let model: Entity<RepoModel> = self.model.clone();
        let clear = |this: &mut Self, cx: &mut Context<Self>| filter_paths(&this.model, Vec::new(), cx);
        self.filter_button("filter-path", label, !paths.is_empty(), clear, cx).dropdown_menu(move |menu, _, _| {
            let everything: PopupMenuItem = {
                let model: Entity<RepoModel> = model.clone();
                PopupMenuItem::new(tr("All paths"))
                    .checked(paths.is_empty())
                    .on_choose(move |_, _, cx| filter_paths(&model, Vec::new(), cx))
            };
            let selecting: Entity<RepoModel> = model.clone();
            let typing: Entity<RepoModel> = model.clone();
            const SHOWN: usize = 12;
            let menu: PopupMenu = menu
                .item(everything)
                .separator()
                .item(PopupMenuItem::new(tr("Select files")).on_choose(move |_, window, cx| {
                    select_paths(&selecting, window, cx);
                }))
                .item(PopupMenuItem::new(tr("Enter a path")).on_choose(move |_, window, cx| {
                    enter_path(&typing, window, cx);
                }));
            if paths.is_empty() { return menu; }
            let menu: PopupMenu = paths.iter().take(SHOWN).fold(menu.separator(), |menu, path| {
                menu.item(PopupMenuItem::new(path.clone()).checked(true).disabled(true))
            });
            let hidden: usize = paths.len().saturating_sub(SHOWN);
            menu.when(hidden > 0, |menu| menu.label(text!("and {hidden} more", hidden)))
        })
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filter: Filter = self.model.read(cx).filter.clone();
        let (is_narrow, is_simple): (bool, bool) = (self.is_narrow, is_simple(cx));
        let has_branch: bool = !self.model.read(cx).scope.branches.is_empty();
        // an option that is on stays there to be turned off
        let is_shown = |is_on: bool| is_on || !is_simple;
        let mut filters: Vec<AnyElement> = Vec::new();
        if is_shown(has_branch) {
            filters.push(self.branch_filter(cx).into_any_element());
        }
        if is_shown(filter.author.is_some()) {
            filters.push(self.author_filter(cx).into_any_element());
        }
        if is_shown(filter.since.is_some()) {
            filters.push(self.date_filter(cx).into_any_element());
        }
        if is_shown(!filter.paths.is_empty()) {
            filters.push(self.path_filter(cx).into_any_element());
        }
        let (beside, below): (Vec<AnyElement>, Vec<AnyElement>) =
            if is_narrow { (Vec::new(), filters) } else { (filters, Vec::new()) };
        let bar: Div = toolbar()
            .overflow_hidden()
            .when(!is_simple, |bar| {
                let glyph: &str = if is_narrow { "panel-top" } else { "panel-left" };
                bar.child(
                    toggle_button("toggle-branches", glyph, tr("Branches"), layout(cx).has_branches)
                        .on_click(|_, _, cx| update_layout(cx, |layout| layout.has_branches = !layout.has_branches)),
                )
            })
            .child(
                div().map(|field| if is_narrow { field.flex_1() } else { field.w(px(270.)) }).min_w(px(130.)).child(
                    search_field(&self.search)
                        .suffix(
                            div()
                                .flex()
                                .gap(px(2.))
                                // as far from the side as from the top and bottom of the field
                                .mr(px(-10.))
                                .children(is_shown(filter.regex).then(|| {
                                    field_toggle("regex", "regex", tr("Regular expression"), filter.regex).on_click(cx.listener(
                                        |this, _, _, cx| this.update_filter(cx, |filter| filter.regex = !filter.regex),
                                    ))
                                }))
                                .children(is_shown(filter.match_case).then(|| {
                                    field_toggle("case", "case-sensitive", tr("Match case"), filter.match_case).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.update_filter(cx, |filter| filter.match_case = !filter.match_case);
                                        }),
                                    )
                                })),
                        ),
                ),
            )
            .children(beside)
            .when(!is_narrow, |bar| bar.child(div().flex_1()))
            .child(refresh_button("refresh", &self.motion, &self.model));
        let has_below: bool = !below.is_empty();
        div().flex().flex_col().flex_none().child(bar).when(has_below, |bars| {
            bars.child(toolbar().when(!is_simple, |bar| bar.justify_between()).overflow_hidden().children(below))
        })
    }

    fn render_rows(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let model: &RepoModel = self.model.read(cx);
        let snapshot: &Snapshot = &model.snapshot;
        let is_filtered: bool = model.rows.is_some();
        let is_focused: bool = self.focus.is_focused(window);
        let shift: usize = self.shift();
        let changes: Option<AnyElement> = self
            .uncommitted
            .filter(|_| range.start == 0 && !range.is_empty())
            .map(|uncommitted| self.render_changes(&uncommitted, is_focused, cx));
        let range: Range<usize> = range.start.saturating_sub(shift)..range.end.saturating_sub(shift).min(model.row_count());
        let head: Option<ObjectId> = snapshot.refs.head_target();
        let (graph_start, graph) = if is_filtered { (0, Vec::new()) } else { rows_around(snapshot, &range) };
        let today: jiff::civil::Date = time::today();
        let arrival: Option<(ObjectId, f32)> = self.arrival.lit(window, cx);
        let list_width: f32 = self.scroll.0.borrow().base_handle.bounds().size.width.into();
        let has_hash: bool = list_width >= HASH_MIN_LIST_WIDTH && !is_simple(cx);
        let commits = range
            .map(|visible| {
                let row: usize = model.log_row(visible);
                let index: u32 = snapshot.order[row];
                let commit: &Commit = &snapshot.commits[index as usize];
                let lane: f32 = if is_filtered { 0. } else { last_lane(&graph, visible - graph_start) };
                let lane: f32 = self.uncommitted.map_or(lane, |uncommitted| lane.max(uncommitted.lane(Some(visible))));
                let is_selected: bool = model.selected == Some(commit.id);
                let in_head: bool = snapshot.in_head(index);
                let background: Option<Color> = match (is_selected, in_head) {
                    (true, _) => Some(if is_focused { SELECTION } else { SELECTION_INACTIVE }),
                    (false, true) => Some(IN_HEAD),
                    (false, false) => None,
                };
                let hover: Color = if in_head { IN_HEAD_HOVER } else { HOVER };
                let text: Color = if commit.is_merge() { TEXT_FAINT } else { TEXT };
                let id: ObjectId = commit.id;
                div()
                    .id(visible)
                    .flex()
                    .items_center()
                    .h(ROW_HEIGHT)
                    .w_full()
                    .pl(text_offset(lane))
                    .pr(px(14.))
                    .gap(px(8.))
                    .text_color(rgb(text))
                    .when_some(background, |row, color| row.bg(rgb(color)))
                    .when(!is_selected, |row| row.hover(|style| style.bg(rgb(hover))))
                    .children(arrival.filter(|(new, _)| *new == id).map(|(_, light)| {
                        div().absolute().inset_0().bg(rgb(ACCENT)).opacity(0.55 * light)
                    }))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when_some(arrival.filter(|(new, _)| *new == id), |subject, (_, light)| {
                                subject.left(px(16. * light.powi(3)))
                            })
                            .when(head == Some(id), |subject| subject.font_weight(gpui::FontWeight::BOLD))
                            .child(snapshot.subject(commit).to_owned()),
                    )
                    .children(decorations(snapshot, &model.sent_tags, index, head == Some(id), list_width))
                    .when(list_width >= AUTHOR_MIN_LIST_WIDTH, |row| {
                        let author: String = snapshot.author(commit).name.clone();
                        row.child(div().flex_none().w(px(AUTHOR_WIDTH)).truncate().child(author))
                    })
                    .when(list_width >= DATE_MIN_LIST_WIDTH, |row| {
                        let date: String = time::short(commit.author_time, today);
                        row.child(div().flex_none().w(px(DATE_WIDTH)).truncate().child(date))
                    })
                    .when(has_hash, |row| {
                        row.child(
                            div()
                                .flex_none()
                                .w(px(HASH_WIDTH))
                                .font_family(MONO_FONT)
                                .text_size(SMALL_FONT_SIZE)
                                .text_color(rgb(TEXT_DIM))
                                .child(id.to_hex_with_len(8).to_string()),
                        )
                    })
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        this.focus.focus(window, cx);
                        logs::action(format_args!("{} commit {id}", clicks(event.click_count)));
                        this.model.update(cx, |model, cx| model.select(id, cx));
                        if event.click_count == 2 {
                            this.open_filtered_file(cx);
                        }
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        logs::action(format_args!("Right click on commit {id}"));
                        this.model.update(cx, |model, cx| model.select(id, cx));
                    }))
                    .into_any_element()
            });
        changes.into_iter().chain(commits).collect()
    }

    /// Row of what is not committed yet.
    fn render_changes(&self, uncommitted: &Uncommitted, is_focused: bool, cx: &Context<Self>) -> AnyElement {
        let model: &RepoModel = self.model.read(cx);
        let is_selected: bool = model.is_on_changes;
        let selection: Color = if is_focused { SELECTION } else { SELECTION_INACTIVE };
        let select = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.focus.focus(window, cx);
            logs::action("Click on the uncommitted changes");
            this.model.update(cx, |model, cx| model.select_changes(cx));
        };
        div()
            .id("uncommitted-changes")
            .flex()
            .items_center()
            .h(ROW_HEIGHT)
            .w_full()
            .pl(text_offset(uncommitted.lane(None)))
            .pr(px(14.))
            .gap(px(8.))
            .bg(rgb(if is_selected { selection } else { IN_HEAD }))
            .when(!is_selected, |row| row.hover(|style| style.bg(rgb(IN_HEAD_HOVER))))
            .child(div().flex_1().min_w_0().truncate().italic().child(tr("Uncommitted changes")))
            .child(div().flex_none().text_color(rgb(TEXT_DIM)).child(count_label(model.status.changes.len())))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                select(this, window, cx);
                if event.click_count == 2 {
                    open_changes(cx);
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, window, cx| select(this, window, cx)))
            .into_any_element()
    }
}

fn open_changes(cx: &mut App) {
    update_layout(cx, |layout| layout.set_open(Panel::Changes, true));
}

fn filter_paths(model: &Entity<RepoModel>, paths: Vec<String>, cx: &mut App) {
    model.update(cx, |model, cx| {
        let filter: Filter = Filter { paths, ..model.filter.clone() };
        model.set_filter(filter, cx);
    });
}

fn select_paths(model: &Entity<RepoModel>, window: &mut Window, cx: &mut App) {
    let state: &RepoModel = model.read(cx);
    let files: Files = Files::Worktree { workdir: state.workdir.clone(), changes: state.status.changes.clone() };
    let picker: FilePicker = FilePicker::new(files, tr("Show history")).selected(state.filter.paths.clone()).allow_none();
    let model: Entity<RepoModel> = model.clone();
    picker.open(tr("Select files"), window, cx, move |selection, _, cx| filter_paths(&model, selection.paths, cx));
}

fn enter_path(model: &Entity<RepoModel>, window: &mut Window, cx: &mut App) {
    let current: String = match model.read(cx).filter.paths.as_slice() {
        [path] => path.clone(),
        _ => String::new(),
    };
    let prompt: Prompt = Prompt::new(tr("Filter by path"), tr("Filter"))
        .message(tr("File or folder, relative to the repository root. Deleted ones work too. Leave empty to show everything."))
        .input("src/app", current)
        .allow_empty();
    let model: Entity<RepoModel> = model.clone();
    prompt::open(prompt, window, cx, move |path, _, cx| {
        let path: String = path.replace('\\', "/");
        filter_paths(&model, if path.is_empty() { Vec::new() } else { vec![path] }, cx);
    });
}

fn authors_by_activity(snapshot: &Snapshot) -> Vec<String> {
    let mut counts: rustc_hash::FxHashMap<&str, usize> = rustc_hash::FxHashMap::default();
    for &index in snapshot.order.iter() {
        *counts.entry(&snapshot.author(&snapshot.commits[index as usize]).name).or_default() += 1;
    }
    let mut names: Vec<(&str, usize)> = counts.into_iter().collect();
    names.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(right.0)));
    names.into_iter().take(60).map(|(name, _)| name.to_owned()).collect()
}

/// Remote and name of a remote branch.
fn place_of<'a>(refs: &Refs, branch: &'a Reference) -> (&'a str, &'a str) {
    refs.split_remote(&branch.name).unwrap_or_default()
}

/// Labels of the refs pointing at a commit, `origin & main` when in sync. Whole names show under the mouse.
fn decorations(
    snapshot: &Snapshot,
    sent_tags: &SentTags,
    commit: u32,
    is_head: bool,
    list_width: f32,
) -> Option<Stateful<Div>> {
    let refs: Option<&Vec<u32>> = snapshot.decorations.get(&commit);
    let is_detached: bool = is_head && snapshot.refs.current_branch().is_none();
    if refs.is_none() && !is_detached { return None; }
    let refs: Vec<&Reference> =
        refs.into_iter().flatten().map(|&position| &snapshot.refs.all[position as usize]).collect();
    let is_current = |reference: &Reference| {
        reference.kind == RefKind::Local && snapshot.refs.current_branch() == Some(reference.name.as_str())
    };
    let mut labels: Vec<(Vec<Color>, String)> = Vec::new();
    let mut paired: Vec<&str> = Vec::new();
    if is_detached {
        labels.push((vec![YELLOW], "HEAD".into()));
    }
    let mut locals: Vec<&Reference> = refs.iter().copied().filter(|reference| reference.kind == RefKind::Local).collect();
    locals.sort_by_key(|reference| !is_current(reference));
    for reference in locals {
        let mut colors: Vec<Color> = vec![REF_GREEN];
        colors.extend(is_current(reference).then_some(YELLOW));
        let mut remotes = refs.iter().filter(|other| other.kind == RefKind::Remote);
        // the one that the branch follows, before another of the same name
        let followed: Option<&String> = snapshot.refs.upstreams.get(&reference.name);
        let upstream: Option<&&Reference> = remotes
            .clone()
            .find(|other| Some(&other.name) == followed && place_of(&snapshot.refs, other).1 == reference.name)
            .or_else(|| remotes.find(|other| place_of(&snapshot.refs, other).1 == reference.name));
        match upstream {
            Some(upstream) => {
                paired.push(&upstream.name);
                let (remote, _): (&str, &str) = place_of(&snapshot.refs, upstream);
                colors.insert(0, PURPLE);
                labels.push((colors, format!("{remote} & {}", reference.name)));
            }
            None => labels.push((colors, reference.name.clone())),
        }
    }
    for reference in &refs {
        match reference.kind {
            RefKind::Remote if !paired.contains(&reference.name.as_str()) => {
                labels.push((vec![PURPLE], reference.name.clone()));
            }
            RefKind::Tag => {
                labels.push((vec![tag_color(sent_tags.contains(&reference.name))], reference.name.clone()));
            }
            RefKind::Stash => labels.push((vec![TAG_GREY], "stash".into())),
            _ => {}
        }
    }
    const SHOWN: usize = 3;
    const SHORT_NAME: usize = 8;
    let has_names: bool = list_width >= REFS_MIN_LIST_WIDTH;
    let hidden: usize = labels.len().saturating_sub(SHOWN);
    let names: String = labels.iter().map(|(_, name)| name.as_str()).collect::<Vec<&str>>().join(", ");
    Some(
        div()
            .id(("refs", commit))
            .flex()
            .flex_none()
            .max_w(px(REFS_MAX_WIDTH.min(list_width * REFS_MAX_SHARE)))
            .items_center()
            .gap(px(8.))
            .text_color(rgb(TEXT_DIM))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(px(8.))
                    .children(labels.into_iter().take(SHOWN).map(|(colors, name)| match has_names {
                        // the long names make room for the short ones
                        true if name.chars().count() > SHORT_NAME => ref_label(colors, name).min_w_0(),
                        true => ref_label(colors, name).flex_none(),
                        false => ref_icons(colors),
                    })),
            )
            .when(hidden > 0, |labels| labels.child(div().flex_none().child(format!("+{hidden}"))))
            .tooltip(move |window, cx| Tooltip::new(names.clone()).build(window, cx)),
    )
}

type Rewriting = fn(&Entity<RepoModel>, ObjectId, &mut Window, &mut App);

fn commit_menu(
    menu: PopupMenu,
    model: &Entity<RepoModel>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let state: &RepoModel = model.read(cx);
    if state.is_on_changes {
        let has_tracked: bool = tracked(&state.status.changes).next().is_some();
        let has_new: bool = new_files(&state.status.changes).next().is_some();
        let entry = |label: &'static str, refusal: Option<&'static str>, ask: fn(&Entity<RepoModel>, &mut Window, &mut App)| {
            let model: Entity<RepoModel> = model.clone();
            PopupMenuItem::new(label).on_choose(move |_, window, cx| ask(&model, window, cx)).unless(refusal)
        };
        return menu
            .item(PopupMenuItem::new(tr("Open changes")).on_choose(|_, _, cx| open_changes(cx)))
            .separator()
            .item(entry(tr("Rollback"), (!has_tracked).then_some(NOTHING_TO_ROLL_BACK), ask_roll_back_all))
            .item(entry(tr("Delete new files"), (!has_new).then_some(NO_NEW_FILE), ask_delete_new));
    }
    let Some(id) = state.selected else { return menu };
    let hash: String = id.to_string();
    let is_head: bool = state.snapshot.refs.head_target() == Some(id);
    let in_head: bool = state.snapshot.row_of(&id).is_some_and(|row| state.snapshot.in_head(state.snapshot.order[row]));
    let commit: Option<&Commit> = state.snapshot.row_of(&id).map(|row| state.snapshot.commit_at(row));
    let is_merge: bool = commit.is_some_and(Commit::is_merge);
    let has_parent: bool = commit.is_some_and(|commit| !commit.parents(&state.snapshot.extra_parents).is_empty());
    let refused: Option<&'static str> = refusal(state, &id, in_head);
    let is_pushed: bool = state.is_pushed(&id);
    let in_progress: Option<&'static str> = state.in_progress();
    let target: String = match &state.snapshot.refs.head {
        Head::Branch(name) => name.clone(),
        _ => "HEAD".into(),
    };
    let git = |label: &str, busy: &'static str, args: &[&str]| {
        let model: Entity<RepoModel> = model.clone();
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        PopupMenuItem::new(label.to_owned()).on_choose(move |_, _, cx| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            model.update(cx, |model, cx| model.git(busy, &args, cx));
        })
    };
    let new_branch: PopupMenuItem = {
        let model: Entity<RepoModel> = model.clone();
        let hash: String = hash.clone();
        PopupMenuItem::new(tr("New branch"))
            .on_choose(move |_, window, cx| ask_new_branch(&model, hash.clone(), window, cx))
    };
    let new_tag: PopupMenuItem = {
        let model: Entity<RepoModel> = model.clone();
        PopupMenuItem::new(tr("New tag")).on_choose(move |_, window, cx| TagDialog::open(model.clone(), id, window, cx))
    };
    let reset: PopupMenuItem = {
        let (model, target): (Entity<RepoModel>, String) = (model.clone(), target.clone());
        PopupMenuItem::new(text!("Reset {target} to here", target))
            .on_choose(move |_, window, cx| ask_reset(&model, id, &target, window, cx))
            .unless(in_progress.or(is_head.then_some(tr("Your branch is already there"))))
    };
    let rewriting = |label: &'static str, refusal: Option<&'static str>, ask: Rewriting| {
        let model: Entity<RepoModel> = model.clone();
        let item: PopupMenuItem = entry(label, is_pushed, cx)?;
        Some(item.on_choose(move |_, window, cx| ask(&model, id, window, cx)).unless(refusal))
    };
    let undo: Option<PopupMenuItem> =
        rewriting(tr("Undo commit"), in_progress, undo_commit).filter(|_| is_head && has_parent);
    let is_alone: bool = is_head && !has_parent;
    let rewrites: [Option<PopupMenuItem>; 3] = [
        rewriting(tr("Reword commit"), refused, ask_reword),
        rewriting(tr("Drop commit"), refused.or(is_alone.then_some(tr("A branch needs one commit at least"))), ask_drop),
        rewriting(tr("Interactive rebase from here"), refused, open_rebase),
    ];
    let back: Option<PopupMenuItem> = state.backup().filter(|_| is_head).and_then(|_| {
        let model: Entity<RepoModel> = model.clone();
        let item: PopupMenuItem = entry(tr("Undo last rewrite"), state.back_loses_pushed(), cx)?;
        Some(item.on_choose(move |_, window, cx| restore(&model, window, cx)))
    });
    let hashes: [(&'static str, String); 2] = [(tr("Full hash"), hash.clone()), (tr("Short hash"), hash[..8].to_owned())];
    let is_simple: bool = is_simple(cx);
    menu.submenu(tr("Copy…"), window, cx, move |menu, _, _| {
        hashes.iter().cloned().fold(menu, |menu, (label, text)| {
            menu.item(PopupMenuItem::new(label).on_choose(move |_, window, cx| copy(text.clone(), label, window, cx)))
        })
    })
    .separator()
    .item(new_branch)
    .when(!is_simple, |menu| {
        menu.item(new_tag)
            .item(git(tr("Checkout"), CHECKING_OUT, &["checkout", "--detach", &hash])
                .unless(in_progress.or(is_head.then_some(tr("You are already on this commit")))))
    })
    .separator()
    .when(!is_simple, |menu| {
        let refusal: Option<&'static str> = match (in_head, is_merge) {
            (true, _) => Some(tr("Your branch already has this commit")),
            (_, true) => Some(tr("A merge has two sides, and Git does not know which one to copy")),
            _ => None,
        };
        menu.item(git(tr("Cherry-pick"), later("Cherry-picking…"), &["cherry-pick", &hash]).unless(in_progress.or(refusal)))
    })
    .item(git(tr("Revert this commit"), later("Reverting…"), &revert_args(&hash, is_merge))
        .unless(in_progress.or((!in_head).then_some(NOT_IN_BRANCH))))
    .when(!is_simple, |menu| menu.separator())
    .when_some(undo, |menu, undo| menu.item(undo))
    .when(!is_simple, |menu| {
        rewrites.into_iter().flatten().chain([reset]).chain(back).fold(menu, PopupMenu::item)
    })
}

impl Focusable for LogPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for LogPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model: &RepoModel = self.model.read(cx);
        let count: usize = model.row_count() + self.shift();
        // the status bar tells
        let is_loading: bool = !model.snapshot.complete || model.is_reading_paths();
        let decoration: GraphDecoration = GraphDecoration {
            snapshot: model.snapshot.clone(),
            filtered: model.rows.clone(),
            head_row: model.snapshot.refs.head_target().and_then(|id| model.snapshot.row_of(&id)),
            uncommitted: self.uncommitted,
        };
        let menu_model: Entity<RepoModel> = self.model.clone();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .id("log")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .map(|list| {
                        if count == 0 {
                            return list.when(!is_loading, |list| list.child(empty_state(tr("No commits to show"))));
                        }
                        list.child(
                            uniform_list("commits", count, cx.processor(Self::render_rows))
                                .size_full()
                                .track_scroll(&self.scroll)
                                .with_decoration(decoration),
                        )
                        .child(Scrollbar::vertical(&self.scroll))
                    })
                    .context_menu(move |menu, window, cx| commit_menu(menu, &menu_model, window, cx)),
            )
    }
}
