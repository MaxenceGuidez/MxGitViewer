use mx_git_viewer::git::command;
use mx_git_viewer::git::log::{LogLoader, Scope, Snapshot};
use mx_git_viewer::git::refs::{RefKind, Refs};
use mx_git_viewer::git::remotes::{self, Remote};
use std::path::Path;

fn refs(loader: &mut LogLoader) -> Refs {
    let mut last: Option<Snapshot> = None;
    loader.load(&Scope::default(), |snapshot| last = Some(snapshot)).unwrap();
    (*last.unwrap().refs).clone()
}

fn remote_branches(refs: &Refs) -> Vec<&str> {
    refs.of_kind(RefKind::Remote).map(|reference| reference.name.as_str()).collect()
}

/// The same loader sees every step: the configuration is read again when it changes.
#[test]
fn remotes_are_added_changed_and_removed() {
    let root: tempfile::TempDir = tempfile::tempdir().unwrap();
    let path: &Path = &root.path().join("here");
    std::fs::create_dir(path).unwrap();
    for server in ["first server.git", "second.git"] {
        command::run(root.path(), &["init", "-q", "--bare", "-b", "main", server]).unwrap();
    }
    let git = |args: &[&str]| command::run(path, args).unwrap();
    git(&["init", "-q", "-b", "main"]);
    git(&["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "-q", "--no-gpg-sign", "--allow-empty", "-m", "one"]);
    let mut loader: LogLoader = LogLoader::open(path).unwrap();
    assert!(refs(&mut loader).remotes.is_empty());

    let address: String = root.path().join("first server.git").to_string_lossy().into_owned();
    remotes::add(path, "origin", &address).unwrap();
    git(&["push", "-q", "--set-upstream", "origin", "main"]);
    let first: Refs = refs(&mut loader);
    let origin: Remote = Remote { name: "origin".into(), address, push_address: None };
    assert_eq!(first.remotes, std::slice::from_ref(&origin));
    assert_eq!(first.upstreams["main"], "origin/main");
    assert!(remotes::add(path, "origin", "elsewhere").is_err());

    let other: String = root.path().join("second.git").to_string_lossy().into_owned();
    remotes::change(path, &origin, "team/work", &other).unwrap();
    let second: Refs = refs(&mut loader);
    assert_eq!(second.remotes, [Remote { name: "team/work".into(), address: other, push_address: None }]);
    assert_eq!(second.upstreams["main"], "team/work/main");
    assert_eq!(remote_branches(&second), ["team/work/main"]);
    assert_eq!(second.split_remote("team/work/fix/a"), Some(("team/work", "fix/a")));
    assert_eq!(second.split_remote("gone/fix/a"), Some(("gone", "fix/a")));

    remotes::remove(path, "team/work").unwrap();
    let last: Refs = refs(&mut loader);
    assert!(last.remotes.is_empty() && last.upstreams.is_empty() && remote_branches(&last).is_empty());
}

#[test]
fn names_that_git_would_not_understand_are_refused() {
    for name in ["", "a b", "-x", "a..b", "a:b", "/a", "a/", "a.lock"] {
        assert!(remotes::check_name(name).is_err(), "{name:?}");
    }
    for name in ["origin", "team/work", "été-2"] {
        assert!(remotes::check_name(name).is_ok(), "{name:?}");
    }
}
