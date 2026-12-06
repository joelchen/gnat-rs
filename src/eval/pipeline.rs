//! Chainable data transformation pipeline (`.field | select(...) | map(...) | sort | ...`).

use std::cmp::Ordering;
use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::eval::EvalError;
use crate::eval::json::marshal_display_json;
use crate::eval::jsonpath::{
    evaluate_jsonpath, parse_jsonpath_segments, value_type_name, walk_path,
};

/// Chainable sequence of data transformation stages.
#[derive(Debug)]
pub struct Pipeline {
    stages: Vec<Box<dyn PipelineStage>>,
    raw: String,
}

/// Single stage in a [`Pipeline`].
pub trait PipelineStage: std::fmt::Debug + Send + Sync {
    fn process(&self, input: Value) -> Result<Value, EvalError>;
    fn stage_name(&self) -> String;
}

impl Pipeline {
    /// Runs the pipeline against raw JSON `data` and returns 2-space formatted output.
    pub fn execute(&self, data: &[u8]) -> Result<String, EvalError> {
        let root: Value = serde_json::from_slice(data)
            .map_err(|e| EvalError::Json(format!("invalid JSON: {e}")))?;

        let mut current = root;
        for stage in &self.stages {
            current = stage
                .process(current)
                .map_err(|e| EvalError::PipelineStage {
                    stage: stage.stage_name(),
                    source: Box::new(e),
                })?;
        }

        let out = marshal_display_json(&current, "  ")?;
        String::from_utf8(out).map_err(|e| EvalError::Json(e.to_string()))
    }

    /// Returns the original pipeline expression string.
    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

impl std::fmt::Display for Pipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.raw)
    }
}

/// Parses a pipeline expression such as `.field | select(.x == 1) | map(.name) | sort`.
pub fn parse_pipeline(expr: &str) -> Result<Pipeline, EvalError> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err(EvalError::InvalidPipeline(
            "empty pipeline expression".to_string(),
        ));
    }

    let parts = split_pipeline(trimmed);
    if parts.is_empty() {
        return Err(EvalError::InvalidPipeline(
            "empty pipeline expression".to_string(),
        ));
    }

    let mut stages: Vec<Box<dyn PipelineStage>> = Vec::new();
    for part in parts {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let stage = parse_stage(part)
            .map_err(|e| EvalError::InvalidPipeline(format!("parsing {part:?}: {e}")))?;
        stages.push(stage);
    }

    if stages.is_empty() {
        return Err(EvalError::InvalidPipeline(
            "no valid stages in pipeline".to_string(),
        ));
    }

    Ok(Pipeline {
        stages,
        raw: trimmed.to_string(),
    })
}

/// Splits `expr` on top-level `|` characters, respecting parentheses.
pub fn split_pipeline(expr: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth: usize = 0;
    let mut start = 0;

    for (i, c) in expr.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '|' if depth == 0 => {
                parts.push(expr[start..i].to_string());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(expr[start..].to_string());
    parts
}

fn parse_stage(expr: &str) -> Result<Box<dyn PipelineStage>, EvalError> {
    if expr.starts_with("select(") && expr.ends_with(')') {
        return Ok(Box::new(parse_filter_stage(expr)?));
    }
    if expr.starts_with("map(") && expr.ends_with(')') {
        return Ok(Box::new(parse_map_stage(expr)?));
    }
    if expr.starts_with("sort_by(") && expr.ends_with(')') {
        return Ok(Box::new(parse_sort_by_stage(expr)?));
    }
    if expr.starts_with("group_by(") && expr.ends_with(')') {
        return Ok(Box::new(parse_group_by_stage(expr)?));
    }
    if expr.starts_with("first(") && expr.ends_with(')') {
        return Ok(Box::new(parse_first_stage(expr)?));
    }
    if expr.starts_with("last(") && expr.ends_with(')') {
        return Ok(Box::new(parse_last_stage(expr)?));
    }

    match expr {
        "sort" => return Ok(Box::new(SortStage)),
        "unique" => return Ok(Box::new(UniqueStage)),
        "length" => return Ok(Box::new(LengthStage)),
        "flatten" => return Ok(Box::new(FlattenStage)),
        "keys" => return Ok(Box::new(KeysStage)),
        "values" => return Ok(Box::new(ValuesStage)),
        "first" => return Ok(Box::new(FirstStage { n: 1 })),
        "last" => return Ok(Box::new(LastStage { n: 1 })),
        "reverse" => return Ok(Box::new(ReverseStage)),
        _ => {}
    }

    if expr.starts_with('.') {
        return Ok(Box::new(SelectStage {
            path: expr.to_string(),
        }));
    }

    Err(EvalError::InvalidPipeline(format!("unknown stage: {expr}")))
}

// ── Select Stage ───────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct SelectStage {
    path: String,
}

