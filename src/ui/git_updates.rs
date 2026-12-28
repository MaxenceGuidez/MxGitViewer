use super::theme::*;
use super::widgets::{button, empty_state, icon};
use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::Scrollbar;
use gpui_component::text::TextView;
use gpui_component::Disableable as _;
use mx_git_viewer::git::releases::{self, Installer, Release, Version};
use mx_git_viewer::settings::Settings;
use std::path::PathBuf;
use std::time::Duration;

const FIRST_CHECK: Duration = Duration::from_secs(3);
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// Settings page about Git: the installed version, and the ones that can replace it.
pub struct GitUpdates {
    pub installed: Option<Version>,
    has_checked: bool,
    releases: Vec<Release>,
    error: Option<SharedString>,
    is_checking: bool,
    selected: Option<Version>,
    /// Bytes received so far.
    download: Option<(Version, u64)>,
    message: Option<SharedString>,
    list_scroll: ScrollHandle,
    notes_scroll: ScrollHandle,
    _task: Task<()>,
}

impl GitUpdates {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let task: Task<()> = cx.spawn(async move |this, cx| {
            // leave the startup to the repository
            cx.background_executor().timer(FIRST_CHECK).await;
            while this.update(cx, |this, cx| this.check(false, cx)).is_ok() {
                cx.background_executor().timer(CHECK_INTERVAL).await;
            }
        });
        Self {
            installed: None,
            has_checked: false,
            releases: Vec::new(),
            error: None,
            is_checking: false,
            selected: None,
            download: None,
            message: None,
            list_scroll: ScrollHandle::new(),
            notes_scroll: ScrollHandle::new(),
            _task: task,
        }
    }

    fn check(&mut self, is_forced: bool, cx: &mut Context<Self>) {
        if self.is_checking { return; }
        self.is_checking = true;
        cx.notify();
        let read = cx.background_executor().spawn(async move {
            let installed: Option<Version> = Version::installed();
            let releases: Result<Vec<Release>> = Settings::directory()
                .context("There is no folder for the application data")
                .and_then(|directory| releases::read(&directory.join("git-releases.json"), installed, is_forced));
            (installed, releases)
        });
        cx.spawn(async move |this, cx| {
            let (installed, releases) = read.await;
            let _ = this.update(cx, |this, cx| {
                this.is_checking = false;
                this.has_checked = true;
                this.installed = installed;
                match releases {
                    Ok(releases) => {
                        this.releases = releases;
                        this.error = None;
                    }
                    Err(error) => this.error = Some(format!("{error:#}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Latest version, when it is newer than the installed one.
    pub fn available(&self) -> Option<Version> {
        let latest: Version = self.releases.first()?.version;
        self.installed.is_none_or(|installed| installed < latest).then_some(latest)
    }

    pub fn needs_attention(&self) -> bool {
        self.has_checked && (self.installed.is_none() || self.available().is_some())
    }

    /// Starts over from the latest version.
    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        self.message = None;
        self.selected = None;
        self.check(false, cx);
    }

    fn shown(&self) -> Option<&Release> {
        match self.selected {
            Some(version) => self.releases.iter().find(|release| release.version == version),
            None => self.releases.first(),
        }
    }

    fn install(&mut self, version: Version, installer: Installer, cx: &mut Context<Self>) {
        if self.download.is_some() { return; }
        self.download = Some((version, 0));
        self.message = None;
        cx.notify();
        let name: String = format!("Git-{}.exe", version.to_string().replace(['(', ')'], "").replace(' ', "-"));
        let file: PathBuf = std::env::temp_dir().join("MxGitViewer").join(name);
        let target: PathBuf = file.clone();
        let download: Task<Result<()>> =
            cx.background_executor().spawn(async move { releases::download(&installer, &target) });
        let watched: PathBuf = file.clone();
        let progress: Task<()> = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let received: u64 = std::fs::metadata(&watched).map_or(0, |metadata| metadata.len());
                let updated = this.update(cx, |this, cx| {
                    if let Some((_, bytes)) = &mut this.download {
                        *bytes = received;
                    }
                    cx.notify();
                });
                if updated.is_err() { break; }
            }
        });
        cx.spawn(async move |this, cx| {
            let result: Result<()> = download.await;
            drop(progress);
            let _ = this.update(cx, |this, cx| {
                this.download = None;
                this.message = Some(match result.and_then(|()| launch(&file)) {
                    Ok(()) => "The installer is open. This page follows the new version once it is done.".into(),
                    Err(error) => format!("{error:#}").into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn render_version(&self, index: usize, release: &Release, cx: &mut Context<Self>) -> AnyElement {
        let version: Version = release.version;
        let is_shown: bool = self.shown().is_some_and(|shown| shown.version == version);
        let mark: Option<(&str, u32)> = match index {
            _ if self.installed == Some(version) => Some(("Installed", GREEN)),
            0 => Some(("Latest", LINK)),
            _ => None,
        };
        div()
            .id(index)
            .flex()
            .flex_none()
            .items_center()
            .h(CONTROL_HEIGHT)
            .px(px(10.))
            .gap(px(8.))
            .rounded(CONTROL_RADIUS)
            .when(is_shown, |row| row.bg(rgb(SELECTION)))
            .when(!is_shown, |row| row.hover(|style| style.bg(rgb(CONTROL_HOVER))))
            .child(version.to_string())
            .child(div().flex_1())
            .children(mark.map(|(label, color)| div().text_size(SMALL_FONT_SIZE).text_color(rgb(color)).child(label.to_owned())))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(version);
                this.notes_scroll.set_offset(gpui::Point::default());
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_notes(&self, release: &Release) -> AnyElement {
        div()
            .id("notes")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.notes_scroll)
            .p(px(14.))
            .child(
                div()
                    .pb(px(8.))
                    .text_color(rgb(TEXT_DIM))
                    .child(format!("Git {}, released on {}", release.version, release.date)),
            )
            .child(TextView::markdown(SharedString::from(release.page.clone()), release.notes.clone()))
            .into_any_element()
    }

    fn render_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let release: Option<Release> = self.shown().cloned();
        let page: Option<String> = release.as_ref().map(|release| release.page.clone());
        let target: Option<(Version, Installer)> =
            release.and_then(|release| Some((release.version, release.installer?)));
        let is_installed: bool = target.as_ref().is_some_and(|(version, _)| self.installed == Some(*version));
        let label: String = match (&self.download, &target) {
            (Some((version, received)), _) => format!("Downloading {version}, {} MB…", received / 1_000_000),
            (None, Some((version, _))) if is_installed => format!("{version} Is Installed"),
            (None, Some((version, installer))) => {
                format!("Download and Install {version} ({} MB)", installer.size / 1_000_000)
            }
            (None, None) => String::new(),
        };
        let is_disabled: bool = self.download.is_some() || target.is_none() || is_installed;
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                Button::new("refresh-versions")
                    .outline()
                    .h(CONTROL_HEIGHT)
                    .px(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(FONT_SIZE)
                            .child(icon("refresh-cw", px(14.), rgb(TEXT)))
                            .child(if self.is_checking { "Refreshing…" } else { "Refresh" }),
                    )
                    .disabled(self.is_checking)
                    .on_click(cx.listener(|this, _, _, cx| this.check(true, cx))),
            )
            .child(div().flex_1())
            .children(page.map(|page| {
                button("release-page", "Open Release Page").outline().on_click(move |_, _, cx| cx.open_url(&page))
            }))
            // older releases have no checksum to verify their installer with
            .when(target.is_some() || self.download.is_some(), |bar| {
                bar.child(button("install", label).primary().disabled(is_disabled).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some((version, installer)) = target.clone() {
                            this.install(version, installer, cx);
                        }
                    },
                )))
            })
    }
}

/// Opens the installer the way a double click does, so that Windows can ask for its permissions.
fn launch(installer: &std::path::Path) -> Result<()> {
    std::process::Command::new("explorer.exe").arg(installer).spawn().context("Cannot open the installer")?;
    Ok(())
}

impl Render for GitUpdates {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let installed: String =
            self.installed.map_or_else(|| "Git is not installed".to_owned(), |version| format!("You have Git {version}"));
        let state: String = match (self.available(), self.releases.is_empty()) {
            (Some(latest), _) => format!("Git {latest} is available"),
            (None, false) => "This is the latest version".into(),
            (None, true) => String::new(),
        };
        let versions: Vec<AnyElement> =
            self.releases.iter().enumerate().map(|(index, release)| self.render_version(index, release, cx)).collect();
        let notes: AnyElement = match (self.shown(), &self.error) {
            (Some(release), _) => self.render_notes(release),
            (None, Some(error)) => empty_state(error.clone()).into_any_element(),
            (None, None) => empty_state("Looking for versions…").into_any_element(),
        };
        let message: Option<SharedString> = self.message.clone().or_else(|| self.error.clone());
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("git-branch", px(15.), rgb(TEXT_DIM)))
                    .child(installed)
                    .child(div().text_color(rgb(if self.available().is_some() { LINK } else { GREEN })).child(state)),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .rounded(CONTROL_RADIUS)
                    .border_1()
                    .border_color(rgb(CONTROL_BORDER))
                    .bg(rgb(ISLAND))
                    .overflow_hidden()
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .w(px(200.))
                            .h_full()
                            .border_r_1()
                            .border_color(rgb(BORDER))
                            .child(
                                div()
                                    .id("versions")
                                    .flex()
                                    .flex_col()
                                    .size_full()
                                    .p(px(6.))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.list_scroll)
                                    .children(versions),
                            )
                            .child(Scrollbar::vertical(&self.list_scroll)),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(notes)
                            .child(Scrollbar::vertical(&self.notes_scroll)),
                    ),
            )
            .children(message.map(|message| div().text_color(rgb(TEXT_DIM)).child(message)))
            .child(self.render_actions(cx))
    }
}
