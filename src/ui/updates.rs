use super::motion::{Glide, Motion};
use super::theme::*;
use super::widgets::{TextButton, button, empty_state, icon, running_button};
use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, WeakEntity, Window, div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::scroll::Scrollbar;
use gpui_component::text::TextView;
use gpui_component::Disableable as _;
use mx_git_viewer::filesystem::shell;
use mx_git_viewer::git::releases::{self, Feed, Installer, Release, Version};
use mx_git_viewer::language::{later, tr, tr_error};
use mx_git_viewer::text;
use mx_git_viewer::logs;
use mx_git_viewer::settings::Settings;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FIRST_CHECK: Duration = Duration::from_secs(3);
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Product {
    Git,
    Application,
}

impl Product {
    fn name(self) -> &'static str {
        match self {
            Self::Git => "Git",
            Self::Application => "MxGitViewer",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Git => "git-branch",
            Self::Application => "download",
        }
    }

    fn feed(self) -> &'static Feed {
        match self {
            Self::Git => &releases::GIT,
            Self::Application => &releases::APPLICATION,
        }
    }

    fn installed(self) -> Option<Version> {
        match self {
            Self::Git => Version::installed(),
            Self::Application => Version::parse(env!("CARGO_PKG_VERSION")),
        }
    }
}

/// Page of the settings about a product: the installed version, and the ones that can replace it.
pub struct Updates {
    product: Product,
    installed: Option<Version>,
    has_checked: bool,
    releases: Vec<Release>,
    error: Option<SharedString>,
    is_checking: bool,
    motion: Motion,
    /// Part of the download on screen.
    filled: Glide,
    selected: Option<Version>,
    /// Bytes received so far.
    download: Option<(Version, u64)>,
    is_installing: bool,
    message: Option<SharedString>,
    list_scroll: ScrollHandle,
    notes_scroll: ScrollHandle,
    _task: Task<()>,
}

impl Updates {
    pub fn new(product: Product, cx: &mut Context<Self>) -> Self {
        let task: Task<()> = cx.spawn(async move |this, cx| {
            // leave the startup to the repository
            cx.background_executor().timer(FIRST_CHECK).await;
            while this.update(cx, |this, cx| this.check(false, cx)).is_ok() {
                cx.background_executor().timer(CHECK_INTERVAL).await;
            }
        });
        Self {
            product,
            installed: None,
            has_checked: false,
            releases: Vec::new(),
            error: None,
            is_checking: false,
            motion: Motion::default(),
            filled: Glide::default(),
            selected: None,
            download: None,
            is_installing: false,
            message: None,
            list_scroll: ScrollHandle::new(),
            notes_scroll: ScrollHandle::new(),
            _task: task,
        }
    }

