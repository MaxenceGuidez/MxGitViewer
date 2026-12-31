use super::operation::{HAS_CONFLICTS, has_conflicts};
use super::inclusion::Inclusion;
use super::layout::appearance;
use super::motion::{Asker, Cue};
use super::rewriting;
use super::theme::TURN;
use crate::memory;
use anyhow::{Context as _, Result, ensure};
use futures::StreamExt as _;
use futures::channel::{mpsc, oneshot};
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Global, SharedString, Task};
use mx_git_viewer::changelists::live::{FileLines, Link, PickedLines, Request, fingerprint};
use mx_git_viewer::changelists::{Changelist, Changelists, Edit, Source, Store};
use mx_git_viewer::filesystem::shell::{self, Copied};
use mx_git_viewer::filesystem::{self, Pasted};
use mx_git_viewer::git::compare::{self, Comparison, Place};
use mx_git_viewer::git::details::{self, CommitDetails, Renames};
use mx_git_viewer::git::diff::{self, DiffSource, FileDiff, LineNumbers, RowKey, RowSelection};
use mx_git_viewer::git::log::{Commit, Filter, LogLoader, Scope, Snapshot};
use mx_git_viewer::git::refs::{RefKind, Refs};
use mx_git_viewer::git::rewrite::{self, Backup, Backups, Outcome};
use mx_git_viewer::git::push::{self, Destination};
use mx_git_viewer::git::sent_tags::{Asked, SentTags};
use mx_git_viewer::git::status::{self, ChangeKind, FileChange, Operation, Status, split_path};
use mx_git_viewer::git::submodules;
use mx_git_viewer::git::tags::{self, Annotation};
use mx_git_viewer::git::touched::{self, Touched};
use mx_git_viewer::git::explain::Problem;
use mx_git_viewer::git::worktrees::{self, Worktree};
use mx_git_viewer::git::trust::{self, Threat, Untrusted};
use mx_git_viewer::git::command::{self, Side};
use mx_git_viewer::git::stash::{self, Stash};
use mx_git_viewer::git::{ObjectId, draft, init, pull};
use mx_git_viewer::language::{counted, later, tr};
use mx_git_viewer::text;
use mx_git_viewer::logs::{self, Noted as _};
use mx_git_viewer::settings::{CopyNames, PullMode};
use notify::event::ModifyKind;
use notify::{EventKind, Watcher as _};
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Tags of the servers, and when they told them.
type TagsAnswer = (SentTags, Asked);

const WATCH_DELAY: Duration = Duration::from_millis(120);
/// How long the status can go without a complete read while files change.
const STATUS_TRUST: Duration = Duration::from_secs(60);
/// Lines picked in a row reach the IDE together.
const SEND_DELAY: Duration = Duration::from_millis(100);
/// How often remotes are looked at while the repository is on screen.
const FETCH_PERIOD: Duration = Duration::from_secs(60);
/// Same while another window is in use.
const FETCH_BACKGROUND_PERIOD: Duration = Duration::from_secs(5 * 60);
/// Longest time between two looks at remotes that do not answer.
const FETCH_LONGEST_PERIOD: Duration = Duration::from_secs(15 * 60);
/// Time between two looks when the repository keeps coming back on screen.
const FETCH_PAUSE: Duration = Duration::from_secs(10);
const FETCHING: &str = later("Fetching…");
const PULLING: &str = later("Pulling…");
pub const PUSHING: &str = later("Pushing…");
pub const CHECKING_OUT: &str = later("Checking out…");
const FORCE_PUSHING: &str = later("Force pushing…");
const REFRESHING: &str = later("Refreshing…");
/// Leaves the first moments to what is on screen.
const FETCH_DELAY: Duration = Duration::from_millis(500);

/// What a tab of the viewer can show.
#[derive(Clone, Debug, PartialEq)]
pub enum Document {
    Diff { source: DiffSource, change: FileChange },
    /// A file of the working tree, that can be edited.
    File { path: String },
}

/// What it is about, for people.
impl fmt::Display for Document {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File { path } => formatter.write_str(path),
            Self::Diff { source: DiffSource::Worktree, change } => write!(formatter, "{}, local changes", change.path),
            Self::Diff { source: DiffSource::Commit { id, .. }, change } => {
                write!(formatter, "{}, commit {}", change.path, id.to_hex_with_len(10))
            }
        }
    }
}

impl Document {
    pub fn path(&self) -> &str {
        match self {
            Self::Diff { change, .. } => &change.path,
            Self::File { path } => path,
        }
    }

    /// Whether both belong in the same tab. The kind of a local change can vary meanwhile.
    pub fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Diff { source, change }, Self::Diff { source: other_source, change: other }) => {
                source == other_source && change.path == other.path
            }
            (Self::File { path }, Self::File { path: other }) => path == other,
            _ => false,
        }
    }

    /// File that the user dropped from somewhere else, known by its whole path. Git has nothing to tell about it.
    pub fn is_outside(&self) -> bool {
        Path::new(self.path()).is_absolute()
    }

    pub fn file_name(&self) -> &str {
        split_path(self.path()).1
    }
}

pub enum ModelEvent {
    /// A new history or filter result is available.
    LogChanged,
    /// The user just made a commit.
    Committed,
    /// Commits just reached a remote.
    Pushed,
    StatusChanged,
    DetailsChanged,
    /// Other tags are on the servers.
    TagsSent,
    /// Scroll the log to the selected commit.
    Reveal,
    /// The filters were replaced to show the history of a file.
    FileHistory,
    /// The filters are not the ones that were chosen in the history any more.
    FilterReplaced,
    Open(Document),
    /// Same, at a line of the working tree counted from zero.
    OpenAt(Document, usize),
    /// The user wants to look for a text in every file.
    TextSearch,
    /// Open a file with who wrote each of its lines.
    Blame(String),
    /// Files or folders were made in the working tree. Folders end with a slash.
    Created(Vec<String>),
    /// Show a file or a folder of the working tree among the others. Folders end with a slash.
    Locate(String),
    /// Same as `Created`, for one that has another path, or none anymore.
    Moved { from: String, to: Option<String> },
    /// Open another repository, in its own tab.
    OpenRepository(PathBuf),
    /// The folder of another worktree is gone, along with its tab.
    WorktreeRemoved(PathBuf),
    /// Something started or stopped loading.
    Activity,
    Notice { message: SharedString, is_error: bool },
    /// Something went wrong in a way that is known. `is_asked` when the user started it.
    Failed { problem: Problem, error: SharedString, is_asked: bool },
    /// The folder became a repository, or is not one anymore.
    RepositoryChanged,
    /// The user wants to push, and there is no server.
    RemoteNeeded,
}

/// What is only there in a repository.
struct Repository {
    git: gix::ThreadSafeRepository,
    git_dir: PathBuf,
    /// Shared by every worktree.
    common_dir: PathBuf,
    loader: Arc<Mutex<LogLoader>>,
    store: Store,
}

impl Repository {
    fn open(git: gix::Repository, workdir: &Path) -> Result<Self> {
        let (git_dir, common_dir): (PathBuf, PathBuf) = (git.git_dir().to_owned(), git.common_dir().to_owned());
        let store: Store = Store::locate(workdir, &git_dir, git.common_dir());
        store.link().prepare()?;
        let loader: Arc<Mutex<LogLoader>> = Arc::new(Mutex::new(LogLoader::open(workdir)?));
        Ok(Self { git: git.into_sync(), git_dir, common_dir, loader, store })
    }
}

#[derive(Default)]
struct Dirty {
    log: bool,
    status: Touched,
    /// Lists and lines of a linked IDE, read without running git.
    ide: bool,
}

impl Dirty {
    fn merge(&mut self, other: Self) {
        self.log |= other.log;
        self.status.merge(other.status);
        self.ide |= other.ide;
    }
}

/// Commits that changed the filtered paths.
#[derive(Debug, Default)]
struct PathHistory {
    commits: FxHashSet<ObjectId>,
    /// Path that a single file had in each commit, since it can have been renamed.
    names: FxHashMap<ObjectId, String>,
}

/// Rows left by a filter, and what was read about its paths.
type Filtered = (Vec<u32>, Option<Arc<PathHistory>>);

/// What a refresh of the changes brings.
struct StatusRead {
    status: Status,
    /// Everything was read, not only what changed on disk.
    is_complete: bool,
    changelists: Changelists,
    stashes: Vec<Stash>,
    worktrees: Vec<Worktree>,
    backups: Backups,
    missing_submodules: Vec<String>,
}

pub struct RepoModel {
    pub workdir: PathBuf,
    pub name: SharedString,
    pub snapshot: Snapshot,
    /// Rows left by the filter, `None` when it is empty.
    pub rows: Option<Arc<Vec<u32>>>,
    pub filter: Filter,
    /// Kept while the filter changes, reading it takes a while in large repositories.
    path_history: Option<Arc<PathHistory>>,
    pub scope: Scope,
    pub status: Status,
    pub has_status: bool,
    /// Start of the last complete read of the status. `None` when what is known cannot be relied on.
    status_read_at: Option<Instant>,
    pub changelists: Changelists,
    /// List of every change, in the order of `status.changes`.
    pub list_of_change: Vec<usize>,
    /// Choices made by the user about the next commit, over the defaults.
    inclusions: FxHashMap<String, Inclusion>,
    /// Files committed unless told otherwise: those of the active changelist.
    included_by_default: FxHashSet<String>,
    /// Lines of the linked IDE, as they were last taken into account.
    ide_lines: FxHashMap<String, PickedLines>,
    /// Files whose lines the IDE must be told about.
    unsent: FxHashSet<String>,
    /// Last request about the lines of each file.
    sent: FxHashMap<String, String>,
    pub stashes: Vec<Stash>,
    /// Empty when this folder is the only one of the repository.
    pub worktrees: Vec<Worktree>,
    /// Where the branches were before they were last rewritten.
    backups: Backups,
    /// Message of the next commit, as it is kept.
    pub draft: String,
    /// Submodules whose folder is still empty.
    pub missing_submodules: Vec<String>,
    pub selected: Option<ObjectId>,
    /// The changes that are not committed yet are selected in the history, instead of a commit.
    pub is_on_changes: bool,
    pub details: Option<Arc<CommitDetails>>,
    /// Two branches that are compared, in place of the details of a commit.
    pub compared: Option<Arc<Comparison>>,
    pub busy: Option<SharedString>,
    /// Files are being copied, moved or deleted.
    file_job: Option<SharedString>,
    /// Last time the remotes answered.
    pub fetched_at: Option<Instant>,
    looked_at: Option<Instant>,
    /// Looks at the remotes in a row that did not work.
    fetch_failures: u32,
    is_fetching: bool,
    /// Held by whatever talks to the remotes: two fetches at once lock each other's refs.
    remotes: Arc<Mutex<()>>,
    /// Missing for a plain folder, where there are only files to see.
    repository: Option<Repository>,
    is_visible: bool,
    /// The window is the one in use.
    is_focused: bool,
    dirty: Dirty,
    is_loading_log: bool,
    is_loading_status: bool,
    /// The files are read by their panel.
    is_listing: bool,
    /// Held for a moment by every refresh, which often ends before anyone sees it.
    refreshing: Option<Task<()>>,
    is_loading_details: bool,
    log_task: Option<Task<()>>,
    status_task: Option<Task<()>>,
    filter_task: Option<Task<()>>,
    details_task: Option<Task<()>>,
    ide_task: Option<Task<()>>,
    lines_task: Option<Task<()>>,
    send_task: Option<Task<()>>,
    fetch_timer: Option<Task<()>>,
    fetch_task: Option<Task<()>>,
    pub sent_tags: SentTags,
    /// Last time the servers told which tags they have. `None` when that cannot be relied on.
    tags_asked: Option<Asked>,
    tags_task: Option<Task<()>>,
    _watch_task: Task<()>,
    _watcher: Option<notify::RecommendedWatcher>,
}

