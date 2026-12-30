use super::remotes::{self, ORIGIN, Remote};
use anyhow::Result;
use gix::ObjectId;
use rustc_hash::FxHashMap;
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RefKind {
    Local,
    Remote,
    Tag,
    Stash,
}

#[derive(Clone, Debug)]
pub struct Reference {
    pub kind: RefKind,
    /// Short name: `main`, `origin/main`, `v1.0`.
    pub name: String,
    pub target: ObjectId,
    /// The tag itself, when it has a message.
    pub annotation: Option<ObjectId>,
}

#[derive(Clone, Debug, Default)]
pub enum Head {
    /// Not read yet.
    #[default]
    Unknown,
    /// Without any commit, the branch does not exist yet.
    Branch(String),
    Detached(ObjectId),
}

#[derive(Clone, Debug, Default)]
pub struct Refs {
    pub all: Vec<Reference>,
    pub head: Head,
    /// Local branch name to upstream short name.
    pub upstreams: FxHashMap<String, String>,
    /// The one that new branches and tags are pushed to first.
    pub remotes: Vec<Remote>,
}

impl Refs {
    pub fn read(repo: &gix::Repository) -> Result<Self> {
        let mut all: Vec<Reference> = Vec::new();
        for reference in repo.references()?.all()? {
            let Ok(mut reference) = reference else { continue };
            let full_name: String = reference.name().as_bstr().to_string();
            let (kind, name) = if let Some(name) = full_name.strip_prefix("refs/heads/") {
                (RefKind::Local, name)
            } else if let Some(name) = full_name.strip_prefix("refs/remotes/") {
                (RefKind::Remote, name)
            } else if let Some(name) = full_name.strip_prefix("refs/tags/") {
                (RefKind::Tag, name)
            } else if full_name == "refs/stash" {
                (RefKind::Stash, "stash")
            } else {
                continue;
            };
            if kind == RefKind::Remote && name.ends_with("/HEAD") { continue; }
            let name: String = name.to_owned();
            let direct: Option<ObjectId> = reference.target().try_id().map(ToOwned::to_owned);
            let Ok(target) = reference.peel_to_id() else { continue };
            let target: ObjectId = target.detach();
            let annotation: Option<ObjectId> = direct.filter(|direct| kind == RefKind::Tag && *direct != target);
            all.push(Reference { kind, name, target, annotation });
        }
        all.sort_by(|left, right| {
            left.kind.cmp(&right.kind).then_with(|| match left.kind {
                RefKind::Tag => compare_tags(&left.name, &right.name),
                _ => left.name.cmp(&right.name),
            })
        });

        let head: gix::Head<'_> = repo.head()?;
        let head: Head = match (head.is_detached(), head.id(), head.referent_name()) {
            (true, Some(id), _) => Head::Detached(id.detach()),
            (_, _, Some(name)) => Head::Branch(name.shorten().to_string()),
            _ => Head::Unknown,
        };

        let mut upstreams: FxHashMap<String, String> = FxHashMap::default();
        let config = repo.config_snapshot();
        if let Some(sections) = config.plumbing().sections_by_name("branch") {
            for section in sections {
                let Some(branch) = section.header().subsection_name() else { continue };
                let (Some(remote), Some(merge)) = (section.value("remote"), section.value("merge")) else { continue };
                let merge: String = merge.to_string();
                let short: &str = merge.strip_prefix("refs/heads/").unwrap_or(&merge);
                upstreams.insert(branch.to_string(), format!("{remote}/{short}"));
            }
        }
        Ok(Self { all, head, upstreams, remotes: remotes::read(config.plumbing()) })
    }

    pub fn current_branch(&self) -> Option<&str> {
        match &self.head {
            Head::Branch(name) => Some(name),
            _ => None,
        }
    }

    pub fn head_target(&self) -> Option<ObjectId> {
        match &self.head {
            Head::Branch(name) => self.find(RefKind::Local, name).map(|reference| reference.target),
            Head::Detached(id) => Some(*id),
            Head::Unknown => None,
        }
    }

    pub fn find(&self, kind: RefKind, name: &str) -> Option<&Reference> {
        self.all.iter().find(|reference| reference.kind == kind && reference.name == name)
    }

    pub fn main_branch(&self) -> Option<&Reference> {
        ["main", "master"].iter().find_map(|name| {
            self.find(RefKind::Local, name)
                .or_else(|| self.find(RefKind::Remote, &format!("{ORIGIN}/{name}")))
        })
    }

    /// Remote and name of a remote branch, whose remote can have a slash in its name too.
    pub fn split_remote<'a>(&self, branch: &'a str) -> Option<(&'a str, &'a str)> {
        let after = |remote: &Remote| branch.strip_prefix(&remote.name)?.strip_prefix('/');
        match self.remotes.iter().filter_map(after).min_by_key(|name| name.len()) {
            Some(name) => Some((&branch[..branch.len() - name.len() - 1], name)),
            None => branch.split_once('/'),
        }
    }

    pub fn of_kind(&self, kind: RefKind) -> impl Iterator<Item = &Reference> {
        self.all.iter().filter(move |reference| reference.kind == kind)
    }
}

