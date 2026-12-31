//! Logos of the sites that host repositories, in their own colors.

use super::layers::{Drawing, Layers, drawing};
use super::theme::TEXT;
use gpui::Pixels;
use mx_git_viewer::git::hosts::{Host, RequestWord};
use mx_git_viewer::language::tr;

const GITHUB: Drawing = drawing!("hosts", "github" TEXT);
const GITLAB: Drawing = drawing!("hosts", "gitlab-head" 0xe24329, "gitlab-cheeks" 0xfc6d26, "gitlab-chin" 0xfca326);
const BITBUCKET: Drawing = drawing!("hosts", "bitbucket-tile" 0x94c748, "bitbucket-sign" 0x101214);
const AZURE_DEVOPS: Drawing = drawing!("hosts", "azure-devops" 0x3c91e5);
const GITEA: Drawing = drawing!("hosts", "gitea-cup" 0x609926, "gitea-label" 0xffffff);
const FORGEJO: Drawing = drawing!("hosts", "forgejo-top" 0xff6600, "forgejo-bottom" 0xd40000);
const CODEBERG: Drawing = drawing!("hosts", "codeberg" 0x4793cc);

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