impl PipelineStage for SelectStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let segments = parse_jsonpath_segments(&self.path)?;
        walk_path(&input, &segments)
    }

    fn stage_name(&self) -> String {
        self.path.clone()
    }
}

// ── Filter Stage ───────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct FilterCondition {
    path: String,
    op: String,
    val: String,
}

#[derive(Debug, Clone)]
enum FilterLogic {
    And,
    Or,
}

#[derive(Debug, Clone)]
struct FilterStage {
    raw: String,
    conditions: Vec<FilterCondition>,
    logic: FilterLogic,
}

fn parse_filter_stage(expr: &str) -> Result<FilterStage, EvalError> {
    let inner = &expr[7..expr.len() - 1];
    let (parts, logic) = if inner.contains(" and ") {
        (inner.split(" and ").collect::<Vec<_>>(), FilterLogic::And)
    } else if inner.contains(" or ") {
        (inner.split(" or ").collect::<Vec<_>>(), FilterLogic::Or)
    } else {
        (vec![inner], FilterLogic::And)
    };

    let mut conditions = Vec::with_capacity(parts.len());
    for part in parts {
        conditions.push(parse_condition(part.trim())?);
    }

    Ok(FilterStage {
        raw: expr.to_string(),
        conditions,
        logic,
    })
}

fn parse_condition(expr: &str) -> Result<FilterCondition, EvalError> {
    let operators = ["!=", ">=", "<=", "==", ">", "<", "contains"];
    for op in operators {
        let needle = format!(" {op} ");
        if let Some(idx) = expr.find(&needle) {
            let path = expr[..idx].trim().to_string();
            let raw_val = expr[idx + needle.len()..].trim();
            let val = raw_val.trim_matches(['"', '\'']).to_string();
            return Ok(FilterCondition {
                path,
                op: op.to_string(),
                val,
            });
        }
    }
    Err(EvalError::InvalidPipeline(format!(
        "no operator found in condition: {expr}"
    )))
}

impl FilterStage {
    fn matches_all(&self, elem: &Value) -> bool {
        match self.logic {
            FilterLogic::Or => self.conditions.iter().any(|c| match_condition(elem, c)),
            FilterLogic::And => self.conditions.iter().all(|c| match_condition(elem, c)),
        }
    }
}

fn match_condition(elem: &Value, cond: &FilterCondition) -> bool {
    let Ok(segments) = parse_jsonpath_segments(&cond.path) else {
        return false;
    };
    let Ok(field_val) = walk_path(elem, &segments) else {
        return false;
    };
    compare_values(&field_val, &cond.op, &cond.val)
}

