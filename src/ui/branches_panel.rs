use super::branch_actions::BranchAction;
use super::branch_care::care_entries;
use super::host_logos::{logo, new_request_name};
use super::layout::{SharedLayout, is_expert, is_simple, layout, update_layout};
use super::model::{CHECKING_OUT, ForcePush, RepoModel};
use super::motion::Unfold;
use super::prompt::{self, Prompt};
use super::push_dialog::ask_push;
use super::remotes_dialog::RemotesDialog;
use super::rewriting::{ask_force_push, expert_entry};
use super::theme::*;
use super::widgets::{MenuEntry as _, clicks, copy, dragged_label, explained, icon, hinted, menu_button, notify, search_field, toolbar};
use super::worktrees::{self, worktree_menu};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::scroll::Scrollbar;
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::compare::Place;
use mx_git_viewer::git::hosts::Host;
use mx_git_viewer::git::log::{Scope, Snapshot};
use mx_git_viewer::git::refs::{RefKind, Refs};
use mx_git_viewer::git::remotes::Remote;
use mx_git_viewer::git::squash;
use mx_git_viewer::git::stash::Stash;
use mx_git_viewer::git::worktrees::Worktree;
use mx_git_viewer::language::{later, tr};
use mx_git_viewer::text;
use rustc_hash::FxHashSet;
use mx_git_viewer::logs;
use mx_git_viewer::settings::BranchSection;
use std::cmp::Ordering;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const TAGS: &str = later("Tags");
const LOCAL_SECTION: &str = later("Local");
const REMOTE_SECTION: &str = later("Remote");
const STASHES: &str = later("Stashes");
const WORKTREES: &str = later("Worktrees");
const NOTHING_SELECTED: &str = later("Select a branch, a tag or a stash");

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Head,
    Group(String),
    Reference { kind: RefKind, name: String, id: ObjectId },
    Stash(Stash),
    Worktree(Worktree),
}

#[derive(Clone, Debug)]
struct Row {
    depth: usize,
    label: SharedString,
    target: Target,
    glyph: Option<Glyph>,
}

#[derive(Clone, Copy, Debug)]
enum Glyph {
    /// With its color.
    Icon(&'static str, Color),
    Host(Host),
}

/// Name, target, and optional icon.
type Entry<'a> = (&'a str, Target, Option<Glyph>);

/// Section being moved, by its position.
#[derive(Clone, Copy)]
struct DraggedSection {
    section: BranchSection,
    index: usize,
}

/// Also what the panel remembers it by.
fn title_of(section: BranchSection) -> &'static str {
    match section {
        BranchSection::Local => LOCAL_SECTION,
        BranchSection::Remote => REMOTE_SECTION,
        BranchSection::Stashes => STASHES,
        BranchSection::Tags => TAGS,
    }
}

