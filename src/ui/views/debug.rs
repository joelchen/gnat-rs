//! Debug Info screen (`DebugScreen` in `debug.go`) with environment report, ASCII rat (`PONS`),
//! and GitHub issue template generator.

use std::env;

use crossterm::event::{KeyCode, KeyEvent};
use galaxy_tui_core::{KeyHint, ParsedTheme};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::clipboard;
use crate::config::{Config, config_path};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const PONS: &str = r#"
               _                       __
              /   \                  /      \
             '      \              /          \
            |       |Oo          o|            |
            \    \  |OOOo......oOO|   /        |
             \    \\OOOOOOOOOOOOOOO\//        /
               \ _o\OOOOOOOOOOOOOOOO//. ___ /
           ______OOOOOOOOOOOOOOOOOOOOOOOo.___
            --- OO'* *OOOOOOOOOO'*   OOOOO--
                OO.   OOOOOOOOO'    .OOOOO o
                \OOOooOOOOOOOOOooooOOOOOO'OOOo
              .OO "OOOOOOOOOOOOOOOOOOOO"OOOOOOOo
          __ OOOOOOOOOOOOOOOOOOOOOO"OOOOOOOOOOOOo
         ___OOOOOOOO_"OOOOOOOOOOO"_OOOOOOOOOOOOOOOO
           OOOOO^OOOO0-(____)/OOOOOOOOOOOOO^OOOOOO
           OOOOO OO000/00||00\000000OOOOOOOO OOOOOO
           OOOOO O0000000000000000 ppppoooooOOOOOO
            OOOOO 0000000000000000 QQQQ "OOOOOOO"
            o"OOOO 000000000000000oooooOOoooooooO'
            OOo"OOOO.00000000000000000000OOOOOOOO'
           OOOOOO QQQQ 0000000000000000000OOOOOOO
          OOOOOO00eeee00000000000000000000OOOOOOOO.
         OOOOOOOO000000000000000000000000OOOOOOOOOO
         OOOOOOOOO00000000000000000000000OOOOOOOOOO
          OOOOOOOOO000000000000000000000OOOOOOOOOOO
           "OOOOOOOO0000000000000000000OOOOOOOOOOO'
             "OOOOOOO00000000000000000OOOOOOOOOO"
  .ooooOOOOOOOo"OOOOOOO000000000000OOOOOOOOOOO"
