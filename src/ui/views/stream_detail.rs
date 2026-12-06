//! Stream Detail split view (`StreamDetail` in `stream_detail.go`) and Subject Breakdown modal.

use chrono::Utc;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use galaxy_tui_core::{KeyHint, ParsedTheme, TableNavState, centered_fixed_rect};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table};

use crate::clipboard;
use crate::command::CommandContext;
use crate::eval::{format_bytes, format_number, marshal_display_json};
use crate::nats::StreamInfo;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamDetailEvent {
    Consumers(String),
    BrowseMessages(String),
    ShowSubjectBreakdown(String),
    WatchStream(String),
    EditStream(StreamInfo),
    PurgeStream(String),
    Refresh,
    ToastSuccess(String),
    ToastError(String),
}

/// Modal showing per-subject message count breakdown for a stream (`showSubjectBreakdown` in `stream_detail.go`).
#[derive(Debug, Clone)]
pub struct SubjectBreakdownModal {
    pub stream_name: String,
    pub subjects: Vec<(String, u64)>,
    pub total: u64,
    pub nav: TableNavState,
}

impl SubjectBreakdownModal {
    pub fn new(
        stream_name: impl Into<String>,
        subjects_map: std::collections::HashMap<String, u64>,
    ) -> Self {
        let mut subjects: Vec<(String, u64)> = subjects_map.into_iter().collect();
        subjects.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let total = subjects.iter().map(|(_, c)| *c).sum();
        let len = subjects.len();
        Self {
            stream_name: stream_name.into(),
            subjects,
            total,
            nav: TableNavState::new(len),
        }
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<Option<String>> {
        match event.code {
            KeyCode::Esc => Some(None),
            KeyCode::Enter => {
                let subj = self.subjects.get(self.nav.selected).map(|(s, _)| s.clone());
                Some(subj)
            }
            _ => {
                self.nav.handle_key(event);
                None
            }
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let modal_area = centered_fixed_rect(70, 20, area);
        frame.render_widget(Clear, modal_area);

        let header = Row::new(vec![
            Cell::from("SUBJECT"),
            Cell::from("MESSAGES"),
            Cell::from("% OF TOTAL"),
        ])
        .style(
            Style::default()
                .fg(theme.colors.table_header)
                .add_modifier(Modifier::BOLD),
        );

        let rows: Vec<Row> = self
            .subjects
            .iter()
            .enumerate()
            .map(|(idx, (subj, count))| {
                let pct = if self.total > 0 {
                    ((*count as f64) / (self.total as f64)) * 100.0
                } else {
                    0.0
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
                    Cell::from(subj.clone()),
                    Cell::from(format_number(*count)),
                    Cell::from(format!("{pct:.1}%")),
                ])
                .style(style)
            })
            .collect();

        let block = Block::default()
            .title(format!(
                " Subjects: {} ({} subjects) ",
                self.stream_name,
                self.subjects.len()
            ))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.accent))
            .style(Style::default().bg(theme.colors.bg_light));

        let table = Table::new(
            rows,
            [
                Constraint::Min(30),
                Constraint::Length(14),
                Constraint::Length(14),
            ],
        )
        .header(header)
        .block(block);

        frame.render_widget(table, modal_area);
    }
}

/// Stream Detail view displaying Config, Cluster, and State panels (`StreamDetail` in `stream_detail.go`).
#[derive(Debug, Clone)]
pub struct StreamDetailView {
    pub stream_name: String,
    pub info: Option<StreamInfo>,
    pub ratio_percent: u16,
}

impl StreamDetailView {
    pub fn new(stream_name: impl Into<String>, info: Option<StreamInfo>) -> Self {
        Self {
            stream_name: stream_name.into(),
            info,
            ratio_percent: 50,
        }
    }

    pub fn name(&self) -> &str {
        &self.stream_name
    }

    pub fn command_context(&self) -> CommandContext {
        CommandContext {
            stream: self.stream_name.clone(),
            ..CommandContext::default()
        }
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("n", "Consumers"),
            KeyHint::new("b", "Browse"),
            KeyHint::new("s", "Subjects"),
            KeyHint::new("w", "Watch messages"),
            KeyHint::new("e", "Edit"),
            KeyHint::new("p", "Purge"),
            KeyHint::new("y", "Yank"),
            KeyHint::new("x", "Export"),
            KeyHint::new("r", "Refresh"),
            KeyHint::new("Esc", "Back"),
        ]
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<StreamDetailEvent> {
        match (event.code, event.modifiers) {
            (KeyCode::Char('n'), _) => Some(StreamDetailEvent::Consumers(self.stream_name.clone())),
            (KeyCode::Char('b'), _) => {
                Some(StreamDetailEvent::BrowseMessages(self.stream_name.clone()))
            }
            (KeyCode::Char('s'), _) => Some(StreamDetailEvent::ShowSubjectBreakdown(
                self.stream_name.clone(),
            )),
            (KeyCode::Char('w'), _) => {
                Some(StreamDetailEvent::WatchStream(self.stream_name.clone()))
            }
            (KeyCode::Char('e'), _) => self.info.clone().map(StreamDetailEvent::EditStream),
            (KeyCode::Char('p'), _) => {
                Some(StreamDetailEvent::PurgeStream(self.stream_name.clone()))
            }
            (KeyCode::Char('y'), _) => {
                if let Some(ref info) = self.info {
                    match marshal_display_json(info, "  ") {
                        Ok(bytes) => {
                            let _ = clipboard::copy(&String::from_utf8_lossy(&bytes));
                            return Some(StreamDetailEvent::ToastSuccess(format!(
                                "Copied stream info: {}",
                                self.stream_name
                            )));
                        }
                        Err(e) => return Some(StreamDetailEvent::ToastError(e.to_string())),
                    }
                }
                None
            }
            (KeyCode::Char('x'), _) => {
                if let Some(ref info) = self.info {
                    match marshal_display_json(&info.config, "  ") {
                        Ok(bytes) => {
                            let _ = clipboard::copy(&String::from_utf8_lossy(&bytes));
                            return Some(StreamDetailEvent::ToastSuccess(
                                "Exported stream config to clipboard".to_string(),
                            ));
                        }
                        Err(e) => return Some(StreamDetailEvent::ToastError(e.to_string())),
                    }
                }
                None
            }
            (KeyCode::Char('r'), _) => Some(StreamDetailEvent::Refresh),
            (KeyCode::Left, m) if m.contains(KeyModifiers::CONTROL) => {
                self.ratio_percent = self.ratio_percent.saturating_sub(5).max(20);
                None
            }
            (KeyCode::Right, m) if m.contains(KeyModifiers::CONTROL) => {
                self.ratio_percent = (self.ratio_percent + 5).min(80);
                None
            }
            _ => None,
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(self.ratio_percent),
                Constraint::Percentage(100_u16.saturating_sub(self.ratio_percent)),
            ])
            .split(area);

