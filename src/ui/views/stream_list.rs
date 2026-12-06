//! JetStream Streams List view (`StreamList` in `stream_list.go`).

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use galaxy_tui_core::{KeyHint, ParsedTheme, TableNavState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Cell, Row, Table};

use crate::clipboard;
use crate::command::CommandContext;
use crate::eval::{format_bytes, format_number, marshal_display_json, mini_sparkline};
use crate::nats::StreamInfo;
use crate::ui::preview::{MasterDetailLayout, ScrollTextView};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamListEvent {
    WatchStream(String),
    StreamDetail(String),
    Consumers(String),
    BrowseMessages(String),
    CreateStream,
    EditStream(StreamInfo),
    DeleteStream(String),
    BulkDeleteStreams(Vec<String>),
    BulkPurgeStreams(Vec<String>),
    ActivateFilter,
    Refresh,
    ToastSuccess(String),
    ToastInfo(String),
    ToastError(String),
}

/// Master-detail table of all JetStream streams (`StreamList` in `stream_list.go`).
#[derive(Debug, Clone)]
pub struct StreamListView {
    pub streams: Vec<StreamInfo>,
    pub filtered: Vec<StreamInfo>,
    pub filter: String,
    pub selected_keys: HashSet<String>,
    pub nav: TableNavState,
    pub layout: MasterDetailLayout,
    pub preview: ScrollTextView,
    pub msg_rate_history: HashMap<String, Vec<f64>>,
    pub byte_rate_history: HashMap<String, Vec<f64>>,
}

impl Default for StreamListView {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamListView {
    pub fn new() -> Self {
        Self {
            streams: Vec::new(),
            filtered: Vec::new(),
            filter: String::new(),
            selected_keys: HashSet::new(),
            nav: TableNavState::new(0),
            layout: MasterDetailLayout::new(60),
            preview: ScrollTextView::new(),
            msg_rate_history: HashMap::new(),
            byte_rate_history: HashMap::new(),
        }
    }

    pub fn name(&self) -> &'static str {
        "Streams"
    }