    fn check(&mut self, is_forced: bool, cx: &mut Context<Self>) {
        if self.is_checking { return; }
        self.is_checking = true;
        self.motion.follow(true, |this| &mut this.motion, cx);
        cx.notify();
        let product: Product = self.product;
        let read = cx.background_executor().spawn(async move {
            let installed: Option<Version> = product.installed();
            let releases: Result<Vec<Release>> = Settings::directory()
                .context(later("There is no folder for the application data"))
                .and_then(|directory| releases::read(product.feed(), &directory, installed, is_forced));
            (installed, releases)
        });
        cx.spawn(async move |this, cx| {
            let (installed, releases) = read.await;
            let _ = this.update(cx, |this, cx| {
                this.is_checking = false;
                this.motion.follow(false, |this| &mut this.motion, cx);
                this.has_checked = true;
                this.installed = installed;
                match releases {
                    Ok(releases) => {
                        this.releases = releases;
                        this.error = None;
                    }
                    Err(error) => this.error = Some(tr_error(&format!("{error:#}")).into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Latest version, when it is newer than the installed one.
    fn available(&self) -> Option<Version> {
        let latest: Version = self.releases.first()?.version;
        self.installed.is_none_or(|installed| installed < latest).then_some(latest)
    }

    /// What the user should know without opening the page.
    pub fn notice(&self) -> Option<String> {
        if !self.has_checked { return None; }
        if self.installed.is_none() { return Some(text!("{value} was not found on this computer", value = self.product.name())); }
        self.available().map(|_| text!("a new version of {value} is available", value = self.product.name()))
    }

    /// Whether it was looked for and not found.
    pub fn is_missing(&self) -> bool {
        self.has_checked && self.installed.is_none()
    }

    pub fn installed(&self) -> Option<Version> {
        self.installed
    }

    /// How the installation goes, or why it does not.
    pub fn message(&self) -> Option<SharedString> {
        self.message.clone().or_else(|| self.error.clone())
    }

    /// Button that installs the latest version, once it is known.
    pub fn render_install(&self, label: &'static str, window: &Window, cx: &mut Context<Self>) -> Option<TextButton> {
        let release: &Release = self.releases.first()?;
        let (version, installer): (Version, Installer) = (release.version, release.installer.clone()?);
        let label: String = match self.download {
            Some((_, received)) => text!("Downloading, {value} MB…", value = received / 1_000_000),
            None => format!("{label} ({} {})", installer.size / 1_000_000, tr("MB")),
        };
        let filled: Option<f32> = self.download.map(|_| self.filled(window, cx));
        let is_busy: bool = self.download.is_some() || self.is_installing;
        Some(button("install-latest", label).filled(filled).disabled(is_busy).on_click(cx.listener(move |this, _, _, cx| {
            this.install(version, installer.clone(), cx);
        })))
    }

    /// Part of the download that is done, as the button shows it.
    fn filled(&self, window: &Window, cx: &Context<Self>) -> f32 {
        // the size on the disk is read a few times a second only
        let size: Option<u64> = self
            .download
            .and_then(|(version, _)| self.releases.iter().find(|release| release.version == version))
            .and_then(|release| release.installer.as_ref().map(|installer| installer.size));
        let received: f32 = match (self.download, size) {
            (Some((_, received)), Some(size)) => received as f32 / size.max(1) as f32,
            _ => 0.,
        };
        self.filled.toward(received, window, cx)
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
        if self.download.is_some() || self.is_installing { return; }
        self.download = Some((version, 0));
        self.message = None;
        cx.notify();
        let product: Product = self.product;
        let number: String = version.to_string().replace(['(', ')'], "").replace(' ', "-");
        let name: String = format!("{}-{number}.exe", product.name());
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
            let is_downloaded: bool = result.is_ok();
            let updated = this.update(cx, |this, cx| {
                this.download = None;
                this.is_installing = is_downloaded;
                this.message = Some(match result {
                    Ok(()) if product == Product::Application => tr("The application closes, and opens again up to date.").into(),
                    Ok(()) => tr("The installer is open. This page changes once it is done.").into(),
                    Err(error) => tr_error(&format!("{error:#}")).into(),
                });
                cx.notify();
            });
            if updated.is_err() || !is_downloaded { return; }
            if product == Product::Application {
                let _ = this.update(cx, |this, cx| this.replace_application(&file, cx));
                return;
            }
            let (closed, closing) = futures::channel::oneshot::channel::<Result<()>>();
            // for minutes: not on a thread that the rest of the application needs
            std::thread::spawn(move || closed.send(shell::run(&file)));
            let result: Result<()> = closing.await.unwrap_or(Ok(()));
            let _ = this.update(cx, |this, cx| {
                this.is_installing = false;
                this.message = result.err().map(|error| text!("Cannot open the installer: {error}", error = tr_error(&format!("{error:#}"))).into());
                this.check(false, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Files in use cannot be replaced: the installer opens the application again.
    fn replace_application(&mut self, installer: &Path, cx: &mut Context<Self>) {
        logs::info(format_args!("Start the installer {}", installer.display()));
        match std::process::Command::new(installer).args(["/SILENT", "/CLOSEAPPLICATIONS"]).spawn() {
            Ok(_) => cx.quit(),
            Err(error) => {
                self.is_installing = false;
                self.message = Some(text!("Cannot open the installer: {error}", error).into());
                cx.notify();
            }
        }
    }

    fn render_version(&self, index: usize, release: &Release, cx: &mut Context<Self>) -> AnyElement {
        let version: Version = release.version;
        let is_shown: bool = self.shown().is_some_and(|shown| shown.version == version);
        let mark: Option<(&str, u32)> = match index {
            _ if self.installed == Some(version) => Some((tr("Installed"), GREEN)),
            0 => Some((tr("Latest"), LINK)),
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
                logs::action(format_args!("Version {version}"));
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
                    .child(text!("{value} {other}, released on {third}", value = self.product.name(), other = release.version, third = release.date)),
            )
            .child(TextView::markdown(SharedString::from(release.page.clone()), release.notes.clone()))
            .into_any_element()
    }

    fn render_actions(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let release: Option<Release> = self.shown().cloned();
        let page: Option<String> = release.as_ref().map(|release| release.page.clone());
        let target: Option<(Version, Installer)> =
            release.and_then(|release| Some((release.version, release.installer?)));
        let is_installed: bool = target.as_ref().is_some_and(|(version, _)| self.installed == Some(*version));
        let label: String = match (&self.download, &target) {
            (Some((version, received)), _) => text!("Downloading {version}, {value} MB…", version, value = received / 1_000_000),
            (None, Some((version, _))) if is_installed => text!("{version} is installed", version),
            (None, Some((version, installer))) => {
                text!("Download and install {version} ({value} MB)", version, value = installer.size / 1_000_000)
            }
            (None, None) => String::new(),
        };
        let filled: f32 = self.filled(window, cx);
        let view: WeakEntity<Self> = cx.weak_entity();
        let is_disabled: bool = self.download.is_some() || self.is_installing || target.is_none() || is_installed;
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                running_button("check-updates", &self.motion, tr("Check for updates"), move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.check(true, cx));
                }),
            )
            .child(div().flex_1())
            .children(page.map(|page| {
                button("release-page", tr("Open release page")).outline().on_click(move |_, _, cx| cx.open_url(&page))
            }))
            // older releases have no checksum to verify their installer with
            .when(target.is_some() || self.download.is_some(), |bar| {
                bar.child(button("install", label).primary().filled(self.download.map(|_| filled)).disabled(is_disabled).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some((version, installer)) = target.clone() {
                            this.install(version, installer, cx);
                        }
                    },
                )))
            })
    }
}

impl Render for Updates {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name: &str = self.product.name();
        let installed: String = match self.installed {
            Some(version) => text!("You have {name} {version}", name, version),
            None => text!("{name} is not installed", name),
        };
        let state: String = match (self.available(), self.releases.is_empty()) {
            (Some(latest), _) => text!("{name} {latest} is available", name, latest),
            (None, false) => tr("This is the latest version").into(),
            (None, true) => String::new(),
        };
        let versions: Vec<AnyElement> =
            self.releases.iter().enumerate().map(|(index, release)| self.render_version(index, release, cx)).collect();
        let notes: AnyElement = match (self.shown(), &self.error) {
            (Some(release), _) => self.render_notes(release),
            (None, Some(error)) => empty_state(error.clone()).into_any_element(),
            (None, None) if self.has_checked => empty_state(tr("No version is published yet")).into_any_element(),
            (None, None) => empty_state(tr("Looking for versions…")).into_any_element(),
        };
        let message: Option<SharedString> = self.message.clone().or_else(|| self.error.clone().filter(|_| !self.releases.is_empty()));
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
                    .child(icon(self.product.icon(), px(15.), rgb(TEXT_DIM)))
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
                            // GPUI counts the padding of an empty list twice, and makes it scroll
                            .when(!self.releases.is_empty(), |list| list.child(Scrollbar::vertical(&self.list_scroll))),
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
            .child(self.render_actions(window, cx))
    }
}
