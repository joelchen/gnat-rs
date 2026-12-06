//! Command output display view (`CommandOutputView` in `command_output.go`).

use crossterm::event::KeyEvent;
use galaxy_tui_core::{KeyHint, ParsedTheme};
use ratatui::Frame;
use ratatui::layout::Rect;

use crate::ui::preview::{ScrollTextView, handle_text_view_scroll};

#[derive(Debug, Clone)]
pub struct CommandOutputView {
    pub cmd_name: String,
    pub description: String,
    pub content: ScrollTextView,
}

impl CommandOutputView {
    pub fn new(
        cmd_name: impl Into<String>,
        description: impl Into<String>,
        output_text: impl Into<String>,
    ) -> Self {
        let mut content = ScrollTextView::new();
        content.focus();
        content.set_text(output_text);
        Self {
            cmd_name: cmd_name.into(),
            description: description.into(),
            content,
        }
    }

    pub fn name(&self) -> String {
        format!("cmd: {}", self.description)
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![KeyHint::new("j/k", "Scroll"), KeyHint::new("Esc", "Back")]
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> bool {
        handle_text_view_scroll(&mut self.content, event)
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        self.content
            .render(frame, area, Some(&self.description), theme);
    }
}
