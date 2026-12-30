#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ui;

use futures::channel::mpsc::UnboundedReceiver;
use futures::channel::oneshot::Receiver;
use mx_git_viewer::instance::{self, Instance};
use mx_git_viewer::{logs, memory};
use mx_git_viewer::settings::Settings;
use std::path::PathBuf;

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    // a relative one would be another repository for the tabs
    let requested: Option<PathBuf> =
        std::env::args_os().nth(1).map(|path| std::path::absolute(&path).unwrap_or(path.into()));
    let folders: Option<UnboundedReceiver<Option<PathBuf>>> = match instance::start(requested.as_deref()) {
        Instance::HandedOver => return,
        Instance::First(folders) => Some(folders),
        Instance::Unknown => None,
    };
    // nothing is stored for the user without a folder for it
    let has_crashed: Option<Receiver<bool>> = Settings::logs().map(logs::start);
    if let Some(folder) = &requested {
        logs::info(format_args!("Asked to open {}", folder.display()));
    }
    ui::run(requested, folders, has_crashed);
    logs::end();
}
