use super::drops;
use super::layout::{self, Divider, DraggedDivider, GAP, Resize, SharedLayout, is_simple, layout, update_layout};
use super::model::{Document, ModelEvent, RepoModel};
use super::motion::{Slide, Unfold, tucked};
use super::prompt::{self, Prompt};
use super::theme::*;
use super::time;
use super::tree::{Node, TreeRow, flat_rows, tree_rows};
use super::widgets::{
    button, copy, dragged_label, empty_state, file_label, icon, icon_button, change_icon, path_menus,
    ref_label, selectable, toggle_button, toolbar,
    MenuEntry as _, TextButton,
};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, DragMoveEvent, ElementId, Entity, FocusHandle, HighlightStyle, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Render, ScrollHandle, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task, UniformListScrollHandle, Window,
    div, prelude::FluentBuilder as _, px, relative, uniform_list,
};
use gpui_base::TextSelection;
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::Disableable as _;
use gpui_component::scroll::Scrollbar;
use anyhow::{Context as _, Result};
use mx_git_viewer::filesystem::shell;
use mx_git_viewer::git::{ObjectId, command};
use mx_git_viewer::language::{counted, later, tr};
use mx_git_viewer::text;
use mx_git_viewer::logs;
use mx_git_viewer::settings::Panel;
use mx_git_viewer::git::compare::{Comparison, Own, Place};
use mx_git_viewer::git::details::{CommitDetails, Person};
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::git::refs::{RefKind, Refs};
use mx_git_viewer::git::stash::Stash;
use mx_git_viewer::git::status::{ChangeKind, FileChange, split_path};
use mx_git_viewer::git::submodules::SubmoduleChange;
use mx_git_viewer::git::tags::Annotation;
use rustc_hash::FxHashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// File dragged to another application, as it is in the commit on screen.
struct DraggedFile(Document);

