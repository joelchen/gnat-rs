# Gnat-RS (`gnat-rs`) System Architecture

> **Source Repository**: `galaxy-io/gnat` (Go)
> **Rust Edition / MSRV**: Rust `2024` edition (`rustc 1.85+`)
> **Architectural Objectives**: A single-crate NATS JetStream terminal UI. The `gnat` binary owns a `ratatui` / `crossterm` event loop over an `Arc<dyn Provider>`. `RealClient` speaks the NATS client protocol through `async-nats` (core publish/request, JetStream streams and consumers, KV, object store, and `$JS.EVENT.ADVISORY.>`). `MockProvider` supplies the same contract in memory. Themes come from `galaxy-tui-core` (26 built-in palettes, default `tokyonight-night`). Message payloads are inspected with a jq-like JSONPath walker and a 14-stage functional pipeline. Profiles, bookmarks, and user commands persist as XDG YAML.

---

## 1. Go-to-Rust Package & Module Mapping

`gnat-rs` is one library crate (`gnat_rs`) with two binaries (`gnat`, `seeder`). Go packages map onto modules inside that crate.

| Go Package / File (`galaxy-io/gnat`) | Responsibility in Go | Rust Module (`gnat-rs`) |
|---|---|---|
| `cmd/gnat/gnat.go` | CLI flags, splash, connection retry, TUI event loop | `gnat` binary (`src/main.rs`: `CliArgs`, `connect_with_backoff`, `run_tui`) |
| `cmd/seeder/seeder.go` | JetStream dataset seeder and live publisher / responder | `seeder` binary (`src/bin/seeder.rs`: `SeederArgs`) |
| `internal/config/config.go` | Profiles, TLS, bookmarks, user commands, YAML load/save | `config` (`Config`, `ConnectionConfig`, `TLSConfig`, `CommandConfig`, `Bookmark`) |
| `internal/config/xdg.go` | `$XDG_CONFIG_HOME/gnat`, `~/.config/gnat`, `~/.gnat` | `config::xdg` |
| `internal/config/themes.go` | Default theme name and theme registry | `config::themes` (re-exports `galaxy-tui-core`) |
| `internal/logger/logger.go` | Debug log file plus recent-line buffer | `logger` |
| `internal/clipboard/clipboard.go` | OS clipboard with an in-memory copy buffer | `clipboard` |
| `internal/command/command.go` | `{placeholder}` expansion, `nats` flag injection, process execution | `command` |
| `internal/nats/provider.go` | NATS / JetStream operation interface and domain models | `nats::provider` (`Provider`, `Subscription`, `KVWatcher`) |
| `internal/nats/client.go` | Live client | `nats::client` (`RealClient`, `parse_advisory`) |
| Seeder fixtures used by `--mock` | In-memory JetStream dataset | `nats::mock` (`MockProvider`) |
| `internal/view/json.go` | Display JSON (no HTML escaping, preserved integer text) | `eval::json` |
| `internal/view/jsonpath.go` | `.field`, `[idx]`, `[*]` | `eval::jsonpath` |
| `internal/view/pipeline.go` | Multi-stage payload pipeline | `eval::pipeline` |
| `internal/view/parse.go` | Byte sizes, durations, sparklines, rates | `eval::parse` |
| `internal/view/app.go` | View stack, key routing, command bar, toasts, theme and profile modals | `ui::app` (`App`, `ActiveView`, `ActiveModal`) |
| `internal/view/preview.go` | Scrollable text, master/detail focus, revision diffs | `ui::preview` |
| `internal/view/{dashboard,stream_list,stream_detail,consumer_list,consumer_detail,consumer_lag,kv_list,kv_detail,kv_watch,object_list,object_detail,message_browser,message_monitor,request_reply,subject_explorer,playground,confirm,create_forms,profile_modal,finder,command_output,debug}.go` | Feature views and modals | `ui::views::*` (one module per view) |

---

## 2. Rust Architecture & Dependency Graph

### 2.1 Module Dependency Graph

The library root (`gnat_rs`) declares seven modules. The `gnat` binary composes them. Views never open a NATS socket themselves; they call `Arc<dyn Provider>`.

