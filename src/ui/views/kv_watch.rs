//! Key-Value Live Watch view (`KVWatch` in `kv_watch.go`).

use crossterm::event::{KeyCode, KeyEvent};
use galaxy_tui_core::{KeyHint, ParsedTheme, TableNavState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Cell, Row, Table};

use crate::command::CommandContext;
use crate::eval::{format_bytes, format_preview_payload};
use crate::nats::KVWatchEvent;
use crate::ui::preview::{
    MasterDetailLayout, ScrollTextView, escape_dynamic_text, handle_master_detail_preview,
};

const MAX_WATCH_ENTRIES: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KvWatchViewEvent {
    SelectionChanged(KVWatchEvent),
    YankRevision(KVWatchEvent),
}

/// Real-time key change stream for a Key-Value bucket (`KVWatch` in `kv_watch.go`).
#[derive(Debug, Clone)]
pub struct KvWatchView {
    pub bucket: String,
    pub entries: Vec<KVWatchEvent>,
    pub nav: TableNavState,
    pub layout: MasterDetailLayout,
    pub preview: ScrollTextView,
}

impl KvWatchView {
    pub fn new(bucket: impl Into<String>) -> Self {
        Self {
            bucket: bucket.into(),
            entries: Vec::new(),
            nav: TableNavState::new(0),
            layout: MasterDetailLayout::new(50),
            preview: ScrollTextView::new(),
        }
    }

    pub fn name(&self) -> String {
        format!("Watch: {}", self.bucket)
    }

    pub fn command_context(&self) -> CommandContext {
        CommandContext {
            bucket: self.bucket.clone(),
            ..CommandContext::default()
        }
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("y", "Yank value"),
            KeyHint::new("c", "Clear"),
            KeyHint::new("p", "Preview"),
            KeyHint::new("Esc", "Back"),
        ]
    }

    pub fn push_event(&mut self, evt: KVWatchEvent) {
        self.entries.push(evt);
        if self.entries.len() > MAX_WATCH_ENTRIES {
            let drop_count = self.entries.len() - MAX_WATCH_ENTRIES;
            self.entries.drain(0..drop_count);
        }
        self.nav.set_len(self.entries.len());
    }

    /// Returns the selected event (display order is newest-first).
    pub fn selected_event(&self) -> Option<&KVWatchEvent> {
        if self.entries.is_empty() || self.nav.selected >= self.entries.len() {
            return None;
        }
        let actual_idx = self.entries.len() - 1 - self.nav.selected;
        self.entries.get(actual_idx)
    }

    pub fn render_event_preview(&mut self, evt: &KVWatchEvent, value_bytes: Option<&[u8]>) {
        let mut b = format!(
            "Key:       {}\n\
             Operation: {}\n\
             Revision:  {}\n\
             Time:      {}\n\
             Size:      {}\n",
            evt.key,
            evt.operation,
            evt.revision,
            evt.timestamp.format("%Y-%m-%d %H:%M:%S%.3f"),
            format_bytes(evt.value_size as u64),
        );
        if evt.operation != "PUT" {
            b.push_str(&format!("\n({} — no value)", evt.operation));
        } else if let Some(val) = value_bytes {
            b.push_str("\nValue:\n");
            let formatted = format_preview_payload(val);
            b.push_str(&escape_dynamic_text(&formatted));
        }
        self.preview.set_text(b);
        self.preview.scroll_to(0, 0);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<KvWatchViewEvent> {
        if handle_master_detail_preview(&mut self.layout, &mut self.preview, event) {
            return None;
        }
        match event.code {
            KeyCode::Char('y') => {
                return self
                    .selected_event()
                    .cloned()
                    .map(KvWatchViewEvent::YankRevision);
            }
            KeyCode::Char('c') => {
                self.entries.clear();
                self.nav.set_len(0);
                self.preview.set_text("");
                return None;
            }
            KeyCode::Char('p') => {
                self.layout.toggle_detail();
                return None;
            }
            _ => {}
        }
        if self.nav.handle_key(event) {
            return self
                .selected_event()
                .cloned()
                .map(KvWatchViewEvent::SelectionChanged);
        }
        None
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let (master_area, detail_area) = self.layout.split_areas(area);

        let header = Row::new(vec![
            Cell::from("TIME"),
            Cell::from("KEY"),
            Cell::from("OP"),
            Cell::from("REV"),
            Cell::from("SIZE"),
        ])
        .style(
            Style::default()
                .fg(theme.colors.table_header)
                .add_modifier(Modifier::BOLD),
        );

        let rows: Vec<Row> = self
            .entries
            .iter()
            .rev()
            .enumerate()
            .map(|(display_idx, evt)| {
                let style = if display_idx == self.nav.selected {
                    Style::default()
                        .bg(theme.colors.highlight)
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.colors.fg)
                };
                Row::new(vec![
                    Cell::from(evt.timestamp.format("%H:%M:%S%.3f").to_string()),
                    Cell::from(evt.key.clone()),
                    Cell::from(evt.operation.clone()),
                    Cell::from(format!("{}", evt.revision)),
                    Cell::from(format_bytes(evt.value_size as u64)),
                ])
                .style(style)
            })
            .collect();

        let block = Block::default()
            .title(format!(
                " Watch: {} ({} events) ",
                self.bucket,
                self.entries.len()
            ))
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
                Constraint::Length(8),
                Constraint::Length(8),
                Constraint::Length(10),
            ],
        )
        .header(header)
        .block(block);
        frame.render_widget(table, master_area);

        if let Some(d_area) = detail_area {
            self.preview.render(frame, d_area, Some("Value"), theme);
        }
    }
}
