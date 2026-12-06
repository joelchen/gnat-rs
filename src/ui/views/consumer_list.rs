//! JetStream Consumers List view (`ConsumerList` in `consumer_list.go`).

use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use galaxy_tui_core::{KeyHint, ParsedTheme, TableNavState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Cell, Row, Table};

use crate::clipboard;
use crate::command::CommandContext;
use crate::eval::{format_bytes, format_json_pretty, format_number, marshal_display_json};
use crate::nats::{ConsumerInfo, RawMessage};
use crate::ui::preview::{MasterDetailLayout, ScrollTextView};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsumerListEvent {
    ConsumerDetail {
        stream: String,
        consumer: String,
    },
    CreateConsumer(String),
    EditConsumer {
        stream: String,
        info: ConsumerInfo,
    },
    DeleteConsumer {
        stream: String,
        consumer: String,
    },
    BulkDeleteConsumers {
        stream: String,
        consumers: Vec<String>,
    },
    Refresh,
    ToastSuccess(String),
    ToastWarning(String),
    ToastInfo(String),
    ToastError(String),
}

/// Master-detail table of consumers for a stream (`ConsumerList` in `consumer_list.go`).
#[derive(Debug, Clone)]
pub struct ConsumerListView {
    pub stream_name: String,
    pub consumers: Vec<ConsumerInfo>,
    pub selected_keys: HashSet<String>,
    pub prev_redelivered: HashMap<String, usize>,
    pub preview_messages: Vec<RawMessage>,
    pub nav: TableNavState,
    pub layout: MasterDetailLayout,
    pub preview: ScrollTextView,
}

impl ConsumerListView {
    pub fn new(stream_name: impl Into<String>) -> Self {
        Self {
            stream_name: stream_name.into(),
            consumers: Vec::new(),
            selected_keys: HashSet::new(),
            prev_redelivered: HashMap::new(),
            preview_messages: Vec::new(),
            nav: TableNavState::new(0),
            layout: MasterDetailLayout::new(60),
            preview: ScrollTextView::new(),
        }
    }

    pub fn name(&self) -> String {
        format!("Consumers: {}", self.stream_name)
    }