/// Commits from one down to the last one, that a rebase can go through.
#[derive(Clone, Debug)]
pub struct Line {
    /// Oldest first.
    pub commits: Vec<ObjectId>,
    /// Commit before the oldest one.
    pub parent: Option<ObjectId>,
    /// How many of the oldest ones a remote has.
    pushed: usize,
}

impl Line {
    pub fn head(&self) -> ObjectId {
        self.commits[self.commits.len() - 1]
    }

    pub fn is_pushed(&self, id: &ObjectId) -> bool {
        self.commits[..self.pushed].contains(id)
    }
}

/// Commits of a remote branch that the current one replaces.
#[derive(Clone, Debug)]
pub struct ForcePush {
    pub upstream: String,
    /// Where the remote branch is, as far as the user can see.
    expected: ObjectId,
    /// Short hash and subject of what leaves the server, when the history shows it.
    pub lost: Vec<(String, String)>,
    pub count: usize,
}

/// What it takes to show a repository.
struct Opened {
    repository: Option<Repository>,
    workdir: PathBuf,
    changelists: Changelists,
    sent_tags: SentTags,
    draft: String,
    events: mpsc::UnboundedReceiver<Dirty>,
    watcher: Option<notify::RecommendedWatcher>,
}

impl Opened {
    /// Reads the repository containing `path`, or the folder itself when there is none.
    fn read(path: &Path) -> Result<Self> {
        let started: Instant = Instant::now();
        let opened: Result<Self> = Self::read_now(path);
        let duration: u128 = started.elapsed().as_millis();
        match &opened {
            Ok(opened) => {
                let kind: &str = if opened.repository.is_some() { "repository" } else { "folder" };
                logs::info(format_args!("Opened the {kind} {} · {duration} ms", opened.workdir.display()));
                if opened.watcher.is_none() {
                    logs::warning(format_args!("Windows does not tell what changes in {}", opened.workdir.display()));
                }
            }
            Err(error) => logs::error(format_args!("Cannot open {} · {duration} ms\n{error:?}", path.display())),
        }
        opened
    }

    fn read_now(path: &Path) -> Result<Self> {
        ensure!(path.is_dir(), "{} is not a folder", path.display());
        let git: Option<gix::Repository> = match gix::discover(path) {
            Ok(git) => Some(git),
            Err(_) if !init::is_in_repository(path) => None,
            Err(error) => return Err(error).with_context(|| format!("Cannot open the repository of {}", path.display())),
        };
        let workdir: PathBuf = match &git {
            Some(git) => git.workdir().context(later("Bare repositories are not supported"))?.canonicalize()?,
            None => path.canonicalize()?,
        };
        let workdir: PathBuf = without_verbatim_prefix(workdir);
        // before the first command: the changes are enough to start some
        if let Some(git) = git.as_ref().filter(|git| !is_trusted(&workdir, git)) {
            let threats: Vec<Threat> = trust::threats(git);
            if !threats.is_empty() { return Err(Untrusted { workdir, threats }.into()); }
        }
        let common_dir: Option<PathBuf> = git.as_ref().map(|git| git.common_dir().to_owned());
        let repository: Option<Repository> = git.map(|git| Repository::open(git, &workdir)).transpose()?;
        let changelists: Changelists = match &repository {
            Some(repository) => repository.store.read()?,
            None => Changelists { lists: vec![Changelist::default_list()], source: Source::Own, pending: 0, live: None },
        };
        let (sender, events) = mpsc::unbounded();
        let watcher: Option<notify::RecommendedWatcher> = match (&repository, &common_dir) {
            (Some(repository), Some(common_dir)) => {
                watch(&workdir, &[&repository.git_dir, common_dir], repository.store.file(), sender)
            }
            _ => watch(&workdir, &[], Path::new(""), sender),
        };
        let sent_tags: SentTags =
            repository.as_ref().map(|repository| SentTags::read(&repository.git_dir)).unwrap_or_default();
        let draft: String = repository.as_ref().map(|repository| draft::read(&repository.git_dir)).unwrap_or_default();
        Ok(Self { repository, workdir, changelists, sent_tags, draft, events, watcher })
    }
}

/// Repository opened while the system prepares the first window, which takes far longer.
pub struct Early {
    path: PathBuf,
    thread: std::thread::JoinHandle<Result<Opened>>,
}

impl Global for Early {}

impl Early {
    pub fn open(path: PathBuf) -> Self {
        let target: PathBuf = path.clone();
        let read = move || {
            let opened: Result<Opened> = Opened::read(&target);
            memory::give_back();
            opened
        };
        Self { path, thread: std::thread::spawn(read) }
    }

    fn take(path: &Path, cx: &mut App) -> Option<Result<Opened>> {
        if !cx.has_global::<Self>() { return None; }
        let early: Self = cx.remove_global::<Self>();
        if early.path != path { return None; }
        early.thread.join().ok()
    }
}

impl EventEmitter<ModelEvent> for RepoModel {}

impl RepoModel {
    /// Opens the repository containing `path`, or the folder itself when there is none.
    pub fn create(path: &Path, cx: &mut App) -> Result<Entity<Self>> {
        let early: Option<Result<Opened>> = Early::take(path, cx);
        let Opened { repository, workdir, changelists, sent_tags, draft, events, watcher } =
            early.unwrap_or_else(|| Opened::read(path))?;
        let model: Entity<Self> = cx.new(|cx| Self {
            name: workdir.file_name().map_or_else(|| "repository".into(), |name| name.to_string_lossy().into_owned().into()),
            workdir,
            snapshot: Snapshot::default(),
            rows: None,
            filter: Filter::default(),
            path_history: None,
            scope: Scope::default(),
            status: Status::default(),
            has_status: false,
            status_read_at: None,
            changelists,
            list_of_change: Vec::new(),
            inclusions: FxHashMap::default(),
            included_by_default: FxHashSet::default(),
            ide_lines: FxHashMap::default(),
            unsent: FxHashSet::default(),
            sent: FxHashMap::default(),
            stashes: Vec::new(),
            backups: Backups::new(),
            draft,
            missing_submodules: Vec::new(),
            worktrees: Vec::new(),
            selected: None,
            is_on_changes: false,
            details: None,
            compared: None,
            busy: None,
            file_job: None,
            fetched_at: None,
            looked_at: None,
            fetch_failures: 0,
            is_fetching: false,
            remotes: Arc::default(),
            repository,
            is_visible: true,
            is_focused: true,
            dirty: Dirty::default(),
            is_loading_log: false,
            is_loading_status: false,
            is_listing: false,
            refreshing: None,
            is_loading_details: false,
            log_task: None,
            status_task: None,
            filter_task: None,
            details_task: None,
            ide_task: None,
            lines_task: None,
            send_task: None,
            fetch_timer: None,
            fetch_task: None,
            sent_tags,
            tags_asked: None,
            tags_task: None,
            _watch_task: Self::listen(events, cx),
            _watcher: watcher,
        });
        model.update(cx, |model, cx| model.reload(cx));
        Ok(model)
    }

    pub fn is_repository(&self) -> bool {
        self.repository.is_some()
    }

