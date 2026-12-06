//! Key-Value Bucket key browser (`KVDetail` in `kv_detail.go`) and revision history/diff modals.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use galaxy_tui_core::{KeyHint, ParsedTheme, TableNavState, centered_fixed_rect};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Cell, Clear, Row, Table};

use crate::clipboard;
use crate::command::CommandContext;
use crate::eval::{format_bytes, format_json_pretty, format_preview_payload};
use crate::nats::KVEntry;
use crate::ui::preview::{
    MasterDetailLayout, ScrollTextView, ScrollableDiffViewer, escape_dynamic_text,
    handle_master_detail_preview,
};

/// Orders KV keys alphabetically when `alpha` is `true`, or preserves source order when `false`,
/// without mutating the input slice (ported from `orderKVKeys` in `kv_detail.go`).
pub fn order_kv_keys(keys: &[String], alpha: bool) -> Vec<String> {
    let mut ordered = keys.to_vec();
    if alpha {
        ordered.sort();
    }
    ordered
}

/// Modal showing revision history for a KV key (`showHistory` in `kv_detail.go`).
#[derive(Debug, Clone)]
pub struct KvHistoryModal {
    pub key: String,
    pub entries: Vec<KVEntry>,
    pub nav: TableNavState,
}

impl KvHistoryModal {
    pub fn new(key: impl Into<String>, entries: Vec<KVEntry>) -> Self {
        let len = entries.len();
        Self {
            key: key.into(),
            entries,
            nav: TableNavState::new(len),
        }
    }

    /// Handles keyboard input. Returns:
    /// - `Some(Ok(Some(diff)))` to open diff modal
    /// - `Some(Ok(None))` when no previous revision exists
    /// - `Some(Err(()))` on `Esc` close
    /// - `None` if navigating
    pub fn handle_key(
        &mut self,
        event: KeyEvent,
    ) -> Option<Result<Option<ScrollableDiffViewer>, ()>> {
        match event.code {
            KeyCode::Esc => Some(Err(())),
            KeyCode::Enter => {
                let idx = self.nav.selected;
                if idx + 1 >= self.entries.len() {
                    return Some(Ok(None));
                }
                let new_entry = &self.entries[idx];
                let old_entry = &self.entries[idx + 1];
                let old_val = format_json_pretty(&String::from_utf8_lossy(&old_entry.value));
                let new_val = format_json_pretty(&String::from_utf8_lossy(&new_entry.value));
                let title = format!("Diff: Rev {} → {}", old_entry.revision, new_entry.revision);
                Some(Ok(Some(ScrollableDiffViewer::from_texts(
                    title, &old_val, &new_val,
                ))))
            }
            _ => {
                self.nav.handle_key(event);
                None
            }
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let modal_area = centered_fixed_rect(60, 16, area);
        frame.render_widget(Clear, modal_area);

        let header = Row::new(vec![
            Cell::from("REV"),
            Cell::from("OP"),
            Cell::from("TIME"),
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
                    Cell::from(format!("{}", e.revision)),
                    Cell::from(e.operation.short_str()),
                    Cell::from(e.created.format("%H:%M:%S").to_string()),
                    Cell::from(format_bytes(e.value.len() as u64)),
                ])
                .style(style)
            })
            .collect();

        let block = Block::default()
            .title(format!(
                " History: {} ({} revisions) [<Enter> Diff, <Esc> Close] ",
                self.key,
                self.entries.len()
            ))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.accent))
            .style(Style::default().bg(theme.colors.bg_light));

        let table = Table::new(
            rows,
            [
                Constraint::Length(10),
                Constraint::Length(10),
                Constraint::Length(14),
                Constraint::Min(12),
            ],
        )
        .header(header)
        .block(block);

        frame.render_widget(table, modal_area);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KvDetailEvent {
    SelectionChanged(String),
    ShowHistory(String),
    CreateKey(String),
    EditKey {
        bucket: String,
        key: String,
        current_value: String,
    },
    DeleteKey {
        bucket: String,
        key: String,
    },
    WatchBucket(String),
    Refresh,
    ToastSuccess(String),
    ToastError(String),
}

/// Key browser for a Key-Value bucket (`KVDetail` in `kv_detail.go`).
#[derive(Debug, Clone)]
pub struct KvDetailView {
    pub bucket: String,
    pub raw_keys: Vec<String>,
    pub displayed_keys: Vec<String>,
    pub alpha: bool,
    pub current_entry: Option<KVEntry>,
    pub nav: TableNavState,
    pub layout: MasterDetailLayout,
    pub value_view: ScrollTextView,
}

impl KvDetailView {
    pub fn new(bucket: impl Into<String>) -> Self {
        Self {
            bucket: bucket.into(),
            raw_keys: Vec::new(),
            displayed_keys: Vec::new(),
            alpha: true,
            current_entry: None,
            nav: TableNavState::new(0),
            layout: MasterDetailLayout::new(40),
            value_view: ScrollTextView::new(),
        }
    }

    pub fn name(&self) -> &str {
        &self.bucket
    }