    pub fn command_context(&self) -> CommandContext {
        let mut ctx = CommandContext {
            stream: self.stream_name.clone(),
            ..CommandContext::default()
        };
        if let Some(c) = self.selected_consumer() {
            ctx.consumer = c.display_name().to_string();
        }
        ctx
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("Enter", "Detail"),
            KeyHint::new("c", "Create"),
            KeyHint::new("e", "Edit"),
            KeyHint::new("d", "Delete"),
            KeyHint::new("y", "Yank"),
            KeyHint::new("Space", "Select"),
            KeyHint::new("D", "Bulk Delete"),
            KeyHint::new("p", "Preview"),
            KeyHint::new("r", "Refresh"),
        ]
    }

    /// Updates consumer data and checks for redelivery spikes (`delta > 10`).
    pub fn set_consumers(&mut self, data: Vec<ConsumerInfo>) -> Option<String> {
        let mut spike_warning = None;
        if !self.prev_redelivered.is_empty() {
            for c in &data {
                let name = c.display_name();
                if let Some(&prev) = self.prev_redelivered.get(name) {
                    let delta = c.num_redelivered.saturating_sub(prev);
                    if delta > 10 {
                        spike_warning = Some(format!("Redelivery spike: {name} +{delta}"));
                    }
                }
            }
        }
        self.prev_redelivered.clear();
        for c in &data {
            self.prev_redelivered
                .insert(c.display_name().to_string(), c.num_redelivered);
        }
        self.consumers = data;
        self.nav.set_len(self.consumers.len());
        self.update_preview();
        spike_warning
    }

    pub fn selected_consumer(&self) -> Option<&ConsumerInfo> {
        self.consumers.get(self.nav.selected)
    }

    pub fn update_preview(&mut self) {
        let Some(c) = self.selected_consumer().cloned() else {
            self.preview.set_text("");
            return;
        };

        let name = c.display_name();
        let filter = if !c.config.filter_subject.is_empty() {
            c.config.filter_subject.clone()
        } else if !c.config.filter_subjects.is_empty() {
            format!("{:?}", c.config.filter_subjects)
        } else {
            String::new()
        };

        let mut b = format!(
            "Name:         {}\n\
             Type:         Pull\n\
             Ack Policy:   {}\n\
             Filter:       {}\n\
             Max Deliver:  {}\n\
             Max Ack Pend: {}\n\n\
             Pending:      {}\n\
             Ack Pending:  {}\n\
             Redelivered:  {}\n\
             Waiting:      {}\n\
             Delivered:    #{}\n\
             Ack Floor:    #{}\n",
            name,
            c.config.ack_policy.label(),
            filter,
            c.config.max_deliver,
            c.config.max_ack_pending,
            format_number(c.num_pending),
            c.num_ack_pending,
            c.num_redelivered,
            c.num_waiting,
            c.delivered.consumer,
            c.ack_floor.consumer,
        );

        if !self.preview_messages.is_empty() {
            b.push_str("\nRecent Messages:\n");
            for msg in &self.preview_messages {
                let ts = msg.time.format("%H:%M:%S");
                b.push_str(&format!(
                    "\n  {} seq={}  {}  {}\n",
                    msg.subject,
                    msg.sequence,
                    ts,
                    format_bytes(msg.data.len() as u64)
                ));
                let mut payload = format_json_pretty(&String::from_utf8_lossy(&msg.data));
                if payload.len() > 500 {
                    payload.truncate(500);
                    payload.push_str("...");
                }
                b.push_str(&format!("    {payload}\n"));
            }
        }

        self.preview.set_text(b);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<ConsumerListEvent> {
        match (event.code, event.modifiers) {
            (KeyCode::Enter, _) => {
                return self
                    .selected_consumer()
                    .map(|c| ConsumerListEvent::ConsumerDetail {
                        stream: self.stream_name.clone(),
                        consumer: c.display_name().to_string(),
                    });
            }
            (KeyCode::Char('c'), KeyModifiers::NONE) => {
                return Some(ConsumerListEvent::CreateConsumer(self.stream_name.clone()));
            }
            (KeyCode::Char('e'), KeyModifiers::NONE) => {
                return self.selected_consumer().cloned().map(|info| {
                    ConsumerListEvent::EditConsumer {
                        stream: self.stream_name.clone(),
                        info,
                    }
                });
            }
            (KeyCode::Char('d'), KeyModifiers::NONE) => {
                return self
                    .selected_consumer()
                    .map(|c| ConsumerListEvent::DeleteConsumer {
                        stream: self.stream_name.clone(),
                        consumer: c.display_name().to_string(),
                    });
            }
            (KeyCode::Char(' '), KeyModifiers::NONE) => {
                if let Some(name) = self
                    .selected_consumer()
                    .map(|c| c.display_name().to_string())
                {
                    if !self.selected_keys.remove(&name) {
                        self.selected_keys.insert(name);
                    }
                }
                return None;
            }
            (KeyCode::Char('D'), _) => {
                if self.selected_keys.is_empty() {
                    return Some(ConsumerListEvent::ToastInfo(
                        "No consumers selected (use Space to select)".to_string(),
                    ));
                }
                let mut keys: Vec<String> = self.selected_keys.iter().cloned().collect();
                keys.sort();
                return Some(ConsumerListEvent::BulkDeleteConsumers {
                    stream: self.stream_name.clone(),
                    consumers: keys,
                });
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(c) = self.selected_consumer() {
                    return match marshal_display_json(&c.config, "  ") {
                        Ok(bytes) => {
                            let _ = clipboard::copy(&String::from_utf8_lossy(&bytes));
                            Some(ConsumerListEvent::ToastSuccess(format!(
                                "Copied consumer config: {}",
                                c.display_name()
                            )))
                        }
                        Err(e) => Some(ConsumerListEvent::ToastError(e.to_string())),
                    };
                }
                return None;
            }
            (KeyCode::Char('p'), KeyModifiers::NONE) => {
                self.layout.toggle_detail();
                return None;
            }
            (KeyCode::Char('r'), KeyModifiers::NONE) => {
                return Some(ConsumerListEvent::Refresh);
            }
            _ => {}
        }

        if self.nav.handle_key(event) {
            self.update_preview();
        }
        None
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let (master_area, detail_area) = self.layout.split_areas(area);

        let header = Row::new(vec![
            Cell::from("NAME"),
            Cell::from("TYPE"),
            Cell::from("PENDING"),
            Cell::from("ACK_PEND"),
            Cell::from("REDELIVERED"),
            Cell::from("WAITING"),
        ])
        .style(
            Style::default()
                .fg(theme.colors.table_header)
                .add_modifier(Modifier::BOLD),
        );

        let rows: Vec<Row> = self
            .consumers
            .iter()
            .enumerate()
            .map(|(idx, c)| {
                let name = c.display_name();
                let checked = if self.selected_keys.contains(name) {
                    "[x] "
                } else {
                    ""
                };
                let pend_color = if c.num_pending > 1000 {
                    theme.colors.warning
                } else {
                    theme.colors.fg
                };
                let ack_color = if c.num_ack_pending > 0
                    && c.config.max_ack_pending > 0
                    && ((c.num_ack_pending as f64) / (c.config.max_ack_pending as f64)) > 0.8
                {
                    theme.colors.error
                } else {
                    theme.colors.fg
                };
                let redeliv_color = if c.num_redelivered > 0 {
                    theme.colors.warning
                } else {
                    theme.colors.fg
                };
                let style = if idx == self.nav.selected {
                    Style::default()
                        .bg(theme.colors.highlight)
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.colors.fg)
                };
                Row::new(vec![
                    Cell::from(format!("{checked}{name}")),
                    Cell::from("Pull").style(Style::default().fg(theme.colors.fg_dim)),
                    Cell::from(format_number(c.num_pending)).style(Style::default().fg(pend_color)),
                    Cell::from(format!("{}", c.num_ack_pending))
                        .style(Style::default().fg(ack_color)),
                    Cell::from(format!("{}", c.num_redelivered))
                        .style(Style::default().fg(redeliv_color)),
                    Cell::from(format!("{}", c.num_waiting))
                        .style(Style::default().fg(theme.colors.fg_dim)),
                ])
                .style(style)
            })
            .collect();

        let block = Block::default()
            .title(format!(" Consumers: {} ", self.stream_name))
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
                Constraint::Min(18),
                Constraint::Length(7),
                Constraint::Length(10),
                Constraint::Length(10),
                Constraint::Length(13),
                Constraint::Length(9),
            ],
        )
        .header(header)
        .block(block);
        frame.render_widget(table, master_area);

        if let Some(d_area) = detail_area {
            self.preview.render(frame, d_area, Some("Preview"), theme);
        }
    }
}
