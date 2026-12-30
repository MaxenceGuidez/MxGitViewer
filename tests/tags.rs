use mx_git_viewer::git::command;
use mx_git_viewer::git::refs::{RefKind, Reference, Refs};
use mx_git_viewer::git::tags::{self, Annotation};
use std::path::Path;

#[test]
fn a_tag_keeps_its_message_and_its_author() {
    let folder: tempfile::TempDir = tempfile::tempdir().unwrap();
    let path: &Path = folder.path();
    let git = |args: &[&str]| command::run(path, args).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "Zoé Test"],
        &["config", "user.email", "test@example.com"],
        &["config", "commit.gpgsign", "false"],
        &["config", "tag.gpgsign", "false"],
        &["commit", "-q", "--allow-empty", "-m", "one"],
    ] {
        git(args);
    }
    let commit: String = git(&["rev-parse", "HEAD"]);
    let message: &str = "Été 1.0\n\n# not a comment\n- \"quotes\" and -dashes";
    tags::create(path, "v1.0", message, &commit).unwrap();
    tags::create(path, "light", "", &commit).unwrap();
    // found again once git keeps them all in one file
    for is_packed in [false, true] {
        if is_packed {
            git(&["pack-refs", "--all"]);
        }
        let repo: gix::Repository = gix::open(path).unwrap();
        let refs: Refs = Refs::read(&repo).unwrap();
        let tag = |name: &str| -> &Reference { refs.find(RefKind::Tag, name).unwrap() };
        assert_eq!([tag("v1.0"), tag("light")].map(|tag| tag.target.to_string()), [commit.clone(), commit.clone()]);
        assert_eq!(tag("light").annotation, None);
        let read: Annotation = tags::read(&repo, "v1.0", tag("v1.0").annotation.unwrap()).unwrap();
        assert_eq!((read.tag.as_str(), read.message.as_str()), ("v1.0", message));
        assert_eq!(read.tagger.unwrap().name, "Zoé Test");
    }
    assert!(tags::create(path, "v1.0", "again", &commit).is_err());
    assert!(tags::create(path, "a b", "", &commit).is_err());
}