```mermaid
flowchart TD
    BIN["gnat binary\nCliArgs, connect_with_backoff, run_tui"]
    SEED["seeder binary\nSeederArgs"]
    UI["ui\napp, preview, views"]
    NATS["nats\nprovider, client, mock"]
    EVAL["eval\njson, jsonpath, pipeline, parse"]
    CFG["config\nxdg, themes"]
    CMD["command"]
    CLIP["clipboard"]
    LOG["logger"]

    ANATS["async-nats\nClient + JetStream"]
    TUI["galaxy-tui-core\nthemes, KeyHint, TableNavState, CommandBarState"]
    RT["ratatui + crossterm"]
    TOKIO["tokio\nruntime, mpsc, tasks"]

    BIN --> UI
    BIN --> NATS
    BIN --> CFG
    BIN --> EVAL
    BIN --> LOG
    BIN --> RT
    BIN --> TOKIO

    SEED --> NATS
    SEED --> CFG
    SEED --> EVAL

    UI --> NATS
    UI --> EVAL
    UI --> CFG
    UI --> CMD
    UI --> CLIP
    UI --> LOG
    UI --> TUI
    UI --> RT

    NATS --> CFG
    NATS --> ANATS
    NATS --> TOKIO

    CFG --> TUI
    CMD --> TOKIO
```

`MockProvider` implements `Provider` without `async-nats`. `RealClient` is the only module that dials a server. `eval` has no dependency on `nats` or `ui`.

### 2.2 Directory Tree

```text
gnat-rs/
├── Cargo.toml                  # Crate gnat-rs, lib gnat_rs, bins gnat and seeder; edition 2024; unsafe_code forbid
├── ARCHITECTURE.md             # This document
├── README.md
├── src/
│   ├── lib.rs                  # Public modules: clipboard, command, config, eval, logger, nats, ui
│   ├── main.rs                 # gnat: clap CliArgs, Go-style single-dash normalization, TUI loop
│   ├── logger.rs               # 500-line ring buffer; optional debug-YYYYMMDD-HHMMSS.log
│   ├── clipboard.rs            # pbcopy / xclip / xsel / wl-copy / clip, plus LAST_COPIED
│   ├── command.rs              # CommandContext, expand_cmd, inject_connection_flags, run / run_streaming
│   ├── bin/
│   │   └── seeder.rs           # seeder: --url --live --rate --stats --extra --responder --mock
│   ├── config/
│   │   ├── mod.rs              # Config, ConnectionConfig, TLSConfig, CommandConfig, Bookmark
│   │   ├── xdg.rs              # config_dir, config_path, ensure_config_dir
│   │   └── themes.rs           # Re-exports DEFAULT_THEME, THEME_NAMES, resolve_theme
│   ├── eval/
│   │   ├── mod.rs              # EvalError
│   │   ├── json.rs             # marshal_display_json, format_json_pretty, format_preview_payload
│   │   ├── jsonpath.rs         # PathSegment, evaluate_jsonpath, walk_path
│   │   ├── pipeline.rs         # Pipeline, PipelineStage, 14 stages
│   │   └── parse.rs            # parse_bytes, parse_duration, mini_sparkline, format_rate
│   ├── nats/
│   │   ├── mod.rs              # Re-exports Provider models, RealClient, MockProvider
│   │   ├── provider.rs         # Provider, Subscription, KVWatcher, stream/consumer/KV/object types
│   │   ├── client.rs           # RealClient over async-nats; parse_advisory
│   │   └── mock.rs             # MockProvider seeded with ORDERS, EVENTS, LOGS, NOTIFICATIONS, METRICS
│   └── ui/
│       ├── mod.rs              # app, preview, views
│       ├── app.rs              # App, ActiveView, ActiveModal, key routing, channel drain
│       ├── preview.rs          # ScrollTextView, MasterDetailLayout, ScrollableDiffViewer
│       └── views/
│           ├── mod.rs
│           ├── dashboard.rs            # Throughput sparklines, ratatui Gauge, advisories
│           ├── stream_list.rs          # Stream table, bulk delete/purge
│           ├── stream_detail.rs        # Stream config/state, SubjectBreakdownModal
│           ├── consumer_list.rs
│           ├── consumer_detail.rs
│           ├── consumer_lag.rs         # Cross-stream lag table
│           ├── kv_list.rs
│           ├── kv_detail.rs            # Key order toggle, KvHistoryModal
│           ├── kv_watch.rs             # Live KV watch, 500 retained entries
│           ├── object_list.rs
│           ├── object_detail.rs
│           ├── message_browser.rs      # Sequence pages: 8 MiB or 50 messages
│           ├── message_monitor.rs      # Live ring: 64 MiB or 500 messages
│           ├── request_reply.rs
│           ├── subject_explorer.rs     # Subject trie, strip_wildcard
│           ├── playground.rs           # Publish pane plus live subscription
│           ├── create_forms.rs         # Stream, consumer, KV, object, JSON import forms
│           ├── confirm.rs              # ConfirmDeleteModal, ConfirmModal
│           ├── profile_modal.rs
│           ├── finder.rs               # GlobalFinderModal
│           ├── command_output.rs
│           └── debug.rs                # DebugScreenView, VERSION, PONS
└── tests/
    └── gnat_suite.rs           # Integration tests against the library and ratatui::TestBackend
```