pub struct DetailsPanel {
    model: Entity<RepoModel>,
    collapsed: FxHashSet<String>,
    /// Grouping the rows were made with.
    was_flat: bool,
    folding: Slide,
    unfold: Unfold,
    rows: Vec<TreeRow>,
    selected: Option<usize>,
    shown: Option<ObjectId>,
    /// Commits of the branches that were compared last.
    compared: Option<(ObjectId, ObjectId)>,
    /// File whose history is on screen, under the name it had in this commit.
    followed: Option<String>,
    /// Tags of the commit that have a message, and what is known of them.
    tags: Vec<(String, ObjectId)>,
    annotations: Vec<Annotation>,
    /// Tag whose card was clicked last, unless something else was.
    pointed_tag: Option<String>,
    annotations_task: Option<Task<()>>,
    /// Height of the panel, given by the one that places it.
    pub height: f32,
    resize: Option<Resize>,
    scroll: UniformListScrollHandle,
    message_scroll: ScrollHandle,
    /// Of the text of the commit, so that the shortcut to copy goes to what is selected there.
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl DetailsPanel {
    pub fn new(model: Entity<RepoModel>, cx: &mut Context<Self>) -> Self {
        let subscriptions: Vec<Subscription> = vec![
            cx.subscribe(&model, |this, _, event, cx| {
                if matches!(event, ModelEvent::LogChanged) {
                    this.follow_tags(cx);
                }
                if matches!(event, ModelEvent::TagsSent) {
                    cx.notify();
                }
                let is_concerned: bool = match event {
                    ModelEvent::DetailsChanged => true,
                    ModelEvent::StatusChanged => this.model.read(cx).is_on_changes,
                    _ => false,
                };
                if is_concerned {
                    this.rebuild(cx);
                }
            }),
            cx.observe_global::<SharedLayout>(|this, cx| {
                if this.was_flat != layout(cx).is_details_flat {
                    this.rebuild(cx);
                }
            }),
        ];
        let mut panel: Self = Self {
            model,
            collapsed: FxHashSet::default(),
            was_flat: false,
            folding: Slide::new(!layout(cx).is_details_flat),
            unfold: Unfold::default(),
            rows: Vec::new(),
            selected: None,
            shown: None,
            compared: None,
            followed: None,
            tags: Vec::new(),
            annotations: Vec::new(),
            pointed_tag: None,
            annotations_task: None,
            height: 0.,
            resize: None,
            scroll: UniformListScrollHandle::new(),
            message_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        panel.rebuild(cx);
        panel
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let details: Option<Arc<CommitDetails>> = self.model.read(cx).details.clone();
        let compared: Option<(ObjectId, ObjectId)> =
            self.model.read(cx).compared.as_ref().map(|comparison| (comparison.from.id, comparison.to.id));
        if self.compared != compared {
            self.compared = compared;
            self.selected = None;
        }
        self.was_flat = layout(cx).is_details_flat;
        let changes: &[FileChange] = self.changes(cx);
        let indexes: Vec<usize> = (0..changes.len()).collect();
        self.rows = match self.was_flat {
            true => flat_rows(&indexes),
            false => tree_rows(changes, &indexes, &|path| !self.collapsed.contains(path)),
        };
        let id: Option<ObjectId> = details.as_ref().map(|details| details.id);
        let followed: Option<String> = id.and_then(|id| self.model.read(cx).filtered_file_in(&id).map(str::to_owned));
        if self.shown != id || (self.followed != followed && followed.is_some()) {
            self.shown = id;
            // in the history of a file, that file is the one to look at
            self.selected = details.as_ref().and_then(|details| {
                details.changes.iter().position(|change| Some(&change.path) == followed.as_ref())
            });
            let is_selected = |row: &TreeRow| matches!(row.node, Node::File { index } if Some(index) == self.selected);
            let row: usize = self.rows.iter().position(is_selected).unwrap_or_default();
            self.scroll.scroll_to_item(row, gpui::ScrollStrategy::Center);
        }
        self.followed = followed;
        self.follow_tags(cx);
        cx.notify();
    }

    /// Reads the messages of the tags of this commit, unless they are there.
    fn follow_tags(&mut self, cx: &mut Context<Self>) {
        let model: &RepoModel = self.model.read(cx);
        let of_commit = |id: ObjectId| model.snapshot.refs.of_kind(RefKind::Tag).filter(move |tag| tag.target == id);
        let tags: Vec<(String, ObjectId)> = self
            .shown
            .into_iter()
            .flat_map(of_commit)
            .filter_map(|tag| Some((tag.name.clone(), tag.annotation?)))
            .collect();
        if self.tags == tags { return; }
        self.tags = tags.clone();
        self.annotations.clear();
        self.pointed_tag = None;
        cx.notify();
        if tags.is_empty() {
            self.annotations_task = None;
            return;
        }
        let read: Task<Vec<Annotation>> = self.model.read(cx).read_annotations(tags, cx);
        self.annotations_task = Some(cx.spawn(async move |this, cx| {
            let annotations: Vec<Annotation> = read.await;
            let _ = this.update(cx, |this, cx| {
                this.annotations = annotations;
                cx.notify();
            });
        }));
    }

    /// Files of what is selected in the history.
    fn changes<'a>(&self, cx: &'a App) -> &'a [FileChange] {
        let model: &RepoModel = self.model.read(cx);
        match &model.details {
            _ if model.is_on_changes => &model.status.changes,
            Some(details) => &details.changes,
            None => model.compared.as_ref().map_or(&[], |comparison| &comparison.changes),
        }
    }

    fn document_of(&self, change: &FileChange, cx: &App) -> Document {
        let model: &RepoModel = self.model.read(cx);
        let new_files: Option<ObjectId> =
            model.details.as_ref().and_then(|details| details.stash?.new_files).filter(|_| change.kind == ChangeKind::Untracked);
        if let Some(id) = new_files {
            // Git keeps them apart, in a commit without any parent
            let change: FileChange = FileChange { kind: ChangeKind::Added, ..change.clone() };
            return Document::Diff { source: DiffSource::Commit { id, parent: None }, change };
        }
        let source: DiffSource = match (&model.compared, &model.details) {
            (Some(comparison), _) => DiffSource::Commit { id: comparison.to.id, parent: Some(comparison.base) },
            (_, Some(details)) => DiffSource::Commit { id: details.id, parent: details.parents.first().copied() },
            _ => DiffSource::Worktree,
        };
        Document::Diff { source, change: change.clone() }
    }

