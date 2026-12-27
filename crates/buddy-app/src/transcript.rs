//! What was said and done, as JSON lines: one file per local day under
//! Buddy's local data folder. Local only; `[voice] transcripts = false`
//! turns it off. Written on a thread of its own, so a slow disk never holds
//! up the voice.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;

use buddy_core::clock::LocalTime;
use serde_json::{Value, json};

/// The transcript writer. Lines are written in the order given; dropping it
/// writes what is queued, then ends.
pub struct Transcript {
    tx: Option<mpsc::Sender<(LocalTime, Value)>>,
    thread: Option<JoinHandle<()>>,
}

impl Transcript {
    /// Writes into `dir` (created if missing).
    pub fn start(dir: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let (tx, rx) = mpsc::channel::<(LocalTime, Value)>();
        let thread = std::thread::Builder::new()
            .name("buddy-transcript".into())
            .spawn(move || {
                let mut failed = false;
                for (at, line) in rx {
                    if let Err(e) = append(&dir, at, &line)
                        && !failed
                    {
                        // Said once, not once per line.
                        failed = true;
                        tracing::error!("can't write the transcript in {}: {e}", dir.display());
                    }
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            thread: Some(thread),
        })
    }

    /// Adds `line`, with the time.
    pub fn line(&self, mut line: Value) {
        let at = buddy_win::clock::now().0;
        line["time"] = json!(at.rfc3339());
        if let Some(tx) = &self.tx {
            let _ = tx.send((at, line));
        }
    }
}

impl Drop for Transcript {
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The file for `at`'s local day.
fn file_for(dir: &Path, at: LocalTime) -> PathBuf {
    dir.join(format!("{}.jsonl", at.date()))
}

fn append(dir: &Path, at: LocalTime, line: &Value) -> std::io::Result<()> {
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(file_for(dir, at))?;
    let mut text = serde_json::to_string(line).map_err(std::io::Error::other)?;
    text.push('\n');
    // One write per line: lines from one process never interleave.
    f.write_all(text.as_bytes())
}
