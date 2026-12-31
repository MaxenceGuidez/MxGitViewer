# MxGitViewer

Native Git client for Windows, inspired by the Git and Commit tool windows of JetBrains IDEs.
Speed is the main feature: judge every change by its cost at startup, on refresh and while scrolling.

## Stack

- Rust (edition 2024), GPUI and `gpui-component` for the interface
- `gix` to read history, refs, commit contents and trees
- The `git` command line for writes, status and working tree diffs, so that hooks, filters and credentials apply

## Layout

- `src/git/`: Git engine, no interface code
  - `log.rs`: streams the history, keeps commits as plain records with their text in one arena
  - `blame.rs`: commit of each line of a file, reported while `git blame` finds them
  - `graph.rs`: lane layout; checkpoints every 256 rows, rows computed on demand
  - `cache.rs`: on-disk log cache, `.git/mx-git-viewer/log.cache`
  - `command.rs`: every call to the `git` executable
  - `clone.rs`: `git clone` with its progress
  - `diff.rs`: side-by-side rows, with their text in one arena, and the content of a file with only some of its rows
    applied. `between` compares two texts without `git`, while the user types
  - `status.rs`: complete read of the status; `touched.rs` reads it again only where files changed
  - `contents.rs`: where each version of a file is, and its bytes, for what is not text; `export` writes one for another
    application
  - `files.rs`: directories and ignored paths of the working tree
  - `trust.rs`: finds what a repository would start by itself, before anything of Git runs in it
  - `identity.rs`: name and e-mail that Git writes in the commits
  - `explain.rs`: `Problem` recognizes what Git answers when it fails, with plain words and a `Remedy`
  - `ignore.rs`: adds paths to `.gitignore`, and stops following the ones that are versioned
  - `merge.rs`: a file in conflict, with the place and the answer of each conflict in the result, and the text that goes
    on the disk
  - `init.rs`: turns a folder into a repository, and suggests its `.gitignore`
  - `line_changes.rs`: lines of a file that changed since the last commit, for the marks beside its text
  - `rewrite.rs`: interactive rebase, reset and force push, with the place where the branch was before in
    `.git/mx-git-viewer/rewrites.json`
  - `squash.rs`: merges a branch as a single commit, computed in memory, so that a conflict touches nothing
  - `compare.rs`: what two branches have of their own, and the files that changed since both parted
  - `pull.rs`: joins the commits of the server to the ones made here, with `PullMode`
  - `draft.rs`: message of the next commit, in `.git/mx-git-viewer/draft.txt` until it is made
  - `stash.rs`: lists the stashes, reads their files and writes them: see "Stashes"
  - `cleanup.rs`: branches whose changes are all in the main one, and what the reflog of HEAD tells of the lost ones
  - `patches.rs`: writes, reads and applies patches, with or without their commits
  - `worktrees.rs`: other folders of the repository
  - `submodules.rs`: repositories inside of this one, the commits that they go through, and how to get the missing ones
  - `hosts.rs`: sites that host repositories, found from an address, with their pages
  - `remotes.rs`: servers of the repository, read from its configuration along with the refs. The first one is the default
  - `tags.rs`: annotated tags
  - `push.rs`: where a branch can go, the commits and the tags that the server does not have, and the push itself
  - `sent_tags.rs`: tags that the servers have, asked after a fetch and kept in `.git/mx-git-viewer/sent-tags.json`
  - `releases.rs`: versions of Git for Windows and of the application on GitHub, one `Feed` each, read with `curl` and
    cached for a day
- `src/filesystem/`: files of the user, no interface code: create, rename, paste
  - `text.rs`: reads and saves a text without changing its encoding or line endings, and tells when the disk changed
  - `search.rs`: finds a text in every file, on several threads. The ones that Git ignores come last, when asked for.
    `Listing` keeps their names while the window is open, since Git can take seconds to tell them
  - `shell.rs`: clipboard of files and recycle bin of Windows, and installers that ask for permissions
  - `properties.rs`: what the "Properties" dialog tells about a file or a folder
