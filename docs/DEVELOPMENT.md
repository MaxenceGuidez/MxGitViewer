# Development

The rules of the code, and what each file is for, are in [AGENTS.md](../AGENTS.md).

## Build

Requires Rust, the Visual Studio C++ build tools and Git for Windows. `rust-version` in `Cargo.toml` is the oldest version of
Rust that works.

```powershell
cargo build --release
cargo test
```

The application is `target\release\mx-git-viewer.exe`. It takes an optional folder.

## Installer

It needs [Inno Setup](https://jrsoftware.org/isinfo.php), only on the computer that builds it:

```powershell
winget install JRSoftware.InnoSetup.7
powershell -ExecutionPolicy Bypass -File installer\build.ps1
```

## Publish a version

GitHub builds and publishes a version when its tag is pushed, once the tests pass. The tag has the version of `Cargo.toml`,
and its message tells what is new:

```powershell
git tag -a v1.2.3 -m "MxGitViewer 1.2.3" -m "- What is new"
git push origin v1.2.3
```

Several versions can be sent in a row, each tag with its own push. They are built at the same time, and each one is
published once the one before it is. When one fails, the next ones are not published: run its failed jobs again, then
theirs.

## JetBrains plugin

It shares the changelists, and what is checked for the next commit, between MxGitViewer and a running IDE. It works
without network, and only looks at repositories opened in MxGitViewer. `since-build` in its `plugin.xml` is the oldest version
of the IDEs that it supports.

```powershell
powershell -ExecutionPolicy Bypass -File jetbrains-plugin\build.ps1
```

This uses the compiler and the libraries of an installed IDE, WebStorm unless `-Ide` gives the directory of another one.
Then, in the IDE: **Settings > Plugins > gear > Install Plugin from Disk**, and pick
`jetbrains-plugin\build\mx-git-viewer-link.zip`.

## Captures of the README

They are in `docs/images`, 1920×1080, each one in a dark theme, Graphite, and in a light one, Quartz.
