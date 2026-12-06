//! JetStream Message Browser view (`MessageBrowser` in `message_browser.go`).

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
    Pipeline, evaluate_jsonpath, format_bytes, format_number, format_preview_payload,
    marshal_display_json, parse_pipeline,
};
use crate::nats::RawMessage;
use crate::ui::preview::{
    MasterDetailLayout, ScrollTextView, escape_dynamic_text, handle_master_detail_preview,
};

pub const BROWSER_PAGE_BYTES: usize = 8 * 1024 * 1024;
pub const BROWSER_PAGE_MSGS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageBrowserEvent {
    LoadLatestPage,
    LoadFromFirstSeq(u64),
    OpenPublish(String),
    OpenRepublish { subject: String, payload: String },
    ActivateJqFilter(String),
    ActivatePipelineFilter(String),
    ToastSuccess(String),
    ToastError(String),
}

/// Sequence-based stream message browser (`MessageBrowser` in `message_browser.go`).
#[derive(Debug)]
pub struct MessageBrowserView {
    pub stream_name: String,
    pub messages: Vec<RawMessage>,
    pub total_msgs: u64,
    pub first_seq: u64,
    pub last_seq: u64,
    pub json_filter: String,
    pub pipeline: Option<Pipeline>,
    pub detail_title: String,
    pub nav: TableNavState,
    pub layout: MasterDetailLayout,
    pub preview: ScrollTextView,
}

impl Clone for MessageBrowserView {
    fn clone(&self) -> Self {
        let pipeline = self
            .pipeline
            .as_ref()
            .and_then(|p| parse_pipeline(p.as_str()).ok());
        Self {
            stream_name: self.stream_name.clone(),
            messages: self.messages.clone(),
            total_msgs: self.total_msgs,
            first_seq: self.first_seq,
            last_seq: self.last_seq,
            json_filter: self.json_filter.clone(),
            pipeline,
            detail_title: self.detail_title.clone(),
            nav: self.nav.clone(),
            layout: self.layout.clone(),
            preview: self.preview.clone(),
        }
    }
}

impl MessageBrowserView {
    pub fn new(stream_name: impl Into<String>) -> Self {
        Self {
            stream_name: stream_name.into(),
            messages: Vec::new(),
            total_msgs: 0,
            first_seq: 0,
            last_seq: 0,
            json_filter: String::new(),
            pipeline: None,
            detail_title: "Message Detail".to_string(),
            nav: TableNavState::new(0),
            layout: MasterDetailLayout::new(50),
            preview: ScrollTextView::new(),
        }
    }

    pub fn name(&self) -> String {
        format!("Browse: {}", self.stream_name)
    }