    fn open_diff(&self, index: usize, cx: &mut Context<Self>) {
        let Some(change) = self.changes(cx).get(index) else { return };
        let document: Document = self.document_of(change, cx);
        self.model.update(cx, |_, cx| cx.emit(ModelEvent::Open(document)));
    }

    fn render_rows(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let count: usize = self.rows.len();
        self.unfold.draw(range, count, TREE_ROW_HEIGHT, window, |range| self.draw_rows(range, cx))
    }

    fn draw_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range
            .filter_map(|index| Some((index, self.rows.get(index)?.clone())))
            .map(|(index, row)| {
                let base = div()
                    .id(index)
                    .flex()
                    .items_center()
                    .h(TREE_ROW_HEIGHT)
                    .w_full()
                    .pl(px(8. + 16. * row.depth as f32))
                    .pr(px(8.))
                    .gap(px(5.))
                    .rounded(px(5.));
                match row.node {
                    Node::Directory { path, label, count } => {
                        let is_open: bool = !self.collapsed.contains(&path);
                        base.hover(|style| style.bg(rgb(HOVER)))
                            .child(self.unfold.chevron(index, is_open))
                            .child(icon("folder", px(14.), rgb(FOLDER)))
                            .child(div().truncate().child(label))
                            .child(div().flex_none().text_color(rgb(TEXT_FAINT)).child(count_label(count)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                logs::action(format_args!("Click on {path} in the commit"));
                                let is_open: bool = this.collapsed.remove(&path);
                                if !is_open {
                                    this.collapsed.insert(path.clone());
                                }
                                let before: usize = this.rows.len();
                                this.unfold.turn(index, is_open, cx);
                                this.rebuild(cx);
                                this.unfold.follow(before, this.rows.len());
                            }))
                            .into_any_element()
                    }
                    Node::File { index: file } => {
                        // the tree can be one refresh behind the details
                        let Some(change) = self.changes(cx).get(file) else { return base.into_any_element() };
                        let is_selected: bool = self.selected == Some(file);
                        let document: Document = self.document_of(change, cx);
                        let workdir: PathBuf = self.model.read(cx).workdir.clone();
                        base.when(is_selected, |row| row.bg(rgb(SELECTION)))
                            .when(!is_selected, |row| row.hover(|style| style.bg(rgb(HOVER))))
                            .child(div().flex_none().w(px(if self.was_flat { 0. } else { 14. })))
                            .child(change_icon(change))
                            .child(file_label(change, cx))
                            .child(secondary_label(change, self.was_flat))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected = Some(file);
                                this.open_diff(file, cx);
                                cx.notify();
                            }))
                            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                                if let Some(change) = this.changes(cx).get(file) {
                                    logs::action(format_args!("Right click on {} in the commit", change.path));
                                }
                                this.selected = Some(file);
                                cx.notify();
                            }))
                            .on_drag(DraggedFile(document), move |dragged, _, window, cx| {
                                drops::carry(vec![dragged.0.clone()], workdir.clone(), window, cx);
                                let label: String = dragged.0.file_name().to_owned();
                                cx.new(|_| dragged_label(label))
                            })
                            .into_any_element()
                    }
                }
            })
            .collect()
    }

    /// Every branch that points at a commit. The tags have their cards.
    fn labels(&self, id: &ObjectId, cx: &App) -> Vec<Div> {
        let refs: &Refs = &self.model.read(cx).snapshot.refs;
        let head: Option<Div> = (refs.head_target() == Some(*id)).then(|| ref_label([YELLOW], selectable("head", "HEAD")));
        let others = refs
            .all
            .iter()
            .filter(|reference| reference.target == *id && reference.kind != RefKind::Tag)
            .enumerate()
            .map(|(index, reference)| {
                ref_label([ref_color(reference.kind)], selectable(("reference", index), reference.name.clone()))
            });
        head.into_iter().chain(others).collect()
    }

    /// Puts the buttons in place at once.
    pub fn settle(&self, cx: &App) {
        self.folding.snap(!is_simple(cx) && !layout(cx).is_details_flat);
    }

    fn annotation(&self, tag: &str) -> Option<&Annotation> {
        self.annotations.iter().find(|annotation| annotation.tag == tag)
    }

    /// Every tag of a commit, with what its annotation tells once it is read.
    fn tag_cards(&self, id: &ObjectId, cx: &Context<Self>) -> Vec<Div> {
        let model: &RepoModel = self.model.read(cx);
        model
            .snapshot
            .refs
            .of_kind(RefKind::Tag)
            .filter(|tag| tag.target == *id)
            .enumerate()
            .map(|(index, tag)| {
                let name: String = tag.name.clone();
                let color: Color = tag_color(model.sent_tags.contains(&tag.name));
                render_tag(index, &tag.name, color, self.annotation(&tag.name)).capture_any_mouse_down(
                    cx.listener(move |this, _, _, _| this.pointed_tag = Some(name.clone())),
                )
            })
            .collect()
    }

    fn render_information(&self, details: &CommitDetails, cx: &mut Context<Self>) -> Stateful<Div> {
        let (subject, body) = details.message.split_once('\n').unwrap_or((&details.message, ""));
        let hash: String = details.id.to_string();
        let (copied, whole): (String, String) = (hash.clone(), hash.clone());
        let is_same_person: bool =
            details.author.name == details.committer.name && details.author.email == details.committer.email;
        let parents: Vec<ObjectId> = details.parents.clone();
        let information: Stateful<Div> = div()
            // another commit starts without any selection
            .id(ElementId::Name(hash.clone().into()))
            .track_focus(&self.focus)
            .cursor_text()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.message_scroll)
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .font_family(MONO_FONT)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(selectable("subject", subject.to_owned())),
            )
            .when(!body.trim().is_empty(), |panel| {
                panel.child(div().font_family(MONO_FONT).text_size(SMALL_FONT_SIZE).child(selectable("body", body.trim().to_owned())))
            });
        if is_simple(cx) {
            let author: &Person = &details.author;
            return information.child(
                div()
                    .text_color(rgb(TEXT_DIM))
                    .child(selectable("author", format!("{}, {}", author.name, time::at(author.time)))),
            );
        }
        let labels: Vec<Div> = self.labels(&details.id, cx);
        information
            .when(!labels.is_empty(), |panel| {
                panel.child(div().flex().flex_wrap().gap_x(px(10.)).gap_y(px(4.)).children(labels))
            })
            .children(self.tag_cards(&details.id, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().text_color(rgb(TEXT_DIM)).child(tr("Commit")))
                    .child(
                        div()
                            .id("copy-hash")
                            .font_family(MONO_FONT)
                            .text_color(rgb(LINK))
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .child(selectable("hash", hash[..10].to_owned()))
                            .on_click(move |_, window, cx| {
                                // the mouse was selecting
                                if TextSelection::has_selection(window, cx) { return; }
                                copy(copied.clone(), tr("Full hash"), window, cx);
                            }),
                    )
                    .child(
                        icon_button("copy-full-hash", "copy", tr("Copy full hash"), true)
                            .cursor_pointer()
                            // as thin as the line it is in
                            .size(px(20.))
                            .on_click(move |_, window, cx| copy(whole.clone(), tr("Full hash"), window, cx)),
                    ),
            )
            .child(person(tr("Author"), &details.author))
            .when(!is_same_person, |panel| panel.child(person(tr("Committer"), &details.committer)))
            .when(!parents.is_empty(), |panel| {
                let title: &str = if parents.len() > 1 { tr("Parents") } else { tr("Parent") };
                panel.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(div().text_color(rgb(TEXT_DIM)).child(title.to_owned()))
                        .children(parents.into_iter().enumerate().map(|(index, parent)| {
                            div()
                                .id(("parent", index))
                                .font_family(MONO_FONT)
                                .text_color(rgb(LINK))
                                .cursor_pointer()
                                .hover(|style| style.underline())
                                .child(selectable("hash", parent.to_string()[..10].to_owned()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if TextSelection::has_selection(window, cx) { return; }
                                    this.model.update(cx, |model, cx| model.reveal(parent, cx));
                                }))
                        })),
                )
            })
    }
}

