//! Simple jq-like JSONPath evaluator supporting `.field`, `.nested`, `[idx]`, and `[*]`.

use serde_json::Value;

use crate::eval::EvalError;
use crate::eval::json::marshal_display_json;

/// A single parsed segment in a JSONPath expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathSegment {
    Field(String),
    Index(isize),
    Wildcard,
}

/// Applies a JSONPath expression to raw JSON `data` and returns pretty-formatted output.
///
/// Supported syntax:
/// - `.field` - access object field
/// - `.field.nested` - nested field access
/// - `.field[0]` - array index access
/// - `.[*].name` - iterate all array elements and extract field
/// - `.field[*]` - iterate all elements of an array field
pub fn evaluate_jsonpath(data: &[u8], path: &str) -> Result<String, EvalError> {
    if path.is_empty() {
        return Err(EvalError::InvalidPath("empty path".to_string()));
    }

    let root: Value =
        serde_json::from_slice(data).map_err(|e| EvalError::Json(format!("invalid JSON: {e}")))?;

    let segments = parse_jsonpath_segments(path)?;
    let results = walk_path(&root, &segments)?;
    format_result(&results)
}

/// Parses a `.`-prefixed JSONPath string into a sequence of [`PathSegment`]s.
pub fn parse_jsonpath_segments(path: &str) -> Result<Vec<PathSegment>, EvalError> {
    let trimmed = path.trim();
    let Some(mut rest) = trimmed.strip_prefix('.') else {
        return Err(EvalError::InvalidPath(
            "path must start with '.'".to_string(),
        ));
    };

    let mut segments = Vec::new();
    while !rest.is_empty() {
        if rest.starts_with('[') {
            let Some(end) = rest.find(']') else {
                return Err(EvalError::InvalidPath("unclosed bracket".to_string()));
            };
            let inner = &rest[1..end];
            rest = &rest[end + 1..];

            if inner == "*" {
                segments.push(PathSegment::Wildcard);
            } else {
                let idx = inner
                    .parse::<isize>()
                    .map_err(|_| EvalError::InvalidPath(format!("invalid index: {inner}")))?;
                segments.push(PathSegment::Index(idx));
            }
            if let Some(after_dot) = rest.strip_prefix('.') {
                rest = after_dot;
            }
            continue;
        }

        let end = rest.find(['.', '[']).unwrap_or(rest.len());
        let name = &rest[..end];
        if name == "*" {
            segments.push(PathSegment::Wildcard);
        } else if !name.is_empty() {
            segments.push(PathSegment::Field(name.to_string()));
        }
        rest = &rest[end..];
        if let Some(after_dot) = rest.strip_prefix('.') {
            rest = after_dot;
        }
    }

    if segments.is_empty() {
        return Err(EvalError::InvalidPath("empty path expression".to_string()));
    }
    Ok(segments)
}

/// Walks `value` along `segments` and returns the extracted JSON value.
pub fn walk_path(value: &Value, segments: &[PathSegment]) -> Result<Value, EvalError> {
    let mut current = value.clone();

    for (i, seg) in segments.iter().enumerate() {
        let remaining = &segments[i + 1..];
        match seg {
            PathSegment::Field(name) => {
                let Value::Object(obj) = &current else {
                    return Err(EvalError::TypeMismatch(format!(
                        "expected object at .{name}, got {}",
                        value_type_name(&current)
                    )));
                };
                let Some(val) = obj.get(name) else {
                    return Err(EvalError::FieldNotFound(format!(
                        "field '{name}' not found"
                    )));
                };
                current = val.clone();
            }
            PathSegment::Index(idx) => {
                let Value::Array(arr) = &current else {
                    return Err(EvalError::TypeMismatch(format!(
                        "expected array at [{idx}], got {}",
                        value_type_name(&current)
                    )));
                };
                if *idx < 0 || (*idx as usize) >= arr.len() {
                    return Err(EvalError::IndexOutOfRange {
                        index: *idx,
                        len: arr.len(),
                    });
                }
                current = arr[*idx as usize].clone();
            }
            PathSegment::Wildcard => {
                let Value::Array(arr) = &current else {
                    return Err(EvalError::TypeMismatch(format!(
                        "expected array at [*], got {}",
                        value_type_name(&current)
                    )));
                };
                if remaining.is_empty() {
                    return Ok(Value::Array(arr.clone()));
                }
                let mut results = Vec::new();
                for elem in arr {
                    if let Ok(res) = walk_path(elem, remaining) {
                        results.push(res);
                    }
                }
                return Ok(Value::Array(results));
            }
        }
    }

    Ok(current)
}

pub fn format_result(value: &Value) -> Result<String, EvalError> {
    let bytes = marshal_display_json(value, "  ")?;
    String::from_utf8(bytes).map_err(|e| EvalError::Json(e.to_string()))
}

pub fn value_type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
