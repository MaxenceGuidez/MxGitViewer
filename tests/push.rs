use mx_git_viewer::git::command;
use mx_git_viewer::git::push::{self, Destination, LocalTag, Outgoing};
use mx_git_viewer::git::refs::Refs;
use mx_git_viewer::git::sent_tags::{Asked, SentTags};
use std::path::{Path, PathBuf};

struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    /// Two servers, and a repository with a commit on the first one.
    fn new() -> Self {
        let fixture: Self = Self { root: tempfile::tempdir().unwrap() };
        for server in ["origin", "other"] {
            command::run(fixture.root.path(), &["init", "-q", "--bare", "-b", "main", server]).unwrap();
        }
        std::fs::create_dir(fixture.path()).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Zoé"],
            &["config", "user.email", "test@example.com"],
            &["config", "commit.gpgsign", "false"],
            &["config", "tag.gpgsign", "false"],
            &["remote", "add", "origin", "../origin"],
            &["remote", "add", "other", "../other"],
        ] {
            fixture.git(args);
        }
        fixture.commit("one");
        fixture.git(&["push", "-q", "--set-upstream", "origin", "main"]);
        fixture
    }

    fn path(&self) -> PathBuf {
        self.root.path().join("here")
    }

    fn git(&self, args: &[&str]) -> String {
        command::run(&self.path(), args).unwrap()
    }

    fn commit(&self, message: &str) {
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
    }

    fn places(&self, branch: &str) -> Vec<Destination> {
        let refs: Refs = Refs::read(&gix::open(self.path()).unwrap()).unwrap();
        push::destinations(&self.path(), &refs, branch)
    }

    fn outgoing(&self, branch: &str, place: &Destination) -> (Vec<String>, usize) {
        let Outgoing { commits, count, behind } = push::outgoing(&self.path(), branch, place).unwrap();
        assert_eq!(count, commits.len());
        (commits.into_iter().map(|commit| commit.subject).collect(), behind)
    }

    fn unsent_tags(&self, branch: &str, remote: &str) -> Vec<String> {
        let sent = push::tags_on(&self.path(), remote).unwrap();
        let tags: Vec<LocalTag> = push::tags_of(&self.path(), branch).unwrap();
        tags.into_iter().map(|tag| tag.name).filter(|name| !sent.contains(name)).collect()
    }

    fn server(&self, name: &str, args: &[&str]) -> String {
        command::run(&self.root.path().join(name), args).unwrap()
    }
}

fn place(remote: &str, branch: &str, is_new: bool, becomes_upstream: bool) -> Destination {
    Destination { remote: remote.into(), branch: branch.into(), is_new, becomes_upstream }
}

#[test]
fn a_push_sends_the_commits_and_only_the_tags_that_are_picked() {
    let fixture: Fixture = Fixture::new();
    let path: PathBuf = fixture.path();
    // these tags must not leave by themselves, whatever Git is told
    fixture.git(&["config", "push.followTags", "true"]);
    assert!(push::follows_tags(&path));
    fixture.commit("two");
    fixture.git(&["tag", "-a", "v1.9", "-m", "Été\n\nmore"]);
    fixture.commit("three | \"quotes\"");
    fixture.git(&["tag", "-a", "v1.10", "-m", "Ten"]);
    fixture.git(&["tag", "light"]);

    let places: Vec<Destination> = fixture.places("main");
    assert_eq!(places, [place("origin", "main", false, false), place("other", "main", true, false)]);
    assert_eq!(fixture.outgoing("main", &places[0]), (vec!["three | \"quotes\"".into(), "two".into()], 0));
    assert_eq!(fixture.outgoing("main", &places[1]).0.len(), 3);
    assert_eq!(fixture.unsent_tags("main", "origin"), ["v1.10", "v1.9", "light"]);
    let tags: Vec<LocalTag> = push::tags_of(&path, "main").unwrap();
    assert_eq!(tags[1].title.as_deref(), Some("Été"));
    assert_eq!(tags[2].title, None);

    push::send(&path, "origin", Some(("main", &places[0])), &["v1.9".into()]).unwrap();
    assert_eq!(fixture.server("origin", &["rev-parse", "main"]), fixture.git(&["rev-parse", "main"]));
    assert_eq!(fixture.server("origin", &["tag"]), "v1.9");
    assert_eq!(fixture.unsent_tags("main", "origin"), ["v1.10", "light"]);
    assert_eq!(fixture.outgoing("main", &places[0]), (Vec::new(), 0));

    // tags alone
    push::send(&path, "origin", None, &["v1.10".into(), "light".into()]).unwrap();
    assert!(fixture.unsent_tags("main", "origin").is_empty());
    assert_eq!(fixture.unsent_tags("main", "other").len(), 3);
}

