//! Pub/Sub Playground split view (`Playground` in `playground.go`).

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use galaxy_tui_core::{KeyHint, ParsedTheme, TableNavState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table};

use crate::eval::{format_bytes, format_preview_payload};
use crate::nats::LiveMessage;
use crate::ui::preview::{
    MasterDetailLayout, ScrollTextView, escape_dynamic_text, handle_text_view_scroll,
};

const PLAYGROUND_MAX_MESSAGES: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaygroundEvent {
    Publish {
        subject: String,
        payload: Vec<u8>,
        headers: HashMap<String, Vec<String>>,
        auto_subscribe: bool,
    },
    Unsubscribe,
    ToastInfo(String),
    ToastWarning(String),
}

/// Split publisher + auto-subscribing live subscriber view (`Playground` in `playground.go`).
#[derive(Debug, Clone)]
pub struct PlaygroundView {
    pub pub_subject: String,
    pub pub_payload: String,
    pub pub_header_k: String,
    pub pub_header_v: String,
    pub focus_idx: usize,

    pub active: bool,
    pub use_js: bool,
    pub pub_count: usize,
    pub messages: Vec<LiveMessage>,
    pub sub_nav: TableNavState,
    pub sub_layout: MasterDetailLayout,
    pub sub_preview: ScrollTextView,
}

impl Default for PlaygroundView {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaygroundView {
    pub fn new() -> Self {
        Self {
            pub_subject: String::new(),
            pub_payload: String::new(),
            pub_header_k: String::new(),
            pub_header_v: String::new(),
            focus_idx: 0,
            active: false,
            use_js: true,
            pub_count: 0,
            messages: Vec::new(),
            sub_nav: TableNavState::new(0),
            sub_layout: MasterDetailLayout::new(50),
            sub_preview: ScrollTextView::new(),
        }
    }

    pub fn name(&self) -> &'static str {
        "Playground"
    }

    pub fn is_text_input_focused(&self) -> bool {
        self.focus_idx < 4
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        let mut hints = vec![
            KeyHint::new("Ctrl+S", "Publish"),
            KeyHint::new("Tab", "Next field"),
            KeyHint::new("m", "Toggle JS/NATS"),
        ];
        if self.active {
            hints.push(KeyHint::new("u", "Unsubscribe"));
            hints.push(KeyHint::new("c", "Clear"));
        }
        hints.push(KeyHint::new("Esc", "Back"));
        hints
    }

    pub fn push_message(&mut self, msg: LiveMessage) {
        self.active = true;
        self.messages.push(msg);
        if self.messages.len() > PLAYGROUND_MAX_MESSAGES {
            let drop_count = self.messages.len() - PLAYGROUND_MAX_MESSAGES;
            self.messages.drain(0..drop_count);
        }
        self.sub_nav.set_len(self.messages.len());
        self.render_sub_preview(self.sub_nav.selected);
    }

    pub fn render_sub_preview(&mut self, display_idx: usize) {
        if self.messages.is_empty() || display_idx >= self.messages.len() {
            self.sub_preview.set_text("");
            return;
        }
        let actual_idx = self.messages.len() - 1 - display_idx;
        let Some(msg) = self.messages.get(actual_idx) else {
            self.sub_preview.set_text("");
            return;
        };

        let mut b = format!(
            "Subject: {}\n\
             Time:    {}\n\
             Size:    {}\n",
            msg.subject,
            msg.timestamp.format("%H:%M:%S%.3f"),
            format_bytes(msg.data.len() as u64),
        );
        if !msg.headers.is_empty() {
            b.push_str("\nHeaders:\n");
            for (k, v) in &msg.headers {
                b.push_str(&format!("  {k}: {}\n", v.join(", ")));
            }
        }
        b.push_str("\nPayload:\n");
        let data = format_preview_payload(&msg.data);
        b.push_str(&escape_dynamic_text(&data));

        self.sub_preview.set_text(b);
        self.sub_preview.scroll_to(0, 0);
    }

