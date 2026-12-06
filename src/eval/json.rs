//! JSON serialization and token-preserving indentation without HTML escaping.

use serde::Serialize;
use serde_json::Serializer;
use serde_json::ser::PrettyFormatter;

use crate::eval::EvalError;

/// Serializes `value` for terminal display and clipboard copy/export without HTML escaping.
///
/// An empty `indent` produces compact JSON; a non-empty `indent` (such as `"  "`) produces
/// multi-line indented JSON without a trailing newline.
pub fn marshal_display_json<T: Serialize + ?Sized>(
    value: &T,
    indent: &str,
) -> Result<Vec<u8>, EvalError> {
    let mut buf = Vec::new();
    if indent.is_empty() {
        let mut ser = Serializer::new(&mut buf);
        value
            .serialize(&mut ser)
            .map_err(|e| EvalError::Json(e.to_string()))?;
    } else {
        let formatter = PrettyFormatter::with_indent(indent.as_bytes());
        let mut ser = Serializer::with_formatter(&mut buf, formatter);
        value
            .serialize(&mut ser)
            .map_err(|e| EvalError::Json(e.to_string()))?;
    }
    if buf.ends_with(b"\n") {
        buf.pop();
    }
    Ok(buf)
}

/// Indents valid JSON strings with 2-space indentation while preserving exact raw number
/// and escape representations (matching Go's `json.Indent`). Returns `s` unchanged if invalid JSON.
pub fn format_json_pretty(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return s.to_string();
    }
    if serde_json::from_str::<serde_json::Value>(trimmed).is_err() {
        return s.to_string();
    }
    indent_json_tokens(trimmed, "", "  ").unwrap_or_else(|| s.to_string())
}

/// Indents valid JSON byte payloads with 2 spaces and leaves non-JSON payloads untouched.
pub fn format_preview_payload(data: &[u8]) -> String {
    let Ok(text) = std::str::from_utf8(data) else {
        return String::from_utf8_lossy(data).into_owned();
    };
    let trimmed = text.trim();
    if trimmed.is_empty() || serde_json::from_str::<serde_json::Value>(trimmed).is_err() {
        return text.to_string();
    }
    indent_json_tokens(trimmed, "", "  ").unwrap_or_else(|| text.to_string())
}

/// Indents a validated JSON string with `prefix` and `indent` per nesting level,
/// preserving exact token bytes (numbers, `\uXXXX` escapes, `<`, `>`, `&`).
pub fn indent_json_tokens(src: &str, prefix: &str, indent: &str) -> Option<String> {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len() + src.len() / 2);
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            let ch = src[i..].chars().next()?;
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += ch.len_utf8();
            continue;
        }

        match b {
            b' ' | b'\t' | b'\r' | b'\n' => {
                i += 1;
            }
            b'"' => {
                in_string = true;
                out.push('"');
                i += 1;
            }
            b'{' | b'[' => {
                let open = b as char;
                let close = if b == b'{' { b'}' } else { b']' };
                out.push(open);
                i += 1;
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == close {
                    out.push(close as char);
                    i += 1;
                } else {
                    depth += 1;
                    out.push('\n');
                    out.push_str(prefix);
                    for _ in 0..depth {
                        out.push_str(indent);
                    }
                }
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                out.push('\n');
                out.push_str(prefix);
                for _ in 0..depth {
                    out.push_str(indent);
                }
                out.push(b as char);
                i += 1;
            }
            b',' => {
                out.push(',');
                out.push('\n');
                out.push_str(prefix);
                for _ in 0..depth {
                    out.push_str(indent);
                }
                i += 1;
            }
            b':' => {
                out.push_str(": ");
                i += 1;
            }
            _ => {
                let ch = src[i..].chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }

    Some(out)
}
