//! Diagnostic log beside the `config` folder. Entries describe what happened and
//! never include transcripts, note text, credentials, addresses or error messages
//! that could quote them.

use chrono::Utc;
use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write},
    panic,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::Duration,
};

const MAX_BYTES: u64 = 512 * 1024;
static LOG: OnceLock<Sender<Entry>> = OnceLock::new();

enum Entry {
    Line(String),
    Flush(Sender<()>),
}

/// Starts logging to `logs/<app>.log` and records panics. Without this call,
/// as in tests, events are discarded.
pub fn start(settings: &Path, app: &'static str) {
    let Some(root) = settings.parent().and_then(Path::parent) else {
        return;
    };
    let path = root.join("logs").join(format!("{app}.log"));
    let (send, entries) = mpsc::channel();
    if LOG.set(send).is_err() {
        return;
    }
    let panic_path = path.clone();
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        // The payload can quote note text, so record only where it happened.
        let place = info.location().map_or_else(
            || "unknown location".into(),
            |place| format!("{}:{}", place.file(), place.line()),
        );
        let _ = write_line(&panic_path, &line(format_args!("panic at {place}")));
        previous(info);
    }));
    thread::spawn(move || {
        for entry in entries {
            match entry {
                Entry::Line(line) => {
                    let _ = write_line(&path, &line);
                }
                Entry::Flush(done) => {
                    let _ = done.send(());
                }
            }
        }
    });
    event(format_args!("started {app} {}", env!("CARGO_PKG_VERSION")));
}

/// Records a normal exit and waits briefly for pending entries.
pub fn finish() {
    event(format_args!("exited"));
    let (done, flushed) = mpsc::channel();
    if let Some(log) = LOG.get()
        && log.send(Entry::Flush(done)).is_ok()
    {
        let _ = flushed.recv_timeout(Duration::from_secs(1));
    }
}

pub(crate) fn update_check_failed() {
    event(format_args!("automatic update check failed"));
}

pub(crate) fn update_cache_save_failed() {
    event(format_args!("could not save update state"));
}

fn event(message: fmt::Arguments) {
    if let Some(log) = LOG.get() {
        let _ = log.send(Entry::Line(line(message)));
    }
}

fn line(message: fmt::Arguments) -> String {
    format!(
        "{} {message}\n",
        Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ")
    )
}

fn write_line(path: &Path, line: &str) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    if fs::metadata(path).is_ok_and(|file| file.len() + line.len() as u64 > MAX_BYTES) {
        fs::rename(path, previous(path))?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}

fn previous(path: &Path) -> PathBuf {
    path.with_extension("old.log")
}

/// Tags the events of one dictation so overlapping sessions can be told apart.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DictationLog(u64);

impl DictationLog {
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    pub(crate) fn event(self, message: fmt::Arguments) {
        event(format_args!("dictation {}: {message}", self.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_log_rolls_over_once_and_keeps_the_newest_entry() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("logs/dflow.log");
        write_line(&path, "first\n").unwrap();
        write_line(&path, "second\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\nsecond\n");

        for fill in ["a", "b"] {
            fs::write(&path, fill.repeat(MAX_BYTES as usize)).unwrap();
            write_line(&path, "newest\n").unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), "newest\n");
            assert!(
                fs::read_to_string(previous(&path))
                    .unwrap()
                    .starts_with(fill)
            );
        }
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);
    }
}
