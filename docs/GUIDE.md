# Guide

How MxGitViewer behaves, where it is not obvious. The words of Git, the icons and the colors are explained in the
application, with `F1`.

## Simple interface

**Settings > Appearance** or `Ctrl+Shift+M` leaves on screen only what it takes to look at changes, commit, pull, push,
roll back and switch branches. Everything else comes back as it was with the complete interface. The changes are a single
list there, without changelists, and new files are green. Hidden files are not listed until asked for with the eye of the
**Files** panel. A filter of the history that was on stays visible, so that it can be cleared.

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

Open it from the **Files** panel and type. It is saved as soon as you pause, with the line endings and the encoding it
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

In the list of branches, drag the title of a section over another one to change their order.

The remotes of the repository on screen are fetched when it is opened or shown again, when the window comes back to the
front, then regularly: less often while another window is in use, and never while this one is minimized. A remote that does
not answer is asked less and less often. This never asks for a password: the **Fetch** button does, and so does **Pull**.
Their tooltips tell when the remotes were checked for the last time.

## Updates of MxGitViewer and Git

The **Settings** button gets a dot when a new version of either is out. Versions come from their releases on GitHub,
checked at most once a day. To update itself, MxGitViewer closes, installs the new version and opens again.
Installers are downloaded from there on request only, and checked against their published SHA-256 before they open.

## Changelists and running IDEs

Lists are read live. An IDE keeps its own copy in memory while a project is open, so changelist edits made in
MxGitViewer reach it once the project is closed. The link icon of the **Changes** panel turns yellow
while edits are waiting; its tooltip tells how the lists are shared.

With [the plugin](DEVELOPMENT.md#jetbrains-plugin), nothing waits: changelists, and the files and lines checked for the next
commit, are the same on both sides as soon as they change.

An IDE checks no file by default, whereas MxGitViewer checks those of the active changelist. While both are linked, the
IDE decides, except for the files that were already checked by hand in MxGitViewer when the IDE opened.

Only the order of the changelists stays apart. In an IDE that uses the staging area or the commit dialog in place of the
**Commit** tool window, the boxes of whole files stay apart too.
