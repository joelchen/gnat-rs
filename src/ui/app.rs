//! Main application controller (`App` in `internal/view/app.go`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use galaxy_tui_core::{
    CommandBarState, KeyHint, ParsedTheme, THEME_NAMES, TableNavState, centered_fixed_rect,
    render_key_hints, resolve_theme,
};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table};
use tokio::sync::mpsc;

use crate::clipboard;
use crate::command::{self, CommandContext, expand_cmd, inject_connection_flags, split_args};
use crate::config::{Bookmark, CommandConfig, CommandOutputType, Config, ConnectionConfig};
use crate::eval::{format_bytes, format_json_pretty, format_number};
use crate::logger;
use crate::nats::{
    AccountInfo, Advisory, KVWatcher, LiveMessage, Provider, RequestResponse, StreamConfig,
    Subscription,
};
use crate::ui::preview::ScrollableDiffViewer;
use crate::ui::views::{
    BROWSER_PAGE_BYTES, BROWSER_PAGE_MSGS, CommandOutputView, ConfirmAction, ConfirmDeleteModal,
    ConfirmModal, ConsumerDetailEvent, ConsumerDetailView, ConsumerLagEvent, ConsumerLagView,
    ConsumerListEvent, ConsumerListView, DashboardEvent, DashboardView, DebugData, DebugScreenView,
    FinderItem, FinderTarget, FormKind, FormModal, GlobalFinderModal, KvDetailEvent, KvDetailView,
    KvHistoryModal, KvListEvent, KvListView, KvWatchView, KvWatchViewEvent, MessageBrowserEvent,
    MessageBrowserView, MessageMonitorEvent, MessageMonitorView, ObjectDetailEvent,
    ObjectDetailView, ObjectListEvent, ObjectListView, PlaygroundEvent, PlaygroundView,
    ProfileFormModal, ProfileModal, ProfileModalEvent, RequestEntry, RequestReplyEvent,
    RequestReplyView, StreamDetailEvent, StreamDetailView, StreamListEvent, StreamListView,
    SubjectBreakdownModal, SubjectExplorerEvent, SubjectExplorerView, build_consumer_config,
    build_kv_config, build_object_store_config, build_stream_config,
};