#[test]
fn a_refused_branch_keeps_its_tags_here() {
    let fixture: Fixture = Fixture::new();
    let path: PathBuf = fixture.path();
    fixture.commit("theirs");
    fixture.git(&["push", "-q"]);
    fixture.git(&["reset", "-q", "--hard", "HEAD~1"]);
    fixture.commit("mine");
    fixture.git(&["tag", "v1"]);
    let places: Vec<Destination> = fixture.places("main");
    assert_eq!(fixture.outgoing("main", &places[0]), (vec!["mine".into()], 1));
    assert!(push::send(&path, "origin", Some(("main", &places[0])), &["v1".into()]).is_err());
    assert_eq!(fixture.server("origin", &["tag"]), "");
}

#[test]
fn a_branch_made_from_another_one_does_not_go_to_it() {
    let fixture: Fixture = Fixture::new();
    let path: PathBuf = fixture.path();
    fixture.git(&["checkout", "-q", "-b", "fix/a", "--track", "origin/main"]);
    fixture.commit("fix");
    let places: Vec<Destination> = fixture.places("fix/a");
    let expected: [Destination; 3] =
        [place("origin", "fix/a", true, true), place("origin", "main", false, false), place("other", "fix/a", true, false)];
    assert_eq!(places, expected);
    assert_eq!(fixture.outgoing("fix/a", &places[0]).0, ["fix"]);
    push::send(&path, "origin", Some(("fix/a", &places[0])), &[]).unwrap();
    assert_eq!(fixture.git(&["rev-parse", "--abbrev-ref", "@{upstream}"]), "origin/fix/a");
    assert_eq!(fixture.places("fix/a")[0], place("origin", "fix/a", false, false));

    // without any upstream, to the one that the user prefers
    fixture.git(&["branch", "--no-track", "lone"]);
    fixture.git(&["config", "branch.lone.pushRemote", "other"]);
    assert_eq!(fixture.places("lone"), [place("other", "lone", true, true), place("origin", "lone", true, true)]);
}

#[test]
fn a_server_that_is_gone_is_an_error() {
    let fixture: Fixture = Fixture::new();
    std::fs::remove_dir_all(fixture.root.path().join("other")).unwrap();
    let path: &Path = &fixture.path();
    assert!(push::tags_on(path, "other").is_err());
    fixture.git(&["remote", "remove", "origin"]);
    fixture.git(&["remote", "remove", "other"]);
    assert!(fixture.places("main").is_empty());
}

#[test]
fn tags_of_the_servers_are_told_apart() {
    let fixture: Fixture = Fixture::new();
    let git_dir: PathBuf = fixture.path().join(".git");
    fixture.git(&["tag", "sent"]);
    fixture.git(&["tag", "here"]);
    fixture.git(&["push", "-q", "other", "refs/tags/sent"]);

    let (mut sent, asked): (SentTags, Asked) = SentTags::default().ask(&fixture.path(), None).unwrap().unwrap();
    assert!(sent.contains("sent") && !sent.contains("here"));
    sent.write(&git_dir).unwrap();
    assert_eq!(SentTags::read(&git_dir), sent);
    assert!(sent.ask(&fixture.path(), Some(asked)).unwrap().is_none(), "nothing changed here");

    // a new tag is worth another question, and so is one that the user asks for
    fixture.git(&["tag", "new"]);
    assert!(sent.ask(&fixture.path(), Some(asked)).unwrap().is_some());
    sent.add("origin", &["new".to_owned()]);
    assert!(sent.contains("new"));
    let (sent, _): (SentTags, Asked) = sent.ask(&fixture.path(), None).unwrap().unwrap();
    assert!(!sent.contains("new"), "the server knows better");

    // a server that is gone keeps its tags, and one that is not followed anymore loses them
    std::fs::rename(fixture.root.path().join("other"), fixture.root.path().join("gone")).unwrap();
    let (sent, _): (SentTags, Asked) = sent.ask(&fixture.path(), None).unwrap().unwrap();
    assert!(sent.contains("sent"));
    fixture.git(&["remote", "remove", "other"]);
    let (sent, _): (SentTags, Asked) = sent.ask(&fixture.path(), None).unwrap().unwrap();
    assert!(!sent.contains("sent"));
}