- `src/images/`: decodes pictures, no interface code; `EXTENSIONS` tells which files are some
- `src/changelists/`: JetBrains changelists; `live.rs` talks to the plugin of a running IDE
- `jetbrains-plugin/`: that plugin, in Java, built by `build.ps1` against an installed IDE
- `src/logs/`: everything that happens, in one file per day, no interface code: see "Logs"
  - `writer.rs`: files, their size and their end; `mask.rs`: hides passwords; `crash.rs`: panics and faults of Windows
  - `read.rs`: lines of a day, for the page of the help
- `src/instance.rs`: gives the folder of an application that starts to the one already open, through a named pipe
- `README.md` only shows what the application is. How it behaves goes in `docs/GUIDE.md`, how it is built and published in
  `docs/DEVELOPMENT.md`. None of them gives a value that changes, as a number of themes or a version: point to where it is
  written. The captures are in `docs/images`, 1920×1080, in Graphite and in Quartz, with a made up repository
- `installer/`: `setup.iss` for Inno Setup, and `build.ps1`, which builds it
- `.github/workflows/release.yml`: tests, builds and publishes the version of every tag that is pushed. Started by hand,
  it does not publish: `gh workflow run release.yml`
- `src/licenses.rs`: what the application is made of, from `assets/licenses.json`. `tests/licenses.rs` fails when a
  dependency changes, and writes the list again with `UPDATE_LICENSES=1`
- `src/memory.rs`: gives the memory of large documents back to the system
- `src/language.rs`: language of the interface, see "Languages". `assets/languages/french.json` has the texts
- `src/settings.rs`: what is saved for the user. `Layout` is the panels and their sizes, `Appearance` the choices of the
  settings; `known` repositories are never displayed, they only tell `erase` where to look
- `src/ui/`: panels; `model.rs` holds the state of a repository and runs every background job
  - `motion.rs`: every animation, and nothing else has one: see "Animations"
  - `widgets.rs`: shared buttons, fields and checkboxes; `CONTROL_HEIGHT` in `theme.rs` gives them all the same height
  - `repo_view.rs`: arranges the panels from `Layout`; `layout.rs` holds the current one and moves borders
  - `scale.rs`: size of the whole interface: GPUI is told that the screen has another scale
  - `shortcuts.rs`: every shortcut, in `Shortcut`, the ones that the user turned off, and the keys that they have now
  - `text_search.rs`: window that searches in every file
  - `branch_care.rs`: windows that clean up merged branches and recover lost commits
  - `status_bar.rs`: the repository and the path of the file on screen, which can be clicked, and what is running. It never
    changes its height: the panels would move. Every folder of the path that is a repository has its icon, and the
    path of a file from outside is orange
  - `viewer_panel.rs`: background of the window, tabs of files and diffs, each one a `DiffPanel`
  - `diff_view.rs`: both sides of a diff, each one a `FileEditor`, kept level, with the boxes of the commit in between
  - `merge_view.rs`: a file in conflict in three `FileEditor`s: yours, the result, theirs
  - `file_editor.rs`: one text, with its marks, its saves and its conflicts. Its `Role` tells whether it is a file or a side
    of a diff, and why it cannot be edited
  - `blame_column.rs`: the blame beside the text of a `FileEditor`, for a file or a side of a diff
  - `file_icons.rs`: icon of every type of file, from its name; drawings are masks of one color in `assets/icons/files`
  - `layers.rs`: draws masks over each other, each one with its color, for these icons and the logos of `host_logos.rs`
  - `search_bar.rs`: the only search and replace bar. Each text and each page has its own, through `Searchable`
  - `drops.rs`: files dragged from other applications and to them, between Windows and GPUI
  - `properties_dialog.rs`: properties of a file or a folder
  - `outline.rs`: blocks of a text that fold, its indentation guides, and the pair of brackets at the cursor
  - `file_menu.rs`: right-click menu of a file, the same in the files and on the tabs
  - `image_view.rs`: draws pictures, in place of the text of a `DiffPanel`
  - `markdown_view.rs`: draws Markdown, in place of the text of a `DiffPanel`
  - `tab_strip.rs`: row of tabs that scrolls, shared by the title bar and the viewer
  - `workspace.rs`: title bar and open projects; `branch_picker.rs`: its list of branches
  - `branch_actions.rs`: what this list and the toolbar of the history both offer
  - `reset_dialog.rs`: what the user changed in the settings, to choose what goes back
  - `settings_dialog.rs`: pages of the settings; add one to `Page`. Themes are drawn there in their own colors, as windows
  - `updates.rs`: page of the versions of a `Product`, Git or the application, and their installation
  - `shortcuts_page.rs`: page of the settings that lists them, and changes their keys. Every new one goes there too
  - `help_dialog.rs`: words of Git, icons and colors. Every new one goes there too. `paged_dialog.rs`
    is the frame that it shares with the settings
  - `logs_page.rs`: page of the help with the logs, which follows the file while it is open
  - `licenses_page.rs`: page of the help with the licenses of everything that the application is made of
  - `welcome_dialog.rs`: only question of the very first start, about the language and the interface
  - `tips.rs`: tooltips. `DESCRIPTIONS` explains the words of Git under the title, in every interface
  - `identity_dialog.rs` and `git_dialog.rs`: ask for a name and an e-mail, and offer to install Git, when they are missing
  - `file_picker.rs`: dialog to select files, for anything that needs some; `tree.rs` gives rows to every tree
  - `patching.rs`: asks where patches go and come from. `worktrees.rs`: section, menu and questions of the worktrees
  - `operation.rs`: merge, rebase and the like that are in progress, shown in the title bar and in the changes, with the
    ways out of them
  - `rewriting.rs`: questions that come before commits are rewritten, and the pink entries of the expert interface.
    `rebase_dialog.rs`: window of the interactive rebase
  - `remotes_dialog.rs`: window of the remotes. `ModelEvent::RemoteNeeded` opens it when there is nowhere to push to
  - `tag_dialog.rs`: name and message of a new tag, which can go to the server at once
  - `push_dialog.rs`: what a push sends, before it leaves. Every "Push" opens it with `ask_push`, and "Commit and
    push" once the commit is made
  - `inclusion.rs`: part of a file that goes into the next commit
