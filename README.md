# MxGitViewer

A fast native Git client for Windows with the look and the workflow of the JetBrains **Git** and **Commit** tool
windows, without opening a project in an IDE.

## Install

Download [MxGitViewer-Setup.exe](https://github.com/MaxenceGuidez/MxGitViewer/releases/latest/download/MxGitViewer-Setup.exe)
and open it. It installs for you only, without an administrator, and can add **Open with MxGitViewer** to the menu of
folders. The installer is not signed: Windows shows a warning the first time, with **More info**, then **Run anyway**.

Git for Windows is needed too: MxGitViewer offers to install it as long as it is missing. The first start asks which
language and which interface to use, simple or complete. The first commit asks for your name and your e-mail, if Git
does not have them yet.

## Features

- History graph with search (text, regex, hash) and branch, author, date and path filters
- Blame: who wrote each line, when and in which commit, beside the text of a file or both sides of a diff. It follows your
  edits, and a click shows the commit in the history
- Complete history of a file, followed through its renames: right-click its tab or its row, then **Show history**
- Commit details with changed files, as a tree or a flat list
- Side-by-side diff with syntax highlighting and word-level changes. The current version is edited right there, the old one
  is read-only. The arrows take the cursor from a change to the next, on the side where it is
- The commit you are on is ringed in the graph. With local changes, a hollow node, **Uncommitted changes**, sits above it:
  right-click it to roll everything back, or to send the new files to the recycle bin
- Images of about any format, in files and before and after a change: PNG, JPEG, GIF, WebP, AVIF, JPEG XL, SVG, TIFF, PSD,
  DDS, EXR and more, animated ones included. HEIC and the raw files of cameras use the codecs installed in Windows
- Markdown files as formatted pages, with their images, their tables and links that open the files they lead to. A
  diff can show both versions of the page
- Markdown files and SVG images in three views: editor, editor and preview, or preview
- One search for every text, with whole words, case and expressions: files, each side of a diff and pages of Markdown. It
  also replaces in what can be edited
- Files edited in place, saved as you type, without autocompletion
- Blocks of code, comments and sections of Markdown that fold, indentation guides, and the brackets around the cursor
- Changes since the last commit marked beside the line numbers: a click shows the old lines, goes to the next change,
  rolls back or opens the diff
- Files and folders created, renamed, copied, moved and deleted, with the clipboard of Windows and its recycle bin. Several
  at once with `Ctrl+click` and `Shift+click`
- Files dropped from the Explorer: on the list of files, they move or are copied where they are dropped, `Ctrl` copies and
  `Shift` moves. In the middle of the window, they open, even from outside of the repository: their tab is orange
- Files dragged to other applications, from the files, the changes, a commit or a tab. They are copied, `Shift` moves them,
  and the ones of a commit leave as they were in it
- Help with the words of Git and their commands, the meaning of every icon and color, and the types of files that each icon stands for
- Logs of everything that happens, one file per day: actions, commands of Git, errors and crashes. **Help > Logs** shows them
  with a color for each kind, filters and a search. They never leave the computer, and passwords are hidden
- Properties of any file or folder: size, dates, encoding, last commit
- Commit of whole files, blocks of changes or single lines
- Changelists that can be dragged in any order, commit and push, rollback and stash. What is rolled back goes to the
  recycle bin
- Errors of Git in plain words, with a button for what to do next, and the answer of Git one click away
- Files of the working directory, as a tree or a flat list, colored by Git status, with or without the hidden ones
- One dialog to select files and directories, with a search: to find files, roll back, move to a changelist or filter the
  history
- Files and diffs in tabs that can be dragged in any order, in the middle of the window
- Branch switcher with search in the title bar
- Changelists shared with JetBrains IDEs through `.idea/workspace.xml`, or live with a plugin
- Branches, tags and stashes: checkout, create, rename, delete, merge, rebase
- Annotated tags: the message of a version, who made it and when, in the details of its commit. A tag is blue when the
  server has it, and grey when it is only on this computer
- **Push** first shows what leaves: the commits, where they go, and the tags that the server does not have, to check the
  ones to send. A new tag can also go to the server as soon as it is created
- Several remotes: add, rename, change or remove them, fetch from one of them, and push a branch or a tag to any
- Interactive rebase: reword, squash, fixup, drop and move commits, with the mouse. **Undo last rewrite** brings the
  old ones back
- Cherry-pick, revert, undo, reset, fetch, pull and push
- Expert interface to rewrite what is already pushed, with a force push that never replaces the work of someone else
- Remotes checked in the background, so that the commits to pull and to push are always up to date
- A merge or a rebase in progress shows at the top of the window, with what to do next
- Conflicts in three panes: yours, the result and theirs, level with each other. Accept a side, both, or write the lines
  yourself, then go on with the merge. Files with the markers of Git are one click away, with the same progress
- Status bar with the repository, the path of the open file and whatever is running. The repository opens in the Explorer,
  and each folder of the path shows in the files
- Simple interface for those who only commit, pull, push, roll back and switch branches
- In English or in French, where the words of Git stay in English
- Tooltips that explain the words of Git, in every interface
- Appearance settings: repositories as tabs or as a dropdown, Git actions in the center or on the right, open panels
  and their sizes the same everywhere or own to each repository
- Settings with the versions of Git for Windows: what is installed, what is new, release notes and installation
- Settings that go back to defaults, or an application that starts over from nothing, in one click
- One window: a folder opened from the Explorer joins the tabs of the one that is there
- Several repositories in tabs, opened or cloned, refreshed automatically when files change
- Folders that are not repositories open too, and become one from the application
- Panels placed like in JetBrains IDEs: drag the button of a panel to the top left, the bottom left or the top right.
  Each place shows one panel at a time, and every border can be dragged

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
| `Ctrl+S` | Save the open file now |
| `Enter` or double click | In the history of a file, open what the commit changed in it |
| `F5` | Refresh |
| `Ctrl+W` | Close the open file or diff |
| `Ctrl+Shift+M` | Switch between the simple and the complete interface |
| Middle click | Close a tab |

## Simple interface

**Settings > Appearance** or `Ctrl+Shift+M` leaves on screen only what it takes to look at changes, commit, pull, push,
roll back and switch branches. Everything else comes back as it was with the complete interface. Hidden files are not
listed until asked for with the eye of the **Files** panel. A filter of the history that was on stays visible, so that it
can be cleared.

## Expert interface

**Settings > Appearance** only: `Ctrl+Shift+M` never leads to it. It allows what the complete interface refuses on commits
that a remote already has: undo, reword, drop and interactive rebase, then **Force push**. Tags can be moved and deleted
on the server too. All of it is written in pink, and the other interfaces do not show it.

A force push first lists the commits that leave the server, and is refused when someone pushed there meanwhile.

## Folders without a repository

Any folder can be opened. Without a repository, only its files show. **Create repository** asks for a branch and an
optional remote, suggests a `.gitignore` made for what the folder holds, and can commit every file right away. A folder
opened here also notices when a repository is created in it, or deleted, by something else.

## Edit a file

Open it from the **Files** panel and type. It is saved half a second later, with the line endings and the encoding it
had. When another application changes the file at the same time, nothing is overwritten: a bar asks which version to
keep. Files that are not in Unicode, and those that are too large, can only be read.

## What is written in a repository

Nothing that Git can see: the application keeps its data in `.git/mx-git-viewer`, so there is nothing to ignore. A
plain folder stays untouched. Apart from the files that you edit, create, move or delete yourself, only two can change
outside of `.git`, on request: `.gitignore`, from a menu or when a
repository is created, and the `.idea/workspace.xml` of a JetBrains IDE when there is one and its changelists are edited.

## Commit a part of a file

Open a changed file from the **Changes** panel. The column between both versions has a box for each block of changes
and one for each line; `Shift+click` applies to every line in between. Lines left out stay in the working tree, and out
of the next commit until they are picked. Lines edited after being picked must be picked again.

## Repositories from someone else

A repository can hold settings and hooks that start programs. They do not come with a clone, but they do with a folder that
is copied or unzipped. MxGitViewer looks for them before anything runs, lists the programs and asks whether you trust the
repository. It asks once, and never for a repository without any.

## Remotes

The button beside the search of the branches lists the remotes of the repository, to add, rename, change or remove them.
New branches and tags go to `origin`, or to the one that `remote.pushDefault` names. With several remotes, the window of
the push and the menus of tags also push to the others.

The remotes of the repository on screen are fetched when it is opened or shown again, when the window comes back to the
front, then every minute. That becomes every five minutes while another window is in use, and nothing while this one is
minimized. A remote that does not answer is asked less and less often. This never asks for a password: the **Fetch**
button does, and so does **Pull**. Their tooltips tell when the remotes were checked for the last time.

## Updates of MxGitViewer and Git

The **Settings** button gets a dot when a new version of either is out. Versions come from their releases on GitHub,
checked at most once a day. To update itself, MxGitViewer closes, installs the new version and opens again.
Installers are downloaded from there on request only, and checked against their published SHA-256 before they open.

## Build

Requires Rust 1.101 or later, the Visual Studio C++ build tools and Git for Windows.

```powershell
cargo build --release
```

The application is `target\release\mx-git-viewer.exe`. It takes an optional folder.

The installer needs [Inno Setup 7](https://jrsoftware.org/isinfo.php), only on the computer that builds it:

```powershell
winget install JRSoftware.InnoSetup.7
powershell -ExecutionPolicy Bypass -File installer\build.ps1
```

GitHub builds and publishes a version when its tag is pushed, once the tests pass. The tag has the version of
`Cargo.toml`, and its message tells what is new:

```powershell
git tag -a v1.2.3 -m "MxGitViewer 1.2.3" -m "- What is new"
git push --follow-tags
```

## Changelists and running IDEs

Lists are read live. An IDE keeps its own copy in memory while a project is open, so changelist edits made in
MxGitViewer reach it once the project is closed. The link icon of the **Changes** panel turns yellow
while edits are waiting; its tooltip tells how the lists are shared.

### Live link

With the plugin of `jetbrains-plugin`, nothing waits: changelists, and the files and lines checked for the next commit,
are the same on both sides as soon as they change. It works in JetBrains IDEs since 2026.3, without network, and only looks at
repositories opened in MxGitViewer.

```powershell
powershell -ExecutionPolicy Bypass -File jetbrains-plugin\build.ps1
```

This uses the compiler and the libraries of an installed IDE, WebStorm unless `-Ide` gives the directory of another one.
Then, in the IDE: **Settings > Plugins > gear > Install Plugin from Disk**, and pick
`jetbrains-plugin\build\mx-git-viewer-link.zip`.

An IDE checks no file by default, whereas MxGitViewer checks those of the active changelist. While both are linked, the
IDE decides, except for the files that were already checked by hand in MxGitViewer when the IDE opened.

Only the order of the changelists stays apart. In an IDE that uses the staging area or the commit dialog in place of the
**Commit** tool window, the boxes of whole files stay apart too.

## License

[MIT](LICENSE): the code can be reused and changed by anyone who keeps the name of its author with it. The fonts in
`assets/fonts` have [their own license](assets/fonts/OFL.txt).