    pub fn command_context(&self) -> CommandContext {
        let mut ctx = CommandContext::default();
        if let Some(s) = self.selected_stream() {
            ctx.stream = s.config.name.clone();
        }
        ctx
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("Enter", "Watch"),
            KeyHint::new("v", "Detail"),
            KeyHint::new("n", "Consumers"),
            KeyHint::new("/", "Filter"),
            KeyHint::new("b", "Browse"),
            KeyHint::new("c", "Create"),
            KeyHint::new("e", "Edit"),
            KeyHint::new("d", "Delete"),
            KeyHint::new("Space", "Select"),
            KeyHint::new("D", "Bulk Delete"),
            KeyHint::new("X", "Bulk Purge"),
            KeyHint::new("y", "Yank"),
            KeyHint::new("p", "Preview"),
            KeyHint::new("r", "Refresh"),
        ]
    }

    pub fn set_streams(&mut self, data: Vec<StreamInfo>) {
        self.streams = data;
        self.apply_filter();
        self.update_preview();
    }

    pub fn set_filter(&mut self, query: &str) {
        self.filter = query.to_string();
        self.apply_filter();
        self.update_preview();
    }

    fn apply_filter(&mut self) {
        let q = self.filter.trim().to_lowercase();
        if q.is_empty() {
            self.filtered = self.streams.clone();
        } else {
            self.filtered = self
                .streams
                .iter()
                .filter(|s| s.config.name.to_lowercase().contains(&q))
                .cloned()
                .collect();
        }
        self.nav.set_len(self.filtered.len());
    }

    pub fn selected_stream(&self) -> Option<&StreamInfo> {
        self.filtered.get(self.nav.selected)
    }

    pub fn update_preview(&mut self) {
        let Some(s) = self.selected_stream().cloned() else {
            self.preview.set_text("");
            return;
        };

        let mut b = String::new();
        b.push_str(&format!("Name:        {}\n", s.config.name));
        if !s.config.description.is_empty() {
            b.push_str(&format!("Description: {}\n", s.config.description));
        }
        b.push_str(&format!("Subjects:    {}\n", s.config.subjects.join(", ")));
        b.push_str(&format!(
            "Created:     {}\n",
            s.created.format("%Y-%m-%d %H:%M:%S")
        ));

        b.push_str("\n── Config ──\n");
        b.push_str(&format!("Retention:   {}\n", s.config.retention.label()));
        b.push_str(&format!("Storage:     {}\n", s.config.storage.label()));
        b.push_str(&format!("Replicas:    {}\n", s.config.replicas));
        b.push_str(&format!("Discard:     {}\n", s.config.discard.label()));
        if s.config.max_msgs > 0 {
            b.push_str(&format!(
                "Max Msgs:    {}\n",
                format_number(s.config.max_msgs as u64)
            ));
        } else {
            b.push_str("Max Msgs:    unlimited\n");
        }
        if s.config.max_bytes > 0 {
            b.push_str(&format!(
                "Max Bytes:   {}\n",
                format_bytes(s.config.max_bytes as u64)
            ));
        } else {
            b.push_str("Max Bytes:   unlimited\n");
        }
        if !s.config.max_age.is_zero() {
            b.push_str(&format!("Max Age:     {}s\n", s.config.max_age.as_secs()));
        } else {
            b.push_str("Max Age:     unlimited\n");
        }

        b.push_str("\n── State ──\n");
        b.push_str(&format!("Messages:    {}\n", format_number(s.state.msgs)));
        b.push_str(&format!("Bytes:       {}\n", format_bytes(s.state.bytes)));
        b.push_str(&format!("Consumers:   {}\n", s.state.consumers));
        b.push_str(&format!("Subjects:    {}\n", s.state.num_subjects));
        b.push_str(&format!("First Seq:   {}\n", s.state.first_seq));
        b.push_str(&format!("Last Seq:    {}\n", s.state.last_seq));
        if let Some(last_time) = s.state.last_time {
            let ago = (Utc::now() - last_time).num_seconds().max(0);
            b.push_str(&format!("Last Active: {ago}s ago\n"));
        }
        if let Some(h) = self.msg_rate_history.get(&s.config.name)
            && h.len() > 1
        {
            b.push_str("\n── Rate History ──\n");
            b.push_str(&format!("Msgs/s:  {}\n", mini_sparkline(h, 30)));
        }

        if let Some(ref cl) = s.cluster {
            b.push_str("\n── Cluster ──\n");
            b.push_str(&format!("Name:        {}\n", cl.name));
            b.push_str(&format!("Leader:      {}\n", cl.leader));
            for r in &cl.replicas {
                let status = if r.offline {
                    "offline"
                } else if r.current {
                    "current"
                } else {
                    "lagging"
                };
                b.push_str(&format!("  {} {}\n", r.name, status));
            }
        }

        self.preview.set_text(b);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<StreamListEvent> {
        match (event.code, event.modifiers) {
            (KeyCode::Enter, _) => {
                return self
                    .selected_stream()
                    .map(|s| StreamListEvent::WatchStream(s.config.name.clone()));
            }
            (KeyCode::Char('v'), KeyModifiers::NONE) => {
                return self
                    .selected_stream()
                    .map(|s| StreamListEvent::StreamDetail(s.config.name.clone()));
            }
            (KeyCode::Char('n'), KeyModifiers::NONE) => {
                return self
                    .selected_stream()
                    .map(|s| StreamListEvent::Consumers(s.config.name.clone()));
            }
            (KeyCode::Char('b'), KeyModifiers::NONE) => {
                return self
                    .selected_stream()
                    .map(|s| StreamListEvent::BrowseMessages(s.config.name.clone()));
            }
            (KeyCode::Char('c'), KeyModifiers::NONE) => {
                return Some(StreamListEvent::CreateStream);
            }
            (KeyCode::Char('e'), KeyModifiers::NONE) => {
                return self
                    .selected_stream()
                    .cloned()
                    .map(StreamListEvent::EditStream);
            }
            (KeyCode::Char('d'), KeyModifiers::NONE) => {
                return self
                    .selected_stream()
                    .map(|s| StreamListEvent::DeleteStream(s.config.name.clone()));
            }
            (KeyCode::Char(' '), KeyModifiers::NONE) => {
                if let Some(name) = self.selected_stream().map(|s| s.config.name.clone()) {
                    if !self.selected_keys.remove(&name) {
                        self.selected_keys.insert(name);
                    }
                }
                return None;
            }
            (KeyCode::Char('D'), _) => {
                if self.selected_keys.is_empty() {
                    return Some(StreamListEvent::ToastInfo(
                        "No streams selected (use Space to select)".to_string(),
                    ));
                }
                let mut keys: Vec<String> = self.selected_keys.iter().cloned().collect();
                keys.sort();
                return Some(StreamListEvent::BulkDeleteStreams(keys));
            }
            (KeyCode::Char('X'), _) => {
                if self.selected_keys.is_empty() {
                    return Some(StreamListEvent::ToastInfo(
                        "No streams selected (use Space to select)".to_string(),
                    ));
                }
                let mut keys: Vec<String> = self.selected_keys.iter().cloned().collect();
                keys.sort();
                return Some(StreamListEvent::BulkPurgeStreams(keys));
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(s) = self.selected_stream() {
                    return match marshal_display_json(&s.config, "  ") {
                        Ok(bytes) => {
                            let text = String::from_utf8_lossy(&bytes);
                            let _ = clipboard::copy(&text);
                            Some(StreamListEvent::ToastSuccess(format!(
                                "Copied stream config: {}",
                                s.config.name
                            )))
                        }
                        Err(e) => Some(StreamListEvent::ToastError(e.to_string())),
                    };
                }
                return None;
            }
            (KeyCode::Char('p'), KeyModifiers::NONE) => {
                self.layout.toggle_detail();
                return None;
            }
            (KeyCode::Char('r'), KeyModifiers::NONE) => {
                return Some(StreamListEvent::Refresh);
            }
            (KeyCode::Char('/'), KeyModifiers::NONE) => {
                return Some(StreamListEvent::ActivateFilter);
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
            Cell::from("MSGS"),
            Cell::from("BYTES"),
            Cell::from("CONSUMERS"),
            Cell::from("STORAGE"),
            Cell::from("REPLICAS"),
        ])
        .style(
            Style::default()
                .fg(theme.colors.table_header)
                .add_modifier(Modifier::BOLD),
        );

        let rows: Vec<Row> = self
            .filtered
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                let checked = if self.selected_keys.contains(&s.config.name) {
                    "[x] "
                } else {
                    ""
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
                    Cell::from(format!("{checked}{}", s.config.name)),
                    Cell::from(format_number(s.state.msgs)),
                    Cell::from(format_bytes(s.state.bytes)),
                    Cell::from(format!("{}", s.state.consumers)),
                    Cell::from(s.config.storage.label()),
                    Cell::from(format!("{}", s.config.replicas)),
                ])
                .style(style)
            })
            .collect();

        let title = if self.filter.is_empty() {
            format!(" Streams ({}) ", self.filtered.len())
        } else {
            format!(
                " Streams ({}) [filter: {}] ",
                self.filtered.len(),
                self.filter
            )
        };
        let block = Block::default()
            .title(title)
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
                Constraint::Min(16),
                Constraint::Length(10),
                Constraint::Length(12),
                Constraint::Length(11),
                Constraint::Length(10),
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
