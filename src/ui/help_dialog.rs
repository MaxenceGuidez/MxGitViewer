//! Tells what the icons and the colors stand for, with the drawings of the application itself.

use super::file_editor::paint_mark_sample;
use super::file_icons::{self, FileKind};
use super::graph_view::{NODE_RADIUS, paint_disc, paint_ring};
use super::host_logos::logo;
use super::licenses_page::LicensesPage;
use super::logs_page::LogsPage;
use super::merge_view::{MARKERS_ICON, PANES_ICON};
use super::paged_dialog;
use super::theme::*;
use super::widgets::{checkbox, empty_state, icon, ref_label};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, UniformListScrollHandle, Window, canvas, div, px, uniform_list,
};
use gpui_component::WindowExt as _;
use gpui_component::input::InputState;
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::git::line_changes::LineChangeKind;
use mx_git_viewer::git::status::ChangeKind;
use mx_git_viewer::git::hosts::Host;
use mx_git_viewer::language::{later, tr};
use std::ops::Range;

/// What the search finds the logs by, in lowercase.
const LOGS_WORDS: &str = later("logs log errors warnings crashes actions debug history of the application files folder day");
/// Same for the licenses.
const LICENSES_WORDS: &str = later("licenses license licence open source libraries copyright credits thanks authors fonts icons");

fn is_about(words: &str, query: &str) -> bool {
    query.split_whitespace().all(|word| words.contains(word) || tr(words).contains(word))
}

/// File types side by side.
const COLUMNS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Branches,
    Colors,
    Editor,
    Git,
    Files,
    Shortcuts,
    Logs,
    Licenses,
}

