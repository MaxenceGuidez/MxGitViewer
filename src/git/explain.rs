//! Recognizes what Git answers when it fails, to tell it in plain words along with the way out.

/// What went wrong, as far as the answer of Git tells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Nobody told Git the name and the e-mail to write in the commits.
    Identity,
    GitMissing,
    /// The folder belongs to another user of Windows.
    Owner(String),
    /// Others pushed first.
    Behind,
    /// A force push found something else than what the user saw.
    Moved,
    /// The server of a submodule does not have the commit that this repository follows.
    Submodule(String),
    Protected,
    TooLarge,
    SignIn,
    SshKey,
    UnknownServer,
    NotFound,
    Offline,
    /// Files with changes that the command would overwrite, when Git names them.
    LocalChanges(Vec<String>),
    /// Same, for files that are in no commit.
    NewFiles(Vec<String>),
    Conflicts,
    Unrelated,
    /// The branch has none on the server to pull from.
    NoUpstream,
    Locked,
    FileInUse,
    PathTooLong,
    DiskFull,
    /// Another worktree has the branch, in this folder.
    OtherWorktree(String),
    /// A worktree that would lose what is not committed in it.
    DirtyWorktree,
    /// A patch made from other versions of the files.
    Patch,
}

/// What the user can do about it with one click.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Remedy {
    Pull,
    Push,
    Fetch,
    Resolve,
    ShowChanges,
    /// Gives a name and an e-mail.
    Introduce,
    InstallGit,
    /// Lets Git use a folder of another user.
    TrustOwner(String),
    ManageRemotes,
    OpenSubmodule(String),
    OpenWorktree(String),
}

