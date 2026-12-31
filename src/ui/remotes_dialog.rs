//! Servers of the repository: lists them, adds, changes and removes them.

use super::host_logos::{address_field, logo};
use super::model::RepoModel;
use super::prompt::{self, Prompt};
use super::theme::*;
use super::widgets::{button, field, icon, icon_button, selectable};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Disableable as _, WindowExt as _};
use mx_git_viewer::git::hosts::{Host, HostedRepository};
use mx_git_viewer::git::remotes::{self, ORIGIN, Remote};
use mx_git_viewer::language::{later, tr, tr_error};
use mx_git_viewer::text;

const LABEL_WIDTH: f32 = 70.;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Form {
    New,
    Edit(Remote),
}

pub struct RemotesDialog {
    model: Entity<RepoModel>,
    form: Option<Form>,
    name: Entity<InputState>,
    address: Entity<InputState>,
    /// Why the form is refused.
    error: Option<SharedString>,
    /// Opened because there is nowhere to push to.
    is_needed: bool,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl RemotesDialog {
    pub fn open(model: Entity<RepoModel>, is_needed: bool, window: &mut Window, cx: &mut App) {
        let dialog: Entity<Self> = cx.new(|cx| Self::new(model, is_needed, window, cx));
        let opened: Entity<Self> = dialog.clone();
        window.open_dialog(cx, move |view, _, _| {
            let accepted: Entity<Self> = dialog.clone();
            view.title(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Remotes")))
                .w(px(620.))
                .bg(rgb(RAISED))
                // enter answers the form first
                .on_ok(move |_, window, cx| {
                    accepted.update(cx, |dialog, cx| {
                        if dialog.form.is_none() { return true; }
                        dialog.submit(window, cx);
                        false
                    })
                })
                .child(dialog.clone())
        });
        opened.update(cx, |dialog, cx| {
            if dialog.remotes(cx).is_empty() {
                dialog.open_form(Form::New, window, cx);
            }
        });
    }

    fn new(model: Entity<RepoModel>, is_needed: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).placeholder(ORIGIN));
        let address: Entity<InputState> =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://github.com/owner/repository.git"));
        let mut subscriptions: Vec<Subscription> = [&name, &address]
            .map(|input| {
                cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.error = None;
                        cx.notify();
                    }
                })
            })
            .into();
        subscriptions.push(cx.observe(&model, |_, _, cx| cx.notify()));
        Self { model, form: None, name, address, error: None, is_needed, scroll: ScrollHandle::new(), _subscriptions: subscriptions }
    }

    fn remotes(&self, cx: &App) -> Vec<Remote> {
        self.model.read(cx).snapshot.refs.remotes.clone()
    }

    fn open_form(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        let (name, address): (String, String) = match &form {
            Form::Edit(remote) => (remote.name.clone(), remote.address.clone()),
            Form::New if self.remotes(cx).iter().any(|remote| remote.name == ORIGIN) => Default::default(),
            Form::New => (ORIGIN.to_owned(), String::new()),
        };
        let asked: Entity<InputState> = if name.is_empty() { self.name.clone() } else { self.address.clone() };
        self.name.update(cx, |input, cx| input.set_value(name, window, cx));
        self.address.update(cx, |input, cx| input.set_value(address, window, cx));
        asked.update(cx, |input, cx| input.focus(window, cx));
        if form == Form::New {
            self.scroll.scroll_to_bottom();
        }
        self.form = Some(form);
        self.error = None;
        cx.notify();
    }

    fn close_form(&mut self, cx: &mut Context<Self>) {
        self.form = None;
        self.error = None;
        cx.notify();
    }

    fn values(&self, cx: &App) -> (String, String) {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        (text(&self.name), text(&self.address))
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(form), (name, address)) = (self.form.clone(), self.values(cx)) else { return };
        if name.is_empty() || address.is_empty() { return; }
        let model: &RepoModel = self.model.read(cx);
        let old: Option<&Remote> = match &form {
            Form::New => None,
            Form::Edit(remote) => Some(remote),
        };
        let is_taken: bool =
            old.is_none_or(|old| old.name != name) && model.snapshot.refs.remotes.iter().any(|remote| remote.name == name);
        let error: Option<String> = match remotes::check_name(&name) {
            _ if is_taken => Some(text!("There is already a remote named {name}", name)),
            Err(error) => Some(tr_error(&format!("{error:#}"))),
            Ok(()) => None,
        };
        if let Some(error) = error {
            self.error = Some(error.into());
            return cx.notify();
        }
        if old.is_some_and(|old| old.name == name && old.address == address) { return self.close_form(cx); }
        let is_elsewhere: bool = old.is_none_or(|old| old.address != address);
        let label: &'static str = if old.is_some() { tr("Changing the remote…") } else { tr("Adding the remote…") };
        let fetched: String = name.clone();
        let task: Task<bool> = self.model.update(cx, |model, cx| {
            let job = move |workdir: &std::path::Path| match &form {
                Form::New => remotes::add(workdir, &name, &address),
                Form::Edit(old) => remotes::change(workdir, old, &name, &address),
            };
            model.execute(label, None, job, cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            // what was typed stays there when git refuses it
            if !task.await { return; }
            let _ = this.update(cx, |this, cx| {
                this.close_form(cx);
                if is_elsewhere {
                    // shows its branches, or that the address is wrong
                    this.model.update(cx, |model, cx| model.fetch_from(&fetched, cx));
                }
            });
        })
        .detach();
    }

    fn ask_remove(&self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let refs = &self.model.read(cx).snapshot.refs;
        let followed: usize = refs
            .upstreams
            .values()
            .filter(|upstream| refs.split_remote(upstream).is_some_and(|(remote, _)| remote == name))
            .count();
        let mut message: String = tr("The server keeps everything. Only this repository forgets its address and its branches.").into();
        match followed {
            0 => {}
            1 => message.push_str(tr(" One of your branches pulls from it and pushes to it: it will not anymore.")),
            _ => message.push_str(&text!(" {followed} of your branches pull from it and push to it: they will not anymore.", followed)),
        }
        let (model, name): (Entity<RepoModel>, String) = (self.model.clone(), name.to_owned());
        let question: Prompt = Prompt::new(text!("Remove the remote {name}?", name), tr("Remove")).message(message).danger();
        prompt::open(question, window, cx, move |_, _, cx| {
            let name: String = name.clone();
            model.update(cx, |model, cx| {
                model.execute(later("Removing the remote…"), None, move |workdir| remotes::remove(workdir, &name), cx).detach();
            });
        });
    }

    fn render_remote(&self, index: usize, remote: &Remote, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_idle: bool = self.model.read(cx).busy.is_none();
        let (edited, removed): (Remote, String) = (remote.clone(), remote.name.clone());
        let hosted: Option<HostedRepository> = HostedRepository::of(&remote.address);
        let line = |id: &'static str, text: String| {
            div().truncate().text_size(SMALL_FONT_SIZE).text_color(rgb(TEXT_DIM)).child(selectable((id, index), text))
        };
        div()
            .id(("remote", index))
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .py(px(7.))
            .child(match &hosted {
                Some(hosted) => logo(hosted.host, px(16.)).into_any_element(),
                None => icon("server", px(16.), rgb(PURPLE)).into_any_element(),
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(selectable(("name", index), remote.name.clone())))
                    .child(line("address", remotes::shown(&remote.address).into_owned()))
                    .children(remote.push_address.as_ref().map(|address| {
                        line("push-address", text!("Pushes go to {value}", value = remotes::shown(address)))
                    })),
            )
            .children(hosted.map(|HostedRepository { host, page }| {
                icon_button(("page", index), "external-link", text!("Open on {host}", host = host.name()), true)
                    .on_click(move |_, _, cx| cx.open_url(&page))
            }))
            .child(icon_button(("edit", index), "pencil", tr("Edit"), is_idle).on_click(cx.listener(move |this, _, window, cx| {
                this.open_form(Form::Edit(edited.clone()), window, cx);
            })))
            .child(icon_button(("remove", index), "trash", tr("Remove"), is_idle).on_click(cx.listener(move |this, _, window, cx| {
                this.ask_remove(&removed, window, cx);
            })))
    }

    fn render_form(&self, form: &Form, can_cancel: bool, cx: &mut Context<Self>) -> Div {
        let (name, address): (String, String) = self.values(cx);
        let can_submit: bool = !name.is_empty() && !address.is_empty() && self.model.read(cx).busy.is_none();
        let row = |label: &'static str, input: Input| {
            div()
                .flex()
                .items_center()
                .child(div().flex_none().w(px(LABEL_WIDTH)).text_color(rgb(TEXT_DIM)).child(label))
                .child(div().flex_1().min_w_0().child(input))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(10.))
            .child(row(tr("Name"), field(&self.name)))
            .child(row(tr("Address"), address_field(&self.address, cx)))
            // who has an address does not need to create one
            .when(*form == Form::New && Host::of(&address).is_none(), |rows| rows.child(render_hosts()))
            .children(self.error.clone().map(|error| div().pl(px(LABEL_WIDTH)).text_color(rgb(RED)).child(error)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .when(can_cancel, |buttons| {
                        buttons.child(
                            button("cancel-remote", tr("Cancel")).outline().on_click(cx.listener(|this, _, _, cx| this.close_form(cx))),
                        )
                    })
                    .child(
                        button("save-remote", if *form == Form::New { tr("Add") } else { tr("Save") })
                            .primary()
                            .disabled(!can_submit)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

/// Pages that create a repository, whose address is then given here.
fn render_hosts() -> Div {
    let hosts = Host::PUBLIC.map(|host| {
        button(host.name(), host.name())
            .glyph(logo(host, px(14.)))
            .outline()
            .on_click(move |_, _, cx| cx.open_url(host.new_repository()))
    });
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .pl(px(LABEL_WIDTH))
        .text_color(rgb(TEXT_DIM))
        .child(tr("No repository there yet? Create an empty one, then copy its address:"))
        .child(div().flex().flex_wrap().gap(px(6.)).children(hosts))
}

impl Render for RemotesDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let remotes: Vec<Remote> = self.remotes(cx);
        let form: Option<Form> = self.form.clone();
        let is_edited = |remote: &Remote| matches!(&form, Some(Form::Edit(edited)) if edited.name == remote.name);
        let mut rows: Vec<AnyElement> = Vec::with_capacity(remotes.len() + 1);
        for (index, remote) in remotes.iter().enumerate() {
            rows.push(match &form {
                Some(form) if is_edited(remote) => self.render_form(form, true, cx).into_any_element(),
                _ => self.render_remote(index, remote, cx).into_any_element(),
            });
        }
        if let Some(form) = form.as_ref().filter(|form| **form == Form::New) {
            rows.push(self.render_form(form, !remotes.is_empty(), cx).into_any_element());
        }
        let introduction: &str = match self.is_needed && remotes.is_empty() {
            true => {
                tr("There is nowhere to push to yet. Give here the address of a repository on a server.")
            }
            false => tr("Servers that this repository fetches from and pushes to."),
        };
        let has_rows: bool = !rows.is_empty();
        let rows = rows.into_iter().enumerate().map(|(index, row)| {
            div().when(index > 0, |line| line.border_t_1().border_color(rgb(BORDER))).child(row)
        });
        div()
            .flex()
            .flex_col()
            .pt(px(6.))
            .gap(px(14.))
            .occlude()
            .child(div().text_color(rgb(TEXT_DIM)).child(introduction))
            .when(has_rows, |dialog| {
                dialog.child(
                    div()
                        .id("remotes")
                        .track_scroll(&self.scroll)
                        .max_h(px(420.))
                        .overflow_y_scroll()
                        .rounded(CONTROL_RADIUS)
                        .bg(rgb(ISLAND))
                        .children(rows),
                )
            })
            // the form has its own buttons
            .when(form.is_none(), |dialog| {
                dialog.child(
                    div().flex().justify_end().child(
                        button("add-remote", tr("Add remote"))
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| this.open_form(Form::New, window, cx))),
                    ),
                )
            })
    }
}