/// What a line is about, as it looks in the application.
#[derive(Clone, Copy)]
enum Sample {
    /// Labels over each other.
    Refs(&'static [Color]),
    Icon(&'static str, Color),
    /// Logos of the sites that host repositories.
    Hosts,
    Commit,
    CurrentCommit,
    /// Color of the name of a file that changed.
    Change(ChangeKind),
    Text(Color),
    Background(Color),
    /// Half as strong.
    Faded(Color),
    Tint(Tint),
    Mark(LineChangeKind),
    Guide,
    Box { is_checked: bool, is_partial: bool },
    Keys(&'static [&'static str]),
    /// What does it outside of the application.
    Command(&'static str),
    Nothing,
}

struct Topic {
    sample: Sample,
    name: &'static str,
    text: &'static str,
}

struct Section {
    title: &'static str,
    topics: &'static [Topic],
}

const fn topic(sample: Sample, name: &'static str, text: &'static str) -> Topic {
    Topic { sample, name, text }
}

const BRANCHES: &[Section] = &[
    Section {
        title: "Labels of a commit",
        topics: &[
            topic(Sample::Refs(&[YELLOW]), "HEAD", "Where you are: the next commit goes after this one"),
            topic(Sample::Refs(&[REF_GREEN]), "Local branch", "It is on this computer"),
            topic(Sample::Refs(&[PURPLE]), "Remote branch", "It is on the server, as it was when you last fetched"),
            topic(Sample::Refs(&[TAG_BLUE]), "Tag", "A name that stays on its commit, such as a version. The server has it too"),
            topic(Sample::Refs(&[TAG_GREY]), "Local tag or stash", "It is only on this computer"),
            topic(
                Sample::Refs(&[PURPLE, REF_GREEN]),
                "Local and remote",
                "Both are on the same commit, there is nothing to pull or push",
            ),
            topic(Sample::Refs(&[PURPLE, REF_GREEN, YELLOW]), "Current and remote", "The same, for the branch you are on"),
        ],
    },
    Section {
        title: "Lists of branches",
        topics: &[
            topic(Sample::Icon("tag", YELLOW), "Current branch", "The one you are on"),
            topic(Sample::Icon("star", YELLOW), "Main branch", "The one named main or master, when you are on another"),
            topic(Sample::Icon("git-branch", TEXT_DIM), "Other branch", ""),
            topic(Sample::Icon("tag", TAG_BLUE), "Tag", "The server has it too"),
            topic(Sample::Icon("tag", TAG_GREY), "Local tag", "It is only on this computer"),
            topic(Sample::Icon("folders", YELLOW), "Worktree on screen", "Folder of the repository that you are looking at, with its branch"),
            topic(Sample::Icon("folders", TEXT_DIM), "Other worktree", "Another folder of the same repository. Double click to open it"),
            topic(Sample::Icon("server", TEXT_DIM), "Remotes", "Servers of the repository: add, change or remove them"),
            topic(Sample::Hosts, "Site", "Where the repository is. The other servers have the icon of a folder"),
            topic(Sample::Icon("folder", FOLDER), "Folder", "Branches whose names start the same, such as feature/"),
            topic(Sample::Icon("folder-git-2", FOLDER), "Repository", "Folder that is a repository, or a submodule of this one"),
        ],
    },
    Section {
        title: "Graph of the history",
        topics: &[
            topic(Sample::Commit, "Commit", "Lines lead to the ones it comes from. Their colors only tell the lines apart"),
            topic(
                Sample::CurrentCommit,
                "Where you are",
                "Uncommitted changes, or the current commit when there are none. Its message is in bold",
            ),
            topic(Sample::Background(IN_HEAD), "Tinted row", "The current branch contains this commit"),
            topic(Sample::Text(TEXT_FAINT), "Faint message", "A merge, which joins two branches"),
        ],
    },
];

const GIT: &[Section] = &[
    Section {
        title: "Basics",
        topics: &[
            topic(
                Sample::Command("git init"),
                "Repository",
                "A folder whose history Git keeps, in its hidden .git folder",
            ),
            topic(
                Sample::Command("git commit"),
                "Commit",
                "A snapshot of your files, with a message. The history is made of them",
            ),
            topic(Sample::Nothing, "Hash", "Identifier of a commit. Its first characters are enough, such as 1e8ba15f"),
            topic(
                Sample::Command("git branch"),
                "Branch",
                "A name on the last commit of a line of work, which moves with each new one",
            ),
            topic(Sample::Nothing, "HEAD", "Where you are: the next commit goes after this one"),
            topic(
                Sample::Command("git checkout"),
                "Checkout",
                "Puts your files as they are on a branch or in a commit",
            ),
            topic(
                Sample::Nothing,
                "Detached HEAD",
                "You are on a commit without any branch. Create one there before you commit, or that work gets lost",
            ),
            topic(
                Sample::Command("git worktree add"),
                "Worktree",
                "Another folder of the same repository, on another branch: work on both without going back and forth",
            ),
            topic(Sample::Command("git tag"), "Tag", "A name that stays on its commit, such as a version"),
            topic(
                Sample::Command("git tag --annotate"),
                "Annotated tag",
                "A tag with a message, who made it and when. The details of its commit show them",
            ),
            topic(
                Sample::Command("git blame"),
                "Blame",
                "Who last changed each line of a file, and in which commit. JetBrains calls it Annotate",
            ),
        ],
    },
    Section {
        title: "Before a commit",
        topics: &[
            topic(Sample::Command("git diff"), "Diff", "What changed between two versions"),
            topic(Sample::Nothing, "Untracked", "New file that Git does not follow yet. Unversioned means the same"),
            topic(
                Sample::Command("git add"),
                "Index, staged",
                "What is ready for the next commit. Here, the boxes of the changes take care of it",
            ),
            topic(Sample::Nothing, ".gitignore", "File that lists what Git leaves out"),
            topic(
                Sample::Nothing,
                "Changelist",
                "Group of changes to commit apart from the others. It comes from JetBrains, not from Git",
            ),
            topic(Sample::Command("git stash"), "Stash", "Puts your changes aside, to bring them back later"),
        ],
    },
    Section {
        title: "With the server",
        topics: &[
            topic(
                Sample::Command("git remote"),
                "Remote",
                "Copy of the repository on a server. The first one is named origin, and there can be others",
            ),
            topic(Sample::Command("git clone"), "Clone", "Copies a whole repository from a server"),
            topic(
                Sample::Command("git submodule"),
                "Submodule",
                "Another repository inside of this one, which follows one of its commits. Its own changes are committed in there",
            ),
            topic(
                Sample::Command("git fetch"),
                "Fetch",
                "Reads what is new on the server, without touching your files. It also runs by itself, about once a minute",
            ),
            topic(Sample::Command("git pull"), "Pull", "Fetches, then brings what is new into your branch"),
            topic(Sample::Command("git push"), "Push", "Shows your commits and your tags that the server does not have, then sends the ones you want"),
            topic(
                Sample::Nothing,
                "Pull request",
                "Asks to add a branch to the main one, on a site such as GitHub, once others have read it. GitLab calls it \
                 Merge request",
            ),
            topic(Sample::Nothing, "Upstream", "Branch of the server that yours pulls from and pushes to"),
            topic(
                Sample::Command("git push --force-with-lease"),
                "Force push",
                "Replaces the branch of the server with yours, after its commits were rewritten. Refused when someone \
                 pushed there meanwhile",
            ),
        ],
    },
    Section {
        title: "Undo",
        topics: &[
            topic(
                Sample::Command("git restore"),
                "Rollback",
                "Brings files back to the last commit. Your versions go to the recycle bin. JetBrains gave it this name",
            ),
            topic(
                Sample::Command("git revert"),
                "Revert",
                "Adds a commit that does the opposite of another one. Only that one is undone, the later ones stay",
            ),
            topic(
                Sample::Command("git reset --soft HEAD~1"),
                "Undo commit",
                "Takes the last commit away and keeps its changes, to commit them again",
            ),
            topic(
                Sample::Command("git reset --soft"),
                "Reset, keep changes",
                "Moves the branch back to a commit. What the later ones changed waits to be committed again",
            ),
            topic(
                Sample::Command("git reset --mixed"),
                "Mixed reset",
                "The same with nothing staged, which makes no difference here",
            ),
            topic(
                Sample::Command("git reset --hard"),
                "Reset, discard changes",
                "Moves the branch back to a commit. What the later ones changed is lost, and so is what is not committed",
            ),
        ],
    },
    Section {
        title: "Rewrite commits",
        topics: &[
            topic(
                Sample::Command("git rebase -i"),
                "Interactive rebase",
                "Goes through your last commits again, to reword, join, move or drop them",
            ),
            topic(Sample::Command("git commit --amend"), "Reword", "Changes the message of a commit, and nothing else"),
            topic(
                Sample::Nothing,
                "Edit, in a rebase",
                "Stops the rebase after a commit, to change its files. Continue puts your changes in it and goes on",
            ),
            topic(Sample::Nothing, "Squash", "Joins a commit with the one before it, and keeps both messages"),
            topic(Sample::Nothing, "Fixup", "The same without its message, for a small fix"),
            topic(Sample::Nothing, "Drop", "Takes a commit away, with everything it changed"),
            topic(
                Sample::Command("git reset --keep"),
                "Undo last rewrite",
                "Brings back the commits as they were before the last rebase, undo or reset",
            ),
        ],
    },
    Section {
        title: "Bring work together",
        topics: &[
            topic(
                Sample::Command("git merge"),
                "Merge",
                "Brings another branch into yours, with a commit that joins both",
            ),
            topic(
                Sample::Command("git merge --squash"),
                "Squash and merge",
                "Brings everything from another branch as a single commit, with one message",
            ),
            topic(
                Sample::Command("git rebase"),
                "Rebase",
                "Takes your commits and puts them after the ones of another branch, for a history in one line",
            ),
            topic(
                Sample::Command("git cherry-pick"),
                "Cherry-pick",
                "Copies a single commit of another branch into yours",
            ),
            topic(
                Sample::Command("git diff main...topic"),
                "Compare",
                "Shows the commits that only one of two branches has, and the files that changed since both parted",
            ),
            topic(
                Sample::Command("git format-patch"),
                "Patch",
                "File with the changes of a commit, or yours, to send them without a server and apply them elsewhere",
            ),
        ],
    },
    Section {
        title: "Conflicts",
        topics: &[
            topic(
                Sample::Nothing,
                "Conflict",
                "Both sides changed the same lines, so Git waits for you to choose. A merge, a rebase, a cherry-pick, a revert or a stash can bring some",
            ),
            topic(Sample::Command("git checkout --ours"), "Yours", "What your commits have. A rebase swaps ours and theirs for Git, not here"),
            topic(Sample::Command("git checkout --theirs"), "Theirs", "What the other branch or commit has"),
            topic(
                Sample::Nothing,
                "Result",
                "The file itself, between both. A conflict shows the original lines there until you accept a side or write yours",
            ),
            topic(
                Sample::Command("<<<<<<< ======= >>>>>>>"),
                "Markers",
                "What Git writes around both versions of a conflict. They stay in the file until you choose",
            ),
            topic(
                Sample::Icon("wrench", GREEN),
                "Resolve",
                "At the top of the window, with the number of files in conflict. Opens the next one",
            ),
            topic(
                Sample::Command("git add"),
                "Mark as resolved",
                "Tells Git that you are done with a file. Once they all are, Continue ends the merge",
            ),
            topic(
                Sample::Nothing,
                "In the meantime",
                "You can fetch, create a branch and push what is already committed. The rest waits for Continue or Abort",
            ),
            topic(Sample::Command("git checkout --merge"), "Start over", "Brings back every conflict of a file"),
            topic(
                Sample::Icon("circle-play", GREEN),
                "Continue",
                "Takes the place of Resolve once no conflict is left. Makes the commit of the merge, or goes on with the rebase",
            ),
            topic(Sample::Command("git merge --abort"), "Abort", "Gives up, and brings your files back as they were before"),
        ],
    },
];

const COLORS: &[Section] = &[
    Section {
        title: "Text: name of a file",
        topics: &[
            topic(Sample::Text(TEXT), "Unchanged", "The same as in the last commit"),
            topic(Sample::Change(ChangeKind::Modified), "Modified", "Its content or its name changed"),
            topic(Sample::Change(ChangeKind::Added), "Added", "New, and already followed by Git"),
            topic(Sample::Change(ChangeKind::Untracked), "Untracked", "New, and not followed by Git yet"),
            topic(Sample::Change(ChangeKind::Deleted), "Deleted", "It is not there anymore"),
            topic(Sample::Change(ChangeKind::Conflicted), "Conflicted", "Both sides of a merge changed it, you have to choose"),
            topic(Sample::Text(IGNORED), "Ignored", "Git leaves it out, because of a .gitignore"),
        ],
    },
    Section {
        title: "Text: menus and buttons",
        topics: &[topic(
            Sample::Text(EXPERT),
            "Pink",
            "Changes commits or tags that are already on the server. Only in the expert interface",
        )],
    },
    Section {
        title: "Background: tabs, banners and rows",
        topics: &[
            topic(Sample::Background(ORANGE_ACTIVE), "Orange", "This file is outside of the repository"),
            topic(Sample::Tint(BLUE_TINT), "Tinted banner", "Both sides of the diff are the same"),
            topic(Sample::Background(IN_HEAD), "Faint tint", "In the history, the current branch contains this commit"),
            topic(Sample::Background(SELECTION), "Strong tint", "Selected"),
            topic(Sample::Background(SELECTION_INACTIVE), "Grey", "Selected, while you are working somewhere else"),
        ],
    },
    Section {
        title: "Background: lines of a diff",
        topics: &[
            topic(Sample::Background(DIFF_ADDED), "Green", "Added lines"),
            topic(Sample::Background(DIFF_REMOVED), "Red", "Removed lines"),
            topic(Sample::Background(DIFF_CHANGED), "Blue", "Changed lines"),
            topic(Sample::Background(DIFF_CHANGED_WORD), "Bright blue", "What changed in the line"),
            topic(Sample::Background(DIFF_EMPTY), "Grey", "The other side has lines that are not here"),
            topic(Sample::Faded(DIFF_CHANGED), "Paler", "Lines left out of the next commit"),
        ],
    },
    Section {
        title: "Background: lines of a file in conflict",
        topics: &[
            topic(Sample::Background(CONFLICT), "Red", "Conflict that waits for your choice"),
            topic(Sample::Background(CONFLICT_WORD), "Bright red", "What differs between yours and theirs"),
            topic(Sample::Background(RESOLVED), "Green", "Conflict that you resolved, and the side that you accepted"),
            topic(Sample::Background(DIFF_CHANGED), "Blue", "Changed by one side only, already in the result"),
        ],
    },
    Section {
        title: "Background: search",
        topics: &[
            topic(Sample::Background(FOUND_CURRENT), "Strong tint", "The result you are on"),
            topic(Sample::Background(FOUND), "Other tint", "Other results"),
        ],
    },
];

const EDITOR: &[Section] = &[
    Section {
        title: "Beside the line numbers",
        topics: &[
            topic(Sample::Mark(LineChangeKind::Added), "Added lines", "Click a mark to see the old lines or to bring them back"),
            topic(Sample::Mark(LineChangeKind::Modified), "Modified lines", ""),
            topic(Sample::Mark(LineChangeKind::Deleted), "Deleted lines", "They were between these two lines"),
            topic(Sample::Icon("chevron-down", TEXT_DIM), "Open block", "Click to fold it"),
            topic(Sample::Icon("chevron-right", TEXT_DIM), "Folded block", "Click to open it"),
            topic(Sample::Guide, "Vertical line", "Goes from the start to the end of a block"),
        ],
    },
    Section {
        title: "Blame",
        topics: &[
            topic(
                Sample::Icon("user-round-pen", TEXT_DIM),
                "Show blame",
                "Beside the text of a file, or both sides of a diff: when each line last changed, and by whom",
            ),
            topic(Sample::Tint(BLAME_LATEST), "Strong tint", "Lines of the latest commits. The older a commit, the fainter"),
            topic(Sample::Background(SELECTION), "Bright tint", "Lines of the commit under the mouse. Click to see it in the history"),
            topic(Sample::Nothing, "Nothing", "Lines that are not committed yet"),
        ],
    },
    Section {
        title: "What goes into the next commit",
        topics: &[
            topic(Sample::Box { is_checked: true, is_partial: false }, "Checked", "All of it. In a diff, the large box is for the whole block"),
            topic(Sample::Box { is_checked: true, is_partial: true }, "Dash", "Only some of its lines"),
            topic(Sample::Box { is_checked: false, is_partial: false }, "Empty", "Nothing of it"),
        ],
    },
    Section {
        title: "Tabs",
        topics: &[
            topic(Sample::Icon("diff-arrows", TEXT_DIM), "Diff", "Tab that compares two versions of a file"),
            topic(Sample::Icon("view-editor", TEXT_DIM), "Editor", "Text of a file that also has a preview"),
            topic(Sample::Icon("view-split", TEXT_DIM), "Editor and preview", "Both, side by side"),
            topic(Sample::Icon("view-preview", TEXT_DIM), "Preview", "The page or the picture"),
        ],
    },
    Section {
        title: "File in conflict",
        topics: &[
            topic(Sample::Icon(PANES_ICON, TEXT_DIM), "Three panes", "Yours, the result and theirs side by side"),
            topic(Sample::Icon(MARKERS_ICON, TEXT_DIM), "Git markers", "The file as Git writes it, with <<<<<<< around the conflicts"),
            topic(Sample::Icon("rotate-ccw", TEXT_DIM), "Start over", "Brings back every conflict of the file"),
        ],
    },
];

const SHORTCUTS: &[Section] = &[
    Section {
        title: "Everywhere",
        topics: &[
            topic(Sample::Keys(&["F1"]), "Help", ""),
            topic(Sample::Keys(&["Alt+1"]), "Files", "Show or hide them"),
            topic(Sample::Keys(&["Alt+0"]), "Changes", "Show or hide them"),
            topic(Sample::Keys(&["Alt+9"]), "History", "Show or hide it"),
            topic(Sample::Keys(&["Ctrl+P"]), "Find files", ""),
            topic(Sample::Keys(&["F5"]), "Refresh", "Reads the files, the changes and the history on this computer again, as every Refresh button does. It runs by itself when something changes there. Only Fetch asks the server"),
            topic(Sample::Keys(&["Ctrl+Shift+M"]), "Switch interface", "Between the simple and the complete one. The expert one is in the settings"),
        ],
    },
    Section {
        title: "Open file or diff",
        topics: &[
            topic(Sample::Keys(&["Ctrl+F"]), "Search", "In the history when it has the focus, or when no file is open"),
            topic(Sample::Keys(&["F3", "Shift+F3"]), "Next or previous result", ""),
            topic(Sample::Keys(&["Ctrl+R"]), "Replace", ""),
            topic(Sample::Keys(&["Ctrl+S"]), "Save now", "Edits are saved by themselves after a short pause"),
            topic(Sample::Keys(&["Ctrl+W"]), "Close", "A middle click on a tab closes it too"),
        ],
    },
    Section {
        title: "Files and history",
        topics: &[
            topic(Sample::Keys(&["Ctrl", "Shift"]), "Select several files", "With a click, in the files and in the changes"),
            topic(Sample::Keys(&["Ctrl+A"]), "Select everything", "In the files"),
            topic(Sample::Keys(&["F2"]), "Rename", "In the files"),
            topic(Sample::Keys(&["Delete"]), "Delete", "In the files. They go to the recycle bin"),
            topic(Sample::Keys(&["Ctrl+C", "Ctrl+X", "Ctrl+V"]), "Copy, cut or paste", "In the files, also from and to the Explorer"),
            topic(Sample::Keys(&["Ctrl+D"]), "Duplicate", "In the files. The copy goes beside the original"),
            topic(Sample::Keys(&["Enter"]), "Open the change", "In the history of a file"),
        ],
    },
];

impl Page {
    const ALL: [Self; 8] = [
        Self::Branches,
        Self::Git,
        Self::Colors,
        Self::Editor,
        Self::Files,
        Self::Shortcuts,
        Self::Logs,
        Self::Licenses,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Git => tr("Words of Git"),
            Self::Branches => tr("Branches and history"),
            Self::Colors => tr("Colors"),
            Self::Files => tr("File types"),
            Self::Editor => tr("Editor and diffs"),
            Self::Shortcuts => tr("Shortcuts"),
            Self::Logs => tr("Logs"),
            Self::Licenses => tr("Licenses"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Git => "book-open",
            Self::Branches => "git-branch",
            Self::Colors => "palette",
            Self::Files => "files",
            Self::Editor => "square-pen",
            Self::Shortcuts => "keyboard",
            Self::Logs => "scroll-text",
            Self::Licenses => "scale",
        }
    }

    fn sections(self) -> &'static [Section] {
        match self {
            Self::Git => GIT,
            Self::Branches => BRANCHES,
            Self::Colors => COLORS,
            Self::Files | Self::Logs | Self::Licenses => &[],
            Self::Editor => EDITOR,
            Self::Shortcuts => SHORTCUTS,
        }
    }

    /// Width of the samples.
    fn sample_width(self) -> Pixels {
        match self {
            Self::Shortcuts | Self::Git => px(190.),
            _ => px(90.),
        }
    }
}

impl Section {
    /// Topics that a search in lowercase finds. The title counts for all of them.
    fn matching(&self, query: &str) -> Vec<&'static Topic> {
        let title: String = tr(self.title).to_lowercase();
        self.topics.iter().filter(|topic| topic.matches(&title, query)).collect()
    }
}