    fn listen(mut events: mpsc::UnboundedReceiver<Dirty>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Some(mut dirty) = events.next().await {
                cx.background_executor().timer(WATCH_DELAY).await;
                while let Ok(more) = events.try_recv() {
                    dirty.merge(more);
                }
                let started: Instant = Instant::now();
                let Ok((task, rest)) = this.update(cx, |this, cx| {
                    (this.mark_dirty(dirty, cx), if this.is_focused { 3 } else { 10 })
                }) else {
                    break;
                };
                if let Some(task) = task {
                    task.await;
                }
                // busy build directories must not keep git status running
                cx.background_executor().timer(started.elapsed() * rest).await;
            }
        })
    }

    fn mark_dirty(&mut self, dirty: Dirty, cx: &mut Context<Self>) -> Option<Task<()>> {
        self.dirty.merge(dirty);
        if !self.is_visible { return None; }
        self.flush(cx);
        Some(cx.background_executor().timer(WATCH_DELAY))
    }

    fn flush(&mut self, cx: &mut Context<Self>) {
        let dirty: Dirty = std::mem::take(&mut self.dirty);
        if dirty.log {
            self.load_log(cx);
        }
        if dirty.log {
            self.load_status(cx);
        } else if !dirty.status.is_empty() {
            self.load_touched_status(dirty.status, cx);
        } else if dirty.ide {
            self.load_changelists(cx);
        }
    }

    /// Hidden repositories only remember that they must refresh.
    pub fn set_visible(&mut self, is_visible: bool, cx: &mut Context<Self>) {
        self.is_visible = is_visible;
        self.fetch_timer = None;
        if is_visible {
            self.flush(cx);
            self.look_at_remotes_soon(cx);
        }
    }

    /// A window behind another one stays up to date, at a slower pace.
    pub fn set_focused(&mut self, is_focused: bool, cx: &mut Context<Self>) {
        self.is_focused = is_focused;
        if is_focused && self.is_visible {
            self.look_at_remotes_soon(cx);
        }
    }

    fn look_at_remotes_soon(&mut self, cx: &mut Context<Self>) {
        if self.is_fetching || !self.is_repository() { return; }
        self.look_at_remotes_after(if self.fetch_failures == 0 { FETCH_PAUSE } else { FETCH_PERIOD }, cx);
    }

    /// Why actions that move the branch or change the files have to wait. Git refuses most of them by itself, but some,
    /// such as a new branch that is checked out or a stash, make it forget the merge without a word.
    pub fn in_progress(&self) -> Option<&'static str> {
        if self.status.operation.is_some() { return Some(later("Continue or abort what is in progress first")); }
        has_conflicts(&self.status).then_some(HAS_CONFLICTS)
    }

    /// What is loading, the most important first.
    pub fn activity(&self) -> Option<SharedString> {
        if self.busy.is_some() { return self.busy.clone(); }
        if self.file_job.is_some() { return self.file_job.clone(); }
        let labels: [(bool, &'static str); 6] = [
            (self.refreshing.is_some(), REFRESHING),
            (self.is_loading_log && !self.snapshot.complete, later("Loading history…")),
            (self.is_reading_paths(), later("Looking for commits…")),
            (self.is_loading_details, later("Reading the commit…")),
            (self.is_refreshing(), REFRESHING),
            (self.is_fetching || self.tags_task.is_some(), FETCHING),
        ];
        labels.into_iter().find(|(is_on, _)| *is_on).map(|(_, label)| label.into())
    }

    /// Looks at the remotes once this much time has passed since the last look.
    fn look_at_remotes_after(&mut self, pause: Duration, cx: &mut Context<Self>) {
        let elapsed: Duration = self.looked_at.map_or(Duration::MAX, |at| at.elapsed());
        let delay: Duration = pause.saturating_sub(elapsed).max(FETCH_DELAY);
        self.fetch_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, Self::look_at_remotes);
        }));
    }

    /// Fetches in the background, so that the commits of others show up by themselves.
    fn look_at_remotes(&mut self, cx: &mut Context<Self>) {
        if !self.is_visible || self.is_fetching { return; }
        self.is_fetching = true;
        self.looked_at = Some(Instant::now());
        cx.emit(ModelEvent::Activity);
        let workdir: PathBuf = self.workdir.clone();
        let remotes: Arc<Mutex<()>> = self.remotes.clone();
        let ask_tags = self.asking_tags();
        let work: Task<(Result<()>, Option<TagsAnswer>)> = cx.background_executor().spawn(async move {
            let _turn = remotes.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            // tags that just came are asked about too
            (command::fetch_quietly(&workdir), ask_tags())
        });
        self.fetch_task = Some(cx.spawn(async move |this, cx| {
            let (result, tags): (Result<()>, Option<TagsAnswer>) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.is_fetching = false;
                this.follow_tags(tags, cx);
                this.remotes_answered(result.is_ok());
                cx.emit(ModelEvent::Activity);
                let factor: u32 = 1 << this.fetch_failures.min(4);
                let period: Duration = if this.is_focused { FETCH_PERIOD } else { FETCH_BACKGROUND_PERIOD };
                if this.is_visible {
                    this.look_at_remotes_after((period * factor).min(FETCH_LONGEST_PERIOD), cx);
                }
            });
        }));
    }

    /// Finds which tags the servers have, away from the interface.
    fn asking_tags(&self) -> impl FnOnce() -> Option<TagsAnswer> + Send + use<> {
        let git_dir: Option<PathBuf> = self.repository.as_ref().map(|repository| repository.git_dir.clone());
        let (workdir, known, last): (PathBuf, SentTags, Option<Asked>) =
            (self.workdir.clone(), self.sent_tags.clone(), self.tags_asked);
        move || {
            let git_dir: PathBuf = git_dir?;
            let (sent, asked): TagsAnswer =
                known.ask(&workdir, last).noted("Cannot tell which tags are on the servers").ok()??;
            if sent != known {
                let _ = sent.write(&git_dir).noted("Cannot keep which tags are on the servers");
            }
            Some((sent, asked))
        }
    }

    fn follow_tags(&mut self, answer: Option<TagsAnswer>, cx: &mut Context<Self>) {
        let Some((sent, asked)) = answer else { return };
        self.tags_asked = Some(asked);
        self.set_sent_tags(sent, cx);
    }

    fn set_sent_tags(&mut self, sent: SentTags, cx: &mut Context<Self>) {
        if self.sent_tags == sent { return; }
        self.sent_tags = sent;
        cx.emit(ModelEvent::TagsSent);
        cx.notify();
    }

    /// Asks the servers which tags they have, whatever they answered before.
    fn look_at_tags(&mut self, cx: &mut Context<Self>) {
        self.tags_asked = None;
        let ask_tags = self.asking_tags();
        let remotes: Arc<Mutex<()>> = self.remotes.clone();
        let work: Task<Option<TagsAnswer>> = cx.background_executor().spawn(async move {
            let _turn = remotes.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            ask_tags()
        });
        self.tags_task = Some(cx.spawn(async move |this, cx| {
            let tags: Option<TagsAnswer> = work.await;
            let _ = this.update(cx, |this, cx| {
                this.tags_task = None;
                this.follow_tags(tags, cx);
                cx.emit(ModelEvent::Activity);
            });
        }));
        cx.emit(ModelEvent::Activity);
    }

    /// Remembers the tags of a push that worked, without asking the server.
    fn after_push(&self, push: Task<bool>, remote: String, tags: Vec<String>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            if !push.await || tags.is_empty() { return; }
            let _ = this.update(cx, |this, cx| {
                let mut sent: SentTags = this.sent_tags.clone();
                sent.add(&remote, &tags);
                this.set_sent_tags(sent.clone(), cx);
                let Some(git_dir) = this.repository.as_ref().map(|repository| repository.git_dir.clone()) else { return };
                let write = async move {
                    let _ = sent.write(&git_dir).noted("Cannot keep which tags are on the servers");
                };
                cx.background_executor().spawn(write).detach();
            });
        })
        .detach();
    }

    fn remotes_answered(&mut self, is_ok: bool) {
        let now: Instant = Instant::now();
        self.looked_at = Some(now);
        if is_ok {
            self.fetched_at = Some(now);
            self.fetch_failures = 0;
        } else {
            self.fetch_failures = self.fetch_failures.saturating_add(1);
        }
    }

    /// Reads everything again at the request of the user.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        logs::action("Refresh");
        self.refreshing = None;
        self.announce_refresh(cx);
        self.reload(cx);
    }

    /// Shows that something is read again, all of it or only what changed.
    fn announce_refresh(&mut self, cx: &mut Context<Self>) {
        cx.emit(ModelEvent::Activity);
        if self.refreshing.is_some() { return; }
        self.refreshing = Some(cx.spawn(async move |this, cx| {
            // before the end of the turn, or the arrows would start another one
            cx.background_executor().timer(TURN.mul_f32(0.9)).await;
            let _ = this.update(cx, |this, cx| {
                this.refreshing = None;
                cx.emit(ModelEvent::Activity);
            });
        }));
    }

    /// Whether the files, the changes or the history are being read again, whoever asked.
    pub fn is_refreshing(&self) -> bool {
        self.refreshing.is_some() || self.is_loading_log || self.is_loading_status || self.is_listing
    }

    /// The panel of the files reads them again, or is done with it.
    pub fn set_listing(&mut self, is_listing: bool, cx: &mut Context<Self>) {
        self.is_listing = is_listing;
        match is_listing {
            true => self.announce_refresh(cx),
            false => cx.emit(ModelEvent::Activity),
        }
    }

    /// Whether the remotes are being asked what is new, by the user or in the background.
    pub fn is_asking_remotes(&self) -> bool {
        self.is_fetching || self.tags_task.is_some() || self.busy.as_deref() == Some(FETCHING)
    }

    pub fn is_pulling(&self) -> bool {
        self.busy.as_deref() == Some(PULLING)
    }

    /// Whether a job is running, by its name in the status bar.
    pub fn is_running(&self, label: &str) -> bool {
        self.busy.as_deref() == Some(label)
    }

    pub fn is_pushing(&self) -> bool {
        self.busy.as_deref().is_some_and(|label| [PUSHING, FORCE_PUSHING].contains(&label))
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_log(cx);
        self.load_status(cx);
    }

    fn load_log(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = &self.repository else { return };
        if self.is_loading_log {
            self.dirty.log = true;
            return;
        }
        let loader: Arc<Mutex<LogLoader>> = repository.loader.clone();
        let git_dir: PathBuf = repository.git_dir.clone();
        self.is_loading_log = true;
        let started: Instant = Instant::now();
        self.announce_refresh(cx);
        let scope: Scope = self.scope.clone();
        let (sender, mut receiver) = mpsc::unbounded();
        let load: Task<Result<()>> = cx.background_executor().spawn(async move {
            let mut loader = loader.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            loader.load(&scope, |snapshot| {
                let _ = sender.unbounded_send(snapshot);
            })
        });
        self.log_task = Some(cx.spawn(async move |this, cx| {
            while let Some(snapshot) = receiver.next().await {
                let is_alive: bool = this.update(cx, |this, cx| this.set_snapshot(snapshot, cx)).is_ok();
                if !is_alive { return; }
            }
            let result: Result<()> = load.await;
            let _ = this.update(cx, |this, cx| {
                this.is_loading_log = false;
                let (count, duration): (usize, u128) = (this.snapshot.len(), started.elapsed().as_millis());
                logs::info(format_args!("History read · {} · {count} commits · {duration} ms", this.name));
                cx.emit(ModelEvent::Activity);
                // the status tells when there is no repository anymore
                if let Err(error) = result && has_head_file(&git_dir) {
                    this.fail(&error, false, cx);
                }
                if this.dirty.log {
                    this.flush(cx);
                }
            });
        }));
    }

    fn set_snapshot(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        // never replace a full log by the first page of its refresh
        let is_step_back: bool = !snapshot.complete && self.snapshot.complete && !self.snapshot.is_empty();
        if is_step_back { return; }
        // the scope did not change: the commit was rewritten
        let is_gone: bool = self.snapshot.complete
            && snapshot.complete
            && self.selected.is_some_and(|id| self.snapshot.row_of(&id).is_some() && snapshot.row_of(&id).is_none());
        if is_gone {
            self.selected = None;
        }
        self.snapshot = snapshot;
        self.path_history = None;
        self.follow_compared(cx);
        if self.selected.is_none() && self.compared.is_none() && !self.is_on_changes && !self.snapshot.is_empty() {
            let id: ObjectId = self.snapshot.refs.head_target().unwrap_or(self.snapshot.commit_at(0).id);
            self.select(id, cx);
        }
        if self.filter.is_empty() {
            self.rows = None;
            cx.emit(ModelEvent::LogChanged);
            cx.notify();
        } else {
            self.apply_filter(cx);
        }
    }

    pub fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.scope == scope { return; }
        logs::info(format_args!("Branches of the history: {scope:?}"));
        self.scope = scope;
        self.snapshot.complete = false;
        self.load_log(cx);
        cx.notify();
    }

    pub fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        if self.filter == filter { return; }
        logs::info(format_args!("Filter of the history: {filter:?}"));
        if self.filter.paths != filter.paths {
            self.path_history = None;
            if !filter.paths.is_empty() {
                // what is on screen has nothing to do with the new paths
                self.rows = Some(Arc::default());
            }
        }
        self.filter = filter;
        cx.emit(ModelEvent::Activity);
        self.apply_filter(cx);
    }

    /// Shows every commit of a file or directory, whatever was filtered before.
    pub fn show_history(&mut self, path: String, cx: &mut Context<Self>) {
        self.set_scope(Scope::default(), cx);
        self.set_filter(Filter { paths: vec![path], ..Filter::default() }, cx);
        cx.emit(ModelEvent::FileHistory);
    }

    /// Whether the commits of the filtered paths are still being looked for.
    pub fn is_reading_paths(&self) -> bool {
        !self.filter.paths.is_empty() && self.path_history.is_none()
    }

    /// Path that the file of the filter had in a commit. None when the filter is not about a single file.
    pub fn filtered_file_in(&self, id: &ObjectId) -> Option<&str> {
        self.path_history.as_ref()?.names.get(id).map(String::as_str)
    }

    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        if self.filter.is_empty() {
            self.filter_task = None;
            self.rows = None;
            cx.emit(ModelEvent::LogChanged);
            cx.notify();
            return;
        }
        let filter: Filter = self.filter.clone();
        let snapshot: Snapshot = self.snapshot.clone();
        let workdir: PathBuf = self.workdir.clone();
        let known: Option<Arc<PathHistory>> = self.path_history.clone();
        let search: Task<Result<Filtered>> = cx.background_executor().spawn(async move {
            let history: Option<Arc<PathHistory>> = match known {
                None if !filter.paths.is_empty() => Some(Arc::new(read_path_history(&workdir, &filter.paths)?)),
                known => known,
            };
            // an unfinished regular expression simply matches nothing
            let rows: Vec<u32> =
                filter.apply(&snapshot, history.as_ref().map(|history| &history.commits)).unwrap_or_default();
            Ok((rows, history))
        });
        self.filter_task = Some(cx.spawn(async move |this, cx| {
            let result: Result<Filtered> = search.await;
            let _ = this.update(cx, |this, cx| {
                let (rows, history) = result.unwrap_or_else(|error| {
                    this.fail(&error, false, cx);
                    (Vec::new(), Some(Arc::default()))
                });
                this.path_history = history;
                cx.emit(ModelEvent::Activity);
                this.rows = Some(Arc::new(rows));
                let is_hidden: bool = this.selected.is_none_or(|id| this.visible_row_of(&id).is_none());
                if !this.filter.paths.is_empty() && is_hidden && this.row_count() > 0 {
                    let first: ObjectId = this.snapshot.commit_at(this.log_row(0)).id;
                    this.select(first, cx);
                }
                // the file that is followed is picked out in the details
                cx.emit(ModelEvent::DetailsChanged);
                cx.emit(ModelEvent::LogChanged);
                cx.notify();
            });
        }));
    }

    pub fn row_count(&self) -> usize {
        self.rows.as_ref().map_or(self.snapshot.len(), |rows| rows.len())
    }

    /// Maps a visible row to its position in the full history.
    pub fn log_row(&self, visible: usize) -> usize {
        self.rows.as_ref().map_or(visible, |rows| rows[visible] as usize)
    }

    pub fn visible_row_of(&self, id: &ObjectId) -> Option<usize> {
        let row: usize = self.snapshot.row_of(id)?;
        match &self.rows {
            Some(rows) => rows.binary_search(&(row as u32)).ok(),
            None => Some(row),
        }
    }

    pub fn select(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        if self.selected == Some(id) && self.details.is_some() { return; }
        let Some(repo) = self.repository.as_ref().map(|repository| repository.git.clone()) else { return };
        self.selected = Some(id);
        self.compared = None;
        self.is_on_changes = false;
        self.is_loading_details = true;
        cx.emit(ModelEvent::Activity);
        cx.notify();
        let read = move |renames: Renames| -> Result<CommitDetails> { details::read(&repo.to_thread_local(), id, renames) };
        let refine = read.clone();
        let exact: Task<Result<CommitDetails>> = cx.background_executor().spawn(async move { read(Renames::Exact) });
        self.details_task = Some(cx.spawn(async move |this, cx| {
            let details: Result<CommitDetails> = exact.await;
            let needs_refinement: bool = details.as_ref().is_ok_and(CommitDetails::may_hide_renames);
            if this.update(cx, |this, cx| this.set_details(details, cx)).is_err() || !needs_refinement { return; }
            let details: Result<CommitDetails> =
                cx.background_executor().spawn(async move { refine(Renames::Similar) }).await;
            let _ = this.update(cx, |this, cx| this.set_details(details, cx));
        }));
    }

    /// Shows what a stash holds, as if it were a commit.
    pub fn show_stash(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        let Some(repo) = self.repository.as_ref().map(|repository| repository.git.clone()) else { return };
        (self.selected, self.compared, self.is_on_changes) = (Some(id), None, false);
        self.is_loading_details = true;
        cx.emit(ModelEvent::Activity);
        cx.notify();
        let read: Task<Result<CommitDetails>> =
            cx.background_executor().spawn(async move { stash::details(&repo.to_thread_local(), id) });
        self.details_task = Some(cx.spawn(async move |this, cx| {
            let details: Result<CommitDetails> = read.await;
            let _ = this.update(cx, |this, cx| this.set_details(details, cx));
        }));
    }

    /// Shows what a branch has and another one does not, in place of the details of a commit.
    pub fn compare(&mut self, from: Place, to: Place, cx: &mut Context<Self>) {
        let Some(repo) = self.repository.as_ref().map(|repository| repository.git.clone()) else { return };
        self.is_loading_details = true;
        cx.emit(ModelEvent::Activity);
        let workdir: PathBuf = self.workdir.clone();
        let read: Task<Result<Comparison>> =
            cx.background_executor().spawn(async move { compare::read(&repo.to_thread_local(), &workdir, from, to) });
        self.details_task = Some(cx.spawn(async move |this, cx| {
            let comparison: Result<Comparison> = read.await;
            let _ = this.update(cx, |this, cx| {
                this.is_loading_details = false;
                cx.emit(ModelEvent::Activity);
                match comparison {
                    Ok(comparison) => {
                        this.compared = Some(Arc::new(comparison));
                        (this.selected, this.details, this.is_on_changes) = (None, None, false);
                    }
                    Err(error) => this.fail(&error, true, cx),
                }
                cx.emit(ModelEvent::DetailsChanged);
                cx.notify();
            });
        }));
    }

    /// Compares again when one of the branches moved.
    fn follow_compared(&mut self, cx: &mut Context<Self>) {
        let Some(comparison) = self.compared.clone() else { return };
        let refs: Arc<Refs> = self.snapshot.refs.clone();
        let place = |place: &Place| -> Place {
            let mut targets = refs.all.iter().filter(|reference| reference.name == place.name).map(|reference| reference.target);
            let id: ObjectId = if targets.clone().any(|id| id == place.id) { place.id } else { targets.next().unwrap_or(place.id) };
            Place { name: place.name.clone(), id }
        };
        let (from, to): (Place, Place) = (place(&comparison.from), place(&comparison.to));
        if from != comparison.from || to != comparison.to {
            self.compare(from, to, cx);
        }
    }

    /// Selects the changes that are not committed yet.
    pub fn select_changes(&mut self, cx: &mut Context<Self>) {
        if self.is_on_changes { return; }
        self.is_on_changes = true;
        self.compared = None;
        self.selected = None;
        self.details = None;
        self.details_task = None;
        self.is_loading_details = false;
        cx.emit(ModelEvent::Activity);
        cx.emit(ModelEvent::DetailsChanged);
        cx.notify();
    }

    /// Goes back to the commit once there is nothing left that is not in it.
    fn leave_changes(&mut self, cx: &mut Context<Self>) {
        self.is_on_changes = false;
        if let Some(id) = self.snapshot.refs.head_target() {
            self.select(id, cx);
        }
    }

    /// Reads the messages of tags, from their names and their objects.
    pub fn read_annotations(&self, tags: Vec<(String, ObjectId)>, cx: &App) -> Task<Vec<Annotation>> {
        let Some(repository) = &self.repository else { return Task::ready(Vec::new()) };
        let git: gix::ThreadSafeRepository = repository.git.clone();
        cx.background_executor().spawn(async move {
            let git: gix::Repository = git.to_thread_local();
            tags.iter().filter_map(|(name, object)| tags::read(&git, name, *object).ok()).collect()
        })
    }

    fn set_details(&mut self, details: Result<CommitDetails>, cx: &mut Context<Self>) {
        self.is_loading_details = false;
        cx.emit(ModelEvent::Activity);
        match details {
            Ok(details) => self.details = Some(Arc::new(details)),
            Err(error) => self.fail(&error, false, cx),
        }
        cx.emit(ModelEvent::DetailsChanged);
        cx.notify();
    }

    pub fn reveal(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        self.select(id, cx);
        cx.emit(ModelEvent::Reveal);
    }

    /// Same, taking away the filters that would hide the commit.
    pub fn reveal_past_filters(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        if self.snapshot.row_of(&id).is_some() && self.visible_row_of(&id).is_none() {
            self.set_filter(Filter::default(), cx);
            cx.emit(ModelEvent::FilterReplaced);
        }
        self.reveal(id, cx);
    }

    /// Tells about the files of a plain folder, and whether it is still one.
    fn check_folder(&mut self, cx: &mut Context<Self>) {
        cx.emit(ModelEvent::StatusChanged);
        // a repository that is being created is not ready
        if self.busy.is_some() { return; }
        let workdir: PathBuf = self.workdir.clone();
        let check: Task<bool> = cx.background_executor().spawn(async move {
            // the directory is there before the repository is ready
            init::is_in_repository(&workdir) && gix::discover(&workdir).is_ok_and(|git| git.workdir().is_some())
        });
        self.status_task = Some(cx.spawn(async move |this, cx| {
            if check.await {
                let _ = this.update(cx, |_, cx| cx.emit(ModelEvent::RepositoryChanged));
            }
        }));
    }

    fn load_status(&mut self, cx: &mut Context<Self>) {
        self.load_touched_status(Touched::everything(), cx);
    }

    /// Reads only what changed on disk when that is enough to know the status.
    fn load_touched_status(&mut self, touched: Touched, cx: &mut Context<Self>) {
        let Some(repository) = &self.repository else {
            self.check_folder(cx);
            return;
        };
        if self.is_loading_status {
            self.dirty.status.merge(touched);
            return;
        }
        let (git_dir, store): (PathBuf, Store) = (repository.git_dir.clone(), repository.store.clone());
        let common_dir: PathBuf = repository.common_dir.clone();
        let started: Instant = Instant::now();
        let known: Option<Status> = self.status_read_at.filter(|_| !touched.is_everything()).map(|_| self.status.clone());
        self.is_loading_status = true;
        self.announce_refresh(cx);
        let workdir: PathBuf = self.workdir.clone();
        let read: Task<Result<Option<StatusRead>>> = cx.background_executor().spawn(async move {
            // before anything else: there can be another repository above this folder
            if is_repository_gone(&workdir, &git_dir) { return Ok(None); }
            let partial: Option<Status> = known.and_then(|known| touched::read(&workdir, &git_dir, &known, &touched));
            let is_complete: bool = partial.is_none();
            let status: Status = partial.map_or_else(|| status::read(&workdir, &git_dir), Ok)?;
            store.prune(&status.changes)?;
            let (changelists, stashes): (Changelists, Vec<Stash>) = (store.read()?, stash::read_all(&workdir, &git_dir));
            let worktrees: Vec<Worktree> = worktrees::read(&workdir, &common_dir);
            let backups: Backups = rewrite::settle_backups(&workdir, &git_dir);
            let missing_submodules: Vec<String> = submodules::missing(&workdir);
            Ok(Some(StatusRead { status, is_complete, changelists, stashes, worktrees, backups, missing_submodules }))
        });
        self.status_task = Some(cx.spawn(async move |this, cx| {
            let result: Result<Option<StatusRead>> = read.await;
            let _ = this.update(cx, |this, cx| {
                this.is_loading_status = false;
                cx.emit(ModelEvent::Activity);
                match result {
                    Ok(None) => {
                        cx.emit(ModelEvent::RepositoryChanged);
                        return;
                    }
                    Ok(Some(StatusRead { status, is_complete, changelists, stashes, worktrees, backups, missing_submodules })) => {
                        logs::info(format_args!(
                            "Changes read · {} · {} files{} · {} ms",
                            this.name,
                            status.changes.len(),
                            if is_complete { "" } else { " · only what changed" },
                            started.elapsed().as_millis(),
                        ));
                        this.status = status;
                        this.has_status = true;
                        if is_complete {
                            this.status_read_at = Some(started);
                        } else if this.status_read_at.is_none_or(|at| at.elapsed() > STATUS_TRUST) {
                            this.dirty.status = Touched::everything();
                        }
                        this.changelists = changelists;
                        this.stashes = stashes;
                        this.worktrees = worktrees;
                        this.backups = backups;
                        this.missing_submodules = missing_submodules;
                        this.sort_changes();
                        this.follow_ide(cx);
                        let is_gone: bool = this.details.as_ref().is_some_and(|details| {
                            details.stash.is_some() && !this.stashes.iter().any(|stash| stash.id == details.id)
                        });
                        if is_gone || (this.is_on_changes && this.status.changes.is_empty()) {
                            this.leave_changes(cx);
                        }
                    }
                    Err(error) => {
                        this.status_read_at = None;
                        this.fail(&error, false, cx);
                    }
                }
                cx.emit(ModelEvent::StatusChanged);
                cx.notify();
                if !this.dirty.status.is_empty() {
                    this.flush(cx);
                }
            });
        }));
    }

    fn load_changelists(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.repository.as_ref().map(|repository| repository.store.clone()) else { return };
        let read: Task<Result<Changelists>> = cx.background_executor().spawn(async move { store.read() });
        self.ide_task = Some(cx.spawn(async move |this, cx| {
            let result: Result<Changelists> = read.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(changelists) => {
                        this.changelists = changelists;
                        this.sort_changes();
                        this.follow_ide(cx);
                    }
                    Err(error) => this.fail(&error, false, cx),
                }
                cx.emit(ModelEvent::StatusChanged);
                cx.notify();
            });
        }));
    }

    /// Whether the linked IDE tells which files are checked, not only which lines.
    fn shares_files(&self) -> bool {
        self.changelists.live.as_ref().is_some_and(|live| live.has_files)
    }

    /// Takes over what was picked in the linked IDE since the last time.
    fn follow_ide(&mut self, cx: &mut Context<Self>) {
        let Some(mut live) = self.changelists.live.clone() else {
            self.ide_lines.clear();
            self.unsent.clear();
            self.sent.clear();
            return;
        };
        if live.has_files {
            // the IDE leaves out the untracked files that are not checked
            let told: FxHashSet<&str> = live.lines.iter().map(|file| file.path.as_str()).collect();
            let unchecked: Vec<FileLines> = self
                .status
                .changes
                .iter()
                .filter(|change| change.kind == ChangeKind::Untracked && !told.contains(change.path.as_str()))
                .map(|change| FileLines { path: change.path.clone(), lines: PickedLines::None })
                .collect();
            live.lines.extend(unchecked);
        }
        let mut unread: Vec<(FileChange, FileLines)> = Vec::new();
        for file in &live.lines {
            if live.has_files {
                if self.change_of(&file.path).is_none() { continue; }
            } else if !self.included_by_default.contains(&file.path) {
                // lines of the other lists are not in the next commit of the IDE
                if self.ide_lines.remove(&file.path).is_some() {
                    self.inclusions.remove(&file.path);
                }
                continue;
            }
            if self.unsent.contains(&file.path) { continue; }
            if let Some(request) = self.sent.get(&file.path) {
                if live.waiting.contains(request) { continue; }
                // what the IDE understood from this application is not a choice made there
                self.sent.remove(&file.path);
                self.ide_lines.insert(file.path.clone(), file.lines.clone());
                continue;
            }
            let known: Option<&PickedLines> = self.ide_lines.get(&file.path);
            if known == Some(&file.lines) { continue; }
            // the IDE checks no file by default: what was picked here before it opened wins
            let is_picked_here: bool = self.inclusions.get(&file.path).is_some_and(|picked| *picked != Inclusion::None);
            if live.has_files && known.is_none() && file.lines == PickedLines::None && is_picked_here {
                self.unsent.insert(file.path.clone());
                continue;
            }
            // without its files, only lines are a choice the first time one shows up
            if !live.has_files && known.is_none() && !matches!(file.lines, PickedLines::Except { .. }) {
                self.ide_lines.insert(file.path.clone(), file.lines.clone());
                continue;
            }
            match &file.lines {
                PickedLines::All => drop(self.inclusions.insert(file.path.clone(), Inclusion::All)),
                PickedLines::None => drop(self.inclusions.insert(file.path.clone(), Inclusion::None)),
                PickedLines::Except { .. } => {
                    unread.extend(self.change_of(&file.path).map(|change| (change.clone(), file.clone())));
                    continue;
                }
            }
            self.ide_lines.insert(file.path.clone(), file.lines.clone());
        }
        self.ide_lines.retain(|path, _| live.lines.iter().any(|file| file.path == *path));
        self.read_ide_lines(unread, cx);
        self.send_lines(cx);
    }

    fn read_ide_lines(&mut self, unread: Vec<(FileChange, FileLines)>, cx: &mut Context<Self>) {
        self.lines_task = None;
        if unread.is_empty() { return; }
        let workdir: PathBuf = self.workdir.clone();
        let has_head: bool = self.has_head();
        let read: Task<Vec<(FileLines, Inclusion)>> = cx.background_executor().spawn(async move {
            let resolve = |(change, file): (FileChange, FileLines)| {
                let inclusion: Inclusion = rows_picked_in_ide(&workdir, &change, &file.lines, has_head)?;
                Some((file, inclusion))
            };
            unread.into_iter().filter_map(resolve).collect()
        });
        self.lines_task = Some(cx.spawn(async move |this, cx| {
            let files: Vec<(FileLines, Inclusion)> = read.await;
            let _ = this.update(cx, |this, cx| {
                for (file, inclusion) in files {
                    if this.unsent.contains(&file.path) || this.sent.contains_key(&file.path) { continue; }
                    this.inclusions.insert(file.path.clone(), inclusion);
                    this.ide_lines.insert(file.path, file.lines);
                }
                cx.notify();
            });
        }));
    }

    /// Tells the linked IDE what was picked here.
    fn send_lines(&mut self, cx: &mut Context<Self>) {
        if self.unsent.is_empty() || self.send_task.is_some() { return; }
        let Some(link) = self.repository.as_ref().map(|repository| repository.store.link().clone()) else { return };
        self.send_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEND_DELAY).await;
            let Ok((files, send)) = this.update(cx, |this, cx| {
                let files: Vec<(FileChange, Inclusion)> = this
                    .unsent
                    .iter()
                    .filter_map(|path| Some((this.change_of(path)?.clone(), this.inclusion(path).clone())))
                    .collect();
                let request: Vec<(FileChange, Inclusion)> = files.clone();
                let link: Link = link.clone();
                let workdir: PathBuf = this.workdir.clone();
                let has_head: bool = this.has_head();
                let send: Task<Result<String>> = cx.background_executor().spawn(async move {
                    let lines: Vec<FileLines> = request
                        .iter()
                        .filter_map(|(change, inclusion)| lines_for_ide(&workdir, change, inclusion, has_head))
                        .collect();
                    link.send(&Request { edits: Vec::new(), lines })
                });
                (files, send)
            }) else {
                return;
            };
            let result: Result<String> = send.await;
            let _ = this.update(cx, |this, cx| {
                this.send_task = None;
                match result {
                    Ok(request) => {
                        for (change, inclusion) in files {
                            // picked again meanwhile
                            if *this.inclusion(&change.path) != inclusion { continue; }
                            this.unsent.remove(&change.path);
                            this.sent.insert(change.path, request.clone());
                        }
                        let paths: FxHashSet<&str> =
                            this.status.changes.iter().map(|change| change.path.as_str()).collect();
                        this.unsent.retain(|path| paths.contains(path.as_str()));
                        this.send_lines(cx);
                    }
                    Err(error) => {
                        this.unsent.clear();
                        this.fail(&error, false, cx);
                    }
                }
            });
        }));
    }

    /// Assigns every change to its list and forgets choices about files that are gone.
    fn sort_changes(&mut self) {
        let is_ide_deciding: bool = self.shares_files();
        let changes: &[FileChange] = &self.status.changes;
        self.list_of_change = changes.iter().map(|change| self.changelists.list_of(change)).collect();
        self.included_by_default = changes
            .iter()
            .zip(&self.list_of_change)
            .filter(|(change, list)| {
                !is_ide_deciding
                    && change.kind != ChangeKind::Untracked
                    && self.changelists.lists.get(**list).is_some_and(|list| list.is_active)
            })
            .map(|(change, _)| change.path.clone())
            .collect();
        let paths: FxHashSet<&str> = changes.iter().map(|change| change.path.as_str()).collect();
        self.inclusions.retain(|path, _| paths.contains(path.as_str()));
    }

    pub fn inclusion(&self, path: &str) -> &Inclusion {
        // the IDE and the folders pick it along with the others
        if self.change_of(path).is_some_and(|change| !change.is_committable()) { return &Inclusion::None; }
        match self.inclusions.get(path) {
            Some(inclusion) => inclusion,
            None if self.included_by_default.contains(path) => &Inclusion::All,
            None => &Inclusion::None,
        }
    }

    pub fn include(&mut self, paths: impl IntoIterator<Item = String>, inclusion: &Inclusion, cx: &mut Context<Self>) {
        let paths: Vec<String> = paths.into_iter().collect();
        let part: &str = match inclusion {
            Inclusion::None => "Leave out",
            Inclusion::Rows(_) => "Pick lines of",
            Inclusion::All => "Pick",
        };
        let more: String = if paths.len() > 5 { format!(" and {} more", paths.len() - 5) } else { String::new() };
        logs::action(format_args!("{part} {}{more}", paths[..paths.len().min(5)].join(", ")));
        let is_linked: bool = self.changelists.live.is_some();
        let is_sharing_files: bool = self.shares_files();
        for path in paths {
            if is_linked && (is_sharing_files || self.included_by_default.contains(&path)) {
                self.unsent.insert(path.clone());
            }
            self.inclusions.insert(path, inclusion.clone());
        }
        self.send_lines(cx);
        cx.notify();
    }

    /// Lines left out of a commit stay out of the next one until they are picked.
    pub fn forget_committed(&mut self, committed: &[(FileChange, Inclusion)], cx: &mut Context<Self>) {
        cx.emit(ModelEvent::Committed);
        let is_sharing_files: bool = self.shares_files();
        for (change, inclusion) in committed {
            if is_sharing_files {
                // the IDE would check again what is left of the file
                self.unsent.insert(change.path.clone());
            }
            if *inclusion == Inclusion::All {
                self.inclusions.remove(&change.path);
            } else {
                self.inclusions.insert(change.path.clone(), Inclusion::None);
            }
        }
        self.send_lines(cx);
        cx.notify();
    }

    pub fn change_of(&self, path: &str) -> Option<&FileChange> {
        let changes: &[FileChange] = &self.status.changes;
        changes.binary_search_by(|change| change.path.as_str().cmp(path)).ok().map(|index| &changes[index])
    }

    pub fn edit_changelists(&mut self, edits: &[Edit], cx: &mut Context<Self>) {
        let Some(store) = self.repository.as_ref().map(|repository| repository.store.clone()) else { return };
        let is_activating: bool = edits.iter().any(|edit| matches!(edit, Edit::Activate { .. }));
        logs::action(format_args!("Edit the changelists: {edits:?}"));
        let mut every: Vec<Edit> =
            if is_activating { self.changelists.settle(&self.status.changes) } else { Vec::new() };
        every.extend_from_slice(edits);
        let result: Result<Changelists> = store.edit(&every);
        self.set_changelists(result, cx);
    }

    /// Moves a list to the place of another one.
    pub fn move_changelist(&mut self, moved: &str, target: &str, cx: &mut Context<Self>) {
        let Some(store) = self.repository.as_ref().map(|repository| repository.store.clone()) else { return };
        let mut ids: Vec<String> = self.changelists.lists.iter().map(|list| list.id.clone()).collect();
        let position = |id: &str| ids.iter().position(|other| other == id);
        let (Some(from), Some(to)) = (position(moved), position(target)) else { return };
        if from == to { return; }
        let id: String = ids.remove(from);
        ids.insert(to, id);
        let result: Result<Changelists> = store.reorder(&ids);
        self.set_changelists(result, cx);
    }

    fn set_changelists(&mut self, result: Result<Changelists>, cx: &mut Context<Self>) {
        match result {
            Ok(changelists) => {
                let is_queued: bool = changelists.source == Source::IdeOpen && self.changelists.pending == 0;
                self.changelists = changelists;
                self.sort_changes();
                if is_queued {
                    self.notice(
                        tr("The project is open in a JetBrains IDE. The change shows here now and will be written once the IDE closes the project."),
                        false,
                        cx,
                    );
                }
            }
            Err(error) => self.fail(&error, false, cx),
        }
        cx.emit(ModelEvent::StatusChanged);
        cx.notify();
    }

    pub fn fail(&mut self, error: &anyhow::Error, is_asked: bool, cx: &mut Context<Self>) {
        let error: SharedString = format!("{error:#}").into();
        match Problem::of(&error) {
            Some(problem) => cx.emit(ModelEvent::Failed { problem, error, is_asked }),
            None => self.notice(error, true, cx),
        }
    }

    pub fn notice(&mut self, message: impl Into<SharedString>, is_error: bool, cx: &mut Context<Self>) {
        cx.emit(ModelEvent::Notice { message: message.into(), is_error });
    }

    /// Resolves conflicts with the whole version of a side.
    pub fn accept_side(&mut self, paths: Vec<String>, is_yours: bool, cx: &mut Context<Self>) {
        // a rebase replays your commits onto the other branch, which swaps the sides
        let is_ours: bool = is_yours != (self.status.operation == Some(Operation::Rebase));
        let side: Side = if is_ours { Side::Ours } else { Side::Theirs };
        self.execute(later("Resolving…"), None, move |workdir| command::accept_side(workdir, side, &paths), cx).detach();
    }

    /// Runs a repository change in the background, then refreshes everything.
    pub fn execute(
        &mut self,
        label: impl Into<SharedString>,
        success: Option<SharedString>,
        job: impl FnOnce(&Path) -> Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if self.busy.is_some() {
            self.notice(tr("Another Git operation is still running"), true, cx);
            return Task::ready(false);
        }
        let label: SharedString = label.into();
        let started: Instant = Instant::now();
        logs::info(format_args!("{label} · {}", self.name));
        self.busy = Some(label.clone());
        let asker: Option<Asker> = Asker::last();
        cx.emit(ModelEvent::Activity);
        cx.notify();
        let workdir: PathBuf = self.workdir.clone();
        let work: Task<Result<()>> = cx.background_executor().spawn(async move { submodules::moving_along(&workdir, || job(&workdir)) });
        cx.spawn(async move |this, cx| {
            let result: Result<()> = work.await;
            let is_ok: bool = result.is_ok();
            let end: &str = if is_ok { "done" } else { "failed" };
            logs::info(format_args!("{label} {end} · {} ms", started.elapsed().as_millis()));
            let _ = this.update(cx, |this, cx| {
                if is_ok && this.is_pushing() {
                    cx.emit(ModelEvent::Pushed);
                }
                if let Some(asker) = asker.filter(|_| !is_ok) {
                    asker.answer(Cue::Refused, cx);
                }
                this.busy = None;
                cx.emit(ModelEvent::Activity);
                match (result, success) {
                    (Err(error), _) => this.fail(&error, true, cx),
                    (Ok(()), Some(success)) => this.notice(success, false, cx),
                    (Ok(()), None) => {}
                }
                this.reload(cx);
                cx.notify();
            });
            is_ok
        })
    }

    /// Changes files at the request of the user, without waiting for Git. `done` gets what `job` returned.
    fn change_files<T: Send + 'static>(
        &mut self,
        label: &'static str,
        job: impl FnOnce(&Path) -> Result<T> + Send + 'static,
        done: impl FnOnce(T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.file_job.is_some() {
            self.notice(tr("Other files are still being changed"), true, cx);
            return;
        }
        logs::info(format_args!("{label} · {}", self.name));
        self.file_job = Some(label.into());
        cx.emit(ModelEvent::Activity);
        let workdir: PathBuf = self.workdir.clone();
        let work: Task<Result<T>> = cx.background_executor().spawn(async move { job(&workdir) });
        cx.spawn(async move |this, cx| {
            let result: Result<T> = work.await;
            let _ = this.update(cx, |this, cx| {
                this.file_job = None;
                cx.emit(ModelEvent::Activity);
                match result {
                    Ok(value) => done(value, cx),
                    Err(error) => this.fail(&error, false, cx),
                }
                this.load_status(cx);
            });
        })
        .detach();
    }

    /// Makes an empty file, or a folder, in a directory given with a trailing slash.
    pub fn create_entry(&mut self, directory: String, name: String, is_folder: bool, cx: &mut Context<Self>) {
        self.change_files(
            if is_folder { later("Creating the folder…") } else { later("Creating the file…") },
            move |workdir| match is_folder {
                true => filesystem::create_folder(workdir, &directory, &name),
                false => filesystem::create_file(workdir, &directory, &name),
            },
            move |path, cx| {
                cx.emit(ModelEvent::Created(vec![path.clone()]));
                if !is_folder {
                    // ready to be written
                    cx.emit(ModelEvent::OpenAt(Document::File { path }, 0));
                }
            },
            cx,
        );
    }

    pub fn rename_entry(&mut self, path: String, name: String, cx: &mut Context<Self>) {
        let from: String = path.clone();
        self.change_files(
            later("Renaming…"),
            move |workdir| filesystem::rename(workdir, &path, &name),
            move |to, cx| cx.emit(ModelEvent::Moved { from, to: Some(to) }),
            cx,
        );
    }

    pub fn delete_entries(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let added: Vec<String> = self.added_among(&paths);
        self.change_files(
            later("Deleting…"),
            move |workdir| {
                let files: Vec<PathBuf> = paths.iter().map(|path| native_path(workdir, path)).collect();
                shell::recycle(&files)?;
                forget_added(workdir, &added);
                Ok(paths)
            },
            |paths, cx| paths.into_iter().for_each(|from| cx.emit(ModelEvent::Moved { from, to: None })),
            cx,
        );
    }

    /// Same, for files only, with the folders that they leave empty.
    pub fn delete_files(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let added: Vec<String> = self.added_among(&paths);
        self.change_files(
            later("Deleting…"),
            move |workdir| {
                filesystem::delete_files(workdir, &paths)?;
                forget_added(workdir, &added);
                Ok(paths)
            },
            |paths, cx| paths.into_iter().for_each(|from| cx.emit(ModelEvent::Moved { from, to: None })),
            cx,
        );
    }

    /// Files that Git follows without any commit that has them, among some files and folders.
    fn added_among(&self, paths: &[String]) -> Vec<String> {
        let is_among = |added: &str| paths.iter().any(|path| added == path || path.ends_with('/') && added.starts_with(path.as_str()));
        self.status
            .changes
            .iter()
            .filter(|change| change.kind == ChangeKind::Added && is_among(&change.path))
            .map(|change| change.path.clone())
            .collect()
    }

    /// Puts the files of the clipboard in a directory.
    pub fn paste_files(&mut self, directory: String, cx: &mut Context<Self>) {
        let names: CopyNames = appearance(cx).copy_names;
        self.change_files(
            later("Pasting files…"),
            move |workdir| {
                let copied: Copied = shell::copied_files().context(later("There is no file in the clipboard"))?;
                let pasted: Vec<Pasted> = filesystem::paste(workdir, &copied.paths, &directory, copied.is_cut, names)?;
                if copied.is_cut {
                    shell::forget_files();
                }
                Ok(pasted)
            },
            Self::tell_pasted,
            cx,
        );
    }

    /// Copies files and folders beside themselves.
    pub fn duplicate_entries(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let names: CopyNames = appearance(cx).copy_names;
        self.change_files(
            later("Duplicating files…"),
            move |workdir| filesystem::duplicate(workdir, &paths, names),
            Self::tell_pasted,
            cx,
        );
    }

    /// Puts files dropped by the user in a directory.
    pub fn drop_files(&mut self, paths: Vec<PathBuf>, directory: String, is_move: bool, cx: &mut Context<Self>) {
        let names: CopyNames = appearance(cx).copy_names;
        self.change_files(
            if is_move { later("Moving files…") } else { later("Copying files…") },
            move |workdir| filesystem::paste(workdir, &paths, &directory, is_move, names),
            Self::tell_pasted,
            cx,
        );
    }

    fn tell_pasted(pasted: Vec<Pasted>, cx: &mut Context<Self>) {
        let mut created: Vec<String> = Vec::with_capacity(pasted.len());
        for Pasted { path, from } in pasted {
            if let Some(from) = from {
                cx.emit(ModelEvent::Moved { from, to: Some(path.clone()) });
            }
            created.push(path);
        }
        cx.emit(ModelEvent::Created(created));
    }

    pub fn git(&mut self, label: impl Into<SharedString>, args: &[&str], cx: &mut Context<Self>) {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let is_push: bool = args.first().is_some_and(|command| command == "push");
        let task: Task<bool> = self.execute(
            label,
            None,
            move |workdir| {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                command::run(workdir, &args).map(drop)
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            // it can have deleted a tag
            if task.await && is_push {
                let _ = this.update(cx, Self::look_at_tags);
            }
        })
        .detach();
    }

    /// Same as `execute` for what goes over the network, once nothing else does.
    fn execute_remotely(
        &mut self,
        label: &'static str,
        success: Option<SharedString>,
        job: impl FnOnce(&Path) -> Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let remotes: Arc<Mutex<()>> = self.remotes.clone();
        self.execute(
            label,
            success,
            move |workdir| {
                let _turn = remotes.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                job(workdir)
            },
            cx,
        )
    }

    fn bring(&mut self, label: &'static str, job: impl FnOnce(&Path) -> Result<()> + Send + 'static, cx: &mut Context<Self>) {
        let task: Task<bool> = self.execute_remotely(label, None, job, cx);
        cx.spawn(async move |this, cx| {
            if task.await {
                let _ = this.update(cx, |this, cx| {
                    this.remotes_answered(true);
                    this.look_at_tags(cx);
                });
            }
        })
        .detach();
    }

    pub fn fetch(&mut self, cx: &mut Context<Self>) {
        self.bring(FETCHING, |workdir| command::run(workdir, &["fetch", "--all", "--prune"]).map(drop), cx);
    }

    pub fn fetch_from(&mut self, remote: &str, cx: &mut Context<Self>) {
        let remote: String = remote.to_owned();
        let job = move |workdir: &Path| command::run(workdir, &["fetch", "--prune", "--", &remote]).map(drop);
        self.execute_remotely(FETCHING, None, job, cx).detach();
    }

    /// Last commit of the current branch that is on the server, as of the last fetch.
    pub fn pushed(&self) -> Option<ObjectId> {
        let name: &str = self.status.upstream.as_deref()?;
        self.snapshot.refs.find(RefKind::Remote, name).map(|reference| reference.target)
    }

    pub fn pull(&mut self, cx: &mut Context<Self>) {
        let mode: PullMode = appearance(cx).pull;
        self.bring(PULLING, move |workdir| pull::pull(workdir, mode), cx);
    }

    /// Pushes what the user saw and picked. Without any branch, the server already has its commits.
    pub fn send(&mut self, branch: Option<String>, place: Destination, tags: Vec<String>, cx: &mut Context<Self>) {
        let count: String = counted(tags.len(), "1 tag", "{count} tags");
        let success: String = match &branch {
            Some(branch) if tags.is_empty() => text!("Pushed {branch}", branch),
            Some(branch) => text!("Pushed {branch} and {count}", branch, count),
            None => text!("Pushed {count}", count),
        };
        let (remote, sent): (String, Vec<String>) = (place.remote.clone(), tags.clone());
        let job = move |workdir: &Path| {
            push::send(workdir, &place.remote, branch.as_deref().map(|branch| (branch, &place)), &tags)
        };
        let task: Task<bool> = self.execute_remotely(PUSHING, Some(success.into()), job, cx);
        self.after_push(task, remote, sent, cx);
    }

    /// Downloads the submodules whose folder is still empty.
    pub fn download_submodules(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<String> = self.missing_submodules.clone();
        let job = move |workdir: &Path| submodules::download(workdir, &paths);
        self.execute_remotely(later("Cloning the submodules…"), None, job, cx).detach();
    }

    pub fn push_tag(&mut self, name: &str, remote: &str, cx: &mut Context<Self>) {
        let success: SharedString = text!("Pushed {name}", name).into();
        let (remote, tags): (String, Vec<String>) = (remote.to_owned(), vec![name.to_owned()]);
        let (place, sent): (String, Vec<String>) = (remote.clone(), tags.clone());
        let job = move |workdir: &Path| push::send(workdir, &remote, None, &tags);
        let task: Task<bool> = self.execute_remotely(PUSHING, Some(success), job, cx);
        self.after_push(task, place, sent, cx);
    }

    /// Whether a remote has the commit, as of the last fetch.
    pub fn is_pushed(&self, id: &ObjectId) -> bool {
        let tips: FxHashSet<ObjectId> =
            self.snapshot.refs.of_kind(RefKind::Remote).map(|reference| reference.target).collect();
        if self.snapshot.is_in_any(&tips, id) { return true; }
        // a history filtered by branches does not show every remote one
        let ahead: usize = self.status.ahead as usize;
        self.pushed().is_some() && self.line_down_to(id).is_some_and(|line| line.len() > ahead)
    }

    fn line_down_to(&self, id: &ObjectId) -> Option<Vec<u32>> {
        self.snapshot.line(&self.snapshot.refs.head_target()?, id)
    }

    /// None when the commit cannot be rewritten: it is on another branch, or before a merge.
    pub fn line_to(&self, id: &ObjectId) -> Option<Line> {
        if self.status.operation.is_some() { return None; }
        let line: Vec<u32> = self.line_down_to(id)?;
        let commit = |index: u32| &self.snapshot.commits[index as usize];
        let parent: Option<ObjectId> =
            commit(*line.last()?).parents(&self.snapshot.extra_parents).first().map(|&parent| commit(parent).id);
        let commits: Vec<ObjectId> = line.iter().rev().map(|&index| commit(index).id).collect();
        let pushed: usize = commits.partition_point(|id| self.is_pushed(id));
        Some(Line { commits, parent, pushed })
    }

    /// What a force push takes from the server once the current branch only keeps the commits up to `kept`.
    pub fn force_push_over(&self, kept: Option<&ObjectId>) -> Option<ForcePush> {
        let (upstream, expected): (String, ObjectId) = (self.status.upstream.clone()?, self.pushed()?);
        let kept: ObjectId = kept.copied().unwrap_or(ObjectId::null(expected.kind()));
        let lost: Vec<(String, String)> = self
            .snapshot
            .missing_from(&kept, &expected)
            .into_iter()
            .map(|index| {
                let commit: &Commit = &self.snapshot.commits[index as usize];
                (commit.id.to_hex_with_len(8).to_string(), self.snapshot.subject(commit).to_owned())
            })
            .collect();
        // filtered out of the history
        let is_hidden: bool = self.snapshot.row_of(&expected).is_none() && self.snapshot.refs.head_target() == Some(kept);
        let count: usize = if is_hidden { self.status.behind as usize } else { lost.len() };
        (count > 0).then_some(ForcePush { upstream, expected, lost, count })
    }

    pub fn force_push(&mut self, push: ForcePush, cx: &mut Context<Self>) {
        let ForcePush { upstream, expected, .. } = push;
        let Some((remote, branch)) = self.snapshot.refs.split_remote(&upstream) else { return };
        let (remote, branch): (String, String) = (remote.to_owned(), branch.to_owned());
        let success: SharedString = text!("Force pushed to {upstream}", upstream).into();
        let job = move |workdir: &Path| rewrite::force_push(workdir, &remote, &branch, expected);
        self.execute_remotely(FORCE_PUSHING, Some(success), job, cx).detach();
    }

    /// Where the current branch can go back to, until what was rewritten is pushed with something else.
    pub fn backup(&self) -> Option<&Backup> {
        let branch: &str = self.snapshot.refs.current_branch().unwrap_or("HEAD");
        let head: ObjectId = self.snapshot.refs.head_target()?;
        let backup: &Backup = self.backups.get(branch).filter(|_| self.status.operation.is_none())?;
        let after: ObjectId = backup.after?;
        let is_last: bool = after == head || (self.snapshot.holds(&head, &after) && !self.is_pushed(&head));
        is_last.then_some(backup)
    }

    /// Whether the server has commits that the branch loses by going back to this one.
    pub fn loses_pushed(&self, id: &ObjectId) -> bool {
        self.pushed().is_some_and(|pushed| pushed != *id && self.snapshot.holds(&pushed, id))
    }

    /// Same for its backup.
    pub fn back_loses_pushed(&self) -> bool {
        let (Some(backup), Some(head)) = (self.backup(), self.snapshot.refs.head_target()) else { return false };
        self.is_pushed(&head) && !(backup.holds_after && backup.after == Some(head))
    }

    /// Keeps the message of the next commit for another day. It is written at once: this is a few bytes.
    pub fn keep_draft(&mut self, message: String) {
        if message == self.draft { return; }
        let Some(repository) = &self.repository else { return };
        let _ = draft::write(&repository.git_dir, &message).noted("Cannot keep the message of the commit");
        self.draft = message;
    }

    /// Runs what moves the current branch. True once it is done, false when it failed or stopped on conflicts.
    pub fn rewrite(
        &mut self,
        label: &'static str,
        job: impl FnOnce(&Path, &Path) -> Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        self.rewrite_with(label, None, |workdir, git_dir| job(workdir, git_dir).map(|()| Outcome::Done), cx)
    }

    /// Same one, for what can also stop on the way.
    pub fn rewrite_with(
        &mut self,
        label: &'static str,
        success: Option<&'static str>,
        job: impl FnOnce(&Path, &Path) -> Result<Outcome> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let Some(repository) = &self.repository else { return Task::ready(false) };
        let git_dir: PathBuf = repository.git_dir.clone();
        let (sender, outcome) = oneshot::channel();
        let job = move |workdir: &Path| {
            let _ = sender.send(job(workdir, &git_dir)?);
            Ok(())
        };
        let task: Task<bool> = self.execute(label, None, job, cx);
        cx.spawn(async move |this, cx| {
            if !task.await { return false; }
            let Ok(outcome) = outcome.await else { return false };
            let advice: Option<&'static str> = rewriting::advice(outcome);
            if let Some(text) = advice.or(success) {
                // conflicts already show over the changes, until they are gone
                let is_kept: bool = outcome == Outcome::Stashed;
                let _ = this.update(cx, |this, cx| this.notice(text, is_kept, cx));
            }
            !matches!(outcome, Outcome::Conflicts | Outcome::Stopped)
        })
    }

    pub fn has_head(&self) -> bool {
        self.snapshot.refs.head_target().is_some()
    }
}

