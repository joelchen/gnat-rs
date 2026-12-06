//! `gnat` binary entrypoint (`cmd/gnat/gnat.go`).

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

use std::env;
use std::io::{self, Write};
use std::process;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Parser;
use crossterm::event::{self, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use gnat_rs::config::{Config, DEFAULT_THEME};
use gnat_rs::eval::parse_duration;
use gnat_rs::logger;
use gnat_rs::nats::{MockProvider, Provider, RealClient};
use gnat_rs::ui::App;
use gnat_rs::ui::views::VERSION;

pub const SPLASH_LOGO: &str = r"
 ░▒▓██████▓▒░░▒▓███████▓▒░ ░▒▓██████▓▒░▒▓████████▓▒░
░▒▓█▓▒░░▒▓█▓▒░▒▓█▓▒░░▒▓█▓▒░▒▓█▓▒░░▒▓█▓▒░ ░▒▓█▓▒░
░▒▓█▓▒░      ░▒▓█▓▒░░▒▓█▓▒░▒▓█▓▒░░▒▓█▓▒░ ░▒▓█▓▒░
░▒▓█▓▒▒▓███▓▒░▒▓█▓▒░░▒▓█▓▒░▒▓████████▓▒░ ░▒▓█▓▒░
░▒▓█▓▒░░▒▓█▓▒░▒▓█▓▒░░▒▓█▓▒░▒▓█▓▒░░▒▓█▓▒░ ░▒▓█▓▒░
░▒▓█▓▒░░▒▓█▓▒░▒▓█▓▒░░▒▓█▓▒░▒▓█▓▒░░▒▓█▓▒░ ░▒▓█▓▒░
 ░▒▓██████▓▒░░▒▓█▓▒░░▒▓█▓▒░▒▓█▓▒░░▒▓█▓▒░ ░▒▓█▓▒░
";

const MAX_RETRIES: u32 = 5;
const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(10);

/// A NATS JetStream TUI that won't bug you.
#[derive(Debug, Parser)]
#[command(name = "gnat", disable_version_flag = true)]
pub struct CliArgs {
    /// Connection profile name from config
    #[arg(long = "profile", alias = "context")]
    pub profile: Option<String>,

    /// NATS server URL (overrides profile)
    #[arg(long = "url")]
    pub url: Option<String>,

    /// Path to credentials file (overrides profile)
    #[arg(long = "creds")]
    pub creds: Option<String>,

    /// Path to NKey seed file (overrides profile)
    #[arg(long = "nkey")]
    pub nkey: Option<String>,

    /// Path to TLS client certificate (overrides profile)
    #[arg(long = "tlscert")]
    pub tlscert: Option<String>,

    /// Path to TLS client key (overrides profile)
    #[arg(long = "tlskey")]
    pub tlskey: Option<String>,

    /// Path to TLS Root CA certificate (overrides profile)
    #[arg(long = "tlsca")]
    pub tlsca: Option<String>,

    /// Color theme (overrides config, default: tokyonight-night)
    #[arg(long = "theme")]
    pub theme: Option<String>,

    /// Metrics refresh interval (e.g. 2s, 500ms)
    #[arg(long = "refresh")]
    pub refresh: Option<String>,

    /// Use built-in mock NATS JetStream provider with seeded data
    #[arg(long = "mock")]
    pub mock: bool,

    /// Enable debug logging to file
    #[arg(long = "debug")]
    pub debug: bool,

    /// Print version and exit
    #[arg(long = "version", short = 'V')]
    pub version: bool,
}

/// Normalizes Go-style single-dash flags (`-profile`, `-url`, `-creds`, `-theme`, `-version`, `-debug`, etc.)
/// into `--` long flags before passing to `clap`.
fn normalize_args(raw: impl IntoIterator<Item = String>) -> Vec<String> {
    let go_flags = [
        "-profile", "-context", "-url", "-creds", "-nkey", "-tlscert", "-tlskey", "-tlsca",
        "-theme", "-refresh", "-mock", "-debug", "-version",
    ];
    raw.into_iter()
        .map(|arg| {
            for flag in go_flags {
                if arg == flag {
                    return format!("-{arg}");
                }
                if let Some(rest) = arg.strip_prefix(&format!("{flag}=")) {
                    return format!("-{flag}={rest}");
                }
            }
            arg
        })
        .collect()
}

#[tokio::main]
async fn main() {
    let normalized = normalize_args(env::args());
    let args = CliArgs::parse_from(normalized);

    if args.version {
        let commit = option_env!("GNAT_GIT_COMMIT").unwrap_or("unknown");
        let built = option_env!("GNAT_BUILD_DATE").unwrap_or("unknown");
        let _ = writeln!(io::stdout(), "gnat {VERSION} ({commit}) built {built}");
        process::exit(0);
    }

    match logger::init(args.debug) {
        Ok(Some(log_path)) => {
            let _ = writeln!(io::stderr(), "Debug log: {}", log_path.display());
        }
        Ok(None) => {}
        Err(e) => {
            let _ = writeln!(io::stderr(), "Error initializing logger: {e}");
            process::exit(1);
        }
    }

    logger::debugf(format!("version={VERSION}"));

    let mut cfg = Config::load().unwrap_or_else(|e| {
        logger::debugf(format!("config load failed, using defaults: {e}"));
        Config::default_config()
    });

    if let Some(ref t) = args.theme
        && !t.is_empty()
    {
        cfg.theme = t.clone();
    }
    if cfg.theme.is_empty() {
        cfg.theme = DEFAULT_THEME.to_string();
    }

    let mut active_profile = cfg.active_profile.clone();
    if let Some(ref p) = args.profile
        && !p.is_empty()
    {
        if let Err(e) = cfg.set_active_profile(p) {
            let _ = writeln!(io::stderr(), "Error: {e}");
            logger::close();
            process::exit(1);
        }
        active_profile = p.clone();
    }

    let (_, mut conn_cfg) = cfg.get_active_profile();
    conn_cfg = conn_cfg.expand_env();

    if let Some(url) = args.url {
        conn_cfg.url = url;
    }
    if let Some(creds) = args.creds {
        conn_cfg.credentials = creds;
    }
    if let Some(nkey) = args.nkey {
        conn_cfg.nkey = nkey;
    }
    if let Some(cert) = args.tlscert {
        conn_cfg.tls.cert = cert;
    }
    if let Some(key) = args.tlskey {
        conn_cfg.tls.key = key;
    }
    if let Some(ca) = args.tlsca {
        conn_cfg.tls.ca = ca;
    }

    let refresh_interval = args
        .refresh
        .as_deref()
        .and_then(|s| parse_duration(s).ok())
        .filter(|d| !d.is_zero())
        .unwrap_or(Duration::from_secs(2));

    let provider: Arc<dyn Provider> = if args.mock {
        Arc::new(MockProvider::new_seeded())
    } else {
        match connect_with_backoff(&conn_cfg).await {
            Ok(client) => client,
            Err(e) => {
                let _ = writeln!(io::stderr(), "Error: {e}");
                logger::close();
                process::exit(1);
            }
        }
    };

    if let Err(e) = run_tui(provider, cfg, active_profile, refresh_interval).await {
        logger::debugf(format!("app.run error: {e}"));
        let _ = writeln!(io::stderr(), "Error: {e}");
        logger::close();
        process::exit(1);
    }

    logger::close();
}

async fn connect_with_backoff(
    cfg: &gnat_rs::config::ConnectionConfig,
) -> Result<Arc<dyn Provider>, String> {
    let mut backoff = INITIAL_BACKOFF;
    for attempt in 1..=MAX_RETRIES {
        logger::debugf(format!(
            "connection attempt {attempt}/{MAX_RETRIES} to {}",
            cfg.url
        ));
        match tokio::time::timeout(Duration::from_secs(5), RealClient::connect(cfg)).await {
            Ok(Ok(client)) => return Ok(client),
            Ok(Err(e)) => {
                if attempt == MAX_RETRIES {
                    return Err(format!(
                        "failed to connect after {MAX_RETRIES} attempts: {e}"
                    ));
                }
            }
            Err(_) => {
                if attempt == MAX_RETRIES {
                    return Err(format!(
                        "failed to connect after {MAX_RETRIES} attempts: connection timed out"
                    ));
                }
            }
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
    Err("connection failed".to_string())
}

async fn run_tui(
    provider: Arc<dyn Provider>,
    cfg: Config,
    active_profile: String,
    refresh_interval: Duration,
) -> io::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(Arc::clone(&provider), cfg, active_profile);
    app.init_data().await;

    let mut last_refresh = Instant::now();
    let res = loop {
        app.drain_background_channels();
        if let Err(e) = terminal.draw(|f| app.render(f)) {
            break Err(e);
        }
        if app.should_quit {
            break Ok(());
        }

        if event::poll(Duration::from_millis(50))?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            app.handle_key(key).await;
        }

        if app.should_quit {
            break Ok(());
        }

        if last_refresh.elapsed() >= refresh_interval {
            app.refresh_current_view().await;
            last_refresh = Instant::now();
        }
    };

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    provider.close();
    res
}