---

## 3. Go-to-Rust Idiom, Memory & Concurrency Mapping

### 3.1 Goroutines, Channels & the UI Loop

| Go Construct (`galaxy-io/gnat`) | Rust Idiom (`gnat-rs`) | Architectural Justification |
|---|---|---|
| `main` goroutine plus background NATS callbacks | `#[tokio::main]` on `gnat` and `seeder`. The TUI loop in `run_tui` is a single task: `terminal.draw`, `event::poll(50ms)`, `App::handle_key`, and a refresh timer (default 2s, `--refresh` via `parse_duration`). | The frame loop stays on the runtime thread. Blocking OS clipboard and user-command processes use `std::process::Command` off the NATS client path. |
| Connection retry loop | `connect_with_backoff`: up to 5 attempts, 5s `tokio::time::timeout` around `RealClient::connect`, backoff from 1s doubling to 10s. | A failed dial returns `Err(String)` and the process exits before raw mode. `--mock` skips dialing and installs `MockProvider::new_seeded`. |
| Subscription callbacks delivering messages into the UI | `tokio::sync::mpsc` senders stored by the provider. `RealClient` runs each subscription, KV watch, and advisory feed as `tokio::spawn` tasks. `App` holds `live_msg_rx`, `kv_watch_rx`, and `advisory_rx` and drains them with `try_recv` in `drain_background_channels` before every frame. | The render path never `.await`s on a subscription. Dropping or aborting the `JoinHandle` (`Subscription::unsubscribe`, `KVWatcher::stop`) stops the task. |
| `context` cancellation on view pop | `TaskSubscription` / `TaskKVWatcher` hold `Arc<AtomicBool>` plus `JoinHandle::abort`. `App` also drops the matching `Receiver` when the view stops. | Ephemeral consumers and core subscriptions end when the monitor, playground, or KV watch leaves the stack. |
| Shared `*nats.Conn` swapped on profile change | `RealClient.conn: RwLock<Arc<InnerConn>>`. `reconnect` dials a new `async_nats::Client` and JetStream context, then replaces the `Arc`. Readers clone the `Arc` under a read lock and use it without holding the lock across `.await`. | The `Provider` object the UI holds stays the same `Arc<dyn Provider>` for the process. Profile switches replace the connection inside it. JetStream enablement is cached in `js_probe: AsyncMutex<Option<bool>>` and cleared on reconnect. |
| In-memory mock server | `MockProvider.state: Arc<RwLock<MockState>>`. Publishes fan out to matching `MockSubEntry` senders under the write lock. | Tests and `--mock` exercise the same `Provider` methods and channel types as the live client. |

### 3.2 Interfaces, Errors & Ownership