- `examples/bench_log.rs`: engine benchmark

## Rules

- Never block the interface thread: Git and file access go through `RepoModel` background jobs
- Long lists use `uniform_list`; render only visible rows
- Explicit types and access modifiers, early returns, comments only for what is not obvious
- Never write to a repository to read from it: `GIT_OPTIONAL_LOCKS=0` is set on reads. The only exception is
  `command::fetch_quietly`, in the background: it only moves remote branches and never asks for credentials
- Nothing is written outside of `.git` without a request of the user, and nothing at all in a folder that is not a
  repository
- `RepoModel::is_repository` is false for a plain folder, which only has files: anything that needs Git checks it
- Both pages of a Markdown diff scroll together: `Twins` matches their places in the source, line by line
- Pages of Markdown never reach the web: images from there leave their name, and only links that are clicked are opened
- Build buttons and fields with the helpers of `widgets.rs`, never with sizes of their own
- The arrangement of the interface belongs to `Layout`, never to `RepoModel`: `Settings` keeps one for the application,
  and one per repository when the user asks for it
- Anything that takes time shows in the status bar, through `RepoModel::activity`, and nowhere else. The simple
  interface has no bar: `StatusBar` draws the activity over the corner of the panels. Only a search shows it in its own
  window, with `widgets::running_search_field`: the user wants to know exactly when it is over
- Everything that moves goes through `motion.rs`: see "Animations"
- Three actions read what is new, agreed with the user, and each keeps its own name everywhere:
  - Refresh reads the repository on this computer again, and never fetches. A click, `F5`, and by itself when something
    changes on the disk, so also after a file edited here is saved. Whatever starts it and however little it reads, every
    `refresh_button` turns and the status bar tells "Refreshing…": `RepoModel::is_refreshing`
  - Fetch asks the servers what is new. A click, and by itself about once a minute. Only its button turns
  - Check for updates looks for a new version of Git or of the application, in the settings. It is never named a refresh
- Copy to the clipboard with `widgets::copy`, which tells the user
- A click on the title bar closes the dialog on top, whichever it is: `closes_dialogs_from_title_bar` does it once for all
  of them, in `workspace.rs`. A dialog adds nothing of its own. The user can prefer that it moves the window
- "Worktrees" is not a `BranchSection`, and always shows under the local branches: a new value in a setting makes older
  versions lose all of them, and a development build shares its settings with the installed one
- `RepoModel::compared` takes the place of the details of a commit, never both
- Never write "origin" where something is pushed or fetched: `Refs::remotes` has the names, and `Refs::split_remote` takes a
  remote branch apart, since both names can have slashes