impl Problem {
    pub fn of(error: &str) -> Option<Self> {
        let text: String = error.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|words| text.contains(words));
        // the most precise answers first: many of them end with the same words
        Some(match () {
            () if has(&["cannot start git"]) => Self::GitMissing,
            () if has(&["please tell me who you are", "identity unknown", "empty ident name"]) => Self::Identity,
            () if has(&["detected dubious ownership"]) => Self::Owner(quoted(error)?),
            () if has(&["index.lock': file exists", "another git process seems to be running"]) => Self::Locked,
            () if has(&["exceeds github's file size limit", "gh001", "larger than the maximum allowed"]) => Self::TooLarge,
            () if has(&["is already used by worktree at", "is already checked out at"]) => Self::OtherWorktree(last_quoted(error)?),
            () if has(&["contains modified or untracked files, use --force"]) => Self::DirtyWorktree,
            () if has(&["patch failed", "patch does not apply", "already exists in working directory"]) => Self::Patch,
            () if has(&["protected branch", "gh006", "gh013"]) => Self::Protected,
            () if has(&["not be found on any remote"]) => Self::Submodule(indented(error)?),
            () if has(&["(stale info)"]) => Self::Moved,
            () if has(&["(fetch first)", "(non-fast-forward)"]) => Self::Behind,
            () if has(&["untracked working tree files would be"]) => Self::NewFiles(listed(error)),
            () if has(&["would be overwritten by", "you have unstaged changes", "index contains uncommitted changes"]) => {
                Self::LocalChanges(listed(error))
            }
            () if has(&["automatic merge failed", "conflict ("]) => Self::Conflicts,
            () if has(&["refusing to merge unrelated histories"]) => Self::Unrelated,
            () if has(&["no tracking information for the current branch"]) => Self::NoUpstream,
            () if has(&["permission denied (publickey"]) => Self::SshKey,
            () if has(&["host key verification failed"]) => Self::UnknownServer,
            () if has(&[
                "repository not found", "returned error: 404", "does not appear to be a git repository",
                "the project you were looking for could not be found",
            ]) => Self::NotFound,
            () if has(&[
                "authentication failed", "could not read username", "could not read password", "invalid username or",
                "access denied", "returned error: 401", "returned error: 403", "user cancelled",
            ]) => Self::SignIn,
            () if text.contains("permission to ") && text.contains(" denied to ") => Self::SignIn,
            () if has(&[
                "could not resolve host", "failed to connect to", "couldn't connect to server", "connection timed out",
                "operation timed out", "connection was reset", "network is unreachable", "connection refused",
            ]) => Self::Offline,
            () if has(&["filename too long"]) => Self::PathTooLong,
            () if has(&["no space left on device"]) => Self::DiskFull,
            () if has(&["unable to unlink", "unlink of file"]) => Self::FileInUse,
            () => return None,
        })
    }

    pub fn title(&self) -> &'static str {
        match self {
            Self::Identity => "Git does not know who you are",
            Self::GitMissing => "Git is not installed",
            Self::Owner(_) => "This folder belongs to another user",
            Self::Behind => "Somebody pushed before you",
            Self::Moved => "The branch changed on the server",
            Self::Submodule(_) => "A submodule has to be pushed first",
            Self::Protected => "This branch is protected on the server",
            Self::TooLarge => "A file is too large for the server",
            Self::SignIn => "The server refuses your account",
            Self::SshKey => "The server does not know your SSH key",
            Self::UnknownServer => "SSH does not know this server",
            Self::NotFound => "The server does not have this repository",
            Self::Offline => "The server cannot be reached",
            Self::LocalChanges(_) => "Your changes are in the way",
            Self::NewFiles(_) => "Your new files are in the way",
            Self::Conflicts => "Both sides changed the same lines",
            Self::Unrelated => "These two histories have nothing in common",
            Self::NoUpstream => "This branch is not on the server yet",
            Self::Locked => "Another program is using this repository",
            Self::FileInUse => "A file is open in another application",
            Self::PathTooLong => "The path of a file is too long for Windows",
            Self::DiskFull => "The disk is full",
            Self::OtherWorktree(_) => "Another worktree already has this branch",
            Self::DirtyWorktree => "This worktree has changes that are not committed",
            Self::Patch => "The patch does not fit your files",
        }
    }

    pub fn advice(&self) -> &'static str {
        match self {
            Self::Identity => "Your name and your e-mail are written in every commit, to tell who made it.",
            Self::GitMissing => "MxGitViewer needs it for everything it does with your repositories. It is free.",
            Self::Owner(_) => "Git refuses to work in it until you say that it is safe.",
            Self::Behind => "Pull to bring this work here, then push again. Nothing of yours is lost.",
            Self::Moved => "Nothing was overwritten. Fetch, look at what is new, then try again.",
            Self::Submodule(_) => "Others would not find the commit that this repository follows. Open it, and push it.",
            Self::Protected => "Push your commits to a new branch, then ask for a merge on the website of the server.",
            Self::TooLarge => "GitHub takes files up to 100 MB. Take it out of the commit, or follow it with Git LFS.",
            Self::SignIn => "Try again to sign in, and check that your account is allowed to do this in the repository.",
            Self::SshKey => "Add your public key to your account on the server, or use the HTTPS address of the repository.",
            Self::UnknownServer => "Connect to it once from a terminal, or use the HTTPS address of the repository.",
            Self::NotFound => "The address may be wrong, or your account may not have access to it.",
            Self::Offline => "Check your connection to the Internet, then try again.",
            Self::LocalChanges(_) => "Commit or stash them first, then try again.",
            Self::NewFiles(_) => "The other version has files with the same names. Move or commit yours first, then try again.",
            Self::Conflicts => "Pick what to keep in each file, then continue.",
            Self::Unrelated => "Clone the repository of the server in another folder, then copy your files into it.",
            Self::NoUpstream => "Push it first. Others can then add to it, and you can pull.",
            Self::Locked => "Wait until it is done, then try again. It can be a terminal or your IDE.",
            Self::FileInUse => "Close it there, then try again.",
            Self::PathTooLong => "Move the repository to a folder with a shorter path.",
            Self::DiskFull => "Make some room, then try again.",
            Self::OtherWorktree(_) => "A branch can only be in one folder at a time. Open that one, or create another branch.",
            Self::DirtyWorktree => "Open it, commit them or roll them back, then try again. Nothing was deleted.",
            Self::Patch => "It was made from another version of them. Nothing changed.",
        }
    }

    pub fn files(&self) -> &[String] {
        match self {
            Self::LocalChanges(files) | Self::NewFiles(files) => files,
            _ => &[],
        }
    }

    pub fn remedy(&self) -> Option<Remedy> {
        Some(match self {
            Self::Identity => Remedy::Introduce,
            Self::GitMissing => Remedy::InstallGit,
            Self::Owner(folder) => Remedy::TrustOwner(folder.clone()),
            Self::Behind => Remedy::Pull,
            Self::Moved => Remedy::Fetch,
            Self::Submodule(path) => Remedy::OpenSubmodule(path.clone()),
            Self::OtherWorktree(folder) => Remedy::OpenWorktree(folder.clone()),
            Self::NoUpstream => Remedy::Push,
            Self::Conflicts => Remedy::Resolve,
            Self::LocalChanges(_) | Self::NewFiles(_) | Self::TooLarge => Remedy::ShowChanges,
            Self::SshKey | Self::UnknownServer | Self::NotFound => Remedy::ManageRemotes,
            _ => return None,
        })
    }
}