impl DetailsPanel {
    fn render_stash(&self, details: &CommitDetails, cx: &mut Context<Self>) -> Stateful<Div> {
        let model: &RepoModel = self.model.read(cx);
        let refusal: Option<&'static str> = model.in_progress();
        let stash: Option<&Stash> = model.stashes.iter().find(|stash| stash.id == details.id);
        let action = |id: &'static str, label: &'static str, running: &'static str, command: &'static str| {
            let reference: Option<String> = stash.map(|stash| stash.reference.clone());
            let button: TextButton = button(id, tr(label)).outline().disabled(refusal.is_some() || reference.is_none());
            let button: TextButton = match refusal {
                Some(refusal) => button.tooltip(refusal),
                None => button,
            };
            button.on_click(cx.listener(move |this, _, _, cx| {
                let Some(reference) = &reference else { return };
                this.model.update(cx, |model, cx| model.git(running, &["stash", command, reference], cx));
            }))
        };
        div()
            .id(ElementId::Name(details.id.to_string().into()))
            .track_focus(&self.focus)
            .cursor_text()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.message_scroll)
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .font_family(MONO_FONT)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(selectable("subject", details.message.clone())),
            )
            .child(
                div()
                    .text_color(rgb(TEXT_DIM))
                    .child(selectable("time", text!("Put aside {value}", value = time::at(details.author.time)))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(action("pop-stash", later("Pop"), later("Unstashing…"), "pop"))
                    .child(action("apply-stash", later("Apply"), later("Applying…"), "apply")),
            )
    }

    /// What each side of a comparison has of its own. A click on a commit goes to it.
    fn render_comparison(&self, comparison: &Comparison, cx: &mut Context<Self>) -> Stateful<Div> {
        let (from, to): (&str, &str) = (&comparison.from.name, &comparison.to.name);
        let summary: String = match comparison.only_to.count {
            0 => text!("{to} has nothing that {from} does not have.", to, from),
            _ => text!("The files above are the ones that {to} changed since it left {from}.", to, from),
        };
        div()
            .id(ElementId::Name(format!("{}...{}", comparison.from.id, comparison.to.id).into()))
            .track_focus(&self.focus)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.message_scroll)
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .font_family(MONO_FONT)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(selectable("compared", text!("{to} compared with {from}", to, from))),
            )
            .child(div().text_color(rgb(TEXT_DIM)).child(summary))
            .children(self.render_own("to", to, &comparison.only_to, cx))
            .children(self.render_own("from", from, &comparison.only_from, cx))
    }

    fn render_own(&self, side: &'static str, name: &str, own: &Own, cx: &mut Context<Self>) -> Option<Div> {
        if own.count == 0 { return None; }
        let title: String = match own.count {
            1 => text!("1 commit only in {name}", name),
            count => text!("{count} commits only in {name}", count, name),
        };
        let hidden: usize = own.count - own.commits.len();
        let rows: Vec<Stateful<Div>> = own
            .commits
            .iter()
            .enumerate()
            .map(|(index, (id, subject))| {
                let id: ObjectId = *id;
                div()
                    .id((side, index))
                    .flex()
                    .gap(px(8.))
                    .cursor_pointer()
                    .hover(|row| row.underline())
                    .child(div().flex_none().font_family(MONO_FONT).text_color(rgb(LINK)).child(id.to_hex_with_len(8).to_string()))
                    .child(div().flex_1().min_w_0().truncate().child(subject.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        logs::action(format_args!("Click on the commit {id} of the comparison"));
                        this.model.update(cx, |model, cx| model.reveal_past_filters(id, cx));
                    }))
            })
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(4.))
                .child(div().text_color(rgb(TEXT_DIM)).child(title))
                .children(rows)
                .when(hidden > 0, |list| list.child(div().text_color(rgb(TEXT_DIM)).child(text!("and {hidden} more", hidden)))),
        )
    }
}

