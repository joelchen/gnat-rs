//! Modal forms for creating/editing Streams, Consumers, KV Buckets, Keys, Object Stores, and Publishing.

use std::collections::HashMap;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use galaxy_tui_core::{ParsedTheme, centered_fixed_rect};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::eval::{format_bytes, parse_bytes, parse_duration, parse_optional_i64};
use crate::nats::{
    AckPolicy, ConsumerConfig, ConsumerInfo, DeliverPolicy, DiscardPolicy, KeyValueConfig,
    ObjectStoreConfig, ReplayPolicy, RetentionPolicy, StorageType, StreamConfig, StreamInfo,
};

#[derive(Debug, Clone)]
pub enum FormFieldKind {
    Text,
    Password,
    TextArea,
    Select {
        options: Vec<String>,
        selected: usize,
    },
}

#[derive(Debug, Clone)]
pub struct FormField {
    pub key: String,
    pub label: String,
    pub value: String,
    pub placeholder: String,
    pub kind: FormFieldKind,
    pub read_only: bool,
}

impl FormField {
    pub fn text(
        key: impl Into<String>,
        label: impl Into<String>,
        value: impl Into<String>,
        placeholder: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            value: value.into(),
            placeholder: placeholder.into(),
            kind: FormFieldKind::Text,
            read_only: false,
        }
    }

    pub fn textarea(
        key: impl Into<String>,
        label: impl Into<String>,
        value: impl Into<String>,
        placeholder: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            value: value.into(),
            placeholder: placeholder.into(),
            kind: FormFieldKind::TextArea,
            read_only: false,
        }
    }

    pub fn select(
        key: impl Into<String>,
        label: impl Into<String>,
        options: Vec<&str>,
        selected: usize,
    ) -> Self {
        let opts: Vec<String> = options.into_iter().map(ToString::to_string).collect();
        let sel = selected.min(opts.len().saturating_sub(1));
        let val = opts.get(sel).cloned().unwrap_or_default();
        Self {
            key: key.into(),
            label: label.into(),
            value: val,
            placeholder: String::new(),
            kind: FormFieldKind::Select {
                options: opts,
                selected: sel,
            },
            read_only: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormKind {
    CreateStream,
    EditStream {
        original_name: String,
    },
    ImportStream,
    CreateConsumer {
        stream_name: String,
    },
    EditConsumer {
        stream_name: String,
        original: ConsumerConfig,
    },
    CreateKvBucket,
    CreateKvKey {
        bucket: String,
    },
    EditKvKey {
        bucket: String,
        key: String,
    },
    CreateObjectStore,
    PublishMessage,
    PublishOrRequest,
}

#[derive(Debug, Clone)]
pub struct FormModal {
    pub title: String,
    pub width: u16,
    pub height: u16,
    pub fields: Vec<FormField>,
    pub focused_idx: usize,
    pub kind: FormKind,
    pub error: Option<String>,
}

impl FormModal {
    pub fn stream_create() -> Self {
        Self {
            title: "Create Stream".to_string(),
            width: 70,
            height: 24,
            focused_idx: 0,
            kind: FormKind::CreateStream,
            error: None,
            fields: vec![
                FormField::text("name", "Name", "", "my-stream"),
                FormField::text("subjects", "Subjects", "", "orders.>"),
                FormField::text("description", "Description", "", "optional"),
                FormField::select("storage", "Storage", vec!["File", "Memory"], 0),
                FormField::select(
                    "retention",
                    "Retention",
                    vec!["Limits", "Interest", "WorkQueue"],
                    0,
                ),
                FormField::select("discard", "Discard", vec!["Old", "New"], 0),
                FormField::select("replicas", "Replicas", vec!["1", "3", "5"], 0),
                FormField::text("max_msgs", "Max Messages", "", "unlimited"),
                FormField::text("max_bytes", "Max Bytes", "", "1GB, 500MB, or empty"),
                FormField::text("max_age", "Max Age", "", "24h, 7d, or empty"),
                FormField::text("max_msg_size", "Max Msg Size", "", "1MB or empty"),
                FormField::text("max_msgs_per_subject", "Max Msgs/Subject", "", "unlimited"),
                FormField::text("dedup_window", "Dedup Window", "", "2m or empty"),
            ],
        }
    }

    pub fn stream_edit(info: &StreamInfo) -> Self {
        let cfg = &info.config;
        let storage_idx = usize::from(cfg.storage == StorageType::Memory);
        let retention_idx = match cfg.retention {
            RetentionPolicy::Limits => 0,
            RetentionPolicy::Interest => 1,
            RetentionPolicy::WorkQueue => 2,
        };
        let discard_idx = usize::from(cfg.discard == DiscardPolicy::New);
        let replica_idx = match cfg.replicas {
            3 => 1,
            5 => 2,
            _ => 0,
        };
        let max_msgs = if cfg.max_msgs > 0 {
            cfg.max_msgs.to_string()
        } else {
            String::new()
        };
        let max_bytes = if cfg.max_bytes > 0 {
            format_bytes(cfg.max_bytes as u64)
        } else {
            String::new()
        };
        let max_age = if cfg.max_age > Duration::ZERO {
            format!("{}s", cfg.max_age.as_secs())
        } else {
            String::new()
        };
        let max_msg_size = if cfg.max_msg_size > 0 {
            format_bytes(cfg.max_msg_size as u64)
        } else {
            String::new()
        };
        let max_msgs_per_subj = if cfg.max_msgs_per_subject > 0 {
            cfg.max_msgs_per_subject.to_string()
        } else {
            String::new()
        };
        let dedup = if cfg.duplicates > Duration::ZERO {
            format!("{}s", cfg.duplicates.as_secs())
        } else {
            String::new()
        };

        let mut name_field = FormField::text("name", "Name", &cfg.name, &cfg.name);
        name_field.read_only = true;

        Self {
            title: format!("Edit Stream: {}", cfg.name),
            width: 70,
            height: 24,
            focused_idx: 1,
            kind: FormKind::EditStream {
                original_name: cfg.name.clone(),
            },
            error: None,
            fields: vec![
                name_field,
                FormField::text("subjects", "Subjects", cfg.subjects.join(", "), "orders.>"),
                FormField::text("description", "Description", &cfg.description, "optional"),
                FormField::select("storage", "Storage", vec!["File", "Memory"], storage_idx),
                FormField::select(
                    "retention",
                    "Retention",
                    vec!["Limits", "Interest", "WorkQueue"],
                    retention_idx,
                ),
                FormField::select("discard", "Discard", vec!["Old", "New"], discard_idx),
                FormField::select("replicas", "Replicas", vec!["1", "3", "5"], replica_idx),
                FormField::text("max_msgs", "Max Messages", max_msgs, "unlimited"),
                FormField::text("max_bytes", "Max Bytes", max_bytes, "1GB, 500MB, or empty"),
                FormField::text("max_age", "Max Age", max_age, "24h, 7d, or empty"),
                FormField::text("max_msg_size", "Max Msg Size", max_msg_size, "1MB or empty"),
                FormField::text(
                    "max_msgs_per_subject",
                    "Max Msgs/Subject",
                    max_msgs_per_subj,
                    "unlimited",
                ),
                FormField::text("dedup_window", "Dedup Window", dedup, "2m or empty"),
            ],
        }
    }

    pub fn import_stream() -> Self {
        Self {
            title: "Import Stream Config".to_string(),
            width: 70,
            height: 16,
            focused_idx: 0,
            kind: FormKind::ImportStream,
            error: None,
            fields: vec![FormField::textarea(
                "config",
                "Stream Config (JSON)",
                "",
                "paste stream config JSON",
            )],
        }
    }

    pub fn consumer_create(stream_name: &str) -> Self {
        Self {
            title: format!("Create Consumer: {stream_name}"),
            width: 70,
            height: 20,
            focused_idx: 0,
            kind: FormKind::CreateConsumer {
                stream_name: stream_name.to_string(),
            },
            error: None,
            fields: vec![
                FormField::text("name", "Name", "", "my-consumer"),
                FormField::text(
                    "filter_subject",
                    "Filter Subject",
                    "",
                    "optional subject filter",
                ),
                FormField::select(
                    "deliver_policy",
                    "Deliver Policy",
                    vec!["All", "Last", "New", "LastPerSubject"],
                    0,
                ),
                FormField::select(
                    "ack_policy",
                    "Ack Policy",
                    vec!["Explicit", "None", "All"],
                    0,
                ),
                FormField::text("ack_wait", "Ack Wait", "30s", "30s"),
                FormField::text("max_deliver", "Max Deliver", "-1", "-1 = unlimited"),
                FormField::text("max_ack_pending", "Max Ack Pending", "1000", "1000"),
                FormField::select(
                    "replay_policy",
                    "Replay Policy",
                    vec!["Instant", "Original"],
                    0,
                ),
            ],
        }
    }

    pub fn consumer_edit(stream_name: &str, info: &ConsumerInfo) -> Self {
        let cfg = &info.config;
        let name = info.display_name().to_string();
        let mut name_field = FormField::text("name", "Name (read-only)", &name, &name);
        name_field.read_only = true;
        Self {
            title: format!("Edit Consumer: {name}"),
            width: 70,
            height: 16,
            focused_idx: 1,
            kind: FormKind::EditConsumer {
                stream_name: stream_name.to_string(),
                original: cfg.clone(),
            },
            error: None,
            fields: vec![
                name_field,
                FormField::text("description", "Description", &cfg.description, ""),
                FormField::text(
                    "ack_wait",
                    "Ack Wait",
                    format!("{}s", cfg.ack_wait.as_secs()),
                    "30s",
                ),
                FormField::text(
                    "max_deliver",
                    "Max Deliver",
                    cfg.max_deliver.to_string(),
                    "-1 = unlimited",
                ),
                FormField::text(
                    "max_ack_pending",
                    "Max Ack Pending",
                    cfg.max_ack_pending.to_string(),
                    "1000",
                ),
            ],
        }
    }

    pub fn kv_create() -> Self {
        Self {
            title: "Create KV Bucket".to_string(),
            width: 60,
            height: 18,
            focused_idx: 0,
            kind: FormKind::CreateKvBucket,
            error: None,
            fields: vec![
                FormField::text("bucket", "Bucket Name", "", "my-bucket"),
                FormField::text("description", "Description", "", "optional"),
                FormField::select("history", "History", vec!["1", "2", "5", "10", "64"], 0),
                FormField::text("ttl", "TTL", "", "24h, 7d, or empty"),
                FormField::text("max_value_size", "Max Value Size", "", "1MB or empty"),
                FormField::text("max_bytes", "Max Bytes", "", "1GB or empty"),
                FormField::select("replicas", "Replicas", vec!["1", "3", "5"], 0),
            ],
        }
    }

    pub fn kv_key_create(bucket: &str) -> Self {
        Self {
            title: format!("Create Key: {bucket}"),
            width: 60,
            height: 12,
            focused_idx: 0,
            kind: FormKind::CreateKvKey {
                bucket: bucket.to_string(),
            },
            error: None,
            fields: vec![
                FormField::text("key", "Key", "", "my-key"),
                FormField::textarea("value", "Value", "", "value"),
            ],
        }
    }

    pub fn kv_key_edit(bucket: &str, key: &str, current_value: &str) -> Self {
        Self {
            title: format!("Edit Key: {key}"),
            width: 60,
            height: 12,
            focused_idx: 0,
            kind: FormKind::EditKvKey {
                bucket: bucket.to_string(),
                key: key.to_string(),
            },
            error: None,
            fields: vec![FormField::textarea(
                "value",
                "Value",
                current_value,
                "value",
            )],
        }
    }

    pub fn object_store_create() -> Self {
        Self {
            title: "Create Object Store".to_string(),
            width: 60,
            height: 14,
            focused_idx: 0,
            kind: FormKind::CreateObjectStore,
            error: None,
            fields: vec![
                FormField::text("bucket", "Bucket Name", "", "my-objects"),
                FormField::text("description", "Description", "", "optional"),
                FormField::text("max_bytes", "Max Bytes", "", "1GB or empty"),
                FormField::select("replicas", "Replicas", vec!["1", "3", "5"], 0),
            ],
        }
    }

    pub fn publish_modal(title: &str, subject: &str, payload: &str) -> Self {
        Self {
            title: title.to_string(),
            width: 60,
            height: 14,
            focused_idx: usize::from(!subject.is_empty()),
            kind: FormKind::PublishMessage,
            error: None,
            fields: vec![
                FormField::text("subject", "Subject", subject, "orders.new"),
                FormField::textarea("payload", "Payload", payload, "message body"),
                FormField::text("header_key", "Header Key", "", "optional"),
                FormField::text("header_val", "Header Value", "", "optional"),
            ],
        }
    }

    pub fn publish_or_request_modal(subject: &str) -> Self {
        Self {
            title: "Publish / Request".to_string(),
            width: 60,
            height: 18,
            focused_idx: 0,
            kind: FormKind::PublishOrRequest,
            error: None,
            fields: vec![
                FormField::text("subject", "Subject", subject, "orders.new"),
                FormField::textarea("payload", "Payload", "", "message body"),
                FormField::text("header_key", "Header Key", "", "optional"),
                FormField::text("header_val", "Header Value", "", "optional"),
                FormField::select("mode", "Mode", vec!["Publish", "Request"], 0),
                FormField::text("timeout", "Timeout (Request)", "5s", "5s"),
            ],
        }
    }

    pub fn values_map(&self) -> HashMap<String, String> {
        self.fields
            .iter()
            .map(|f| (f.key.clone(), f.value.clone()))
            .collect()
    }

    /// Handles keyboard input. Returns `Some(true)` on submit (`Ctrl+S` or `Enter`), `Some(false)` on cancel (`Esc`).
    pub fn handle_key(&mut self, event: KeyEvent) -> Option<bool> {
        match (event.code, event.modifiers) {
            (KeyCode::Esc, _) => return Some(false),
            (KeyCode::Char('s'), m) if m.contains(KeyModifiers::CONTROL) => return Some(true),
            (KeyCode::Enter, _) => return Some(true),
            (KeyCode::Tab | KeyCode::Down, _) => {
                if !self.fields.is_empty() {
                    self.focused_idx = (self.focused_idx + 1) % self.fields.len();
                }
                return None;
            }
            (KeyCode::BackTab | KeyCode::Up, _) => {
                if !self.fields.is_empty() {
                    self.focused_idx =
                        (self.focused_idx + self.fields.len() - 1) % self.fields.len();
                }
                return None;
            }
            _ => {}
        }

        let Some(field) = self.fields.get_mut(self.focused_idx) else {
            return None;
        };
        if field.read_only {
            return None;
        }

        match &mut field.kind {
            FormFieldKind::Select { options, selected } => match event.code {
                KeyCode::Left | KeyCode::Char('h') => {
                    if !options.is_empty() {
                        *selected = (*selected + options.len() - 1) % options.len();
                        field.value = options[*selected].clone();
                    }
                }
                KeyCode::Right | KeyCode::Char('l' | ' ') => {
                    if !options.is_empty() {
                        *selected = (*selected + 1) % options.len();
                        field.value = options[*selected].clone();
                    }
                }
                _ => {}
            },
            FormFieldKind::Text | FormFieldKind::Password | FormFieldKind::TextArea => {
                match event.code {
                    KeyCode::Backspace => {
                        field.value.pop();
                        self.error = None;
                    }
                    KeyCode::Char(c) => {
                        field.value.push(c);
                        self.error = None;
                    }
                    _ => {}
                }
            }
        }
        None
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let modal_area = centered_fixed_rect(self.width, self.height, area);
        frame.render_widget(Clear, modal_area);

        let block = Block::default()
            .title(format!(" {} ", self.title))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.accent))
            .style(
                Style::default()
                    .bg(theme.colors.bg_light)
                    .fg(theme.colors.fg),
            );

        let mut lines = Vec::with_capacity(self.fields.len() + 4);
        for (idx, field) in self.fields.iter().enumerate() {
            let focused = idx == self.focused_idx;
            let label_style = if focused {
                Style::default()
                    .fg(theme.colors.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.colors.fg_dim)
            };
            let prefix = if focused { "▶ " } else { "  " };
            let val_span = match &field.kind {
                FormFieldKind::Select { .. } => Span::styled(
                    format!("◀ {} ▶", field.value),
                    Style::default().fg(theme.colors.accent),
                ),
                FormFieldKind::Password => {
                    let masked = "*".repeat(field.value.len());
                    Span::styled(masked, Style::default().fg(theme.colors.fg))
                }
                FormFieldKind::Text | FormFieldKind::TextArea => {
                    if field.value.is_empty() {
                        Span::styled(
                            field.placeholder.clone(),
                            Style::default().fg(theme.colors.fg_dim),
                        )
                    } else {
                        let suffix = if focused && !field.read_only { "_" } else { "" };
                        Span::styled(
                            format!("{}{suffix}", field.value),
                            Style::default().fg(theme.colors.fg),
                        )
                    }
                }
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{prefix}{:<20}: ", field.label), label_style),
                val_span,
            ]));
        }

        if let Some(ref err) = self.error {
            lines.push(Line::from(Span::styled(
                format!("  Error: {err}"),
                Style::default().fg(theme.colors.error),
            )));
        } else {
            lines.push(Line::from(""));
        }

        lines.push(Line::from(vec![
            Span::styled("  <Tab>", Style::default().fg(theme.colors.key)),
            Span::styled(" Next  ", Style::default().fg(theme.colors.fg_dim)),
            Span::styled("<Ctrl+S/Enter>", Style::default().fg(theme.colors.key)),
            Span::styled(" Submit  ", Style::default().fg(theme.colors.fg_dim)),
            Span::styled("<Esc>", Style::default().fg(theme.colors.key)),
            Span::styled(" Cancel", Style::default().fg(theme.colors.fg_dim)),
        ]));

        let p = Paragraph::new(lines).block(block);
        frame.render_widget(p, modal_area);
    }
}