- A tag never leaves without the user: pushing one can publish a version. `push::send` tells Git not to add any, and sends
  the branch first, so that a refused one keeps its tags here
- A tag is blue when a server has it and grey otherwise, everywhere, with `tag_color`. Git does not remember it: whatever
  pushes or deletes one tells `RepoModel::sent_tags`
- A branch made from `origin/main` never goes to it by itself: `push::destinations` puts the one with its own name first
- `Host::of` knows a host from its name alone, "github.com/me/app", and `hosts::completed` adds the `https://` that Git
  needs. Showing a logo never contacts anything
- An address can hold a password: display it through `remotes::shown`. Ask for one with `host_logos::address_field`
- Text to read or to copy is drawn with `widgets::selectable`. What holds it needs a focus of its own, or the shortcut to
  copy goes to the panel that had it before
- Icons that `gpui-component` does not have are in `assets/icons`, listed in `assets.rs`
- The `Zone` of a panel's button decides where it opens; a zone shows one panel at a time
- A hidden panel or tab does no work: it catches up when it is shown
- `RepoView` keeps what panels drew (`kept`) until they are notified, by the model, the layout or themselves: a panel
  that shows anything else must notify itself when that changes
- `touched.rs` must never differ from a complete read: whatever it is not sure about returns `None`. `tests/touched.rs`
  compares both
- Read what can be large with `memory::on_own_thread`, and call `memory::give_back` once it is dropped: the allocator
  keeps the pages otherwise
- Ask for confirmation before any action that loses work, or that takes back what is pushed: `RepoModel::pushed` and
  `Snapshot::holds` tell
- What cannot be undone is red: `PopupMenuItem::destructive` for an entry, `.danger()` for the button that confirms, the
  "All data" of the settings too. Nothing else is, and what only rewrites pushed commits stays pink
- A shortcut is a value of `Shortcut`, asked with `is_pressed`, never a key compared by hand: the settings list
  them with a box to turn each one off, and the user can give them other keys. Show `shown_keys`, never `keys`: a tooltip
  written with the first ones, "Refresh (F5)", follows by itself through `with_keys`
- A new setting goes in `reset_dialog.rs` too, which lists the ones that are not as at first. Its tests fail otherwise
- A patch is exported and imported, everywhere: neither saved, nor applied
- A button that opens a menu gets its tooltip from `widgets::explained`, since the one of `gpui-component` has no description
- A panel that had the focus can go away: `workspace.rs` gives it back to the repository, or no shortcut would work
- Name actions after the words of Git, the same everywhere, with the ones of JetBrains only where Git has none
- One window for the installed application. Development builds open beside it, with the same settings
- The executable stands alone: `.cargo/config.toml` links the C runtime in it
- `AppId` of `setup.iss` and the name of the installer never change: updates and the download link depend on them

- Texts of the interface are in sentence case, "Commit and push". "…" ends the name of a submenu, "Open in…", and of
  what is running, "Pulling…", never the name of a button or of an entry that opens a dialog
- `is_simple` in `layout.rs` tells whether the interface is the simple one, made for people who are not developers. Hide
  there any new option that they can do without; an option already on stays visible, so that it can be turned off
- Content that Git LFS keeps apart is read from the repository when it is there, never downloaded
- Give back pictures with `image_view::release`: the graphics card keeps them otherwise
- `layout` gives the arrangement on screen, `chosen_layout` the one to save: the simple interface hides options without
  losing them
- Say "repository" in the interface, never "project", except for the projects of JetBrains IDEs
- `Settings::erase` deletes everything the application stores: keep it in one of the two folders it knows

## Animations

An animation says one of these five things, or it does not exist. Each has its own tool in `motion.rs`:

- "It is working", loops. A `Motion` moves the `Glyph` of the button while the work runs, whoever asked, and the button is
  greyed out meanwhile. The window moves the drawing without drawing the view again, and it always ends in its place. A
  button whose work has a known size fills instead: `TextButton::filled`
- "It comes, it goes", 0.22 s at most. A `Slide` moves what is shown and hidden, toward the button or the border that it
  comes from, and turns back from where it is. `Unfold` is for the rows of a tree, `Glide` for a mark between choices,
  `Measure` and `unfolding` for what has no known size. Every dialog slides from the top, as `open_dialog` does by itself:
  never give one an entrance of its own