- Go `Provider`, `Subscription`, and `KVWatcher` interfaces are `async_trait` traits bounded `Send + Sync`. The binary stores the client as `Arc<dyn Provider>`. `App.provider` is that same `Arc`.
- `Subscription` and `KVWatcher` are returned as `Box<dyn …>` so the UI can stop them without knowing whether the backend is `RealClient` or `MockProvider`.
- Domain errors are `thiserror` enums: `NatsError` (`Connection`, `JetStream`, `NotFound`, `Timeout`, `InvalidConfig`), `ConfigError`, `EvalError`, `CommandError`, `ClipboardError`. Library paths return `Result`. The binary prints the error and exits.
- `Config` and `ConnectionConfig` are owned `String` / `BTreeMap` values. `ConnectionConfig::expand_env` returns a new config; the YAML on disk keeps `$VAR` and `~/` text. Profile commands override global commands in `Config::get_merged_commands`.
- `delete_profile` refuses the active profile (`ConfigError::DeleteActiveProfile`). `ensure_defaults` keeps a non-empty theme, at least one profile, and an `active_profile` that exists in the map.
- Payload bytes are owned `Vec<u8>` on `RawMessage`, `LiveMessage`, and `KVEntry`. Pipeline execution parses them into `serde_json::Value` and pretty-prints with `marshal_display_json`.
- `unsafe_code` is forbidden for the crate. `lib.rs`, `main.rs`, and `src/bin/seeder.rs` deny `clippy::unwrap_used` and `clippy::expect_used` outside tests (`#![cfg_attr(not(test), deny(...))]`).

---

## 4. Core Rust Trait & Type Signatures