/// Builds a [`StreamConfig`] from form field values (ported from `buildStreamConfig` in `create_forms.go`).
pub fn build_stream_config(values: &HashMap<String, String>) -> Result<StreamConfig, String> {
    let name = values.get("name").map(|s| s.trim()).unwrap_or_default();
    if name.is_empty() {
        return Err("name is required".to_string());
    }

    let mut cfg = StreamConfig {
        name: name.to_string(),
        description: values.get("description").cloned().unwrap_or_default(),
        ..StreamConfig::default()
    };

    if let Some(subj) = values.get("subjects")
        && !subj.trim().is_empty()
    {
        cfg.subjects = subj
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }

    cfg.storage = match values.get("storage").map(String::as_str) {
        Some("Memory") => StorageType::Memory,
        _ => StorageType::File,
    };

    cfg.retention = match values.get("retention").map(String::as_str) {
        Some("Interest") => RetentionPolicy::Interest,
        Some("WorkQueue") => RetentionPolicy::WorkQueue,
        _ => RetentionPolicy::Limits,
    };

    cfg.discard = match values.get("discard").map(String::as_str) {
        Some("New") => DiscardPolicy::New,
        _ => DiscardPolicy::Old,
    };

    if let Some(r) = values.get("replicas")
        && !r.trim().is_empty()
    {
        cfg.replicas = r
            .trim()
            .parse::<usize>()
            .map_err(|_| format!("invalid replicas: {r}"))?;
    }

    if let Some(v) = values.get("max_msgs")
        && !v.trim().is_empty()
    {
        cfg.max_msgs = parse_optional_i64(v).map_err(|e| format!("max messages: {e}"))?;
    }

    if let Some(v) = values.get("max_bytes")
        && !v.trim().is_empty()
    {
        cfg.max_bytes = parse_bytes(v).map_err(|e| format!("max bytes: {e}"))?;
    }

    if let Some(v) = values.get("max_age")
        && !v.trim().is_empty()
    {
        cfg.max_age = parse_duration(v).map_err(|e| format!("max age: {e}"))?;
    }

    if let Some(v) = values.get("max_msg_size")
        && !v.trim().is_empty()
    {
        cfg.max_msg_size = parse_bytes(v).map_err(|e| format!("max msg size: {e}"))? as i32;
    }

    if let Some(v) = values.get("max_msgs_per_subject")
        && !v.trim().is_empty()
    {
        cfg.max_msgs_per_subject =
            parse_optional_i64(v).map_err(|e| format!("max msgs/subject: {e}"))?;
    }

    if let Some(v) = values.get("dedup_window")
        && !v.trim().is_empty()
    {
        cfg.duplicates = parse_duration(v).map_err(|e| format!("dedup window: {e}"))?;
    }

    Ok(cfg)
}

