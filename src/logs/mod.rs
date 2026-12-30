//! Everything that happens in the application, in one file per day beside the settings. Nothing ever leaves this computer.
//!
//! A line is `10:14:03.512 18244 ACTION Push`: time, process, kind, text. The next lines of a text start with spaces.

mod crash;
mod mask;
mod read;
mod writer;

pub use read::{Day, Line, days, weight};
pub use writer::file_of;

use crate::memory;
use futures::channel::oneshot;
use jiff::Timestamp;
use serde::Serialize;
use serde_json::Value;
use std::fmt::{Debug, Display};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;
use writer::Writer;

/// Lines that can wait to be written. More of them would only fill the memory.
const MAX_PENDING: usize = 20_000;
/// Longest wait for the lines before a crash, or before the end.
const FLUSH_TIME: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The application starts, or goes on in the file of another day.
    Start,
    Info,
    /// What the user does.
    Action,
    /// A command of Git.
    Git,
    Warning,
    Error,
    Crash,
}

impl Kind {
    pub const ALL: [Self; 7] =
        [Self::Start, Self::Info, Self::Action, Self::Git, Self::Warning, Self::Error, Self::Crash];

    pub fn word(self) -> &'static str {
        match self {
            Self::Start => "START",
            Self::Info => "INFO",
            Self::Action => "ACTION",
            Self::Git => "GIT",
            Self::Warning => "WARN",
            Self::Error => "ERROR",
            Self::Crash => "CRASH",
        }
    }
}

struct Entry {
    time: Timestamp,
    kind: Kind,
    text: String,
}

enum Message {
    Entry(Entry),
    /// Delete the files that are older than this many days.
    Keep(u16),
    /// Answered once everything before is written.
    Flush(Sender<()>),
    End(Sender<()>),
}

struct Logger {
    directory: PathBuf,
    sender: Sender<Message>,
    pending: AtomicUsize,
    /// Lines that found too many others before them.
    lost: AtomicUsize,
    has_ended: AtomicBool,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();
/// Held while files are written, or deleted all at once.
static FILES: Mutex<()> = Mutex::new(());

fn files() -> MutexGuard<'static, ()> {
    FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts to write in this folder, from a thread that never slows the interface down.
///
/// The answer tells whether the last session closed unexpectedly.
pub fn start(directory: PathBuf) -> oneshot::Receiver<bool> {
    let started: Timestamp = Timestamp::now();
    let (answer, has_crashed) = oneshot::channel();
    let (sender, receiver) = channel();
    let logger: Logger = Logger {
        directory: directory.clone(),
        sender,
        pending: AtomicUsize::new(0),
        lost: AtomicUsize::new(0),
        has_ended: AtomicBool::new(false),
    };
    if LOGGER.set(logger).is_err() { return has_crashed; }
    crash::catch();
    if log::set_logger(&Libraries).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
    let run = move || {
        let mut writer: Writer = Writer::new(directory);
        let _ = answer.send(writer.open(started));
        serve(&mut writer, &receiver);
    };
    // without this thread, the application works and nothing is written
    let _ = std::thread::Builder::new().name("logs".into()).spawn(run);
    has_crashed
}

/// Time without a line before the thread gives back the memory that it does not use.
const REST: Duration = Duration::from_secs(3);

fn serve(writer: &mut Writer, receiver: &Receiver<Message>) {
    let Some(logger) = LOGGER.get() else { return };
    let mut entries: Vec<Entry> = Vec::new();
    let mut is_resting: bool = true;
    loop {
        let first: Message = match is_resting {
            true => match receiver.recv() {
                Ok(message) => message,
                Err(_) => return,
            },
            false => match receiver.recv_timeout(REST) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => {
                    memory::give_back();
                    is_resting = true;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            },
        };
        is_resting = false;
        // everything that came meanwhile goes in the same write
        for message in std::iter::once(first).chain(std::iter::from_fn(|| receiver.try_recv().ok())) {
            match message {
                Message::Entry(entry) => {
                    logger.pending.fetch_sub(1, Ordering::Relaxed);
                    entries.push(entry);
                }
                Message::Keep(days) => writer.keep(days),
                Message::Flush(done) => {
                    writer.write(entries.drain(..));
                    writer.write_repeats();
                    let _ = done.send(());
                }
                Message::End(done) => {
                    writer.write(entries.drain(..));
                    writer.close();
                    let _ = done.send(());
                }
            }
        }
        let lost: usize = logger.lost.swap(0, Ordering::Relaxed);
        if lost > 0 {
            entries.push(Entry { time: Timestamp::now(), kind: Kind::Warning, text: format!("{lost} lines came too fast to be written") });
        }
        writer.write(entries.drain(..));
        if entries.capacity() > 1_000 {
            entries = Vec::new();
        }
    }
}

/// Folder of the files, once the application writes some.
pub fn directory() -> Option<&'static Path> {
    LOGGER.get().map(|logger| logger.directory.as_path())
}

