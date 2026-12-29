use super::layout::is_expert;
use super::model::{ForcePush, RepoModel, push_branch};
use super::prompt::{self, Prompt};
use super::rewriting::{ask_force_push, expert_entry};
use super::theme::*;
use super::widgets::{Refusable as _, chevron, copy, icon, icon_button, search_field, toolbar};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, rgb, uniform_list,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::scroll::Scrollbar;
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::log::{Scope, Snapshot};
use mx_git_viewer::git::refs::{RefKind, Refs};
use rustc_hash::FxHashSet;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Head,
    Group(String),
    Reference { kind: RefKind, name: String, id: ObjectId },
    Stash { reference: String, message: String },
}

#[derive(Clone, Debug)]
struct Row {
    depth: usize,
    label: SharedString,
    target: Target,
    glyph: Option<(&'static str, u32)>,
}

/// Name, target, and optional icon with its color.
type Entry<'a> = (&'a str, Target, Option<(&'static str, u32)>);

pub struct BranchesPanel {
    model: Entity<RepoModel>,
    search: Entity<InputState>,
    collapsed: FxHashSet<String>,
    selected: Option<Target>,
    rows: Vec<Row>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl BranchesPanel {
    pub fn new(model: Entity<RepoModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).placeholder("Branch or tag"));
        let subscriptions: Vec<Subscription> = vec![
            cx.observe(&model, |this, _, cx| this.rebuild(cx)),
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.rebuild(cx);
                }
            }),
        ];
        let mut panel: Self = Self {
            model,
            search,
            collapsed: FxHashSet::from_iter(["Tags".to_owned()]),
            selected: None,
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        panel.rebuild(cx);
        panel
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let query: String = self.search.read(cx).value().trim().to_lowercase();
        let model: &RepoModel = self.model.read(cx);
        let snapshot: &Snapshot = &model.snapshot;
        let mut rows: Vec<Row> =
            vec![Row { depth: 0, label: "HEAD (current branch)".into(), target: Target::Head, glyph: None }];
        for (title, kind) in [("Local", RefKind::Local), ("Remote", RefKind::Remote), ("Tags", RefKind::Tag)] {
            let references: Vec<Entry<'_>> = snapshot
                .refs
                .of_kind(kind)
                .filter(|reference| query.is_empty() || reference.name.to_lowercase().contains(&query))
                .map(|reference| {
                    let is_current: bool =
                        kind == RefKind::Local && snapshot.refs.current_branch() == Some(reference.name.as_str());
                    let leaf: &str = reference.name.rsplit('/').next().unwrap_or(&reference.name);
                    let glyph: (&'static str, u32) = match kind {
                        _ if is_current => ("tag", YELLOW),
                        RefKind::Tag => ("tag", TAG_GREY),
                        _ if matches!(leaf, "main" | "master") => ("star", YELLOW),
                        _ => ("git-branch", TEXT_DIM),
                    };
                    let target: Target = Target::Reference { kind, name: reference.name.clone(), id: reference.target };
                    (reference.name.as_str(), target, Some(glyph))
                })
                .collect();
            if references.is_empty() { continue; }
            let is_open: bool = self.push_group(&mut rows, 0, title, title.to_owned(), None, &query);
            if is_open {
                self.push_references(&mut rows, &references, "", title, 1, &query);
            }
        }
        if !model.stashes.is_empty() && query.is_empty() {
            let is_open: bool = self.push_group(&mut rows, 0, "Stashes", "Stashes".into(), None, &query);
            if is_open {
                rows.extend(model.stashes.iter().map(|stash| Row {
                    depth: 1,
                    label: stash.message.clone().into(),
                    target: Target::Stash { reference: stash.reference.clone(), message: stash.message.clone() },
                    glyph: Some(("archive", TEXT_DIM)),
                }));
            }
        }
        self.rows = rows;
        cx.notify();
    }

    fn push_group(
        &self,
        rows: &mut Vec<Row>,
        depth: usize,
        label: &str,
        key: String,
        glyph: Option<(&'static str, u32)>,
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
            if self.push_group(rows, depth, folder, key, Some(("folder", FOLDER)), query) {
                self.push_references(rows, &references[start..start + length], &prefix, section, depth + 1, query);
            }
            start += length;
        }
    }

    fn click(&mut self, target: &Target, event: &ClickEvent, cx: &mut Context<Self>) {
        self.selected = Some(target.clone());
        let is_double: bool = event.click_count() == 2;
        match target {
            Target::Group(key) => {
                if !self.collapsed.remove(key) {
                    self.collapsed.insert(key.clone());
                }
                self.rebuild(cx);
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
            Target::Stash { .. } => {}
        }
        cx.notify();
    }

    fn render_rows(&mut self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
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
                div()
                    .id(index)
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
                        Some(is_open) => chevron(is_open).into_any_element(),
                        None => div().flex_none().w(px(14.)).into_any_element(),
                    })
                    .when_some(row.glyph, |element, (name, color)| element.child(icon(name, px(14.), rgb(color))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(is_scoped, |label| label.text_color(rgb(LINK)))
                            .child(row.label),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| this.click(&target, event, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                        this.selected = Some(context.clone());
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

/// Asks for a name, then creates a branch with or without checking it out.
pub fn ask_new_branch(model: &Entity<RepoModel>, title: String, start: String, window: &mut Window, cx: &mut App) {
    let creating = |command: &'static [&'static str]| {
        let model: Entity<RepoModel> = model.clone();
        let start: String = start.clone();
        move |name: String, _: &mut Window, cx: &mut App| {
            let args: Vec<&str> = command.iter().copied().chain([name.as_str(), start.as_str()]).collect();
            model.update(cx, |model, cx| model.git("Creating…", &args, cx));
        }
    };
    if model.read(cx).in_progress().is_some() {
        let prompt: Prompt = Prompt::new(title, "Create")
            .message("You stay on your branch: only the end of what is in progress lets you leave it.")
            .input("Name", "");
        return prompt::open(prompt, window, cx, creating(&["branch", "--no-track"]));
    }
    let prompt: Prompt = Prompt::new(title, "Create and checkout")
        .input("Name", "")
        .alternative("Create", creating(&["branch", "--no-track"]));
    prompt::open(prompt, window, cx, creating(&["checkout", "--no-track", "-b"]));
}

/// Git arguments that switch to a reference. A remote branch goes through its local one.
pub fn checkout_args(refs: &Refs, kind: RefKind, name: &str) -> Vec<String> {
    let args: &[&str] = match (kind, name.split_once('/')) {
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
    let upstream: Option<String> = state.snapshot.refs.upstreams.get(name).cloned();
    let git = |label: String, busy: &'static str, args: Vec<String>| {
        let model: Entity<RepoModel> = model.clone();
        PopupMenuItem::new(label).on_click(move |_, _, cx| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            model.update(cx, |model, cx| model.git(busy, &args, cx));
        })
    };
    let words = |args: &[&str]| -> Vec<String> { args.iter().map(|arg| (*arg).to_owned()).collect() };
    let asking = |item: PopupMenuItem, prompt: fn(&str) -> Prompt, args: fn(&str, &str) -> Vec<String>| {
        let model: Entity<RepoModel> = model.clone();
        let name: String = name.to_owned();
        item.on_click(move |_, window, cx| {
            let model: Entity<RepoModel> = model.clone();
            let name: String = name.clone();
            prompt::open(prompt(&name), window, cx, move |answer, _, cx| {
                let args: Vec<String> = args(&name, &answer);
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                model.update(cx, |model, cx| model.git("Working…", &args, cx));
            });
        })
    };

    let checkout: Vec<String> = checkout_args(&state.snapshot.refs, kind, name);
    let in_progress: Option<&'static str> = state.in_progress();
    let mut menu: PopupMenu = menu;
    if !is_current {
        menu = menu.item(git("Checkout".into(), "Checking out…", checkout).unless(in_progress));
    }
    menu = menu.item({
        let model: Entity<RepoModel> = model.clone();
        let name: String = name.to_owned();
        PopupMenuItem::new(format!("New branch from '{name}'")).on_click(move |_, window, cx| {
            ask_new_branch(&model, format!("New branch from {name}"), name.clone(), window, cx);
        })
    });
    if !is_current {
        menu = menu
            .separator()
            .item(git(format!("Merge '{name}' into '{current}'"), "Merging…", words(&["merge", "--no-edit", name])).unless(in_progress))
            .item(git(format!("Rebase '{current}' onto '{name}'"), "Rebasing…", words(&["rebase", name])).unless(in_progress));
    }
    menu = menu.separator();
    if kind == RefKind::Local {
        let push: PopupMenuItem = {
            let model: Entity<RepoModel> = model.clone();
            let name: String = name.to_owned();
            let remote: Option<String> =
                upstream.as_ref().and_then(|upstream| upstream.split_once('/').map(|(remote, _)| remote.to_owned()));
            PopupMenuItem::new("Push").on_click(move |_, _, cx| {
                let name: String = name.clone();
                let remote: Option<String> = remote.clone();
                let success: SharedString = format!("Pushed {name}").into();
                model.update(cx, |model, cx| {
                    let job = move |workdir: &std::path::Path| push_branch(workdir, &name, false, remote.as_deref());
                    model.execute("Pushing…", Some(success), job, cx).detach();
                });
            })
        };
        menu = menu.item(push);
        // what the server has and this branch does not
        let force_push: Option<ForcePush> =
            state.snapshot.refs.head_target().filter(|_| is_current).and_then(|head| state.force_push_over(Some(&head)));
        if let Some(force_push) = force_push.filter(|_| is_expert(cx)) {
            let model: Entity<RepoModel> = model.clone();
            menu = menu.item(expert_entry("Force push").on_click(move |_, window, cx| {
                ask_force_push(&model, force_push.clone(), window, cx);
            }));
        }
        menu = menu.item(asking(
            PopupMenuItem::new("Rename"),
            |name| Prompt::new(format!("Rename {name}"), "Rename").input("Name", name),
            |name, answer| ["branch", "-m", name, answer].map(str::to_owned).into(),
        ));
    }
    if !is_current {
        menu = match kind {
            RefKind::Local => menu.item(asking(
                PopupMenuItem::new("Delete"),
                |name| {
                    Prompt::new(format!("Delete branch {name}?"), "Delete")
                        .message("Commits that exist only on this branch become unreachable.")
                        .danger()
                },
                |name, _| ["branch", "-D", name].map(str::to_owned).into(),
            )),
            RefKind::Remote => menu.item(asking(
                PopupMenuItem::new("Delete on remote"),
                |name| {
                    Prompt::new(format!("Delete {name} on the remote?"), "Delete")
                        .message("The branch is removed from the server for everyone.")
                        .danger()
                },
                |name, _| {
                    let (remote, branch) = name.split_once('/').unwrap_or(("origin", name));
                    ["push", remote, "--delete", branch].map(str::to_owned).into()
                },
            )),
            _ => menu
                .item(git("Push tag".into(), "Pushing…", words(&["push", "origin", &format!("refs/tags/{name}")])))
                .item(asking(
                    PopupMenuItem::new("Delete"),
                    |name| Prompt::new(format!("Delete tag {name}?"), "Delete").message("Only the local tag is deleted.").danger(),
                    |name, _| ["tag", "-d", name].map(str::to_owned).into(),
                ))
                .when(is_expert(cx), |menu| {
                    menu.item(asking(
                        expert_entry("Force push tag"),
                        |name| {
                            Prompt::new(format!("Force push tag {name}?"), "Force push")
                                .message(
                                    "The tag of the server moves to the commit of yours. Others keep the old one until they \
                                     delete it.",
                                )
                                .danger()
                        },
                        |name, _| ["push", "--force", "origin", &format!("refs/tags/{name}")].map(str::to_owned).into(),
                    ))
                    .item(asking(
                        expert_entry("Delete tag on remote"),
                        |name| {
                            Prompt::new(format!("Delete tag {name} on the remote?"), "Delete")
                                .message("The tag is removed from the server for everyone. Yours stays.")
                                .danger()
                        },
                        |name, _| ["push", "origin", "--delete", &format!("refs/tags/{name}")].map(str::to_owned).into(),
                    ))
                }),
        };
    }
    let copied: String = name.to_owned();
    menu.separator().item(PopupMenuItem::new("Copy name").on_click(move |_, window, cx| {
        copy(copied.clone(), "Name", window, cx);
    }))
}

fn stash_menu(menu: PopupMenu, model: &Entity<RepoModel>, reference: &str, message: &str, cx: &App) -> PopupMenu {
    let in_progress: Option<&'static str> = model.read(cx).in_progress();
    let git = |label: &str, busy: &'static str, command: &'static str| {
        let model: Entity<RepoModel> = model.clone();
        let reference: String = reference.to_owned();
        PopupMenuItem::new(label.to_owned()).on_click(move |_, _, cx| {
            model.update(cx, |model, cx| model.git(busy, &["stash", command, &reference], cx));
        })
    };
    let drop: PopupMenuItem = {
        let model: Entity<RepoModel> = model.clone();
        let reference: String = reference.to_owned();
        let message: String = message.to_owned();
        PopupMenuItem::new("Drop").on_click(move |_, window, cx| {
            let model: Entity<RepoModel> = model.clone();
            let reference: String = reference.clone();
            let prompt: Prompt = Prompt::new("Drop this stash?", "Drop").message(message.clone()).danger();
            prompt::open(prompt, window, cx, move |_, _, cx| {
                model.update(cx, |model, cx| model.git("Dropping…", &["stash", "drop", &reference], cx));
            });
        })
    };
    menu.item(git("Pop", "Unstashing…", "pop").unless(in_progress))
        .item(git("Apply", "Applying…", "apply").unless(in_progress))
        .separator()
        .item(drop)
}

impl Render for BranchesPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count: usize = self.rows.len();
        let panel: Entity<Self> = cx.entity();
        let model: Entity<RepoModel> = self.model.clone();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                toolbar()
                    .child(div().flex_1().child(search_field(&self.search)))
                    .child(icon_button("new-branch", "plus", "New branch from HEAD", true).on_click(cx.listener(
                        |this, _, window, cx| {
                            ask_new_branch(&this.model, "New branch from HEAD".into(), "HEAD".into(), window, cx);
                        },
                    ))),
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
                    .context_menu(move |menu, _, cx| match panel.read(cx).selected.clone() {
                        Some(Target::Reference { kind, name, .. }) => reference_menu(menu, &model, kind, &name, cx),
                        Some(Target::Stash { reference, message }) => stash_menu(menu, &model, &reference, &message, cx),
                        _ => menu.label("Select a branch, a tag or a stash"),
                    }),
            )
    }
}
