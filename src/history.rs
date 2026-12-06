use chrono::{DateTime, Utc};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
};

#[derive(Clone, Copy)]
pub enum Operation {
    Snapshot,
    Clear(u64),
    Open,
}

enum Request {
    Save {
        directory: PathBuf,
        text: String,
        time: DateTime<Utc>,
        operation: Operation,
    },
    Open,
}

pub struct History {
    directory: PathBuf,
    worker: Option<Worker>,
}

struct Worker {
    requests: Sender<Request>,
    results: Receiver<(Operation, io::Result<()>)>,
    thread: JoinHandle<()>,
}

impl History {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            worker: None,
        }
    }

    pub fn save(&mut self, text: &str, operation: Operation) -> io::Result<()> {
        self.save_in(self.directory.clone(), text, operation)
    }

    pub fn save_in(
        &mut self,
        directory: PathBuf,
        text: &str,
        operation: Operation,
    ) -> io::Result<()> {
        self.send(Request::Save {
            directory,
            text: text.to_owned(),
            time: Utc::now(),
            operation,
        })
    }

    pub fn open(&mut self) -> io::Result<()> {
        self.send(Request::Open)
    }

    fn send(&mut self, request: Request) -> io::Result<()> {
        if self.worker.is_none() {
            let directory = self.directory.clone();
            let (requests, pending) = mpsc::channel();
            let (report, results) = mpsc::channel();
            let thread = thread::Builder::new()
                .name("dflow-history".into())
                .spawn(move || {
                    for request in pending {
                        let (operation, result) = match request {
                            Request::Save {
                                directory,
                                text,
                                time,
                                operation,
                            } => (operation, save(&directory, &text, time)),
                            Request::Open => (Operation::Open, open(&directory)),
                        };
                        let _ = report.send((operation, result));
                    }
                })?;
            self.worker = Some(Worker {
                requests,
                results,
                thread,
            });
        }
        self.worker
            .as_ref()
            .unwrap()
            .requests
            .send(request)
            .map_err(io::Error::other)
    }

    pub fn poll(&self) -> Option<(Operation, io::Result<()>)> {
        self.worker.as_ref()?.results.try_recv().ok()
    }

    pub fn finish(&mut self) -> Vec<(Operation, io::Result<()>)> {
        let Some(Worker {
            requests,
            results,
            thread,
        }) = self.worker.take()
        else {
            return Vec::new();
        };
        drop(requests);
        let _ = thread.join();
        results.into_iter().collect()
    }
}

impl Drop for History {
    fn drop(&mut self) {
        self.finish();
    }
}

fn save(directory: &Path, text: &str, time: DateTime<Utc>) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    let prefix = time.format("%Y-%m-%dT%H-%M-%S%.3fZ-").to_string();
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    temp.write_all(text.as_bytes())?;
    temp.as_file().sync_all()?;
    let mut suffix = [0; 8];
    getrandom::fill(&mut suffix).map_err(io::Error::other)?;
    let name = format!("{prefix}{:016x}.md", u64::from_ne_bytes(suffix));
    temp.persist_noclobber(directory.join(name))
        .map_err(|error| error.error)?;
    Ok(())
}

fn open(directory: &Path) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    Command::new("explorer.exe").arg(directory).spawn()?;
    Ok(())
}
