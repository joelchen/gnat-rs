//! Key-Value Store Buckets list view (`KVList` in `kv_list.go`).

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use galaxy_tui_core::{KeyHint, ParsedTheme, TableNavState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Cell, Row, Table};
use serde_json::json;

use crate::clipboard;
use crate::command::CommandContext;
use crate::eval::{format_bytes, format_number, marshal_display_json};
use crate::nats::KeyValueStoreStatus;
use crate::ui::preview::{MasterDetailLayout, ScrollTextView};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KvListEvent {
    KvDetail(String),
    KvWatch(String),
    CreateKvBucket,
    DeleteKvBucket(String),
    BulkDeleteKvBuckets(Vec<String>),
    Refresh,
    ToastSuccess(String),
    ToastInfo(String),
    ToastError(String),
}

/// Master-detail table of all Key-Value Store buckets (`KVList` in `kv_list.go`).
#[derive(Debug, Clone)]
pub struct KvListView {
    pub stores: Vec<KeyValueStoreStatus>,
    pub selected_keys: HashSet<String>,
    pub nav: TableNavState,
    pub layout: MasterDetailLayout,
    pub preview: ScrollTextView,
}

impl Default for KvListView {
    fn default() -> Self {
        Self::new()
    }
}

impl KvListView {
    pub fn new() -> Self {
        Self {
            stores: Vec::new(),
            selected_keys: HashSet::new(),
            nav: TableNavState::new(0),
            layout: MasterDetailLayout::new(60),
            preview: ScrollTextView::new(),
        }
    }

    pub fn name(&self) -> &'static str {
        "KV Stores"
    }

    pub fn command_context(&self) -> CommandContext {
        let mut ctx = CommandContext::default();
        if let Some(s) = self.selected_store() {
            ctx.bucket = s.bucket.clone();
        }
        ctx
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("Enter", "Browse Keys"),
            KeyHint::new("c", "Create"),
            KeyHint::new("d", "Delete"),
            KeyHint::new("y", "Yank"),
            KeyHint::new("w", "Watch"),
            KeyHint::new("Space", "Select"),
            KeyHint::new("D", "Bulk Delete"),
            KeyHint::new("p", "Preview"),
            KeyHint::new("r", "Refresh"),
        ]
    }

    pub fn set_stores(&mut self, data: Vec<KeyValueStoreStatus>) {
        self.stores = data;
        self.nav.set_len(self.stores.len());
        self.update_preview();
    }

    pub fn selected_store(&self) -> Option<&KeyValueStoreStatus> {
        self.stores.get(self.nav.selected)
    }

    pub fn update_preview(&mut self) {
        let Some(s) = self.selected_store() else {
            self.preview.set_text("");
            return;
        };
        let ttl = if s.ttl.is_zero() {
            "none".to_string()
        } else {
            format!("{}s", s.ttl.as_secs())
        };
        let text = format!(
            "Bucket:      {}\n\
             History:     {}\n\
             TTL:         {}\n\
             Compressed:  {}\n\n\
             Keys:        {}\n\
             Bytes:       {}",
            s.bucket,
            s.history,
            ttl,
            s.compressed,
            format_number(s.key_count),
            format_bytes(s.bytes),
        );
        self.preview.set_text(text);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<KvListEvent> {
        match (event.code, event.modifiers) {
            (KeyCode::Enter, _) => {
                return self
                    .selected_store()
                    .map(|s| KvListEvent::KvDetail(s.bucket.clone()));
            }
            (KeyCode::Char('c'), KeyModifiers::NONE) => {
                return Some(KvListEvent::CreateKvBucket);
            }
            (KeyCode::Char('d'), KeyModifiers::NONE) => {
                return self
                    .selected_store()
                    .map(|s| KvListEvent::DeleteKvBucket(s.bucket.clone()));
            }
            (KeyCode::Char('w'), KeyModifiers::NONE) => {
                return self
                    .selected_store()
                    .map(|s| KvListEvent::KvWatch(s.bucket.clone()));
            }
            (KeyCode::Char(' '), KeyModifiers::NONE) => {
                if let Some(bucket) = self.selected_store().map(|s| s.bucket.clone()) {
                    if !self.selected_keys.remove(&bucket) {
                        self.selected_keys.insert(bucket);
                    }
                }
                return None;
            }
            (KeyCode::Char('D'), _) => {
                if self.selected_keys.is_empty() {
                    return Some(KvListEvent::ToastInfo(
                        "No KV buckets selected (use Space to select)".to_string(),
                    ));
                }
                let mut keys: Vec<String> = self.selected_keys.iter().cloned().collect();
                keys.sort();
                return Some(KvListEvent::BulkDeleteKvBuckets(keys));
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(s) = self.selected_store() {
                    let info = json!({
                        "bucket": s.bucket,
                        "keys": s.key_count,
                        "bytes": s.bytes,
                        "history": s.history,
                        "ttl": format!("{}s", s.ttl.as_secs()),
                        "compressed": s.compressed,
                    });
                    return match marshal_display_json(&info, "  ") {
                        Ok(bytes) => {
                            let _ = clipboard::copy(&String::from_utf8_lossy(&bytes));
                            Some(KvListEvent::ToastSuccess(format!(
                                "Copied KV status: {}",
                                s.bucket
                            )))
                        }
                        Err(e) => Some(KvListEvent::ToastError(e.to_string())),
                    };
                }
                return None;
            }
            (KeyCode::Char('p'), KeyModifiers::NONE) => {
                self.layout.toggle_detail();
                return None;
            }
            (KeyCode::Char('r'), KeyModifiers::NONE) => {
                return Some(KvListEvent::Refresh);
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
            Cell::from("BUCKET"),
            Cell::from("KEYS"),
            Cell::from("BYTES"),
            Cell::from("HISTORY"),
            Cell::from("TTL"),
            Cell::from("COMPRESSED"),
        ])
        .style(
            Style::default()
                .fg(theme.colors.table_header)
                .add_modifier(Modifier::BOLD),
        );

        let rows: Vec<Row> = self
            .stores
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                let checked = if self.selected_keys.contains(&s.bucket) {
                    "[x] "
                } else {
                    ""
                };
                let ttl = if s.ttl.is_zero() {
                    "-".to_string()
                } else {
                    format!("{}s", s.ttl.as_secs())
                };
                let compressed = if s.compressed { "Yes" } else { "No" };
                let style = if idx == self.nav.selected {
                    Style::default()
                        .bg(theme.colors.highlight)
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.colors.fg)
                };
                Row::new(vec![
                    Cell::from(format!("{checked}{}", s.bucket)),
                    Cell::from(format_number(s.key_count)),
                    Cell::from(format_bytes(s.bytes)),
                    Cell::from(format!("{}", s.history)),
                    Cell::from(ttl),
                    Cell::from(compressed),
                ])
                .style(style)
            })
            .collect();

        let block = Block::default()
            .title(" KV Stores ")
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
                Constraint::Length(10),
                Constraint::Length(10),
                Constraint::Length(12),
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