/// Entries that put a file back as it was in a commit, or before it.
fn version_entries(
    menu: PopupMenu,
    model: &Entity<RepoModel>,
    id: ObjectId,
    parent: Option<ObjectId>,
    change: &FileChange,
    cx: &App,
) -> PopupMenu {
    if change.submodule.is_some() { return menu; }
    let refusal: Option<&'static str> = model.read(cx).in_progress();
    let entry = |label: &'static str, commit: ObjectId, path: String| {
        let model: Entity<RepoModel> = model.clone();
        PopupMenuItem::new(tr(label))
            .on_choose(move |_, window, cx| ask_version(&model, commit, path.clone(), window, cx))
            .unless(refusal)
    };
    let before: Option<ObjectId> = parent.filter(|_| change.kind != ChangeKind::Added);
    menu.when(change.kind != ChangeKind::Deleted, |menu| {
        menu.item(entry(later("Take this version"), id, change.path.clone()))
    })
    .when_some(before, |menu, before| {
        let path: String = change.old_path.as_ref().unwrap_or(&change.path).clone();
        menu.item(entry(later("Take the version before"), before, path))
    })
}

/// Asks first when the file has changes that are not committed.
fn ask_version(model: &Entity<RepoModel>, commit: ObjectId, path: String, window: &mut Window, cx: &mut App) {
    let name: String = split_path(&path).1.to_owned();
    let is_changed: bool = model.read(cx).change_of(&path).is_some_and(|change| change.kind != ChangeKind::Deleted);
    let model: Entity<RepoModel> = model.clone();
    let title: String = text!("Replace your version of {name}?", name);
    let take = move |cx: &mut App| {
        let (path, done): (String, String) = (path.clone(), text!("{name} is back as it was", name));
        model.update(cx, |model, cx| {
            let job = move |workdir: &Path| take_version(workdir, &commit, &path);
            model.execute(later("Restoring…"), Some(done.into()), job, cx).detach();
        });
    };
    if !is_changed {
        take(cx);
        return;
    }
    let prompt: Prompt = Prompt::new(title, tr("Replace"))
        .message(tr("It has changes that are not committed. Your version goes to the recycle bin."))
        .danger();
    prompt::open(prompt, window, cx, move |_, _, cx| take(cx));
}