fn compare_values(field_val: &Value, op: &str, target: &str) -> bool {
    match field_val {
        Value::String(v) => match op {
            "==" => v == target,
            "!=" => v != target,
            ">" => v.as_str() > target,
            "<" => v.as_str() < target,
            ">=" => v.as_str() >= target,
            "<=" => v.as_str() <= target,
            "contains" => v.contains(target),
            _ => false,
        },
        Value::Number(n) => {
            let Some(v) = n.as_f64() else {
                return false;
            };
            let Ok(target_num) = target.parse::<f64>() else {
                return false;
            };
            match op {
                "==" => (v - target_num).abs() < f64::EPSILON,
                "!=" => (v - target_num).abs() >= f64::EPSILON,
                ">" => v > target_num,
                "<" => v < target_num,
                ">=" => v >= target_num,
                "<=" => v <= target_num,
                _ => false,
            }
        }
        Value::Bool(v) => {
            let target_bool = target == "true";
            match op {
                "==" => *v == target_bool,
                "!=" => *v != target_bool,
                _ => false,
            }
        }
        Value::Null => match op {
            "==" => target == "null" || target.is_empty(),
            "!=" => target != "null" && !target.is_empty(),
            _ => false,
        },
        Value::Array(_) | Value::Object(_) => false,
    }
}

impl PipelineStage for FilterStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        if let Value::Array(arr) = input {
            let filtered: Vec<Value> = arr
                .into_iter()
                .filter(|elem| self.matches_all(elem))
                .collect();
            Ok(Value::Array(filtered))
        } else if self.matches_all(&input) {
            Ok(input)
        } else {
            Err(EvalError::FilterDidNotMatch)
        }
    }

    fn stage_name(&self) -> String {
        self.raw.clone()
    }
}

// ── Map Stage ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct MapStage {
    path: String,
}

fn parse_map_stage(expr: &str) -> Result<MapStage, EvalError> {
    let inner = expr[4..expr.len() - 1].trim();
    if !inner.starts_with('.') {
        return Err(EvalError::InvalidPipeline(
            "map argument must be a path starting with '.'".to_string(),
        ));
    }
    Ok(MapStage {
        path: inner.to_string(),
    })
}

impl PipelineStage for MapStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let Value::Array(arr) = input else {
            return Err(EvalError::TypeMismatch(format!(
                "map requires array input, got {}",
                value_type_name(&input)
            )));
        };

        let segments = parse_jsonpath_segments(&self.path)?;
        let mut result = Vec::new();
        for elem in &arr {
            if let Ok(val) = walk_path(elem, &segments) {
                result.push(val);
            }
        }
        Ok(Value::Array(result))
    }

    fn stage_name(&self) -> String {
        format!("map({})", self.path)
    }
}

// ── Sort Stage ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct SortStage;

impl PipelineStage for SortStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let Value::Array(mut arr) = input else {
            return Err(EvalError::TypeMismatch(format!(
                "sort requires array input, got {}",
                value_type_name(&input)
            )));
        };

        arr.sort_by(any_cmp);
        Ok(Value::Array(arr))
    }

    fn stage_name(&self) -> String {
        "sort".to_string()
    }
}

// ── Sort By Stage ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct SortByStage {
    path: String,
}

fn parse_sort_by_stage(expr: &str) -> Result<SortByStage, EvalError> {
    let inner = expr[8..expr.len() - 1].trim();
    if !inner.starts_with('.') {
        return Err(EvalError::InvalidPipeline(
            "sort_by argument must be a path starting with '.'".to_string(),
        ));
    }
    Ok(SortByStage {
        path: inner.to_string(),
    })
}

impl PipelineStage for SortByStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let Value::Array(mut arr) = input else {
            return Err(EvalError::TypeMismatch(format!(
                "sort_by requires array input, got {}",
                value_type_name(&input)
            )));
        };

        let segments = parse_jsonpath_segments(&self.path)?;
        arr.sort_by(|a, b| {
            let va = walk_path(a, &segments).unwrap_or(Value::Null);
            let vb = walk_path(b, &segments).unwrap_or(Value::Null);
            any_cmp(&va, &vb)
        });
        Ok(Value::Array(arr))
    }

    fn stage_name(&self) -> String {
        format!("sort_by({})", self.path)
    }
}

// ── Unique Stage ───────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct UniqueStage;

