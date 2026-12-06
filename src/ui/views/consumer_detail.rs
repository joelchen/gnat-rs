//! Consumer Detail split view (`ConsumerDetail` in `consumer_detail.go`).

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use galaxy_tui_core::{KeyHint, ParsedTheme};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::clipboard;
use crate::command::CommandContext;
use crate::eval::{format_number, marshal_display_json, mini_sparkline};
use crate::nats::ConsumerInfo;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsumerDetailEvent {
    EditConsumer { stream: String, info: ConsumerInfo },
    Refresh,
    ToastSuccess(String),
    ToastError(String),
}

/// Split view displaying full consumer configuration and live metrics (`ConsumerDetail` in `consumer_detail.go`).
#[derive(Debug, Clone)]
pub struct ConsumerDetailView {
    pub stream_name: String,
    pub consumer_name: String,
    pub info: Option<ConsumerInfo>,
    pub ratio_percent: u16,

    pub last_delivered: u64,
    pub last_acked: u64,
    pub last_sample: Option<Instant>,
    pub proc_rate: f64,
    pub ack_rate: f64,
    pub lag_history: Vec<f64>,
    pub last_ack_floor: u64,
    pub last_ack_change: Option<Instant>,
}

impl ConsumerDetailView {
    pub fn new(
        stream_name: impl Into<String>,
        consumer_name: impl Into<String>,
        info: Option<ConsumerInfo>,
    ) -> Self {
        let mut view = Self {
            stream_name: stream_name.into(),
            consumer_name: consumer_name.into(),
            info: None,
            ratio_percent: 50,
            last_delivered: 0,
            last_acked: 0,
            last_sample: None,
            proc_rate: 0.0,
            ack_rate: 0.0,
            lag_history: Vec::new(),
            last_ack_floor: 0,
            last_ack_change: None,
        };
        if let Some(i) = info {
            view.update_info(i);
        }
        view
    }

    pub fn name(&self) -> &str {
        &self.consumer_name
    }