fn take_version(workdir: &Path, commit: &ObjectId, path: &str) -> Result<()> {
    let file: PathBuf = workdir.join(path).components().collect();
    // the list of changes can be late, and has none of the ignored files
    if file.is_file() && !command::is_committed(workdir, path)? {
        shell::recycle(&[file]).context(later("Your version could not be kept in the recycle bin: nothing was replaced"))?;
    }
    command::restore_version(workdir, commit, path)
}

/// Card of a tag: its name, then who made it and its message when it has them.
fn render_tag(index: usize, name: &str, color: Color, annotation: Option<&Annotation>) -> Div {
    let tagger: Option<&Person> = annotation.and_then(|annotation| annotation.tagger.as_ref());
    let message: Option<&String> = annotation.map(|annotation| &annotation.message).filter(|message| !message.is_empty());
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(6.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(8.))
        .bg(rgb(RAISED))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .child(icon("tag", px(14.), rgb(color)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(selectable(("tag", index), name.to_owned())),
                ),
        )
        .children(tagger.map(|tagger| {
            let origin: String = format!("{}, {}", tagger.name, time::at(tagger.time));
            div()
                .text_size(SMALL_FONT_SIZE)
                .text_color(rgb(TEXT_DIM))
                .child(selectable(("tagger", index), origin))
        }))
        .children(message.map(|message| {
            div()
                .font_family(MONO_FONT)
                .text_size(SMALL_FONT_SIZE)
                .child(selectable(("annotation", index), message.clone()))
        }))
}