.OOO"""""""""".oOOOOOOOOOOOOOOOOOOOOOOOOOOOOo
OOO         QQQQO"'                      "QQQQ
OOO
 OOo.
  "OOOOOOOOOOOOoooooooo....
"#;

/// Environment and connection debug information (`DebugData` in `debug.go`).
#[derive(Debug, Clone)]
pub struct DebugData {
    pub version: String,
    pub commit: String,
    pub build_date: String,
    pub os: String,
    pub arch: String,
    pub rust_version: String,
    pub terminal_cols: u16,
    pub terminal_rows: u16,
    pub term: String,
    pub color_term: String,
    pub term_program: String,
    pub color_space: String,
    pub config_path: String,
    pub theme_name: String,
    pub profile_name: String,
    pub server_address: String,
    pub tls_enabled: bool,
    pub tls_cert_path: String,
    pub tls_key_path: String,
    pub tls_ca_path: String,
    pub domain: String,
    pub credentials: String,
}

impl DebugData {
    pub fn collect(cfg: &Config, live_server_url: &str) -> Self {
        let (profile_name, profile_cfg) = cfg.get_active_profile();
        let expanded = profile_cfg.expand_env();
        let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
        let server_address = if expanded.url.is_empty() {
            live_server_url.to_string()
        } else {
            expanded.url.clone()
        };

        Self {
            version: VERSION.to_string(),
            commit: option_env!("GNAT_GIT_COMMIT").unwrap_or("dev").to_string(),
            build_date: option_env!("GNAT_BUILD_DATE").unwrap_or("2026").to_string(),
            os: env::consts::OS.to_string(),
            arch: env::consts::ARCH.to_string(),
            rust_version: "rustc 1.85+ (edition 2024)".to_string(),
            terminal_cols: cols,
            terminal_rows: rows,
            term: env::var("TERM").unwrap_or_default(),
            color_term: env::var("COLORTERM").unwrap_or_default(),
            term_program: env::var("TERM_PROGRAM").unwrap_or_default(),
            color_space: env::var("ITERM_PROFILE").unwrap_or_default(),
            config_path: config_path().display().to_string(),
            theme_name: cfg.theme.clone(),
            profile_name,
            server_address,
            tls_enabled: !expanded.tls.cert.is_empty() || !expanded.tls.ca.is_empty(),
            tls_cert_path: redact_path(&expanded.tls.cert),
            tls_key_path: redact_path(&expanded.tls.key),
            tls_ca_path: redact_path(&expanded.tls.ca),
            domain: expanded.domain,
            credentials: redact_path(&expanded.credentials),
        }
    }
}

fn value_or_dash(s: &str) -> &str {
    if s.is_empty() { "-" } else { s }
}

fn redact_path(s: &str) -> String {
    if s.is_empty() {
        String::new()
    } else {
        "(set)".to_string()
    }
}

/// Debug view displaying system, terminal, config, and profile diagnostics (`DebugScreen` in `debug.go`).
#[derive(Debug, Clone)]
pub struct DebugScreenView {
    pub data: DebugData,
    pub scroll: usize,
}

impl DebugScreenView {
    pub fn new(data: DebugData) -> Self {
        Self { data, scroll: 0 }
    }

    pub fn name(&self) -> &'static str {
        "Debug"
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("y", "Yank report"),
            KeyHint::new("Y", "Yank issue"),
            KeyHint::new("Esc", "Back"),
        ]
    }

    /// Generates a plain text debug report (`GeneratePlainReport` in `debug.go`).
    pub fn generate_plain_report(&self) -> String {
        let d = &self.data;
        let tls_str = if d.tls_enabled { "enabled" } else { "disabled" };
        format!(
            "=== Gnat Debug Info ===\n\n\
             VERSION\n  gnat: {}\n  commit: {}\n  built: {}\n\n\
             SYSTEM\n  os: {}\n  arch: {}\n  rust: {}\n\n\
             TERMINAL\n  size: {}x{}\n  term: {}\n  colorterm: {}\n  term_program: {}\n  color_space: {}\n\n\
             CONFIG\n  path: {}\n  theme: {}\n\n\
             PROFILE\n  active: {}\n  address: {}\n  domain: {}\n  credentials: {}\n  tls: {}\n",
            d.version,
            value_or_dash(&d.commit),
            value_or_dash(&d.build_date),
            d.os,
            d.arch,
            d.rust_version,
            d.terminal_cols,
            d.terminal_rows,
            value_or_dash(&d.term),
            value_or_dash(&d.color_term),
            value_or_dash(&d.term_program),
            value_or_dash(&d.color_space),
            d.config_path,
            d.theme_name,
            value_or_dash(&d.profile_name),
            value_or_dash(&d.server_address),
            value_or_dash(&d.domain),
            value_or_dash(&d.credentials),
            tls_str
        )
    }

    /// Generates a GitHub issue template with embedded debug report (`GenerateIssueTemplate` in `debug.go`).
    pub fn generate_issue_template(&self) -> String {
        format!(
            "## Bug Report\n\n\
             ### Description\n\
             <!-- Describe what happened -->\n\n\
             ### Expected Behavior\n\
             <!-- What did you expect to happen? -->\n\n\
             ### Steps to Reproduce\n\
             1. \n2. \n3. \n\n\
             ### Environment\n\
             ```\n{}```\n",
            self.generate_plain_report()
        )
    }

    /// Handles keyboard input. Returns an optional toast message when yanking.
    pub fn handle_key(&mut self, event: KeyEvent) -> Option<String> {
        match event.code {
            KeyCode::Char('y') => {
                let report = self.generate_plain_report();
                let _ = clipboard::copy(&report);
                Some("Report copied to clipboard!".to_string())
            }
            KeyCode::Char('Y') => {
                let tmpl = self.generate_issue_template();
                let _ = clipboard::copy(&tmpl);
                Some("Issue template copied to clipboard!".to_string())
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.scroll = self.scroll.saturating_add(1);
                None
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.scroll = self.scroll.saturating_sub(1);
                None
            }
            _ => None,
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let block = Block::default()
            .title(" 󰋔 Debug Info ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.panel_border))
            .style(Style::default().bg(theme.colors.bg));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(30), Constraint::Length(55)])
            .split(inner);

        let d = &self.data;
        let sec = Style::default()
            .fg(theme.colors.accent)
            .add_modifier(Modifier::BOLD);
        let dim = Style::default().fg(theme.colors.fg_dim);
        let fg = Style::default().fg(theme.colors.fg);

        let left_lines = vec![
            Line::from(Span::styled("VERSION", sec)),
            Line::from(vec![
                Span::styled("  gnat:    ", dim),
                Span::styled(&d.version, fg),
            ]),
            Line::from(vec![
                Span::styled("  commit:  ", dim),
                Span::styled(value_or_dash(&d.commit), fg),
            ]),
            Line::from(vec![
                Span::styled("  built:   ", dim),
                Span::styled(value_or_dash(&d.build_date), fg),
            ]),
            Line::from(""),
            Line::from(Span::styled("SYSTEM", sec)),
            Line::from(vec![
                Span::styled("  os:      ", dim),
                Span::styled(&d.os, fg),
            ]),
            Line::from(vec![
                Span::styled("  arch:    ", dim),
                Span::styled(&d.arch, fg),
            ]),
            Line::from(vec![
                Span::styled("  rust:    ", dim),
                Span::styled(&d.rust_version, fg),
            ]),
            Line::from(""),
            Line::from(Span::styled("TERMINAL", sec)),
            Line::from(vec![
                Span::styled("  size:         ", dim),
                Span::styled(format!("{}x{}", d.terminal_cols, d.terminal_rows), fg),
            ]),
            Line::from(vec![
                Span::styled("  term:         ", dim),
                Span::styled(value_or_dash(&d.term), fg),
            ]),
            Line::from(vec![
                Span::styled("  colorterm:    ", dim),
                Span::styled(value_or_dash(&d.color_term), fg),
            ]),
            Line::from(vec![
                Span::styled("  term_program: ", dim),
                Span::styled(value_or_dash(&d.term_program), fg),
            ]),
            Line::from(""),
            Line::from(Span::styled("CONFIG", sec)),
            Line::from(vec![
                Span::styled("  path:   ", dim),
                Span::styled(&d.config_path, fg),
            ]),
            Line::from(vec![
                Span::styled("  theme:  ", dim),
                Span::styled(&d.theme_name, fg),
            ]),
            Line::from(""),
            Line::from(Span::styled("PROFILE", sec)),
            Line::from(vec![
                Span::styled("  active:      ", dim),
                Span::styled(value_or_dash(&d.profile_name), fg),
            ]),
            Line::from(vec![
                Span::styled("  address:     ", dim),
                Span::styled(value_or_dash(&d.server_address), fg),
            ]),
            Line::from(vec![
                Span::styled("  domain:      ", dim),
                Span::styled(value_or_dash(&d.domain), fg),
            ]),
            Line::from(vec![
                Span::styled("  credentials: ", dim),
                Span::styled(value_or_dash(&d.credentials), fg),
            ]),
            Line::from(vec![
                Span::styled("  tls:         ", dim),
                if d.tls_enabled {
                    Span::styled("enabled", Style::default().fg(theme.colors.healthy))
                } else {
                    Span::styled("disabled", Style::default().fg(theme.colors.warning))
                },
            ]),
        ];

        frame.render_widget(Paragraph::new(left_lines), cols[0]);

        let mut right_lines: Vec<Line> = PONS
            .lines()
            .map(|l| Line::from(Span::styled(l, dim)))
            .collect();
        right_lines.push(Line::from(Span::styled("I'm sorry 󰋔", sec)));
        right_lines.push(Line::from(Span::styled(
            "This information helps me debug and solve issues faster",
            dim,
        )));
        right_lines.push(Line::from(""));
        right_lines.push(Line::from(vec![
            Span::styled("y ", sec),
            Span::styled("yank report", fg),
        ]));
        right_lines.push(Line::from(vec![
            Span::styled("Y ", sec),
            Span::styled("yank issue template", fg),
        ]));
        frame.render_widget(Paragraph::new(right_lines), cols[1]);
    }
}