- "It is done", once. `Cue::Done` shows a check on the button that was pressed, `Arrival` lights a new commit, `Counter`
  rolls its number, `flight` sends the arrow of Push away. Green is `DONE`
- "I heard you", at once. `Cue::Pressed`: buttons of `widgets.rs` go down, and `LiveIcon` has the gesture of each icon
- "Look here", once, then nothing moves. `Cue::Refused` shakes the button that asked, `beating` is for conflicts, the
  ripple of `Counter` for commits found on the server

What they all follow:

- Nothing waits for the end of an animation: clicks, keys and results come first, and no work starts late because of one
- Never animate what is typed, diffs, scrolling, nor a list that is read again by itself. Rows only move when the user opens
  or closes them, or for the commit they just made
- What nobody sees does not move: `RepoView::settle` puts everything in place before a repository comes on screen, and its
  numbers do not roll. A new `Slide` that depends on the layout goes there too
- What leaves is never drawn along with the same thing that comes elsewhere: the window stops on two elements with the same
  identity in development builds, once something reads its accessibility tree. `Passage::follow` drops the first one
- Only what is on screen moves, whatever the size of the list, and no frame is asked for once it is over. Check the
  processor at rest after adding one
- Nothing moves when `App::reduce_motion` is set, by Windows or by the "Animations" of the settings: what comes is there at
  once. `motion::apply` sets it, and anything that asks for frames by itself checks it. The spinner of the status bar hides,
  since it would look stuck
- `motion::fade` takes the whole window from the colors of a theme to the ones of another, and nothing else uses it
- Checkboxes never move, and the buttons of the commit have no icon: the user asked for both
- Ask an answer to the button with `Asker::last`, before the work starts, then `answer`. `RepoModel::execute` already does
  for refusals, and `copy` for its check
- A new button gets its press from `widgets.rs`. A new icon only gets a gesture of its own when it can act what it does

## Themes

- `src/ui/theme/` has one file per theme, with a color for each variable of `theme.rs`. Never write a color anywhere else,
  except the ones of a logo, with `brand`. Use the `rgb` and `rgba` of `theme.rs`, never the ones of GPUI
- A theme has the name of a mineral, in a single word, the same in every language, so that it never goes
  through `tr`. Prefer the ones that people know, and do not end them all in "ite"
- The first one is Graphite, and the application never follows the one of Windows
- A new theme goes in `settings::Theme` and `palette_of`. `every_theme_can_be_read` measures the contrasts of all of them
- Read colors while drawing. What an editor or a page keeps, as its decorations, would stay in the old theme: color it
  again from `theme::on_change`

## Pull requests

- `hosts.rs` knows the hosts and their pages, `host_logos.rs` their logos and their words: GitLab says merge request
- They open from the list of branches, under "Manage remotes", and from the toolbar of the history. Never from the title
  bar, and nowhere in the simple interface
- `branch_actions.rs` has what both of these places offer, once: names, drawings, tooltips and what they do

## Languages

- Texts are written in English in the code, which is also the key of their translation. `tr("Delete")` gives the one to
  show, `text!("Delete {name}?", name)` fills it, `counted` picks the singular. A constant is marked with `later`, and
  goes through `tr` where it is shown. Never cut a sentence in pieces: the order of the words changes
- Only `src/ui` translates. Errors of the engine stay in English until `notify` or `tr_error` shows them, and logs are
  always in English: `language::english` finds the text of the code back
- Compare the English text or an enum, never what `tr` returned. Names of the user never go through `tr`
- Words of Git are never translated: commit, push, pull, fetch, merge, rebase, stash, tag, remote, checkout, cherry-pick,
  revert, reset, rollback, changelist, blame, diff, hash, repository… Branch, file, conflict and history are. The user
  insists on it
- The name of a changelist is never translated, "Changes" included: it is a name, even when nobody chose it
- `tests/languages.rs` fails on a text without its translation, and on a translation that nothing uses
- What keeps a text while the language changes follows `LanguageChanged`, as `widgets::hinted` does for the fields

## Logs

