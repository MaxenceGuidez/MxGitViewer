use super::branch_actions::BranchAction;
use super::branches_panel::checkout_args;
use super::layout::is_simple;
use super::model::{CHECKING_OUT, RepoModel};
use super::theme::*;
use super::tips::Hint;
use super::widgets::{empty_state, icon, hinted, search_field};
use gpui::{
    AnyElement, App, AppContext as _, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder as _, px, rgb, uniform_list,
};
use gpui_component::input::{InputEvent, InputState, MoveDown, MoveUp};
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::git::refs::{RefKind, Refs};
use mx_git_viewer::language::{english, later, tr};
use mx_git_viewer::logs;
use std::ops::Range;

const MAX_VISIBLE_ROWS: usize = 16;

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Action(BranchAction),
    Title(&'static str),
    Branch { kind: RefKind, name: SharedString, upstream: Option<SharedString>, is_current: bool },
}

impl Row {
    fn can_be_picked(&self) -> bool {
        !matches!(self, Self::Title(_))
    }
}

/// Searchable list of branches: picking one checks it out.
pub struct BranchPicker {
    model: Entity<RepoModel>,
    search: Entity<InputState>,
    rows: Vec<Row>,
    selected: usize,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for BranchPicker {}

impl BranchPicker {
    pub fn new(model: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search: Entity<InputState> = cx.new(|cx| hinted(later("Search for branches"), window, cx));
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.rebuild(cx),
                InputEvent::PressEnter { .. } => this.pick(this.selected, window, cx),
                _ => {}
            }),
            cx.observe(&model, |this, _, cx| this.rebuild(cx)),
        ];
        let mut picker: Self = Self {
            model,
            search,
            rows: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        picker.rebuild(cx);
        picker
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let query: String = self.search.read(cx).value().trim().to_lowercase();
        let rows: Vec<Row> = rows(&self.model.read(cx).snapshot.refs, &query, !is_simple(cx));
        if rows == self.rows { return; }
        self.rows = rows;
        // enter goes to the first match, but creates nothing by surprise
        let first: Option<usize> = self.rows.iter().position(|row| matches!(row, Row::Branch { is_current: false, .. }));
        self.selected = first.unwrap_or(0);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn step(&mut self, is_down: bool, cx: &mut Context<Self>) {
        let can_be_picked = |index: &usize| self.rows[*index].can_be_picked();
        let next: Option<usize> = if is_down {
            (self.selected + 1..self.rows.len()).find(can_be_picked)
        } else {
            (0..self.selected.min(self.rows.len())).rev().find(can_be_picked)
        };
        let Some(next) = next else { return };
        self.selected = next;
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index) else { return };
        match row {
            Row::Branch { name, .. } => logs::action(format_args!("Pick the branch {name}")),
            Row::Action(action) => logs::action(format_args!("Pick “{}”", english(action.name()))),
            Row::Title(_) => {}
        }
        match row {
            Row::Title(_) => return,
            Row::Action(action) => action.run(&self.model, window, cx),
            Row::Branch { is_current: true, .. } => {}
            Row::Branch { .. } if self.model.read(cx).in_progress().is_some() => return,
            Row::Branch { kind, name, .. } => {
                let args: Vec<String> = checkout_args(&self.model.read(cx).snapshot.refs, *kind, name);
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                self.model.update(cx, |model, cx| model.git(CHECKING_OUT, &args, cx));
            }
        }
        cx.emit(DismissEvent);
    }

    fn render_rows(&mut self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range.filter_map(|index| Some((index, self.rows.get(index)?.clone()))).map(|(index, row)| self.render_row(index, row, cx)).collect()
    }

    fn render_row(&self, index: usize, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let line = || div().flex().items_center().h(ROW_HEIGHT).w_full().px(px(8.)).gap(px(7.));
        let is_selected: bool = index == self.selected;
        let is_left: bool = matches!(row, Row::Branch { is_current: false, .. });
        let refusal: Option<&'static str> = self.model.read(cx).in_progress().filter(|_| is_left);
        let hint: Option<Hint> = match &row {
            Row::Action(action) => Some(action.hint()),
            Row::Title(_) | Row::Branch { .. } => None,
        };
        let drawn = |name: &str, color: u32| icon(name, px(14.), rgb(color)).into_any_element();
        let (glyph, label, upstream): (AnyElement, SharedString, Option<SharedString>) = match row {
            Row::Title(title) => {
                return line().text_size(SMALL_FONT_SIZE).text_color(rgb(TEXT_FAINT)).child(title).into_any_element();
            }
            Row::Action(action) => (action.draw(px(14.), TEXT_DIM), action.name().into(), None),
            Row::Branch { name, is_current: true, upstream, .. } => (drawn("tag", YELLOW), name, upstream),
            Row::Branch { name, upstream, .. } => (drawn("git-branch", TEXT_DIM), name, upstream),
        };
        line()
            .id(("branch", index))
            .when_some(refusal, |row, reason| {
                row.text_color(rgb(TEXT_FAINT)).tooltip(move |window, cx| Tooltip::new(reason).build(window, cx))
            })
            .when_some(hint, |row, hint| row.tooltip(move |window, cx| hint.show(window, cx)))
            .rounded(px(5.))
            .when(is_selected, |row| row.bg(rgb(SELECTION)))
            .when(!is_selected, |row| row.hover(|style| style.bg(rgb(CONTROL_HOVER))))
            .child(glyph)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .children(upstream.map(|upstream| {
                div().max_w(px(140.)).truncate().text_size(SMALL_FONT_SIZE).text_color(rgb(TEXT_FAINT)).child(upstream)
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.pick(index, window, cx)))
            .into_any_element()
    }
}