impl Topic {
    fn matches(&self, title: &str, query: &str) -> bool {
        let keys: &[&str] = match &self.sample {
            Sample::Keys(keys) => keys,
            Sample::Command(command) => std::slice::from_ref(command),
            _ => &[],
        };
        let words: String = format!("{title} {} {} {}", tr(self.name), tr(self.text), keys.join(" ")).to_lowercase();
        query.split_whitespace().all(|word| words.contains(word))
    }
}

pub struct HelpDialog {
    search: Entity<InputState>,
    /// What is searched, in lowercase.
    query: String,
    page: Page,
    /// File types that the search finds, the closest ones first.
    kinds: Vec<&'static FileKind>,
    scroll: UniformListScrollHandle,
    page_scroll: ScrollHandle,
    /// Only there while its page is on screen.
    logs: Option<Entity<LogsPage>>,
    /// Same for its page.
    licenses: Option<Entity<LicensesPage>>,
    _subscription: Subscription,
}

impl HelpDialog {
    pub fn open(window: &mut Window, cx: &mut App) {
        Self::open_at(Page::Branches, window, cx);
    }

    pub fn open_logs(window: &mut Window, cx: &mut App) {
        Self::open_at(Page::Logs, window, cx);
    }

    fn open_at(page: Page, window: &mut Window, cx: &mut App) {
        if window.has_active_dialog(cx) { return; }
        let dialog: Entity<Self> = cx.new(|cx| {
            let search: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search help")));
            let subscription: Subscription = cx.observe(&search, |this: &mut Self, search, cx| {
                let query: String = search.read(cx).value().to_lowercase();
                // the blinking cursor of the field notifies too
                if this.query == query { return; }
                this.kinds = file_icons::search(&query);
                if let Some(logs) = &this.logs {
                    logs.update(cx, |logs, cx| logs.search(&query, cx));
                }
                if let Some(licenses) = &this.licenses {
                    licenses.update(cx, |licenses, cx| licenses.search(&query, cx));
                }
                this.query = query;
                this.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                this.page_scroll.set_offset(Point::default());
                cx.notify();
            });
            let mut dialog: Self = Self {
                search,
                query: String::new(),
                page,
                kinds: file_icons::search(""),
                scroll: UniformListScrollHandle::new(),
                page_scroll: ScrollHandle::new(),
                logs: None,
                licenses: None,
                _subscription: subscription,
            };
            dialog.show(page, window, cx);
            dialog
        });
        paged_dialog::open(later("Help"), dialog, window, cx);
    }

    fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let hint: &str = match page {
            Page::Logs => tr("Search logs"),
            Page::Licenses => tr("Search licenses"),
            _ => tr("Search help"),
        };
        self.search.update(cx, |search, cx| search.set_placeholder(hint, window, cx));
        self.page = page;
        self.page_scroll.set_offset(Point::default());
        // words that lead to a page are not in its lines
        let query = |words: &str| if is_about(words, &self.query) { "" } else { self.query.as_str() };
        self.logs = if page == Page::Logs { LogsPage::read_new(query(LOGS_WORDS), cx) } else { None };
        self.licenses = (page == Page::Licenses).then(|| LicensesPage::new(query(LICENSES_WORDS), cx));
        cx.notify();
    }

    fn render_kinds(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows: usize = self.kinds.len().div_ceil(COLUMNS);
        let list = uniform_list("file-types", rows, cx.processor(|this, range: Range<usize>, _, _| {
            range
                .map(|row| {
                    let first: usize = row * COLUMNS;
                    let kinds: &[&FileKind] = &this.kinds[first..this.kinds.len().min(first + COLUMNS)];
                    div().flex().w_full().pr(px(14.)).gap(px(20.)).children((0..COLUMNS).map(|column| {
                        let cell: Div = div().flex_1().min_w_0();
                        match kinds.get(column) {
                            Some(kind) => cell.child(render_kind(first + column, kind)),
                            None => cell,
                        }
                    }))
                })
                .collect::<Vec<Div>>()
        }));
        div()
            .relative()
            .size_full()
            .child(list.size_full().track_scroll(&self.scroll))
            .child(Scrollbar::vertical(&self.scroll))
            .into_any_element()
    }
}