- In the `logs` folder of `Settings`, on this computer only: nothing ever sends them. `Settings::erase` deletes them
- Everything that the user does is written, however small, along with every command of Git, what it answered when it failed,
  and how long it took. Buttons and links of `widgets.rs` do it by themselves. An entry of a menu uses `on_choose`, never
  `on_click`. Anything else that is clicked, dropped or picked calls `logs::action`
- What people write is never logged: neither keys that type, nor files, nor the messages of commits, tags and stashes. What
  they search in the history is
- Passwords are hidden by the writer, in every line: teach `mask.rs` the new kinds, never the callers
- An error that is not shown to the user goes through `.noted("what failed")`. The ones that are shown are already logged
- `logs::write` only gives the line to a thread: it never waits, and never fails. Only `flush` and `end` wait for the disk
- A file belongs to the day of its lines, not to the one of the start: midnight opens another one. Several processes write
  in the same file, with their number on each line
- A session leaves a mark, `<process>.running`, locked while it lives. One that is left without its lock is a crash: the
  next start says so. Every way out of the application calls `logs::end`, or it looks like a crash
- The watcher of a repository ignores the folder of the logs: opening it would never stop otherwise

## First steps and errors

- `trust::threats` reads the settings and the hooks of a repository with `gix`, which runs nothing, before the first
  command of Git. Only a repository with some of them is asked about, once: never ask for the others. Settings of the user
  are not looked at, only the ones of the repository. A new setting of Git that starts a program goes to its list
- Repositories cloned here, and the ones opened before 0.24, are trusted. So is a worktree when its repository is: Git reads
  the same settings and hooks
- An error of Git goes through `RepoModel::fail`, never `notice`: what `Problem::of` recognizes is told in plain words,
  with a button that does what comes next, and the answer of Git behind "Details". Teach it the new ones with the real
  text of Git, in its test
- A missing name or e-mail and a missing Git open their dialog in place of an error. The commit goes on by itself once
  its author is known
- Git is looked for at every start, and offered as long as it is missing. The dot of the settings stays meanwhile
- What a rollback or a hard reset writes over goes to the recycle bin first, with `commit_panel::keep_copies`. When it
  cannot, nothing is rolled back
- One question at a time: the welcome comes first, Git after it. The expert interface is never offered there

## Rewriting commits

- `Interface` of `settings.rs` is simple, complete or expert. Only the settings lead to the expert one
- Commits that no remote has can be rewritten in the complete interface. Pushed ones need the expert one: their entries go
  through `rewriting::entry`, pink in the expert interface and left out of the others. `EXPERT` colors nothing else
- Everything that moves the branch back or rewrites it goes through `rewrite::with_backup`, so that "Undo last rewrite"
  works. It never takes away what is not committed
- `rewrite::rewrite` asks git again whether the commits are pushed: the history on screen can be late
- A rebase never crosses a merge: `Snapshot::line` returns `None` then
- A rebase stopped by "Edit" is `Status::is_editing`: "Continue" puts every tracked change in the commit, and the new files
  that are checked
- Messages are written by `exec` lines of the rebase, never by an editor, so that they survive conflicts
- A force push names the commit that the user saw on the server, `--force-with-lease=branch:id`. Never without it, except
  for a tag

- Amending goes through `rewrite::amend`: the last commit when no remote has it, a pushed one in the expert interface only

## Stashes

- `stash::push` writes the stash itself, for the chosen files only. `git stash push` refuses renames, takes along what is
  staged, and loses files that Git stopped following. `git stash` still lists, applies, pops and drops them
- A stash on screen is a `CommitDetails` with its `stash`: its new files are in a commit of their own, `new_files`

## Conflicts

- The disk is the only record of a merge: a conflict without an answer keeps its markers there, so that both views, other
  editors and a restart share the same progress. `Merge::disk` writes them, `Merge::follow_disk` reads them back
- Yours is always what the user committed: a rebase swaps the sides of Git, `Merge` and `RepoModel::accept_side` swap
  them back
- An answer is read from the lines of the result, never stored, except to keep the original ones. Editing a conflict by
  hand answers it, and undoing brings the conflict back
- Nothing is marked as resolved without the user, and never while a conflict is open
- `RepoModel::in_progress` tells why an action has to wait for the end of a merge: anything that moves the branch or
  changes the files checks it. Git does not refuse them all: `checkout -b` and `stash` make it forget the merge