/// Absolute path of a file, written the way Windows does.
pub fn native_path(workdir: &Path, path: &str) -> PathBuf {
    workdir.join(path.trim_end_matches('/').replace('/', std::path::MAIN_SEPARATOR_STR))
}

/// Every repository has this file, and it is among the first ones to go away with it.
/// Git would keep the ones that are deleted before any commit, and put them in the commit of a merge.
fn forget_added(workdir: &Path, added: &[String]) {
    let _ = command::run_on_paths(workdir, &["rm", "--cached", "--quiet", "--force", "--ignore-unmatch"], added)
        .noted("Git still follows deleted files");
}

fn has_head_file(git_dir: &Path) -> bool {
    git_dir.join("HEAD").is_file()
}

/// Whether the folder is not a repository anymore, once everything about it was deleted.
fn is_repository_gone(workdir: &Path, git_dir: &Path) -> bool {
    const PATIENCE: usize = 25;
    let is_there = || workdir.join(".git").exists();
    let was_inside: bool = git_dir.starts_with(workdir);
    if has_head_file(git_dir) && (was_inside || is_there()) { return false; }
    // files are deleted one by one
    for _ in 0..PATIENCE {
        if !is_there() { return true; }
        std::thread::sleep(WATCH_DELAY);
    }
    false
}

