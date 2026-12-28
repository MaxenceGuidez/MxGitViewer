# MxGitViewer

A fast native Git client for Windows with the look and the workflow of the JetBrains **Git** and **Commit** tool
windows, without opening a project in an IDE.

## Features

- History graph with search (text, regex, hash) and branch, author, date and path filters
- Complete history of a file, followed through its renames: right-click its tab or its row, then **Show History**
- Commit details with changed files, as a tree or a flat list
- Side-by-side diff with syntax highlighting and word-level changes
- Commit of whole files, blocks of changes or single lines
- Changelists that can be dragged in any order, amend, commit and push, rollback and stash
- Files of the working directory, as a tree or a flat list, colored by Git status, with or without the hidden ones
- One dialog to select files and directories, with a search: to find files, roll back, move to a changelist or filter the
  history
- Files and diffs in tabs, in the middle of the window
- Branch switcher with search in the title bar
- Changelists shared with JetBrains IDEs through `.idea/workspace.xml`, or live with a plugin
- Branches, tags and stashes: checkout, create, rename, delete, merge, rebase
- Cherry-pick, revert, reset, fetch, pull and push
- Conflicts: accept yours or theirs, mark as resolved, continue or abort
- Appearance settings: repositories as tabs or as a dropdown, Git actions in the center or on the right
- Settings with the versions of Git for Windows: what is installed, what is new, release notes and installation
- Settings that go back to defaults, or an application that starts over from nothing, in one click
- Several repositories in tabs, opened or cloned, refreshed automatically when files change
- One arrangement for every repository, like JetBrains IDEs: drag the button of a panel to the top left, the bottom
  left or the top right to open it there. Each place shows one panel at a time

## Shortcuts

| Shortcut | Action |
| --- | --- |
| `Alt+1` | Show or hide the files |
| `Alt+0` | Show or hide the changes |
| `Alt+9` | Show or hide the history |
| `Ctrl+P` | Find files |
| `Ctrl+F` | Search the history |
| `Enter` or double click | In the history of a file, open what the commit changed in it |
| `Ctrl+Enter` | Commit, from the message field |
| `F5` | Refresh |
| `Ctrl+W` | Close the open file or diff |
| Middle click | Close a tab |

## Commit a part of a file

Open a changed file from the **Changes** panel. The column between both versions has a box for each block of changes
and one for each line; `Shift+click` applies to every line in between. Lines left out stay in the working tree, and out
of the next commit until they are picked. Lines edited after being picked must be picked again.

## Git updates

The **Settings** button gets a dot when a new version is out. Versions come from the releases of Git for Windows on
GitHub, checked at most once a day.
Installers are downloaded from there on request only, and checked against their published SHA-256 before they open.

## Build

Requires Rust 1.101 or later, the Visual Studio C++ build tools and Git for Windows.

```powershell
cargo build --release
```

The application is `target\release\mx-git-viewer.exe`. It takes an optional repository path.

## Changelists and running IDEs

Lists are read live. An IDE keeps its own copy in memory while a project is open, so changelist edits made in
MxGitViewer reach it once the project is closed. The **Changes** panel shows when edits are waiting.

### Live link

With the plugin of `jetbrains-plugin`, nothing waits: changelists and the lines picked for the next commit are the same
on both sides as soon as they change. It works in JetBrains IDEs since 2026.3, without network, and only looks at
repositories opened in MxGitViewer.

```powershell
powershell -ExecutionPolicy Bypass -File jetbrains-plugin\build.ps1
```

This uses the compiler and the libraries of an installed IDE, WebStorm unless `-Ide` gives the directory of another one.
Then, in the IDE: **Settings > Plugins > gear > Install Plugin from Disk**, and pick
`jetbrains-plugin\build\mx-git-viewer-link.zip`.

Two things stay apart: the box of a whole file that is not open in the IDE, and the order of the changelists.
