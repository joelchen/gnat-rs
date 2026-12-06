//! Cross-stream aggregated Consumer Lag dashboard (`ConsumerLag` in `consumer_lag.go`).

use crossterm::event::{KeyCode, KeyEvent};
use galaxy_tui_core::{KeyHint, ParsedTheme, TableNavState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Cell, Row, Table};

use crate::eval::{format_number, mini_sparkline};
use crate::nats::ConsumerInfo;
use crate::ui::preview::{MasterDetailLayout, ScrollTextView};

#[derive(Debug, Clone)]
pub struct ConsumerLagEntry {
    pub stream_name: String,
    pub consumer_name: String,
    pub num_pending: u64,
    pub num_ack_pending: usize,
    pub total_lag: u64,
    pub lag_history: Vec<f64>,
    pub proc_rate: f64,
    pub redelivered: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsumerLagEvent {
    ConsumerDetail { stream: String, consumer: String },
    StreamDetail(String),
    ActivateFilter,
    Refresh,
}

/// Aggregated consumer lag view sorted by `total_lag` descending (`ConsumerLag` in `consumer_lag.go`).
#[derive(Debug, Clone)]
pub struct ConsumerLagView {
    pub entries: Vec<ConsumerLagEntry>,
    pub filtered: Vec<ConsumerLagEntry>,
    pub filter: String,
    pub nav: TableNavState,
    pub layout: MasterDetailLayout,
    pub preview: ScrollTextView,
}

impl Default for ConsumerLagView {
    fn default() -> Self {
        Self::new()
    }
}

impl ConsumerLagView {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            filtered: Vec::new(),
            filter: String::new(),
            nav: TableNavState::new(0),
            layout: MasterDetailLayout::new(60),
            preview: ScrollTextView::new(),
        }
    }

    pub fn name(&self) -> &'static str {
        "Consumer Lag"
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("Enter", "Consumer detail"),
            KeyHint::new("v", "Stream detail"),
            KeyHint::new("/", "Filter"),
            KeyHint::new("p", "Toggle preview"),
            KeyHint::new("r", "Refresh"),
            KeyHint::new("Esc", "Back"),
        ]
    }

    pub fn set_from_consumers(&mut self, all_consumers: Vec<ConsumerInfo>) {
        let mut entries: Vec<ConsumerLagEntry> = all_consumers
            .into_iter()
            .map(|c| {
                let total_lag = c.num_pending + (c.num_ack_pending as u64);
                ConsumerLagEntry {
                    stream_name: c.stream_name.clone(),
                    consumer_name: c.display_name().to_string(),
                    num_pending: c.num_pending,
                    num_ack_pending: c.num_ack_pending,
                    total_lag,
                    lag_history: vec![total_lag as f64, total_lag as f64],
                    proc_rate: 0.0,
                    redelivered: c.num_redelivered,
                }
            })
            .collect();

        entries.sort_by(|a, b| b.total_lag.cmp(&a.total_lag));
        self.entries = entries;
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
            self.filtered = self.entries.clone();
        } else {
            self.filtered = self
                .entries
                .iter()
                .filter(|e| {
                    e.stream_name.to_lowercase().contains(&q)
                        || e.consumer_name.to_lowercase().contains(&q)
                })
                .cloned()
                .collect();
        }
        self.nav.set_len(self.filtered.len());
    }

    pub fn selected_entry(&self) -> Option<&ConsumerLagEntry> {
        self.filtered.get(self.nav.selected)
    }

    pub fn update_preview(&mut self) {
        let Some(entry) = self.selected_entry() else {
            self.preview.set_text("");
            return;
        };
        let mut b = format!(
            "Stream:      {}\n\
             Consumer:    {}\n\n\
             Total Lag:   {}\n\
             Pending:     {}\n\
             Ack Pending: {}\n\
             Redelivered: {}\n\
             Proc Rate:   {:.1} msg/s\n",
            entry.stream_name,
            entry.consumer_name,
            format_number(entry.total_lag),
            format_number(entry.num_pending),
            entry.num_ack_pending,
            entry.redelivered,
            entry.proc_rate,
        );
        if entry.lag_history.len() > 1 {
            b.push_str(&format!(
                "\nLag History:\n{}\n",
                mini_sparkline(&entry.lag_history, 30)
            ));
        }
        self.preview.set_text(b);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<ConsumerLagEvent> {
        match event.code {
            KeyCode::Enter => {
                return self
                    .selected_entry()
                    .map(|e| ConsumerLagEvent::ConsumerDetail {
                        stream: e.stream_name.clone(),
                        consumer: e.consumer_name.clone(),
                    });
            }
            KeyCode::Char('v') => {
                return self
                    .selected_entry()
                    .map(|e| ConsumerLagEvent::StreamDetail(e.stream_name.clone()));
            }
            KeyCode::Char('p') => {
                self.layout.toggle_detail();
                return None;
            }
            KeyCode::Char('r') => {
                return Some(ConsumerLagEvent::Refresh);
            }
            KeyCode::Char('/') => {
                return Some(ConsumerLagEvent::ActivateFilter);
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
            Cell::from("STREAM"),
            Cell::from("CONSUMER"),
            Cell::from("LAG"),
            Cell::from("ACK_PEND"),
            Cell::from("RATE"),
            Cell::from("REDELIV"),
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
            .map(|(idx, e)| {
                let style = if idx == self.nav.selected {
                    Style::default()
                        .bg(theme.colors.highlight)
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.colors.fg)
                };
                Row::new(vec![
                    Cell::from(e.stream_name.clone()),
                    Cell::from(e.consumer_name.clone()),
                    Cell::from(format_number(e.total_lag)),
                    Cell::from(format!("{}", e.num_ack_pending)),
                    Cell::from(format!("{:.1}/s", e.proc_rate)),
                    Cell::from(format!("{}", e.redelivered)),
                ])
                .style(style)
            })
            .collect();

        let block = Block::default()
            .title(format!(" Consumer Lag ({}) ", self.filtered.len()))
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
                Constraint::Length(15),
                Constraint::Min(18),
                Constraint::Length(10),
                Constraint::Length(10),
                Constraint::Length(10),
                Constraint::Length(9),
            ],
        )
        .header(header)
        .block(block);
        frame.render_widget(table, master_area);

        if let Some(d_area) = detail_area {
            self.preview.render(frame, d_area, Some("Details"), theme);
        }
    }
}