/// None when the file is not the one the IDE has: it will tell again once both are the same.
fn rows_picked_in_ide(workdir: &Path, change: &FileChange, lines: &PickedLines, has_head: bool) -> Option<Inclusion> {
    let PickedLines::Except { text, removed, added } = lines else { return None };
    if fingerprint(&std::fs::read(workdir.join(&change.path)).unwrap_or_default()) != *text { return None; }
    let diff: FileDiff = diff::read(workdir, &DiffSource::Worktree, change, has_head).ok()?;
    if !diff.is_divisible { return None; }
    let every: Vec<RowKey> = diff.rows.iter().filter_map(|row| row.key).collect();
    let numbers: LineNumbers = LineNumbers { removed: removed.clone(), added: added.clone() };
    let kept: Vec<RowKey> = diff.rows_without(&numbers).into_iter().collect();
    Some(Inclusion::None.with_rows(&every, &kept, true))
}

fn lines_for_ide(workdir: &Path, change: &FileChange, inclusion: &Inclusion, has_head: bool) -> Option<FileLines> {
    let lines: PickedLines = match inclusion {
        Inclusion::All => PickedLines::All,
        Inclusion::None => PickedLines::None,
        Inclusion::Rows(selection) => except(workdir, change, selection, has_head)?,
    };
    Some(FileLines { path: change.path.clone(), lines })
}

