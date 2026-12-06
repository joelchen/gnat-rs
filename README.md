<div align="center">

# gnat (`gnat-rs`)

A [NATS](https://nats.io) JetStream TUI that won't bug you — written in Rust (`2024 edition`)

[![GitHub Release](https://img.shields.io/github/v/release/galaxy-io/gnat)](https://github.com/galaxy-io/gnat/releases)
[![License](https://img.shields.io/github/license/galaxy-io/gnat)](https://github.com/galaxy-io/gnat/blob/main/LICENSE)
[![Rust: 2024 Edition](https://img.shields.io/badge/rust-2024_edition-orange.svg)](Cargo.toml)
![GitHub Downloads](https://img.shields.io/github/downloads/galaxy-io/gnat/total)
[![Ask DeepWiki](https://img.shields.io/badge/DeepWiki-Ask-7B3FE4)](https://deepwiki.com/galaxy-io/gnat)

</div>

<p align="center">
  <img src="./assets/gnat_demo.gif" alt="Gnat" width="800">
</p>

`gnat-rs` is a complete Rust (`2024 edition`) port of [galaxy-io/gnat](https://github.com/galaxy-io/gnat), built with `ratatui`, `crossterm`, `async-nats`, and `galaxy-tui-core`.

## Architecture

For a deep dive into the crate layout, Go-to-Rust design mappings, and core traits, see [ARCHITECTURE.md](./ARCHITECTURE.md).

## Features

**Stream Management**

- Browse, create, update, delete, and purge streams
- View stream details, subjects, and message counts
- Import stream configurations from JSON
- Purge by subject

**Consumer Management**

- List, create, update, and delete consumers
- Real-time consumer lag monitoring dashboard
- Inspect consumer details and delivery state

**Key-Value Stores**

- Browse KV buckets and keys
- Get, put, and delete key-value entries
- Live watch mode for real-time change tracking

**Object Stores**

- Browse object store buckets
- Upload and download objects

**Messaging**

- Message browser with sequence-based navigation and search
- Live message monitor with configurable delivery policies
- Request/Reply tester with header support
- Pub/Sub playground for publishing messages to subjects

**Navigation & Search**

- Global fuzzy finder (`Ctrl+P`) to jump to any resource
- Command bar (`:`) with tab completion and built-in commands
- Bookmarks for quick access to frequently used resources
- JSONPath and 14-stage functional pipeline filtering (`select`, `map`, `sort_by`, `group_by`, etc.) for JSON message payloads

**Connection Profiles**

- Save multiple NATS server configurations
- TLS/mTLS, NKey, token, credentials file, and user/password auth
- Environment variable expansion for sensitive fields (`$MY_TOKEN`)
- JetStream domain support
- Quick profile switching with `P` key
- Built-in `--mock` mode pre-populated with realistic streams, consumers, KV buckets, and object stores

**Customization**

- 26 built-in color themes (TokyoNight, Catppuccin, Dracula, Nord, Gruvbox, One Dark, Solarized, Rosé Pine, Kanagawa, Everforest, Monokai, GitHub)
- Live theme preview while selecting (`T`)
- Custom user commands with template variables and configurable output modes

## Installation

### From Source (Cargo)

```bash
cargo install --path .
```

### Brew

```bash
brew install --cask galaxy-io/tap/gnat
```

### Build Locally

```bash
git clone https://github.com/galaxy-io/gnat.git
cd gnat-rs
cargo build --release --bins
# Binaries produced: ./target/release/gnat and ./target/release/seeder
```

## Usage

```bash
gnat                               # connects to nats://localhost:4222
gnat --profile prod                # use a named profile
gnat --url nats://nats.example.com # override server URL
gnat --mock                        # run with built-in mock JetStream dataset
```

### Command Line Flags

| Flag | Description |
|------|-------------|
| `--profile` / `--context` | Connection profile name (from config) |
| `--url` | NATS server URL (overrides profile) |
| `--creds` | Path to credentials file (overrides profile) |
| `--nkey` | Path to NKey seed file |
| `--tlscert` / `--tlskey` / `--tlsca` | TLS client certificate, key, and CA paths |
| `--theme` | Color theme (overrides config) |
| `--refresh` | Refresh interval in seconds |
| `--mock` | Use in-memory mock NATS JetStream provider |
| `--debug` | Enable debug logging |
| `--version` / `-V` | Print version and exit |

### Keybindings

**Navigation**
| Key | Action |
|-----|--------|
| `j` / `k` | Navigate down / up |
| `g` / `G` | Jump to top / bottom |
| `Enter` | Select / expand |
| `Esc` / `Backspace` | Go back |
| `Tab` | Switch panes |
| `1`–`7` | Quick jump between primary views |
| `q` | Quit (from root view) |

**Global**
| Key | Action |
|-----|--------|
| `?` | Show help |
| `T` | Theme selector (26 themes with live preview) |
| `P` | Profile selector |
| `B` | Bookmark current resource |
| `Ctrl+P` | Fuzzy finder |
| `:` | Command mode |
| `/` | Filter current table / payload |

### Commands

```
:streams, :s                      Streams list
:kv, :k                           KV stores
:objects, :obj                     Object stores
:dashboard, :d                    Dashboard
:monitor, :m                      Message monitor
:lag, :cl                         Consumer lag dashboard
:request, :req                    Request/Reply tester
:subjects, :subj                  Subject explorer
:playground, :play                Pub/Sub playground
:stream <name>                    Navigate to stream
:consumer <stream> <name>         Navigate to consumer
:watch <bucket>                   Watch KV bucket
:pub <subject> <data>             Publish message
:purge <stream>                   Purge stream
:bookmarks, :bm                   Show bookmarks
:profile, :p                      Switch profiles
:quit, :q                         Exit
```

## Configuration

Configuration is stored in `~/.config/gnat/config.yaml` (or `$XDG_CONFIG_HOME/gnat/config.yaml`).

```yaml
theme: tokyonight-night
active_profile: local

profiles:
  local:
    url: nats://localhost:4222

  staging:
    url: nats://nats.staging.example.com:4222
    credentials: ~/.nats/staging.creds
    tls:
      cert: /path/to/client.pem
      key: /path/to/client-key.pem
      ca: /path/to/ca.pem

  production:
    url: nats://nats.prod.example.com:4222
    token: $NATS_TOKEN
    domain: my-jetstream-domain

commands:
  stream-info:
    description: "Show raw stream info"
    cmd: "nats stream info {stream}"
    output: json
    confirm: false

bookmarks:
  - type: stream
    name: ORDERS
  - type: kv
    name: config
```

## Requirements

- Rust `1.85+` (`2024 edition`)
- A running NATS server with JetStream enabled (or `--mock` mode)

MIT License - see [LICENSE](LICENSE) for details.

## Acknowledgments

- [NATS](https://nats.io) & [`async-nats`](https://crates.io/crates/async-nats) - The messaging system and Rust client
- [`ratatui`](https://ratatui.rs) & [`crossterm`](https://crates.io/crates/crossterm) - Terminal UI library
- [`galaxy-tui-core`](https://github.com/joelchen/modules-rs/crates/galaxy-tui-core) - Shared Galaxy-IO TUI theme and widget foundation
