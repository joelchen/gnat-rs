//! Confirmation modals (`ConfirmDeleteModal` type-to-confirm and `ConfirmModal` Yes/No).

use crossterm::event::{KeyCode, KeyEvent};
use galaxy_tui_core::{ParsedTheme, centered_fixed_rect, render_confirm_modal};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

/// Actions that can be triggered when a confirmation modal is accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmAction {
    DeleteStream(String),
    PurgeStream(String),
    BulkDeleteStreams(Vec<String>),
    BulkPurgeStreams(Vec<String>),
    DeleteConsumer {
        stream: String,
        consumer: String,
    },
    BulkDeleteConsumers {
        stream: String,
        consumers: Vec<String>,
    },
    DeleteKvBucket(String),
    BulkDeleteKvBuckets(Vec<String>),
    DeleteKvKey {
        bucket: String,
        key: String,
    },
    DeleteObjectStore(String),
    BulkDeleteObjectStores(Vec<String>),
    DeleteObject {
        bucket: String,
        name: String,
    },
    RunUserCommand {
        name: String,
        expanded_cmd: String,
    },
}

/// Type-resource-name-to-confirm deletion modal (`ConfirmDelete` in `confirm.go`).
#[derive(Debug, Clone)]
pub struct ConfirmDeleteModal {
    pub resource_type: String,
    pub resource_name: String,
    pub input: String,
    pub error: Option<String>,
    pub action: ConfirmAction,
}

impl ConfirmDeleteModal {
    pub fn new(
        resource_type: impl Into<String>,
        resource_name: impl Into<String>,
        action: ConfirmAction,
    ) -> Self {
        Self {
            resource_type: resource_type.into(),
            resource_name: resource_name.into(),
            input: String::new(),
            error: None,
            action,
        }
    }

    /// Handles a key event. Returns `Some(true)` if confirmed, `Some(false)` if cancelled, `None` if still editing.
    pub fn handle_key(&mut self, event: KeyEvent) -> Option<bool> {
        match event.code {
            KeyCode::Esc => Some(false),
            KeyCode::Enter => {
                if self.input == self.resource_name {
                    Some(true)
                } else {
                    self.error = Some("name does not match".to_string());
                    None
                }
            }
            KeyCode::Backspace => {
                self.input.pop();
                self.error = None;
                None
            }
            KeyCode::Char(c) => {
                self.input.push(c);
                self.error = None;
                None
            }
            _ => None,
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let modal_area = centered_fixed_rect(54, 10, area);
        frame.render_widget(Clear, modal_area);

        let title = format!(" Delete {}: {} ", self.resource_type, self.resource_name);
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.error))
            .style(
                Style::default()
                    .bg(theme.colors.bg_light)
                    .fg(theme.colors.fg),
            );

        let mut lines = vec![
            Line::from(""),
            Line::from(vec![Span::styled(
                format!("  Type \"{}\" to confirm:", self.resource_name),
                Style::default().fg(theme.colors.fg_dim),
            )]),
            Line::from(vec![
                Span::styled("  > ", Style::default().fg(theme.colors.accent)),
                Span::styled(
                    format!("{}_", self.input),
                    Style::default()
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
        ];

        if let Some(ref err) = self.error {
            lines.push(Line::from(Span::styled(
                format!("  Error: {err}"),
                Style::default().fg(theme.colors.error),
            )));
        } else {
            lines.push(Line::from(""));
        }

        lines.push(Line::from(vec![
            Span::styled("  <Enter>", Style::default().fg(theme.colors.key)),
            Span::styled(" Confirm   ", Style::default().fg(theme.colors.fg_dim)),
            Span::styled("<Esc>", Style::default().fg(theme.colors.key)),
            Span::styled(" Cancel", Style::default().fg(theme.colors.fg_dim)),
        ]));

        let p = Paragraph::new(lines).block(block);
        frame.render_widget(p, modal_area);
    }
}

/// Simple Yes/No confirmation modal (`Confirm` in `confirm.go`).
#[derive(Debug, Clone)]
pub struct ConfirmModal {
    pub title: String,
    pub message: String,
    pub action: ConfirmAction,
}

impl ConfirmModal {
    pub fn new(
        title: impl Into<String>,
        message: impl Into<String>,
        action: ConfirmAction,
    ) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            action,
        }
    }

    pub fn handle_key(&self, event: KeyEvent) -> Option<bool> {
        match event.code {
            KeyCode::Enter | KeyCode::Char('y' | 'Y') => Some(true),
            KeyCode::Esc | KeyCode::Char('n' | 'N' | 'q') => Some(false),
            _ => None,
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        render_confirm_modal(frame, area, &self.title, &self.message, theme);
    }
}
