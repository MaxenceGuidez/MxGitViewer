//! Sites that host repositories: recognizes them from the address of a remote, and knows where their pages are.
//!
//! Everything about a host is here, but its logo, which `ui/host_logos.rs` draws. A new one is a variant of `Host`.

use super::refs::Refs;
use super::remotes::Remote;
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Host {
    GitHub,
    GitLab,
    Bitbucket,
    /// Same company, another application: people install it on their own servers, now under the name of Data Center.
    BitbucketServer,
    AzureDevOps,
    Gitea,
    Forgejo,
    Codeberg,
}

/// How a host names the question of adding a branch to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestWord {
    Pull,
    Merge,
}

/// A repository on the site of its host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostedRepository {
    pub host: Host,
    /// Page of the repository, without a slash at the end.
    pub page: String,
}

impl Host {
    /// Hosts that anyone can create a repository on.
    pub const PUBLIC: [Self; 6] =
        [Self::GitHub, Self::GitLab, Self::Bitbucket, Self::AzureDevOps, Self::Codeberg, Self::Gitea];

    pub fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
            Self::Bitbucket | Self::BitbucketServer => "Bitbucket",
            Self::AzureDevOps => "Azure DevOps",
            Self::Gitea => "Gitea",
            Self::Forgejo => "Forgejo",
            Self::Codeberg => "Codeberg",
        }
    }

    pub fn request_word(self) -> RequestWord {
        if self == Self::GitLab { RequestWord::Merge } else { RequestWord::Pull }
    }

    /// Page that creates a repository on the public site.
    pub fn new_repository(self) -> &'static str {
        match self {
            Self::GitHub => "https://github.com/new",
            Self::GitLab => "https://gitlab.com/projects/new#blank_project",
            Self::Bitbucket | Self::BitbucketServer => "https://bitbucket.org/repo/create",
            // its repositories belong to a project, which is chosen there
            Self::AzureDevOps => "https://dev.azure.com",
            Self::Gitea => "https://gitea.com/repo/create",
            Self::Forgejo | Self::Codeberg => "https://codeberg.org/repo/create",
        }
    }

    /// Who answers at an address, even before the end of it is typed.
    pub fn of(address: &str) -> Option<Self> {
        let address: String = completed(address);
        // the domain can be all there is yet
        let whole: String = format!("{address}/");
        let read: Address<'_> = Address::read(&address).or_else(|| Address::read(&whole))?;
        Self::at(&read.domain.to_ascii_lowercase())
    }

    /// Finds who answers at a domain in lowercase. The ones that companies install keep the name of the application.
    fn at(domain: &str) -> Option<Self> {
        const SITES: [(&str, Host); 7] = [
            ("github.com", Host::GitHub),
            ("gitlab.com", Host::GitLab),
            ("bitbucket.org", Host::Bitbucket),
            ("dev.azure.com", Host::AzureDevOps),
            ("visualstudio.com", Host::AzureDevOps),
            ("codeberg.org", Host::Codeberg),
            ("gitea.com", Host::Gitea),
        ];
        const NAMES: [(&str, Host); 5] = [
            ("github", Host::GitHub),
            ("gitlab", Host::GitLab),
            ("bitbucket", Host::BitbucketServer),
            ("gitea", Host::Gitea),
            ("forgejo", Host::Forgejo),
        ];
        let is_in = |site: &str| domain.strip_suffix(site).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'));
        let site: Option<Self> = SITES.into_iter().find(|(site, _)| is_in(site)).map(|(_, host)| host);
        site.or_else(|| {
            let mut labels = domain.split('.');
            labels.find_map(|label| NAMES.into_iter().find(|(name, _)| label.starts_with(name)).map(|(_, host)| host))
        })
    }

    /// Domain of the pages, when the one of the commands is another one.
    fn site(self, domain: &str) -> Option<&'static str> {
        // "github.com-work" and the like are names that people give in the configuration of SSH
        let is_alias: bool = !domain.contains('.') || domain.split('.').any(|label| label.starts_with("com-"));
        match self {
            Self::GitHub if is_alias || domain == "ssh.github.com" => Some("github.com"),
            Self::GitLab if is_alias || domain == "altssh.gitlab.com" => Some("gitlab.com"),
            Self::BitbucketServer if is_alias => Some("bitbucket.org"),
            Self::Bitbucket => Some("bitbucket.org"),
            Self::AzureDevOps => Some("dev.azure.com"),
            _ => None,
        }
    }
}