pub struct BranchesPanel {
    model: Entity<RepoModel>,
    search: Entity<InputState>,
    collapsed: FxHashSet<String>,
    /// In their order on screen.
    sections: Vec<BranchSection>,
    selected: Option<Target>,
    rows: Vec<Row>,
    unfold: Unfold,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl BranchesPanel {
    pub fn new(model: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search: Entity<InputState> = cx.new(|cx| hinted(later("Branch or tag"), window, cx));
        let subscriptions: Vec<Subscription> = vec![
            cx.observe(&model, |this, _, cx| this.rebuild(cx)),
            cx.observe_global::<SharedLayout>(|this, cx| {
                if layout(cx).branch_sections == this.sections { return; }
                this.rebuild(cx);
            }),
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.rebuild(cx);
                }
            }),
        ];
        let mut panel: Self = Self {
            model,
            search,
            collapsed: FxHashSet::from_iter([TAGS.to_owned()]),
            sections: Vec::new(),
            selected: None,
            rows: Vec::new(),
            unfold: Unfold::default(),
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        panel.rebuild(cx);
        panel
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.sections = layout(cx).branch_sections.clone();
        let query: String = self.search.read(cx).value().trim().to_lowercase();
        let model: &RepoModel = self.model.read(cx);
        let snapshot: &Snapshot = &model.snapshot;
        let mut rows: Vec<Row> =
            vec![Row { depth: 0, label: later("HEAD (current branch)").into(), target: Target::Head, glyph: None }];
        for &section in &self.sections {
            let title: &'static str = title_of(section);
            let kind: RefKind = match section {
                BranchSection::Local => RefKind::Local,
                BranchSection::Remote => RefKind::Remote,
                BranchSection::Tags => RefKind::Tag,
                BranchSection::Stashes => {
                    self.push_stashes(&mut rows, &model.stashes, &query);
                    continue;
                }
            };
            let references: Vec<Entry<'_>> = snapshot
                .refs
                .of_kind(kind)
                .filter(|reference| query.is_empty() || reference.name.to_lowercase().contains(&query))
                .map(|reference| {
                    let is_current: bool =
                        kind == RefKind::Local && snapshot.refs.current_branch() == Some(reference.name.as_str());
                    let leaf: &str = reference.name.rsplit('/').next().unwrap_or(&reference.name);
                    let (glyph, color): (&'static str, Color) = match kind {
                        _ if is_current => ("tag", YELLOW),
                        RefKind::Tag => ("tag", tag_color(model.sent_tags.contains(&reference.name))),
                        _ if matches!(leaf, "main" | "master") => ("star", YELLOW),
                        _ => ("git-branch", TEXT_DIM),
                    };
                    let target: Target = Target::Reference { kind, name: reference.name.clone(), id: reference.target };
                    (reference.name.as_str(), target, Some(Glyph::Icon(glyph, color)))
                })
                .collect();
            if references.is_empty() { continue; }
            let is_open: bool = self.push_group(&mut rows, 0, title, title.to_owned(), None, &query);
            if is_open {
                self.push_references(&mut rows, &references, "", title, 1, &query);
            }
            // always under the branches they are about: older versions could not read another section in the settings
            if section == BranchSection::Local && !is_simple(cx) {
                self.push_worktrees(&mut rows, &model.worktrees, &query);
            }
        }
        for row in &mut rows {
            let Target::Group(key) = &row.target else { continue };
            let Some((REMOTE_SECTION, remote)) = key.split_once('/') else { continue };
            if let Some(hosted) = snapshot.refs.hosted(remote.trim_end_matches('/')) {
                row.glyph = Some(Glyph::Host(hosted.host));
            }
        }
        self.rows = rows;
        cx.notify();
    }

    fn push_stashes(&self, rows: &mut Vec<Row>, stashes: &[Stash], query: &str) {
        if stashes.is_empty() || !query.is_empty() { return; }
        if !self.push_group(rows, 0, STASHES, STASHES.to_owned(), None, query) { return; }
        rows.extend(stashes.iter().map(|stash| Row {
            depth: 1,
            label: stash.message.clone().into(),
            target: Target::Stash(stash.clone()),
            glyph: Some(Glyph::Icon("archive", TEXT_DIM)),
        }));
    }

    fn push_worktrees(&self, rows: &mut Vec<Row>, worktrees: &[Worktree], query: &str) {
        if worktrees.is_empty() || !query.is_empty() { return; }
        if !self.push_group(rows, 0, WORKTREES, WORKTREES.to_owned(), None, query) { return; }
        rows.extend(worktrees.iter().map(|worktree| {
            let color: Color = match worktree {
                Worktree { is_current: true, .. } => YELLOW,
                Worktree { is_missing: true, .. } => TEXT_FAINT,
                _ => TEXT_DIM,
            };
            let name: String = worktrees::name_of(worktree);
            let label: String = worktree.branch.as_ref().map_or_else(|| name.clone(), |branch| format!("{name} · {branch}"));
            Row { depth: 1, label: label.into(), target: Target::Worktree(worktree.clone()), glyph: Some(Glyph::Icon("folders", color)) }
        }));
    }

    /// Lets the title of a section be dragged over the one of another.
    fn sortable(&self, row: Stateful<Div>, target: &Target) -> Stateful<Div> {
        let Target::Group(key) = target else { return row };
        let Some(index) = self.sections.iter().position(|section| title_of(*section) == key) else { return row };
        let section: BranchSection = self.sections[index];
        row.on_drag(DraggedSection { section, index }, move |_, _, _, cx| cx.new(|_| dragged_label(tr(title_of(section)))))
            // the line tells on which side the section lands
            .drag_over::<DraggedSection>(move |style, moved, _, _| match moved.index.cmp(&index) {
                Ordering::Less => style.border_b_2().border_color(rgb(ACCENT_HOVER)),
                Ordering::Equal => style,
                Ordering::Greater => style.border_t_2().border_color(rgb(ACCENT_HOVER)),
            })
            .on_drop(move |moved: &DraggedSection, _, cx| {
                logs::action(format_args!("Drop the section {:?} on {section:?}", moved.section));
                update_layout(cx, |layout| layout.move_section(moved.section, section));
            })
    }

    fn push_group(
        &self,
        rows: &mut Vec<Row>,
        depth: usize,
        label: &str,
        key: String,
        glyph: Option<Glyph>,
        query: &str,
    ) -> bool {
        let is_open: bool = !query.is_empty() || !self.collapsed.contains(&key);
        rows.push(Row { depth, label: label.to_owned().into(), target: Target::Group(key), glyph });
        is_open
    }

    fn push_references(
        &self,
        rows: &mut Vec<Row>,
        references: &[Entry<'_>],
        base: &str,
        section: &str,
        depth: usize,
        query: &str,
    ) {
        let mut start: usize = 0;
        while start < references.len() {
            let (name, target, glyph) = &references[start];
            let rest: &str = &name[base.len()..];
            let Some((folder, _)) = rest.split_once('/') else {
                rows.push(Row { depth, label: rest.to_owned().into(), target: target.clone(), glyph: *glyph });
                start += 1;
                continue;
            };
            let prefix: String = format!("{base}{folder}/");
            let length: usize = references[start..].iter().take_while(|(name, _, _)| name.starts_with(&prefix)).count();
            let key: String = format!("{section}/{prefix}");
            if self.push_group(rows, depth, folder, key, Some(Glyph::Icon("folder", FOLDER)), query) {
                self.push_references(rows, &references[start..start + length], &prefix, section, depth + 1, query);
            }
            start += length;
        }
    }

    fn click(&mut self, row: usize, target: &Target, event: &ClickEvent, cx: &mut Context<Self>) {
        self.selected = Some(target.clone());
        let is_double: bool = event.click_count() == 2;
        logs::action(format_args!("{} {target:?}", clicks(event.click_count())));
        match target {
            Target::Group(key) => {
                let is_open: bool = self.collapsed.remove(key);
                if !is_open {
                    self.collapsed.insert(key.clone());
                }
                let before: usize = self.rows.len();
                self.unfold.turn(row, is_open, cx);
                self.rebuild(cx);
                self.unfold.follow(before, self.rows.len());
            }
            Target::Head => self.model.update(cx, |model, cx| {
                if let Some(id) = model.snapshot.refs.head_target() {
                    model.reveal(id, cx);
                }
            }),
            Target::Reference { name, id, .. } => self.model.update(cx, |model, cx| {
                if is_double {
                    let is_same: bool = model.scope.branches == [name.clone()];
                    let branches: Vec<String> = if is_same { Vec::new() } else { vec![name.clone()] };
                    model.set_scope(Scope { branches }, cx);
                }
                model.reveal(*id, cx);
            }),
            Target::Worktree(worktree) if is_double => worktrees::open(&self.model, worktree, cx),
            Target::Stash(stash) => self.model.update(cx, |model, cx| model.show_stash(stash.id, cx)),
            Target::Worktree(_) => {}
        }
        cx.notify();
    }

    fn render_rows(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let count: usize = self.rows.len();
        self.unfold.draw(range, count, TREE_ROW_HEIGHT, window, |range| self.draw_rows(range, cx))
    }

    fn draw_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let scope: Vec<String> = self.model.read(cx).scope.branches.clone();
        range
            .filter_map(|index| Some((index, self.rows.get(index)?.clone())))
            .map(|(index, row)| {
                let is_selected: bool = self.selected.as_ref() == Some(&row.target);
                let is_scoped: bool = matches!(&row.target, Target::Reference { name, .. } if scope.contains(name));
                let group: Option<bool> = match &row.target {
                    Target::Group(key) => Some(!self.collapsed.contains(key)),
                    _ => None,
                };
                let target: Target = row.target.clone();
                let context: Target = row.target.clone();
                self.sortable(div().id(index), &row.target)
                    .flex()
                    .items_center()
                    .h(TREE_ROW_HEIGHT)
                    .w_full()
                    .pl(px(8. + 18. * row.depth as f32))
                    .pr(px(8.))
                    .gap(px(5.))
                    .rounded(px(5.))
                    .when(is_selected, |row| row.bg(rgb(SELECTION)))
                    .when(!is_selected, |row| row.hover(|style| style.bg(rgb(HOVER))))
                    .child(match group {
                        Some(is_open) => self.unfold.chevron(index, is_open).into_any_element(),
                        None => div().flex_none().w(px(14.)).into_any_element(),
                    })
                    .children(row.glyph.map(|glyph| match glyph {
                        Glyph::Icon(name, color) => icon(name, px(14.), rgb(color)).into_any_element(),
                        Glyph::Host(host) => logo(host, px(14.)).into_any_element(),
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(is_scoped, |label| label.text_color(rgb(LINK)))
                            .child(match row.target {
                                // the other labels are the names of the user
                                Target::Head | Target::Group(_) if row.depth == 0 => tr(&row.label).to_owned().into(),
                                _ => row.label,
                            }),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| this.click(index, &target, event, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                        logs::action(format_args!("Right click on {context:?}"));
                        this.selected = Some(context.clone());
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

/// Asks for a name, then creates a branch with or without checking it out. The dialog tells where it starts.
pub fn ask_new_branch(model: &Entity<RepoModel>, start: String, window: &mut Window, cx: &mut App) {
    const TITLE: &str = later("New branch");
    let place: String = match ObjectId::from_hex(start.as_bytes()) {
        Ok(id) => text!("commit {value}", value = id.to_hex_with_len(8)),
        Err(_) if start == "HEAD" => model.read(cx).snapshot.refs.current_branch().unwrap_or("HEAD").to_owned(),
        Err(_) => start.clone(),
    };
    let place: String = text!("Starts from {place}.", place);
    let creating = |command: &'static [&'static str]| {
        let model: Entity<RepoModel> = model.clone();
        let start: String = start.clone();
        move |name: String, _: &mut Window, cx: &mut App| {
            let args: Vec<&str> = command.iter().copied().chain([name.as_str(), start.as_str()]).collect();
            model.update(cx, |model, cx| model.git(later("Creating…"), &args, cx));
        }
    };
    if model.read(cx).in_progress().is_some() {
        let prompt: Prompt = Prompt::new(tr(TITLE), tr("Create"))
            .message(text!("{place} You stay on your branch: only the end of what is in progress lets you leave it.", place))
            .input(tr("Name"), "");
        return prompt::open(prompt, window, cx, creating(&["branch", "--no-track"]));
    }
    let prompt: Prompt = Prompt::new(tr(TITLE), tr("Create and checkout"))
        .message(place)
        .input(tr("Name"), "")
        .alternative(tr("Create"), creating(&["branch", "--no-track"]));
    prompt::open(prompt, window, cx, creating(&["checkout", "--no-track", "-b"]));
}

/// Asks for the message of the only commit that a branch becomes.
fn ask_squash(model: &Entity<RepoModel>, name: String, window: &mut Window, cx: &mut App) {
    let model: Entity<RepoModel> = model.clone();
    let (workdir, branch): (PathBuf, String) = (model.read(cx).workdir.clone(), name.clone());
    let read: Task<anyhow::Result<String>> =
        cx.background_executor().spawn(async move { squash::suggested_message(&workdir, &branch) });
    window
        .spawn(cx, async move |cx| {
            let message: anyhow::Result<String> = read.await;
            let _ = cx.update(|window, cx| match message {
                Ok(message) => ask_message(&model, name, message, window, cx),
                Err(error) => notify(format!("{error:#}"), true, window, cx),
            });
        })
        .detach();
}

fn ask_message(model: &Entity<RepoModel>, name: String, message: String, window: &mut Window, cx: &mut App) {
    let current: String = model.read(cx).snapshot.refs.current_branch().unwrap_or("HEAD").to_owned();
    let prompt: Prompt = Prompt::new(text!("Squash and merge {name}", name), tr("Squash and merge"))
        .message(text!(
            "Everything that {name} brings becomes a single commit on {current}. {name} keeps its own commits: you can delete it \
             afterwards.", name, current))
        .text(tr("Commit message"), message);
    let model: Entity<RepoModel> = model.clone();
    prompt::open(prompt, window, cx, move |message, _, cx| {
        let name: String = name.clone();
        let job = move |workdir: &Path, git_dir: &Path| squash::merge(workdir, git_dir, &name, &message);
        let done: &'static str = tr("Merged as a single commit. \"Undo last rewrite\", on it, takes it back.");
        model.update(cx, |model, cx| model.rewrite_with(later("Merging…"), Some(done), job, cx).detach());
    });
}

/// Git arguments that switch to a reference. A remote branch goes through its local one.
pub fn checkout_args(refs: &Refs, kind: RefKind, name: &str) -> Vec<String> {
    let args: &[&str] = match (kind, refs.split_remote(name)) {
        (RefKind::Remote, Some((_, local))) if refs.find(RefKind::Local, local).is_some() => &["checkout", local],
        (RefKind::Remote, _) => &["checkout", "--track", name],
        (RefKind::Tag, _) => &["checkout", "--detach", name],
        _ => &["checkout", name],
    };
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn reference_menu(menu: PopupMenu, model: &Entity<RepoModel>, kind: RefKind, name: &str, cx: &App) -> PopupMenu {
    let state: &RepoModel = model.read(cx);
    let current: Option<String> = state.snapshot.refs.current_branch().map(str::to_owned);
    let is_current: bool = kind == RefKind::Local && current.as_deref() == Some(name);
    let current: String = current.unwrap_or_else(|| "HEAD".into());
    let git = |label: String, busy: &'static str, args: Vec<String>| {
        let model: Entity<RepoModel> = model.clone();
        PopupMenuItem::new(label).on_choose(move |_, _, cx| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            model.update(cx, |model, cx| model.git(busy, &args, cx));
        })
    };
    let words = |args: &[&str]| -> Vec<String> { args.iter().map(|arg| (*arg).to_owned()).collect() };
    let asking = |item: PopupMenuItem, prompt: fn(&str) -> Prompt, args: fn(&str, &str) -> Vec<String>| {
        ask(item, model, name, prompt, args)
    };
    let remotes: &[Remote] = &state.snapshot.refs.remotes;

    let checkout: Vec<String> = checkout_args(&state.snapshot.refs, kind, name);
    let in_progress: Option<&'static str> = state.in_progress();
    let mut menu: PopupMenu = menu;
    if !is_current {
        menu = menu.item(git(tr("Checkout").into(), CHECKING_OUT, checkout).unless(in_progress));
    }
    menu = menu.item({
        let model: Entity<RepoModel> = model.clone();
        let name: String = name.to_owned();
        PopupMenuItem::new(tr("New branch"))
            .on_choose(move |_, window, cx| ask_new_branch(&model, name.clone(), window, cx))
    });
    let is_simple: bool = is_simple(cx);
    if matches!(kind, RefKind::Local | RefKind::Remote) && !is_simple {
        let (model, name): (Entity<RepoModel>, String) = (model.clone(), name.to_owned());
        menu = menu.item(
            PopupMenuItem::new(tr("New worktree"))
                .on_choose(move |_, window, cx| worktrees::ask_new(&model, kind, &name, window, cx))
                .unless(is_current.then_some(tr("A branch can only be in one folder at a time"))),
        );
    }
    let here: Option<Place> = state.snapshot.refs.head_target().map(|id| Place { name: current.clone(), id });
    let there: Option<Place> =
        state.snapshot.refs.find(kind, name).map(|reference| Place { name: name.to_owned(), id: reference.target });
    let compare: Option<PopupMenuItem> = here.zip(there).filter(|_| !is_current && !is_simple).map(|(here, there)| {
        let model: Entity<RepoModel> = model.clone();
        PopupMenuItem::new(text!("Compare with '{current}'", current))
            .on_choose(move |_, _, cx| model.update(cx, |model, cx| model.compare(here.clone(), there.clone(), cx)))
    });
    if !is_current {
        let (squashing, squashed): (Entity<RepoModel>, String) = (model.clone(), name.to_owned());
        menu = menu
            .separator()
            .when_some(compare, PopupMenu::item)
            .item(git(text!("Merge '{name}' into '{current}'", name, current), later("Merging…"), words(&["merge", "--no-edit", name])).unless(in_progress))
            .when(!is_simple, |menu| {
                menu.item(
                    PopupMenuItem::new(text!("Squash and merge '{name}' into '{current}'", name, current))
                        .on_choose(move |_, window, cx| ask_squash(&squashing, squashed.clone(), window, cx))
                        .unless(in_progress),
                )
            })
            .item(git(text!("Rebase '{current}' onto '{name}'", current, name), later("Rebasing…"), words(&["rebase", name])).unless(in_progress));
    }
    menu = menu.separator();
    if kind == RefKind::Local {
        let (pushing, pushed): (Entity<RepoModel>, String) = (model.clone(), name.to_owned());
        menu = menu.item(PopupMenuItem::new(tr("Push")).on_choose(move |_, window, cx| {
            ask_push(&pushing, Some(&pushed), Vec::new(), window, cx);
        }));
    }
    if matches!(kind, RefKind::Local | RefKind::Remote) && !is_simple {
        menu = request_entry(menu, &state.snapshot.refs, kind, name);
    }
    if kind == RefKind::Local {
        // what the server has and this branch does not
        let force_push: Option<ForcePush> =
            state.snapshot.refs.head_target().filter(|_| is_current).and_then(|head| state.force_push_over(Some(&head)));
        if let Some(force_push) = force_push.filter(|_| is_expert(cx)) {
            let model: Entity<RepoModel> = model.clone();
            menu = menu.item(expert_entry(tr("Force push")).on_choose(move |_, window, cx| {
                ask_force_push(&model, force_push.clone(), window, cx);
            }));
        }
        menu = menu.item(asking(
            PopupMenuItem::new(tr("Rename")),
            |name| Prompt::new(text!("Rename {name}", name), tr("Rename")).input(tr("Name"), name),
            |name, answer| ["branch", "-m", name, answer].map(str::to_owned).into(),
        ));
    }
    if !is_current {
        menu = match kind {
            RefKind::Local => menu.item(asking(
                PopupMenuItem::destructive(tr("Delete")),
                |name| {
                    Prompt::new(text!("Delete branch {name}?", name), tr("Delete"))
                        .message(tr("Commits that exist only on this branch become unreachable."))
                        .danger()
                },
                |name, _| ["branch", "-D", name].map(str::to_owned).into(),
            )),
            RefKind::Remote => {
                let place: Option<(&str, &str)> = state.snapshot.refs.split_remote(name);
                let delete: Option<Vec<String>> =
                    place.map(|(remote, branch)| words(&["push", remote, "--delete", &format!("refs/heads/{branch}")]));
                menu.when_some(delete, |menu, delete| {
                    let prompt = |name: &str| {
                        Prompt::new(text!("Delete {name} on the remote?", name), tr("Delete"))
                            .message(tr("The branch is removed from the server for everyone."))
                            .danger()
                    };
                    menu.item(ask(PopupMenuItem::destructive(tr("Delete on remote")), model, name, prompt, move |_, _| delete.clone()))
                })
            }
            _ => tag_entries(menu, model, name, remotes, cx),
        };
    }
    let copied: String = name.to_owned();
    menu.separator().item(PopupMenuItem::new(tr("Copy name")).on_choose(move |_, window, cx| {
        copy(copied.clone(), tr("Name"), window, cx);
    }))
}

/// Opens the page that asks to add a branch to the main one, on the sites that have some.
fn request_entry(menu: PopupMenu, refs: &Refs, kind: RefKind, name: &str) -> PopupMenu {
    let on_server: Option<&str> = match kind {
        RefKind::Remote => Some(name),
        _ => refs.upstreams.get(name).map(String::as_str).filter(|upstream| refs.find(RefKind::Remote, upstream).is_some()),
    };
    let place: Option<(&str, &str)> = on_server.and_then(|branch| refs.split_remote(branch));
    let Some(hosted) = place.map_or_else(|| refs.main_hosted(), |(remote, _)| refs.hosted(remote)) else { return menu };
    if matches!(place.map_or(name, |(_, branch)| branch), "main" | "master") { return menu; }
    let page: Option<String> = place.map(|(_, branch)| hosted.new_request(branch));
    let refusal: Option<&'static str> = page.is_none().then_some(later("The server does not have this branch yet: push it first"));
    let item: PopupMenuItem = PopupMenuItem::new(new_request_name(hosted.host)).on_choose(move |_, _, cx| {
        if let Some(page) = &page {
            cx.open_url(page);
        }
    });
    menu.item(item.unless(refusal))
}

/// Arguments of git, from a name and the answer of the user.
type Command = dyn Fn(&str, &str) -> Vec<String>;

/// Entry that asks a question, then runs the git command that its answer makes.
fn ask(
    item: PopupMenuItem,
    model: &Entity<RepoModel>,
    name: &str,
    prompt: impl Fn(&str) -> Prompt + 'static,
    args: impl Fn(&str, &str) -> Vec<String> + 'static,
) -> PopupMenuItem {
    let model: Entity<RepoModel> = model.clone();
    let name: String = name.to_owned();
    let args: Rc<Command> = Rc::new(args);
    item.on_choose(move |_, window, cx| {
        let model: Entity<RepoModel> = model.clone();
        let name: String = name.clone();
        let args: Rc<Command> = args.clone();
        prompt::open(prompt(&name), window, cx, move |answer, _, cx| {
            let args: Vec<String> = args(&name, &answer);
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            model.update(cx, |model, cx| model.git(later("Working…"), &args, cx));
        });
    })
}

/// What pushes or deletes a tag. The remotes are only named when there are several.
fn tag_entries(menu: PopupMenu, model: &Entity<RepoModel>, name: &str, remotes: &[Remote], cx: &App) -> PopupMenu {
    let reference: String = format!("refs/tags/{name}");
    let label = |alone: &str, start: &str, remote: &str| if remotes.len() == 1 { alone.to_owned() } else { format!("{start} {remote}") };
    let mut menu: PopupMenu = menu;
    for Remote { name: remote, .. } in remotes {
        let (model, name, place): (Entity<RepoModel>, String, String) = (model.clone(), name.to_owned(), remote.clone());
        menu = menu.item(PopupMenuItem::new(label(tr("Push tag"), tr("Push tag to"), remote)).on_choose(move |_, _, cx| {
            model.update(cx, |model, cx| model.push_tag(&name, &place, cx));
        }));
    }
    if remotes.is_empty() {
        menu = menu.item(PopupMenuItem::new(tr("Push tag")).unless(Some(tr("This repository has no remote to push to"))));
    }
    menu = menu.item(ask(
        PopupMenuItem::destructive(tr("Delete")),
        model,
        name,
        |name| Prompt::new(text!("Delete tag {name}?", name), tr("Delete")).message(tr("Only the local tag is deleted.")).danger(),
        |name, _| ["tag", "-d", name].map(str::to_owned).into(),
    ));
    for Remote { name: remote, .. } in remotes.iter().filter(|_| is_expert(cx)) {
        let (forced, deleted): (Vec<String>, Vec<String>) = (
            ["push", "--force", remote, &reference].map(str::to_owned).into(),
            ["push", remote, "--delete", &reference].map(str::to_owned).into(),
        );
        let places: [String; 2] = [remote.clone(), remote.clone()];
        let [force_place, delete_place]: [String; 2] = places;
        menu = menu
            .item(ask(
                expert_entry(label(tr("Force push tag"), tr("Force push tag to"), remote)),
                model,
                name,
                move |name| {
                    Prompt::new(text!("Force push tag {name} to {force_place}?", name, force_place), tr("Force push"))
                        .message(tr("The tag of the server moves to the commit of yours. Others keep the old one until they delete it."))
                        .danger()
                },
                move |_, _| forced.clone(),
            ))
            .item(ask(
                expert_entry(label(tr("Delete tag on remote"), tr("Delete tag on"), remote)),
                model,
                name,
                move |name| {
                    Prompt::new(text!("Delete tag {name} on {delete_place}?", name, delete_place), tr("Delete"))
                        .message(tr("The tag is removed from the server for everyone. Yours stays."))
                        .danger()
                },
                move |_, _| deleted.clone(),
            ));
    }
    menu
}

/// Menu of the local branches, of the remote ones, or of the ones of a remote.
fn group_menu(menu: PopupMenu, model: &Entity<RepoModel>, key: &str, cx: &App) -> PopupMenu {
    if key == LOCAL_SECTION { return care_entries(menu, model, cx); }
    if !key.starts_with(REMOTE_SECTION) { return menu.label(tr(NOTHING_SELECTED)); }
    let remotes: &[Remote] = &model.read(cx).snapshot.refs.remotes;
    let remote: Option<String> = remotes
        .iter()
        .find(|remote| key.strip_prefix(REMOTE_SECTION).and_then(|key| key.strip_prefix('/')) == Some(&format!("{}/", remote.name)))
        .map(|remote| remote.name.clone());
    let managed: Entity<RepoModel> = model.clone();
    menu.when_some(remote, |menu, remote| {
        let model: Entity<RepoModel> = model.clone();
        menu.item(PopupMenuItem::new(text!("Fetch from {remote}", remote)).on_choose(move |_, _, cx| {
            model.update(cx, |model, cx| model.fetch_from(&remote, cx));
        }))
    })
    .item(PopupMenuItem::new(tr("Manage remotes")).on_choose(move |_, window, cx| {
        RemotesDialog::open(managed.clone(), false, window, cx);
    }))
}

fn stash_menu(menu: PopupMenu, model: &Entity<RepoModel>, stash: &Stash, cx: &App) -> PopupMenu {
    let Stash { reference, message, .. } = stash;
    let in_progress: Option<&'static str> = model.read(cx).in_progress();
    let git = |label: &str, busy: &'static str, command: &'static str| {
        let model: Entity<RepoModel> = model.clone();
        let reference: String = reference.to_owned();
        PopupMenuItem::new(label.to_owned()).on_choose(move |_, _, cx| {
            model.update(cx, |model, cx| model.git(busy, &["stash", command, &reference], cx));
        })
    };
    let drop: PopupMenuItem = {
        let model: Entity<RepoModel> = model.clone();
        let reference: String = reference.to_owned();
        let message: String = message.to_owned();
        PopupMenuItem::destructive(tr("Drop")).on_choose(move |_, window, cx| {
            let model: Entity<RepoModel> = model.clone();
            let reference: String = reference.clone();
            let prompt: Prompt = Prompt::new(tr("Drop this stash?"), tr("Drop")).message(message.clone()).danger();
            prompt::open(prompt, window, cx, move |_, _, cx| {
                model.update(cx, |model, cx| model.git(later("Dropping…"), &["stash", "drop", &reference], cx));
            });
        })
    };
    menu.item(git(tr("Pop"), later("Unstashing…"), "pop").unless(in_progress))
        .item(git(tr("Apply"), later("Applying…"), "apply").unless(in_progress))
        .separator()
        .item(drop)
}

impl Render for BranchesPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count: usize = self.rows.len();
        let panel: Entity<Self> = cx.entity();
        let model: Entity<RepoModel> = self.model.clone();
        let actions: Vec<BranchAction> = BranchAction::all(&model.read(cx).snapshot.refs, !is_simple(cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                toolbar()
                    .child(div().flex_1().child(search_field(&self.search)))
                    .children(actions.into_iter().map(|action| action.button(model.clone())))
                    .when(!is_simple(cx), |bar| {
                        let model: Entity<RepoModel> = model.clone();
                        let menu = menu_button("branch-care", icon("ellipsis", px(16.), rgb(TEXT)))
                            .dropdown_menu(move |menu, _, cx| care_entries(menu, &model, cx));
                        bar.child(explained(tr("Clean up and recover"), menu))
                    }),
            )
            .child(
                div()
                    .id("branches")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .p(px(4.))
                    .child(
                        uniform_list("branch-rows", count, cx.processor(Self::render_rows))
                            .size_full()
                            .track_scroll(&self.scroll),
                    )
                    .child(Scrollbar::vertical(&self.scroll))
                    .context_menu(move |menu, window, cx| match panel.read(cx).selected.clone() {
                        Some(Target::Reference { kind, name, .. }) => reference_menu(menu, &model, kind, &name, cx),
                        Some(Target::Stash(stash)) => stash_menu(menu, &model, &stash, cx),
                        Some(Target::Worktree(worktree)) => worktree_menu(menu, &model, &worktree, window, cx),
                        Some(Target::Group(key)) if !is_simple(cx) => group_menu(menu, &model, &key, cx),
                        _ => menu.label(tr(NOTHING_SELECTED)),
                    }),
            )
    }
}
