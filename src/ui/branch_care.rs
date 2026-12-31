//! Windows that look after the branches: one deletes the ones that are merged, the other one brings back what was lost.

use super::branches_panel::ask_new_branch;
use super::layout::update_layout;
use super::model::RepoModel;
use super::theme::*;
use super::time;
use super::widgets::{MenuEntry as _, TextButton, button, checkbox, empty_state, icon, labelled_checkbox};
use anyhow::Result;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::{Disableable as _, WindowExt as _};
use mx_git_viewer::git::cleanup::{self, Cleanup, Lost, Merged};
use mx_git_viewer::git::refs::Refs;
use mx_git_viewer::language::{counted, later, tr, tr_error};
use mx_git_viewer::logs;
use mx_git_viewer::settings::Panel;
use mx_git_viewer::text;
use rustc_hash::FxHashSet;
use std::path::PathBuf;
use std::sync::Arc;

/// Entries that open both windows.
pub fn care_entries(menu: PopupMenu, model: &Entity<RepoModel>, cx: &App) -> PopupMenu {
    let has_head: bool = model.read(cx).has_head();
    let refusal: Option<&'static str> = (!has_head).then_some(later("Nothing is committed yet"));
    let (cleaned, recovered): (Entity<RepoModel>, Entity<RepoModel>) = (model.clone(), model.clone());
    let clean = PopupMenuItem::new(tr("Clean up merged branches"))
        .on_choose(move |_, window, cx| CleanupDialog::open(cleaned.clone(), window, cx));
    let recover = PopupMenuItem::new(tr("Recover lost commits"))
        .on_choose(move |_, window, cx| LostDialog::open(recovered.clone(), window, cx));
    menu.item(clean.unless(refusal)).item(recover.unless(refusal))
}

/// What a window reads as it opens.
fn read<T: Send + 'static>(
    model: &Entity<RepoModel>,
    job: impl FnOnce(&std::path::Path, &Refs) -> Result<T> + Send + 'static,
    cx: &App,
) -> Task<Result<T>> {
    let model: &RepoModel = model.read(cx);
    let (workdir, refs): (PathBuf, Arc<Refs>) = (model.workdir.clone(), model.snapshot.refs.clone());
    cx.background_executor().spawn(async move { job(&workdir, &refs) })
}

pub fn show<V: Render>(title: &'static str, view: Entity<V>, window: &mut Window, cx: &mut App) {
    logs::info(format_args!("Window “{title}”"));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr(title)))
            .w(px(660.))
            .margin_top(px(70.))
            .bg(rgb(RAISED))
            // nothing is deleted nor made with Enter
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

/// List in the middle of a window, or what there is to say in its place.
pub fn frame(id: &'static str, notice: Option<SharedString>, rows: Vec<AnyElement>) -> impl IntoElement {
    div()
        .id(id)
        .h(px(360.))
        .overflow_y_scroll()
        .rounded(CONTROL_RADIUS)
        .border_1()
        .border_color(rgb(CONTROL_BORDER))
        .bg(rgb(ISLAND))
        .map(|list| match notice {
            Some(notice) => list.child(empty_state(notice)),
            None => list.children(rows.into_iter().enumerate().map(|(index, row)| {
                div().when(index > 0, |line| line.border_t_1().border_color(rgb(BORDER))).child(row)
            })),
        })
}

/// Name of something, with what is known of it underneath.
fn described(title: String, line: String) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(div().truncate().child(title))
        .child(div().truncate().text_size(SMALL_FONT_SIZE).text_color(rgb(TEXT_DIM)).child(line))
}

struct CleanupDialog {
    model: Entity<RepoModel>,
    cleanup: Option<Cleanup>,
    chosen: FxHashSet<usize>,
    error: Option<SharedString>,
    _read: Task<()>,
}