```rust
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;
use tokio::sync::{RwLock, mpsc};

use crate::config::ConnectionConfig;
use crate::eval::EvalError;

pub type Result<T> = std::result::Result<T, NatsError>;

#[derive(Debug, thiserror::Error)]
pub enum NatsError {
    #[error("NATS connection error: {0}")]
    Connection(String),
    #[error("JetStream error: {0}")]
    JetStream(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("request timeout: {0}")]
    Timeout(String),
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),
}

/// Live connection. `conn` is swapped wholesale on `reconnect`.
pub struct RealClient {
    conn: RwLock<Arc<InnerConn>>, // InnerConn { client, js, url, domain, tls }
    adv_task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    js_probe: tokio::sync::Mutex<Option<bool>>,
}

/// In-memory Provider. `state` is shared so cloned handles see the same streams.
pub struct MockProvider {
    state: Arc<RwLock<MockState>>,
}

pub trait Subscription: Send + Sync {
    fn unsubscribe(&self);
}

pub trait KVWatcher: Send + Sync {
    fn stop(&self);
}

/// Every NATS and JetStream call the TUI makes. Implemented by `RealClient` and `MockProvider`.
#[async_trait]
pub trait Provider: Send + Sync {
    fn close(&self);
    fn is_connected(&self) -> bool;
    fn connection_stats(&self) -> ConnectionStats;
    fn server_info(&self) -> ServerInfo;
    async fn rtt(&self) -> Result<Duration>;
    fn server_url(&self) -> String;
    async fn reconnect(&self, cfg: &ConnectionConfig) -> Result<()>;

    async fn jetstream_enabled(&self) -> bool;
    async fn account_info(&self) -> Result<AccountInfo>;

    async fn list_streams(&self) -> Result<Vec<StreamInfo>>;
    async fn get_stream_info(&self, name: &str) -> Result<StreamInfo>;
    async fn create_stream(&self, cfg: StreamConfig) -> Result<StreamInfo>;
    async fn update_stream(&self, cfg: StreamConfig) -> Result<StreamInfo>;
    async fn delete_stream(&self, name: &str) -> Result<()>;
    async fn stream_name_by_subject(&self, subject: &str) -> Result<String>;
    async fn stream_subjects(&self, stream_name: &str) -> Result<HashMap<String, u64>>;
    async fn purge_stream(&self, name: &str) -> Result<()>;
    async fn purge_stream_subject(&self, name: &str, subject: &str) -> Result<()>;
    async fn get_message(&self, stream_name: &str, seq: u64) -> Result<RawMessage>;
    async fn get_last_message_for_subject(&self, stream_name: &str, subject: &str) -> Result<RawMessage>;
    async fn get_recent_messages_for_subject(
        &self, stream_name: &str, subject: &str, max_bytes: usize, max_msgs: usize,
    ) -> Result<Vec<RawMessage>>;
    async fn delete_message(&self, stream_name: &str, seq: u64) -> Result<()>;

    async fn list_consumers(&self, stream_name: &str) -> Result<Vec<ConsumerInfo>>;
    async fn get_consumer_info(&self, stream_name: &str, consumer_name: &str) -> Result<ConsumerInfo>;
    async fn create_consumer(&self, stream_name: &str, cfg: ConsumerConfig) -> Result<ConsumerInfo>;
    async fn update_consumer(&self, stream_name: &str, cfg: ConsumerConfig) -> Result<ConsumerInfo>;
    async fn delete_consumer(&self, stream_name: &str, consumer_name: &str) -> Result<()>;

    async fn list_kv_stores(&self) -> Result<Vec<KeyValueStoreStatus>>;
    async fn list_kv_keys(&self, bucket: &str) -> Result<Vec<String>>;
    async fn get_kv_entry(&self, bucket: &str, key: &str) -> Result<KVEntry>;
    async fn get_kv_revision(&self, bucket: &str, key: &str, revision: u64) -> Result<KVEntry>;
    async fn get_kv_history(&self, bucket: &str, key: &str) -> Result<Vec<KVEntry>>;
    async fn put_kv(&self, bucket: &str, key: &str, value: Vec<u8>) -> Result<u64>;
    async fn delete_kv_key(&self, bucket: &str, key: &str) -> Result<()>;
    async fn create_kv(&self, cfg: KeyValueConfig) -> Result<KeyValueStoreStatus>;
    async fn delete_kv(&self, bucket: &str) -> Result<()>;
    async fn watch_kv(&self, bucket: &str, tx: mpsc::Sender<KVWatchEvent>) -> Result<Box<dyn KVWatcher>>;

    async fn list_object_stores(&self) -> Result<Vec<ObjectStoreStatus>>;
    async fn create_object_store(&self, cfg: ObjectStoreConfig) -> Result<ObjectStoreStatus>;
    async fn delete_object_store(&self, bucket: &str) -> Result<()>;
    async fn list_objects(&self, bucket: &str) -> Result<Vec<ObjectInfo>>;
    async fn delete_object(&self, bucket: &str, name: &str) -> Result<()>;
    async fn put_object(&self, bucket: &str, name: &str, data: Vec<u8>) -> Result<ObjectInfo>;

    async fn request(
        &self, subject: &str, data: Vec<u8>,
        headers: HashMap<String, Vec<String>>, timeout: Duration,
    ) -> Result<RequestResponse>;
    async fn publish(
        &self, subject: &str, data: Vec<u8>, headers: HashMap<String, Vec<String>>,
    ) -> Result<()>;

    async fn subscribe_advisories(&self, tx: mpsc::Sender<Advisory>) -> Result<()>;
    fn unsubscribe_advisories(&self);
    async fn subscribe(&self, subject: &str, tx: mpsc::Sender<LiveMessage>) -> Result<Box<dyn Subscription>>;
    async fn subscribe_jetstream(
        &self, subject: &str, policy: DeliverPolicy, tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>>;
    async fn subscribe_jetstream_stream(
        &self, stream_name: &str, policy: DeliverPolicy, tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>>;
}

/// NATS token match. An empty pattern or `>` matches every subject.
/// `*` matches one token. `>` matches the remainder and must not be the only reason a shorter subject matches.
pub fn subject_matches(pattern: &str, subject: &str) -> bool;

pub enum PathSegment {
    Field(String),
    Index(isize),
    Wildcard,
}

pub trait PipelineStage: std::fmt::Debug + Send + Sync {
    fn process(&self, input: Value) -> Result<Value, EvalError>;
    fn stage_name(&self) -> String;
}

pub struct Pipeline {
    stages: Vec<Box<dyn PipelineStage>>,
    raw: String,
}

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

pub struct App {
    pub provider: Arc<dyn Provider>,
    pub cfg: Config,
    pub active_profile: String,
    pub theme: ParsedTheme,
    pub view_stack: Vec<ActiveView>,
    pub modal: Option<ActiveModal>,
    pub should_quit: bool,
    pub live_msg_rx: Option<mpsc::Receiver<LiveMessage>>,
    pub live_sub: Option<Box<dyn Subscription>>,
    pub kv_watch_rx: Option<mpsc::Receiver<KVWatchEvent>>,
    pub kv_watcher: Option<Box<dyn KVWatcher>>,
    pub advisory_rx: Option<mpsc::Receiver<Advisory>>,
    // command bar, toasts, account_info, profile badge
}
```

Invariants enforced in code:

