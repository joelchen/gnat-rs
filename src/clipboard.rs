//! Cross-platform clipboard helper with in-memory fallback for headless and test environments.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};

use thiserror::Error;

static LAST_COPIED: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));

#[derive(Debug, Error)]
pub enum ClipboardError {
    #[error("clipboard error: {0}")]
    Failed(String),
}

/// Copies `text` to the system clipboard and records it in the in-memory clipboard buffer.
///
/// In headless or CI environments where `xclip`/`pbcopy`/`clip` is unavailable,
/// the in-memory buffer succeeds so TUI yank operations remain functional and testable.
pub fn copy(text: &str) -> Result<(), ClipboardError> {
    if let Ok(mut guard) = LAST_COPIED.lock() {
        *guard = text.to_string();
    }

    let _ = try_os_clipboard(text);
    Ok(())
}

/// Returns the most recently copied string from the in-memory clipboard buffer.
pub fn last_copied() -> String {
    LAST_COPIED.lock().map(|g| g.clone()).unwrap_or_default()
}

fn try_os_clipboard(text: &str) -> Result<(), ClipboardError> {
    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else if cfg!(target_os = "windows") {
        &[("clip", &[])]
    } else {
        &[
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
            ("wl-copy", &[]),
        ]
    };

    for (program, args) in candidates {
        if let Ok(mut child) = Command::new(program)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if let Ok(status) = child.wait()
                && status.success()
            {
                return Ok(());
            }
        }
    }

    Err(ClipboardError::Failed(
        "no system clipboard binary succeeded".to_string(),
    ))
}
