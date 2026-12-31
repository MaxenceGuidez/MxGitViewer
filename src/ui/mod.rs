mod assets;
mod blame_column;
mod branch_actions;
mod branch_care;
mod branch_picker;
mod branches_panel;
mod clone_dialog;
mod commit_panel;
mod details_panel;
mod diff_panel;
mod diff_view;
mod drops;
mod file_editor;
mod file_icons;
mod file_menu;
mod file_picker;
mod files_panel;
mod git_dialog;
mod graph_view;
mod highlight;
mod help_dialog;
mod host_logos;
mod identity_dialog;
mod image_view;
mod inclusion;
mod init_dialog;
mod layers;
mod layout;
mod log_panel;
mod logs_page;
mod licenses_page;
mod markdown_view;
mod merge_view;
mod model;
mod motion;
mod operation;
mod outline;
mod patching;
mod prompt;
mod paged_dialog;
mod properties_dialog;
mod rebase_dialog;
mod remotes_dialog;
mod push_dialog;
mod repo_view;
mod reset_dialog;
mod rewriting;
mod scale;
mod search_bar;
mod settings_dialog;
mod shortcuts;
mod shortcuts_page;
mod status_bar;
mod tab_strip;
mod tag_dialog;
mod text_search;
mod theme;
mod tips;
mod time;
mod tree;
mod updates;
mod viewer_panel;
mod welcome_dialog;
mod widgets;
mod workspace;
mod worktrees;

use futures::channel::mpsc::UnboundedReceiver;
use futures::channel::oneshot::Receiver;
use gpui::{App, AppContext as _, Bounds, Entity, WindowBounds, WindowOptions, point, px, size};
use gpui_component::{Root, TitleBar};
use model::Early;
use mx_git_viewer::git::trust;
use mx_git_viewer::logs;
use mx_git_viewer::settings::Settings;
use std::path::PathBuf;
use std::time::Instant;
use std::sync::LazyLock;
use workspace::Workspace;

/// `folders` comes from the applications that start while this one is open.
///
/// `has_crashed` tells whether the last session closed unexpectedly.
pub fn run(
    requested: Option<PathBuf>,
    folders: Option<UnboundedReceiver<Option<PathBuf>>>,
    has_crashed: Option<Receiver<bool>>,
) {
    let started: Instant = Instant::now();
    let settings: Settings = Settings::load();
    settings.appearance.language.apply();
    logs::keep(settings.appearance.logs.days());
    trust::trust(settings.trusted.iter().cloned());
    let first: Option<PathBuf> = requested.clone().or_else(|| settings.first_open().cloned());
    let early: Option<Early> = first.map(Early::open);
    LazyLock::force(&motion::CLOCK);
    gpui_platform::application().with_assets(assets::Assets).run(move |cx: &mut App| {
        motion::apply(settings.appearance.animations, cx);
        if let Err(error) = theme::install(settings.appearance.theme, cx) {
            logs::error(format_args!("Cannot load fonts: {error:#}"));
        }
        cx.set_global(layout::SharedLayout::new(settings.layout.clone(), settings.appearance));
        cx.set_global(shortcuts::ChosenShortcuts {
            disabled: settings.disabled_shortcuts.clone(),
            keys: settings.shortcuts.clone(),
        });
        if let Some(early) = early {
            cx.set_global(early);
        }
        let bounds: Bounds<gpui::Pixels> = match settings.window {
            Some([x, y, width, height]) => Bounds::new(point(px(x), px(y)), size(px(width), px(height))),
            None => Bounds::centered(None, size(px(1500.), px(900.)), cx),
        };
        let options: WindowOptions = WindowOptions {
            window_bounds: Some(if settings.maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            }),
            window_min_size: Some(size(px(900.), px(500.))),
            ..TitleBar::window_options()
        };
        // also called when Windows shuts down
        cx.on_app_quit(|_| {
            logs::end();
            std::future::ready(())
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.open_window(options, move |window, cx| {
            window.set_window_title("MxGitViewer");
            drops::install(window, cx);
            scale::install(window, settings.appearance.scale);
            let workspace: Entity<Workspace> = cx.new(|cx| Workspace::new(settings, requested, window, cx));
            if let Some(folders) = folders {
                workspace.update(cx, |_, cx| Workspace::follow(folders, window, cx));
            }
            let gpu: String = window.gpu_specs().map_or_else(
                || "unknown".into(),
                |gpu| [gpu.device_name, gpu.driver_name, gpu.driver_info].join(", ") + if gpu.is_software_emulated { ", emulated" } else { "" },
            );
            logs::info(format_args!(
                "Window ready · {} ms · scale {} · graphics card {gpu}",
                started.elapsed().as_millis(),
                window.scale_factor(),
            ));
            if let Some(has_crashed) = has_crashed {
                Workspace::tell_crash(has_crashed, window, cx);
            }
            cx.new(|cx| Root::new(workspace, window, cx))
        })
        .detach();
        cx.activate(true);
    });
}
