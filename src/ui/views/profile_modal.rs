//! Connection Profile Selector (`ProfileModal`) and Profile Editor (`ProfileFormModal`).

use crossterm::event::{KeyCode, KeyEvent};
use galaxy_tui_core::{ParsedTheme, TableNavState, centered_fixed_rect};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Cell, Clear, Row, Table};

use crate::config::{Config, ConnectionConfig, TLSConfig};
use crate::ui::views::create_forms::{FormField, FormFieldKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileModalEvent {
    Switch(String),
    New,
    Edit(String),
    Delete(String),
    Close,
}

/// Modal displaying saved connection profiles (`ProfileModal` in `profile_modal.go`).
#[derive(Debug, Clone)]
pub struct ProfileModal {
    pub profiles: Vec<(String, String)>,
    pub active: String,
    pub nav: TableNavState,
}

impl ProfileModal {
    pub fn from_config(cfg: &Config) -> Self {
        let names = cfg.list_profiles();
        let mut profiles = Vec::with_capacity(names.len());
        for name in names {
            let url = cfg.get_profile(&name).map(|p| p.url).unwrap_or_default();
            profiles.push((name, url));
        }
        let len = profiles.len();
        Self {
            profiles,
            active: cfg.active_profile.clone(),
            nav: TableNavState::new(len),
        }
    }

    pub fn selected_name(&self) -> Option<&str> {
        self.profiles
            .get(self.nav.selected)
            .map(|(name, _)| name.as_str())
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<ProfileModalEvent> {
        match event.code {
            KeyCode::Enter => self
                .selected_name()
                .map(|n| ProfileModalEvent::Switch(n.to_string())),
            KeyCode::Esc | KeyCode::Char('q') => Some(ProfileModalEvent::Close),
            KeyCode::Char('n') => Some(ProfileModalEvent::New),
            KeyCode::Char('e') => self
                .selected_name()
                .map(|n| ProfileModalEvent::Edit(n.to_string())),
            KeyCode::Char('d') => self
                .selected_name()
                .map(|n| ProfileModalEvent::Delete(n.to_string())),
            _ => {
                self.nav.handle_key(event);
                None
            }
        }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let modal_area = centered_fixed_rect(60, 15, area);
        frame.render_widget(Clear, modal_area);

        let header = Row::new(vec![
            Cell::from(""),
            Cell::from("PROFILE"),
            Cell::from("SERVER"),
        ])
        .style(
            Style::default()
                .fg(theme.colors.table_header)
                .add_modifier(Modifier::BOLD),
        );

        let rows: Vec<Row> = self
            .profiles
            .iter()
            .enumerate()
            .map(|(idx, (name, url))| {
                let marker = if name == &self.active { "●" } else { " " };
                let server = if url.len() > 30 {
                    format!("{}...", &url[..27])
                } else {
                    url.clone()
                };
                let row_style = if idx == self.nav.selected {
                    Style::default()
                        .bg(theme.colors.highlight)
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.colors.fg)
                };
                Row::new(vec![
                    Cell::from(marker).style(Style::default().fg(theme.colors.accent)),
                    Cell::from(name.clone()),
                    Cell::from(server).style(Style::default().fg(theme.colors.fg_dim)),
                ])
                .style(row_style)
            })
            .collect();

        let block = Block::default()
            .title(" Connection Profiles (<Enter> Switch, <n> New, <e> Edit, <d> Delete) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.accent))
            .style(Style::default().bg(theme.colors.bg_light));

        let table = Table::new(
            rows,
            [
                Constraint::Length(3),
                Constraint::Length(20),
                Constraint::Min(25),
            ],
        )
        .header(header)
        .block(block);

        frame.render_widget(table, modal_area);
    }
}

/// Modal form for creating or editing a connection profile (`ProfileForm` in `profile_modal.go`).
#[derive(Debug, Clone)]
pub struct ProfileFormModal {
    pub is_edit: bool,
    pub edit_name: String,
    pub fields: Vec<FormField>,
    pub focused_idx: usize,
}

impl ProfileFormModal {
    pub fn new(name: &str, cfg: &ConnectionConfig, is_edit: bool) -> Self {
        let server_url = if cfg.url.is_empty() {
            "nats://localhost:4222"
        } else {
            &cfg.url
        };
        let mut fields = Vec::new();
        if !is_edit {
            fields.push(FormField::text("name", "Profile Name", name, "my-profile"));
        }
        fields.push(FormField::text(
            "url",
            "Server URL",
            server_url,
            "nats://localhost:4222",
        ));
        fields.push(FormField::text("domain", "Domain", &cfg.domain, "optional"));
        fields.push(FormField::text(
            "credentials",
            "Credentials File",
            &cfg.credentials,
            "/path/to/creds",
        ));
        fields.push(FormField::text("token", "Token", &cfg.token, "optional"));
        fields.push(FormField::text("user", "User", &cfg.user, "optional"));
        fields.push(FormField {
            key: "password".to_string(),
            label: "Password".to_string(),
            value: cfg.password.clone(),
            placeholder: String::new(),
            kind: FormFieldKind::Password,
            read_only: false,
        });
        fields.push(FormField::text(
            "nkey",
            "NKey File",
            &cfg.nkey,
            "/path/to/nkey",
        ));
        fields.push(FormField::text(
            "tls_cert",
            "TLS Cert",
            &cfg.tls.cert,
            "/path/to/cert",
        ));
        fields.push(FormField::text(
            "tls_key",
            "TLS Key",
            &cfg.tls.key,
            "/path/to/key",
        ));
        fields.push(FormField::text(
            "tls_ca",
            "TLS CA",
            &cfg.tls.ca,
            "/path/to/ca",
        ));

        Self {
            is_edit,
            edit_name: name.to_string(),
            fields,
            focused_idx: 0,
        }
    }

    pub fn build_profile(&self) -> (String, ConnectionConfig) {
        let get = |k: &str| -> String {
            self.fields
                .iter()
                .find(|f| f.key == k)
                .map(|f| f.value.clone())
                .unwrap_or_default()
        };
        let save_name = if self.is_edit {
            self.edit_name.clone()
        } else {
            get("name")
        };
        let cfg = ConnectionConfig {
            url: get("url"),
            domain: get("domain"),
            credentials: get("credentials"),
            token: get("token"),
            user: get("user"),
            password: get("password"),
            nkey: get("nkey"),
            tls: TLSConfig {
                cert: get("tls_cert"),
                key: get("tls_key"),
                ca: get("tls_ca"),
                server_name: String::new(),
                skip_verify: false,
            },
            commands: Default::default(),
        };
        (save_name, cfg)
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<bool> {
        match event.code {
            KeyCode::Esc => return Some(false),
            KeyCode::Enter => return Some(true),
            KeyCode::Tab | KeyCode::Down => {
                if !self.fields.is_empty() {
                    self.focused_idx = (self.focused_idx + 1) % self.fields.len();
                }
                return None;
            }
            KeyCode::BackTab | KeyCode::Up => {
                if !self.fields.is_empty() {
                    self.focused_idx =
                        (self.focused_idx + self.fields.len() - 1) % self.fields.len();
                }
                return None;
            }
            KeyCode::Backspace => {
                if let Some(f) = self.fields.get_mut(self.focused_idx) {
                    f.value.pop();
                }
            }
            KeyCode::Char(c) => {
                if let Some(f) = self.fields.get_mut(self.focused_idx) {
                    f.value.push(c);
                }
            }
            _ => {}
        }
        None
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let title = if self.is_edit {
            format!("Edit Profile: {}", self.edit_name)
        } else {
            "New Profile".to_string()
        };
        let modal = crate::ui::views::create_forms::FormModal {
            title,
            width: 70,
            height: 20,
            fields: self.fields.clone(),
            focused_idx: self.focused_idx,
            kind: crate::ui::views::create_forms::FormKind::CreateStream,
            error: None,
        };
        modal.render(frame, area, theme);
    }
}
