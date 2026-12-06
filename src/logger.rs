//! Debug logger with a bounded in-memory ring buffer and optional timestamped file output.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

use chrono::Local;

use crate::config::config_dir;

const MAX_RING_ENTRIES: usize = 500;

struct LoggerState {
    enabled: bool,
    file: Option<File>,
    path: Option<PathBuf>,
    ring: VecDeque<String>,
}

static STATE: LazyLock<Mutex<LoggerState>> = LazyLock::new(|| {
    Mutex::new(LoggerState {
        enabled: false,
        file: None,
        path: None,
        ring: VecDeque::with_capacity(MAX_RING_ENTRIES),
    })
});

/// Initializes the debug logger.
///
/// When `debug` is `true`, creates `<config_dir>/debug-<timestamp>.log` and returns its path.
/// When `debug` is `false`, file logging is disabled while the in-memory ring buffer stays available.
pub fn init(debug: bool) -> io::Result<Option<PathBuf>> {
    let mut guard = STATE
        .lock()
        .map_err(|_| io::Error::other("logger mutex poisoned"))?;
    guard.enabled = debug;
    if !debug {
        return Ok(None);
    }

    let dir = config_dir();
    fs::create_dir_all(&dir)?;
    let filename = format!("debug-{}.log", Local::now().format("%Y%m%d-%H%M%S"));
    let path = dir.join(filename);
    let mut f = File::create(&path)?;
    let ts = Local::now().format("%Y/%m/%d %H:%M:%S%.6f");
    let _ = writeln!(f, "{ts} gnat debug log started");
    guard.file = Some(f);
    guard.path = Some(path.clone());
    Ok(Some(path))
}

/// Logs a debug message to the in-memory ring buffer and to the debug file if enabled.
pub fn debugf(msg: impl Into<String>) {
    let text = msg.into();
    let ts = Local::now().format("%Y/%m/%d %H:%M:%S%.6f");
    let formatted = format!("{ts} {text}");
    if let Ok(mut guard) = STATE.lock() {
        if guard.ring.len() >= MAX_RING_ENTRIES {
            guard.ring.pop_front();
        }
        guard.ring.push_back(formatted.clone());
        if guard.enabled
            && let Some(ref mut file) = guard.file
        {
            let _ = writeln!(file, "{formatted}");
            let _ = file.flush();
        }
    }
}

/// Returns a snapshot of recent log lines stored in the ring buffer.
pub fn recent_logs() -> Vec<String> {
    STATE
        .lock()
        .map(|g| g.ring.iter().cloned().collect())
        .unwrap_or_default()
}

/// Closes the debug log file if open.
pub fn close() {
    if let Ok(mut guard) = STATE.lock() {
        guard.file = None;
    }
}
