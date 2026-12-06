//! JSON formatting, JSONPath evaluation, multi-stage data pipelines, and human-friendly value parsers.

pub mod json;
pub mod jsonpath;
pub mod parse;
pub mod pipeline;

use thiserror::Error;

pub use json::{
    format_json_pretty, format_preview_payload, indent_json_tokens, marshal_display_json,
};
pub use jsonpath::{PathSegment, evaluate_jsonpath, parse_jsonpath_segments, walk_path};
pub use parse::{
    format_bytes, format_bytes_rate, format_number, format_rate, mini_sparkline, parse_bytes,
    parse_duration, parse_optional_i64,
};
pub use pipeline::{
    Pipeline, PipelineStage, evaluate_jsonpath_or_pipeline, is_pipeline_expr, parse_pipeline,
    split_pipeline,
};

/// Errors produced by JSON, JSONPath, Pipeline, or value parsing operations.
#[derive(Debug, Error)]
pub enum EvalError {
    #[error("{0}")]
    Json(String),
    #[error("{0}")]
    InvalidPath(String),
    #[error("{0}")]
    TypeMismatch(String),
    #[error("{0}")]
    FieldNotFound(String),
    #[error("index {index} out of range (len {len})")]
    IndexOutOfRange { index: isize, len: usize },
    #[error("{0}")]
    InvalidPipeline(String),
    #[error("filter did not match")]
    FilterDidNotMatch,
    #[error("stage {stage}: {source}")]
    PipelineStage {
        stage: String,
        #[source]
        source: Box<EvalError>,
    },
    #[error("{0}")]
    Parse(String),
}
