# MxGitViewer

A fast native Git client for Windows with the look and the workflow of the JetBrains **Git** and **Commit** tool
windows, without opening a project in an IDE.

## Features

- History graph with search (text, regex, hash) and branch, author, date and path filters
- Commit details with changed files, as a tree or a flat list
- Side-by-side diff with syntax highlighting and word-level changes
- Commit panel with changelists, partial commits, amend, commit and push, rollback and stash
- Changelists shared with JetBrains IDEs through `.idea/workspace.xml`
- Branches, tags and stashes: checkout, create, rename, delete, merge, rebase
- Cherry-pick, revert, reset, fetch, pull and push
- Conflicts: accept yours or theirs, mark as resolved, continue or abort
- Several repositories in tabs, refreshed automatically when files change

## Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+F` | Search the history |
| `Ctrl+Enter` | Commit, from the message field |
| `F5` | Refresh |
| `Esc` | Leave the diff |

## Build

Requires Rust 1.101 or later, the Visual Studio C++ build tools and Git for Windows.

```powershell
cargo build --release
```

The application is `target\release\mx-git-viewer.exe`. It takes an optional repository path.

## Changelists and running IDEs

Lists are read live. An IDE keeps its own copy in memory while a project is open, so changelist edits made in
MxGitViewer reach it once the project is closed. The commit panel shows when edits are waiting.
