//! Human-friendly byte/duration parsers, number/byte formatters, and Unicode sparklines.

use std::time::Duration;

use crate::eval::EvalError;

/// Parses human-friendly byte size strings (`10TB`, `1.5GB`, `500MB`, `64KB`, `100B`, or raw integer).
///
/// Empty string returns `Ok(-1)` (indicating unlimited in JetStream configuration).
pub fn parse_bytes(s: &str) -> Result<i64, EvalError> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(-1);
    }

    let upper = trimmed.to_uppercase();
    let multipliers: &[(&str, i64)] = &[
        ("TB", 1024_i64 * 1024 * 1024 * 1024),
        ("GB", 1024_i64 * 1024 * 1024),
        ("MB", 1024_i64 * 1024),
        ("KB", 1024_i64),
        ("B", 1_i64),
    ];

    for &(suffix, mult) in multipliers {
        if let Some(num_str) = upper.strip_suffix(suffix) {
            let num_str = num_str.trim();
            let n = num_str
                .parse::<f64>()
                .map_err(|_| EvalError::Parse(format!("invalid byte value: {trimmed}")))?;
            if n < 0.0 {
                return Err(EvalError::Parse("byte value must be positive".to_string()));
            }
            return Ok((n * (mult as f64)) as i64);
        }
    }

    let n = upper
        .parse::<i64>()
        .map_err(|_| EvalError::Parse(format!("invalid byte value: {trimmed}")))?;
    if n < 0 {
        return Err(EvalError::Parse("byte value must be positive".to_string()));
    }
    Ok(n)
}

/// Parses a duration string supporting `"7d"` day suffix as well as Go-style units (`h`, `m`, `s`, `ms`, `us`, `ns`).
pub fn parse_duration(s: &str) -> Result<Duration, EvalError> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(Duration::ZERO);
    }

    if let Some(num_str) = trimmed.strip_suffix('d') {
        let n = num_str
            .trim()
            .parse::<f64>()
            .map_err(|_| EvalError::Parse(format!("invalid duration: {trimmed}")))?;
        if n < 0.0 {
            return Err(EvalError::Parse(
                "duration must be non-negative".to_string(),
            ));
        }
        return Ok(Duration::from_secs_f64(n * 86_400.0));
    }

    parse_go_duration(trimmed)
}

fn parse_go_duration(s: &str) -> Result<Duration, EvalError> {
    let mut rest = s;
    let mut total_nanos: f64 = 0.0;
    let mut parsed_any = false;

    while !rest.is_empty() {
        let num_end = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(rest.len());
        if num_end == 0 {
            return Err(EvalError::Parse(format!("invalid duration: {s}")));
        }
        let val = rest[..num_end]
            .parse::<f64>()
            .map_err(|_| EvalError::Parse(format!("invalid duration: {s}")))?;
        rest = &rest[num_end..];

        let unit_end = rest
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(rest.len());
        let unit = &rest[..unit_end];
        rest = &rest[unit_end..];

        let mult_nanos = match unit {
            "ns" => 1.0,
            "us" | "µs" | "μs" => 1_000.0,
            "ms" => 1_000_000.0,
            "s" => 1_000_000_000.0,
            "m" => 60.0 * 1_000_000_000.0,
            "h" => 3600.0 * 1_000_000_000.0,
            _ => return Err(EvalError::Parse(format!("invalid duration unit in: {s}"))),
        };
        total_nanos += val * mult_nanos;
        parsed_any = true;
    }

    if !parsed_any || total_nanos < 0.0 {
        return Err(EvalError::Parse(format!("invalid duration: {s}")));
    }
    Ok(Duration::from_nanos(total_nanos as u64))
}

/// Parses an optional integer string; empty returns `Ok(-1)`.
pub fn parse_optional_i64(s: &str) -> Result<i64, EvalError> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(-1);
    }
    trimmed
        .parse::<i64>()
        .map_err(|_| EvalError::Parse(format!("invalid number: {trimmed}")))
}

/// Produces a compact Unicode sparkline string (`▁▂▃▄▅▆▇█`) from a `f64` slice.
pub fn mini_sparkline(data: &[f64], width: usize) -> String {
    if data.is_empty() || width == 0 {
        return String::new();
    }
    const SPARKS: &[char] = &['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let mut max = data[0];
    for &v in data {
        if v > max {
            max = v;
        }
    }
    if max <= 0.0 {
        max = 1.0;
    }

    let step = (data.len() / width).max(1);
    let mut result = String::with_capacity(width * 3);
    let mut count = 0;
    let mut i = 0;
    while i < data.len() && count < width {
        let ratio = (data[i] / max).clamp(0.0, 1.0);
        let idx = (ratio * ((SPARKS.len() - 1) as f64)) as usize;
        result.push(SPARKS[idx.min(SPARKS.len() - 1)]);
        count += 1;
        i += step;
    }
    result
}

/// Formats a byte count into `B`, `KB`, `MB`, `GB`, or `TB`.
pub fn format_bytes(b: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    const TB: u64 = GB * 1024;

    if b >= TB {
        format!("{:.1} TB", (b as f64) / (TB as f64))
    } else if b >= GB {
        format!("{:.1} GB", (b as f64) / (GB as f64))
    } else if b >= MB {
        format!("{:.1} MB", (b as f64) / (MB as f64))
    } else if b >= KB {
        format!("{:.1} KB", (b as f64) / (KB as f64))
    } else {
        format!("{b} B")
    }
}

/// Formats a count into compact `K`, `M`, or `B` notation.
pub fn format_number(n: u64) -> String {
    if n < 1_000 {
        format!("{n}")
    } else if n < 1_000_000 {
        format!("{:.1}K", (n as f64) / 1_000.0)
    } else if n < 1_000_000_000 {
        format!("{:.1}M", (n as f64) / 1_000_000.0)
    } else {
        format!("{:.1}B", (n as f64) / 1_000_000_000.0)
    }
}

/// Formats a message rate (`msg/s`).
pub fn format_rate(v: f64) -> String {
    if v < 1.0 {
        format!("{v:.1}")
    } else {
        format_number(v as u64)
    }
}

/// Formats a byte rate (`B/s`, `KB/s`, `MB/s`).
pub fn format_bytes_rate(v: f64) -> String {
    format!("{}/s", format_bytes(v.max(0.0) as u64))
}