/// Address to give to Git. It takes "github.com/owner/shop" for a folder, whereas browsers show addresses that way.
pub fn completed(address: &str) -> String {
    let address: &str = address.trim();
    let domain: &str = address.split('/').next().unwrap_or_default();
    let is_domain: bool = domain.contains('.')
        && !domain.starts_with('.')
        && domain.chars().all(|letter| letter.is_ascii_alphanumeric() || matches!(letter, '.' | '-'));
    let is_known: bool = is_domain && Host::at(&domain.to_ascii_lowercase()).is_some();
    if is_known { format!("https://{address}") } else { address.to_owned() }
}

/// Parts of the address of a remote.
struct Address<'a> {
    /// `None` for the commands of SSH, whose port is not the one of the pages.
    scheme: Option<&'a str>,
    domain: &'a str,
    port: Option<&'a str>,
    path: &'a str,
}

impl<'a> Address<'a> {
    fn read(address: &'a str) -> Option<Self> {
        let (scheme, rest): (Option<&str>, &str) = match address.split_once("://") {
            Some((scheme @ ("http" | "https"), rest)) => (Some(scheme), rest),
            Some(("ssh" | "git" | "git+ssh", rest)) => (None, rest),
            Some(_) => return None,
            // "git@host:path". A single letter is a drive of Windows
            None => {
                let (server, path): (&str, &str) = address.split_once(':')?;
                if server.len() < 2 || server.contains(['/', '\\']) { return None; }
                let domain: &str = server.rsplit('@').next()?;
                return Some(Self { scheme: None, domain, port: None, path: path.trim_start_matches('/') });
            }
        };
        let (server, path): (&str, &str) = rest.split_once('/')?;
        // names and passwords never go to the browser
        let server: &str = server.rsplit('@').next()?;
        let (domain, port): (&str, Option<&str>) = match server.split_once(':') {
            Some((domain, port)) => (domain, scheme.and(Some(port))),
            None => (server, None),
        };
        Some(Self { scheme, domain, port, path })
    }
}

impl HostedRepository {
    /// `None` for a host that is not known, or for something else than a repository of its own.
    pub fn of(address: &str) -> Option<Self> {
        let Address { scheme, domain, port, path } = Address::read(address.trim())?;
        let domain: String = domain.to_ascii_lowercase();
        let host: Host = Host::at(&domain)?;
        let path: &str = path.trim_matches('/');
        let path: &str = path.strip_suffix(".git").unwrap_or(path);
        let site: Option<&str> = host.site(&domain);
        // a public site answers to the name that people gave it
        let host: Host = if site == Some("bitbucket.org") { Host::Bitbucket } else { host };
        let path: String = match host {
            Host::AzureDevOps => azure_path(&domain, path)?,
            Host::BitbucketServer => bitbucket_server_path(path)?,
            _ if path.split('/').filter(|part| !part.is_empty()).count() < 2 => return None,
            _ => path.to_owned(),
        };
        let mut page: String = format!("{}://{}", if site.is_none() { scheme.unwrap_or("https") } else { "https" }, site.unwrap_or(&domain));
        if let Some(port) = port.filter(|_| site.is_none()) {
            let _ = write!(page, ":{port}");
        }
        let _ = write!(page, "/{path}");
        Some(Self { host, page })
    }

    /// Page that asks to add a branch, which has to be on the server, to the main one.
    pub fn new_request(&self, branch: &str) -> String {
        let (page, branch): (&str, String) = (&self.page, encoded(branch));
        match self.host {
            // from a copy of a repository, it leads to the original one
            Host::GitHub => format!("{page}/pull/new/{branch}"),
            Host::GitLab => format!("{page}/-/merge_requests/new?merge_request%5Bsource_branch%5D={branch}"),
            Host::Bitbucket => format!("{page}/pull-requests/new?source={branch}"),
            Host::BitbucketServer => format!("{page}/pull-requests?create&sourceBranch=refs/heads/{branch}"),
            Host::AzureDevOps => format!("{page}/pullrequestcreate?sourceRef={branch}"),
            Host::Gitea | Host::Forgejo | Host::Codeberg => format!("{page}/compare/{branch}"),
        }
    }