    fn build_publish_event(&mut self) -> PlaygroundEvent {
        let subject = self.pub_subject.trim().to_string();
        if subject.is_empty() {
            return PlaygroundEvent::ToastWarning("Subject is required".to_string());
        }
        let mut headers = HashMap::new();
        if !self.pub_header_k.trim().is_empty() {
            headers.insert(
                self.pub_header_k.trim().to_string(),
                vec![self.pub_header_v.clone()],
            );
        }
        let auto_subscribe = !self.active;
        self.active = true;
        self.pub_count += 1;
        PlaygroundEvent::Publish {
            subject,
            payload: self.pub_payload.as_bytes().to_vec(),
            headers,
            auto_subscribe,
        }
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<PlaygroundEvent> {
        if self.focus_idx == 5 {
            self.sub_preview.focus();
            if handle_text_view_scroll(&mut self.sub_preview, event) {
                return None;
            }
        } else {
            self.sub_preview.blur();
        }

        match (event.code, event.modifiers) {
            (KeyCode::Char('s'), m) if m.contains(KeyModifiers::CONTROL) => {
                return Some(self.build_publish_event());
            }
            (KeyCode::Enter, _) if self.focus_idx == 0 => {
                return Some(self.build_publish_event());
            }
            (KeyCode::Tab, _) => {
                self.focus_idx = (self.focus_idx + 1) % 6;
                return None;
            }
            (KeyCode::BackTab, _) => {
                self.focus_idx = (self.focus_idx + 5) % 6;
                return None;
            }
            (KeyCode::Char('u'), KeyModifiers::NONE) if !self.is_text_input_focused() => {
                self.active = false;
                return Some(PlaygroundEvent::Unsubscribe);
            }
            (KeyCode::Char('c'), KeyModifiers::NONE) if !self.is_text_input_focused() => {
                self.messages.clear();
                self.sub_nav.set_len(0);
                self.sub_preview.set_text("");
                return None;
            }
            (KeyCode::Char('m'), KeyModifiers::NONE) if !self.is_text_input_focused() => {
                if self.active {
                    return Some(PlaygroundEvent::ToastWarning(
                        "Unsubscribe first to change mode (press 'u')".to_string(),
                    ));
                }
                self.use_js = !self.use_js;
                let mode_msg = if self.use_js {
                    "JetStream mode"
                } else {
                    "Core NATS mode"
                };
                return Some(PlaygroundEvent::ToastInfo(mode_msg.to_string()));
            }
            _ => {}
        }

        if self.focus_idx == 4 {
            if self.sub_nav.handle_key(event) {
                self.render_sub_preview(self.sub_nav.selected);
            }
            return None;
        }

        let target = match self.focus_idx {
            0 => &mut self.pub_subject,
            1 => &mut self.pub_payload,
            2 => &mut self.pub_header_k,
            3 => &mut self.pub_header_v,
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
            .constraints([Constraint::Percentage(35), Constraint::Percentage(65)])
            .split(area);

        let pub_block = Block::default()
            .title(" Publisher ")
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
                Span::styled(format!("{prefix}{label:<10}: "), label_style),
                val_span,
            ])
        };

        let pub_lines = vec![
            field_line(0, "Subject", &self.pub_subject, "orders.new"),
            Line::from(""),
            field_line(1, "Payload", &self.pub_payload, "message payload..."),
            Line::from(""),
            field_line(2, "Header Key", &self.pub_header_k, "key"),
            field_line(3, "Header Val", &self.pub_header_v, "value"),
        ];
        frame.render_widget(Paragraph::new(pub_lines).block(pub_block), cols[0]);

        let (sub_master, sub_detail) = self.sub_layout.split_areas(cols[1]);
        let mode = if self.use_js { "JS" } else { "NATS" };
        let sub_title = if self.active {
            format!(
                " Subscriber - {} [{}] {} msgs ",
                self.pub_subject,
                mode,
                self.messages.len()
            )
        } else {
            " Subscriber ".to_string()
        };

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
            .messages
            .iter()
            .rev()
            .enumerate()
            .map(|(idx, msg)| {
                let style = if idx == self.sub_nav.selected {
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

        let sub_block = Block::default()
            .title(sub_title)
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.accent))
            .style(Style::default().bg(theme.colors.bg));

        let table = Table::new(
            rows,
            [
                Constraint::Length(13),
                Constraint::Min(18),
                Constraint::Length(10),
            ],
        )
        .header(header)
        .block(sub_block);
        frame.render_widget(table, sub_master);

        if let Some(d_area) = sub_detail {
            self.sub_preview
                .render(frame, d_area, Some("Preview"), theme);
        }
    }
}