- JetStream policy enums (`RetentionPolicy`, `StorageType`, `DiscardPolicy`, `AckPolicy`, `DeliverPolicy`, `ReplayPolicy`) serde-rename to the lowercase or snake_case tokens the TUI and mock dataset use. Unlimited stream limits are the sentinel `-1` (`max_msgs`, `max_bytes`, `max_msg_size`, `max_consumers`, `max_msgs_per_subject`).
- `DeliverPolicy::cycle_next` rotates `All → Last → New → LastPerSubject → All`. `ByStartSequence` and `ByStartTime` return to `All`.
- A pipeline expression splits on top-level `|` only (parentheses nest). Stages are `select`, `map`, `sort_by`, `group_by`, `first`, `last`, `sort`, `unique`, `length`, `flatten`, `keys`, `values`, `reverse`, and a leading `.path` select. A stage error becomes `EvalError::PipelineStage { stage, source }`.
- `expand_cmd` shell-quotes every substituted value. Unknown names, empty values, and missing `{n}` positionals are `CommandError`. `inject_connection_flags` rewrites only commands that start with `nats `.
- Message monitor retention is `MAX_RETAINED_BYTES` (64 MiB) and `MAX_RETAINED_MSGS` (500). The browser page is `BROWSER_PAGE_BYTES` (8 MiB) and `BROWSER_PAGE_MSGS` (50). KV watch keeps `MAX_WATCH_ENTRIES` (500). Toasts older than 3 seconds are dropped on drain. The debug logger keeps 500 formatted lines.
- `App` starts on `ActiveView::Dashboard`. Advisories apply only to the dashboard at the bottom of the stack. Live messages apply to the top `MessageMonitor` or `Playground`. KV events apply to the top `KvWatch`.

---

## 5. NATS Client, Configuration & CLI

1. **NATS client protocol (`async-nats` 0.38)**:
   - `RealClient::dial` builds `ConnectOptions` named `gnat-tui` with `retry_on_initial_connect`. Auth is credentials file, token, user/password, or NKey seed file, taken from the expanded `ConnectionConfig`. TLS is enabled for `tls://` URLs, a configured CA (`add_root_certificates` + `require_tls`), or a client cert/key pair (`add_client_certificate` + `require_tls`).
   - An empty URL becomes `nats://localhost:4222`. An empty JetStream domain uses `jetstream::new`; a set domain uses `jetstream::with_domain`.
   - Stream, consumer, KV, and object operations use the `async-nats` JetStream APIs (`stream::Config`, pull consumers, `kv`, `object_store`). Core publish and request use the client directly. Headers are `async_nats::HeaderMap`.
   - Advisories subscribe to `$JS.EVENT.ADVISORY.>`. `parse_advisory` fills `advisory_type`, `stream`, and `consumer` from the subject tokens and, when the payload is a JSON object, replaces `advisory_type` with the `type` string.
   - `subject_matches` is the local `*` / `>` matcher used by the mock fan-out and subject helpers. `strip_wildcard` feeds the subject explorer trie.

2. **XDG YAML configuration**:
   - `config_path` is `config.yaml` under `config_dir`. Resolution order: non-empty `$XDG_CONFIG_HOME/gnat`, else `$HOME/.config/gnat` when `~/.config` is a directory, else `$HOME/.gnat`, else `.gnat` when home is unset.
   - `Config::load` returns `default_config` when the file is absent (`theme: tokyonight-night`, profile `default` at `nats://localhost:4222`). `save` creates the directory and writes `serde_yaml`.
   - Document fields: `theme`, `active_profile`, `profiles` (`url`, `tls.cert` / `key` / `ca` / `server_name` / `skip_verify`, `credentials`, `token`, `user`, `password`, `nkey`, `domain`, per-profile `commands`), global `commands` (`description`, `cmd`, `output` of `log` | `json` | `streams` | `consumers`, `confirm`), and `bookmarks` (`type`, `name`, optional `stream`).
   - `expand_env_str` expands `~/` and `$VAR` / `${VAR}` on URL, credentials, token, password, and NKey before dialing. User and domain strings are copied as stored.

