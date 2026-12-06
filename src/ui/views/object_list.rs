//! Object Store Buckets list view (`ObjectList` in `object_list.go`).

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
use crate::eval::{format_bytes, marshal_display_json};
use crate::nats::ObjectStoreStatus;
use crate::ui::preview::{MasterDetailLayout, ScrollTextView};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectListEvent {
    ObjectDetail(String),
    CreateObjectStore,
    DeleteObjectStore(String),
    BulkDeleteObjectStores(Vec<String>),
    Refresh,
    ToastSuccess(String),
    ToastInfo(String),
    ToastError(String),
}

/// Master-detail table of all Object Store buckets (`ObjectList` in `object_list.go`).
#[derive(Debug, Clone)]
pub struct ObjectListView {
    pub stores: Vec<ObjectStoreStatus>,
    pub selected_keys: HashSet<String>,
    pub nav: TableNavState,
    pub layout: MasterDetailLayout,
    pub preview: ScrollTextView,
}

impl Default for ObjectListView {
    fn default() -> Self {
        Self::new()
    }
}

impl ObjectListView {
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
        "Object Stores"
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
            KeyHint::new("Enter", "Browse Objects"),
            KeyHint::new("c", "Create"),
            KeyHint::new("d", "Delete"),
            KeyHint::new("y", "Yank"),
            KeyHint::new("Space", "Select"),
            KeyHint::new("D", "Bulk Delete"),
            KeyHint::new("p", "Preview"),
            KeyHint::new("r", "Refresh"),
        ]
    }

    pub fn set_stores(&mut self, data: Vec<ObjectStoreStatus>) {
        self.stores = data;
        self.nav.set_len(self.stores.len());
        self.update_preview();
    }

    pub fn selected_store(&self) -> Option<&ObjectStoreStatus> {
        self.stores.get(self.nav.selected)
    }

    pub fn update_preview(&mut self) {
        let Some(s) = self.selected_store() else {
            self.preview.set_text("");
            return;
        };
        let sealed = if s.sealed { "Yes" } else { "No" };
        let text = format!(
            "Bucket:     {}\n\
             Description:{}\n\
             Size:       {}\n\
             Replicas:   {}\n\
             Sealed:     {}",
            s.bucket,
            s.description,
            format_bytes(s.size),
            s.replicas,
            sealed,
        );
        self.preview.set_text(text);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<ObjectListEvent> {
        match (event.code, event.modifiers) {
            (KeyCode::Enter, _) => {
                return self
                    .selected_store()
                    .map(|s| ObjectListEvent::ObjectDetail(s.bucket.clone()));
            }
            (KeyCode::Char('c'), KeyModifiers::NONE) => {
                return Some(ObjectListEvent::CreateObjectStore);
            }
            (KeyCode::Char('d'), KeyModifiers::NONE) => {
                return self
                    .selected_store()
                    .map(|s| ObjectListEvent::DeleteObjectStore(s.bucket.clone()));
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
                    return Some(ObjectListEvent::ToastInfo(
                        "No object stores selected (use Space to select)".to_string(),
                    ));
                }
                let mut keys: Vec<String> = self.selected_keys.iter().cloned().collect();
                keys.sort();
                return Some(ObjectListEvent::BulkDeleteObjectStores(keys));
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some(s) = self.selected_store() {
                    let info = json!({
                        "bucket": s.bucket,
                        "description": s.description,
                        "size": s.size,
                        "replicas": s.replicas,
                        "sealed": s.sealed,
                    });
                    return match marshal_display_json(&info, "  ") {
                        Ok(bytes) => {
                            let _ = clipboard::copy(&String::from_utf8_lossy(&bytes));
                            Some(ObjectListEvent::ToastSuccess(format!(
                                "Copied object store status: {}",
                                s.bucket
                            )))
                        }
                        Err(e) => Some(ObjectListEvent::ToastError(e.to_string())),
                    };
                }
                return None;
            }
            (KeyCode::Char('p'), KeyModifiers::NONE) => {
                self.layout.toggle_detail();
                return None;
            }
            (KeyCode::Char('r'), KeyModifiers::NONE) => {
                return Some(ObjectListEvent::Refresh);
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
            Cell::from("SIZE"),
            Cell::from("REPLICAS"),
            Cell::from("SEALED"),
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
                let sealed = if s.sealed { "Yes" } else { "No" };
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
                    Cell::from(format_bytes(s.size)),
                    Cell::from(format!("{}", s.replicas)),
                    Cell::from(sealed),
                ])
                .style(style)
            })
            .collect();

        let block = Block::default()
            .title(" Object Stores ")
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
                Constraint::Min(20),
                Constraint::Length(14),
                Constraint::Length(12),
                Constraint::Length(10),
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
