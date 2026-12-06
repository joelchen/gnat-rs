//! Live Message Monitor view (`MessageMonitor` in `message_monitor.go`).

use crossterm::event::{KeyCode, KeyEvent};
use galaxy_tui_core::{KeyHint, ParsedTheme, TableNavState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table};
use serde_json::{Value, json};

use crate::clipboard;
use crate::command::CommandContext;
use crate::eval::{
    Pipeline, evaluate_jsonpath, format_bytes, format_preview_payload, marshal_display_json,
    parse_pipeline,
};
use crate::nats::{DeliverPolicy, LiveMessage};
use crate::ui::preview::{
    MasterDetailLayout, ScrollTextView, escape_dynamic_text, handle_master_detail_preview,
};

pub const MAX_RETAINED_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_RETAINED_MSGS: usize = 500;

/// Filters live messages by `header:Key=Value` or case-insensitive substring on subject/payload
/// (ported from `filterMessages` in `message_monitor.go`).
pub fn filter_messages(msgs: &[LiveMessage], filter: &str) -> Vec<LiveMessage> {
    if filter.is_empty() {
        return msgs.to_vec();
    }

    if let Some(header_filter) = filter.strip_prefix("header:") {
        let mut parts = header_filter.splitn(2, '=');
        let header_key = parts.next().unwrap_or_default().trim();
        let header_val = parts.next().unwrap_or_default().trim().to_lowercase();
        let mut out = Vec::new();
        for msg in msgs {
            if let Some(vals) = msg.headers.get(header_key) {
                if header_val.is_empty()
                    || vals.iter().any(|v| v.to_lowercase().contains(&header_val))
                {
                    out.push(msg.clone());
                }
            }
        }
        return out;
    }

    let lower = filter.to_lowercase();
    msgs.iter()
        .filter(|msg| {
            msg.subject.to_lowercase().contains(&lower)
                || String::from_utf8_lossy(&msg.data)
                    .to_lowercase()
                    .contains(&lower)
        })
        .cloned()
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MonitorStatus {
    #[default]
    Idle,
    Subscribing,
    Live,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageMonitorEvent {
    SubscribeSubject(String),
    SubscribeStream(String),
    Unsubscribe,
    OpenPublishOrRequest(String),
    OpenRepublish { subject: String, payload: String },
    NavigateStreamDetail(String),
    NavigateConsumers(String),
    NavigateBrowser(String),
    ActivateSearchFilter(String),
    ActivateJqFilter(String),
    ActivatePipelineFilter(String),
    ToastSuccess(String),
    ToastInfo(String),
    ToastWarning(String),
    ToastError(String),
}

/// Live message subscriber supporting JetStream replay policies and Core NATS (`MessageMonitor` in `message_monitor.go`).
#[derive(Debug)]
pub struct MessageMonitorView {
    pub stream_name: String,
    pub subject_input: String,
    pub subject_focused: bool,
    pub active_subject: String,
    pub status: MonitorStatus,
    pub err_msg: String,
    pub use_jetstream: bool,
    pub deliver_policy: DeliverPolicy,
    pub filter_text: String,
    pub json_filter: String,
    pub pipeline: Option<Pipeline>,
    pub detail_title: String,

    pub messages: Vec<LiveMessage>,
    pub filtered: Vec<LiveMessage>,
    pub retained_bytes: usize,

    pub nav: TableNavState,
    pub layout: MasterDetailLayout,
    pub preview: ScrollTextView,
}

impl Clone for MessageMonitorView {
    fn clone(&self) -> Self {
        let pipeline = self
            .pipeline
            .as_ref()
            .and_then(|p| parse_pipeline(p.as_str()).ok());
        Self {
            stream_name: self.stream_name.clone(),
            subject_input: self.subject_input.clone(),
            subject_focused: self.subject_focused,
            active_subject: self.active_subject.clone(),
            status: self.status,
            err_msg: self.err_msg.clone(),
            use_jetstream: self.use_jetstream,
            deliver_policy: self.deliver_policy,
            filter_text: self.filter_text.clone(),
            json_filter: self.json_filter.clone(),
            pipeline,
            detail_title: self.detail_title.clone(),
            messages: self.messages.clone(),
            filtered: self.filtered.clone(),
            retained_bytes: self.retained_bytes,
            nav: self.nav.clone(),
            layout: self.layout.clone(),
            preview: self.preview.clone(),
        }
    }
}

impl Default for MessageMonitorView {
    fn default() -> Self {
        Self::new()
    }
}

impl MessageMonitorView {
    pub fn new() -> Self {
        Self::with_subject("")
    }

    pub fn with_subject(subject: impl Into<String>) -> Self {
        let subj = subject.into();
        let is_empty = subj.is_empty();
        Self {
            stream_name: String::new(),
            subject_input: subj.clone(),
            subject_focused: is_empty,
            active_subject: subj,
            status: MonitorStatus::Idle,
            err_msg: String::new(),
            use_jetstream: true,
            deliver_policy: DeliverPolicy::All,
            filter_text: String::new(),
            json_filter: String::new(),
            pipeline: None,
            detail_title: "Message Detail".to_string(),
            messages: Vec::new(),
            filtered: Vec::new(),
            retained_bytes: 0,
            nav: TableNavState::new(0),
            layout: MasterDetailLayout::new(50),
            preview: ScrollTextView::new(),
        }
    }

    pub fn for_stream(stream_name: impl Into<String>) -> Self {
        let name = stream_name.into();
        Self {
            active_subject: format!("{name} (all subjects)"),
            stream_name: name,
            subject_input: String::new(),
            subject_focused: false,
            status: MonitorStatus::Live,
            err_msg: String::new(),
            use_jetstream: true,
            deliver_policy: DeliverPolicy::All,
            filter_text: String::new(),
            json_filter: String::new(),
            pipeline: None,
            detail_title: "Message Detail".to_string(),
            messages: Vec::new(),
            filtered: Vec::new(),
            retained_bytes: 0,
            nav: TableNavState::new(0),
            layout: MasterDetailLayout::new(50),
            preview: ScrollTextView::new(),
        }
    }

    pub fn name(&self) -> String {
        if !self.active_subject.is_empty() {
            format!("Monitor: {}", self.active_subject)
        } else {
            "Monitor".to_string()
        }
    }

    pub fn command_context(&self) -> CommandContext {
        if let Some(msg) = self.selected_message() {
            CommandContext {
                subject: msg.subject.clone(),
                stream: msg.stream.clone(),
                ..CommandContext::default()
            }
        } else {
            CommandContext {
                subject: self.active_subject.clone(),
                stream: self.stream_name.clone(),
                ..CommandContext::default()
            }
        }
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        let has_sub = self.status == MonitorStatus::Live;
        let mut hints = vec![
            KeyHint::new("Enter", "View"),
            KeyHint::new("/", "Filter"),
            KeyHint::new("f", "JSON filter"),
            KeyHint::new("F", "Pipeline"),
            KeyHint::new("p", "Toggle preview"),
        ];
        if has_sub {
            hints.push(KeyHint::new("y", "Yank"));
            hints.push(KeyHint::new("w", "Publish"));
            hints.push(KeyHint::new("c", "Clear"));
            hints.push(KeyHint::new("u", "Unsubscribe"));
            if self.use_jetstream {
                hints.push(KeyHint::new("v", "Stream"));
                hints.push(KeyHint::new("b", "Browse"));
            }
        }
        if self.use_jetstream {
            hints.push(KeyHint::new("m", "-> Core NATS"));
        } else {
            hints.push(KeyHint::new("m", "-> JetStream"));
        }
        if self.use_jetstream && !has_sub {
            hints.push(KeyHint::new("d", "Delivery"));
        }
        hints
    }

    pub fn push_messages(&mut self, incoming: Vec<LiveMessage>) {
        for msg in incoming {
            self.retained_bytes += msg.data.len();
            self.messages.push(msg);
            while self.messages.len() > 1
                && (self.retained_bytes > MAX_RETAINED_BYTES
                    || self.messages.len() > MAX_RETAINED_MSGS)
            {
                let removed = self.messages.remove(0);
                self.retained_bytes = self.retained_bytes.saturating_sub(removed.data.len());
            }
        }
        self.status = MonitorStatus::Live;
        self.apply_filter();
    }

    pub fn set_filter(&mut self, query: &str) {
        self.filter_text = query.to_string();
        self.apply_filter();
    }

    fn apply_filter(&mut self) {
        self.filtered = filter_messages(&self.messages, &self.filter_text);
        self.nav.set_len(self.filtered.len());
        self.render_preview(self.nav.selected);
    }

    pub fn set_json_filter(&mut self, filter: &str) {
        self.json_filter = filter.to_string();
        if filter.is_empty() {
            self.detail_title = "Message Detail".to_string();
        } else {
            self.detail_title = format!("Detail (jq: {filter})");
        }
        self.render_preview(self.nav.selected);
    }

    pub fn set_pipeline(&mut self, expr: &str) -> Result<(), String> {
        if expr.trim().is_empty() {
            self.pipeline = None;
            self.detail_title = "Message Detail".to_string();
        } else {
            let p = parse_pipeline(expr).map_err(|e| format!("Pipeline: {e}"))?;
            self.detail_title = format!("Detail (pipeline: {expr})");
            self.pipeline = Some(p);
        }
        self.render_preview(self.nav.selected);
        Ok(())
    }

    /// Returns the selected message (display order is newest-first).
    pub fn selected_message(&self) -> Option<&LiveMessage> {
        if self.filtered.is_empty() || self.nav.selected >= self.filtered.len() {
            return None;
        }
        let actual_idx = self.filtered.len() - 1 - self.nav.selected;
        self.filtered.get(actual_idx)
    }

    /// Renders preview for 0-based `display_idx` (newest-first, matching Go's `mm.renderPreview(0)`).
    pub fn render_preview(&mut self, display_idx: usize) {
        if self.filtered.is_empty() || display_idx >= self.filtered.len() {
            self.preview.set_text("");
            return;
        }
        let actual_idx = self.filtered.len() - 1 - display_idx;
        let Some(msg) = self.filtered.get(actual_idx) else {
            self.preview.set_text("");
            return;
        };

        let mut b = format!(
            "Subject:   {}\n\
             Time:      {}\n\
             Size:      {}\n",
            msg.subject,
            msg.timestamp.format("%Y-%m-%d %H:%M:%S%.3f"),
            format_bytes(msg.data.len() as u64),
        );
        if !msg.stream.is_empty() {
            b.push_str(&format!("Stream:    {}\n", msg.stream));
        }
        if msg.sequence > 0 {
            b.push_str(&format!("Sequence:  {}\n", msg.sequence));
        }
        if !msg.headers.is_empty() {
            b.push_str("\nHeaders:\n");
            for (k, v) in &msg.headers {
                b.push_str(&format!("  {k}: {}\n", v.join(", ")));
            }
        }

        let is_valid_json = serde_json::from_slice::<Value>(&msg.data).is_ok();

        if let Some(ref p) = self.pipeline
            && is_valid_json
        {
            b.push_str(&format!("\nPipeline:  {}\n", p.as_str()));
            match p.execute(&msg.data) {
                Ok(res) => {
                    b.push_str("\nResult:\n");
                    b.push_str(&escape_dynamic_text(&res));
                    self.preview.set_text(b);
                    self.preview.scroll_to(0, 0);
                    return;
                }
                Err(e) => {
                    b.push_str(&format!("\nPipeline error: {e}\n"));
                }
            }
        }

        if !self.json_filter.is_empty() && is_valid_json {
            b.push_str(&format!("\nFilter:    {}\n", self.json_filter));
            match evaluate_jsonpath(&msg.data, &self.json_filter) {
                Ok(res) => {
                    b.push_str("\nResult:\n");
                    b.push_str(&escape_dynamic_text(&res));
                    self.preview.set_text(b);
                    self.preview.scroll_to(0, 0);
                    return;
                }
                Err(e) => {
                    b.push_str(&format!("\nFilter error: {e}\n"));
                }
            }
        }

        b.push_str("\nPayload:\n");
        let data = format_preview_payload(&msg.data);
        b.push_str(&escape_dynamic_text(&data));

        self.preview.set_text(b);
        self.preview.scroll_to(0, 0);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Result<Option<MessageMonitorEvent>, ()> {
        if self.subject_focused {
            match event.code {
                KeyCode::Esc => {
                    self.subject_focused = false;
                    return Ok(None);
                }
                KeyCode::Enter => {
                    self.subject_focused = false;
                    let val = self.subject_input.trim().to_string();
                    if !self.stream_name.is_empty() {
                        self.set_filter(&val);
                        return Ok(None);
                    }
                    if !val.is_empty() {
                        self.active_subject = val.clone();
                        return Ok(Some(MessageMonitorEvent::SubscribeSubject(val)));
                    }
                    return Ok(None);
                }
                KeyCode::Backspace => {
                    self.subject_input.pop();
                    return Ok(None);
                }
                KeyCode::Char(c) => {
                    self.subject_input.push(c);
                    return Ok(None);
                }
                _ => return Ok(None),
            }
        }

        if handle_master_detail_preview(&mut self.layout, &mut self.preview, event) {
            return Ok(None);
        }

        if event.code == KeyCode::Esc {
            if self.pipeline.is_some() {
                self.pipeline = None;
                self.detail_title = "Message Detail".to_string();
                self.render_preview(self.nav.selected);
                return Ok(None);
            }
            if !self.json_filter.is_empty() {
                self.json_filter.clear();
                self.detail_title = "Message Detail".to_string();
                self.render_preview(self.nav.selected);
                return Ok(None);
            }
            if !self.filter_text.is_empty() {
                self.set_filter("");
                return Ok(None);
            }
            return Err(());
        }

        match event.code {
            KeyCode::Char('/') => {
                if self.status != MonitorStatus::Live {
                    self.subject_focused = true;
                    return Ok(None);
                }
                return Ok(Some(MessageMonitorEvent::ActivateSearchFilter(
                    self.filter_text.clone(),
                )));
            }
            KeyCode::Char('c') => {
                self.messages.clear();
                self.filtered.clear();
                self.retained_bytes = 0;
                self.nav.set_len(0);
                self.preview.set_text("");
                return Ok(None);
            }
            KeyCode::Char('p') => {
                self.layout.toggle_detail();
                return Ok(None);
            }
            KeyCode::Char('u') => {
                self.status = MonitorStatus::Idle;
                self.messages.clear();
                self.filtered.clear();
                self.nav.set_len(0);
                self.preview.set_text("");
                return Ok(Some(MessageMonitorEvent::Unsubscribe));
            }
            KeyCode::Char('m') => {
                if self.status == MonitorStatus::Live {
                    return Ok(Some(MessageMonitorEvent::ToastWarning(
                        "Unsubscribe first to change mode (press 'u')".to_string(),
                    )));
                }
                self.use_jetstream = !self.use_jetstream;
                let msg = if self.use_jetstream {
                    "JetStream mode - can replay historical messages"
                } else {
                    "Core NATS mode - new messages only"
                };
                return Ok(Some(MessageMonitorEvent::ToastInfo(msg.to_string())));
            }
            KeyCode::Char('d') => {
                if !self.use_jetstream {
                    return Ok(Some(MessageMonitorEvent::ToastInfo(
                        "Deliver policy only applies to JetStream mode".to_string(),
                    )));
                }
                if self.status == MonitorStatus::Live {
                    return Ok(Some(MessageMonitorEvent::ToastWarning(
                        "Unsubscribe first to change policy (press 'u')".to_string(),
                    )));
                }
                self.deliver_policy = self.deliver_policy.cycle_next();
                return Ok(Some(MessageMonitorEvent::ToastInfo(format!(
                    "Deliver: {}",
                    self.deliver_policy.short_label()
                ))));
            }
            KeyCode::Char('y') => {
                if let Some(msg) = self.selected_message() {
                    let s = String::from_utf8_lossy(&msg.data);
                    let _ = clipboard::copy(&s);
                    return Ok(Some(MessageMonitorEvent::ToastSuccess(format!(
                        "Copied {}",
                        format_bytes(msg.data.len() as u64)
                    ))));
                }
                return Ok(None);
            }
            KeyCode::Char('Y') => {
                if let Some(msg) = self.selected_message() {
                    let payload_val =
                        serde_json::from_slice::<Value>(&msg.data).unwrap_or_else(|_| {
                            Value::String(String::from_utf8_lossy(&msg.data).into_owned())
                        });
                    let full = json!({
                        "subject": msg.subject,
                        "timestamp": msg.timestamp.to_rfc3339(),
                        "sequence": msg.sequence,
                        "headers": msg.headers,
                        "payload": payload_val,
                    });
                    if let Ok(bytes) = marshal_display_json(&full, "  ") {
                        let _ = clipboard::copy(&String::from_utf8_lossy(&bytes));
                        return Ok(Some(MessageMonitorEvent::ToastSuccess(
                            "Copied full message".to_string(),
                        )));
                    }
                }
                return Ok(None);
            }
            KeyCode::Char('R') => {
                if let Some(msg) = self.selected_message() {
                    return Ok(Some(MessageMonitorEvent::OpenRepublish {
                        subject: msg.subject.clone(),
                        payload: String::from_utf8_lossy(&msg.data).into_owned(),
                    }));
                }
                return Ok(None);
            }
            KeyCode::Char('w') => {
                return Ok(Some(MessageMonitorEvent::OpenPublishOrRequest(
                    self.active_subject.clone(),
                )));
            }
            KeyCode::Char('v') => {
                if let Some(msg) = self.selected_message()
                    && !msg.stream.is_empty()
                {
                    return Ok(Some(MessageMonitorEvent::NavigateStreamDetail(
                        msg.stream.clone(),
                    )));
                }
                return Ok(None);
            }
            KeyCode::Char('n') => {
                if let Some(msg) = self.selected_message()
                    && !msg.stream.is_empty()
                {
                    return Ok(Some(MessageMonitorEvent::NavigateConsumers(
                        msg.stream.clone(),
                    )));
                }
                return Ok(None);
            }
            KeyCode::Char('b') => {
                if let Some(msg) = self.selected_message()
                    && !msg.stream.is_empty()
                {
                    return Ok(Some(MessageMonitorEvent::NavigateBrowser(
                        msg.stream.clone(),
                    )));
                }
                return Ok(None);
            }
            KeyCode::Char('f') => {
                return Ok(Some(MessageMonitorEvent::ActivateJqFilter(
                    self.json_filter.clone(),
                )));
            }
            KeyCode::Char('F') => {
                let raw = self
                    .pipeline
                    .as_ref()
                    .map(|p| p.as_str().to_string())
                    .unwrap_or_default();
                return Ok(Some(MessageMonitorEvent::ActivatePipelineFilter(raw)));
            }
            _ => {}
        }

        if self.nav.handle_key(event) {
            self.render_preview(self.nav.selected);
        }
        Ok(None)
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let (master_area, detail_area) = self.layout.split_areas(area);

        let master_title = if self.status == MonitorStatus::Live && !self.active_subject.is_empty()
        {
            format!(" Messages - {} ", self.active_subject)
        } else {
            " Messages ".to_string()
        };

        let master_block = Block::default()
            .title(master_title)
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.accent))
            .style(Style::default().bg(theme.colors.bg));
        let master_inner = master_block.inner(master_area);
        frame.render_widget(master_block, master_area);

        let master_rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(1)])
            .split(master_inner);

        let subj_label = if self.stream_name.is_empty() {
            "Subject: "
        } else {
            "Filter: "
        };
        let subj_val = if self.subject_input.is_empty() {
            if self.stream_name.is_empty() {
                ">"
            } else {
                "filter subjects..."
            }
        } else {
            &self.subject_input
        };
        let mode_str = if self.use_jetstream {
            format!("JS {}", self.deliver_policy.short_label())
        } else {
            "NATS".to_string()
        };
        let status_span = match self.status {
            MonitorStatus::Idle => {
                Span::styled("Not subscribed", Style::default().fg(theme.colors.fg_dim))
            }
            MonitorStatus::Subscribing => {
                Span::styled("Subscribing...", Style::default().fg(theme.colors.warning))
            }
            MonitorStatus::Error => Span::styled("Error", Style::default().fg(theme.colors.error)),
            MonitorStatus::Live => Span::styled(
                format!("Live ({} msgs)", self.messages.len()),
                Style::default().fg(theme.colors.healthy),
            ),
        };

        let top_line = Line::from(vec![
            Span::styled(subj_label, Style::default().fg(theme.colors.fg_dim)),
            Span::styled(
                format!(
                    "{}{}",
                    subj_val,
                    if self.subject_focused { "_" } else { "" }
                ),
                Style::default().fg(theme.colors.fg),
            ),
            Span::raw("   "),
            Span::styled(mode_str, Style::default().fg(theme.colors.accent)),
            Span::raw("   "),
            status_span,
        ]);
        frame.render_widget(Paragraph::new(top_line), master_rows[0]);

        let header = Row::new(vec![
            Cell::from("TIME"),
            Cell::from("SUBJECT"),
            Cell::from("SIZE"),
        ])
        .style(
            Style::default()
                .fg(theme.colors.table_header)
                .add_modifier(Modifier::BOLD),
        );

        let rows: Vec<Row> = self
            .filtered
            .iter()
            .rev()
            .enumerate()
            .map(|(display_idx, msg)| {
                let style = if display_idx == self.nav.selected {
                    Style::default()
                        .bg(theme.colors.highlight)
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.colors.fg)
                };
                Row::new(vec![
                    Cell::from(msg.timestamp.format("%H:%M:%S%.3f").to_string()),
                    Cell::from(msg.subject.clone()),
                    Cell::from(format_bytes(msg.data.len() as u64)),
                ])
                .style(style)
            })
            .collect();

        let table = Table::new(
            rows,
            [
                Constraint::Length(13),
                Constraint::Min(20),
                Constraint::Length(10),
            ],
        )
        .header(header);
        frame.render_widget(table, master_rows[1]);

        if let Some(d_area) = detail_area {
            self.preview
                .render(frame, d_area, Some(&self.detail_title), theme);
        }
    }
}
