# MxGitViewer

A fast native Git client for Windows, with the look and the workflow of the **Git** and **Commit** tool windows of
JetBrains IDEs, without opening a project in an IDE.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/history-light.png">
  <img src="docs/images/history-dark.png" alt="The changes, a diff with boxes to pick its lines, and the history with its graph">
</picture>

**[Download for Windows](https://github.com/MaxenceGuidez/MxGitViewer/releases/latest/download/MxGitViewer-Setup.exe)** ·
[What is new](https://github.com/MaxenceGuidez/MxGitViewer/releases) · [Guide](docs/GUIDE.md) ·
[Development](docs/DEVELOPMENT.md)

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

### Read the history

- Graph of every branch, with a search and filters by branch, author, date and path
- Blame beside a file or both sides of a diff
- History of a file, followed through its renames

### Solve conflicts

Yours, the result and theirs, level with each other. Accept a side, both, or write the lines yourself.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/conflict-light.png">
  <img src="docs/images/conflict-dark.png" alt="A conflict in three panes: yours, the result and theirs">
</picture>

### Rewrite commits safely

Reword, squash, fixup, drop and move commits with the mouse. **Undo last rewrite** brings the old ones back, and a force
push never replaces the work of someone else.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/rebase-light.png">
  <img src="docs/images/rebase-dark.png" alt="The window of the interactive rebase, with commits to fixup and to drop">
</picture>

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
- In English or in French
- Panels that are placed where you want them

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/themes-light.png">
  <img src="docs/images/themes-dark.png" alt="The themes in the settings, each one drawn in its own colors">
</picture>

Nothing is sent anywhere: the settings and the logs stay on your computer. MxGitViewer only talks to your remotes, and to
GitHub to look for new versions.

## Shortcuts

| Shortcut | Action |
| --- | --- |
| `F1` | Help: what the icons and the colors mean, and every shortcut |
| `Alt+1` | Show or hide the files |
| `Alt+0` | Show or hide the changes |
| `Alt+9` | Show or hide the history |
| `Ctrl+P` | Find files |
| `Ctrl+F` | Search the open file, or the history when it has the focus or no file is open |
| `F3`, `Shift+F3` | Go to the next or previous result |
| `Ctrl+R` | Replace in the open file |
| `F2`, `Delete` | In the files, rename or delete |
| `Ctrl+C`, `Ctrl+X`, `Ctrl+V` | In the files, copy, cut or paste them |
| `Ctrl+D` | In the files, duplicate them |
| `Ctrl+S` | Save the open file now |
| `Enter` or double click | In the history of a file, open what the commit changed in it |
| `F5` | Refresh |
| `Ctrl+W` | Close the open file or diff |
| `Ctrl+Shift+M` | Switch between the simple and the complete interface |
| Middle click | Close a tab |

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
