//! What a push sends, before it leaves: its commits, and the tags that the server does not have.

use super::layout::is_simple;
use super::model::{ModelEvent, RepoModel};
use super::motion;
use super::theme::*;
use super::time;
use super::widgets::{
    MenuEntry as _, TextButton, banner, button, checkbox, clicks, closes_from_title_bar, icon, menu_button, notify, ref_label,
    text_link,
};
use anyhow::bail;
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, rgb, uniform_list,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Disableable as _, WindowExt as _};
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::git::push::{self, Destination, LocalTag, Outgoing, OutgoingCommit};
use mx_git_viewer::git::refs::{RefKind, Refs};
use mx_git_viewer::language::{counted, later, tr};
use mx_git_viewer::text;
use mx_git_viewer::logs;
use rustc_hash::FxHashSet;
use std::ops::Range;
use std::path::PathBuf;

const SHOWN_COMMITS: usize = 8;
const SHOWN_TAGS: usize = 5;

enum Tags {
    Asking,
    /// The ones that the server does not have.
    Missing(Vec<LocalTag>),
    Unknown,
}

/// Shows what goes to a server, and asks which tags go along.
pub struct PushDialog {
    model: Entity<RepoModel>,
    branch: String,
    places: Vec<Destination>,
    /// Index of the one that is chosen.
    place: usize,
    outgoing: Outgoing,
    /// Commits of the branch here and on the server, when they were read.
    tips: [Option<ObjectId>; 2],
    tags: Tags,
    picked: FxHashSet<String>,
    commits_scroll: UniformListScrollHandle,
    tags_scroll: UniformListScrollHandle,
    focus: FocusHandle,
    /// Commits that are read again, for another place or after something changed.
    reading: Option<Task<()>>,
    asking: Option<Task<()>>,
    _model_changed: Subscription,
}

/// Opens the dialog for a branch, the current one by default. `picked` are tags to send with it.
pub fn ask_push(model: &Entity<RepoModel>, branch: Option<&str>, picked: Vec<String>, window: &mut Window, cx: &mut App) {
    let state: &RepoModel = model.read(cx);
    let Some(branch) = branch.or(state.snapshot.refs.current_branch()).map(str::to_owned) else {
        return notify(tr("HEAD is detached, there is no branch to push"), true, window, cx);
    };
    if state.snapshot.refs.remotes.is_empty() { return model.update(cx, |_, cx| cx.emit(ModelEvent::RemoteNeeded)); }
    let workdir: PathBuf = state.workdir.clone();
    let model: Entity<RepoModel> = model.clone();
    let name: String = branch.clone();
    let read: Task<anyhow::Result<(Vec<Destination>, Outgoing)>> = cx.background_executor().spawn(async move {
        // a commit that was just made is not in the history on screen yet
        let refs: Refs = Refs::read(&gix::open(&workdir)?)?;
        if refs.find(RefKind::Local, &name).is_none() {
            bail!(later("There is nothing to push yet: make a first commit"));
        }
        let places: Vec<Destination> = push::destinations(&workdir, &refs, &name);
        let outgoing: Outgoing = push::outgoing(&workdir, &name, &places[0])?;
        Ok((places, outgoing))
    });
    window
        .spawn(cx, async move |cx| {
            let read: anyhow::Result<(Vec<Destination>, Outgoing)> = read.await;
            let _ = cx.update(|window, cx| match read {
                Ok((places, outgoing)) => PushDialog::open(model, branch, places, outgoing, picked, window, cx),
                Err(error) => notify(format!("{error:#}"), true, window, cx),
            });
        })
        .detach();
}