/// Builds a [`ConsumerConfig`] from form field values (ported from `buildConsumerConfig`).
pub fn build_consumer_config(values: &HashMap<String, String>) -> Result<ConsumerConfig, String> {
    let name = values.get("name").map(|s| s.trim()).unwrap_or_default();
    if name.is_empty() {
        return Err("name is required".to_string());
    }

    let mut cfg = ConsumerConfig {
        name: name.to_string(),
        durable: name.to_string(),
        filter_subject: values.get("filter_subject").cloned().unwrap_or_default(),
        ..ConsumerConfig::default()
    };

    cfg.deliver_policy = match values.get("deliver_policy").map(String::as_str) {
        Some("Last") => DeliverPolicy::Last,
        Some("New") => DeliverPolicy::New,
        Some("LastPerSubject") => DeliverPolicy::LastPerSubject,
        _ => DeliverPolicy::All,
    };

    cfg.ack_policy = match values.get("ack_policy").map(String::as_str) {
        Some("None") => AckPolicy::None,
        Some("All") => AckPolicy::All,
        _ => AckPolicy::Explicit,
    };

    if let Some(v) = values.get("ack_wait")
        && !v.trim().is_empty()
    {
        cfg.ack_wait = parse_duration(v).map_err(|e| format!("ack wait: {e}"))?;
    }

    if let Some(v) = values.get("max_deliver")
        && !v.trim().is_empty()
    {
        cfg.max_deliver = v
            .trim()
            .parse::<i64>()
            .map_err(|_| "max deliver: invalid number".to_string())?;
    }

    if let Some(v) = values.get("max_ack_pending")
        && !v.trim().is_empty()
    {
        cfg.max_ack_pending = v
            .trim()
            .parse::<usize>()
            .map_err(|_| "max ack pending: invalid number".to_string())?;
    }

    cfg.replay_policy = match values.get("replay_policy").map(String::as_str) {
        Some("Original") => ReplayPolicy::Original,
        _ => ReplayPolicy::Instant,
    };

    Ok(cfg)
}