fn except(workdir: &Path, change: &FileChange, selection: &RowSelection, has_head: bool) -> Option<PickedLines> {
    let text: String = fingerprint(&std::fs::read(workdir.join(&change.path)).unwrap_or_default());
    let diff: FileDiff = diff::read(workdir, &DiffSource::Worktree, change, has_head).ok()?;
    let LineNumbers { removed, added } = diff.lines_without(selection);
    Some(PickedLines::Except { text, removed, added })
}

fn read_path_history(workdir: &Path, paths: &[String]) -> Result<PathHistory> {
    if let [path] = paths && !path.ends_with('/') && !workdir.join(path).is_dir() {
        return read_file_history(workdir, path);
    }
    let input: String = format!("--\n{}\n", paths.join("\n"));
    let output: Vec<u8> =
        command::read_with(workdir, &["--literal-pathspecs", "log", "--all", "--format=%H", "--stdin"], &input)?;
    let commits: FxHashSet<ObjectId> =
        output.split(|&byte| byte == b'\n').filter_map(|line| ObjectId::from_hex(line).ok()).collect();
    Ok(PathHistory { commits, names: FxHashMap::default() })
}

fn is_trusted(workdir: &Path, git: &gix::Repository) -> bool {
    let whole = |path: &Path| path.canonicalize().map_or_else(|_| path.to_owned(), without_verbatim_prefix);
    trust::is_trusted_in(workdir, &whole(git.git_dir()), &whole(git.common_dir()))
}