impl PushDialog {
    fn open(
        model: Entity<RepoModel>,
        branch: String,
        places: Vec<Destination>,
        outgoing: Outgoing,
        picked: Vec<String>,
        window: &mut Window,
        cx: &mut App,
    ) {
        logs::info(format_args!("Push dialog of {branch}: {} commits", outgoing.count));
        let title: SharedString = text!("Push {branch}", branch).into();
        let view: Entity<Self> = cx.new(|cx| {
            let model_changed: Subscription = cx.observe(&model, |this: &mut Self, _, cx| {
                if this.tips(cx) != this.tips {
                    this.read(cx);
                }
                cx.notify();
            });
            let mut dialog: Self = Self {
                model,
                branch,
                places,
                place: 0,
                outgoing,
                tips: [None; 2],
                tags: Tags::Asking,
                picked: picked.into_iter().collect(),
                commits_scroll: UniformListScrollHandle::new(),
                tags_scroll: UniformListScrollHandle::new(),
                focus: cx.focus_handle(),
                reading: None,
                asking: None,
                _model_changed: model_changed,
            };
            dialog.tips = dialog.tips(cx);
            dialog.ask_tags(cx);
            dialog
        });
        let focus: FocusHandle = view.read(cx).focus.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let accepted: Entity<Self> = view.clone();
            dialog
                .title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(title.clone()))
                .w(px(680.))
                .bg(rgb(RAISED))
                .on_ok(move |_, window, cx| {
                    accepted.update(cx, |dialog, cx| {
                        if !dialog.has_to_pull(cx) {
                            dialog.send(window, cx);
                        }
                    });
                    // it closes by itself when there is something to send
                    false
                })
                .child(view.clone())
        });
        focus.focus(window, cx);
    }

    fn place(&self) -> &Destination {
        &self.places[self.place]
    }

    fn tips(&self, cx: &App) -> [Option<ObjectId>; 2] {
        let refs: &Refs = &self.model.read(cx).snapshot.refs;
        [(RefKind::Local, self.branch.clone()), (RefKind::Remote, self.place().name())]
            .map(|(kind, name)| refs.find(kind, &name).map(|reference| reference.target))
    }

    fn choose(&mut self, place: usize, cx: &mut Context<Self>) {
        if place == self.place { return; }
        let has_same_tags: bool = self.places[place].remote == self.place().remote;
        self.place = place;
        logs::action(format_args!("Push to {}", self.place().name()));
        self.read(cx);
        if !has_same_tags {
            self.ask_tags(cx);
        }
        cx.notify();
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        self.tips = self.tips(cx);
        self.places[self.place].is_new = self.tips[1].is_none();
        let workdir: PathBuf = self.model.read(cx).workdir.clone();
        let (branch, place): (String, Destination) = (self.branch.clone(), self.place().clone());
        let read = cx.background_executor().spawn(async move { push::outgoing(&workdir, &branch, &place) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let outgoing: anyhow::Result<Outgoing> = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                this.outgoing = outgoing.unwrap_or_default();
                cx.notify();
            });
        }));
    }

    fn ask_tags(&mut self, cx: &mut Context<Self>) {
        // people who do not use tags have nothing to choose
        if is_simple(cx) {
            self.tags = Tags::Missing(Vec::new());
            return;
        }
        self.tags = Tags::Asking;
        let workdir: PathBuf = self.model.read(cx).workdir.clone();
        let (branch, remote): (String, String) = (self.branch.clone(), self.place().remote.clone());
        let read = cx.background_executor().spawn(async move {
            let mut tags: Vec<LocalTag> = push::tags_of(&workdir, &branch)?;
            if tags.is_empty() { return Ok((tags, false)); }
            let sent: FxHashSet<String> = push::tags_on(&workdir, &remote)?;
            tags.retain(|tag| !sent.contains(&tag.name));
            Ok((tags, push::follows_tags(&workdir)))
        });
        self.asking = Some(cx.spawn(async move |this, cx| {
            let read: anyhow::Result<(Vec<LocalTag>, bool)> = read.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                this.tags = match read {
                    Ok((tags, follows)) => {
                        this.picked.retain(|name| tags.iter().any(|tag| tag.name == *name));
                        if follows {
                            this.picked.extend(tags.iter().filter(|tag| tag.title.is_some()).map(|tag| tag.name.clone()));
                        }
                        Tags::Missing(tags)
                    }
                    Err(_) => Tags::Unknown,
                };
                cx.notify();
            });
        }));
    }

    /// The branch itself has something to send.
    fn has_branch(&self) -> bool {
        self.outgoing.count > 0 || self.place().is_new
    }

    /// The server refuses the push, and a pull can change that from here.
    fn has_to_pull(&self, cx: &App) -> bool {
        let state: &RepoModel = self.model.read(cx);
        let is_current: bool = state.snapshot.refs.current_branch() == Some(self.branch.as_str());
        self.outgoing.behind > 0 && is_current && state.in_progress().is_none()
    }

    fn can_send(&self, cx: &App) -> bool {
        self.reading.is_none() && self.model.read(cx).busy.is_none() && (self.has_branch() || !self.picked.is_empty())
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_send(cx) { return; }
        let mut tags: Vec<String> = self.picked.iter().cloned().collect();
        tags.sort_unstable();
        let branch: Option<String> = self.has_branch().then(|| self.branch.clone());
        let place: Destination = self.place().clone();
        window.close_dialog(cx);
        self.model.update(cx, |model, cx| model.send(branch, place, tags, cx));
    }

    fn toggle(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.picked.remove(name) {
            self.picked.insert(name.to_owned());
        }
        cx.notify();
    }

    fn render_way(&self, cx: &mut Context<Self>) -> Div {
        let place: &Destination = self.place();
        let server = || ref_label([PURPLE], place.name());
        // in the simple interface, a branch only goes to its own one
        let is_alone: bool = self.places.len() == 1 || is_simple(cx);
        div()
            .flex()
            .items_center()
            .h(CONTROL_HEIGHT)
            .gap(px(10.))
            .child(ref_label([REF_GREEN], self.branch.clone()))
            .child(icon("arrow-right", px(14.), rgb(TEXT_DIM)))
            .child(match is_alone {
                true => server().into_any_element(),
                false => self.render_places(server(), cx),
            })
            .when(place.is_new, |way| {
                way.child(
                    div()
                        .px(px(7.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(gpui::rgba(BLUE_TINT))
                        .text_size(SMALL_FONT_SIZE)
                        .text_color(rgb(LINK))
                        .child(tr("New on the server")),
                )
            })
    }

    fn render_places(&self, label: Div, cx: &mut Context<Self>) -> AnyElement {
        let (view, chosen): (Entity<Self>, usize) = (cx.entity(), self.place);
        let names: Vec<String> = self.places.iter().map(Destination::name).collect();
        let label: Div = label.gap(px(6.)).text_size(FONT_SIZE).child(icon("chevron-down", px(12.), rgb(TEXT_DIM)));
        menu_button("push-place", label)
            .border_1()
            .border_color(rgb(CONTROL_BORDER))
            .dropdown_menu(move |menu, _, _| {
                names.iter().enumerate().fold(menu, |menu, (index, name)| {
                    let view: Entity<Self> = view.clone();
                    menu.item(PopupMenuItem::new(name.clone()).checked(index == chosen).on_choose(move |_, _, cx| {
                        view.update(cx, |this, cx| this.choose(index, cx));
                    }))
                })
            })
            .into_any_element()
    }

    fn render_commits(&self, cx: &mut Context<Self>) -> Div {
        let shown: usize = self.outgoing.commits.len();
        if shown == 0 {
            let text: &str = match self.place().is_new {
                true => tr("The server already has these commits: only the branch is new"),
                false => tr("The server already has every commit"),
            };
            return frame(1, 1).child(
                div()
                    .flex()
                    .items_center()
                    .h(ROW_HEIGHT)
                    .px(px(8.))
                    .gap(px(8.))
                    .text_color(rgb(TEXT_DIM))
                    .child(icon("check", px(14.), rgb(GREEN)))
                    .child(text),
            );
        }
        frame(shown, SHOWN_COMMITS)
            .child(
                uniform_list("push-commits", shown, cx.processor(Self::render_commit_rows))
                    .size_full()
                    .track_scroll(&self.commits_scroll),
            )
            .child(Scrollbar::vertical(&self.commits_scroll))
    }

    fn render_commit_rows(&mut self, range: Range<usize>, _window: &mut Window, _cx: &mut Context<Self>) -> Vec<AnyElement> {
        let today = time::today();
        range
            .filter_map(|index| Some((index, self.outgoing.commits.get(index)?)))
            .map(|(index, OutgoingCommit { id, author, time, subject })| {
                let detail = |width: f32| div().flex_none().w(px(width)).truncate().text_color(rgb(TEXT_DIM));
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .h(ROW_HEIGHT)
                    .pr(px(12.))
                    .gap(px(10.))
                    .child(lane(index == 0))
                    .child(div().flex_1().min_w_0().truncate().child(subject.clone()))
                    .child(detail(110.).child(author.clone()))
                    .child(detail(118.).child(time::short(*time, today)))
                    .child(
                        div()
                            .flex_none()
                            .font_family(MONO_FONT)
                            .text_size(SMALL_FONT_SIZE)
                            .text_color(rgb(TEXT_FAINT))
                            .child(id.to_hex_with_len(8).to_string()),
                    )
                    .into_any_element()
            })
            .collect()
    }

    fn render_tags(&self, tags: &[LocalTag], cx: &mut Context<Self>) -> Div {
        let count: usize = tags.len();
        let is_every: bool = self.picked.len() == count;
        let title: Div =
            div().text_color(rgb(TEXT_DIM)).child(tr("Tags that are only on this computer. Check the ones to send."));
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().flex().items_center().justify_between().child(title).when(count > 1, |header| {
                let label: &str = if is_every { tr("Uncheck all") } else { tr("Check all") };
                header.child(text_link("push-every-tag", label).on_click(cx.listener(move |this, _, _, cx| {
                    let Tags::Missing(tags) = &this.tags else { return };
                    this.picked = match is_every {
                        true => FxHashSet::default(),
                        false => tags.iter().map(|tag| tag.name.clone()).collect(),
                    };
                    cx.notify();
                })))
            }))
            .child(
                frame(count, SHOWN_TAGS)
                    .child(
                        uniform_list("push-tags", count, cx.processor(Self::render_tag_rows))
                            .size_full()
                            .track_scroll(&self.tags_scroll),
                    )
                    .child(Scrollbar::vertical(&self.tags_scroll)),
            )
    }

    fn render_tag_rows(&mut self, range: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Tags::Missing(tags) = &self.tags else { return Vec::new() };
        range
            .filter_map(|index| Some((index, tags.get(index)?)))
            .map(|(index, LocalTag { name, title })| {
                let picked: String = name.clone();
                div()
                    .id(("push-tag", index))
                    .flex()
                    .items_center()
                    .w_full()
                    .h(ROW_HEIGHT)
                    .px(px(8.))
                    .gap(px(9.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|row| row.bg(rgb(HOVER)))
                    .child(checkbox(("push-tag-check", index), self.picked.contains(name), false))
                    .child(ref_label([TAG_GREY], name.clone()).flex_none())
                    .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_DIM)).children(title.clone()))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        logs::action(format_args!("{} the tag {picked}", clicks(event.click_count())));
                        this.toggle(&picked, cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> Div {
        let mut parts: Vec<String> = Vec::new();
        if self.outgoing.count > 0 {
            parts.push(counted(self.outgoing.count, "1 commit", "{count} commits"));
        }
        if !self.picked.is_empty() {
            parts.push(counted(self.picked.len(), "1 tag", "{count} tags"));
        }
        let state: String = match self.tags {
            Tags::Asking => tr("Looking for the tags that the server does not have…").to_owned(),
            Tags::Unknown => tr("The server did not tell which tags it has").to_owned(),
            Tags::Missing(_) => String::new(),
        };
        let is_late: bool = self.has_to_pull(cx);
        let push: TextButton = button("confirm-push", tr("Push"))
            .disabled(!self.can_send(cx))
            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)));
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_none().child(parts.join(" · ")))
            .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_DIM)).child(state))
            .child(button("cancel-push", tr("Cancel")).outline().on_click(|_, window, cx| window.close_dialog(cx)))
            .child(if is_late { push.outline() } else { push.primary() })
            .when(is_late, |footer| {
                footer.child(button("push-pull", tr("Pull")).primary().on_click(cx.listener(|this, _, window, cx| {
                    window.close_dialog(cx);
                    this.model.update(cx, RepoModel::pull);
                })))
            })
    }
}

