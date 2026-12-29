#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod memory;
mod ui;

use futures::channel::mpsc::UnboundedReceiver;
use mx_git_viewer::instance::{self, Instance};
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
    ui::run(requested, folders);
}