/// Stands for the message of a commit that is not there yet.
fn render_uncommitted(count: usize) -> Stateful<Div> {
    let text: String = counted(count, "1 file differs from the last commit.", "{count} files differ from the last commit.");
    div()
        .id("uncommitted")
        .size_full()
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(div().font_family(MONO_FONT).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Uncommitted changes")))
        .child(div().text_color(rgb(TEXT_DIM)).child(text))
        .child(div().flex().child(button("open-changes", tr("Open changes")).outline().on_click(|_, _, cx| {
            update_layout(cx, |layout| layout.set_open(Panel::Changes, true));
        })))
}

fn person(role: &'static str, person: &Person) -> impl IntoElement {
    // one text, so that it is copied on one line
    let text: String = format!("{role} {} {}", person.name, person.email);
    let dim: HighlightStyle = HighlightStyle { color: Some(rgb(TEXT_DIM).into()), ..HighlightStyle::default() };
    let dims: [(Range<usize>, HighlightStyle); 2] =
        [0..role.len(), text.len() - person.email.len()..text.len()].map(|range| (range, dim));
    div()
        .flex()
        .flex_col()
        .id(role)
        .child(selectable("person", text).highlights(dims))
        .child(div().text_color(rgb(TEXT_DIM)).child(selectable("time", time::at(person.time))))
}

pub fn count_label(count: usize) -> String {
    counted(count, "1 file", "{count} files")
}

/// Directory in flat lists, previous name of renamed files.
pub fn secondary_label(change: &FileChange, is_flat: bool) -> impl IntoElement {
    let text: String = match &change.old_path {
        Some(old_path) => text!("from {old_path}", old_path),
        None => {
            let directory: &str = if is_flat { change.directory() } else { "" };
            let nature: &str = match change.submodule {
                _ if change.is_repository() => tr("Git repository"),
                Some(SubmoduleChange { is_moved: false, is_dirty: true }) => tr("Submodule, files changed inside"),
                Some(_) => tr("Submodule"),
                None => "",
            };
            [directory, nature].into_iter().filter(|part| !part.is_empty()).collect::<Vec<&str>>().join(", ")
        }
    };
    div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_FAINT)).child(text)
}