fn render_kind(index: usize, kind: &'static FileKind) -> impl IntoElement {
    let names: SharedString = kind.names.clone();
    div()
        .id(("file-type", index))
        .flex()
        .items_center()
        .h(CONTROL_HEIGHT)
        .gap(px(10.))
        .child(kind.icon())
        .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_DIM)).child(names.clone()))
        .tooltip(move |window, cx| {
            let names: SharedString = names.clone();
            Tooltip::element(move |_, _| div().max_w(px(420.)).child(names.clone())).build(window, cx)
        })
}

fn swatch(color: gpui::Rgba) -> AnyElement {
    div().w(px(66.)).h(px(20.)).rounded(px(4.)).bg(color).into_any_element()
}

fn render_sample(sample: Sample, index: usize, cx: &App) -> AnyElement {
    let name = |color: gpui::Rgba| div().text_color(color).child("file.txt");
    let node = |is_ring: bool| {
        let paint = move |bounds: gpui::Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            let color: Hsla = lane_color(0);
            match is_ring {
                true => paint_ring(bounds.center(), color, window),
                false => paint_disc(bounds.center(), NODE_RADIUS, color, window),
            }
        };
        canvas(|_, _, _| (), paint).size(px(20.)).into_any_element()
    };
    match sample {
        Sample::Refs(colors) => ref_label(colors.iter().copied(), "").into_any_element(),
        Sample::Icon(glyph, color) => icon(glyph, px(15.), rgb(color)).into_any_element(),
        Sample::Hosts => div()
            .flex()
            .gap(px(4.))
            .children([Host::GitHub, Host::GitLab, Host::Bitbucket, Host::AzureDevOps].map(|host| logo(host, px(15.))))
            .into_any_element(),
        Sample::Commit => node(false),
        Sample::CurrentCommit => node(true),
        Sample::Change(kind) => name(change_color(kind, cx)).into_any_element(),
        Sample::Text(color) => name(rgb(color)).into_any_element(),
        // over the background of the panels
        Sample::Background(color) => swatch(rgb(color)),
        Sample::Faded(color) => swatch(rgb(ISLAND).blend(rgb(color).alpha(0.5))),
        Sample::Tint(tint) => swatch(rgb(ISLAND).blend(rgba(tint))),
        Sample::Mark(kind) => {
            canvas(|_, _, _| (), move |bounds, (), window, _| paint_mark_sample(kind, bounds, window))
                .w(px(10.))
                .h(px(20.))
                .into_any_element()
        }
        Sample::Guide => div().ml(px(2.)).w(px(1.)).h(px(20.)).bg(rgb(TEXT_FAINT)).into_any_element(),
        Sample::Box { is_checked, is_partial } => {
            checkbox(("help-box", index), is_checked, is_partial).into_any_element()
        }
        Sample::Keys(keys) => div()
            .flex()
            .gap(px(5.))
            .children(keys.iter().map(|key| {
                div()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(rgb(CONTROL_HOVER))
                    .text_size(SMALL_FONT_SIZE)
                    .child(*key)
            }))
            .into_any_element(),
        Sample::Command(command) => div()
            .font_family(MONO_FONT)
            .text_size(SMALL_FONT_SIZE)
            .text_color(rgb(LINK))
            .child(command)
            .into_any_element(),
        Sample::Nothing => div().into_any_element(),
    }
}