impl PipelineStage for UniqueStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let Value::Array(arr) = input else {
            return Err(EvalError::TypeMismatch(format!(
                "unique requires array input, got {}",
                value_type_name(&input)
            )));
        };

        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for elem in arr {
            let key = serde_json::to_string(&elem).unwrap_or_default();
            if seen.insert(key) {
                result.push(elem);
            }
        }
        Ok(Value::Array(result))
    }

    fn stage_name(&self) -> String {
        "unique".to_string()
    }
}

// ── Length Stage ───────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct LengthStage;

impl PipelineStage for LengthStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let len = match &input {
            Value::Array(v) => v.len(),
            Value::Object(v) => v.len(),
            Value::String(v) => v.len(),
            _ => {
                return Err(EvalError::TypeMismatch(format!(
                    "length not supported for {}",
                    value_type_name(&input)
                )));
            }
        };
        Ok(Value::from(len))
    }

    fn stage_name(&self) -> String {
        "length".to_string()
    }
}

// ── First / Last Stages ────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct FirstStage {
    n: usize,
}

fn parse_first_stage(expr: &str) -> Result<FirstStage, EvalError> {
    let inner = expr[6..expr.len() - 1].trim();
    let n = inner
        .parse::<usize>()
        .map_err(|e| EvalError::InvalidPipeline(format!("first argument must be a number: {e}")))?;
    Ok(FirstStage { n })
}

impl PipelineStage for FirstStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let Value::Array(mut arr) = input else {
            return Err(EvalError::TypeMismatch(format!(
                "first requires array input, got {}",
                value_type_name(&input)
            )));
        };
        if self.n < arr.len() {
            arr.truncate(self.n);
        }
        Ok(Value::Array(arr))
    }

    fn stage_name(&self) -> String {
        format!("first({})", self.n)
    }
}

#[derive(Debug, Clone)]
struct LastStage {
    n: usize,
}

fn parse_last_stage(expr: &str) -> Result<LastStage, EvalError> {
    let inner = expr[5..expr.len() - 1].trim();
    let n = inner
        .parse::<usize>()
        .map_err(|e| EvalError::InvalidPipeline(format!("last argument must be a number: {e}")))?;
    Ok(LastStage { n })
}

impl PipelineStage for LastStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let Value::Array(arr) = input else {
            return Err(EvalError::TypeMismatch(format!(
                "last requires array input, got {}",
                value_type_name(&input)
            )));
        };
        if self.n >= arr.len() {
            Ok(Value::Array(arr))
        } else {
            let start = arr.len() - self.n;
            Ok(Value::Array(arr[start..].to_vec()))
        }
    }

    fn stage_name(&self) -> String {
        format!("last({})", self.n)
    }
}

// ── Flatten Stage ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct FlattenStage;

impl PipelineStage for FlattenStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let Value::Array(arr) = input else {
            return Err(EvalError::TypeMismatch(format!(
                "flatten requires array input, got {}",
                value_type_name(&input)
            )));
        };

        let mut result = Vec::new();
        for elem in arr {
            if let Value::Array(inner) = elem {
                result.extend(inner);
            } else {
                result.push(elem);
            }
        }
        Ok(Value::Array(result))
    }

    fn stage_name(&self) -> String {
        "flatten".to_string()
    }
}

// ── Keys Stage ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct KeysStage;

impl PipelineStage for KeysStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let Value::Object(obj) = input else {
            return Err(EvalError::TypeMismatch(format!(
                "keys requires object input, got {}",
                value_type_name(&input)
            )));
        };

        let mut keys: Vec<String> = obj.keys().cloned().collect();
        keys.sort();
        Ok(Value::Array(keys.into_iter().map(Value::String).collect()))
    }

    fn stage_name(&self) -> String {
        "keys".to_string()
    }
}

// ── Values Stage ───────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct ValuesStage;

impl PipelineStage for ValuesStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let Value::Object(obj) = input else {
            return Err(EvalError::TypeMismatch(format!(
                "values requires object input, got {}",
                value_type_name(&input)
            )));
        };

        let mut keys: Vec<String> = obj.keys().cloned().collect();
        keys.sort();
        let vals: Vec<Value> = keys
            .into_iter()
            .filter_map(|k| obj.get(&k).cloned())
            .collect();
        Ok(Value::Array(vals))
    }

    fn stage_name(&self) -> String {
        "values".to_string()
    }
}