impl Render for DetailsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model: &RepoModel = self.model.read(cx);
        let details: Option<Arc<CommitDetails>> = model.details.clone();
        let compared: Option<Arc<Comparison>> = model.compared.clone();
        if details.is_none() && compared.is_none() && !model.is_on_changes {
            return div().size_full().child(empty_state(tr("Select a commit"))).into_any_element();
        }
        let changed: usize = self.changes(cx).len();
        let information: Stateful<Div> = match (&compared, &details) {
            (Some(comparison), _) => self.render_comparison(comparison, cx),
            (_, Some(details)) if details.stash.is_some() => self.render_stash(details, cx),
            (_, Some(details)) => self.render_information(details, cx),
            _ => render_uncommitted(changed),
        };
        let is_compared: bool = compared.is_some();
        let message: Option<String> = details.as_ref().map(|details| details.message.trim().to_owned());
        let panel: Entity<Self> = cx.entity();
        let pointed: Entity<Self> = panel.clone();
        let is_simple: bool = is_simple(cx);
        let folding: f32 = self.folding.toward(!is_simple && !self.was_flat, window, cx);
        let count: usize = self.rows.len();
        let share: f32 = layout(cx).information_share;
        let height: f32 = self.height - f32::from(TOOLBAR_HEIGHT);
        let begin = |this: &mut Self, resize: Resize| this.resize = Some(resize);
        let divider: Stateful<Div> = layout::divider(Divider::Information, share, height, cx, begin);
        div()
            .id("details-panel")
            .flex()
            .flex_col()
            .size_full()
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<DraggedDivider>, _, cx| {
                if let Some(resize) = this.resize {
                    resize.follow(event, cx);
                }
            }))
            .child(
                toolbar()
                    .child(div().pl(px(6.)).text_color(rgb(TEXT_DIM)).child(count_label(changed)))
                    .child(div().flex_1())
                    .children(compared.map(|comparison| {
                        icon_button("swap", "arrow-left-right", tr("Swap both sides"), true).on_click(cx.listener(move |this, _, _, cx| {
                            let (from, to): (Place, Place) = (comparison.to.clone(), comparison.from.clone());
                            this.model.update(cx, |model, cx| model.compare(from, to, cx));
                        }))
                    }))
                    .when(!is_simple, |bar| {
                        bar.child(toggle_button("group", "folder-tree", tr("Group by directory"), !self.was_flat).on_click(
                            |_, _, cx| update_layout(cx, |layout| layout.is_details_flat = !layout.is_details_flat),
                        ))
                    })
                    .children(tucked(folding, [
                        icon_button("expand", "chevrons-up-down", tr("Expand all"), true).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.collapsed.clear();
                                this.rebuild(cx);
                            },
                        )),
                        icon_button("collapse", "chevrons-down-up", tr("Collapse all"), true).on_click(cx.listener(
                            |this, _, _, cx| {
                                let directories: Vec<String> =
                                    this.rows.iter().filter_map(TreeRow::directory).map(str::to_owned).collect();
                                this.collapsed.extend(directories);
                                this.rebuild(cx);
                            },
                        )),
                    ])),
            )
            .child(div().relative().flex().flex_col().flex_1().min_h_0().child(
                div()
                    .id("changes")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .p(px(4.))
                    .when(count == 0, |list| list.child(empty_state(tr("No changed files"))))
                    .child(
                        uniform_list("changed-files", count, cx.processor(Self::render_rows))
                            .size_full()
                            .track_scroll(&self.scroll),
                    )
                    .child(Scrollbar::vertical(&self.scroll))
                    .context_menu(move |menu, window, cx| {
                        let state: &Self = panel.read(cx);
                        let change: Option<FileChange> =
                            state.selected.and_then(|index| state.changes(cx).get(index).cloned());
                        let Some(change) = change else { return menu.label(tr("Select a file")) };
                        let model: Entity<RepoModel> = state.model.clone();
                        let filter_path: String = change.path.clone();
                        let menu: PopupMenu = menu.item(PopupMenuItem::new(tr("Show history")).on_choose(move |_, _, cx| {
                            model.update(cx, |model, cx| model.show_history(filter_path.clone(), cx));
                        }));
                        let menu: PopupMenu = match state.document_of(&change, cx) {
                            Document::Diff { source: DiffSource::Commit { id, parent }, change } if !is_simple => {
                                version_entries(menu, &state.model, id, parent, &change, cx)
                            }
                            _ => menu,
                        };
                        path_menus(menu.separator(), &state.model.clone(), vec![change.path], window, cx)
                    }),
            )
            .child(
                div()
                    .id("information")
                    .relative()
                    .flex_none()
                    .h(relative(share))
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    // before the cards, which are inside
                    .capture_any_mouse_down(cx.listener(|this, _, _, _| this.pointed_tag = None))
                    .child(information)
                    .child(Scrollbar::vertical(&self.message_scroll))
                    .context_menu(move |menu, window, cx| {
                        if message.is_none() && !is_compared { return menu.label(tr("Nothing is committed yet")); }
                        let selected: String = TextSelection::selected_text(window, cx).trim().to_owned();
                        let refusal: Option<&'static str> = selected.is_empty().then_some(tr("Select some text first"));
                        let state: &Self = pointed.read(cx);
                        let copied: Option<String> = match &state.pointed_tag {
                            Some(tag) => {
                                let annotation: Option<&Annotation> = state.annotation(tag);
                                annotation.map(|annotation| annotation.message.clone()).filter(|message| !message.is_empty())
                            }
                            None => message.clone(),
                        };
                        let no_message: Option<&'static str> = copied.is_none().then_some(tr("This tag has no message"));
                        menu.item(
                            PopupMenuItem::new(tr("Copy"))
                                .on_choose(move |_, window, cx| copy(selected.clone(), tr("Text"), window, cx))
                                .unless(refusal),
                        )
                        .when(!is_compared, |menu| menu.item(PopupMenuItem::new(tr("Copy message")).on_choose(move |_, window, cx| {
                            let Some(copied) = copied.clone() else { return };
                            copy(copied, tr("Message"), window, cx);
                        }).unless(no_message)))
                    }),
            )
            .child(div().absolute().left_0().right_0().top(px(height * (1. - share) - GAP / 2.)).child(divider)))
            .into_any_element()
    }
}