pub fn write(kind: Kind, text: impl Display) {
    let Some(logger) = LOGGER.get() else { return };
    if logger.pending.fetch_add(1, Ordering::Relaxed) >= MAX_PENDING {
        logger.pending.fetch_sub(1, Ordering::Relaxed);
        logger.lost.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let _ = logger.sender.send(Message::Entry(Entry { time: Timestamp::now(), kind, text: text.to_string() }));
}

pub fn info(text: impl Display) {
    write(Kind::Info, text);
}

/// What the user does.
pub fn action(text: impl Display) {
    write(Kind::Action, text);
}

pub fn warning(text: impl Display) {
    write(Kind::Warning, text);
}

pub fn error(text: impl Display) {
    write(Kind::Error, text);
}

/// Deletes the files that are older than this many days, now and every day.
pub fn keep(days: u16) {
    if let Some(logger) = LOGGER.get() {
        let _ = logger.sender.send(Message::Keep(days));
    }
}

/// Waits until everything is written, but never long.
pub fn flush() {
    wait_for(Message::Flush);
}

fn wait_for(message: impl FnOnce(Sender<()>) -> Message) {
    let Some(logger) = LOGGER.get() else { return };
    let (sender, done) = channel();
    if logger.sender.send(message(sender)).is_ok() {
        let _ = done.recv_timeout(FLUSH_TIME);
    }
}

/// The application closes as it should. Without this, the next one tells that it did not.
pub fn end() {
    let Some(logger) = LOGGER.get() else { return };
    if logger.has_ended.swap(true, Ordering::Relaxed) { return; }
    info("Closed");
    wait_for(Message::End);
}

/// Fields that are not the same in two values, as `name: before → after`.
pub fn differences<T: Serialize>(before: &T, after: &T) -> Vec<String> {
    let values = [before, after].map(|value| serde_json::to_value(value).unwrap_or_default());
    let [Value::Object(before), Value::Object(after)] = values else { return Vec::new() };
    after
        .iter()
        .filter(|(name, value)| before.get(*name) != Some(value))
        .map(|(name, value)| format!("{name}: {} → {value}", before.get(name).unwrap_or(&Value::Null)))
        .collect()
}

/// Runs what deletes the folder of the files, while nothing is written to them.
pub fn hold<T>(work: impl FnOnce() -> T) -> T {
    let _guard: MutexGuard<'_, ()> = files();
    work()
}

/// Runs what can panic on a damaged file, which is not a crash of the application.
pub fn expect_panics<T>(work: impl FnOnce() -> T) -> T {
    crash::expect(work)
}

/// Failures that the interface does not tell about.
pub trait Noted {
    /// Writes the failure, if there is one, after what could not be done.
    fn noted(self, what: impl Display) -> Self;
}

impl<T, E: Debug> Noted for Result<T, E> {
    fn noted(self, what: impl Display) -> Self {
        if let Err(error) = &self {
            warning(format_args!("{what}: {error:?}"));
        }
        self
    }
}

/// What the libraries complain about.
struct Libraries;

impl log::Log for Libraries {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) { return; }
        // nothing that the user asked for failed: these are for whoever reads the file
        warning(format_args!("{} ({})", record.args(), record.target()));
    }

    fn flush(&self) {
        flush();
    }
}