/// Commits of a single file, followed through its renames.
fn read_file_history(workdir: &Path, path: &str) -> Result<PathHistory> {
    let output: Vec<u8> = command::read(workdir, &[
        "--literal-pathspecs",
        "-c",
        "core.quotePath=false",
        "log",
        "--all",
        "--follow",
        "--name-only",
        "--format=%x00%H",
        "--",
        path,
    ])?;
    let mut history: PathHistory = PathHistory::default();
    for record in String::from_utf8_lossy(&output).split('\0') {
        let mut lines = record.lines().filter(|line| !line.is_empty());
        let Some(id) = lines.next().and_then(|line| ObjectId::from_hex(line.as_bytes()).ok()) else { continue };
        history.commits.insert(id);
        if let Some(name) = lines.next() {
            history.names.insert(id, name.to_owned());
        }
    }
    Ok(history)
}

/// `\\?\D:\x` confuses git and IDE path comparisons.
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(text) if !text.starts_with("UNC\\") => PathBuf::from(text),
        _ => path,
    }
}

/// New state of the plugin, or a request it is done with.
fn is_link_event(path: &Path, kind: EventKind) -> bool {
    path.ends_with("ide/state.json") || (kind.is_remove() && path.parent().is_some_and(|parent| parent.ends_with("requests")))
}