    pub fn command_context(&self) -> CommandContext {
        CommandContext {
            stream: self.stream_name.clone(),
            ..CommandContext::default()
        }
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("G", "Last msg"),
            KeyHint::new("0", "First msg"),
            KeyHint::new("w", "Publish"),
            KeyHint::new("R", "Republish"),
            KeyHint::new("y", "Yank"),
            KeyHint::new("f", "JSON filter"),
            KeyHint::new("F", "Pipeline"),
            KeyHint::new("x", "Export page"),
            KeyHint::new("p", "Preview"),
            KeyHint::new("r", "Refresh"),
            KeyHint::new("Esc", "Back"),
        ]
    }

    pub fn set_page(
        &mut self,
        messages: Vec<RawMessage>,
        total_msgs: u64,
        first_seq: u64,
        last_seq: u64,
    ) {
        self.total_msgs = total_msgs;
        self.first_seq = first_seq;
        self.last_seq = last_seq;
        self.messages = messages;
        self.nav.set_len(self.messages.len());
        self.render_preview(1);
    }

    pub fn selected_message(&self) -> Option<&RawMessage> {
        self.messages.get(self.nav.selected)
    }

    pub fn set_json_filter(&mut self, filter: &str) {
        self.json_filter = filter.to_string();
        if filter.is_empty() {
            self.detail_title = "Message Detail".to_string();
        } else {
            self.detail_title = format!("Detail (jq: {filter})");
        }
        self.render_preview(self.nav.selected + 1);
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
        self.render_preview(self.nav.selected + 1);
        Ok(())
    }

    /// Renders message preview for 1-based `row` (matching Go's `mb.renderPreview(1)`).
    pub fn render_preview(&mut self, row: usize) {
        let idx = row.saturating_sub(1);
        let Some(msg) = self.messages.get(idx) else {
            self.preview.set_text("");
            return;
        };

        let mut b = format!(
            "Subject:   {}\n\
             Sequence:  {}\n\
             Time:      {}\n\
             Size:      {}\n",
            msg.subject,
            msg.sequence,
            msg.time.format("%Y-%m-%d %H:%M:%S%.3f"),
            format_bytes(msg.data.len() as u64),
        );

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

    /// Handles keyboard input. Returns `Ok(Some(event))` when an action is triggered,
    /// `Ok(None)` when handled internally, or `Err(())` when `Esc` should pop the view stack.
    pub fn handle_key(&mut self, event: KeyEvent) -> Result<Option<MessageBrowserEvent>, ()> {
        if handle_master_detail_preview(&mut self.layout, &mut self.preview, event) {
            return Ok(None);
        }
        if event.code == KeyCode::Esc {
            if self.pipeline.is_some() {
                self.pipeline = None;
                self.detail_title = "Message Detail".to_string();
                self.render_preview(self.nav.selected + 1);
                return Ok(None);
            }
            if !self.json_filter.is_empty() {
                self.json_filter.clear();
                self.detail_title = "Message Detail".to_string();
                self.render_preview(self.nav.selected + 1);
                return Ok(None);
            }
            return Err(());
        }

        match event.code {
            KeyCode::Char('f') => {
                return Ok(Some(MessageBrowserEvent::ActivateJqFilter(
                    self.json_filter.clone(),
                )));
            }
            KeyCode::Char('F') => {
                let raw = self
                    .pipeline
                    .as_ref()
                    .map(|p| p.as_str().to_string())
                    .unwrap_or_default();
                return Ok(Some(MessageBrowserEvent::ActivatePipelineFilter(raw)));
            }
            KeyCode::Char('G' | 'r') => {
                return Ok(Some(MessageBrowserEvent::LoadLatestPage));
            }
            KeyCode::Char('0') => {
                return Ok(Some(MessageBrowserEvent::LoadFromFirstSeq(
                    self.first_seq.max(1),
                )));
            }
            KeyCode::Char('w') => {
                return Ok(Some(MessageBrowserEvent::OpenPublish(
                    self.stream_name.clone(),
                )));
            }
            KeyCode::Char('R') => {
                if let Some(msg) = self.selected_message() {
                    return Ok(Some(MessageBrowserEvent::OpenRepublish {
                        subject: msg.subject.clone(),
                        payload: String::from_utf8_lossy(&msg.data).into_owned(),
                    }));
                }
                return Ok(None);
            }
            KeyCode::Char('y') => {
                if let Some(msg) = self.selected_message() {
                    let s = String::from_utf8_lossy(&msg.data);
                    let _ = clipboard::copy(&s);
                    return Ok(Some(MessageBrowserEvent::ToastSuccess(format!(
                        "Copied {}",
                        format_bytes(msg.data.len() as u64)
                    ))));
                }
                return Ok(None);
            }
            KeyCode::Char('x') => {
                if !self.messages.is_empty() {
                    let mut lines = Vec::with_capacity(self.messages.len());
                    for msg in &self.messages {
                        let payload_val = serde_json::from_slice::<Value>(&msg.data)
                            .unwrap_or_else(|_| {
                                Value::String(String::from_utf8_lossy(&msg.data).into_owned())
                            });
                        let entry = json!({
                            "sequence": msg.sequence,
                            "subject": msg.subject,
                            "time": msg.time.to_rfc3339(),
                            "headers": msg.headers,
                            "payload": payload_val,
                        });
                        if let Ok(line) = marshal_display_json(&entry, "") {
                            lines.push(String::from_utf8_lossy(&line).into_owned());
                        }
                    }
                    let _ = clipboard::copy(&lines.join("\n"));
                    return Ok(Some(MessageBrowserEvent::ToastSuccess(format!(
                        "Exported {} messages to clipboard",
                        self.messages.len()
                    ))));
                }
                return Ok(None);
            }
            KeyCode::Char('p') => {
                self.layout.toggle_detail();
                return Ok(None);
            }
            _ => {}
        }

        if self.nav.handle_key(event) {
            self.render_preview(self.nav.selected + 1);
        }
        Ok(None)
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let (master_area, detail_area) = self.layout.split_areas(area);

        let master_block = Block::default()
            .title(format!(" Browse: {} ", self.stream_name))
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

        let nav_line =
            if let (Some(first), Some(last)) = (self.messages.first(), self.messages.last()) {
                Line::from(vec![
                    Span::styled(
                        format!("{} ", self.stream_name),
                        Style::default().fg(theme.colors.accent),
                    ),
                    Span::styled(
                        format!(
                            "showing {}–{} of {} msgs (seq {}–{})",
                            first.sequence,
                            last.sequence,
                            format_number(self.total_msgs),
                            self.first_seq,
                            self.last_seq
                        ),
                        Style::default().fg(theme.colors.fg_dim),
                    ),
                ])
            } else {
                Line::from(vec![
                    Span::styled(
                        format!("{} ", self.stream_name),
                        Style::default().fg(theme.colors.accent),
                    ),
                    Span::styled(
                        format!(
                            "{} total msgs, seq {}–{}",
                            format_number(self.total_msgs),
                            self.first_seq,
                            self.last_seq
                        ),
                        Style::default().fg(theme.colors.fg_dim),
                    ),
                ])
            };
        frame.render_widget(Paragraph::new(nav_line), master_rows[0]);

        let header = Row::new(vec![
            Cell::from("SEQ"),
            Cell::from("SUBJECT"),
            Cell::from("TIME"),
            Cell::from("SIZE"),
        ])
        .style(
            Style::default()
                .fg(theme.colors.table_header)
                .add_modifier(Modifier::BOLD),
        );

        let rows: Vec<Row> = self
            .messages
            .iter()
            .enumerate()
            .map(|(idx, msg)| {
                let style = if idx == self.nav.selected {
                    Style::default()
                        .bg(theme.colors.highlight)
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.colors.fg)
                };
                Row::new(vec![
                    Cell::from(format!("{}", msg.sequence)),
                    Cell::from(msg.subject.clone()),
                    Cell::from(msg.time.format("%H:%M:%S").to_string()),
                    Cell::from(format_bytes(msg.data.len() as u64)),
                ])
                .style(style)
            })
            .collect();

        let table = Table::new(
            rows,
            [
                Constraint::Length(8),
                Constraint::Min(18),
                Constraint::Length(10),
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
