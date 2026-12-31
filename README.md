# MxGitViewer

A native Git client for Windows that aims to be the fastest one, and the nicest to look at.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/history-light.png">
  <img src="docs/images/history-dark.png" alt="The changes, a diff with boxes to pick its lines, and the history with its graph">
</picture>

**[Download for Windows](https://github.com/MaxenceGuidez/MxGitViewer/releases/latest/download/MxGitViewer-Setup.exe)** ·
[What is new](https://github.com/MaxenceGuidez/MxGitViewer/releases) · [Guide](docs/GUIDE.md) ·
[Development](docs/DEVELOPMENT.md)

## Why

I wanted a complete Git client like Sourcetree, as beautiful as the IDEs of JetBrains, and above all faster than anything
else. None had the three at once, so I am making it.

Speed is the main feature. The application is native, in Rust, and draws on the graphics card. Every change is judged by
what it costs at startup, on refresh and while scrolling, in small repositories as in huge ones.

## Install

Open the installer. It installs for you only, without an administrator, and can add **Open with MxGitViewer** to the menu
of folders. It is not signed: Windows shows a warning the first time, with **More info**, then **Run anyway**.

Git for Windows is needed too: MxGitViewer offers to install it when it is missing.

## Features

### Commit exactly what you want

- Whole files, blocks of changes or single lines, picked in the diff
- Changelists as in JetBrains IDEs, shared with them, even live with a plugin
- Side-by-side diffs with word-level changes, where the current version is edited in place
- What is rolled back goes to the recycle bin
- Stashes of the files you choose, with their content one click away

### Read the history

- Graph of every branch, with a search and filters by branch, author, date and path
- Blame beside a file or both sides of a diff
- History of a file, followed through its renames
- Any file taken back from an old commit

### Solve conflicts

Yours, the result and theirs, level with each other. Accept a side, both, or write the lines yourself.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/conflict-light.png">
  <img src="docs/images/conflict-dark.png" alt="A conflict in three panes: yours, the result and theirs">
</picture>

### Rewrite commits safely

Amend, reword, edit, squash, fixup, drop and move commits with the mouse. **Undo last rewrite** brings the old ones back,
and a force push never replaces the work of someone else.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/rebase-light.png">
  <img src="docs/images/rebase-dark.png" alt="The window of the interactive rebase, with commits to fixup and to drop">
</picture>

### Work on several branches

- Two branches compared: the commits that only one has, and the files that changed since both parted
- A branch merged as a single commit, with a squash
- Merged branches cleaned up at once, deleted branches and lost commits brought back
- Worktrees: another branch in its own folder and its own tab, while yours stays as it is
- Patches, to export commits or changes without a server, and to import the ones of others

### Work with servers

- **Push** first shows what leaves: the commits, where they go, and the tags to send
- Several remotes, checked in the background: what there is to pull and to push is always up to date
- Pull requests of GitHub, GitLab and the other hosts, one click away in the browser
- Submodules: what changed in them, and the missing ones cloned from the application

### Open any file

- Editor with syntax highlighting, folding, search and replace, saved as you type
- Images of about any format, before and after a change, and Markdown as formatted pages
- Files created, renamed, moved, and dragged from and to other applications

### Make it yours

- Dark and light themes, all named after minerals
- A simple interface for those who only commit, pull and push, a complete one, and an expert one
- Tooltips and a help that explain the words of Git, and its errors in plain words
- Shortcuts for everything common, listed in the settings, where they can be changed
- In English or in French
- Panels that are placed where you want them

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/themes-light.png">
  <img src="docs/images/themes-dark.png" alt="The themes in the settings, each one drawn in its own colors">
</picture>

Nothing is sent anywhere: the settings and the logs stay on your computer. MxGitViewer only talks to your remotes, and to
GitHub to look for new versions.

## Build

With Rust, the Visual Studio C++ build tools and Git for Windows:

```powershell
cargo build --release
```

[Development](docs/DEVELOPMENT.md) tells how to build the installer and the JetBrains plugin, and how versions are
published.

## License

[MIT](LICENSE): the code can be reused and changed by anyone who keeps the name of its author with it. The fonts in
`assets/fonts` have [their own license](assets/fonts/OFL.txt). **Help > Licenses** lists everything
else that the application is made of.

MxGitViewer is an independent project. It is neither made, sponsored nor approved by Atlassian or JetBrains, whose names
and products are their trademarks.