// ── Group By Stage ─────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct GroupByStage {
    path: String,
}

fn parse_group_by_stage(expr: &str) -> Result<GroupByStage, EvalError> {
    let inner = expr[9..expr.len() - 1].trim();
    if !inner.starts_with('.') {
        return Err(EvalError::InvalidPipeline(
            "group_by argument must be a path starting with '.'".to_string(),
        ));
    }
    Ok(GroupByStage {
        path: inner.to_string(),
    })
}

impl PipelineStage for GroupByStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let Value::Array(arr) = input else {
            return Err(EvalError::TypeMismatch(format!(
                "group_by requires array input, got {}",
                value_type_name(&input)
            )));
        };

        let segments = parse_jsonpath_segments(&self.path)?;
        let mut groups: Map<String, Value> = Map::new();
        let mut order: Vec<String> = Vec::new();

        for elem in arr {
            let Ok(val) = walk_path(&elem, &segments) else {
                continue;
            };
            let key = match &val {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            if !groups.contains_key(&key) {
                order.push(key.clone());
                groups.insert(key.clone(), Value::Array(Vec::new()));
            }
            if let Some(Value::Array(bucket)) = groups.get_mut(&key) {
                bucket.push(elem);
            }
        }

        let result: Vec<Value> = order
            .into_iter()
            .filter_map(|k| groups.remove(&k))
            .collect();
        Ok(Value::Array(result))
    }

    fn stage_name(&self) -> String {
        format!("group_by({})", self.path)
    }
}

// ── Reverse Stage ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct ReverseStage;

impl PipelineStage for ReverseStage {
    fn process(&self, input: Value) -> Result<Value, EvalError> {
        let Value::Array(mut arr) = input else {
            return Err(EvalError::TypeMismatch(format!(
                "reverse requires array input, got {}",
                value_type_name(&input)
            )));
        };
        arr.reverse();
        Ok(Value::Array(arr))
    }

    fn stage_name(&self) -> String {
        "reverse".to_string()
    }
}

// ── Helpers ────────────────────────────────────────────────────────────────

fn any_cmp(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Number(na), Value::Number(nb)) => {
            let fa = na.as_f64().unwrap_or(0.0);
            let fb = nb.as_f64().unwrap_or(0.0);
            fa.partial_cmp(&fb).unwrap_or(Ordering::Equal)
        }
        (Value::String(sa), Value::String(sb)) => sa.cmp(sb),
        (Value::Bool(ba), Value::Bool(bb)) => ba.cmp(bb),
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Less,
        (_, Value::Null) => Ordering::Greater,
        _ => {
            let ja = serde_json::to_string(a).unwrap_or_default();
            let jb = serde_json::to_string(b).unwrap_or_default();
            ja.cmp(&jb)
        }
    }
}

/// Returns `true` if `expr` looks like a pipeline expression (contains `|` or pipeline keywords).
pub fn is_pipeline_expr(expr: &str) -> bool {
    if expr.contains('|') {
        return true;
    }
    let trimmed = expr.trim();
    let keywords = [
        "select(",
        "map(",
        "sort",
        "unique",
        "length",
        "first",
        "last",
        "flatten",
        "keys",
        "values",
        "group_by(",
        "sort_by(",
        "reverse",
    ];
    keywords.iter().any(|kw| trimmed.contains(kw))
}

/// Evaluates `expr` as a [`Pipeline`] if it contains pipeline syntax, or as a simple JSONPath otherwise.
pub fn evaluate_jsonpath_or_pipeline(data: &[u8], expr: &str) -> Result<String, EvalError> {
    if is_pipeline_expr(expr) {
        let p = parse_pipeline(expr)?;
        p.execute(data)
    } else {
        evaluate_jsonpath(data, expr)
    }
}