    /// Page with the ones that are open.
    pub fn requests(&self) -> String {
        let end: &str = match self.host {
            Host::GitHub | Host::Gitea | Host::Forgejo | Host::Codeberg => "pulls",
            Host::GitLab => "-/merge_requests",
            Host::Bitbucket | Host::BitbucketServer => "pull-requests",
            Host::AzureDevOps => "pullrequests",
        };
        format!("{}/{end}", self.page)
    }
}

impl Refs {
    /// Where the repository of a remote is.
    pub fn hosted(&self, remote: &str) -> Option<HostedRepository> {
        HostedRepository::of(&self.remotes.iter().find(|known| known.name == remote)?.address)
    }

    /// The repository that gets the requests: the original one of a copy, or the one that the current branch goes to.
    pub fn main_hosted(&self) -> Option<HostedRepository> {
        let followed: Option<&str> =
            self.current_branch().and_then(|branch| self.split_remote(self.upstreams.get(branch)?)).map(|(remote, _)| remote);
        let others = self.remotes.iter().map(|remote: &Remote| remote.name.as_str());
        // the name that everybody gives to the original one
        ["upstream"].into_iter().chain(followed).chain(others).find_map(|remote| self.hosted(remote))
    }
}

/// `organization/project/_git/repository`, from any of the forms that the site gave over the years.
fn azure_path(domain: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty() && *part != "DefaultCollection").collect();
    if let ["v3", organization, project, repository] = parts[..] {
        return Some(format!("{organization}/{project}/_git/{repository}"));
    }
    // "organization.visualstudio.com/project/_git/repository"
    if let Some(organization) = domain.strip_suffix(".visualstudio.com") {
        parts.insert(0, organization);
    }
    match parts[..] {
        [organization, project, "_git", repository] => Some(format!("{organization}/{project}/_git/{repository}")),
        // a repository named after its project
        [organization, "_git", repository] => Some(format!("{organization}/{repository}/_git/{repository}")),
        _ => None,
    }
}

/// `projects/KEY/repos/repository`, from the path that Git uses, which can come after the one of the application.
fn bitbucket_server_path(path: &str) -> Option<String> {
    let (start, path): (&str, &str) = match path.split_once("scm/") {
        Some((start, rest)) => (start, rest),
        None => ("", path),
    };
    let (project, repository): (&str, &str) = path.split_once('/')?;
    if project.is_empty() || repository.is_empty() || repository.contains('/') { return None; }
    Some(match project.strip_prefix('~') {
        Some(user) => format!("{start}users/{user}/repos/{repository}"),
        None => format!("{start}projects/{project}/repos/{repository}"),
    })
}