- What is in progress shows in the title bar, whatever panel is open: the branch turns yellow, with Resolve or Continue,
  and Abort. `operation.rs` has their actions: nothing else calls `--continue` or `--abort`
- `any_merge_of_git_can_be_answered` compares the engine with `git merge-file`: keep it green
- `ConflictView` of `settings.rs` is the choice between the three panes and the markers. A file deleted by a side, or that
  is not a text, only gets a banner to pick a version: `Unmerged`

## Editing files

- No autocompletion: the editor only edits text
- Every save compares the disk with the version last read, by its fingerprint. When it differs, the user chooses; never
  overwrite. Edits that cannot be saved keep their tab open
- Edits are saved after a short pause, and at once before their tab closes or the application quits
- A file whose bytes would not come back the same is shown, not edited: `NotEditable` says why
- A change whose path ends with a slash is another repository inside of this one, `FileChange::is_repository`. It is
  listed as a file, without what it contains, and never deleted with the new files: `commit_panel::new_files`
  leaves it out. Split paths with `status::split_path`, which gives it a name
- A deleted file that is still on the disk is one that Git stops following: it goes in `CommitRequest::unfollowed`, since
  `git add` and `git commit --only` would take it back
- Several rows can be selected in the files and in the changes, with their background drawn by `widgets::selected_row`.
  Only rows on screen are, so that nothing is deleted or moved unseen. A selected folder takes along what is in it
- Deleting goes to the recycle bin; renaming a tracked file goes through `git mv`. Git also forgets a deleted file that was
  added and never committed, or it stays in the index without showing anywhere: `forget_added`
- A copy is never named by hand: `CopyNames` of `settings.rs` has every way that the user can choose
- The gutter follows JetBrains: numbers, folding arrows, marks of changes, separator, text
- `outline.rs` finds the blocks from the brackets, comments, tags, titles or indentation of a text, without parsing its
  language. Texts over 128 KB are read in the background
- The blame is the one of the last commit, brought to the text on screen through `FileEditor::changes`: edits never run
  `git blame` again, only another commit does. Lines that are not committed have nothing
- `DiffView` owns the blame of its sides, always both together: each one is about the version it shows, and the edited one
  goes through `FileDiff::changes`. The columns go on the outside, so that both texts stay side by side
- The cursor of an editor notifies each time it blinks: what observes its state compares before it closes or reads anything
- A folded block never hides what the user goes to: the search and the marks of changes open it
- `Ctrl+F` searches the history when it has the focus or when nothing else can be searched, the open file otherwise
- `Ctrl+F` and `Ctrl+R` act on the section that has the focus, the one that can be edited otherwise
- The cursor of a diff never goes away: `DiffView::side` is the last side that had the focus. The arrows depend on its line
  and move it on that side. The focus of a `DiffPanel` goes to it, and `paint_caret` draws it while the focus is elsewhere
- Ignoring spaces is off by default. It only takes the color off the lines where spaces changed: they keep their key and
  their box, since they are committed all the same. The user insists on it
- `keep_level` scrolls a side after the other. A scroll that the editors were asked for only shows once they are drawn: set
  `followed` along with it, as `show_row` does, or the old place of a side comes back to the other
- A diff without any change still shows both sides, under a banner. `widgets::banner` draws every one of them
- The left side of a diff is never written. The right side is the file itself when the diff is about local changes, and as
  read-only as the left one when it is about a commit
- An entry of a menu that cannot apply here, or that belongs to another interface, is left out. One that cannot apply
  now is greyed out with `Refusable::unless`, which tells why under the mouse. Buttons tell it in their tooltip
- A `DiffPanel` shows its content through `View`: editor, split or preview, whatever the type of file. The selector
  floats over the text and moves down with the bars of the editor
- `ModelEvent::RepositoryChanged` opens the folder again when its `.git` appears or goes away
- Every text is searched with the same bar and the same matcher, one per section. The replace bar only shows over a text
  that can be edited, and pictures have no bar
- A file from outside of the repository is a `Document::File` with its whole path: `is_outside` tells. Git, the history
  and the watcher know nothing about it, so it is read again when its tab or the window comes back. The
  background of its tab is orange, with a banner over its content

## Drops

- The area under the mouse calls `drops::answer` on every move, which decides the cursor. Without an answer, nothing can
  be dropped there. Dropping there anyway shows the reason
