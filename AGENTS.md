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
- `src/changelists/`: JetBrains changelists
- `src/ui/`: panels; `model.rs` holds the state of a repository and runs every background job
- `examples/bench_log.rs`: engine benchmark

## Rules

- Never block the interface thread: Git and file access go through `RepoModel` background jobs
- Long lists use `uniform_list`; render only visible rows
- Explicit types and access modifiers, early returns, comments only for what is not obvious
- Never write to a repository to read from it: `GIT_OPTIONAL_LOCKS=0` is set on reads
- Ask for confirmation before any action that loses work

## Changelists

- Stored by the IDE in `.idea/workspace.xml`, component `ChangeListManager`
- `workspace.rs` replaces only the bytes of the lists: the rest of the file belongs to the IDE
- A running IDE keeps its lists in memory and overwrites the file. While the project is open there, edits wait in
  `.git/mx-git-viewer/pending-changelists.json` and are applied once it closes
- Repositories without `.idea` use `.git/mx-git-viewer/changelists.xml`

## Commands

```powershell
cargo run -- C:\path\to\repository
cargo test
cargo build --release
cargo run --release --example bench_log -- C:\path\to\repository
```