/// Commit of a branch in one column, the last one at the top.
fn lane(is_first: bool) -> Div {
    let color: gpui::Hsla = lane_color(0);
    let start: Pixels = if is_first { ROW_HEIGHT / 2. } else { px(0.) };
    div()
        .relative()
        .flex_none()
        .w(px(24.))
        .h_full()
        .child(div().absolute().left(px(15.)).w(px(2.)).bottom_0().top(start).bg(color))
        .child(div().absolute().left(px(12.)).top(ROW_HEIGHT / 2. - px(4.)).size(px(8.)).rounded_full().bg(color))
}

/// Around a list, as high as its rows up to `most` of them.
fn frame(rows: usize, most: usize) -> Div {
    div()
        .relative()
        .h(ROW_HEIGHT * rows.min(most) as f32 + px(10.))
        .p(px(4.))
        .rounded(CONTROL_RADIUS)
        .border_1()
        .border_color(rgb(CONTROL_BORDER))
        .bg(rgb(ISLAND))
}

impl Render for PushDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let behind: usize = self.outgoing.behind;
        let hidden: usize = self.outgoing.count.saturating_sub(self.outgoing.commits.len());
        let tags: Option<Div> = match &self.tags {
            Tags::Missing(tags) if !tags.is_empty() => Some(self.render_tags(tags, cx)),
            _ => None,
        };
        // they come after the server answered
        let tags: Option<Div> = tags.map(|tags| motion::unfolding("push-tags-section", tags, window, cx));
        div()
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(12.))
            .occlude()
            .child(closes_from_title_bar())
            .child(self.render_way(cx))
            .when(behind > 0, |body| {
                let text: String = counted(
                    behind,
                    "The server has 1 commit that you do not have: it refuses the push until you pull",
                    "The server has {count} commits that you do not have: it refuses the push until you pull",
                );
                body.child(banner("triangle-alert", text, ORANGE, ORANGE_TINT).rounded(CONTROL_RADIUS))
            })
            .child(self.render_commits(cx))
            .when(hidden > 0, |body| body.child(div().text_color(rgb(TEXT_DIM)).child(text!("and {hidden} more", hidden))))
            .children(tags)
            .child(self.render_footer(cx))
    }
}
