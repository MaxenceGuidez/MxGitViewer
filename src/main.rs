#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod memory;
mod ui;

use std::path::PathBuf;

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    let requested: Option<PathBuf> = std::env::args_os().nth(1).map(PathBuf::from);
    ui::run(requested);
}
