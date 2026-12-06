//! User-defined shell command template expansion, flag injection, and execution.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use thiserror::Error;

/// Variables available for `{placeholder}` expansion in user command templates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandContext {
    pub stream: String,
    pub consumer: String,
    pub bucket: String,
    pub subject: String,
    pub key: String,

    pub server_url: String,
    pub domain: String,
    pub profile: String,
    pub credentials: String,
    pub args: Vec<String>,

    pub tls_cert_path: String,
    pub tls_key_path: String,
    pub tls_ca_path: String,
    pub tls_server_name: String,
    pub tls_skip_verify: bool,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CommandError {
    #[error("positional argument {{{0}}} not provided")]
    MissingPositionalArg(String),
    #[error("unknown variable {{{0}}}")]
    UnknownVariable(String),
    #[error("variable {{{0}}} is empty")]
    EmptyVariable(String),
    #[error("command execution failed: {0}")]
    Execution(String),
}

/// Wraps a value in single quotes for safe POSIX shell expansion (`'...'`, escaping `'` as `'\''`).
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Replaces `{var}` placeholders in `template` using `ctx`.
///
/// Returns a `CommandError` if a referenced variable is unknown, missing, or empty.
pub fn expand_cmd(template: &str, ctx: &CommandContext) -> Result<String, CommandError> {
    let mut out = String::with_capacity(template.len() + 32);
    let chars: Vec<char> = template.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '{' {
            let mut end = i + 1;
            while end < chars.len() && chars[end] != '}' {
                end += 1;
            }
            if end < chars.len() {
                let key: String = chars[i + 1..end].iter().collect();
                let val = match key.as_str() {
                    "stream" => ctx.stream.clone(),
                    "consumer" => ctx.consumer.clone(),
                    "bucket" => ctx.bucket.clone(),
                    "subject" => ctx.subject.clone(),
                    "key" => ctx.key.clone(),
                    "server_url" => ctx.server_url.clone(),
                    "domain" => ctx.domain.clone(),
                    "profile" => ctx.profile.clone(),
                    other => {
                        if let Ok(n) = other.parse::<usize>()
                            && n >= 1
                        {
                            let idx = n - 1;
                            if idx < ctx.args.len() {
                                ctx.args[idx].clone()
                            } else {
                                return Err(CommandError::MissingPositionalArg(key));
                            }
                        } else {
                            return Err(CommandError::UnknownVariable(key));
                        }
                    }
                };
                if val.is_empty() {
                    return Err(CommandError::EmptyVariable(key));
                }
                out.push_str(&shell_quote(&val));
                i = end + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }

    Ok(out)
}

/// Appends `--server`, `--creds`, and `--tls*` flags to `nats ` CLI commands so they
/// connect to the active profile's server. Only modifies commands starting with `"nats "`.
pub fn inject_connection_flags(cmd_str: &str, ctx: &CommandContext) -> String {
    if !cmd_str.starts_with("nats ") {
        return cmd_str.to_string();
    }

    let mut flags = Vec::new();
    if !ctx.server_url.is_empty() && !cmd_str.contains("--server") && !cmd_str.contains("-s ") {
        flags.push(format!("--server {:?}", ctx.server_url));
    }
    if !ctx.credentials.is_empty() && !cmd_str.contains("--creds") {
        flags.push(format!("--creds {:?}", ctx.credentials));
    }
    if !ctx.tls_cert_path.is_empty() && !cmd_str.contains("--tlscert") {
        flags.push(format!("--tlscert {:?}", ctx.tls_cert_path));
    }
    if !ctx.tls_key_path.is_empty() && !cmd_str.contains("--tlskey") {
        flags.push(format!("--tlskey {:?}", ctx.tls_key_path));
    }
    if !ctx.tls_ca_path.is_empty() && !cmd_str.contains("--tlsca") {
        flags.push(format!("--tlsca {:?}", ctx.tls_ca_path));
    }

    if flags.is_empty() {
        cmd_str.to_string()
    } else {
        format!("{cmd_str} {}", flags.join(" "))
    }
}

/// Splits a command string into arguments, respecting single quotes, double quotes, and `\"` escapes.
pub fn split_args(s: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for r in s.chars() {
        if escaped {
            current.push(r);
            escaped = false;
            continue;
        }
        if r == '\\' && quote == Some('"') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if r == q {
                quote = None;
            } else {
                current.push(r);
            }
            continue;
        }
        match r {
            '"' | '\'' => quote = Some(r),
            ' ' | '\t' => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(r),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

/// Executes a command string via `sh -c` and returns combined stdout + stderr output.
pub fn run(cmd_str: &str) -> Result<String, CommandError> {
    let output = Command::new("sh")
        .arg("-c")
        .arg(cmd_str)
        .output()
        .map_err(|e| CommandError::Execution(e.to_string()))?;

    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr);
    }

    if output.status.success() {
        Ok(combined)
    } else {
        Err(CommandError::Execution(if combined.trim().is_empty() {
            format!("exit status {}", output.status)
        } else {
            combined
        }))
    }
}

/// Executes a command string via `sh -c` and streams lines to `on_line`.
pub fn run_streaming<F>(cmd_str: &str, mut on_line: F) -> Result<(), CommandError>
where
    F: FnMut(String),
{
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(format!("{cmd_str} 2>&1"))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| CommandError::Execution(e.to_string()))?;

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            on_line(line);
        }
    }

    let status = child
        .wait()
        .map_err(|e| CommandError::Execution(e.to_string()))?;
    if status.success() {
        Ok(())
    } else {
        Err(CommandError::Execution(format!("exit status {status}")))
    }
}