3. **CLI**:
   - `gnat` flags (`clap`, with single-dash aliases such as `-url` rewritten to `--url`): `--profile` / `--context`, `--url`, `--creds`, `--nkey`, `--tlscert`, `--tlskey`, `--tlsca`, `--theme`, `--refresh`, `--mock`, `--debug`, `--version` / `-V`. Version prints `gnat {VERSION}` plus optional `GNAT_GIT_COMMIT` and `GNAT_BUILD_DATE`.
   - `--debug` opens `<config_dir>/debug-<timestamp>.log`. The in-memory ring records lines either way.
   - `seeder` flags: `--url` (default `nats://localhost:4222`), `--live`, `--rate` (default `500ms`), `--stats`, `--extra`, `--responder`, `--mock`. It uses `RealClient` or `MockProvider` and the same stream, consumer, KV, and object config types.

4. **Mock dataset**:
   - `MockProvider::new_seeded` builds streams `ORDERS`, `EVENTS`, `LOGS`, `NOTIFICATIONS`, and `METRICS`; KV buckets `config`, `sessions`, `feature-flags`, and `cache`; object buckets `uploads`, `backups`, and `templates`; plus advisories and request/reply responders. `long_kv_test_value` is an 80-item JSON document of at least 10_000 bytes used by the KV preview tests. Object digests are SHA-256.

5. **Themes**:
   - `THEME_NAMES` in `galaxy-tui-core` (re-exported by `config::themes`) lists 26 identifiers: `catppuccin-frappe`, `catppuccin-latte`, `catppuccin-macchiato`, `catppuccin-mocha`, `dracula`, `dracula-light`, `everforest-dark`, `everforest-light`, `github-dark`, `github-light`, `gruvbox-dark`, `gruvbox-light`, `kanagawa`, `monokai`, `nord`, `onedark`, `onelight`, `rosepine`, `rosepine-dawn`, `rosepine-moon`, `solarized-dark`, `solarized-light`, `tokyonight-day`, `tokyonight-moon`, `tokyonight-night`, `tokyonight-storm`.
   - `ThemeSelectorModal` previews with `resolve_theme` while `j` / `k` move. Enter saves `cfg.theme`. Escape restores `original_theme`.

---

## 6. Testing & Verification Strategy

Verification is the integration suite `tests/gnat_suite.rs` (`tempfile` is a dev-dependency). The suite contains 16 test functions: 15 `#[test]` and one `#[tokio::test]`. There are no `#[cfg(test)]` modules under `src/`, and the crate does not use `proptest` or `testcontainers`.

The functions cover:

- `test_long_kv_test_value` — seeded long KV JSON size.
- `test_marshal_display_json`, `test_format_json_pretty_preserves_content`, `test_format_preview_payload`, `test_json_query_results_preserve_html_characters`, `test_json_preview_indentation` — display JSON and HTML-sensitive characters.
- `test_render_kv_value_preserves_content`, `test_order_kv_keys` — KV detail rendering and key order.
- `test_escape_dynamic_text`, `test_handle_text_view_scroll`, `test_handle_master_detail_preview` — preview widgets.
- `test_jsonpath_and_all_14_pipeline_stages` — JSONPath and every pipeline stage.
- `test_parse_helpers_and_sparkline` — byte, duration, and sparkline parsers.
- `test_config_and_command_expansion` — YAML config round-trip and `expand_cmd` / connection flags.
- `test_subject_matching_and_wildcard_stripping` — `subject_matches` and subject-explorer wildcards.
- `test_mock_provider_and_all_tui_views_render_and_navigate` — `MockProvider` stream, consumer, KV, and object listings, plus `App` render and key navigation on `ratatui::backend::TestBackend`.

Static checks declared in the crate:

- `[lints.rust] unsafe_code = "forbid"`.
- `[lints.clippy]`: `all` and `pedantic` at `warn` with priority `-1`. Allows include `module_name_repetitions`, `missing_errors_doc`, `missing_panics_doc`, `must_use_candidate`, `too_many_lines`, `too_many_arguments`, `cast_possible_truncation`, `cast_sign_loss`, `cast_possible_wrap`, `type_complexity`, `large_enum_variant`, and the other allows listed in `Cargo.toml`.
- `clippy::unwrap_used` and `clippy::expect_used` are denied for non-test builds of the library, the `gnat` binary, and the `seeder` binary via crate attributes. The integration suite is test code and uses `unwrap` on assertions.

No CI workflow file in this crate defines a further gate. The local check that matches the lint tables is `cargo test` (and `cargo clippy` against the lints above).