/// First text between quotes.
fn quoted(error: &str) -> Option<String> {
    let (_, rest) = error.split_once('\'')?;
    Some(rest.split_once('\'')?.0.to_owned())
}

fn last_quoted(error: &str) -> Option<String> {
    let mut parts = error.trim_end().rsplit('\'');
    parts.next()?;
    parts.next().map(str::to_owned)
}

/// First line of a list that Git indents.
fn indented(error: &str) -> Option<String> {
    error.lines().find_map(|line| line.strip_prefix("  ")).map(|line| line.trim().to_owned())
}

/// Files that Git lists, each one after a tab.
fn listed(error: &str) -> Vec<String> {
    error.lines().filter_map(|line| line.strip_prefix('\t')).map(|file| file.trim().to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_of_git_are_recognized() {
        let cases: [(&str, Problem); 25] = [
            ("git commit failed\nAuthor identity unknown\n\n*** Please tell me who you are.", Problem::Identity),
            ("Cannot start git. Is it installed and in PATH?: program not found", Problem::GitMissing),
            (
                "fatal: detected dubious ownership in repository at 'D:/Shared/a'\n'D:/Shared/a' is owned by:",
                Problem::Owner("D:/Shared/a".into()),
            ),
            (" ! [rejected]        main -> main (fetch first)\nerror: failed to push some refs to 'x'", Problem::Behind),
            (" ! [rejected]        main -> main (non-fast-forward)", Problem::Behind),
            (" ! [rejected]        main -> main (stale info)", Problem::Moved),
            (
                "The following submodule paths contain changes that can\nnot be found on any remote:\n  vendor/lib\n\nPlease try",
                Problem::Submodule("vendor/lib".into()),
            ),
            ("remote: error: GH006: Protected branch update failed for refs/heads/main.", Problem::Protected),
            ("remote: error: File a.psd is 142.00 MB; this exceeds GitHub's file size limit of 100.00 MB", Problem::TooLarge),
            ("remote: Invalid username or token.\nfatal: Authentication failed for 'https://x/'", Problem::SignIn),
            ("remote: Permission to a/b.git denied to c.\nfatal: unable to access 'x': The requested URL returned error: 403", Problem::SignIn),
            ("git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.", Problem::SshKey),
            ("Host key verification failed.\nfatal: Could not read from remote repository.", Problem::UnknownServer),
            ("remote: Repository not found.\nfatal: repository 'https://x/' not found", Problem::NotFound),
            ("fatal: unable to access 'https://x/': Could not resolve host: x", Problem::Offline),
            (
                "error: Your local changes to the following files would be overwritten by merge:\n\ta b.txt\n\tc.txt\nPlease commit",
                Problem::LocalChanges(vec!["a b.txt".into(), "c.txt".into()]),
            ),
            ("error: cannot pull with rebase: You have unstaged changes.", Problem::LocalChanges(Vec::new())),
            (
                "error: The following untracked working tree files would be overwritten by checkout:\n\ta.txt\nPlease move",
                Problem::NewFiles(vec!["a.txt".into()]),
            ),
            ("CONFLICT (content): Merge conflict in a.txt\nAutomatic merge failed; fix conflicts", Problem::Conflicts),
            ("fatal: refusing to merge unrelated histories", Problem::Unrelated),
            ("There is no tracking information for the current branch.", Problem::NoUpstream),
            ("fatal: Unable to create 'D:/a/.git/index.lock': File exists.", Problem::Locked),
            ("fatal: 'topic' is already used by worktree at 'D:/a b/shop-topic'", Problem::OtherWorktree("D:/a b/shop-topic".into())),
            ("fatal: 'D:/a' contains modified or untracked files, use --force to delete it", Problem::DirtyWorktree),
            ("error: patch failed: a.txt:1\nerror: a.txt: patch does not apply", Problem::Patch),
        ];
        for (error, problem) in cases {
            assert_eq!(Problem::of(error), Some(problem), "{error}");
        }
        assert_eq!(Problem::of("fatal: something nobody has ever seen"), None);
    }
}