fn watch(
    workdir: &Path,
    git_dirs: &[&Path],
    changelists: &Path,
    sender: mpsc::UnboundedSender<Dirty>,
) -> Option<notify::RecommendedWatcher> {
    let git_dirs: Vec<PathBuf> = git_dirs
        .iter()
        .map(|path| path.canonicalize().map_or_else(|_| path.to_path_buf(), without_verbatim_prefix))
        .collect();
    let changelists: PathBuf = changelists.to_owned();
    // reading them again because of what they tell would never end
    let logs: Option<PathBuf> = logs::directory().map(Path::to_owned);
    let root: PathBuf = workdir.to_owned();
    let mut watched: Vec<PathBuf> = vec![workdir.to_owned()];
    watched.extend(git_dirs.iter().filter(|path| !path.starts_with(workdir)).cloned());
    let handler = move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        if event.kind.is_access() { return; }
        let mut dirty: Dirty = Dirty::default();
        if event.need_rescan() {
            // too much happened at once for the system to tell what
            dirty = Dirty { log: true, status: Touched::everything(), ide: true };
        }
        let is_edit: bool =
            event.kind.is_modify() && !matches!(event.kind, EventKind::Modify(ModifyKind::Name(_)));
        for path in &event.paths {
            if logs.as_ref().is_some_and(|logs| path.starts_with(logs)) { continue; }
            let inside: Option<&Path> = git_dirs.iter().find_map(|git_dir| path.strip_prefix(git_dir).ok());
            match inside {
                Some(inside) => {
                    let is_lock: bool = path.extension().is_some_and(|extension| extension == "lock");
                    if is_lock { continue; }
                    let first: String = inside.iter().next().map(|part| part.to_string_lossy().into_owned()).unwrap_or_default();
                    match first.as_str() {
                        "mx-git-viewer" => dirty.ide |= is_link_event(inside, event.kind),
                        // the directory itself, which can be deleted
                        "" if !is_edit => dirty.status = Touched::everything(),
                        "refs" | "packed-refs" | "HEAD" | "config" => {
                            // a fetch without anything new only locks the refs, which edits their directories
                            dirty.log |= !(is_edit && path.is_dir());
                        }
                        // one that comes, goes, or takes another branch
                        "worktrees" => {
                            let mut rest = inside.iter().skip(2);
                            let is_told: bool = match rest.next() {
                                None => !is_edit,
                                Some(name) => name == "HEAD" && rest.next().is_none(),
                            };
                            if is_told {
                                dirty.status = Touched::everything();
                            }
                        }
                        "index" | "MERGE_HEAD" | "CHERRY_PICK_HEAD" | "REVERT_HEAD" | "rebase-merge" | "rebase-apply"
                        | "info" => dirty.status = Touched::everything(),
                        _ => {}
                    }
                }
                None => {
                    let is_ide_noise: bool = path.components().any(|part| part.as_os_str() == ".idea") && *path != changelists;
                    if is_ide_noise { continue; }
                    match path.strip_prefix(&root) {
                        Ok(path) => dirty.status.add(path, is_edit),
                        Err(_) => dirty.status = Touched::everything(),
                    }
                }
            }
        }
        if dirty.log || !dirty.status.is_empty() || dirty.ide {
            let _ = sender.unbounded_send(dirty);
        }
    };
    let mut watcher: notify::RecommendedWatcher = notify::recommended_watcher(handler).ok()?;
    for path in watched {
        watcher.watch(&path, notify::RecursiveMode::Recursive).ok()?;
    }
    Some(watcher)
}