- Never tell Windows that files moved: the other application would delete the ones that this one is moving
- Moves and copies follow the Explorer: files move on their own drive and are copied to another one
- Rows and tabs of files call `drops::carry` as they start to be dragged. Windows then owns the drag until its end, even
  over this window, where GPUI only gets the moves of the mouse and keeps the value given to `on_drag`
- Other applications copy the files that leave unless the user holds Shift. Nothing is deleted here after a drop, whatever
  the other application answers
- A file of a commit leaves as it was there: its version waits for a day in the `dragged` folder of `Settings`

## Partial commits

- A picked row is identified by its content (`RowKey`), never by its line number: the file can change meanwhile
- The commit is prepared in a copy of the index (`GIT_INDEX_FILE`), so other staged files are left alone
- A picked row that no longer exists makes the commit fail instead of committing something else

## Changelists

- Stored by the IDE in `.idea/workspace.xml`, component `ChangeListManager`
- `workspace.rs` replaces only the bytes of the lists: the rest of the file belongs to the IDE
- A running IDE keeps its lists in memory and overwrites the file. While the project is open there, edits wait in
  `.git/mx-git-viewer/pending-changelists.json` and are applied once it closes
- Lines picked for a commit stay in the memory of the IDE: only blocks assigned to different changelists are saved, in
  the component `LineStatusTrackerManager`, which this application does not read
- When the plugin answers, the store reads and edits the lists of the IDE through it, and the two rules above do not apply
- The simple interface shows every change in a single list, without any changelist nor "Unversioned files". New files are
  green there. What is checked is the same in every interface, and new files are not until the user checks them
- The order of the lists on screen is only ours: `.git/mx-git-viewer/changelist-order.json`
- Repositories without `.idea` use `.git/mx-git-viewer/changelists.xml`

## Live link

- Files of `.git/mx-git-viewer/ide`: `state.json` from the plugin, `requests/` from the application, `lock` held by the
  plugin while it answers. Change `VERSION` on both sides with the format
- The plugin deletes a request only once the state shows it
- Lines travel by number with a fingerprint of the file: another version of the file is ignored, never guessed
- Files and lines both travel as `PickedLines`. With `has_files`, the state tells about every changed file and the IDE
  decides what is checked by default; without it, the IDE has no commit window and only shares the lines it tracks
- `RepoModel::follow_ide` only takes over what changed in the IDE since the last time, so that both sides never fight
- The plugin uses internal classes of the platform (`LineStatusTrackerManager`, and the
  `inclusionModel` field of `ChangesViewCommitWorkflowHandler` by reflection): check it with every new major version

## Versions

- Every commit that changes what the user gets raises `version` in `Cargo.toml`, `Cargo.lock` along with it, and gets the
  annotated tag `vX.Y.Z`. The title of the message of the tag is "MxGitViewer X.Y.Z", and its body tells the users what
  is new, as a list: it is what the page of updates shows
- A commit is named after what it does, "feat: add interactive rebase", with `feat`, `fix`, `perf`, `test` or `docs`.
  Never after its version, which the tag already tells
- MINOR for something new, or something taken away. PATCH for a fix, a faster or a nicer version of what is there.
  Nothing for documentation, tests and tools
- MAJOR stays 0 until the user decides that 1.0.0 is ready: never on your own
- Tests must also pass where the temporary folder has a short name, `RUNNER~1`, as on GitHub: Git answers the long one
- Pushing a tag publishes it for everyone: only when the user asks
- A published version never changes: a fix is a new one
- Every published version works on its own, since anyone can download any of them. Never publish one with a known bug
  because the next one fixes it: the fix goes in the first one that has the bug, before its tag. When work is split in
  several versions, each one is built, tested and tried alone, from its own commit
- Several versions can be sent in a row: GitHub builds them at the same time, and publishes each one once the one before it
  is. When one fails, the next ones are not published. Give each tag its own `git push`, in order: GitHub ignores more
  than three tags in the same one
- The plugin has its own version, in `plugin.xml`

## Commands

```powershell
cargo run -- C:\path\to\repository
cargo test
cargo build --release
cargo run --release --example bench_log -- C:\path\to\repository
powershell -ExecutionPolicy Bypass -File jetbrains-plugin\build.ps1
powershell -ExecutionPolicy Bypass -File installer\build.ps1
```