/// Name of a branch in an address. Slashes stay, every host expects them.
fn encoded(branch: &str) -> String {
    let mut text: String = String::with_capacity(branch.len());
    for byte in branch.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => text.push(char::from(byte)),
            _ => {
                let _ = write!(text, "%{byte:02X}");
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(address: &str) -> Option<(Host, String)> {
        HostedRepository::of(address).map(|repository| (repository.host, repository.page))
    }

    #[test]
    fn hosts_are_recognized_from_every_form_of_their_addresses() {
        for (address, host, expected) in [
            ("https://github.com/owner/shop.git", Host::GitHub, "https://github.com/owner/shop"),
            ("https://github.com/owner/shop/", Host::GitHub, "https://github.com/owner/shop"),
            ("git@github.com:owner/shop.git", Host::GitHub, "https://github.com/owner/shop"),
            ("ssh://git@ssh.github.com:443/owner/shop.git", Host::GitHub, "https://github.com/owner/shop"),
            ("git@github.com-work:owner/shop.git", Host::GitHub, "https://github.com/owner/shop"),
            ("git@github-work:owner/shop.git", Host::GitHub, "https://github.com/owner/shop"),
            ("https://github.example.com/owner/shop", Host::GitHub, "https://github.example.com/owner/shop"),
            ("https://gitlab.com/group/team/shop.git", Host::GitLab, "https://gitlab.com/group/team/shop"),
            ("ssh://git@gitlab.example.com:2222/team/shop.git", Host::GitLab, "https://gitlab.example.com/team/shop"),
            ("http://gitlab.local:8080/team/shop.git", Host::GitLab, "http://gitlab.local:8080/team/shop"),
            ("https://ann@bitbucket.org/team/shop.git", Host::Bitbucket, "https://bitbucket.org/team/shop"),
            ("git@altssh.bitbucket.org:team/shop.git", Host::Bitbucket, "https://bitbucket.org/team/shop"),
            ("https://bitbucket.example.com/scm/web/shop.git", Host::BitbucketServer, "https://bitbucket.example.com/projects/web/repos/shop"),
            ("ssh://git@bitbucket.example.com:7999/~ann/shop.git", Host::BitbucketServer, "https://bitbucket.example.com/users/ann/repos/shop"),
            ("https://team@dev.azure.com/team/web/_git/shop", Host::AzureDevOps, "https://dev.azure.com/team/web/_git/shop"),
            ("git@ssh.dev.azure.com:v3/team/web/shop", Host::AzureDevOps, "https://dev.azure.com/team/web/_git/shop"),
            ("https://team.visualstudio.com/DefaultCollection/web/_git/shop", Host::AzureDevOps, "https://dev.azure.com/team/web/_git/shop"),
            ("https://dev.azure.com/team/_git/shop", Host::AzureDevOps, "https://dev.azure.com/team/shop/_git/shop"),
            ("https://codeberg.org/owner/shop.git", Host::Codeberg, "https://codeberg.org/owner/shop"),
            ("https://gitea.example.com:3000/owner/shop.git", Host::Gitea, "https://gitea.example.com:3000/owner/shop"),
            ("git@forgejo.example.com:owner/shop.git", Host::Forgejo, "https://forgejo.example.com/owner/shop"),
        ] {
            assert_eq!(page(address), Some((host, expected.to_owned())), "{address}");
        }
    }

    #[test]
    fn hosts_are_recognized_while_their_address_is_typed() {
        assert_eq!(Host::of(" https://GitHub.com/"), Some(Host::GitHub));
        assert_eq!(Host::of("git@gitlab.com:"), Some(Host::GitLab));
        assert_eq!(Host::of("https://dev.azure.com/shop"), Some(Host::AzureDevOps));
        for address in ["github.com", "https://github.com", "GitHub.com/owner", "www.github.com/owner/shop"] {
            assert_eq!(Host::of(address), Some(Host::GitHub), "{address}");
        }
        let others: [&str; 11] = [
            "", "https://", "https://git", "https://example.com/", "example.com/a", "C:/github/shop", "github", "github/shop",
            "../github.com/shop", "./github.com", "github.com\\shop",
        ];
        for address in others {
            assert_eq!(Host::of(address), None, "{address}");
        }
    }

    #[test]
    fn addresses_of_browsers_become_the_ones_of_git() {
        assert_eq!(completed(" github.com/owner/shop "), "https://github.com/owner/shop");
        assert_eq!(completed("gitlab.example.com/owner/shop"), "https://gitlab.example.com/owner/shop");
        for address in ["https://github.com/a/b", "git@github.com:a/b", "github.com:a/b", "example.com/a", "../github.com/a", "D:\\shop.git"] {
            assert_eq!(completed(address), address);
        }
    }

    #[test]
    fn other_addresses_are_left_alone() {
        for address in [
            "https://example.com/owner/shop.git", "C:\\shop", "C:/github/shop", "../github/shop", "file:///github.com/a/b",
            "https://notgithub.com/owner/shop", "https://github.com/owner", "https://github.com", "",
        ] {
            assert_eq!(page(address), None, "{address}");
        }
    }

    #[test]
    fn passwords_never_reach_the_browser() {
        let found = HostedRepository::of("https://ann:se@cret@github.com/owner/shop.git").unwrap();
        assert_eq!(found.new_request("a b/ü#1"), "https://github.com/owner/shop/pull/new/a%20b/%C3%BC%231");
    }
}