/// Latest version first, then the other names in alphabetical order. Tags of a same folder stay together.
fn compare_tags(left: &str, right: &str) -> Ordering {
    let (mut lefts, mut rights) = (left.split('/'), right.split('/'));
    loop {
        let (Some(left), Some(right)) = (lefts.next(), rights.next()) else { return left.cmp(right) };
        if left == right { continue; }
        // only the end of a name is a version
        let is_folder = |rest: &std::str::Split<'_, char>| rest.clone().next().is_some();
        let versions: [Option<TagVersion<'_>>; 2] = [
            TagVersion::parse(left).filter(|_| !is_folder(&lefts)),
            TagVersion::parse(right).filter(|_| !is_folder(&rights)),
        ];
        return match versions {
            [Some(left), Some(right)] => left.compare(&right),
            [Some(_), None] => Ordering::Less,
            [None, Some(_)] => Ordering::Greater,
            [None, None] => compare_naturally(left, right),
        }
        // the same for both in every other way, such as v1.0 and 1.0
        .then_with(|| left.cmp(right));
    }
}

/// `v1.2.3-rc.1`, `1.2` or `plugin-v1.2.3`.
struct TagVersion<'a> {
    product: &'a str,
    numbers: Vec<u64>,
    /// What comes after the numbers, such as `-rc.1`.
    suffix: &'a str,
}

impl<'a> TagVersion<'a> {
    fn parse(name: &'a str) -> Option<Self> {
        let start: usize = name.find(|character: char| character.is_ascii_digit())?;
        let (product, rest) = name.split_at(start);
        let product: &str = product.strip_suffix(['v', 'V']).unwrap_or(product);
        let mut numbers: Vec<u64> = Vec::new();
        let mut suffix: &str = rest;
        loop {
            let length: usize = suffix.bytes().take_while(u8::is_ascii_digit).count();
            numbers.push(suffix[..length].parse().ok()?);
            suffix = &suffix[length..];
            match suffix.strip_prefix('.') {
                Some(next) if next.starts_with(|character: char| character.is_ascii_digit()) => suffix = next,
                _ => break,
            }
        }
        // "build-42" is a name
        (product.is_empty() || numbers.len() > 1).then_some(Self { product, numbers, suffix })
    }

    fn compare(&self, other: &Self) -> Ordering {
        let length: usize = self.numbers.len().max(other.numbers.len());
        let number = |version: &Self, index: usize| version.numbers.get(index).copied().unwrap_or_default();
        self.product
            .cmp(other.product)
            .then_with(|| {
                let numbers = |version: &Self| (0..length).map(|index| number(version, index)).collect::<Vec<u64>>();
                numbers(other).cmp(&numbers(self))
            })
            // 1.0.0-rc.1 comes before 1.0.0 was released
            .then_with(|| self.suffix.starts_with('-').cmp(&other.suffix.starts_with('-')))
            .then_with(|| compare_naturally(other.suffix, self.suffix))
    }
}

/// Alphabetical order, where 10 comes after 9.
fn compare_naturally(left: &str, right: &str) -> Ordering {
    let (mut left, mut right) = (left, right);
    loop {
        let (Some(first), Some(second)) = (left.chars().next(), right.chars().next()) else {
            return left.len().cmp(&right.len());
        };
        let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
        let (left_digits, right_digits) = (digits(left), digits(right));
        if left_digits > 0 && right_digits > 0 {
            let numbers: [&str; 2] =
                [&left[..left_digits], &right[..right_digits]].map(|number| number.trim_start_matches('0'));
            let order: Ordering = numbers[0].len().cmp(&numbers[1].len()).then_with(|| numbers[0].cmp(numbers[1]));
            if order.is_ne() { return order; }
            (left, right) = (&left[left_digits..], &right[right_digits..]);
            continue;
        }
        let order: Ordering = first.to_lowercase().cmp(second.to_lowercase());
        if order.is_ne() { return order; }
        (left, right) = (&left[first.len_utf8()..], &right[second.len_utf8()..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_go_from_the_latest_version_to_the_first_one() {
        let expected: [&str; 17] = [
            "v1.10.0", "v1.9.0", "v1.0.0", "v1.0.0-rc.10", "v1.0.0-rc.2", "v1.0.0-beta", "0.18.1", "v0.10.0", "v0.2",
            "v0.1.0", "plugin-v2.0.0", "plugin-v1.10.0", "app/v2.0", "app/v1.0", "app/nightly", "build-9", "build-10",
        ];
        let mut tags: Vec<&str> = expected.to_vec();
        tags.sort_unstable();
        tags.sort_by(|left, right| compare_tags(left, right));
        assert_eq!(tags, expected);
        // every pair agrees, whatever the order they are read in
        for (index, left) in expected.iter().enumerate() {
            for right in &expected[index + 1..] {
                assert_eq!((compare_tags(left, right), compare_tags(right, left)), (Ordering::Less, Ordering::Greater));
            }
        }
    }
}