fn rows(refs: &Refs, query: &str, has_remotes: bool) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    if query.is_empty() {
        rows.extend(BranchAction::all(refs, has_remotes).into_iter().map(Row::Action));
    }
    let current: Option<&str> = refs.current_branch();
    for (title, kind) in [(tr("Local"), RefKind::Local), (tr("Remote"), RefKind::Remote)] {
        let mut branches: Vec<Row> = refs
            .of_kind(kind)
            .filter(|reference| reference.name.to_lowercase().contains(query))
            .map(|reference| Row::Branch {
                kind,
                name: reference.name.clone().into(),
                upstream: refs.upstreams.get(&reference.name).filter(|_| kind == RefKind::Local).cloned().map(Into::into),
                is_current: kind == RefKind::Local && current == Some(reference.name.as_str()),
            })
            .collect();
        if branches.is_empty() { continue; }
        branches.sort_by_key(|row| !matches!(row, Row::Branch { is_current: true, .. }));
        rows.push(Row::Title(title));
        rows.append(&mut branches);
    }
    rows
}

impl Focusable for BranchPicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

impl Render for BranchPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count: usize = self.rows.len();
        div()
            .flex()
            .flex_col()
            .w(px(360.))
            .gap(px(6.))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                cx.stop_propagation();
                this.step(true, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                cx.stop_propagation();
                this.step(false, cx);
            }))
            .child(search_field(&self.search))
            .child(
                div()
                    .relative()
                    .h(ROW_HEIGHT * count.clamp(1, MAX_VISIBLE_ROWS) as f32)
                    .when(count == 0, |list| list.child(empty_state(tr("No matching branch"))))
                    .child(
                        uniform_list("branch-rows", count, cx.processor(Self::render_rows))
                            .size_full()
                            .track_scroll(&self.scroll),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gix::ObjectId;
    use mx_git_viewer::git::refs::{Head, Reference};
    use mx_git_viewer::git::remotes::Remote;

    #[test]
    fn the_current_branch_comes_first_and_searches_keep_only_matches() {
        let reference = |kind: RefKind, name: &str| Reference {
            kind,
            name: name.to_owned(),
            target: ObjectId::null(gix::hash::Kind::Sha1),
            annotation: None,
        };
        let refs: Refs = Refs {
            all: vec![
                reference(RefKind::Local, "feature/Gear"),
                reference(RefKind::Local, "main"),
                reference(RefKind::Remote, "origin/main"),
                reference(RefKind::Tag, "v1"),
            ],
            head: Head::Branch("main".into()),
            ..Refs::default()
        };
        let names = |query: &str| -> Vec<String> {
            rows(&refs, query, true)
                .iter()
                .map(|row| match row {
                    Row::Action(BranchAction::Requests(hosted)) => hosted.requests(),
                    Row::Action(action) => action.id().to_owned(),
                    Row::Title(title) => (*title).to_owned(),
                    Row::Branch { name, .. } => name.to_string(),
                })
                .collect()
        };
        assert_eq!(names(""), ["new-branch", "remotes", "Local", "main", "feature/Gear", "Remote", "origin/main"]);
        assert_eq!(rows(&refs, "", false)[..2], [Row::Action(BranchAction::New), Row::Title("Local")]);
        assert_eq!(names("gear"), ["Local", "feature/Gear"]);
        assert!(names("v1").is_empty());
        let address: String = "https://github.com/owner/shop.git".to_owned();
        let hosted: Refs = Refs { remotes: vec![Remote { name: "origin".to_owned(), address, push_address: None }], ..refs.clone() };
        let first = |has_remotes: bool| rows(&hosted, "", has_remotes).swap_remove(if has_remotes { 2 } else { 1 });
        assert!(matches!(first(true), Row::Action(BranchAction::Requests(hosted)) if hosted.requests() == "https://github.com/owner/shop/pulls"));
        assert_eq!(first(false), Row::Title("Local"));
    }
}
