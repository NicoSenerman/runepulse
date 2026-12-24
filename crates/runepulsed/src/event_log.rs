use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pulse_protocol::StreamEvent;
use serde::Serialize;

use crate::state::{AppState, now_ms};

const MAX_LOG_BYTES: u64 = 50 * 1024 * 1024;

#[derive(Serialize)]
struct EventLogRecord<'a> {
    logged_ms: u64,
    host: &'a str,
    event: &'a StreamEvent,
}

/// Spawns an opt-in background JSONL flight recorder for all non-heartbeat `StreamEvent`s.
/// Useful for auditing live refactor sessions against `git log` without logging file contents.
pub fn spawn_event_logger(state: Arc<AppState>, path: PathBuf) {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Err(e) = fs::create_dir_all(parent)
    {
        tracing::warn!(path = %path.display(), error = %e, "failed to create event_log directory");
        return;
    }

    let mut rx = state.subscribe_events();
    let host = state.config.host_name.clone();
    tracing::info!(path = %path.display(), "JSONL event flight recorder enabled");

    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(StreamEvent::Heartbeat { .. }) => {}
                Ok(event) => {
                    let record = EventLogRecord {
                        logged_ms: now_ms(),
                        host: &host,
                        event: &event,
                    };
                    if let Ok(line) = serde_json::to_string(&record) {
                        let p = path.clone();
                        let _ = tokio::task::spawn_blocking(move || append_line(&p, &line)).await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    let marker = serde_json::json!({
                        "logged_ms": now_ms(),
                        "host": &host,
                        "lagged_events": skipped,
                    })
                    .to_string();
                    let p = path.clone();
                    let _ = tokio::task::spawn_blocking(move || append_line(&p, &marker)).await;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

fn append_line(path: &Path, line: &str) {
    if let Ok(meta) = fs::metadata(path)
        && meta.len() >= MAX_LOG_BYTES
    {
        let rotated = PathBuf::from(format!("{}.1", path.display()));
        let _ = fs::rename(path, rotated);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}