        let left_rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(67), Constraint::Percentage(33)])
            .split(cols[0]);

        let config_block = Block::default()
            .title(" Config ")
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.panel_border))
            .style(Style::default().bg(theme.colors.bg));

        let cluster_block = Block::default()
            .title(" Cluster ")
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.panel_border))
            .style(Style::default().bg(theme.colors.bg));

        let state_block = Block::default()
            .title(" State ")
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.panel_border))
            .style(Style::default().bg(theme.colors.bg));

        let Some(ref info) = self.info else {
            frame.render_widget(
                Paragraph::new("Loading...").block(config_block),
                left_rows[0],
            );
            frame.render_widget(Paragraph::new("").block(cluster_block), left_rows[1]);
            frame.render_widget(Paragraph::new("").block(state_block), cols[1]);
            return;
        };

        let cfg = &info.config;
        let cfg_text = format!(
            "Name:         {}\n\
             Description:  {}\n\
             Subjects:     {}\n\
             Retention:    {}\n\
             Storage:      {}\n\
             Replicas:     {}\n\n\
             MaxMsgs:      {}\n\
             MaxBytes:     {}\n\
             MaxAge:       {}\n\
             MaxMsgSize:   {}\n\
             MaxConsumers: {}\n\
             Discard:      {}\n\n\
             AllowDirect:  {}\n\
             DenyDelete:   {}\n\
             DenyPurge:    {}\n\
             Sealed:       {}",
            cfg.name,
            cfg.description,
            cfg.subjects.join(", "),
            cfg.retention.label(),
            cfg.storage.label(),
            cfg.replicas,
            limit_string(cfg.max_msgs),
            byte_limit_string(cfg.max_bytes),
            if cfg.max_age.is_zero() {
                "unlimited".to_string()
            } else {
                format!("{}s", cfg.max_age.as_secs())
            },
            byte_limit_string(i64::from(cfg.max_msg_size)),
            limit_string(i64::from(cfg.max_consumers)),
            cfg.discard.label(),
            cfg.allow_direct,
            cfg.deny_delete,
            cfg.deny_purge,
            cfg.sealed,
        );
        frame.render_widget(
            Paragraph::new(cfg_text)
                .style(Style::default().fg(theme.colors.fg))
                .block(config_block),
            left_rows[0],
        );

        let cluster_text = if let Some(ref cl) = info.cluster {
            let mut s = format!("Cluster:  {}\nLeader:   {}\n\n", cl.name, cl.leader);
            for r in &cl.replicas {
                let status = if r.offline {
                    "offline".to_string()
                } else if r.current {
                    "current".to_string()
                } else {
                    format!("lag: {}", r.lag)
                };
                s.push_str(&format!("  {}  {}\n", r.name, status));
            }
            s
        } else {
            "No cluster info".to_string()
        };
        frame.render_widget(
            Paragraph::new(cluster_text)
                .style(Style::default().fg(theme.colors.fg))
                .block(cluster_block),
            left_rows[1],
        );

        let st = &info.state;
        let first_time = st
            .first_time
            .map_or_else(|| "never".to_string(), |t| t.to_rfc3339());
        let last_time = st.last_time.map_or_else(
            || "never".to_string(),
            |t| {
                let ago = (Utc::now() - t).num_seconds().max(0);
                format!("{} ({ago}s ago)", t.to_rfc3339())
            },
        );
        let state_text = format!(
            "Messages:     {}\n\
             Bytes:        {}\n\
             First Seq:    {}\n\
             First Time:   {}\n\
             Last Seq:     {}\n\
             Last Time:    {}\n\
             Consumers:    {}\n\
             Deleted:      {}\n\
             Num Subjects: {}",
            format_number(st.msgs),
            format_bytes(st.bytes),
            st.first_seq,
            first_time,
            st.last_seq,
            last_time,
            st.consumers,
            st.num_deleted,
            st.num_subjects,
        );
        frame.render_widget(
            Paragraph::new(state_text)
                .style(Style::default().fg(theme.colors.fg))
                .block(state_block),
            cols[1],
        );
    }
}

fn limit_string(v: i64) -> String {
    if v < 0 {
        "unlimited".to_string()
    } else {
        v.to_string()
    }
}

fn byte_limit_string(v: i64) -> String {
    if v < 0 {
        "unlimited".to_string()
    } else {
        format_bytes(v as u64)
    }
}
