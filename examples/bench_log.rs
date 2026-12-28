//! Measures the engine on a real repository: `cargo run --release --example bench_log -- <path>`

use mx_git_viewer::git::{details, graph::RowGraph, log, status};
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    let path: PathBuf = std::env::args_os().nth(1).map_or_else(|| ".".into(), PathBuf::from);
    let started: Instant = Instant::now();
    let mut loader: log::LogLoader = log::LogLoader::open(&path)?;
    println!("open repository      {:?}", started.elapsed());

    let started: Instant = Instant::now();
    let mut last: log::Snapshot = log::Snapshot::default();
    loader.load(&log::Scope::default(), |snapshot| {
        println!("{:>8} commits     {:?}", snapshot.len(), started.elapsed());
        last = snapshot;
    })?;

    let started: Instant = Instant::now();
    loader.load(&log::Scope::default(), |snapshot| last = snapshot)?;
    println!("refresh              {:?}", started.elapsed());

    let started: Instant = Instant::now();
    let middle: usize = last.len() / 2;
    let rows: Vec<RowGraph> = last.graph.rows(middle..middle + 60, &last.order, &last.commits, &last.extra_parents);
    let widest: u16 = rows.iter().map(RowGraph::width).max().unwrap_or(0);
    println!("60 graph rows        {:?} ({widest} lanes)", started.elapsed());

    let started: Instant = Instant::now();
    let filter: log::Filter = log::Filter { text: "fix".into(), ..log::Filter::default() };
    let matches: usize = filter.apply(&last, None)?.len();
    println!("search \"fix\"         {:?} ({matches} matches)", started.elapsed());

    let repo: gix::Repository = gix::open(&path)?;
    let mut slowest: Duration = Duration::ZERO;
    let sample: usize = last.len().min(200);
    let started: Instant = Instant::now();
    for row in 0..sample {
        let one: Instant = Instant::now();
        details::read(&repo, last.commit_at(row).id, details::Renames::Exact)?;
        slowest = slowest.max(one.elapsed());
    }
    if sample > 0 {
        println!("commit details       {:?} average, {slowest:?} slowest", started.elapsed() / sample as u32);
    }

    if let Some(workdir) = repo.workdir() {
        let started: Instant = Instant::now();
        let changes: usize = status::read(workdir, repo.git_dir())?.changes.len();
        println!("status               {:?} ({changes} changes)", started.elapsed());
    }
    Ok(())
}
