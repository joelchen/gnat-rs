//! Object Store bucket object browser (`ObjectDetail` in `object_detail.go`).

use chrono::Utc;
use crossterm::event::{KeyCode, KeyEvent};
use galaxy_tui_core::{KeyHint, ParsedTheme, TableNavState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Cell, Row, Table};

use crate::clipboard;
use crate::command::CommandContext;
use crate::eval::{format_bytes, marshal_display_json};
use crate::nats::ObjectInfo;
use crate::ui::preview::{MasterDetailLayout, ScrollTextView};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectDetailEvent {
    DeleteObject { bucket: String, name: String },
    Refresh,
    ToastSuccess(String),
    ToastError(String),
}

/// Object browser for an Object Store bucket (`ObjectDetail` in `object_detail.go`).
#[derive(Debug, Clone)]
pub struct ObjectDetailView {
    pub bucket: String,
    pub objects: Vec<ObjectInfo>,
    pub nav: TableNavState,
    pub layout: MasterDetailLayout,
    pub detail_view: ScrollTextView,
}

impl ObjectDetailView {
    pub fn new(bucket: impl Into<String>) -> Self {
        Self {
            bucket: bucket.into(),
            objects: Vec::new(),
            nav: TableNavState::new(0),
            layout: MasterDetailLayout::new(60),
            detail_view: ScrollTextView::new(),
        }
    }

    pub fn name(&self) -> &str {
        &self.bucket
    }

    pub fn command_context(&self) -> CommandContext {
        CommandContext {
            bucket: self.bucket.clone(),
            ..CommandContext::default()
        }
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("d", "Delete"),
            KeyHint::new("y", "Yank"),
            KeyHint::new("p", "Preview"),
            KeyHint::new("r", "Refresh"),
            KeyHint::new("Esc", "Back"),
        ]
    }

    pub fn set_objects(&mut self, objects: Vec<ObjectInfo>) {
        self.objects = objects;
        self.nav.set_len(self.objects.len());
        self.update_detail();
    }

    pub fn selected_object(&self) -> Option<&ObjectInfo> {
        self.objects.get(self.nav.selected)
    }

    pub fn update_detail(&mut self) {
        let Some(obj) = self.selected_object() else {
            self.detail_view.set_text("");
            return;
        };
        let ago = (Utc::now() - obj.mod_time).num_seconds().max(0);
        let mod_time = format!("{} ({ago}s ago)", obj.mod_time.to_rfc3339());
        let digest = if obj.digest.len() > 20 {
            format!("{}...", &obj.digest[..20])
        } else {
            obj.digest.clone()
        };
        let text = format!(
            "Name:        {}\n\
             Description: {}\n\
             Size:        {} ({} bytes)\n\
             Chunks:      {}\n\
             Digest:      {}\n\
             NUID:        {}\n\
             Modified:    {}\n\
             Deleted:     {}",
            obj.name,
            obj.description,
            format_bytes(obj.size),
            obj.size,
            obj.chunks,
            digest,
            obj.nuid,
            mod_time,
            obj.deleted,
        );
        self.detail_view.set_text(text);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<ObjectDetailEvent> {
        match event.code {
            KeyCode::Char('d') => {
                return self
                    .selected_object()
                    .map(|o| ObjectDetailEvent::DeleteObject {
                        bucket: self.bucket.clone(),
                        name: o.name.clone(),
                    });
            }
            KeyCode::Char('y') => {
                if let Some(obj) = self.selected_object() {
                    return match marshal_display_json(obj, "  ") {
                        Ok(bytes) => {
                            let _ = clipboard::copy(&String::from_utf8_lossy(&bytes));
                            Some(ObjectDetailEvent::ToastSuccess(format!(
                                "Copied object metadata: {}",
                                obj.name
                            )))
                        }
                        Err(e) => Some(ObjectDetailEvent::ToastError(e.to_string())),
                    };
                }
                return None;
            }
            KeyCode::Char('p') => {
                self.layout.toggle_detail();
                return None;
            }
            KeyCode::Char('r') => {
                return Some(ObjectDetailEvent::Refresh);
            }
            _ => {}
        }

        if self.nav.handle_key(event) {
            self.update_detail();
        }
        None
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let (master_area, detail_area) = self.layout.split_areas(area);

        let header = Row::new(vec![
            Cell::from("NAME"),
            Cell::from("SIZE"),
            Cell::from("CHUNKS"),
            Cell::from("MODIFIED"),
            Cell::from("STATUS"),
        ])
        .style(
            Style::default()
                .fg(theme.colors.table_header)
                .add_modifier(Modifier::BOLD),
        );

        let rows: Vec<Row> = self
            .objects
            .iter()
            .enumerate()
            .map(|(idx, obj)| {
                let status = if obj.deleted { "deleted" } else { "active" };
                let ago = (Utc::now() - obj.mod_time).num_seconds().max(0);
                let mod_str = format!("{ago}s ago");
                let name_color = if obj.deleted {
                    theme.colors.fg_dim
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
                    Cell::from(obj.name.clone()).style(Style::default().fg(name_color)),
                    Cell::from(format_bytes(obj.size)),
                    Cell::from(format!("{}", obj.chunks))
                        .style(Style::default().fg(theme.colors.fg_dim)),
                    Cell::from(mod_str).style(Style::default().fg(theme.colors.fg_dim)),
                    Cell::from(status).style(Style::default().fg(theme.colors.fg_dim)),
                ])
                .style(style)
            })
            .collect();

        let block = Block::default()
            .title(format!(" Objects: {} ", self.bucket))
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
                Constraint::Min(24),
                Constraint::Length(12),
                Constraint::Length(10),
                Constraint::Length(14),
                Constraint::Length(10),
            ],
        )
        .header(header)
        .block(block);
        frame.render_widget(table, master_area);

        if let Some(d_area) = detail_area {
            self.detail_view
                .render(frame, d_area, Some("Details"), theme);
        }
    }
}