    pub fn command_context(&self) -> CommandContext {
        CommandContext {
            stream: self.stream_name.clone(),
            consumer: self.consumer_name.clone(),
            ..CommandContext::default()
        }
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("e", "Edit"),
            KeyHint::new("y", "Yank"),
            KeyHint::new("x", "Export"),
            KeyHint::new("r", "Refresh"),
            KeyHint::new("Esc", "Back"),
        ]
    }

    pub fn update_info(&mut self, info: ConsumerInfo) {
        let now = Instant::now();
        if let Some(prev_time) = self.last_sample {
            let elapsed = now.duration_since(prev_time).as_secs_f64();
            if elapsed > 0.0 {
                self.proc_rate =
                    (info.delivered.consumer.saturating_sub(self.last_delivered) as f64) / elapsed;
                self.ack_rate =
                    (info.ack_floor.consumer.saturating_sub(self.last_acked) as f64) / elapsed;
            }
        }
        self.last_delivered = info.delivered.consumer;
        self.last_acked = info.ack_floor.consumer;
        self.last_sample = Some(now);

        let lag = info.num_pending + (info.num_ack_pending as u64);
        self.lag_history.push(lag as f64);
        if self.lag_history.len() > 60 {
            let drop_count = self.lag_history.len() - 60;
            self.lag_history.drain(0..drop_count);
        }

        if info.ack_floor.consumer != self.last_ack_floor || self.last_ack_change.is_none() {
            self.last_ack_floor = info.ack_floor.consumer;
            self.last_ack_change = Some(now);
        }

        self.info = Some(info);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<ConsumerDetailEvent> {
        match (event.code, event.modifiers) {
            (KeyCode::Char('e'), _) => {
                self.info
                    .clone()
                    .map(|info| ConsumerDetailEvent::EditConsumer {
                        stream: self.stream_name.clone(),
                        info,
                    })
            }
            (KeyCode::Char('y'), _) => {
                if let Some(ref info) = self.info {
                    match marshal_display_json(info, "  ") {
                        Ok(bytes) => {
                            let _ = clipboard::copy(&String::from_utf8_lossy(&bytes));
                            return Some(ConsumerDetailEvent::ToastSuccess(format!(
                                "Copied consumer info: {}",
                                self.consumer_name
                            )));
                        }
                        Err(e) => return Some(ConsumerDetailEvent::ToastError(e.to_string())),
                    }
                }
                None
            }
            (KeyCode::Char('x'), _) => {
                if let Some(ref info) = self.info {
                    match marshal_display_json(&info.config, "  ") {
                        Ok(bytes) => {
                            let _ = clipboard::copy(&String::from_utf8_lossy(&bytes));
                            return Some(ConsumerDetailEvent::ToastSuccess(
                                "Exported consumer config to clipboard".to_string(),
                            ));
                        }
                        Err(e) => return Some(ConsumerDetailEvent::ToastError(e.to_string())),
                    }
                }
                None
            }
            (KeyCode::Char('r'), _) => Some(ConsumerDetailEvent::Refresh),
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

        let metrics_block = Block::default()
            .title(" Metrics ")
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.panel_border))
            .style(Style::default().bg(theme.colors.bg));

        let Some(ref info) = self.info else {
            frame.render_widget(Paragraph::new("Loading...").block(config_block), cols[0]);
            frame.render_widget(Paragraph::new("").block(metrics_block), cols[1]);
            return;
        };

        let cfg = &info.config;
        let filter = if !cfg.filter_subject.is_empty() {
            cfg.filter_subject.clone()
        } else {
            cfg.filter_subjects.join(", ")
        };

        let cfg_text = format!(
            "Name:              {}\n\
             Description:       {}\n\
             Filter:            {}\n\
             Deliver Policy:    {}\n\
             Ack Policy:        {}\n\
             Ack Wait:          {}s\n\
             Max Deliver:       {}\n\
             Max Ack Pending:   {}\n\
             Replay:            {}\n\
             Inactive Threshold:{}s\n\n\
             --- Pull Config ---\n\
             Max Waiting:       {}\n\
             Max Batch:         {}\n\
             Max Expires:       {}s",
            self.consumer_name,
            cfg.description,
            filter,
            cfg.deliver_policy.label(),
            cfg.ack_policy.label(),
            cfg.ack_wait.as_secs(),
            cfg.max_deliver,
            cfg.max_ack_pending,
            cfg.replay_policy.label(),
            cfg.inactive_threshold.as_secs(),
            cfg.max_waiting,
            cfg.max_request_batch,
            cfg.max_request_expires.as_secs(),
        );
        frame.render_widget(
            Paragraph::new(cfg_text)
                .style(Style::default().fg(theme.colors.fg))
                .block(config_block),
            cols[0],
        );

        let lag = info.num_pending + (info.num_ack_pending as u64);
        let error_rate = if info.delivered.consumer > 0 {
            ((info.num_redelivered as f64) / (info.delivered.consumer as f64)) * 100.0
        } else {
            0.0
        };
        let lag_spark = if self.lag_history.len() > 1 {
            format!(" {}", mini_sparkline(&self.lag_history, 20))
        } else {
            String::new()
        };
        let staleness = self
            .last_ack_change
            .map(|t| format!("{}s", t.elapsed().as_secs()))
            .unwrap_or_else(|| "0s".to_string());

        let metrics_text = format!(
            "Delivered Seq:   #{}\n\
             Ack Floor Seq:   #{}\n\
             Proc Rate:       {:.1} msg/s\n\
             Ack Rate:        {:.1} msg/s\n\n\
             Pending:         {}\n\
             Ack Pending:     {}\n\
             Redelivered:     {}\n\
             Waiting:         {}\n\
             Lag:             {}{}\n\
             Error Rate:      {:.3}%\n\
             Ack Staleness:   {}",
            info.delivered.consumer,
            info.ack_floor.consumer,
            self.proc_rate,
            self.ack_rate,
            format_number(info.num_pending),
            info.num_ack_pending,
            info.num_redelivered,
            info.num_waiting,
            lag,
            lag_spark,
            error_rate,
            staleness,
        );
        frame.render_widget(
            Paragraph::new(metrics_text)
                .style(Style::default().fg(theme.colors.fg))
                .block(metrics_block),
            cols[1],
        );
    }
}
