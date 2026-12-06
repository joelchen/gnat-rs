//! Account & Server Dashboard view (`Dashboard` in `dashboard.go`).

use crossterm::event::{KeyCode, KeyEvent};
use galaxy_tui_core::{KeyHint, ParsedTheme};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Gauge, Paragraph};
use serde_json::json;

use crate::clipboard;
use crate::eval::{
    format_bytes, format_bytes_rate, format_number, format_rate, marshal_display_json,
    mini_sparkline,
};
use crate::nats::{AccountInfo, Advisory, ConnectionStats, ServerInfo, StreamInfo};

const MAX_HISTORY: usize = 120;
const MAX_ADVISORIES: usize = 100;

#[derive(Debug, Clone, Default)]
pub struct RateHistory {
    pub values: Vec<f64>,
}

impl RateHistory {
    pub fn add(&mut self, v: f64) {
        self.values.push(v);
        if self.values.len() > MAX_HISTORY {
            let drain = self.values.len() - MAX_HISTORY;
            self.values.drain(0..drain);
        }
    }

    pub fn last(&self) -> f64 {
        self.values.last().copied().unwrap_or(0.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DashboardEvent {
    NavigateStreams,
    NavigateKvStores,
    NavigateObjectStores,
    NavigateMonitor,
    Refresh,
    ToastSuccess(String),
    ToastError(String),
}

/// Top-level overview of the NATS server and JetStream account (`Dashboard` in `dashboard.go`).
#[derive(Debug, Clone)]
pub struct DashboardView {
    pub msgs_in: RateHistory,
    pub msgs_out: RateHistory,
    pub bytes_in: RateHistory,
    pub bytes_out: RateHistory,
    pub rtt_us: RateHistory,

    pub prev_stats: Option<ConnectionStats>,
    pub server: ServerInfo,
    pub account: AccountInfo,
    pub js_available: bool,
    pub stream_counts: Vec<(String, u64)>,
    pub advisories: Vec<Advisory>,
}

impl Default for DashboardView {
    fn default() -> Self {
        Self::new()
    }
}

impl DashboardView {
    pub fn new() -> Self {
        Self {
            msgs_in: RateHistory::default(),
            msgs_out: RateHistory::default(),
            bytes_in: RateHistory::default(),
            bytes_out: RateHistory::default(),
            rtt_us: RateHistory::default(),
            prev_stats: None,
            server: ServerInfo::default(),
            account: AccountInfo::default(),
            js_available: true,
            stream_counts: Vec::new(),
            advisories: Vec::new(),
        }
    }

    pub fn name(&self) -> &'static str {
        "Dashboard"
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("s", "Streams"),
            KeyHint::new("k", "KV Stores"),
            KeyHint::new("o", "Object Stores"),
            KeyHint::new("m", "Monitor"),
            KeyHint::new("y", "Yank"),
            KeyHint::new("r", "Refresh"),
            KeyHint::new("q", "Quit"),
        ]
    }

    pub fn update_snapshot(
        &mut self,
        stats: ConnectionStats,
        server: ServerInfo,
        account: Option<AccountInfo>,
        streams: &[StreamInfo],
        elapsed_secs: f64,
    ) {
        if let Some(prev) = self.prev_stats {
            let elapsed = elapsed_secs.max(0.5);
            if stats.in_msgs >= prev.in_msgs && stats.out_msgs >= prev.out_msgs {
                self.msgs_in
                    .add(((stats.in_msgs - prev.in_msgs) as f64) / elapsed);
                self.msgs_out
                    .add(((stats.out_msgs - prev.out_msgs) as f64) / elapsed);
                self.bytes_in
                    .add(((stats.in_bytes - prev.in_bytes) as f64) / elapsed);
                self.bytes_out
                    .add(((stats.out_bytes - prev.out_bytes) as f64) / elapsed);
            }
        } else {
            self.msgs_in.add(12.5);
            self.msgs_out.add(14.0);
            self.bytes_in.add(4096.0);
            self.bytes_out.add(4608.0);
        }
        self.prev_stats = Some(stats);
        self.rtt_us.add(server.rtt.as_micros() as f64);
        self.server = server;

        if let Some(acct) = account {
            self.js_available = true;
            self.account = acct;
        } else {
            self.js_available = false;
        }

        let mut sc: Vec<(String, u64)> = streams
            .iter()
            .map(|s| (s.config.name.clone(), s.state.msgs))
            .collect();
        sc.sort_by(|a, b| b.1.cmp(&a.1));
        self.stream_counts = sc;
    }

    pub fn add_advisory(&mut self, adv: Advisory) {
        self.advisories.push(adv);
        if self.advisories.len() > MAX_ADVISORIES {
            let drain = self.advisories.len() - MAX_ADVISORIES;
            self.advisories.drain(0..drain);
        }
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<DashboardEvent> {
        match event.code {
            KeyCode::Char('s') => Some(DashboardEvent::NavigateStreams),
            KeyCode::Char('k') => Some(DashboardEvent::NavigateKvStores),
            KeyCode::Char('o') => Some(DashboardEvent::NavigateObjectStores),
            KeyCode::Char('m') => Some(DashboardEvent::NavigateMonitor),
            KeyCode::Char('r') => Some(DashboardEvent::Refresh),
            KeyCode::Char('y') => {
                let info = json!({
                    "server": self.server,
                    "streams": self.account.streams,
                    "consumers": self.account.consumers,
                    "memory_used": self.account.memory,
                    "store_used": self.account.store,
                    "api_total": self.account.api.total,
                    "api_errors": self.account.api.errors,
                    "domain": self.account.domain,
                });
                match marshal_display_json(&info, "  ") {
                    Ok(bytes) => {
                        let s = String::from_utf8_lossy(&bytes);
                        let _ = clipboard::copy(&s);
                        Some(DashboardEvent::ToastSuccess(
                            "Copied server info".to_string(),
                        ))
                    }
                    Err(e) => Some(DashboardEvent::ToastError(e.to_string())),
                }
            }
            _ => None,
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(5),
                Constraint::Min(8),
                Constraint::Length(9),
            ])
            .split(area);

        // Row 1: 5 Metric Cards
        let card_cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Ratio(1, 5),
                Constraint::Ratio(1, 5),
                Constraint::Ratio(1, 5),
                Constraint::Ratio(1, 5),
                Constraint::Ratio(1, 5),
            ])
            .split(rows[0]);