impl CleanupDialog {
    fn open(model: Entity<RepoModel>, window: &mut Window, cx: &mut App) {
        let view: Entity<Self> = cx.new(|cx| {
            let read: Task<Result<Cleanup>> = read(&model, cleanup::read_merged, cx);
            let task: Task<()> = cx.spawn(async move |this, cx| {
                let cleanup: Result<Cleanup> = read.await;
                let _ = this.update(cx, |this: &mut Self, cx| {
                    match cleanup {
                        Ok(cleanup) => {
                            // one that was just made is there too, and it is to be used
                            let old = cleanup.merged.iter().enumerate().filter(|(_, branch)| !branch.is_new);
                            this.chosen = old.map(|(index, _)| index).collect();
                            this.cleanup = Some(cleanup);
                        }
                        Err(error) => this.error = Some(tr_error(&format!("{error:#}")).into()),
                    }
                    cx.notify();
                });
            });
            Self { model, cleanup: None, chosen: FxHashSet::default(), error: None, _read: task }
        });
        show(later("Clean up merged branches"), view, window, cx);
    }

    fn merged(&self) -> &[Merged] {
        self.cleanup.as_ref().map_or(&[], |cleanup| &cleanup.merged)
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.merged().iter().enumerate().filter(|(index, _)| self.chosen.contains(index));
        let branches: Vec<Merged> = chosen.map(|(_, branch)| branch.clone()).collect();
        if branches.is_empty() { return; }
        window.close_dialog(cx);
        let done: String = counted(branches.len(), "1 branch is deleted", "{count} branches are deleted");
        self.model.update(cx, |model, cx| {
            model.execute(later("Deleting…"), Some(done.into()), move |workdir| cleanup::delete(workdir, &branches), cx).detach();
        });
    }

    fn toggle(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.chosen.remove(&index) {
            self.chosen.insert(index);
        }
        cx.notify();
    }

    fn render_branch(&self, index: usize, branch: &Merged, cx: &mut Context<Self>) -> AnyElement {
        let end: Option<&str> = match branch {
            Merged { is_new: true, .. } => Some(tr("has no commit of its own yet")),
            Merged { is_squashed: true, .. } => Some(tr("merged as a single commit, or commit by commit")),
            _ => None,
        };
        let line: Vec<&str> = [Some(branch.subject.as_str()), end].into_iter().flatten().collect();
        div()
            .id(("merged", index))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(7.))
            .hover(|style| style.bg(rgb(CONTROL_HOVER)))
            .child(checkbox(("merged-box", index), self.chosen.contains(&index), false))
            .child(icon("git-branch", px(15.), rgb(TEXT_DIM)))
            .child(described(branch.name.clone(), line.join(" · ")))
            .child(div().flex_none().text_color(rgb(TEXT_FAINT)).child(time::date(branch.time)))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, cx)))
            .into_any_element()
    }
}

impl Render for CleanupDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count: usize = self.merged().len();
        let notice: Option<SharedString> = match &self.cleanup {
            _ if self.error.is_some() => self.error.clone(),
            None => Some(tr("Comparing the branches…").into()),
            Some(_) if count == 0 => Some(tr("Every branch has something of its own: there is nothing to clean up").into()),
            Some(_) => None,
        };
        let main: &str = self.cleanup.as_ref().map_or("main", |cleanup| &cleanup.main);
        let introduction: String =
            text!("Everything in these branches is in {main} too, so nothing is lost. The ones of the servers stay there.", main);
        let rows: Vec<AnyElement> =
            self.merged().iter().enumerate().map(|(index, branch)| self.render_branch(index, branch, cx)).collect();
        let chosen: usize = self.chosen.len();
        let is_all: bool = chosen == count;
        let label: String = match chosen {
            0 => tr("No branch selected").to_owned(),
            _ => counted(chosen, "1 branch selected", "{count} branches selected"),
        };
        let delete: TextButton = button("delete-merged", tr("Delete"))
            .danger()
            .disabled(chosen == 0)
            .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx)));
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(12.))
            .occlude()
            .child(div().text_color(rgb(TEXT_DIM)).child(introduction))
            .child(frame("merged-branches", notice, rows))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(count > 0, |bar| {
                        bar.child(labelled_checkbox("all-merged", chosen > 0, is_all, label).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.chosen = if is_all { FxHashSet::default() } else { (0..count).collect() };
                                cx.notify();
                            },
                        )))
                    })
                    .child(div().flex_1())
                    .child(button("cancel", tr("Cancel")).outline().on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(delete),
            )
    }
}