/// Builds a [`KeyValueConfig`] from form field values (ported from `buildKVConfig`).
pub fn build_kv_config(values: &HashMap<String, String>) -> Result<KeyValueConfig, String> {
    let bucket = values.get("bucket").map(|s| s.trim()).unwrap_or_default();
    if bucket.is_empty() {
        return Err("bucket name is required".to_string());
    }

    let mut cfg = KeyValueConfig {
        bucket: bucket.to_string(),
        description: values.get("description").cloned().unwrap_or_default(),
        ..KeyValueConfig::default()
    };

    if let Some(h) = values.get("history")
        && !h.trim().is_empty()
    {
        cfg.history = h
            .trim()
            .parse::<u8>()
            .map_err(|_| "history: invalid number".to_string())?;
    }

    if let Some(v) = values.get("ttl")
        && !v.trim().is_empty()
    {
        cfg.ttl = parse_duration(v).map_err(|e| format!("ttl: {e}"))?;
    }

    if let Some(v) = values.get("max_value_size")
        && !v.trim().is_empty()
    {
        cfg.max_value_size = parse_bytes(v).map_err(|e| format!("max value size: {e}"))? as i32;
    }

    if let Some(v) = values.get("max_bytes")
        && !v.trim().is_empty()
    {
        cfg.max_bytes = parse_bytes(v).map_err(|e| format!("max bytes: {e}"))?;
    }

    if let Some(r) = values.get("replicas")
        && !r.trim().is_empty()
    {
        cfg.replicas = r
            .trim()
            .parse::<usize>()
            .map_err(|_| format!("invalid replicas: {r}"))?;
    }

    Ok(cfg)
}

/// Builds an [`ObjectStoreConfig`] from form field values (ported from `buildObjectStoreConfig`).
pub fn build_object_store_config(
    values: &HashMap<String, String>,
) -> Result<ObjectStoreConfig, String> {
    let bucket = values.get("bucket").map(|s| s.trim()).unwrap_or_default();
    if bucket.is_empty() {
        return Err("bucket name is required".to_string());
    }

    let mut cfg = ObjectStoreConfig {
        bucket: bucket.to_string(),
        description: values.get("description").cloned().unwrap_or_default(),
        ..ObjectStoreConfig::default()
    };

    if let Some(v) = values.get("max_bytes")
        && !v.trim().is_empty()
    {
        cfg.max_bytes = parse_bytes(v).map_err(|e| format!("max bytes: {e}"))?;
    }

    if let Some(r) = values.get("replicas")
        && !r.trim().is_empty()
    {
        cfg.replicas = r
            .trim()
            .parse::<usize>()
            .map_err(|_| format!("invalid replicas: {r}"))?;
    }

    Ok(cfg)
}
