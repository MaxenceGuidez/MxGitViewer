use anyhow::Result;
use gix::ObjectId;
use rustc_hash::FxHashMap;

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
            let Ok(target) = reference.peel_to_id() else { continue };
            all.push(Reference { kind, name, target: target.detach() });
        }
        all.sort_by(|left, right| left.kind.cmp(&right.kind).then_with(|| left.name.cmp(&right.name)));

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
        Ok(Self { all, head, upstreams })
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
                .or_else(|| self.find(RefKind::Remote, &format!("origin/{name}")))
        })
    }

    pub fn of_kind(&self, kind: RefKind) -> impl Iterator<Item = &Reference> {
        self.all.iter().filter(move |reference| reference.kind == kind)
    }
}