fn render_page(page: Page, query: &str, scroll: &ScrollHandle, cx: &App) -> AnyElement {
    let sections = page.sections().iter().filter_map(|section| {
        let topics: Vec<&Topic> = section.matching(query);
        if topics.is_empty() { return None; }
        let rows = topics.into_iter().enumerate().map(|(index, topic)| {
            div()
                .flex()
                .items_center()
                .min_h(px(26.))
                .gap(px(12.))
                .child(div().flex().flex_none().items_center().w(page.sample_width()).child(render_sample(topic.sample, index, cx)))
                .child(div().flex_none().w(px(160.)).child(tr(topic.name)))
                .child(div().flex_1().min_w_0().text_color(rgb(TEXT_DIM)).child(tr(topic.text)))
        });
        Some(
            div()
                .flex()
                .flex_col()
                // texts of several lines need some air
                .gap(px(if page == Page::Git { 9. } else { 3. }))
                .child(div().pb(px(5.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr(section.title)))
                .children(rows),
        )
    });
    let content = div()
        .id(page.name())
        .flex()
        .flex_col()
        .size_full()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .pr(px(14.))
        .gap(px(20.))
        .children(sections);
    div().relative().size_full().child(content).child(Scrollbar::vertical(scroll)).into_any_element()
}

impl Render for HelpDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query: &str = &self.query.clone();
        let has_results = |page: &Page| match page {
            Page::Files => !self.kinds.is_empty(),
            // the search goes on in the lines, once they are on screen
            Page::Logs => self.page == Page::Logs || is_about(LOGS_WORDS, query),
            Page::Licenses => self.page == Page::Licenses || is_about(LICENSES_WORDS, query),
            page => page.sections().iter().any(|section| !section.matching(query).is_empty()),
        };
        let found: Vec<Page> = Page::ALL.into_iter().filter(has_results).collect();
        // the search leads to the first page it finds
        if let (false, Some(first)) = (found.contains(&self.page), found.first()) {
            self.show(*first, window, cx);
        }
        let content: AnyElement = match self.page {
            _ if found.is_empty() => empty_state(tr("Nothing found")).into_any_element(),
            Page::Files => self.render_kinds(cx),
            Page::Logs => match &self.logs {
                Some(logs) => logs.clone().into_any_element(),
                None => empty_state(tr("There is no folder for the logs")).into_any_element(),
            },
            Page::Licenses => self.licenses.clone().map_or_else(|| div().into_any_element(), IntoElement::into_any_element),
            page => render_page(page, query, &self.page_scroll, cx),
        };
        let entries: Vec<AnyElement> = found
            .into_iter()
            .map(|page| {
                paged_dialog::entry(page.name(), page.icon(), page == self.page)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.page != page {
                            this.show(page, window, cx);
                        }
                    }))
                    .into_any_element()
            })
            .collect();
        paged_dialog::render(&self.search, entries, content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mx_git_viewer::language::is_translated;

    #[test]
    fn topics_are_translated() {
        for section in Page::ALL.into_iter().flat_map(Page::sections) {
            let texts = section.topics.iter().flat_map(|topic| [topic.name, topic.text]).filter(|text| !text.is_empty());
            for text in texts.chain([section.title]) {
                assert!(is_translated(text), "{text}");
            }
        }
    }

    #[test]
    fn topics_are_found_by_their_section_and_words() {
        let found = |query: &str| COLORS.iter().map(|section| section.matching(query).len()).sum::<usize>();
        assert_eq!(found(""), COLORS.iter().map(|section| section.topics.len()).sum::<usize>());
        assert_eq!(found("gitignore"), 1);
        assert_eq!(found("diff green"), 1);
        assert_eq!(found("nothing like this"), 0);
        assert_eq!(SHORTCUTS[1].matching("shift+f3").len(), 1);
    }
}
