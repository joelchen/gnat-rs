//! Global Fuzzy Finder (`Ctrl+P`) and Bookmark Finder (`:bookmarks`).

use crossterm::event::{KeyCode, KeyEvent};
use galaxy_tui_core::{ParsedTheme, TableNavState, centered_fixed_rect};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FinderTarget {
    Stream(String),
    Consumer { stream: String, consumer: String },
    KvStore(String),
    ObjectStore(String),
}

#[derive(Debug, Clone)]
pub struct FinderItem {
    pub id: String,
    pub label: String,
    pub description: String,
    pub category: String,
    pub icon: String,
    pub target: FinderTarget,
}

#[derive(Debug, Clone)]
pub struct GlobalFinderModal {
    pub title: String,
    pub placeholder: String,
    pub query: String,
    pub all_items: Vec<FinderItem>,
    pub filtered: Vec<FinderItem>,
    pub nav: TableNavState,
}

impl GlobalFinderModal {
    pub fn new(
        title: impl Into<String>,
        placeholder: impl Into<String>,
        items: Vec<FinderItem>,
    ) -> Self {
        let len = items.len();
        Self {
            title: title.into(),
            placeholder: placeholder.into(),
            query: String::new(),
            filtered: items.clone(),
            all_items: items,
            nav: TableNavState::new(len),
        }
    }

    pub fn update_filter(&mut self) {
        let q = self.query.trim().to_lowercase();
        if q.is_empty() {
            self.filtered = self.all_items.clone();
        } else {
            self.filtered = self
                .all_items
                .iter()
                .filter(|item| {
                    item.label.to_lowercase().contains(&q)
                        || item.category.to_lowercase().contains(&q)
                        || item.description.to_lowercase().contains(&q)
                })
                .cloned()
                .collect();
        }
        self.nav.set_len(self.filtered.len());
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<Option<FinderTarget>> {
        match event.code {
            KeyCode::Esc => Some(None),
            KeyCode::Enter => {
                let target = self
                    .filtered
                    .get(self.nav.selected)
                    .map(|item| item.target.clone());
                Some(target)
            }
            KeyCode::Down => {
                self.nav.move_down(1);
                None
            }
            KeyCode::Up => {
                self.nav.move_up(1);
                None
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.update_filter();
                None
            }
            KeyCode::Char(c) => {
                self.query.push(c);
                self.update_filter();
                None
            }
            _ => None,
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let modal_area = centered_fixed_rect(72, 20, area);
        frame.render_widget(Clear, modal_area);

        let block = Block::default()
            .title(format!(" {} ", self.title))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.accent))
            .style(Style::default().bg(theme.colors.bg_light));
        let inner = block.inner(modal_area);
        frame.render_widget(block, modal_area);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(2), Constraint::Min(1)])
            .split(inner);

        let prompt_line = if self.query.is_empty() {
            Line::from(vec![
                Span::styled(
                    "> ",
                    Style::default()
                        .fg(theme.colors.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(&self.placeholder, Style::default().fg(theme.colors.fg_dim)),
            ])
        } else {
            Line::from(vec![
                Span::styled(
                    "> ",
                    Style::default()
                        .fg(theme.colors.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{}_", self.query),
                    Style::default().fg(theme.colors.fg),
                ),
            ])
        };
        frame.render_widget(Paragraph::new(prompt_line), chunks[0]);

        let rows: Vec<Row> = self
            .filtered
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let style = if idx == self.nav.selected {
                    Style::default()
                        .bg(theme.colors.highlight)
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.colors.fg)
                };
                Row::new(vec![
                    Cell::from(format!("{} {}", item.icon, item.category))
                        .style(Style::default().fg(theme.colors.accent)),
                    Cell::from(item.label.clone()),
                    Cell::from(item.description.clone())
                        .style(Style::default().fg(theme.colors.fg_dim)),
                ])
                .style(style)
            })
            .collect();

        let table = Table::new(
            rows,
            [
                Constraint::Length(16),
                Constraint::Length(24),
                Constraint::Min(20),
            ],
        );
        frame.render_widget(table, chunks[1]);
    }
}
