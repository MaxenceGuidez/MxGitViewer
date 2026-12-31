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
that a remote already has: undo, amend, reword, drop and interactive rebase, then **Force push**. Tags can be moved and
deleted on the server too. All of it is written in pink, and the other interfaces do not show it.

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

## Compare two branches

**Compare with**, in the menu of a branch, takes the place of the details of a commit. The files are the ones that this branch
changed since it left yours, so what you did meanwhile does not show. The arrows above them swap both sides. A branch that
brings nothing is swapped by itself. The comparison follows both branches while it is on screen.

## Squash and merge

**Squash and merge** turns everything that a branch brings into a single commit on yours. Files that are not committed stay as
they are. When both branches changed the same lines, nothing happens: use the usual merge, which lets you solve the
conflicts. **Undo last rewrite**, in the menu of the new commit, takes it back.

Git does not link this commit to the branch, which still looks as if it was not merged. Delete it once you do not need it.

## The message of a commit

It is kept while the commit is not made, even when the application closes, and `Ctrl+Enter` commits. The clock beside
**Amend the last commit** takes back one of the last messages. Amending puts the checked changes in the last commit, or
only changes its message when nothing is checked.

## Pull when both sides have commits

The commits of the server are joined to yours as the settings of Git say, or with a merge when they say nothing.
**Settings > Git** can choose a merge or a rebase instead, for this application only.

## Stashes

**Stash changes** asks which files to put aside, the new ones included. Click a stash in the list of branches to look at
its files, then take everything back, or one file with **Take this version** in its menu. This entry is there for the
files of every commit too. When the file has changes that are not committed, your version goes to the recycle bin first.

## Search in every file

`Ctrl+Shift+F`, or the button above the files, looks for a text in the files as they are on the disk. Those that are not
text and very large ones are left out. **Include ignored files**, the eye beside the field, adds the ones that Git ignores,
here and in the search of files by their name, `Ctrl+P`: libraries and builds can make it slower. The magnifying glass
turns into a spinner until the search is over.

## Merged branches and lost commits

The **…** button above the branches has both. **Clean up merged branches** lists the branches whose changes are all in the
main one, even when they came there as a single commit, and deletes the checked ones. Those of the servers stay.

**Recover lost commits** lists the branches that were deleted and the commits that no branch has anymore. It reads what
Git remembers of the branches that were checked out here, a few weeks back: what was never on this computer is not there.

## Ignore spaces in a diff

The button above a diff takes the color off the lines where only spaces changed. They keep their box: they are committed all
the same, unless it is unchecked. It is off by default.

## Size and shortcuts

`Ctrl++`, `Ctrl+-` and `Ctrl+0` change the size of the whole interface, on top of the scale of Windows. **Shortcuts**,
in the settings, lists every shortcut and can turn each one off. Click on its keys to give it others.

**Reset to defaults**, in the settings, lists what is not as at first any more, and only resets what is checked.

## Edit a commit

**Edit**, in the interactive rebase, stops after a commit. Change its files, then **Continue**: every change goes in the
commit, along with the new files that are checked. **Abort** brings everything back as it was.

## Worktrees

A worktree is another folder of the same repository, on another branch. **New worktree**, in the menu of a branch, creates
one beside the repository and opens it in a tab. They are listed under the local branches as soon as there are several.

Removing one deletes its folder for good, along with the files that Git ignores there. Its branch and its commits stay.
Git refuses when something there is not committed.

## Patches

A patch is a file with changes, to send in a message or to keep. **Export as patch** writes one from a commit, a changelist or
some files, that you choose. The **Patch…** button above the changes exports and imports, as does the menu of a `.patch`
or `.diff` file. Importing one tells what it changes first.

The patch of a commit keeps its author and its message: it can be added as a commit, or only change your files. A patch
that does not fit changes nothing at all.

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
