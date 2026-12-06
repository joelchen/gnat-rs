//! Interactive Request/Reply tester view (`RequestReply` in `request_reply.go`).

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use galaxy_tui_core::{KeyHint, ParsedTheme, TableNavState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table};

use crate::clipboard;
use crate::eval::{format_bytes, format_preview_payload, parse_duration};
use crate::nats::RequestResponse;
use crate::ui::preview::{ScrollTextView, escape_dynamic_text};

#[derive(Debug, Clone)]
pub struct RequestEntry {
    pub subject: String,
    pub payload: String,
    pub headers: HashMap<String, Vec<String>>,
    pub timeout: Duration,
    pub response: Option<RequestResponse>,
    pub error: Option<String>,
    pub latency: Duration,
    pub time: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestReplyEvent {
    SendRequest {
        subject: String,
        payload: Vec<u8>,
        headers: HashMap<String, Vec<String>>,
        timeout: Duration,
    },
    ToastSuccess(String),
    ToastWarning(String),
    ToastError(String),
}

/// Interactive Request/Reply tester view (`RequestReply` in `request_reply.go`).
#[derive(Debug, Clone)]
pub struct RequestReplyView {
    pub subject: String,
    pub payload: String,
    pub header_key: String,
    pub header_val: String,
    pub timeout_str: String,
    pub focus_idx: usize,
    pub history: Vec<RequestEntry>,
    pub history_nav: TableNavState,
    pub response_view: ScrollTextView,
}

impl Default for RequestReplyView {
    fn default() -> Self {
        Self::new("")
    }
}

impl RequestReplyView {
    pub fn new(subject: impl Into<String>) -> Self {
        let mut response_view = ScrollTextView::new();
        response_view.set_text("Send a request with Ctrl+S");
        Self {
            subject: subject.into(),
            payload: String::new(),
            header_key: String::new(),
            header_val: String::new(),
            timeout_str: "5s".to_string(),
            focus_idx: 0,
            history: Vec::new(),
            history_nav: TableNavState::new(0),
            response_view,
        }
    }