    pub fn command_context(&self) -> CommandContext {
        let mut ctx = CommandContext {
            bucket: self.bucket.clone(),
            ..CommandContext::default()
        };
        if let Some(k) = self.selected_key() {
            ctx.key = k.to_string();
        }
        ctx
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("Enter", "View"),
            KeyHint::new("y", "Yank"),
            KeyHint::new("h", "History"),
            KeyHint::new("c", "Create key"),
            KeyHint::new("e", "Edit"),
            KeyHint::new("d", "Delete"),
            KeyHint::new("w", "Watch"),
            KeyHint::new("s", "Toggle sort"),
            KeyHint::new("p", "Preview"),
            KeyHint::new("r", "Refresh"),
        ]
    }

    pub fn set_keys(&mut self, keys: Vec<String>) {
        self.raw_keys = keys;
        self.apply_key_order();
    }

    pub fn apply_key_order(&mut self) {
        self.displayed_keys = order_kv_keys(&self.raw_keys, self.alpha);
        self.nav.set_len(self.displayed_keys.len());
    }

    pub fn selected_key(&self) -> Option<&str> {
        self.displayed_keys
            .get(self.nav.selected)
            .map(String::as_str)
    }

    /// Renders a [`KVEntry`] into `self.value_view` (ported from `renderValue` in `kv_detail.go`).
    pub fn render_value(&mut self, entry: &KVEntry) {
        self.current_entry = Some(entry.clone());
        let formatted_value = format_preview_payload(&entry.value);
        let text = format!(
            "Key:       {}\n\
             Revision:  {}\n\
             Created:   {}\n\
             Operation: {}\n\
             ───────────────────────\n\
             {}",
            entry.key,
            entry.revision,
            entry.created.to_rfc3339(),
            entry.operation.as_str(),
            escape_dynamic_text(&formatted_value),
        );
        self.value_view.set_text(text);
        self.value_view.scroll_to(0, 0);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<KvDetailEvent> {
        if handle_master_detail_preview(&mut self.layout, &mut self.value_view, event) {
            return None;
        }

        match (event.code, event.modifiers) {
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(ref entry) = self.current_entry {
                    let s = String::from_utf8_lossy(&entry.value);
                    let _ = clipboard::copy(&s);
                    return Some(KvDetailEvent::ToastSuccess(format!(
                        "Copied {}",
                        format_bytes(entry.value.len() as u64)
                    )));
                }
                return None;
            }
            (KeyCode::Char('h'), KeyModifiers::NONE) => {
                return self
                    .selected_key()
                    .map(|k| KvDetailEvent::ShowHistory(k.to_string()));
            }
            (KeyCode::Char('c'), KeyModifiers::NONE) => {
                return Some(KvDetailEvent::CreateKey(self.bucket.clone()));
            }
            (KeyCode::Char('e'), KeyModifiers::NONE) => {
                if let Some(key) = self.selected_key().map(ToString::to_string) {
                    let val = self
                        .current_entry
                        .as_ref()
                        .map(|e| String::from_utf8_lossy(&e.value).into_owned())
                        .unwrap_or_default();
                    return Some(KvDetailEvent::EditKey {
                        bucket: self.bucket.clone(),
                        key,
                        current_value: val,
                    });
                }
                return None;
            }
            (KeyCode::Char('d'), KeyModifiers::NONE) => {
                return self.selected_key().map(|k| KvDetailEvent::DeleteKey {
                    bucket: self.bucket.clone(),
                    key: k.to_string(),
                });
            }
            (KeyCode::Char('w'), KeyModifiers::NONE) => {
                return Some(KvDetailEvent::WatchBucket(self.bucket.clone()));
            }
            (KeyCode::Char('s'), KeyModifiers::NONE) => {
                self.alpha = !self.alpha;
                self.apply_key_order();
                return self
                    .selected_key()
                    .map(|k| KvDetailEvent::SelectionChanged(k.to_string()));
            }
            (KeyCode::Char('p'), KeyModifiers::NONE) => {
                self.layout.toggle_detail();
                return None;
            }
            (KeyCode::Char('r'), KeyModifiers::NONE) => {
                return Some(KvDetailEvent::Refresh);
            }
            _ => {}
        }

        if self.nav.handle_key(event) {
            return self
                .selected_key()
                .map(|k| KvDetailEvent::SelectionChanged(k.to_string()));
        }
        None
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let (master_area, detail_area) = self.layout.split_areas(area);

        let col_header = if self.alpha {
            "KEY (A-Z)"
        } else {
            "KEY (SOURCE)"
        };
        let header = Row::new(vec![Cell::from(col_header)]).style(
            Style::default()
                .fg(theme.colors.table_header)
                .add_modifier(Modifier::BOLD),
        );

        let rows: Vec<Row> = self
            .displayed_keys
            .iter()
            .enumerate()
            .map(|(idx, k)| {
                let style = if idx == self.nav.selected {
                    Style::default()
                        .bg(theme.colors.highlight)
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.colors.fg)
                };
                Row::new(vec![Cell::from(k.clone())]).style(style)
            })
            .collect();

        let master_title = if self.layout.is_master_focused() {
            format!(" ▶ Keys: {} ", self.bucket)
        } else {
            format!(" Keys: {} ", self.bucket)
        };
        let detail_title = if self.layout.is_master_focused() {
            "Value"
        } else {
            "▶ Value"
        };

        let border_color = if self.layout.is_master_focused() {
            theme.colors.accent
        } else {
            theme.colors.panel_border
        };

        let block = Block::default()
            .title(master_title)
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color))
            .style(Style::default().bg(theme.colors.bg));

        let table = Table::new(rows, [Constraint::Min(20)])
            .header(header)
            .block(block);
        frame.render_widget(table, master_area);

        if let Some(d_area) = detail_area {
            self.value_view
                .render(frame, d_area, Some(detail_title), theme);
        }
    }
}