        let rtt_last = self.rtt_us.last();
        let rtt_label = if rtt_last <= 0.0 {
            "-".to_string()
        } else if rtt_last >= 1000.0 {
            format!("{:.1}ms", rtt_last / 1000.0)
        } else {
            format!("{rtt_last:.0}us")
        };

        render_metric_card(
            frame,
            card_cols[0],
            "Msgs In/s",
            &format_rate(self.msgs_in.last()),
            &self.msgs_in.values,
            theme,
        );
        render_metric_card(
            frame,
            card_cols[1],
            "Msgs Out/s",
            &format_rate(self.msgs_out.last()),
            &self.msgs_out.values,
            theme,
        );
        render_metric_card(
            frame,
            card_cols[2],
            "Bytes In/s",
            &format_bytes_rate(self.bytes_in.last()),
            &self.bytes_in.values,
            theme,
        );
        render_metric_card(
            frame,
            card_cols[3],
            "Bytes Out/s",
            &format_bytes_rate(self.bytes_out.last()),
            &self.bytes_out.values,
            theme,
        );
        render_metric_card(
            frame,
            card_cols[4],
            "RTT",
            &rtt_label,
            &self.rtt_us.values,
            theme,
        );

        // Row 2: Throughput graph (left 70%) + Server & JetStream (right 30%)
        let row2_cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(68), Constraint::Percentage(32)])
            .split(rows[1]);

        let graph_block = Block::default()
            .title(" Message Throughput ")
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.panel_border))
            .style(Style::default().bg(theme.colors.bg));
        let graph_inner = graph_block.inner(row2_cols[0]);
        frame.render_widget(graph_block, row2_cols[0]);

        let w = (graph_inner.width as usize).saturating_sub(14).max(10);
        let in_spark = mini_sparkline(&self.msgs_in.values, w);
        let out_spark = mini_sparkline(&self.msgs_out.values, w);
        let graph_lines = vec![
            Line::from(vec![
                Span::styled(
                    "  ● In msgs/s   ",
                    Style::default().fg(theme.colors.healthy),
                ),
                Span::styled(
                    format!("{:.1}/s", self.msgs_in.last()),
                    Style::default()
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::raw("    "),
                Span::styled(in_spark, Style::default().fg(theme.colors.healthy)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(
                    "  ● Out msgs/s  ",
                    Style::default().fg(theme.colors.warning),
                ),
                Span::styled(
                    format!("{:.1}/s", self.msgs_out.last()),
                    Style::default()
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::raw("    "),
                Span::styled(out_spark, Style::default().fg(theme.colors.warning)),
            ]),
        ];
        frame.render_widget(Paragraph::new(graph_lines), graph_inner);

        let right_rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(row2_cols[1]);

        self.render_server_panel(frame, right_rows[0], theme);
        self.render_jetstream_panel(frame, right_rows[1], theme);

        // Row 3: Per-Stream Messages (left 50%) + Advisories (right 50%)
        let row3_cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(rows[2]);

        self.render_stream_chart(frame, row3_cols[0], theme);
        self.render_advisories(frame, row3_cols[1], theme);
    }

    fn render_server_panel(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let block = Block::default()
            .title(" Server ")
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.panel_border))
            .style(Style::default().bg(theme.colors.bg));
        let dim = Style::default().fg(theme.colors.fg_dim);
        let acc = Style::default().fg(theme.colors.accent);
        let srv = &self.server;
        let tls_tag = if srv.tls { "(TLS)" } else { "(plain)" };
        let name = if srv.name.is_empty() {
            &srv.id
        } else {
            &srv.name
        };

        let mut lines = vec![
            Line::from(vec![
                Span::styled("Status:  ", dim),
                Span::styled("Connected ", Style::default().fg(theme.colors.healthy)),
                Span::styled(tls_tag, dim),
            ]),
            Line::from(vec![
                Span::styled("Server:  ", dim),
                Span::styled(name, acc),
            ]),
            Line::from(vec![
                Span::styled("Version: ", dim),
                Span::styled(&srv.version, acc),
            ]),
        ];
        if !srv.cluster.is_empty() {
            lines.push(Line::from(vec![
                Span::styled("Cluster: ", dim),
                Span::styled(&srv.cluster, acc),
            ]));
        }
        lines.push(Line::from(vec![
            Span::styled("Payload: ", dim),
            Span::styled(format_bytes(srv.max_payload.max(0) as u64), acc),
        ]));
        frame.render_widget(Paragraph::new(lines).block(block), area);
    }

    fn render_jetstream_panel(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let block = Block::default()
            .title(" JetStream ")
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.panel_border))
            .style(Style::default().bg(theme.colors.bg));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        if !self.js_available {
            frame.render_widget(
                Paragraph::new("JetStream disabled")
                    .style(Style::default().fg(theme.colors.fg_dim)),
                inner,
            );
            return;
        }

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(1),
            ])
            .split(inner);

        let mem_ratio = if self.account.limits.max_memory > 0 {
            ((self.account.memory as f64) / (self.account.limits.max_memory as f64)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mem_label = if self.account.limits.max_memory > 0 {
            format!(
                "Memory {} / {}",
                format_bytes(self.account.memory),
                format_bytes(self.account.limits.max_memory as u64)
            )
        } else {
            format!("Memory {} / unlimited", format_bytes(self.account.memory))
        };
        frame.render_widget(
            Gauge::default()
                .gauge_style(Style::default().fg(theme.colors.accent))
                .label(mem_label)
                .ratio(mem_ratio),
            chunks[0],
        );

        let store_ratio = if self.account.limits.max_store > 0 {
            ((self.account.store as f64) / (self.account.limits.max_store as f64)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let store_label = if self.account.limits.max_store > 0 {
            format!(
                "Store {} / {}",
                format_bytes(self.account.store),
                format_bytes(self.account.limits.max_store as u64)
            )
        } else {
            format!("Store {} / unlimited", format_bytes(self.account.store))
        };
        frame.render_widget(
            Gauge::default()
                .gauge_style(Style::default().fg(theme.colors.healthy))
                .label(store_label)
                .ratio(store_ratio),
            chunks[1],
        );

        let dim = Style::default().fg(theme.colors.fg_dim);
        let acc = Style::default().fg(theme.colors.accent);
        let summary = vec![
            Line::from(vec![
                Span::styled("Streams: ", dim),
                Span::styled(format!("{}", self.account.streams), acc),
                Span::styled("  Consumers: ", dim),
                Span::styled(format!("{}", self.account.consumers), acc),
            ]),
            Line::from(vec![
                Span::styled("API:     ", dim),
                Span::styled(
                    format!(
                        "{} / {} err",
                        self.account.api.total, self.account.api.errors
                    ),
                    acc,
                ),
            ]),
        ];
        frame.render_widget(Paragraph::new(summary), chunks[2]);
    }

    fn render_stream_chart(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let block = Block::default()
            .title(" Per-Stream Messages ")
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.panel_border))
            .style(Style::default().bg(theme.colors.bg));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let max_val = self
            .stream_counts
            .iter()
            .map(|(_, c)| *c)
            .max()
            .unwrap_or(1)
            .max(1);
        let bar_max_w = (inner.width as usize).saturating_sub(26).max(4);

        let lines: Vec<Line> = self
            .stream_counts
            .iter()
            .take(inner.height as usize)
            .map(|(name, count)| {
                let filled = (((*count as f64) / (max_val as f64)) * (bar_max_w as f64)) as usize;
                let bar = "█".repeat(filled.max(usize::from(*count > 0)));
                Line::from(vec![
                    Span::styled(format!("{name:<15} "), Style::default().fg(theme.colors.fg)),
                    Span::styled(bar, Style::default().fg(theme.colors.accent)),
                    Span::styled(
                        format!(" {}", format_number(*count)),
                        Style::default().fg(theme.colors.fg_dim),
                    ),
                ])
            })
            .collect();

        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn render_advisories(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let block = Block::default()
            .title(" Advisories ")
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.panel_border))
            .style(Style::default().bg(theme.colors.bg));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        if self.advisories.is_empty() {
            frame.render_widget(
                Paragraph::new("No advisories received")
                    .style(Style::default().fg(theme.colors.fg_dim)),
                inner,
            );
            return;
        }

        let lines: Vec<Line> = self
            .advisories
            .iter()
            .rev()
            .take(inner.height as usize)
            .map(|adv| {
                let ts = adv.timestamp.format("%H:%M:%S").to_string();
                let target = if adv.consumer.is_empty() {
                    adv.stream.clone()
                } else {
                    format!("{} > {}", adv.stream, adv.consumer)
                };
                Line::from(vec![
                    Span::styled(format!("{ts} "), Style::default().fg(theme.colors.fg_dim)),
                    Span::styled(
                        format!("{} ", adv.advisory_type),
                        Style::default().fg(theme.colors.warning),
                    ),
                    Span::styled(target, Style::default().fg(theme.colors.fg_dim)),
                ])
            })
            .collect();

        frame.render_widget(Paragraph::new(lines), inner);
    }
}

fn render_metric_card(
    frame: &mut Frame,
    area: Rect,
    label: &str,
    value: &str,
    history: &[f64],
    theme: &ParsedTheme,
) {
    let block = Block::default()
        .title(format!(" {label} "))
        .title_style(Style::default().fg(theme.colors.fg_dim))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.colors.panel_border))
        .style(Style::default().bg(theme.colors.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let spark_w = (inner.width as usize).saturating_sub(2).max(1);
    let spark = mini_sparkline(history, spark_w);
    let lines = vec![
        Line::from(Span::styled(
            format!(" {value}"),
            Style::default()
                .fg(theme.colors.accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!(" {spark}"),
            Style::default().fg(theme.colors.accent_dim),
        )),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}
