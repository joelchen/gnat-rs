//! Preview pane text escaping, vim scrolling, master-detail focus switching, and diff viewer.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use galaxy_tui_core::{ParsedTheme, centered_fixed_rect};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

/// Escapes `[` as `[[` for dynamic color text compatibility (matching Go's `escapeDynamicText`).
pub fn escape_dynamic_text(text: &str) -> String {
    text.replace('[', "[[")
}

/// Unescapes `[[` back to `[` when rendering plain `ratatui` text spans.
pub fn unescape_dynamic_text(text: &str) -> String {
    text.replace("[[", "[")
}

/// Scrollable text view state supporting `j`/`k` vim scrolling and focus tracking.
#[derive(Debug, Clone, Default)]
pub struct ScrollTextView {
    pub text: String,
    pub row_offset: usize,
    pub col_offset: usize,
    pub focused: bool,
    pub scrollable: bool,
    pub word_wrap: bool,
}

impl ScrollTextView {
    pub fn new() -> Self {
        Self {
            text: String::new(),
            row_offset: 0,
            col_offset: 0,
            focused: false,
            scrollable: true,
            word_wrap: true,
        }
    }

    pub fn set_scrollable(mut self, scrollable: bool) -> Self {
        self.scrollable = scrollable;
        self
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
    }

    pub fn get_text(&self) -> &str {
        &self.text
    }

    pub fn scroll_to(&mut self, row: usize, col: usize) {
        self.row_offset = row;
        self.col_offset = col;
    }

    pub fn get_scroll_offset(&self) -> (usize, usize) {
        (self.row_offset, self.col_offset)
    }

    pub fn focus(&mut self) {
        self.focused = true;
    }

    pub fn blur(&mut self) {
        self.focused = false;
    }

    pub fn has_focus(&self) -> bool {
        self.focused
    }

    pub fn move_down(&mut self, delta: usize) {
        if !self.scrollable {
            return;
        }
        let max_row = self.text.lines().count().saturating_sub(1);
        self.row_offset = (self.row_offset + delta).min(max_row);
    }

    pub fn move_up(&mut self, delta: usize) {
        if !self.scrollable {
            return;
        }
        self.row_offset = self.row_offset.saturating_sub(delta);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> bool {
        if !self.focused || !self.scrollable {
            return false;
        }
        match event.code {
            KeyCode::Down => {
                self.move_down(1);
                true
            }
            KeyCode::Up => {
                self.move_up(1);
                true
            }
            KeyCode::PageDown => {
                self.move_down(10);
                true
            }
            KeyCode::PageUp => {
                self.move_up(10);
                true
            }
            KeyCode::Home => {
                self.row_offset = 0;
                true
            }
            KeyCode::End => {
                let max_row = self.text.lines().count().saturating_sub(1);
                self.row_offset = max_row;
                true
            }
            _ => false,
        }
    }

    /// Renders the scrollable text view inside `area` with optional `title`.
    pub fn render(&self, frame: &mut Frame, area: Rect, title: Option<&str>, theme: &ParsedTheme) {
        let display = unescape_dynamic_text(&self.text);
        let lines: Vec<Line> = display
            .lines()
            .skip(self.row_offset)
            .map(|l| {
                Line::from(Span::styled(
                    l.to_string(),
                    Style::default().fg(theme.colors.fg),
                ))
            })
            .collect();

        let mut p =
            Paragraph::new(lines).style(Style::default().bg(theme.colors.bg).fg(theme.colors.fg));
        if self.word_wrap {
            p = p.wrap(Wrap { trim: false });
        }
        if let Some(t) = title {
            let border_color = if self.focused {
                theme.colors.accent
            } else {
                theme.colors.panel_border
            };
            let block = Block::default()
                .title(format!(" {t} "))
                .title_style(
                    Style::default()
                        .fg(theme.colors.panel_title)
                        .add_modifier(Modifier::BOLD),
                )
                .borders(Borders::ALL)
                .border_style(Style::default().fg(border_color))
                .style(Style::default().bg(theme.colors.bg));
            p = p.block(block);
        }
        frame.render_widget(p, area);
    }
}

/// Handles `j`/`k` scrolling on a focused [`ScrollTextView`] (matching Go's `handleTextViewScroll`).
pub fn handle_text_view_scroll(view: &mut ScrollTextView, event: KeyEvent) -> bool {
    if !view.has_focus() {
        return false;
    }
    match event.code {
        KeyCode::Char('j') => {
            view.move_down(1);
            true
        }
        KeyCode::Char('k') => {
            view.move_up(1);
            true
        }
        _ => view.handle_key(event),
    }
}

/// Master-Detail layout state tracking focus (`master` vs `detail`), visibility, and split ratio.
#[derive(Debug, Clone)]
pub struct MasterDetailLayout {
    pub master_focused: bool,
    pub show_detail: bool,
    pub ratio_percent: u16,
    pub focused: bool,
}

impl Default for MasterDetailLayout {
    fn default() -> Self {
        Self::new(50)
    }
}

impl MasterDetailLayout {
    pub fn new(ratio_percent: u16) -> Self {
        Self {
            master_focused: true,
            show_detail: true,
            ratio_percent: ratio_percent.clamp(20, 80),
            focused: true,
        }
    }

    pub fn is_master_focused(&self) -> bool {
        self.master_focused
    }

    pub fn focus_master(&mut self) {
        self.master_focused = true;
    }

