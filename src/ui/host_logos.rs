//! Logos of the sites that host repositories, in their own colors.

use super::layers::{Drawing, Layers, brand, drawing};
use super::theme::{TEXT, TEXT_DIM, rgb};
use super::widgets::{field, icon};
use gpui::{AnyElement, App, Entity, IntoElement as _, Pixels, px};
use gpui_component::input::{Input, InputState};
use mx_git_viewer::git::hosts::{Host, RequestWord};
use mx_git_viewer::language::tr;

const GITHUB: Drawing = drawing!("hosts", "github" TEXT);
const GITLAB: Drawing = drawing!("hosts", "gitlab-head" brand(0xe24329), "gitlab-cheeks" brand(0xfc6d26), "gitlab-chin" brand(0xfca326));
const BITBUCKET: Drawing = drawing!("hosts", "bitbucket-tile" brand(0x94c748), "bitbucket-sign" brand(0x101214));
const AZURE_DEVOPS: Drawing = drawing!("hosts", "azure-devops" brand(0x3c91e5));
const GITEA: Drawing = drawing!("hosts", "gitea-cup" brand(0x609926), "gitea-label" brand(0xffffff));
const FORGEJO: Drawing = drawing!("hosts", "forgejo-top" brand(0xff6600), "forgejo-bottom" brand(0xd40000));
const CODEBERG: Drawing = drawing!("hosts", "codeberg" brand(0x4793cc));

/// Name that a host gives to the requests to add a branch to another.
pub fn requests_name(host: Host) -> &'static str {
    match host.request_word() {
        RequestWord::Pull => tr("Pull requests"),
        RequestWord::Merge => tr("Merge requests"),
    }
}

pub fn new_request_name(host: Host) -> &'static str {
    match host.request_word() {
        RequestWord::Pull => tr("New pull request"),
        RequestWord::Merge => tr("New merge request"),
    }
}

/// Field for the address of a repository, with the logo of its host as soon as it is known.
pub fn address_field(address: &Entity<InputState>, cx: &App) -> Input {
    let shown: AnyElement = match Host::of(&address.read(cx).value()) {
        Some(host) => logo(host, px(14.)).into_any_element(),
        None => icon("server", px(14.), rgb(TEXT_DIM)).into_any_element(),
    };
    field(address).prefix(shown)
}

pub fn logo(host: Host, size: impl Into<Pixels>) -> Layers {
    let drawing: Drawing = match host {
        Host::GitHub => GITHUB,
        Host::GitLab => GITLAB,
        Host::Bitbucket | Host::BitbucketServer => BITBUCKET,
        Host::AzureDevOps => AZURE_DEVOPS,
        Host::Gitea => GITEA,
        Host::Forgejo => FORGEJO,
        Host::Codeberg => CODEBERG,
    };
    Layers { drawing, size: size.into() }
}
