//! What the list of branches and the toolbar of the history both offer: the same names, drawings and tooltips.

use super::branches_panel::ask_new_branch;
use super::host_logos::{logo, requests_name};
use super::model::RepoModel;
use super::remotes_dialog::RemotesDialog;
use super::theme::{Color, rgb};
use super::tips::Hint;
use super::widgets::{drawn_button, icon, icon_button};
use gpui::{AnyElement, App, Div, Entity, IntoElement as _, Pixels, Stateful, StatefulInteractiveElement as _, Window, px};
use mx_git_viewer::git::hosts::HostedRepository;
use mx_git_viewer::git::refs::Refs;
use mx_git_viewer::language::tr;

const NEW: &str = "plus";
const REMOTES: &str = "server";

#[derive(Clone, Debug, PartialEq)]
pub enum BranchAction {
    New,
    Remotes,
    /// Page of the host with the pull requests.
    Requests(HostedRepository),
}

impl BranchAction {
    /// The simple interface leaves the servers out, `has_remotes` tells.
    pub fn all(refs: &Refs, has_remotes: bool) -> Vec<Self> {
        if !has_remotes { return vec![Self::New]; }
        [Self::New, Self::Remotes].into_iter().chain(refs.main_hosted().map(Self::Requests)).collect()
    }

    pub fn id(&self) -> &'static str {
        match self {
            Self::New => "new-branch",
            Self::Remotes => "remotes",
            Self::Requests(_) => "requests",
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::New => tr("New branch"),
            Self::Remotes => tr("Manage remotes"),
            Self::Requests(hosted) => requests_name(hosted.host),
        }
    }

    /// The name, what the action does, and the host when there is one.
    pub fn hint(&self) -> Hint {
        let hint: Hint = self.name().into();
        match self {
            Self::Requests(hosted) => hint.with_state(hosted.host.name()),
            Self::New | Self::Remotes => hint,
        }
    }

    pub fn draw(&self, size: Pixels, color: Color) -> AnyElement {
        match self {
            Self::New => icon(NEW, size, rgb(color)).into_any_element(),
            Self::Remotes => icon(REMOTES, size, rgb(color)).into_any_element(),
            Self::Requests(hosted) => logo(hosted.host, size).into_any_element(),
        }
    }

    pub fn button(self, model: Entity<RepoModel>) -> Stateful<Div> {
        let button: Stateful<Div> = match &self {
            Self::New => icon_button(self.id(), NEW, self.hint(), true),
            Self::Remotes => icon_button(self.id(), REMOTES, self.hint(), true),
            Self::Requests(hosted) => drawn_button(self.id(), logo(hosted.host, px(15.)), self.hint(), true),
        };
        button.on_click(move |_, window, cx| self.run(&model, window, cx))
    }

    pub fn run(&self, model: &Entity<RepoModel>, window: &mut Window, cx: &mut App) {
        match self {
            Self::New => ask_new_branch(model, "HEAD".into(), window, cx),
            Self::Remotes => RemotesDialog::open(model.clone(), false, window, cx),
            Self::Requests(hosted) => cx.open_url(&hosted.requests()),
        }
    }
}