    pub fn focus_detail(&mut self) {
        self.master_focused = false;
    }

    pub fn toggle_focus(&mut self) {
        self.master_focused = !self.master_focused;
    }

    pub fn toggle_detail(&mut self) {
        self.show_detail = !self.show_detail;
        if !self.show_detail {
            self.master_focused = true;
        }
    }

    pub fn split_areas(&self, area: Rect) -> (Rect, Option<Rect>) {
        if !self.show_detail {
            return (area, None);
        }
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(self.ratio_percent),
                Constraint::Percentage(100_u16.saturating_sub(self.ratio_percent)),
            ])
            .split(area);
        (chunks[0], Some(chunks[1]))
    }
}

/// Handles `Enter` (master -> detail focus), `Tab`/`BackTab` (toggle focus), `Ctrl+Left/Right`
/// (resize ratio), and `j`/`k` detail preview scrolling (matching Go's `handleMasterDetailPreview`).
pub fn handle_master_detail_preview(
    layout: &mut MasterDetailLayout,
    view: &mut ScrollTextView,
    event: KeyEvent,
) -> bool {
    match event.code {
        KeyCode::Enter if layout.is_master_focused() => {
            layout.focus_detail();
            view.focus();
            return true;
        }
        KeyCode::Tab | KeyCode::BackTab => {
            layout.toggle_focus();
            if layout.is_master_focused() {
                view.blur();
            } else {
                view.focus();
            }
            return true;
        }
        KeyCode::Left if event.modifiers.contains(KeyModifiers::CONTROL) => {
            layout.ratio_percent = layout.ratio_percent.saturating_sub(5).max(20);
            return true;
        }
        KeyCode::Right if event.modifiers.contains(KeyModifiers::CONTROL) => {
            layout.ratio_percent = (layout.ratio_percent + 5).min(80);
            return true;
        }
        _ => {}
    }

    if layout.is_master_focused() {
        return false;
    }

    view.focus();
    handle_text_view_scroll(view, event)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub line_num: usize,
    pub text: String,
}

/// Line-by-line scrollable diff viewer (`scrollableDiffViewer` in `preview.go`).
#[derive(Debug, Clone, Default)]
pub struct ScrollableDiffViewer {
    pub title: String,
    pub lines: Vec<DiffLine>,
    pub scroll: usize,
}

impl ScrollableDiffViewer {
    pub fn from_texts(title: impl Into<String>, old_text: &str, new_text: &str) -> Self {
        let old_lines: Vec<&str> = old_text.lines().collect();
        let new_lines: Vec<&str> = new_text.lines().collect();
        let max_len = old_lines.len().max(new_lines.len());
        let mut lines = Vec::new();

        for idx in 0..max_len {
            match (old_lines.get(idx).copied(), new_lines.get(idx).copied()) {
                (Some(o), Some(n)) if o == n => {
                    lines.push(DiffLine {
                        kind: DiffLineKind::Context,
                        line_num: idx + 1,
                        text: format!("  {o}"),
                    });
                }
                (Some(o), Some(n)) => {
                    lines.push(DiffLine {
                        kind: DiffLineKind::Removed,
                        line_num: idx + 1,
                        text: format!("- {o}"),
                    });
                    lines.push(DiffLine {
                        kind: DiffLineKind::Added,
                        line_num: idx + 1,
                        text: format!("+ {n}"),
                    });
                }
                (Some(o), None) => {
                    lines.push(DiffLine {
                        kind: DiffLineKind::Removed,
                        line_num: idx + 1,
                        text: format!("- {o}"),
                    });
                }
                (None, Some(n)) => {
                    lines.push(DiffLine {
                        kind: DiffLineKind::Added,
                        line_num: idx + 1,
                        text: format!("+ {n}"),
                    });
                }
                (None, None) => {}
            }
        }

        Self {
            title: title.into(),
            lines,
            scroll: 0,
        }
    }

    pub fn move_down(&mut self) {
        let max = self.lines.len().saturating_sub(1);
        self.scroll = (self.scroll + 1).min(max);
    }

    pub fn move_up(&mut self) {
        self.scroll = self.scroll.saturating_sub(1);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> bool {
        match event.code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.move_down();
                true
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.move_up();
                true
            }
            KeyCode::PageDown => {
                for _ in 0..10 {
                    self.move_down();
                }
                true
            }
            KeyCode::PageUp => {
                for _ in 0..10 {
                    self.move_up();
                }
                true
            }
            _ => false,
        }
    }

    pub fn render_modal(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let modal_area = centered_fixed_rect(80, 24, area);
        frame.render_widget(Clear, modal_area);

        let rendered: Vec<Line> = self
            .lines
            .iter()
            .skip(self.scroll)
            .map(|dl| {
                let color = match dl.kind {
                    DiffLineKind::Context => theme.colors.fg,
                    DiffLineKind::Added => theme.colors.healthy,
                    DiffLineKind::Removed => theme.colors.error,
                };
                Line::from(vec![
                    Span::styled(
                        format!("{:>4} ", dl.line_num),
                        Style::default().fg(theme.colors.fg_dim),
                    ),
                    Span::styled(dl.text.clone(), Style::default().fg(color)),
                ])
            })
            .collect();

        let block = Block::default()
            .title(format!(" {} ", self.title))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.accent))
            .style(Style::default().bg(theme.colors.bg_light));
        let p = Paragraph::new(rendered).block(block);
        frame.render_widget(p, modal_area);
    }
}