struct LostDialog {
    model: Entity<RepoModel>,
    lost: Option<Vec<Lost>>,
    error: Option<SharedString>,
    _read: Task<()>,
}

impl LostDialog {
    fn open(model: Entity<RepoModel>, window: &mut Window, cx: &mut App) {
        let view: Entity<Self> = cx.new(|cx| {
            let read: Task<Result<Vec<Lost>>> = read(&model, cleanup::read_lost, cx);
            let task: Task<()> = cx.spawn(async move |this, cx| {
                let lost: Result<Vec<Lost>> = read.await;
                let _ = this.update(cx, |this: &mut Self, cx| {
                    match lost {
                        Ok(lost) => this.lost = Some(lost),
                        Err(error) => this.error = Some(tr_error(&format!("{error:#}")).into()),
                    }
                    cx.notify();
                });
            });
            Self { model, lost: None, error: None, _read: task }
        });
        show(later("Recover lost commits"), view, window, cx);
    }

    /// Brings a branch back under its name, or asks for one.
    fn restore(&mut self, lost: &Lost, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        let id: gix::ObjectId = lost.id;
        let Some(name) = lost.branch.clone() else { return ask_new_branch(&self.model, id.to_string(), window, cx) };
        let done: String = text!("{name} is back", name);
        self.model.update(cx, |model, cx| {
            model.execute(later("Restoring…"), Some(done.into()), move |workdir| cleanup::restore(workdir, &name, &id), cx).detach();
        });
    }

    /// Shows the commit beside the history, which does not have it.
    fn look_at(&mut self, id: gix::ObjectId, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        update_layout(cx, |layout| layout.set_open(Panel::History, true));
        self.model.update(cx, |model, cx| model.select(id, cx));
    }

    fn render_lost(&self, index: usize, lost: &Lost, cx: &mut Context<Self>) -> AnyElement {
        let glyph: &str = if lost.branch.is_some() { "git-branch" } else { "git-commit-horizontal" };
        let title: String = lost.branch.clone().unwrap_or_else(|| lost.subject.clone());
        let count: String = match lost.count {
            0 => tr("its commits are in another branch").to_owned(),
            count => counted(count, "1 commit", "{count} commits"),
        };
        let hash: String = lost.id.to_hex_with_len(8).to_string();
        let subject: Option<&str> = lost.branch.is_some().then_some(lost.subject.as_str());
        let when: String = time::at(lost.time);
        let line: Vec<&str> =
            [Some(count.as_str()), subject, Some(hash.as_str()), Some(lost.author.as_str()), Some(when.as_str())].into_iter().flatten().collect();
        let (id, restored): (gix::ObjectId, Lost) = (lost.id, lost.clone());
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(7.))
            .child(icon(glyph, px(15.), rgb(if lost.branch.is_some() { YELLOW } else { TEXT_DIM })))
            .child(described(title, line.join(" · ")))
            .child(
                button(("look-at", index), tr("Show"))
                    .outline()
                    .on_click(cx.listener(move |this, _, window, cx| this.look_at(id, window, cx))),
            )
            .child(
                button(("restore", index), tr("Restore"))
                    .outline()
                    .on_click(cx.listener(move |this, _, window, cx| this.restore(&restored, window, cx))),
            )
            .into_any_element()
    }
}

impl Render for LostDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let notice: Option<SharedString> = match &self.lost {
            _ if self.error.is_some() => self.error.clone(),
            None => Some(tr("Looking for lost commits…").into()),
            Some(lost) if lost.is_empty() => Some(tr("Nothing was lost: every commit is in a branch").into()),
            Some(_) => None,
        };
        let lost: &[Lost] = self.lost.as_deref().unwrap_or_default();
        let rows: Vec<AnyElement> = lost.iter().enumerate().map(|(index, lost)| self.render_lost(index, lost, cx)).collect();
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(12.))
            .occlude()
            .child(div().text_color(rgb(TEXT_DIM)).child(tr(
                "Deleted branches, and commits made here that no branch has anymore. Git keeps them for a few weeks, then deletes them for good.",
            )))
            .child(frame("lost-commits", notice, rows))
    }
}