    pub fn name(&self) -> &'static str {
        "Request/Reply"
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("Ctrl+S", "Send"),
            KeyHint::new("Tab", "Next field"),
            KeyHint::new("y", "Yank response"),
            KeyHint::new("c", "Clear"),
            KeyHint::new("Esc", "Back"),
        ]
    }

    pub fn record_entry(&mut self, entry: RequestEntry) {
        self.render_response(&entry);
        self.history.insert(0, entry);
        if self.history.len() > 50 {
            self.history.truncate(50);
        }
        self.history_nav.set_len(self.history.len());
        self.history_nav.selected = 0;
    }

    pub fn render_response(&mut self, entry: &RequestEntry) {
        if let Some(ref err) = entry.error {
            let text = format!("Error: {}\nLatency: {}ms\n", err, entry.latency.as_millis());
            self.response_view.set_text(text);
            return;
        }
        let Some(ref resp) = entry.response else {
            return;
        };
        let mut b = format!(
            "Subject:  {}\n\
             Latency:  {}ms\n\
             Size:     {}\n",
            resp.subject,
            entry.latency.as_millis(),
            format_bytes(resp.data.len() as u64),
        );
        if !resp.headers.is_empty() {
            b.push_str("\nHeaders:\n");
            for (k, v) in &resp.headers {
                b.push_str(&format!("  {k}: {}\n", v.join(", ")));
            }
        }
        b.push_str("\nPayload:\n");
        let data = format_preview_payload(&resp.data);
        b.push_str(&escape_dynamic_text(&data));

        self.response_view.set_text(b);
        self.response_view.scroll_to(0, 0);
    }

    fn build_request_event(&self) -> RequestReplyEvent {
        let subject = self.subject.trim().to_string();
        if subject.is_empty() {
            return RequestReplyEvent::ToastWarning("Subject is required".to_string());
        }
        let timeout_str = if self.timeout_str.trim().is_empty() {
            "5s"
        } else {
            self.timeout_str.trim()
        };
        let timeout = match parse_duration(timeout_str) {
            Ok(d) if !d.is_zero() => d,
            _ => Duration::from_secs(5),
        };
        let mut headers = HashMap::new();
        if !self.header_key.trim().is_empty() {
            headers.insert(
                self.header_key.trim().to_string(),
                vec![self.header_val.clone()],
            );
        }
        RequestReplyEvent::SendRequest {
            subject,
            payload: self.payload.as_bytes().to_vec(),
            headers,
            timeout,
        }
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<RequestReplyEvent> {
        match (event.code, event.modifiers) {
            (KeyCode::Char('s'), m) if m.contains(KeyModifiers::CONTROL) => {
                return Some(self.build_request_event());
            }
            (KeyCode::Enter, _) if self.focus_idx == 0 => {
                return Some(self.build_request_event());
            }
            (KeyCode::Tab, _) => {
                self.focus_idx = (self.focus_idx + 1) % 6;
                return None;
            }
            (KeyCode::BackTab, _) => {
                self.focus_idx = (self.focus_idx + 5) % 6;
                return None;
            }
            _ => {}
        }

        if self.focus_idx == 5 {
            match event.code {
                KeyCode::Char('y') => {
                    if let Some(entry) = self.history.get(self.history_nav.selected)
                        && let Some(ref resp) = entry.response
                    {
                        let _ = clipboard::copy(&String::from_utf8_lossy(&resp.data));
                        return Some(RequestReplyEvent::ToastSuccess(
                            "Copied response payload".to_string(),
                        ));
                    }
                    return None;
                }
                KeyCode::Char('c') => {
                    self.history.clear();
                    self.history_nav.set_len(0);
                    self.response_view.set_text("Send a request with Ctrl+S");
                    return None;
                }
                _ => {
                    if self.history_nav.handle_key(event)
                        && let Some(entry) = self.history.get(self.history_nav.selected).cloned()
                    {
                        self.render_response(&entry);
                    }
                    return None;
                }
            }
        }

        let target = match self.focus_idx {
            0 => &mut self.subject,
            1 => &mut self.payload,
            2 => &mut self.header_key,
            3 => &mut self.header_val,
            4 => &mut self.timeout_str,
            _ => return None,
        };

        match event.code {
            KeyCode::Backspace => {
                target.pop();
            }
            KeyCode::Char(c) => {
                target.push(c);
            }
            _ => {}
        }
        None
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
            .split(area);

        let form_block = Block::default()
            .title(" Request ")
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.accent))
            .style(Style::default().bg(theme.colors.bg));

        let field_line = |idx: usize, label: &str, val: &str, placeholder: &str| -> Line {
            let focused = self.focus_idx == idx;
            let prefix = if focused { "▶ " } else { "  " };
            let label_style = if focused {
                Style::default()
                    .fg(theme.colors.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.colors.fg_dim)
            };
            let val_span = if val.is_empty() {
                Span::styled(
                    placeholder.to_string(),
                    Style::default().fg(theme.colors.fg_dim),
                )
            } else {
                Span::styled(
                    format!("{val}{}", if focused { "_" } else { "" }),
                    Style::default().fg(theme.colors.fg),
                )
            };
            Line::from(vec![
                Span::styled(format!("{prefix}{label:<12}: "), label_style),
                val_span,
            ])
        };

        let form_lines = vec![
            field_line(0, "Subject", &self.subject, "orders.get"),
            Line::from(""),
            field_line(1, "Payload", &self.payload, "request payload..."),
            Line::from(""),
            field_line(2, "Header Key", &self.header_key, "key"),
            field_line(3, "Header Val", &self.header_val, "value"),
            field_line(4, "Timeout", &self.timeout_str, "5s"),
        ];
        frame.render_widget(Paragraph::new(form_lines).block(form_block), cols[0]);

        let right_rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(68), Constraint::Percentage(32)])
            .split(cols[1]);

        self.response_view
            .render(frame, right_rows[0], Some("Response"), theme);

        let hist_header = Row::new(vec![
            Cell::from("TIME"),
            Cell::from("SUBJECT"),
            Cell::from("STATUS"),
            Cell::from("LATENCY"),
        ])
        .style(
            Style::default()
                .fg(theme.colors.table_header)
                .add_modifier(Modifier::BOLD),
        );

        let hist_rows: Vec<Row> = self
            .history
            .iter()
            .enumerate()
            .map(|(idx, e)| {
                let (status_str, status_col) = if e.error.is_some() {
                    ("ERR", theme.colors.error)
                } else {
                    ("OK", theme.colors.healthy)
                };
                let style = if idx == self.history_nav.selected {
                    Style::default()
                        .bg(theme.colors.highlight)
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.colors.fg)
                };
                Row::new(vec![
                    Cell::from(e.time.format("%H:%M:%S").to_string()),
                    Cell::from(e.subject.clone()),
                    Cell::from(status_str).style(Style::default().fg(status_col)),
                    Cell::from(format!("{}ms", e.latency.as_millis())),
                ])
                .style(style)
            })
            .collect();

        let hist_border = if self.focus_idx == 5 {
            theme.colors.accent
        } else {
            theme.colors.panel_border
        };
        let hist_block = Block::default()
            .title(" History ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(hist_border))
            .style(Style::default().bg(theme.colors.bg));

        let hist_table = Table::new(
            hist_rows,
            [
                Constraint::Length(10),
                Constraint::Min(18),
                Constraint::Length(8),
                Constraint::Length(10),
            ],
        )
        .header(hist_header)
        .block(hist_block);
        frame.render_widget(hist_table, right_rows[1]);
    }
}
