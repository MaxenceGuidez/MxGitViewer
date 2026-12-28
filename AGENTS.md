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
  - `graph.rs`: lane layout; checkpoints every 256 rows, rows computed on demand
  - `cache.rs`: on-disk log cache, `.git/mx-git-viewer/log.cache`
  - `command.rs`: every call to the `git` executable
  - `clone.rs`: `git clone` with its progress
  - `diff.rs`: side-by-side rows, and the content of a file with only some of its rows applied
  - `files.rs`: directories and ignored paths of the working tree
  - `releases.rs`: versions of Git for Windows, read with `curl` and cached for a day
- `src/changelists/`: JetBrains changelists
- `src/settings.rs`: what is saved for the user, `Layout` included
- `src/ui/`: panels; `model.rs` holds the state of a repository and runs every background job
  - `widgets.rs`: shared buttons, fields and checkboxes; `CONTROL_HEIGHT` in `theme.rs` gives them all the same height
  - `repo_view.rs`: arranges the panels from `Layout`; `layout.rs` shares it between repositories and moves borders
  - `viewer_panel.rs`: background of the window, tabs of files and diffs, each one a `DiffPanel`
  - `workspace.rs`: title bar and open projects; `branch_picker.rs`: its list of branches
  - `settings_dialog.rs`: pages of the settings; add one to `Page`
  - `file_picker.rs`: dialog to select files, for anything that needs some; `tree.rs` gives rows to every tree
  - `inclusion.rs`: part of a file that goes into the next commit
- `examples/bench_log.rs`: engine benchmark

## Rules

- Never block the interface thread: Git and file access go through `RepoModel` background jobs
- Long lists use `uniform_list`; render only visible rows
- Explicit types and access modifiers, early returns, comments only for what is not obvious
- Never write to a repository to read from it: `GIT_OPTIONAL_LOCKS=0` is set on reads
- Build buttons and fields with the helpers of `widgets.rs`, never with sizes of their own
- The arrangement of the interface belongs to `Layout`, never to a repository
- The `Zone` of a panel's button decides where it opens; a zone shows one panel at a time
- A hidden panel or tab does no work: it catches up when it is shown
- Ask for confirmation before any action that loses work

- Say "repository" in the interface, never "project", except for the projects of JetBrains IDEs
- `Settings::erase` deletes everything the application stores: keep it in one of the two folders it knows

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
- The order of the lists on screen is only ours: `.git/mx-git-viewer/changelist-order.json`
- Repositories without `.idea` use `.git/mx-git-viewer/changelists.xml`

## Commands

```powershell
cargo run -- C:\path\to\repository
cargo test
cargo build --release
cargo run --release --example bench_log -- C:\path\to\repository
```
