mod assets;
mod branches_panel;
mod commit_panel;
mod details_panel;
mod diff_panel;
mod files_panel;
mod git_updates;
mod graph_view;
mod highlight;
mod inclusion;
mod log_panel;
mod model;
mod prompt;
mod repo_view;
mod theme;
mod time;
mod tree;
mod widgets;
mod workspace;

use gpui::{App, AppContext as _, Bounds, Entity, WindowBounds, WindowOptions, point, px, size};
use gpui_component::{Root, TitleBar};
use mx_git_viewer::settings::Settings;
use std::path::PathBuf;
use workspace::Workspace;

pub fn run(requested: Option<PathBuf>) {
    let settings: Settings = Settings::load();
    gpui_platform::application().with_assets(assets::Assets).run(move |cx: &mut App| {
        if let Err(error) = theme::install(cx) {
            eprintln!("Cannot load fonts: {error:#}");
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
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.open_window(options, move |window, cx| {
            window.set_window_title("MxGitViewer");
            let workspace: Entity<Workspace> = cx.new(|cx| Workspace::new(settings, requested, window, cx));
            cx.new(|cx| Root::new(workspace, window, cx))
        })
        .detach();
        cx.activate(true);
    });
}