pub const BUILTIN_COMMANDS: &[&str] = &[
    "streams",
    "s",
    "kv",
    "k",
    "objects",
    "obj",
    "o",
    "dashboard",
    "dash",
    "d",
    "monitor",
    "mon",
    "m",
    "lag",
    "cl",
    "request",
    "req",
    "subjects",
    "subj",
    "playground",
    "play",
    "stream",
    "consumer",
    "watch",
    "purge",
    "pub",
    "get",
    "import",
    "bookmarks",
    "bm",
    "debug",
    "info",
    "profile",
    "quit",
    "q",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Error,
    Info,
    Warning,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub kind: ToastKind,
    pub message: String,
    pub created: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SubPromptKind {
    #[default]
    None,
    Command,
    Filter,
    JqFilter,
    PipelineFilter,
}

#[derive(Debug, Clone)]
pub struct ThemeSelectorModal {
    pub themes: Vec<String>,
    pub original_theme: String,
    pub nav: TableNavState,
}

impl ThemeSelectorModal {
    pub fn new(current_theme: &str) -> Self {
        let themes: Vec<String> = THEME_NAMES.iter().map(|s| (*s).to_string()).collect();
        let selected = themes.iter().position(|t| t == current_theme).unwrap_or(0);
        let mut nav = TableNavState::new(themes.len());
        nav.selected = selected;
        Self {
            themes,
            original_theme: current_theme.to_string(),
            nav,
        }
    }

    pub fn current_selection(&self) -> &str {
        self.themes
            .get(self.nav.selected)
            .map(String::as_str)
            .unwrap_or(galaxy_tui_core::DEFAULT_THEME)
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let modal_area = centered_fixed_rect(50, 20, area);
        frame.render_widget(Clear, modal_area);

        let rows: Vec<Row> = self
            .themes
            .iter()
            .enumerate()
            .map(|(idx, name)| {
                let marker = if name == &self.original_theme {
                    "● "
                } else {
                    "  "
                };
                let style = if idx == self.nav.selected {
                    Style::default()
                        .bg(theme.colors.highlight)
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.colors.fg)
                };
                Row::new(vec![Cell::from(format!("{marker}{name}"))]).style(style)
            })
            .collect();

        let block = Block::default()
            .title(" Select Theme (<j/k> Preview, <Enter> Save, <Esc> Cancel) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.accent))
            .style(Style::default().bg(theme.colors.bg_light));

        let table = Table::new(rows, [Constraint::Min(30)]).block(block);
        frame.render_widget(table, modal_area);
    }
}

#[derive(Debug, Clone)]
pub struct HelpModal {
    pub scroll: usize,
    pub lines: Vec<(String, String)>,
}

impl HelpModal {
    pub fn build(cfg: &Config, active_profile: &str) -> Self {
        let mut lines = vec![
            ("--- Global ---".to_string(), String::new()),
            ("1-7".to_string(), "Quick-jump tabs".to_string()),
            ("?".to_string(), "Show this help".to_string()),
            ("!".to_string(), "Debug info".to_string()),
            ("T".to_string(), "Select theme (26 themes)".to_string()),
            ("P".to_string(), "Switch profile".to_string()),
            ("Ctrl+P".to_string(), "Fuzzy finder".to_string()),
            ("B".to_string(), "Bookmark current".to_string()),
            (":".to_string(), "Command bar".to_string()),
            ("Esc".to_string(), "Go back / Cancel".to_string()),
            ("q".to_string(), "Quit".to_string()),
            ("--- Navigation ---".to_string(), String::new()),
            ("j/k".to_string(), "Move down/up".to_string()),
            ("Enter".to_string(), "Select / View details".to_string()),
            ("Tab".to_string(), "Switch panes".to_string()),
            ("Ctrl+←/→".to_string(), "Resize panes".to_string()),
            ("--- Dashboard ---".to_string(), String::new()),
            ("s".to_string(), "Go to Streams".to_string()),
            ("k".to_string(), "Go to KV Stores".to_string()),
            ("o".to_string(), "Go to Object Stores".to_string()),
            ("m".to_string(), "Go to Message Monitor".to_string()),
            ("r".to_string(), "Refresh data".to_string()),
            ("--- List Views ---".to_string(), String::new()),
            ("/".to_string(), "Filter / Search".to_string()),
            ("c".to_string(), "Create new".to_string()),
            ("e".to_string(), "Edit selected".to_string()),
            ("d".to_string(), "Delete selected".to_string()),
            ("y".to_string(), "Yank to clipboard".to_string()),
            ("Space".to_string(), "Toggle select".to_string()),
            ("D".to_string(), "Bulk delete selected".to_string()),
            ("--- Message Views ---".to_string(), String::new()),
            ("f".to_string(), "JSON path filter (jq-like)".to_string()),
            (
                "F".to_string(),
                "Pipeline (.field | select | map | sort)".to_string(),
            ),
            ("--- Commands (: mode) ---".to_string(), String::new()),
            ("streams / s".to_string(), "Go to Streams".to_string()),
            ("kv / k".to_string(), "Go to KV Stores".to_string()),
            ("objects / o".to_string(), "Go to Object Stores".to_string()),
            ("dashboard / d".to_string(), "Go to Dashboard".to_string()),
            (
                "monitor / m".to_string(),
                "Go to Message Monitor".to_string(),
            ),
            ("lag / cl".to_string(), "Consumer Lag Dashboard".to_string()),
            (
                "request / req".to_string(),
                "Request/Reply Tester".to_string(),
            ),
            (
                "subjects / subj".to_string(),
                "Subject Explorer".to_string(),
            ),
            (
                "playground / play".to_string(),
                "Pub/Sub Playground".to_string(),
            ),
        ];

        let user_cmds = cfg.get_merged_commands(active_profile);
        if !user_cmds.is_empty() {
            lines.push(("--- Custom Commands ---".to_string(), String::new()));
            for (name, c) in user_cmds {
                let desc = if c.description.is_empty() {
                    c.cmd
                } else {
                    c.description
                };
                lines.push((name, desc));
            }
        }

        Self { scroll: 0, lines }
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let modal_area = centered_fixed_rect(76, 28, area);
        frame.render_widget(Clear, modal_area);

        let rendered: Vec<Line> = self
            .lines
            .iter()
            .skip(self.scroll)
            .map(|(k, desc)| {
                if desc.is_empty() {
                    Line::from(Span::styled(
                        format!("  {k}"),
                        Style::default()
                            .fg(theme.colors.accent)
                            .add_modifier(Modifier::BOLD),
                    ))
                } else {
                    Line::from(vec![
                        Span::styled(
                            format!("  {k:<20} "),
                            Style::default()
                                .fg(theme.colors.key)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(desc.clone(), Style::default().fg(theme.colors.fg)),
                    ])
                }
            })
            .collect();

        let block = Block::default()
            .title(" Help — gnat by getgalaxy.io (<j/k> Scroll, <Esc> Close) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.accent))
            .style(Style::default().bg(theme.colors.bg_light));

        frame.render_widget(Paragraph::new(rendered).block(block), modal_area);
    }
}

#[derive(Debug, Clone)]
pub enum ActiveView {
    Dashboard(DashboardView),
    Streams(StreamListView),
    StreamDetail(StreamDetailView),
    Consumers(ConsumerListView),
    ConsumerDetail(ConsumerDetailView),
    ConsumerLag(ConsumerLagView),
    KvStores(KvListView),
    KvDetail(KvDetailView),
    KvWatch(KvWatchView),
    ObjectStores(ObjectListView),
    ObjectDetail(ObjectDetailView),
    MessageBrowser(MessageBrowserView),
    MessageMonitor(MessageMonitorView),
    RequestReply(RequestReplyView),
    SubjectExplorer(SubjectExplorerView),
    Playground(PlaygroundView),
    CommandOutput(CommandOutputView),
    Debug(DebugScreenView),
}

impl ActiveView {
    pub fn name(&self) -> String {
        match self {
            Self::Dashboard(v) => v.name().to_string(),
            Self::Streams(v) => v.name().to_string(),
            Self::StreamDetail(v) => v.name().to_string(),
            Self::Consumers(v) => v.name(),
            Self::ConsumerDetail(v) => v.name().to_string(),
            Self::ConsumerLag(v) => v.name().to_string(),
            Self::KvStores(v) => v.name().to_string(),
            Self::KvDetail(v) => v.name().to_string(),
            Self::KvWatch(v) => v.name(),
            Self::ObjectStores(v) => v.name().to_string(),
            Self::ObjectDetail(v) => v.name().to_string(),
            Self::MessageBrowser(v) => v.name(),
            Self::MessageMonitor(v) => v.name(),
            Self::RequestReply(v) => v.name().to_string(),
            Self::SubjectExplorer(v) => v.name().to_string(),
            Self::Playground(v) => v.name().to_string(),
            Self::CommandOutput(v) => v.name(),
            Self::Debug(v) => v.name().to_string(),
        }
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        match self {
            Self::Dashboard(v) => v.hints(),
            Self::Streams(v) => v.hints(),
            Self::StreamDetail(v) => v.hints(),
            Self::Consumers(v) => v.hints(),
            Self::ConsumerDetail(v) => v.hints(),
            Self::ConsumerLag(v) => v.hints(),
            Self::KvStores(v) => v.hints(),
            Self::KvDetail(v) => v.hints(),
            Self::KvWatch(v) => v.hints(),
            Self::ObjectStores(v) => v.hints(),
            Self::ObjectDetail(v) => v.hints(),
            Self::MessageBrowser(v) => v.hints(),
            Self::MessageMonitor(v) => v.hints(),
            Self::RequestReply(v) => v.hints(),
            Self::SubjectExplorer(v) => v.hints(),
            Self::Playground(v) => v.hints(),
            Self::CommandOutput(v) => v.hints(),
            Self::Debug(v) => v.hints(),
        }
    }

    pub fn command_context(&self) -> Option<CommandContext> {
        match self {
            Self::Dashboard(_) => Some(CommandContext::default()),
            Self::Streams(v) => Some(v.command_context()),
            Self::StreamDetail(v) => Some(v.command_context()),
            Self::Consumers(v) => Some(v.command_context()),
            Self::ConsumerDetail(v) => Some(v.command_context()),
            Self::KvStores(v) => Some(v.command_context()),
            Self::KvDetail(v) => Some(v.command_context()),
            Self::KvWatch(v) => Some(v.command_context()),
            Self::ObjectStores(v) => Some(v.command_context()),
            Self::ObjectDetail(v) => Some(v.command_context()),
            Self::MessageBrowser(v) => Some(v.command_context()),
            Self::MessageMonitor(v) => Some(v.command_context()),
            _ => None,
        }
    }

    pub fn is_text_input_focused(&self) -> bool {
        match self {
            Self::MessageMonitor(v) => v.subject_focused,
            Self::RequestReply(v) => v.focus_idx < 5,
            Self::Playground(v) => v.is_text_input_focused(),
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ActiveModal {
    Help(HelpModal),
    ThemeSelector(ThemeSelectorModal),
    ProfileSelector(ProfileModal),
    ProfileForm(ProfileFormModal),
    ConfirmDelete(ConfirmDeleteModal),
    Confirm(ConfirmModal),
    Form(FormModal),
    Finder(GlobalFinderModal),
    SubjectBreakdown(SubjectBreakdownModal),
    KvHistory(KvHistoryModal),
    KvDiff(ScrollableDiffViewer),
    ResponsePreview { title: String, text: String },
}

/// Top-level `gnat` TUI application controller (`App` in `internal/view/app.go`).
pub struct App {
    pub provider: Arc<dyn Provider>,
    pub cfg: Config,
    pub active_profile: String,
    pub profile_badge: String,
    pub theme: ParsedTheme,

    pub view_stack: Vec<ActiveView>,
    pub modal: Option<ActiveModal>,
    pub command_bar: CommandBarState,
    pub sub_prompt: SubPromptKind,
    pub toasts: Vec<Toast>,
    pub account_info: AccountInfo,
    pub should_quit: bool,

    pub live_msg_rx: Option<mpsc::Receiver<LiveMessage>>,
    pub live_sub: Option<Box<dyn Subscription>>,
    pub kv_watch_rx: Option<mpsc::Receiver<crate::nats::KVWatchEvent>>,
    pub kv_watcher: Option<Box<dyn KVWatcher>>,
    pub advisory_rx: Option<mpsc::Receiver<Advisory>>,
}

impl App {
    /// Creates a new `App` instance with `provider`, `cfg`, and `active_profile_name`.
    pub fn new(
        provider: Arc<dyn Provider>,
        cfg: Config,
        active_profile_name: impl Into<String>,
    ) -> Self {
        let active_profile = active_profile_name.into();
        let theme_key = if cfg.theme.is_empty() {
            galaxy_tui_core::DEFAULT_THEME
        } else {
            &cfg.theme
        };
        let theme = resolve_theme(theme_key);

        Self {
            provider,
            cfg,
            profile_badge: active_profile.clone(),
            active_profile,
            theme,
            view_stack: vec![ActiveView::Dashboard(DashboardView::new())],
            modal: None,
            command_bar: CommandBarState::default(),
            sub_prompt: SubPromptKind::None,
            toasts: Vec::new(),
            account_info: AccountInfo::default(),
            should_quit: false,
            live_msg_rx: None,
            live_sub: None,
            kv_watch_rx: None,
            kv_watcher: None,
            advisory_rx: None,
        }
    }

    /// Initializes the current view's data from the provider.
    pub async fn init_data(&mut self) {
        let (adv_tx, adv_rx) = mpsc::channel(128);
        let _ = self.provider.subscribe_advisories(adv_tx).await;
        self.advisory_rx = Some(adv_rx);
        self.refresh_metrics().await;
        self.refresh_current_view().await;
    }

    pub async fn refresh_metrics(&mut self) {
        if self.provider.jetstream_enabled().await
            && let Ok(acct) = self.provider.account_info().await
        {
            self.account_info = acct;
        }
    }

    /// Polls any pending async channel events (live messages, KV watch updates, advisories).
    pub fn drain_background_channels(&mut self) {
        let mut pending_advs = Vec::new();
        if let Some(ref mut rx) = self.advisory_rx {
            while let Ok(adv) = rx.try_recv() {
                pending_advs.push(adv);
            }
        }
        if !pending_advs.is_empty()
            && let Some(ActiveView::Dashboard(dash)) = self.view_stack.first_mut()
        {
            for adv in pending_advs {
                dash.add_advisory(adv);
            }
        }

        let mut pending_msgs = Vec::new();
        if let Some(ref mut rx) = self.live_msg_rx {
            while let Ok(msg) = rx.try_recv() {
                pending_msgs.push(msg);
            }
        }
        if !pending_msgs.is_empty() {
            match self.view_stack.last_mut() {
                Some(ActiveView::MessageMonitor(mm)) => mm.push_messages(pending_msgs),
                Some(ActiveView::Playground(pg)) => {
                    for m in pending_msgs {
                        pg.push_message(m);
                    }
                }
                _ => {}
            }
        }

        let mut pending_kv = Vec::new();
        if let Some(ref mut rx) = self.kv_watch_rx {
            while let Ok(evt) = rx.try_recv() {
                pending_kv.push(evt);
            }
        }
        if !pending_kv.is_empty()
            && let Some(ActiveView::KvWatch(kw)) = self.view_stack.last_mut()
        {
            for evt in pending_kv {
                kw.push_event(evt);
            }
        }

        self.toasts
            .retain(|t| t.created.elapsed() < Duration::from_secs(3));
    }

    pub fn show_success(&mut self, msg: impl Into<String>) {
        self.toasts.push(Toast {
            kind: ToastKind::Success,
            message: msg.into(),
            created: Instant::now(),
        });
    }

    pub fn show_error(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        logger::debugf(format!("error: {m}"));
        self.toasts.push(Toast {
            kind: ToastKind::Error,
            message: m,
            created: Instant::now(),
        });
    }

    pub fn show_info(&mut self, msg: impl Into<String>) {
        self.toasts.push(Toast {
            kind: ToastKind::Info,
            message: msg.into(),
            created: Instant::now(),
        });
    }

    pub fn show_warning(&mut self, msg: impl Into<String>) {
        self.toasts.push(Toast {
            kind: ToastKind::Warning,
            message: msg.into(),
            created: Instant::now(),
        });
    }

    // ── Navigation helpers ─────────────────────────────────────────────────

    pub async fn navigate_to_dashboard(&mut self) {
        self.view_stack
            .push(ActiveView::Dashboard(DashboardView::new()));
        self.refresh_current_view().await;
    }

    pub async fn navigate_to_streams(&mut self) {
        self.view_stack
            .push(ActiveView::Streams(StreamListView::new()));
        self.refresh_current_view().await;
    }

    pub async fn navigate_to_stream_detail(&mut self, name: &str) {
        let info = self.provider.get_stream_info(name).await.ok();
        self.view_stack
            .push(ActiveView::StreamDetail(StreamDetailView::new(name, info)));
    }

    pub async fn navigate_to_consumers(&mut self, stream_name: &str) {
        self.view_stack
            .push(ActiveView::Consumers(ConsumerListView::new(stream_name)));
        self.refresh_current_view().await;
    }

    pub async fn navigate_to_consumer_detail(&mut self, stream_name: &str, consumer_name: &str) {
        let info = self
            .provider
            .get_consumer_info(stream_name, consumer_name)
            .await
            .ok();
        self.view_stack
            .push(ActiveView::ConsumerDetail(ConsumerDetailView::new(
                stream_name,
                consumer_name,
                info,
            )));
    }

    pub async fn navigate_to_consumer_lag(&mut self) {
        self.view_stack
            .push(ActiveView::ConsumerLag(ConsumerLagView::new()));
        self.refresh_current_view().await;
    }

    pub async fn navigate_to_kv_stores(&mut self) {
        self.view_stack
            .push(ActiveView::KvStores(KvListView::new()));
        self.refresh_current_view().await;
    }

    pub async fn navigate_to_kv_detail(&mut self, bucket: &str) {
        self.view_stack
            .push(ActiveView::KvDetail(KvDetailView::new(bucket)));
        self.refresh_current_view().await;
    }

    pub async fn navigate_to_kv_watch(&mut self, bucket: &str) {
        let mut kw = KvWatchView::new(bucket);
        let (tx, mut rx) = mpsc::channel(128);
        if let Ok(watcher) = self.provider.watch_kv(bucket, tx).await {
            while let Ok(evt) = rx.try_recv() {
                kw.push_event(evt);
            }
            if let Some(first_evt) = kw.selected_event().cloned() {
                let val = self
                    .provider
                    .get_kv_revision(bucket, &first_evt.key, first_evt.revision)
                    .await
                    .ok()
                    .map(|e| e.value);
                kw.render_event_preview(&first_evt, val.as_deref());
            }
            self.kv_watcher = Some(watcher);
            self.kv_watch_rx = Some(rx);
            self.show_success(format!("Watching KV bucket: {bucket}"));
        }
        self.view_stack.push(ActiveView::KvWatch(kw));
    }

    pub async fn navigate_to_object_stores(&mut self) {
        self.view_stack
            .push(ActiveView::ObjectStores(ObjectListView::new()));
        self.refresh_current_view().await;
    }

    pub async fn navigate_to_object_detail(&mut self, bucket: &str) {
        self.view_stack
            .push(ActiveView::ObjectDetail(ObjectDetailView::new(bucket)));
        self.refresh_current_view().await;
    }

    pub async fn navigate_to_message_browser(&mut self, stream_name: &str) {
        self.view_stack
            .push(ActiveView::MessageBrowser(MessageBrowserView::new(
                stream_name,
            )));
        self.refresh_current_view().await;
    }

    pub async fn navigate_to_message_monitor(&mut self) {
        self.view_stack
            .push(ActiveView::MessageMonitor(MessageMonitorView::new()));
    }

    pub async fn navigate_to_message_monitor_with_subject(&mut self, subject: &str) {
        let mut mm = MessageMonitorView::with_subject(subject);
        if !subject.is_empty() {
            self.start_monitor_subscription(&mut mm, subject, false)
                .await;
        }
        self.view_stack.push(ActiveView::MessageMonitor(mm));
    }

    pub async fn navigate_to_message_monitor_for_stream(&mut self, stream_name: &str) {
        let mut mm = MessageMonitorView::for_stream(stream_name);
        self.start_monitor_subscription(&mut mm, stream_name, true)
            .await;
        self.view_stack.push(ActiveView::MessageMonitor(mm));
    }

    pub fn navigate_to_request_reply(&mut self, subject: &str) {
        self.view_stack
            .push(ActiveView::RequestReply(RequestReplyView::new(subject)));
    }

    pub async fn navigate_to_subject_explorer(&mut self) {
        self.view_stack
            .push(ActiveView::SubjectExplorer(SubjectExplorerView::new()));
        self.refresh_current_view().await;
    }

    pub fn navigate_to_playground(&mut self) {
        self.view_stack
            .push(ActiveView::Playground(PlaygroundView::new()));
    }

    pub fn navigate_to_debug(&mut self) {
        let data = DebugData::collect(&self.cfg, &self.provider.server_url());
        self.view_stack
            .push(ActiveView::Debug(DebugScreenView::new(data)));
    }

    async fn start_monitor_subscription(
        &mut self,
        mm: &mut MessageMonitorView,
        target: &str,
        whole_stream: bool,
    ) {
        if let Some(old) = self.live_sub.take() {
            old.unsubscribe();
        }
        let (tx, mut rx) = mpsc::channel(1000);
        let sub_res = if whole_stream {
            self.provider
                .subscribe_jetstream_stream(target, mm.deliver_policy, tx)
                .await
        } else if mm.use_jetstream {
            match self
                .provider
                .subscribe_jetstream(target, mm.deliver_policy, tx.clone())
                .await
            {
                Ok(s) => Ok(s),
                Err(_) => self.provider.subscribe(target, tx).await,
            }
        } else {
            self.provider.subscribe(target, tx).await
        };

        if let Ok(sub) = sub_res {
            let mut initial = Vec::new();
            while let Ok(msg) = rx.try_recv() {
                initial.push(msg);
            }
            mm.push_messages(initial);
            self.live_sub = Some(sub);
            self.live_msg_rx = Some(rx);
        }
    }

    /// Refreshes the top view on `view_stack` from `self.provider`.
    pub async fn refresh_current_view(&mut self) {
        self.refresh_metrics().await;

        let Some(top) = self.view_stack.last_mut() else {
            return;
        };

        match top {
            ActiveView::Dashboard(dash) => {
                let stats = self.provider.connection_stats();
                let srv = self.provider.server_info();
                let acct = self.provider.account_info().await.ok();
                let streams = self.provider.list_streams().await.unwrap_or_default();
                dash.update_snapshot(stats, srv, acct, &streams, 2.0);
            }
            ActiveView::Streams(sl) => {
                if let Ok(streams) = self.provider.list_streams().await {
                    sl.set_streams(streams);
                }
            }
            ActiveView::StreamDetail(sd) => {
                if let Ok(info) = self.provider.get_stream_info(&sd.stream_name).await {
                    sd.info = Some(info);
                }
            }
            ActiveView::Consumers(cl) => {
                let s_name = cl.stream_name.clone();
                if let Ok(consumers) = self.provider.list_consumers(&s_name).await {
                    let spike = cl.set_consumers(consumers);
                    if let Some(c) = cl.selected_consumer() {
                        let filter = if !c.config.filter_subject.is_empty() {
                            c.config.filter_subject.clone()
                        } else {
                            c.config
                                .filter_subjects
                                .first()
                                .cloned()
                                .unwrap_or_default()
                        };
                        if !filter.is_empty()
                            && let Ok(msgs) = self
                                .provider
                                .get_recent_messages_for_subject(&s_name, &filter, 1_048_576, 5)
                                .await
                        {
                            cl.preview_messages = msgs;
                            cl.update_preview();
                        }
                    }
                    if let Some(w) = spike {
                        self.show_warning(w);
                    }
                }
            }
            ActiveView::ConsumerDetail(cd) => {
                if let Ok(info) = self
                    .provider
                    .get_consumer_info(&cd.stream_name, &cd.consumer_name)
                    .await
                {
                    cd.update_info(info);
                }
            }
            ActiveView::ConsumerLag(cl) => {
                if let Ok(streams) = self.provider.list_streams().await {
                    let mut all_cons = Vec::new();
                    for s in streams {
                        if let Ok(cons) = self.provider.list_consumers(&s.config.name).await {
                            all_cons.extend(cons);
                        }
                    }
                    cl.set_from_consumers(all_cons);
                }
            }
            ActiveView::KvStores(kl) => {
                if let Ok(stores) = self.provider.list_kv_stores().await {
                    kl.set_stores(stores);
                }
            }
            ActiveView::KvDetail(kd) => {
                let bucket = kd.bucket.clone();
                if let Ok(keys) = self.provider.list_kv_keys(&bucket).await {
                    kd.set_keys(keys);
                    if let Some(first_key) = kd.selected_key().map(ToString::to_string)
                        && let Ok(entry) = self.provider.get_kv_entry(&bucket, &first_key).await
                    {
                        kd.render_value(&entry);
                    }
                }
            }
            ActiveView::ObjectStores(ol) => {
                if let Ok(stores) = self.provider.list_object_stores().await {
                    ol.set_stores(stores);
                }
            }
            ActiveView::ObjectDetail(od) => {
                let bucket = od.bucket.clone();
                if let Ok(objs) = self.provider.list_objects(&bucket).await {
                    od.set_objects(objs);
                }
            }
            ActiveView::MessageBrowser(mb) => {
                let s_name = mb.stream_name.clone();
                if let Ok(info) = self.provider.get_stream_info(&s_name).await {
                    let mut msgs = Vec::new();
                    let mut bytes = 0_usize;
                    let mut seq = info.state.last_seq;
                    while seq >= info.state.first_seq && seq > 0 {
                        if let Ok(msg) = self.provider.get_message(&s_name, seq).await {
                            bytes += msg.data.len();
                            msgs.push(msg);
                            if bytes >= BROWSER_PAGE_BYTES || msgs.len() >= BROWSER_PAGE_MSGS {
                                break;
                            }
                        }
                        seq -= 1;
                    }
                    msgs.reverse();
                    mb.set_page(
                        msgs,
                        info.state.msgs,
                        info.state.first_seq,
                        info.state.last_seq,
                    );
                }
            }
            ActiveView::SubjectExplorer(se) => {
                if let Ok(streams) = self.provider.list_streams().await {
                    let mut per_stream = HashMap::new();
                    for s in &streams {
                        if let Ok(subjs) = self.provider.stream_subjects(&s.config.name).await {
                            per_stream.insert(s.config.name.clone(), subjs);
                        }
                    }
                    se.populate_from_streams(&streams, &per_stream);
                }
            }
            _ => {}
        }
    }

    // ── Input Routing ──────────────────────────────────────────────────────

    pub async fn handle_key(&mut self, event: KeyEvent) {
        if event.code == KeyCode::Char('c') && event.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }

        // 1. Active Command/Filter/jq/Pipeline Bar
        if self.command_bar.is_active() {
            self.handle_command_bar_key(event).await;
            return;
        }

        // 2. Active Modal Overlay
        if self.modal.is_some() {
            self.handle_modal_key(event).await;
            return;
        }

        // 3. Global Ctrl+P Fuzzy Finder
        if event.code == KeyCode::Char('p') && event.modifiers.contains(KeyModifiers::CONTROL) {
            self.open_global_finder().await;
            return;
        }

        let text_focused = self
            .view_stack
            .last()
            .is_some_and(ActiveView::is_text_input_focused);

        // 4. Global Shortcuts (when no text input is focused)
        if !text_focused {
            match event.code {
                KeyCode::Char('1') => {
                    self.view_stack.truncate(1);
                    self.view_stack[0] = ActiveView::Dashboard(DashboardView::new());
                    self.refresh_current_view().await;
                    return;
                }
                KeyCode::Char('2') => {
                    self.navigate_to_streams().await;
                    return;
                }
                KeyCode::Char('3') => {
                    self.navigate_to_consumer_lag().await;
                    return;
                }
                KeyCode::Char('4') => {
                    self.navigate_to_kv_stores().await;
                    return;
                }
                KeyCode::Char('5') => {
                    self.navigate_to_object_stores().await;
                    return;
                }
                KeyCode::Char('6') => {
                    self.navigate_to_subject_explorer().await;
                    return;
                }
                KeyCode::Char('7') => {
                    self.navigate_to_request_reply("");
                    return;
                }
                KeyCode::Char('?') => {
                    let help = HelpModal::build(&self.cfg, &self.active_profile);
                    self.modal = Some(ActiveModal::Help(help));
                    return;
                }
                KeyCode::Char('!') => {
                    self.navigate_to_debug();
                    return;
                }
                KeyCode::Char('T') => {
                    let selector = ThemeSelectorModal::new(&self.theme.key);
                    self.modal = Some(ActiveModal::ThemeSelector(selector));
                    return;
                }
                KeyCode::Char('P') => {
                    self.modal = Some(ActiveModal::ProfileSelector(ProfileModal::from_config(
                        &self.cfg,
                    )));
                    return;
                }
                KeyCode::Char('B') => {
                    self.toggle_current_bookmark();
                    return;
                }
                KeyCode::Char(':') => {
                    self.command_bar.activate_command();
                    self.sub_prompt = SubPromptKind::Command;
                    return;
                }
                KeyCode::Char('q') if self.view_stack.len() <= 1 => {
                    self.should_quit = true;
                    return;
                }
                _ => {}
            }
        }

        // 5. Delegate to Active View (and handle Esc/Backspace back-navigation)
        self.handle_active_view_key(event).await;
    }

    async fn handle_command_bar_key(&mut self, event: KeyEvent) {
        let candidates = self.command_candidates();
        let cand_refs: Vec<&str> = candidates.iter().map(String::as_str).collect();

        match event.code {
            KeyCode::Esc => {
                self.command_bar.deactivate();
                self.sub_prompt = SubPromptKind::None;
            }
            KeyCode::Tab => {
                if let Some(ghost) = self.command_bar.ghost_suggestion(&cand_refs) {
                    let suffix = ghost.to_string();
                    self.command_bar.input.push_str(&suffix);
                    self.command_bar.cursor = self.command_bar.input.len();
                }
            }
            KeyCode::Enter => {
                let text = self.command_bar.input.clone();
                let kind = self.sub_prompt;
                self.command_bar.deactivate();
                self.sub_prompt = SubPromptKind::None;
                match kind {
                    SubPromptKind::Command | SubPromptKind::None => {
                        self.execute_command(&text).await;
                    }
                    SubPromptKind::Filter => {
                        self.apply_view_filter(&text);
                    }
                    SubPromptKind::JqFilter => {
                        self.apply_view_jq_filter(&text);
                    }
                    SubPromptKind::PipelineFilter => {
                        self.apply_view_pipeline_filter(&text);
                    }
                }
            }
            KeyCode::Backspace => {
                self.command_bar.input.pop();
                self.command_bar.cursor = self.command_bar.input.len();
                if self.sub_prompt == SubPromptKind::Filter {
                    let text = self.command_bar.input.clone();
                    self.apply_view_filter(&text);
                }
            }
            KeyCode::Char(c) => {
                self.command_bar.input.push(c);
                self.command_bar.cursor = self.command_bar.input.len();
                if self.sub_prompt == SubPromptKind::Filter {
                    let text = self.command_bar.input.clone();
                    self.apply_view_filter(&text);
                }
            }
            _ => {}
        }
    }

    fn apply_view_filter(&mut self, query: &str) {
        match self.view_stack.last_mut() {
            Some(ActiveView::Streams(v)) => v.set_filter(query),
            Some(ActiveView::ConsumerLag(v)) => v.set_filter(query),
            Some(ActiveView::MessageMonitor(v)) => v.set_filter(query),
            Some(ActiveView::SubjectExplorer(v)) => v.set_filter(query),
            _ => {}
        }
    }

    fn apply_view_jq_filter(&mut self, query: &str) {
        match self.view_stack.last_mut() {
            Some(ActiveView::MessageBrowser(v)) => v.set_json_filter(query),
            Some(ActiveView::MessageMonitor(v)) => v.set_json_filter(query),
            _ => {}
        }
    }

    fn apply_view_pipeline_filter(&mut self, expr: &str) {
        let res = match self.view_stack.last_mut() {
            Some(ActiveView::MessageBrowser(v)) => v.set_pipeline(expr),
            Some(ActiveView::MessageMonitor(v)) => v.set_pipeline(expr),
            _ => Ok(()),
        };
        if let Err(err) = res {
            self.show_error(err);
        }
    }

    async fn handle_modal_key(&mut self, event: KeyEvent) {
        let Some(mut modal) = self.modal.take() else {
            return;
        };

        match &mut modal {
            ActiveModal::Help(help) => match event.code {
                KeyCode::Esc | KeyCode::Char('q' | '?') => {}
                KeyCode::Down | KeyCode::Char('j') => {
                    help.scroll = help.scroll.saturating_add(1);
                    self.modal = Some(modal);
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    help.scroll = help.scroll.saturating_sub(1);
                    self.modal = Some(modal);
                }
                _ => {
                    self.modal = Some(modal);
                }
            },
            ActiveModal::ThemeSelector(ts) => match event.code {
                KeyCode::Esc => {
                    self.theme = resolve_theme(&ts.original_theme);
                }
                KeyCode::Enter => {
                    let chosen = ts.current_selection().to_string();
                    self.theme = resolve_theme(&chosen);
                    self.cfg.theme = chosen.clone();
                    let _ = self.cfg.save();
                    self.show_success(format!("Theme set to {chosen}"));
                }
                _ => {
                    if ts.nav.handle_key(event) {
                        self.theme = resolve_theme(ts.current_selection());
                    }
                    self.modal = Some(modal);
                }
            },
            ActiveModal::ProfileSelector(pm) => {
                if let Some(evt) = pm.handle_key(event) {
                    match evt {
                        ProfileModalEvent::Close => {}
                        ProfileModalEvent::Switch(name) => {
                            self.switch_profile(&name).await;
                        }
                        ProfileModalEvent::New => {
                            self.modal = Some(ActiveModal::ProfileForm(ProfileFormModal::new(
                                "",
                                &ConnectionConfig::default(),
                                false,
                            )));
                        }
                        ProfileModalEvent::Edit(name) => {
                            let cfg = self.cfg.get_profile(&name).unwrap_or_default();
                            self.modal = Some(ActiveModal::ProfileForm(ProfileFormModal::new(
                                &name, &cfg, true,
                            )));
                        }
                        ProfileModalEvent::Delete(name) => match self.cfg.delete_profile(&name) {
                            Ok(()) => {
                                let _ = self.cfg.save();
                                self.show_success(format!("Profile '{name}' deleted"));
                                self.modal = Some(ActiveModal::ProfileSelector(
                                    ProfileModal::from_config(&self.cfg),
                                ));
                            }
                            Err(e) => {
                                self.show_error(format!("Failed to delete profile: {e}"));
                                self.modal = Some(modal);
                            }
                        },
                    }
                } else {
                    self.modal = Some(modal);
                }
            }
            ActiveModal::ProfileForm(pf) => match pf.handle_key(event) {
                Some(true) => {
                    let is_edit = pf.is_edit;
                    let (save_name, new_cfg) = pf.build_profile();
                    if !save_name.trim().is_empty() {
                        self.cfg.save_profile(save_name.clone(), new_cfg);
                        let _ = self.cfg.save();
                        if is_edit {
                            self.show_success(format!("Profile '{save_name}' updated"));
                        } else {
                            self.show_success(format!("Profile '{save_name}' created"));
                        }
                    }
                    self.modal = Some(ActiveModal::ProfileSelector(ProfileModal::from_config(
                        &self.cfg,
                    )));
                }
                Some(false) => {
                    self.modal = Some(ActiveModal::ProfileSelector(ProfileModal::from_config(
                        &self.cfg,
                    )));
                }
                None => {
                    self.modal = Some(modal);
                }
            },
            ActiveModal::ConfirmDelete(cd) => match cd.handle_key(event) {
                Some(true) => {
                    let action = cd.action.clone();
                    self.execute_confirm_action(action).await;
                }
                Some(false) => {}
                None => {
                    self.modal = Some(modal);
                }
            },
            ActiveModal::Confirm(cm) => match cm.handle_key(event) {
                Some(true) => {
                    let action = cm.action.clone();
                    self.execute_confirm_action(action).await;
                }
                Some(false) => {}
                None => {
                    self.modal = Some(modal);
                }
            },
            ActiveModal::Form(fm) => match fm.handle_key(event) {
                Some(true) => {
                    if let Err(err) = self.submit_form_modal(fm).await {
                        fm.error = Some(err);
                        self.modal = Some(modal);
                    }
                }
                Some(false) => {}
                None => {
                    self.modal = Some(modal);
                }
            },
            ActiveModal::Finder(finder) => match finder.handle_key(event) {
                Some(Some(target)) => match target {
                    FinderTarget::Stream(name) => self.navigate_to_stream_detail(&name).await,
                    FinderTarget::Consumer { stream, consumer } => {
                        self.navigate_to_consumer_detail(&stream, &consumer).await;
                    }
                    FinderTarget::KvStore(bucket) => self.navigate_to_kv_detail(&bucket).await,
                    FinderTarget::ObjectStore(bucket) => {
                        self.navigate_to_object_detail(&bucket).await;
                    }
                },
                Some(None) => {}
                None => {
                    self.modal = Some(modal);
                }
            },
            ActiveModal::SubjectBreakdown(sb) => match sb.handle_key(event) {
                Some(Some(subj)) => {
                    self.navigate_to_message_monitor_with_subject(&subj).await;
                }
                Some(None) => {}
                None => {
                    self.modal = Some(modal);
                }
            },
            ActiveModal::KvHistory(kh) => match kh.handle_key(event) {
                Some(Ok(Some(diff))) => {
                    self.modal = Some(ActiveModal::KvDiff(diff));
                }
                Some(Ok(None)) => {
                    self.show_info("No previous revision to diff against");
                    self.modal = Some(modal);
                }
                Some(Err(())) => {}
                None => {
                    self.modal = Some(modal);
                }
            },
            ActiveModal::KvDiff(diff) => {
                if event.code != KeyCode::Esc {
                    diff.handle_key(event);
                    self.modal = Some(modal);
                }
            }
            ActiveModal::ResponsePreview { .. } => {
                if event.code != KeyCode::Esc {
                    self.modal = Some(modal);
                }
            }
        }
    }

    async fn execute_confirm_action(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::DeleteStream(name) => match self.provider.delete_stream(&name).await {
                Ok(()) => {
                    self.show_success(format!("Deleted stream: {name}"));
                    self.refresh_current_view().await;
                }
                Err(e) => self.show_error(e.to_string()),
            },
            ConfirmAction::PurgeStream(name) => match self.provider.purge_stream(&name).await {
                Ok(()) => {
                    self.show_success(format!("Purged stream: {name}"));
                    self.refresh_current_view().await;
                }
                Err(e) => self.show_error(e.to_string()),
            },
            ConfirmAction::BulkDeleteStreams(keys) => {
                let count = keys.len();
                for name in keys {
                    if let Err(e) = self.provider.delete_stream(&name).await {
                        self.show_error(format!("Delete {name}: {e}"));
                    }
                }
                if let Some(ActiveView::Streams(sl)) = self.view_stack.last_mut() {
                    sl.selected_keys.clear();
                }
                self.show_success(format!("Deleted {count} streams"));
                self.refresh_current_view().await;
            }
            ConfirmAction::BulkPurgeStreams(keys) => {
                let count = keys.len();
                for name in keys {
                    if let Err(e) = self.provider.purge_stream(&name).await {
                        self.show_error(format!("Purge {name}: {e}"));
                    }
                }
                if let Some(ActiveView::Streams(sl)) = self.view_stack.last_mut() {
                    sl.selected_keys.clear();
                }
                self.show_success(format!("Purged {count} streams"));
                self.refresh_current_view().await;
            }
            ConfirmAction::DeleteConsumer { stream, consumer } => {
                match self.provider.delete_consumer(&stream, &consumer).await {
                    Ok(()) => {
                        self.show_success(format!("Deleted consumer: {consumer}"));
                        self.refresh_current_view().await;
                    }
                    Err(e) => self.show_error(e.to_string()),
                }
            }
            ConfirmAction::BulkDeleteConsumers { stream, consumers } => {
                let count = consumers.len();
                for name in consumers {
                    if let Err(e) = self.provider.delete_consumer(&stream, &name).await {
                        self.show_error(format!("Delete {name}: {e}"));
                    }
                }
                if let Some(ActiveView::Consumers(cl)) = self.view_stack.last_mut() {
                    cl.selected_keys.clear();
                }
                self.show_success(format!("Deleted {count} consumers"));
                self.refresh_current_view().await;
            }
            ConfirmAction::DeleteKvBucket(bucket) => match self.provider.delete_kv(&bucket).await {
                Ok(()) => {
                    self.show_success(format!("Deleted KV bucket: {bucket}"));
                    self.refresh_current_view().await;
                }
                Err(e) => self.show_error(e.to_string()),
            },
            ConfirmAction::BulkDeleteKvBuckets(buckets) => {
                let count = buckets.len();
                for b in buckets {
                    if let Err(e) = self.provider.delete_kv(&b).await {
                        self.show_error(format!("Delete {b}: {e}"));
                    }
                }
                if let Some(ActiveView::KvStores(kl)) = self.view_stack.last_mut() {
                    kl.selected_keys.clear();
                }
                self.show_success(format!("Deleted {count} KV buckets"));
                self.refresh_current_view().await;
            }
            ConfirmAction::DeleteKvKey { bucket, key } => {
                match self.provider.delete_kv_key(&bucket, &key).await {
                    Ok(()) => {
                        self.show_success(format!("Deleted key: {key} from {bucket}"));
                        self.refresh_current_view().await;
                    }
                    Err(e) => self.show_error(e.to_string()),
                }
            }
            ConfirmAction::DeleteObjectStore(bucket) => {
                match self.provider.delete_object_store(&bucket).await {
                    Ok(()) => {
                        self.show_success(format!("Deleted object store: {bucket}"));
                        self.refresh_current_view().await;
                    }
                    Err(e) => self.show_error(e.to_string()),
                }
            }
            ConfirmAction::BulkDeleteObjectStores(buckets) => {
                let count = buckets.len();
                for b in buckets {
                    if let Err(e) = self.provider.delete_object_store(&b).await {
                        self.show_error(format!("Delete {b}: {e}"));
                    }
                }
                if let Some(ActiveView::ObjectStores(ol)) = self.view_stack.last_mut() {
                    ol.selected_keys.clear();
                }
                self.show_success(format!("Deleted {count} object stores"));
                self.refresh_current_view().await;
            }
            ConfirmAction::DeleteObject { bucket, name } => {
                match self.provider.delete_object(&bucket, &name).await {
                    Ok(()) => {
                        self.show_success(format!("Deleted object: {name} from {bucket}"));
                        self.refresh_current_view().await;
                    }
                    Err(e) => self.show_error(e.to_string()),
                }
            }
            ConfirmAction::RunUserCommand { name, expanded_cmd } => {
                let merged = self.cfg.get_merged_commands(&self.active_profile);
                let cmd_cfg = merged.get(&name).cloned().unwrap_or_default();
                self.run_user_command(&name, &expanded_cmd, &cmd_cfg);
            }
        }
    }

    async fn submit_form_modal(&mut self, fm: &FormModal) -> Result<(), String> {
        let values = fm.values_map();
        match &fm.kind {
            FormKind::CreateStream => {
                let cfg = build_stream_config(&values)?;
                self.provider
                    .create_stream(cfg.clone())
                    .await
                    .map_err(|e| e.to_string())?;
                self.show_success(format!("Stream created: {}", cfg.name));
                self.refresh_current_view().await;
            }
            FormKind::EditStream { original_name } => {
                let mut v = values;
                v.insert("name".to_string(), original_name.clone());
                let cfg = build_stream_config(&v)?;
                self.provider
                    .update_stream(cfg.clone())
                    .await
                    .map_err(|e| e.to_string())?;
                self.show_success(format!("Stream updated: {}", cfg.name));
                self.refresh_current_view().await;
            }
            FormKind::ImportStream => {
                let raw = values.get("config").map(|s| s.trim()).unwrap_or_default();
                if raw.is_empty() {
                    return Err("Config is required".to_string());
                }
                let cfg: StreamConfig =
                    serde_json::from_str(raw).map_err(|e| format!("Invalid JSON: {e}"))?;
                if cfg.name.is_empty() {
                    return Err("Stream config must include a name".to_string());
                }
                self.provider
                    .create_stream(cfg.clone())
                    .await
                    .map_err(|e| e.to_string())?;
                self.show_success(format!("Stream imported: {}", cfg.name));
                self.refresh_current_view().await;
            }
            FormKind::CreateConsumer { stream_name } => {
                let cfg = build_consumer_config(&values)?;
                let s_name = stream_name.clone();
                self.provider
                    .create_consumer(&s_name, cfg.clone())
                    .await
                    .map_err(|e| e.to_string())?;
                self.show_success(format!("Consumer created: {}", cfg.name));
                self.refresh_current_view().await;
            }
            FormKind::EditConsumer {
                stream_name,
                original,
            } => {
                let mut upd = original.clone();
                if let Some(desc) = values.get("description") {
                    upd.description = desc.clone();
                }
                if let Some(aw) = values.get("ack_wait")
                    && !aw.trim().is_empty()
                {
                    upd.ack_wait =
                        crate::eval::parse_duration(aw).map_err(|e| format!("ack wait: {e}"))?;
                }
                if let Some(md) = values.get("max_deliver")
                    && !md.trim().is_empty()
                {
                    upd.max_deliver = md
                        .trim()
                        .parse::<i64>()
                        .map_err(|_| "max deliver: invalid number".to_string())?;
                }
                if let Some(map) = values.get("max_ack_pending")
                    && !map.trim().is_empty()
                {
                    upd.max_ack_pending = map
                        .trim()
                        .parse::<usize>()
                        .map_err(|_| "max ack pending: invalid number".to_string())?;
                }
                let s_name = stream_name.clone();
                self.provider
                    .update_consumer(&s_name, upd.clone())
                    .await
                    .map_err(|e| e.to_string())?;
                self.show_success(format!("Consumer updated: {}", upd.name));
                self.refresh_current_view().await;
            }
            FormKind::CreateKvBucket => {
                let cfg = build_kv_config(&values)?;
                self.provider
                    .create_kv(cfg.clone())
                    .await
                    .map_err(|e| e.to_string())?;
                self.show_success(format!("KV bucket created: {}", cfg.bucket));
                self.refresh_current_view().await;
            }
            FormKind::CreateKvKey { bucket } => {
                let key = values.get("key").map(|s| s.trim()).unwrap_or_default();
                if key.is_empty() {
                    return Err("Key is required".to_string());
                }
                let val = values.get("value").cloned().unwrap_or_default();
                let b_name = bucket.clone();
                self.provider
                    .put_kv(&b_name, key, val.into_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
                self.show_success(format!("Created key: {key}"));
                self.refresh_current_view().await;
            }
            FormKind::EditKvKey { bucket, key } => {
                let val = values.get("value").cloned().unwrap_or_default();
                let b_name = bucket.clone();
                let k_name = key.clone();
                self.provider
                    .put_kv(&b_name, &k_name, val.into_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
                self.show_success(format!("Updated key: {k_name}"));
                self.refresh_current_view().await;
            }
            FormKind::CreateObjectStore => {
                let cfg = build_object_store_config(&values)?;
                self.provider
                    .create_object_store(cfg.clone())
                    .await
                    .map_err(|e| e.to_string())?;
                self.show_success(format!("Object store created: {}", cfg.bucket));
                self.refresh_current_view().await;
            }
            FormKind::PublishMessage => {
                let subject = values.get("subject").map(|s| s.trim()).unwrap_or_default();
                if subject.is_empty() {
                    return Err("Subject is required".to_string());
                }
                let payload = values.get("payload").cloned().unwrap_or_default();
                let mut headers = HashMap::new();
                if let Some(hk) = values.get("header_key")
                    && !hk.trim().is_empty()
                {
                    let hv = values.get("header_val").cloned().unwrap_or_default();
                    headers.insert(hk.trim().to_string(), vec![hv]);
                }
                self.provider
                    .publish(subject, payload.into_bytes(), headers)
                    .await
                    .map_err(|e| e.to_string())?;
                self.show_success(format!("Published to {subject}"));
                self.refresh_current_view().await;
            }
            FormKind::PublishOrRequest => {
                let subject = values.get("subject").map(|s| s.trim()).unwrap_or_default();
                if subject.is_empty() {
                    return Err("Subject is required".to_string());
                }
                let payload = values.get("payload").cloned().unwrap_or_default();
                let mut headers = HashMap::new();
                if let Some(hk) = values.get("header_key")
                    && !hk.trim().is_empty()
                {
                    let hv = values.get("header_val").cloned().unwrap_or_default();
                    headers.insert(hk.trim().to_string(), vec![hv]);
                }
                let mode = values.get("mode").map(String::as_str).unwrap_or("Publish");
                if mode == "Request" {
                    let timeout_str = values.get("timeout").map(String::as_str).unwrap_or("5s");
                    let timeout =
                        crate::eval::parse_duration(timeout_str).unwrap_or(Duration::from_secs(5));
                    let resp = self
                        .provider
                        .request(subject, payload.into_bytes(), headers, timeout)
                        .await
                        .map_err(|e| e.to_string())?;
                    self.open_response_modal(&resp);
                } else {
                    self.provider
                        .publish(subject, payload.into_bytes(), headers)
                        .await
                        .map_err(|e| e.to_string())?;
                    self.show_success(format!("Published to {subject}"));
                }
            }
        }
        Ok(())
    }

    fn open_response_modal(&mut self, resp: &RequestResponse) {
        let mut text = format!("Subject: {}\n", resp.subject);
        if !resp.headers.is_empty() {
            text.push_str("\nHeaders:\n");
            for (k, v) in &resp.headers {
                text.push_str(&format!("  {k}: {}\n", v.join(", ")));
            }
        }
        text.push_str("\nPayload:\n");
        text.push_str(&format_json_pretty(&String::from_utf8_lossy(&resp.data)));
        self.modal = Some(ActiveModal::ResponsePreview {
            title: "Response".to_string(),
            text,
        });
    }

    async fn handle_active_view_key(&mut self, event: KeyEvent) {
        let is_back_key = matches!(event.code, KeyCode::Esc | KeyCode::Backspace);

        let Some(top) = self.view_stack.last_mut() else {
            return;
        };

        match top {
            ActiveView::Dashboard(dash) => {
                if let Some(evt) = dash.handle_key(event) {
                    match evt {
                        DashboardEvent::NavigateStreams => self.navigate_to_streams().await,
                        DashboardEvent::NavigateKvStores => self.navigate_to_kv_stores().await,
                        DashboardEvent::NavigateObjectStores => {
                            self.navigate_to_object_stores().await;
                        }
                        DashboardEvent::NavigateMonitor => {
                            self.navigate_to_message_monitor().await;
                        }
                        DashboardEvent::Refresh => self.refresh_current_view().await,
                        DashboardEvent::ToastSuccess(m) => self.show_success(m),
                        DashboardEvent::ToastError(m) => self.show_error(m),
                    }
                    return;
                }
            }
            ActiveView::Streams(sl) => {
                if let Some(evt) = sl.handle_key(event) {
                    match evt {
                        StreamListEvent::WatchStream(name) => {
                            self.navigate_to_message_monitor_for_stream(&name).await;
                        }
                        StreamListEvent::StreamDetail(name) => {
                            self.navigate_to_stream_detail(&name).await;
                        }
                        StreamListEvent::Consumers(name) => {
                            self.navigate_to_consumers(&name).await;
                        }
                        StreamListEvent::BrowseMessages(name) => {
                            self.navigate_to_message_browser(&name).await;
                        }
                        StreamListEvent::CreateStream => {
                            self.modal = Some(ActiveModal::Form(FormModal::stream_create()));
                        }
                        StreamListEvent::EditStream(info) => {
                            self.modal = Some(ActiveModal::Form(FormModal::stream_edit(&info)));
                        }
                        StreamListEvent::DeleteStream(name) => {
                            let target = name.clone();
                            self.modal = Some(ActiveModal::ConfirmDelete(ConfirmDeleteModal::new(
                                "stream",
                                target,
                                ConfirmAction::DeleteStream(name),
                            )));
                        }
                        StreamListEvent::BulkDeleteStreams(keys) => {
                            let msg = format!(
                                "Delete {} selected stream(s)? This cannot be undone.",
                                keys.len()
                            );
                            self.modal = Some(ActiveModal::Confirm(ConfirmModal::new(
                                "Bulk Delete Streams",
                                msg,
                                ConfirmAction::BulkDeleteStreams(keys),
                            )));
                        }
                        StreamListEvent::BulkPurgeStreams(keys) => {
                            let msg = format!(
                                "Purge all messages from {} selected stream(s)? This cannot be undone.",
                                keys.len()
                            );
                            self.modal = Some(ActiveModal::Confirm(ConfirmModal::new(
                                "Bulk Purge Streams",
                                msg,
                                ConfirmAction::BulkPurgeStreams(keys),
                            )));
                        }
                        StreamListEvent::ActivateFilter => {
                            let curr = sl.filter.clone();
                            self.command_bar.activate_filter(&curr);
                            self.sub_prompt = SubPromptKind::Filter;
                        }
                        StreamListEvent::Refresh => self.refresh_current_view().await,
                        StreamListEvent::ToastSuccess(m) => self.show_success(m),
                        StreamListEvent::ToastInfo(m) => self.show_info(m),
                        StreamListEvent::ToastError(m) => self.show_error(m),
                    }
                    return;
                }
            }
            ActiveView::StreamDetail(sd) => {
                if let Some(evt) = sd.handle_key(event) {
                    match evt {
                        StreamDetailEvent::Consumers(name) => {
                            self.navigate_to_consumers(&name).await;
                        }
                        StreamDetailEvent::BrowseMessages(name) => {
                            self.navigate_to_message_browser(&name).await;
                        }
                        StreamDetailEvent::ShowSubjectBreakdown(name) => {
                            if let Ok(subjs) = self.provider.stream_subjects(&name).await {
                                self.modal = Some(ActiveModal::SubjectBreakdown(
                                    SubjectBreakdownModal::new(name, subjs),
                                ));
                            }
                        }
                        StreamDetailEvent::WatchStream(name) => {
                            self.navigate_to_message_monitor_for_stream(&name).await;
                        }
                        StreamDetailEvent::EditStream(info) => {
                            self.modal = Some(ActiveModal::Form(FormModal::stream_edit(&info)));
                        }
                        StreamDetailEvent::PurgeStream(name) => {
                            let target = name.clone();
                            self.modal = Some(ActiveModal::ConfirmDelete(ConfirmDeleteModal::new(
                                "purge stream",
                                target,
                                ConfirmAction::PurgeStream(name),
                            )));
                        }
                        StreamDetailEvent::Refresh => self.refresh_current_view().await,
                        StreamDetailEvent::ToastSuccess(m) => self.show_success(m),
                        StreamDetailEvent::ToastError(m) => self.show_error(m),
                    }
                    return;
                }
            }
            ActiveView::Consumers(cl) => {
                if let Some(evt) = cl.handle_key(event) {
                    match evt {
                        ConsumerListEvent::ConsumerDetail { stream, consumer } => {
                            self.navigate_to_consumer_detail(&stream, &consumer).await;
                        }
                        ConsumerListEvent::CreateConsumer(stream) => {
                            self.modal =
                                Some(ActiveModal::Form(FormModal::consumer_create(&stream)));
                        }
                        ConsumerListEvent::EditConsumer { stream, info } => {
                            self.modal =
                                Some(ActiveModal::Form(FormModal::consumer_edit(&stream, &info)));
                        }
                        ConsumerListEvent::DeleteConsumer { stream, consumer } => {
                            let target = consumer.clone();
                            self.modal = Some(ActiveModal::ConfirmDelete(ConfirmDeleteModal::new(
                                "consumer",
                                target,
                                ConfirmAction::DeleteConsumer { stream, consumer },
                            )));
                        }
                        ConsumerListEvent::BulkDeleteConsumers { stream, consumers } => {
                            let msg = format!(
                                "Delete {} selected consumer(s)? This cannot be undone.",
                                consumers.len()
                            );
                            self.modal = Some(ActiveModal::Confirm(ConfirmModal::new(
                                "Bulk Delete Consumers",
                                msg,
                                ConfirmAction::BulkDeleteConsumers { stream, consumers },
                            )));
                        }
                        ConsumerListEvent::Refresh => self.refresh_current_view().await,
                        ConsumerListEvent::ToastSuccess(m) => self.show_success(m),
                        ConsumerListEvent::ToastWarning(m) => self.show_warning(m),
                        ConsumerListEvent::ToastInfo(m) => self.show_info(m),
                        ConsumerListEvent::ToastError(m) => self.show_error(m),
                    }
                    return;
                }
            }
            ActiveView::ConsumerDetail(cd) => {
                if let Some(evt) = cd.handle_key(event) {
                    match evt {
                        ConsumerDetailEvent::EditConsumer { stream, info } => {
                            self.modal =
                                Some(ActiveModal::Form(FormModal::consumer_edit(&stream, &info)));
                        }
                        ConsumerDetailEvent::Refresh => self.refresh_current_view().await,
                        ConsumerDetailEvent::ToastSuccess(m) => self.show_success(m),
                        ConsumerDetailEvent::ToastError(m) => self.show_error(m),
                    }
                    return;
                }
            }
            ActiveView::ConsumerLag(cl) => {
                if let Some(evt) = cl.handle_key(event) {
                    match evt {
                        ConsumerLagEvent::ConsumerDetail { stream, consumer } => {
                            self.navigate_to_consumer_detail(&stream, &consumer).await;
                        }
                        ConsumerLagEvent::StreamDetail(stream) => {
                            self.navigate_to_stream_detail(&stream).await;
                        }
                        ConsumerLagEvent::ActivateFilter => {
                            let curr = cl.filter.clone();
                            self.command_bar.activate_filter(&curr);
                            self.sub_prompt = SubPromptKind::Filter;
                        }
                        ConsumerLagEvent::Refresh => self.refresh_current_view().await,
                    }
                    return;
                }
            }
            ActiveView::KvStores(kl) => {
                if let Some(evt) = kl.handle_key(event) {
                    match evt {
                        KvListEvent::KvDetail(bucket) => {
                            self.navigate_to_kv_detail(&bucket).await;
                        }
                        KvListEvent::KvWatch(bucket) => {
                            self.navigate_to_kv_watch(&bucket).await;
                        }
                        KvListEvent::CreateKvBucket => {
                            self.modal = Some(ActiveModal::Form(FormModal::kv_create()));
                        }
                        KvListEvent::DeleteKvBucket(bucket) => {
                            let target = bucket.clone();
                            self.modal = Some(ActiveModal::ConfirmDelete(ConfirmDeleteModal::new(
                                "KV bucket",
                                target,
                                ConfirmAction::DeleteKvBucket(bucket),
                            )));
                        }
                        KvListEvent::BulkDeleteKvBuckets(buckets) => {
                            let msg = format!(
                                "Delete {} selected KV bucket(s)? This cannot be undone.",
                                buckets.len()
                            );
                            self.modal = Some(ActiveModal::Confirm(ConfirmModal::new(
                                "Bulk Delete KV Buckets",
                                msg,
                                ConfirmAction::BulkDeleteKvBuckets(buckets),
                            )));
                        }
                        KvListEvent::Refresh => self.refresh_current_view().await,
                        KvListEvent::ToastSuccess(m) => self.show_success(m),
                        KvListEvent::ToastInfo(m) => self.show_info(m),
                        KvListEvent::ToastError(m) => self.show_error(m),
                    }
                    return;
                }
            }
            ActiveView::KvDetail(kd) => {
                if let Some(evt) = kd.handle_key(event) {
                    let bucket = kd.bucket.clone();
                    match evt {
                        KvDetailEvent::SelectionChanged(key) => {
                            if let Ok(entry) = self.provider.get_kv_entry(&bucket, &key).await
                                && let Some(ActiveView::KvDetail(v)) = self.view_stack.last_mut()
                            {
                                v.render_value(&entry);
                            }
                        }
                        KvDetailEvent::ShowHistory(key) => {
                            if let Ok(hist) = self.provider.get_kv_history(&bucket, &key).await {
                                self.modal =
                                    Some(ActiveModal::KvHistory(KvHistoryModal::new(key, hist)));
                            }
                        }
                        KvDetailEvent::CreateKey(b) => {
                            self.modal = Some(ActiveModal::Form(FormModal::kv_key_create(&b)));
                        }
                        KvDetailEvent::EditKey {
                            bucket: b,
                            key: k,
                            current_value,
                        } => {
                            self.modal = Some(ActiveModal::Form(FormModal::kv_key_edit(
                                &b,
                                &k,
                                &current_value,
                            )));
                        }
                        KvDetailEvent::DeleteKey { bucket: b, key: k } => {
                            let target = k.clone();
                            self.modal = Some(ActiveModal::ConfirmDelete(ConfirmDeleteModal::new(
                                "KV key",
                                target,
                                ConfirmAction::DeleteKvKey { bucket: b, key: k },
                            )));
                        }
                        KvDetailEvent::WatchBucket(b) => {
                            self.navigate_to_kv_watch(&b).await;
                        }
                        KvDetailEvent::Refresh => self.refresh_current_view().await,
                        KvDetailEvent::ToastSuccess(m) => self.show_success(m),
                        KvDetailEvent::ToastError(m) => self.show_error(m),
                    }
                    return;
                }
            }
            ActiveView::KvWatch(kw) => {
                if let Some(evt) = kw.handle_key(event) {
                    let bucket = kw.bucket.clone();
                    match evt {
                        KvWatchViewEvent::SelectionChanged(we) => {
                            let val = self
                                .provider
                                .get_kv_revision(&bucket, &we.key, we.revision)
                                .await
                                .ok()
                                .map(|e| e.value);
                            if let Some(ActiveView::KvWatch(v)) = self.view_stack.last_mut() {
                                v.render_event_preview(&we, val.as_deref());
                            }
                        }
                        KvWatchViewEvent::YankRevision(we) => {
                            if let Ok(entry) = self
                                .provider
                                .get_kv_revision(&bucket, &we.key, we.revision)
                                .await
                            {
                                let _ = clipboard::copy(&String::from_utf8_lossy(&entry.value));
                                self.show_success(format!("Copied value for {}", we.key));
                            }
                        }
                    }
                    return;
                }
            }
            ActiveView::ObjectStores(ol) => {
                if let Some(evt) = ol.handle_key(event) {
                    match evt {
                        ObjectListEvent::ObjectDetail(bucket) => {
                            self.navigate_to_object_detail(&bucket).await;
                        }
                        ObjectListEvent::CreateObjectStore => {
                            self.modal = Some(ActiveModal::Form(FormModal::object_store_create()));
                        }
                        ObjectListEvent::DeleteObjectStore(bucket) => {
                            let target = bucket.clone();
                            self.modal = Some(ActiveModal::ConfirmDelete(ConfirmDeleteModal::new(
                                "object store",
                                target,
                                ConfirmAction::DeleteObjectStore(bucket),
                            )));
                        }
                        ObjectListEvent::BulkDeleteObjectStores(buckets) => {
                            let msg = format!(
                                "Delete {} selected object store(s)? This cannot be undone.",
                                buckets.len()
                            );
                            self.modal = Some(ActiveModal::Confirm(ConfirmModal::new(
                                "Bulk Delete Object Stores",
                                msg,
                                ConfirmAction::BulkDeleteObjectStores(buckets),
                            )));
                        }
                        ObjectListEvent::Refresh => self.refresh_current_view().await,
                        ObjectListEvent::ToastSuccess(m) => self.show_success(m),
                        ObjectListEvent::ToastInfo(m) => self.show_info(m),
                        ObjectListEvent::ToastError(m) => self.show_error(m),
                    }
                    return;
                }
            }
            ActiveView::ObjectDetail(od) => {
                if let Some(evt) = od.handle_key(event) {
                    match evt {
                        ObjectDetailEvent::DeleteObject { bucket, name } => {
                            let target = name.clone();
                            self.modal = Some(ActiveModal::ConfirmDelete(ConfirmDeleteModal::new(
                                "object",
                                target,
                                ConfirmAction::DeleteObject { bucket, name },
                            )));
                        }
                        ObjectDetailEvent::Refresh => self.refresh_current_view().await,
                        ObjectDetailEvent::ToastSuccess(m) => self.show_success(m),
                        ObjectDetailEvent::ToastError(m) => self.show_error(m),
                    }
                    return;
                }
            }
            ActiveView::MessageBrowser(mb) => match mb.handle_key(event) {
                Ok(Some(evt)) => {
                    match evt {
                        MessageBrowserEvent::LoadLatestPage => {
                            self.refresh_current_view().await;
                        }
                        MessageBrowserEvent::LoadFromFirstSeq(first_seq) => {
                            let s_name = mb.stream_name.clone();
                            let last_seq = mb.last_seq;
                            let mut msgs = Vec::new();
                            let mut bytes = 0_usize;
                            for seq in first_seq..=last_seq {
                                if let Ok(msg) = self.provider.get_message(&s_name, seq).await {
                                    bytes += msg.data.len();
                                    msgs.push(msg);
                                    if bytes >= BROWSER_PAGE_BYTES
                                        || msgs.len() >= BROWSER_PAGE_MSGS
                                    {
                                        break;
                                    }
                                }
                            }
                            if let Some(ActiveView::MessageBrowser(v)) = self.view_stack.last_mut()
                            {
                                let total = v.total_msgs;
                                v.set_page(msgs, total, first_seq, last_seq);
                            }
                        }
                        MessageBrowserEvent::OpenPublish(stream_name) => {
                            self.modal = Some(ActiveModal::Form(FormModal::publish_modal(
                                &format!("Publish to {stream_name}"),
                                "",
                                "",
                            )));
                        }
                        MessageBrowserEvent::OpenRepublish { subject, payload } => {
                            self.modal = Some(ActiveModal::Form(FormModal::publish_modal(
                                "Republish Message",
                                &subject,
                                &payload,
                            )));
                        }
                        MessageBrowserEvent::ActivateJqFilter(curr) => {
                            self.command_bar.activate_filter(&curr);
                            self.sub_prompt = SubPromptKind::JqFilter;
                        }
                        MessageBrowserEvent::ActivatePipelineFilter(curr) => {
                            self.command_bar.activate_filter(&curr);
                            self.sub_prompt = SubPromptKind::PipelineFilter;
                        }
                        MessageBrowserEvent::ToastSuccess(m) => self.show_success(m),
                        MessageBrowserEvent::ToastError(m) => self.show_error(m),
                    }
                    return;
                }
                Ok(None) => return,
                Err(()) => {}
            },
            ActiveView::MessageMonitor(mm) => match mm.handle_key(event) {
                Ok(Some(evt)) => {
                    match evt {
                        MessageMonitorEvent::SubscribeSubject(subj) => {
                            let mut mm_clone = mm.clone();
                            self.start_monitor_subscription(&mut mm_clone, &subj, false)
                                .await;
                            if let Some(ActiveView::MessageMonitor(v)) = self.view_stack.last_mut()
                            {
                                *v = mm_clone;
                            }
                            self.show_success(format!("Subscribed to {subj}"));
                        }
                        MessageMonitorEvent::SubscribeStream(s_name) => {
                            let mut mm_clone = mm.clone();
                            self.start_monitor_subscription(&mut mm_clone, &s_name, true)
                                .await;
                            if let Some(ActiveView::MessageMonitor(v)) = self.view_stack.last_mut()
                            {
                                *v = mm_clone;
                            }
                        }
                        MessageMonitorEvent::Unsubscribe => {
                            if let Some(old) = self.live_sub.take() {
                                old.unsubscribe();
                            }
                            self.show_info("Unsubscribed");
                        }
                        MessageMonitorEvent::OpenPublishOrRequest(subj) => {
                            self.modal = Some(ActiveModal::Form(
                                FormModal::publish_or_request_modal(&subj),
                            ));
                        }
                        MessageMonitorEvent::OpenRepublish { subject, payload } => {
                            self.modal = Some(ActiveModal::Form(FormModal::publish_modal(
                                "Republish Message",
                                &subject,
                                &payload,
                            )));
                        }
                        MessageMonitorEvent::NavigateStreamDetail(s) => {
                            self.navigate_to_stream_detail(&s).await;
                        }
                        MessageMonitorEvent::NavigateConsumers(s) => {
                            self.navigate_to_consumers(&s).await;
                        }
                        MessageMonitorEvent::NavigateBrowser(s) => {
                            self.navigate_to_message_browser(&s).await;
                        }
                        MessageMonitorEvent::ActivateSearchFilter(curr) => {
                            self.command_bar.activate_filter(&curr);
                            self.sub_prompt = SubPromptKind::Filter;
                        }
                        MessageMonitorEvent::ActivateJqFilter(curr) => {
                            self.command_bar.activate_filter(&curr);
                            self.sub_prompt = SubPromptKind::JqFilter;
                        }
                        MessageMonitorEvent::ActivatePipelineFilter(curr) => {
                            self.command_bar.activate_filter(&curr);
                            self.sub_prompt = SubPromptKind::PipelineFilter;
                        }
                        MessageMonitorEvent::ToastSuccess(m) => self.show_success(m),
                        MessageMonitorEvent::ToastInfo(m) => self.show_info(m),
                        MessageMonitorEvent::ToastWarning(m) => self.show_warning(m),
                        MessageMonitorEvent::ToastError(m) => self.show_error(m),
                    }
                    return;
                }
                Ok(None) => return,
                Err(()) => {}
            },
            ActiveView::RequestReply(rr) => {
                if let Some(evt) = rr.handle_key(event) {
                    match evt {
                        RequestReplyEvent::SendRequest {
                            subject,
                            payload,
                            headers,
                            timeout,
                        } => {
                            let start = Instant::now();
                            let res = self
                                .provider
                                .request(&subject, payload.clone(), headers.clone(), timeout)
                                .await;
                            let latency = start.elapsed();
                            let (response, error) = match res {
                                Ok(r) => {
                                    self.show_success(format!(
                                        "Response in {}ms",
                                        latency.as_millis()
                                    ));
                                    (Some(r), None)
                                }
                                Err(e) => {
                                    self.show_error(format!("Request failed: {e}"));
                                    (None, Some(e.to_string()))
                                }
                            };
                            let entry = RequestEntry {
                                subject,
                                payload: String::from_utf8_lossy(&payload).into_owned(),
                                headers,
                                timeout,
                                response,
                                error,
                                latency,
                                time: Utc::now(),
                            };
                            if let Some(ActiveView::RequestReply(v)) = self.view_stack.last_mut() {
                                v.record_entry(entry);
                            }
                        }
                        RequestReplyEvent::ToastSuccess(m) => self.show_success(m),
                        RequestReplyEvent::ToastWarning(m) => self.show_warning(m),
                        RequestReplyEvent::ToastError(m) => self.show_error(m),
                    }
                    return;
                }
            }
            ActiveView::SubjectExplorer(se) => {
                if let Some(evt) = se.handle_key(event) {
                    match evt {
                        SubjectExplorerEvent::MonitorSubject(subj) => {
                            self.navigate_to_message_monitor_with_subject(&subj).await;
                        }
                        SubjectExplorerEvent::StreamDetail(s) => {
                            self.navigate_to_stream_detail(&s).await;
                        }
                        SubjectExplorerEvent::ActivateFilter => {
                            let curr = se.filter.clone();
                            self.command_bar.activate_filter(&curr);
                            self.sub_prompt = SubPromptKind::Filter;
                        }
                        SubjectExplorerEvent::Refresh => self.refresh_current_view().await,
                    }
                    return;
                }
            }
            ActiveView::Playground(pg) => {
                if let Some(evt) = pg.handle_key(event) {
                    match evt {
                        PlaygroundEvent::Publish {
                            subject,
                            payload,
                            headers,
                            auto_subscribe,
                        } => {
                            let pub_count = pg.pub_count;
                            if auto_subscribe {
                                let (tx, rx) = mpsc::channel(1000);
                                if let Ok(sub) = self.provider.subscribe(&subject, tx).await {
                                    self.live_sub = Some(sub);
                                    self.live_msg_rx = Some(rx);
                                }
                            }
                            match self.provider.publish(&subject, payload, headers).await {
                                Ok(()) => {
                                    self.show_success(format!(
                                        "Published to {subject} (#{pub_count})"
                                    ));
                                    self.drain_background_channels();
                                }
                                Err(e) => self.show_error(e.to_string()),
                            }
                        }
                        PlaygroundEvent::Unsubscribe => {
                            if let Some(old) = self.live_sub.take() {
                                old.unsubscribe();
                            }
                            self.show_info("Unsubscribed");
                        }
                        PlaygroundEvent::ToastInfo(m) => self.show_info(m),
                        PlaygroundEvent::ToastWarning(m) => self.show_warning(m),
                    }
                    return;
                }
            }
            ActiveView::CommandOutput(co) => {
                if co.handle_key(event) {
                    return;
                }
            }
            ActiveView::Debug(dbg) => {
                if let Some(toast) = dbg.handle_key(event) {
                    self.show_success(toast);
                    return;
                }
            }
        }

        if is_back_key && self.view_stack.len() > 1 {
            self.view_stack.pop();
        }
    }

    // ── Command Bar Execution (`:` mode) ───────────────────────────────────

    pub fn command_candidates(&self) -> Vec<String> {
        let mut all: Vec<String> = BUILTIN_COMMANDS.iter().map(|s| (*s).to_string()).collect();
        all.extend(self.cfg.list_command_names(&self.active_profile));
        all
    }

    pub async fn execute_command(&mut self, raw_text: &str) {
        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            return;
        }
        let fields = split_args(trimmed);
        let Some(cmd_name) = fields.first().cloned() else {
            return;
        };
        let args = &fields[1..];

        // Check custom user commands first
        let merged = self.cfg.get_merged_commands(&self.active_profile);
        if let Some(cmd_cfg) = merged.get(&cmd_name) {
            self.execute_user_command(&cmd_name, cmd_cfg.clone(), args);
            return;
        }

        match cmd_name.as_str() {
            "streams" | "s" => self.navigate_to_streams().await,
            "kv" | "k" => self.navigate_to_kv_stores().await,
            "objects" | "obj" | "o" => self.navigate_to_object_stores().await,
            "dashboard" | "dash" | "d" => self.navigate_to_dashboard().await,
            "monitor" | "mon" | "m" | "sub" => self.navigate_to_message_monitor().await,
            "lag" | "cl" => self.navigate_to_consumer_lag().await,
            "request" | "req" => {
                let subj = args.first().map(String::as_str).unwrap_or("");
                self.navigate_to_request_reply(subj);
            }
            "subjects" | "subj" => self.navigate_to_subject_explorer().await,
            "playground" | "play" => self.navigate_to_playground(),
            "profile" | "profiles" | "p" => {
                self.handle_profile_command(&args.join(" ")).await;
            }
            "stream" => {
                if let Some(name) = args.first() {
                    self.navigate_to_stream_detail(name).await;
                } else {
                    self.show_warning("Usage: :stream <name>");
                }
            }
            "consumer" => {
                if args.len() >= 2 {
                    self.navigate_to_consumer_detail(&args[0], &args[1]).await;
                } else {
                    self.show_warning("Usage: :consumer <stream> <name>");
                }
            }
            "watch" => {
                if let Some(bucket) = args.first() {
                    self.navigate_to_kv_watch(bucket).await;
                } else {
                    self.show_warning("Usage: :watch <bucket>");
                }
            }
            "purge" => {
                if let Some(stream_name) = args.first() {
                    self.modal = Some(ActiveModal::ConfirmDelete(ConfirmDeleteModal::new(
                        "purge stream",
                        stream_name,
                        ConfirmAction::PurgeStream(stream_name.clone()),
                    )));
                } else {
                    self.show_warning("Usage: :purge <stream>");
                }
            }
            "pub" => {
                if args.len() >= 2 {
                    let subject = &args[0];
                    let payload = args[1..].join(" ");
                    match self
                        .provider
                        .publish(subject, payload.into_bytes(), HashMap::new())
                        .await
                    {
                        Ok(()) => self.show_success(format!("Published to {subject}")),
                        Err(e) => self.show_error(e.to_string()),
                    }
                } else {
                    self.show_warning("Usage: :pub <subject> <payload>");
                }
            }
            "get" => {
                if let Some(path) = args.first() {
                    self.handle_get_command(path).await;
                } else {
                    self.show_warning("Usage: :get kv/<bucket>/<key>");
                }
            }
            "bookmarks" | "bm" => {
                self.open_bookmarks_finder();
            }
            "import" => {
                if args.first().map(String::as_str) == Some("stream") {
                    self.modal = Some(ActiveModal::Form(FormModal::import_stream()));
                } else {
                    self.show_warning("Usage: :import stream");
                }
            }
            "debug" | "info" => {
                self.navigate_to_debug();
            }
            "quit" | "q" => {
                self.should_quit = true;
            }
            _ => {
                self.show_warning(format!("Unknown command: {cmd_name}"));
            }
        }
    }

    async fn handle_profile_command(&mut self, args_str: &str) {
        let trimmed = args_str.trim();
        if trimmed.is_empty() {
            self.modal = Some(ActiveModal::ProfileSelector(ProfileModal::from_config(
                &self.cfg,
            )));
            return;
        }
        let fields: Vec<&str> = trimmed.split_whitespace().collect();
        let subcmd = fields[0];
        let sub_args = &fields[1..];

        match subcmd {
            "new" => {
                self.modal = Some(ActiveModal::ProfileForm(ProfileFormModal::new(
                    "",
                    &ConnectionConfig::default(),
                    false,
                )));
            }
            "edit" => {
                let name = sub_args
                    .first()
                    .copied()
                    .unwrap_or(&self.cfg.active_profile)
                    .to_string();
                if let Some(cfg) = self.cfg.get_profile(&name) {
                    self.modal = Some(ActiveModal::ProfileForm(ProfileFormModal::new(
                        &name, &cfg, true,
                    )));
                } else {
                    self.show_warning(format!("Profile not found: {name}"));
                }
            }
            "delete" => {
                if let Some(&name) = sub_args.first() {
                    match self.cfg.delete_profile(name) {
                        Ok(()) => {
                            let _ = self.cfg.save();
                            self.show_success(format!("Profile '{name}' deleted"));
                        }
                        Err(e) => self.show_error(e.to_string()),
                    }
                } else {
                    self.show_warning("Usage: :profile delete <name>");
                }
            }
            other => {
                if self.cfg.profile_exists(other) {
                    self.switch_profile(other).await;
                } else {
                    self.show_warning(format!("Unknown profile: {other}"));
                }
            }
        }
    }

    pub async fn switch_profile(&mut self, name: &str) {
        let Some(profile_cfg) = self.cfg.get_profile(name) else {
            return;
        };
        self.profile_badge = format!("{name} (connecting...)");
        match self.provider.reconnect(&profile_cfg).await {
            Ok(()) => {
                self.active_profile = name.to_string();
                self.profile_badge = name.to_string();
                let _ = self.cfg.set_active_profile(name);
                let _ = self.cfg.save();
                self.show_success(format!("Connected to {name}"));
                self.refresh_current_view().await;
            }
            Err(e) => {
                self.profile_badge = format!("{name} (failed)");
                self.show_error(format!("Connection failed: {e}"));
            }
        }
    }

    async fn handle_get_command(&mut self, path: &str) {
        let parts: Vec<&str> = path.splitn(3, '/').collect();
        if parts.len() != 3 || parts[0] != "kv" {
            self.show_warning("Usage: :get kv/<bucket>/<key>");
            return;
        }
        let (bucket, key) = (parts[1], parts[2]);
        match self.provider.get_kv_entry(bucket, key).await {
            Ok(entry) => {
                let s = String::from_utf8_lossy(&entry.value);
                let _ = clipboard::copy(&s);
                self.show_success(format!(
                    "Copied {bucket}/{key} ({})",
                    format_bytes(entry.value.len() as u64)
                ));
            }
            Err(e) => self.show_error(e.to_string()),
        }
    }

    pub fn build_command_context(&self, args: &[String]) -> CommandContext {
        let (profile_name, profile_cfg) = self.cfg.get_active_profile();
        let expanded = profile_cfg.expand_env();
        let mut ctx = CommandContext {
            profile: profile_name,
            args: args.to_vec(),
            server_url: if expanded.url.is_empty() {
                self.provider.server_url()
            } else {
                expanded.url
            },
            domain: expanded.domain,
            credentials: expanded.credentials,
            tls_cert_path: expanded.tls.cert,
            tls_key_path: expanded.tls.key,
            tls_ca_path: expanded.tls.ca,
            tls_server_name: expanded.tls.server_name,
            tls_skip_verify: expanded.tls.skip_verify,
            ..CommandContext::default()
        };

        for view in self.view_stack.iter().rev() {
            if let Some(vc) = view.command_context()
                && (!vc.stream.is_empty()
                    || !vc.consumer.is_empty()
                    || !vc.bucket.is_empty()
                    || !vc.subject.is_empty()
                    || !vc.key.is_empty())
            {
                ctx.stream = vc.stream;
                ctx.consumer = vc.consumer;
                ctx.bucket = vc.bucket;
                ctx.subject = vc.subject;
                ctx.key = vc.key;
                break;
            }
        }
        ctx
    }

    fn execute_user_command(&mut self, name: &str, cfg: CommandConfig, args: &[String]) {
        let ctx = self.build_command_context(args);
        let expanded = match expand_cmd(&cfg.cmd, &ctx) {
            Ok(cmd) => inject_connection_flags(&cmd, &ctx),
            Err(e) => {
                self.show_error(format!("Command {name:?}: {e}"));
                return;
            }
        };

        if cfg.confirm {
            let title = if cfg.description.is_empty() {
                format!("Confirm: {name}")
            } else {
                format!("Confirm: {}", cfg.description)
            };
            self.modal = Some(ActiveModal::Confirm(ConfirmModal::new(
                title,
                format!("Command: {name}\n\n{expanded}"),
                ConfirmAction::RunUserCommand {
                    name: name.to_string(),
                    expanded_cmd: expanded,
                },
            )));
            return;
        }

        self.run_user_command(name, &expanded, &cfg);
    }

    fn run_user_command(&mut self, name: &str, expanded_cmd: &str, cfg: &CommandConfig) {
        let desc = if cfg.description.is_empty() {
            name.to_string()
        } else {
            cfg.description.clone()
        };
        match cfg.output {
            CommandOutputType::Log => {
                let mut lines = vec![format!("$ {expanded_cmd}")];
                match command::run(expanded_cmd) {
                    Ok(out) => {
                        lines.push(out);
                        lines.push("--- Done ---".to_string());
                    }
                    Err(e) => lines.push(format!("Error: {e}")),
                }
                self.view_stack
                    .push(ActiveView::CommandOutput(CommandOutputView::new(
                        name,
                        desc,
                        lines.join("\n"),
                    )));
            }
            CommandOutputType::Json => {
                let text = match command::run(expanded_cmd) {
                    Ok(out) => format_json_pretty(&out),
                    Err(e) => format!("Error: {e}"),
                };
                self.view_stack
                    .push(ActiveView::CommandOutput(CommandOutputView::new(
                        name, desc, text,
                    )));
            }
            CommandOutputType::Streams | CommandOutputType::Consumers => {
                match command::run(expanded_cmd) {
                    Ok(out) => {
                        self.show_success(format!("Command {name:?} completed:\n{}", out.trim()));
                    }
                    Err(e) => self.show_error(format!("Command {name:?}: {e}")),
                }
            }
        }
    }

    // ── Bookmarks & Global Finder ──────────────────────────────────────────

    pub fn toggle_current_bookmark(&mut self) {
        for view in self.view_stack.iter().rev() {
            let Some(vc) = view.command_context() else {
                continue;
            };
            let bm = if !vc.consumer.is_empty() && !vc.stream.is_empty() {
                Bookmark {
                    resource_type: "consumer".to_string(),
                    name: vc.consumer,
                    stream: vc.stream,
                }
            } else if !vc.stream.is_empty() {
                Bookmark {
                    resource_type: "stream".to_string(),
                    name: vc.stream,
                    stream: String::new(),
                }
            } else if !vc.bucket.is_empty() {
                Bookmark {
                    resource_type: "kv".to_string(),
                    name: vc.bucket,
                    stream: String::new(),
                }
            } else {
                continue;
            };

            if self.cfg.add_bookmark(bm.clone()) {
                let _ = self.cfg.save();
                self.show_success(format!("Bookmarked {}: {}", bm.resource_type, bm.name));
            } else {
                self.cfg.remove_bookmark_match(&bm);
                let _ = self.cfg.save();
                self.show_info(format!("Removed bookmark: {}", bm.name));
            }
            return;
        }
        self.show_warning("Nothing to bookmark on this view");
    }

    pub fn open_bookmarks_finder(&mut self) {
        if self.cfg.bookmarks.is_empty() {
            self.show_info("No bookmarks saved. Press B on a resource view to bookmark.");
            return;
        }
        let items: Vec<FinderItem> = self
            .cfg
            .bookmarks
            .iter()
            .enumerate()
            .map(|(i, bm)| {
                let desc = if bm.stream.is_empty() {
                    bm.resource_type.clone()
                } else {
                    format!("{} (stream: {})", bm.resource_type, bm.stream)
                };
                let (icon, target) = match bm.resource_type.as_str() {
                    "kv" => ("󰌆", FinderTarget::KvStore(bm.name.clone())),
                    "object" => ("󰉕", FinderTarget::ObjectStore(bm.name.clone())),
                    "consumer" => (
                        "󰑐",
                        FinderTarget::Consumer {
                            stream: bm.stream.clone(),
                            consumer: bm.name.clone(),
                        },
                    ),
                    _ => ("󰓦", FinderTarget::Stream(bm.name.clone())),
                };
                FinderItem {
                    id: i.to_string(),
                    label: bm.name.clone(),
                    description: desc,
                    category: bm.resource_type.clone(),
                    icon: icon.to_string(),
                    target,
                }
            })
            .collect();

        self.modal = Some(ActiveModal::Finder(GlobalFinderModal::new(
            "Bookmarks",
            "Search bookmarks...",
            items,
        )));
    }

    pub async fn open_global_finder(&mut self) {
        let mut items = Vec::new();
        if let Ok(streams) = self.provider.list_streams().await {
            for s in streams {
                items.push(FinderItem {
                    id: s.config.name.clone(),
                    label: s.config.name.clone(),
                    description: format!(
                        "{} msgs, {}",
                        format_number(s.state.msgs),
                        format_bytes(s.state.bytes)
                    ),
                    category: "Streams".to_string(),
                    icon: "󰓦".to_string(),
                    target: FinderTarget::Stream(s.config.name),
                });
            }
        }
        if let Ok(kvs) = self.provider.list_kv_stores().await {
            for kv in kvs {
                items.push(FinderItem {
                    id: kv.bucket.clone(),
                    label: kv.bucket.clone(),
                    description: format!(
                        "{} keys, {}",
                        format_number(kv.key_count),
                        format_bytes(kv.bytes)
                    ),
                    category: "KV Stores".to_string(),
                    icon: "󰌆".to_string(),
                    target: FinderTarget::KvStore(kv.bucket),
                });
            }
        }
        if let Ok(objs) = self.provider.list_object_stores().await {
            for os in objs {
                items.push(FinderItem {
                    id: os.bucket.clone(),
                    label: os.bucket.clone(),
                    description: format_bytes(os.size),
                    category: "Object Stores".to_string(),
                    icon: "󰉕".to_string(),
                    target: FinderTarget::ObjectStore(os.bucket),
                });
            }
        }

        self.modal = Some(ActiveModal::Finder(GlobalFinderModal::new(
            "Find Resource (Ctrl+P)",
            "Search streams, KV stores, object stores...",
            items,
        )));
    }

    // ── Rendering ──────────────────────────────────────────────────────────

    pub fn render(&self, frame: &mut Frame) {
        let area = frame.area();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(1),
                Constraint::Length(1),
            ])
            .split(area);

        self.render_top_bar(frame, chunks[0]);
        self.render_main_view(frame, chunks[1]);
        self.render_bottom_bar(frame, chunks[2]);
        self.render_modal_and_toasts(frame, area);
    }

    fn render_top_bar(&self, frame: &mut Frame, area: Rect) {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .split(area);

        let connected = self.provider.is_connected();
        let conn_span = if connected {
            Span::styled(
                " ● Connected ",
                Style::default().fg(self.theme.colors.healthy),
            )
        } else {
            Span::styled(
                " ○ Disconnected ",
                Style::default().fg(self.theme.colors.error),
            )
        };
        let badge_color = if self.profile_badge.contains("(connecting") {
            self.theme.colors.warning
        } else if self.profile_badge.contains("(failed)") {
            self.theme.colors.error
        } else {
            self.theme.colors.accent
        };

        let acct = &self.account_info;
        let err_color = if acct.api.errors > 0 {
            self.theme.colors.error
        } else {
            self.theme.colors.fg_dim
        };

        let row1 = Line::from(vec![
            Span::styled(
                " gnat ",
                Style::default()
                    .fg(self.theme.colors.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            conn_span,
            Span::styled(
                format!("{} ", self.provider.server_url()),
                Style::default().fg(self.theme.colors.fg_dim),
            ),
            Span::styled(
                format!("[{}]  ", self.profile_badge),
                Style::default().fg(badge_color),
            ),
            Span::styled(
                format!("󰍛 {}  ", format_bytes(acct.memory)),
                Style::default().fg(self.theme.colors.accent),
            ),
            Span::styled(
                format!("󰋊 {}  ", format_bytes(acct.store)),
                Style::default().fg(self.theme.colors.accent),
            ),
            Span::styled(
                format!("󰇘 {}  ", acct.api.total),
                Style::default().fg(self.theme.colors.fg_dim),
            ),
            Span::styled(
                format!("󰀨 {} err  ", acct.api.errors),
                Style::default().fg(err_color),
            ),
            Span::styled(
                format!("󰓦 {}  ", acct.streams),
                Style::default().fg(self.theme.colors.accent),
            ),
            Span::styled(
                format!("󰑐 {}", acct.consumers),
                Style::default().fg(self.theme.colors.accent),
            ),
        ]);
        frame.render_widget(
            Paragraph::new(row1).style(Style::default().bg(self.theme.colors.header)),
            rows[0],
        );

        let tabs = Line::from(vec![
            Span::styled(" [1]", Style::default().fg(self.theme.colors.key)),
            Span::styled(
                " Dashboard  ",
                Style::default().fg(self.theme.colors.fg_dim),
            ),
            Span::styled("[2]", Style::default().fg(self.theme.colors.key)),
            Span::styled(" Streams  ", Style::default().fg(self.theme.colors.fg_dim)),
            Span::styled("[3]", Style::default().fg(self.theme.colors.key)),
            Span::styled(" Lag  ", Style::default().fg(self.theme.colors.fg_dim)),
            Span::styled("[4]", Style::default().fg(self.theme.colors.key)),
            Span::styled(" KV  ", Style::default().fg(self.theme.colors.fg_dim)),
            Span::styled("[5]", Style::default().fg(self.theme.colors.key)),
            Span::styled(" Objects  ", Style::default().fg(self.theme.colors.fg_dim)),
            Span::styled("[6]", Style::default().fg(self.theme.colors.key)),
            Span::styled(" Subjects  ", Style::default().fg(self.theme.colors.fg_dim)),
            Span::styled("[7]", Style::default().fg(self.theme.colors.key)),
            Span::styled(" Req/Reply", Style::default().fg(self.theme.colors.fg_dim)),
        ]);
        frame.render_widget(
            Paragraph::new(tabs).style(Style::default().bg(self.theme.colors.bg_dark)),
            rows[1],
        );

        if self.command_bar.is_active() {
            let candidates = self.command_candidates();
            let cand_refs: Vec<&str> = candidates.iter().map(String::as_str).collect();
            let prefix = match self.sub_prompt {
                SubPromptKind::Command | SubPromptKind::None => ": ",
                SubPromptKind::Filter => "Filter: ",
                SubPromptKind::JqFilter => "jq: ",
                SubPromptKind::PipelineFilter => "pipeline: ",
            };
            let mut spans = vec![
                Span::styled(
                    format!(" {prefix}"),
                    Style::default()
                        .fg(self.theme.colors.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    &self.command_bar.input,
                    Style::default().fg(self.theme.colors.fg),
                ),
            ];
            if self.sub_prompt == SubPromptKind::Command
                && let Some(ghost) = self.command_bar.ghost_suggestion(&cand_refs)
            {
                spans.push(Span::styled(
                    ghost,
                    Style::default().fg(self.theme.colors.fg_dim),
                ));
            }
            spans.push(Span::styled(
                "_",
                Style::default().fg(self.theme.colors.accent),
            ));
            frame.render_widget(
                Paragraph::new(Line::from(spans))
                    .style(Style::default().bg(self.theme.colors.bg_dark)),
                rows[2],
            );
        } else {
            let crumbs: Vec<String> = self.view_stack.iter().map(ActiveView::name).collect();
            let crumb_line = Line::from(vec![
                Span::styled(" ", Style::default()),
                Span::styled(
                    crumbs.join(" > "),
                    Style::default()
                        .fg(self.theme.colors.crumb)
                        .add_modifier(Modifier::BOLD),
                ),
            ]);
            frame.render_widget(
                Paragraph::new(crumb_line).style(Style::default().bg(self.theme.colors.bg_dark)),
                rows[2],
            );
        }
    }

    fn render_main_view(&self, frame: &mut Frame, area: Rect) {
        let Some(top) = self.view_stack.last() else {
            return;
        };
        match top {
            ActiveView::Dashboard(v) => v.render(frame, area, &self.theme),
            ActiveView::Streams(v) => v.render(frame, area, &self.theme),
            ActiveView::StreamDetail(v) => v.render(frame, area, &self.theme),
            ActiveView::Consumers(v) => v.render(frame, area, &self.theme),
            ActiveView::ConsumerDetail(v) => v.render(frame, area, &self.theme),
            ActiveView::ConsumerLag(v) => v.render(frame, area, &self.theme),
            ActiveView::KvStores(v) => v.render(frame, area, &self.theme),
            ActiveView::KvDetail(v) => v.render(frame, area, &self.theme),
            ActiveView::KvWatch(v) => v.render(frame, area, &self.theme),
            ActiveView::ObjectStores(v) => v.render(frame, area, &self.theme),
            ActiveView::ObjectDetail(v) => v.render(frame, area, &self.theme),
            ActiveView::MessageBrowser(v) => v.render(frame, area, &self.theme),
            ActiveView::MessageMonitor(v) => v.render(frame, area, &self.theme),
            ActiveView::RequestReply(v) => v.render(frame, area, &self.theme),
            ActiveView::SubjectExplorer(v) => v.render(frame, area, &self.theme),
            ActiveView::Playground(v) => v.render(frame, area, &self.theme),
            ActiveView::CommandOutput(v) => v.render(frame, area, &self.theme),
            ActiveView::Debug(v) => v.render(frame, area, &self.theme),
        }
    }

    fn render_bottom_bar(&self, frame: &mut Frame, area: Rect) {
        let hints = self
            .view_stack
            .last()
            .map(ActiveView::hints)
            .unwrap_or_default();
        render_key_hints(frame, area, &hints, &self.theme);
    }

    fn render_modal_and_toasts(&self, frame: &mut Frame, area: Rect) {
        if let Some(ref modal) = self.modal {
            match modal {
                ActiveModal::Help(m) => m.render(frame, area, &self.theme),
                ActiveModal::ThemeSelector(m) => m.render(frame, area, &self.theme),
                ActiveModal::ProfileSelector(m) => m.render(frame, area, &self.theme),
                ActiveModal::ProfileForm(m) => m.render(frame, area, &self.theme),
                ActiveModal::ConfirmDelete(m) => m.render(frame, area, &self.theme),
                ActiveModal::Confirm(m) => m.render(frame, area, &self.theme),
                ActiveModal::Form(m) => m.render(frame, area, &self.theme),
                ActiveModal::Finder(m) => m.render(frame, area, &self.theme),
                ActiveModal::SubjectBreakdown(m) => m.render(frame, area, &self.theme),
                ActiveModal::KvHistory(m) => m.render(frame, area, &self.theme),
                ActiveModal::KvDiff(m) => m.render_modal(frame, area, &self.theme),
                ActiveModal::ResponsePreview { title, text } => {
                    let modal_area = centered_fixed_rect(70, 20, area);
                    frame.render_widget(Clear, modal_area);
                    let block = Block::default()
                        .title(format!(" {title} (<Esc> Close) "))
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(self.theme.colors.accent))
                        .style(Style::default().bg(self.theme.colors.bg_light));
                    frame.render_widget(
                        Paragraph::new(text.clone())
                            .style(Style::default().fg(self.theme.colors.fg))
                            .block(block),
                        modal_area,
                    );
                }
            }
        }

        // Render up to 3 active toasts at bottom-right
        for (i, toast) in self.toasts.iter().rev().take(3).enumerate() {
            let w = (toast.message.len() as u16 + 6)
                .clamp(24, 56)
                .min(area.width);
            let h = 3_u16;
            let x = area.x + area.width.saturating_sub(w + 1);
            let y = area
                .y
                .saturating_add(area.height.saturating_sub(((i as u16) + 1) * h + 1));
            let rect = Rect::new(x, y, w, h);
            frame.render_widget(Clear, rect);
            let border_color = match toast.kind {
                ToastKind::Success => self.theme.colors.healthy,
                ToastKind::Error => self.theme.colors.error,
                ToastKind::Warning => self.theme.colors.warning,
                ToastKind::Info => self.theme.colors.accent,
            };
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(border_color))
                .style(Style::default().bg(self.theme.colors.bg_light));
            frame.render_widget(
                Paragraph::new(format!(" {}", toast.message))
                    .style(Style::default().fg(self.theme.colors.fg))
                    .block(block),
                rect,
            );
        }
    }
}
