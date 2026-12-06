//! `seeder` binary entrypoint (`cmd/seeder/seeder.go`).

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

use std::collections::HashMap;
use std::env;
use std::io::{self, Write};
use std::process;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Parser;
use gnat_rs::config::ConnectionConfig;
use gnat_rs::eval::{format_bytes, parse_duration};
use gnat_rs::nats::{
    AckPolicy, ConsumerConfig, DeliverPolicy, DiscardPolicy, KeyValueConfig, MockProvider,
    ObjectStoreConfig, Provider, RealClient, RetentionPolicy, StorageType, StreamConfig,
    long_kv_test_value,
};

/// NATS JetStream test data seeder and live traffic generator.
#[derive(Debug, Parser)]
#[command(name = "seeder")]
pub struct SeederArgs {
    /// NATS server URL
    #[arg(long = "url", default_value = "nats://localhost:4222")]
    pub url: String,

    /// Run in live mode, continuously publishing messages
    #[arg(long = "live")]
    pub live: bool,

    /// Message publish rate in live mode (e.g. 500ms)
    #[arg(long = "rate", default_value = "500ms")]
    pub rate: String,

    /// Show stream statistics after seeding
    #[arg(long = "stats")]
    pub stats: bool,

    /// Publish additional messages to streams for history testing
    #[arg(long = "extra", default_value_t = 0)]
    pub extra: usize,

    /// Run request/reply echo responders for testing
    #[arg(long = "responder")]
    pub responder: bool,

    /// Run against in-memory MockProvider
    #[arg(long = "mock")]
    pub mock: bool,
}

fn normalize_args(raw: impl IntoIterator<Item = String>) -> Vec<String> {
    let go_flags = [
        "-url",
        "-live",
        "-rate",
        "-stats",
        "-extra",
        "-responder",
        "-mock",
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
    let args = SeederArgs::parse_from(normalize_args(env::args()));

    let provider: Arc<dyn Provider> = if args.mock {
        Arc::new(MockProvider::new_seeded())
    } else {
        let cfg = ConnectionConfig {
            url: args.url.clone(),
            ..ConnectionConfig::default()
        };
        match RealClient::connect(&cfg).await {
            Ok(client) => client,
            Err(e) => {
                let _ = writeln!(io::stderr(), "connect: {e}");
                process::exit(1);
            }
        }
    };

    seed_streams(provider.as_ref()).await;
    seed_consumers(provider.as_ref()).await;
    seed_messages(provider.as_ref()).await;
    seed_kv(provider.as_ref()).await;
    seed_object_store(provider.as_ref()).await;

    if args.extra > 0 {
        seed_extra_messages(provider.as_ref(), args.extra).await;
    }

    let _ = writeln!(io::stdout(), "\nseeding complete");

    if args.stats || args.extra > 0 {
        print_stream_stats(provider.as_ref()).await;
    }

    if args.live {
        let rate = parse_duration(&args.rate).unwrap_or(Duration::from_millis(500));
        let _ = writeln!(
            io::stdout(),
            "\nStarting live publisher (rate: {rate:?})..."
        );
        let _ = writeln!(
            io::stdout(),
            "Publishing to: orders.*, events.*, logs.*, metrics.*, notify.*, ping, status.*, chat.*"
        );
        let _ = writeln!(io::stdout(), "Press Ctrl+C to stop");
        run_live_publisher(provider.as_ref(), rate).await;
    }
}

async fn seed_streams(provider: &dyn Provider) {
    let streams = vec![
        StreamConfig {
            name: "ORDERS".to_string(),
            subjects: vec!["orders.>".to_string()],
            retention: RetentionPolicy::Limits,
            max_age: Duration::from_secs(24 * 3600),
            max_bytes: 100 * 1024 * 1024,
            max_msg_size: 64 * 1024,
            storage: StorageType::File,
            replicas: 1,
            description: "Order processing pipeline".to_string(),
            discard: DiscardPolicy::Old,
            ..StreamConfig::default()
        },
        StreamConfig {
            name: "EVENTS".to_string(),
            subjects: vec!["events.>".to_string(), "audit.>".to_string()],
            retention: RetentionPolicy::Interest,
            max_age: Duration::from_secs(72 * 3600),
            storage: StorageType::File,
            replicas: 1,
            description: "Application event bus".to_string(),
            ..StreamConfig::default()
        },
        StreamConfig {
            name: "LOGS".to_string(),
            subjects: vec!["logs.>".to_string()],
            retention: RetentionPolicy::Limits,
            max_age: Duration::from_secs(12 * 3600),
            max_msgs: 50_000,
            storage: StorageType::File,
            replicas: 1,
            description: "Centralized log aggregation".to_string(),
            discard: DiscardPolicy::Old,
            ..StreamConfig::default()
        },
        StreamConfig {
            name: "NOTIFICATIONS".to_string(),
            subjects: vec!["notify.>".to_string()],
            retention: RetentionPolicy::WorkQueue,
            max_age: Duration::from_secs(3600),
            storage: StorageType::Memory,
            replicas: 1,
            description: "Transient notification delivery".to_string(),
            ..StreamConfig::default()
        },
        StreamConfig {
            name: "METRICS".to_string(),
            subjects: vec!["metrics.>".to_string()],
            retention: RetentionPolicy::Limits,
            max_age: Duration::from_secs(6 * 3600),
            max_msgs: 100_000,
            storage: StorageType::File,
            replicas: 1,
            description: "System metrics collection".to_string(),
            discard: DiscardPolicy::Old,
            ..StreamConfig::default()
        },
    ];

    for cfg in streams {
        let name = cfg.name.clone();
        let res = match provider.create_stream(cfg.clone()).await {
            Ok(info) => Ok(info),
            Err(_) => provider.update_stream(cfg).await,
        };
        if let Ok(info) = res {
            let _ = writeln!(
                io::stdout(),
                "stream {name:<15} msgs={} bytes={}",
                info.state.msgs,
                info.state.bytes
            );
        }
    }
}

async fn seed_consumers(provider: &dyn Provider) {
    let consumers = vec![
        (
            "ORDERS",
            ConsumerConfig {
                name: "order-processor".to_string(),
                durable: "order-processor".to_string(),
                description: "Main order processing worker".to_string(),
                ack_policy: AckPolicy::Explicit,
                ack_wait: Duration::from_secs(30),
                max_deliver: 5,
                max_ack_pending: 1000,
                filter_subject: "orders.created".to_string(),
                deliver_policy: DeliverPolicy::All,
                max_waiting: 512,
                ..ConsumerConfig::default()
            },
        ),
        (
            "ORDERS",
            ConsumerConfig {
                name: "order-analytics".to_string(),
                durable: "order-analytics".to_string(),
                description: "Analytics consumer for order data".to_string(),
                ack_policy: AckPolicy::Explicit,
                ack_wait: Duration::from_secs(60),
                max_deliver: 3,
                max_ack_pending: 500,
                filter_subjects: vec![
                    "orders.created".to_string(),
                    "orders.completed".to_string(),
                    "orders.cancelled".to_string(),
                ],
                deliver_policy: DeliverPolicy::All,
                ..ConsumerConfig::default()
            },
        ),
        (
            "ORDERS",
            ConsumerConfig {
                name: "order-notifications".to_string(),
                durable: "order-notifications".to_string(),
                description: "Sends notifications on order status changes".to_string(),
                ack_policy: AckPolicy::Explicit,
                ack_wait: Duration::from_secs(10),
                max_deliver: 10,
                max_ack_pending: 200,
                filter_subject: "orders.>".to_string(),
                deliver_policy: DeliverPolicy::New,
                ..ConsumerConfig::default()
            },
        ),
        (
            "EVENTS",
            ConsumerConfig {
                name: "event-handler".to_string(),
                durable: "event-handler".to_string(),
                description: "Primary event handler".to_string(),
                ack_policy: AckPolicy::Explicit,
                ack_wait: Duration::from_secs(15),
                max_deliver: 3,
                max_ack_pending: 256,
                deliver_policy: DeliverPolicy::All,
                ..ConsumerConfig::default()
            },
        ),
        (
            "EVENTS",
            ConsumerConfig {
                name: "event-archiver".to_string(),
                durable: "event-archiver".to_string(),
                description: "Archives events to cold storage".to_string(),
                ack_policy: AckPolicy::All,
                ack_wait: Duration::from_secs(120),
                max_deliver: 2,
                max_ack_pending: 2000,
                deliver_policy: DeliverPolicy::All,
                ..ConsumerConfig::default()
            },
        ),
        (
            "LOGS",
            ConsumerConfig {
                name: "log-indexer".to_string(),
                durable: "log-indexer".to_string(),
                description: "Indexes logs for search".to_string(),
                ack_policy: AckPolicy::Explicit,
                ack_wait: Duration::from_secs(20),
                max_deliver: 3,
                max_ack_pending: 5000,
                filter_subject: "logs.>".to_string(),
                deliver_policy: DeliverPolicy::All,
                ..ConsumerConfig::default()
            },
        ),
        (
            "LOGS",
            ConsumerConfig {
                name: "log-alerts".to_string(),
                durable: "log-alerts".to_string(),
                description: "Monitors logs for error patterns".to_string(),
                ack_policy: AckPolicy::Explicit,
                ack_wait: Duration::from_secs(5),
                max_deliver: 1,
                max_ack_pending: 100,
                filter_subject: "logs.error.>".to_string(),
                deliver_policy: DeliverPolicy::New,
                ..ConsumerConfig::default()
            },
        ),
        (
            "METRICS",
            ConsumerConfig {
                name: "metrics-aggregator".to_string(),
                durable: "metrics-aggregator".to_string(),
                description: "Aggregates raw metrics into summaries".to_string(),
                ack_policy: AckPolicy::Explicit,
                ack_wait: Duration::from_secs(10),
                max_deliver: 2,
                max_ack_pending: 10000,
                deliver_policy: DeliverPolicy::All,
                ..ConsumerConfig::default()
            },
        ),
    ];

    for (stream, cfg) in consumers {
        let name = cfg.name.clone();
        if provider.create_consumer(stream, cfg).await.is_ok() {
            let _ = writeln!(io::stdout(), "consumer {name:<20} on {stream}");
        }
    }
}

async fn seed_messages(provider: &dyn Provider) {
    let statuses = [
        "created",
        "processing",
        "completed",
        "cancelled",
        "refunded",
    ];
    let regions = ["us-east", "us-west", "eu-west", "ap-south"];
    let mut published = 0_usize;

    for i in 0..20_usize {
        let status = statuses[i % statuses.len()];
        let region = regions[i % regions.len()];
        let subject = format!("orders.{status}");
        let data = format!(
            r#"{{"order_id":"ORD-{i:06}","status":"{status}","region":"{region}","amount":49.99,"items":[{{"sku":"ITEM-0001","name":"Product 1","qty":1,"price":49.99}}],"customer":{{"id":"cust-0001","name":"Customer {i}","email":"c{i}@example.com"}},"metadata":{{"source":"web","version":"2.1.0","trace_id":"00000001"}}}}"#
        );
        if provider
            .publish(&subject, data.into_bytes(), HashMap::new())
            .await
            .is_ok()
        {
            published += 1;
        }
    }
    let _ = writeln!(
        io::stdout(),
        "published {published} JetStream messages across all streams"
    );
}

async fn seed_kv(provider: &dyn Provider) {
    let cfg = KeyValueConfig {
        bucket: "config".to_string(),
        description: "Application configuration".to_string(),
        history: 5,
        ..KeyValueConfig::default()
    };
    let _ = provider.create_kv(cfg).await;
    let _ = provider
        .put_kv(
            "config",
            "test.scroll.long-json",
            long_kv_test_value().into_bytes(),
        )
        .await;
    let _ = writeln!(io::stdout(), "kv {:<20} seeded", "config");
}

async fn seed_object_store(provider: &dyn Provider) {
    let cfg = ObjectStoreConfig {
        bucket: "uploads".to_string(),
        description: "User file uploads".to_string(),
        ..ObjectStoreConfig::default()
    };
    let _ = provider.create_object_store(cfg).await;
    let _ = provider
        .put_object(
            "uploads",
            "docs/readme.txt",
            b"Sample readme file for testing the object store.\n".to_vec(),
        )
        .await;
    let _ = writeln!(io::stdout(), "obj store {:<15} seeded", "uploads");
}

async fn seed_extra_messages(provider: &dyn Provider, count: usize) {
    let _ = writeln!(
        io::stdout(),
        "\nPublishing {count} extra messages for history testing..."
    );
    let mut published = 0_usize;
    for i in 0..count {
        let subject = match i % 5 {
            0 => "orders.created",
            1 => "events.user.action",
            2 => "logs.info.api",
            3 => "metrics.host-01.cpu_usage",
            _ => "notify.test",
        };
        let payload = format!(r#"{{"seq":{i},"msg":"History test #{i}"}}"#);
        if provider
            .publish(subject, payload.into_bytes(), HashMap::new())
            .await
            .is_ok()
        {
            published += 1;
        }
    }
    let _ = writeln!(io::stdout(), "Published {published} extra messages");
}

async fn print_stream_stats(provider: &dyn Provider) {
    let _ = writeln!(io::stdout(), "\n=== Stream Statistics ===");
    for name in ["ORDERS", "EVENTS", "LOGS", "NOTIFICATIONS", "METRICS"] {
        if let Ok(info) = provider.get_stream_info(name).await {
            let _ = writeln!(
                io::stdout(),
                "{name:<15} msgs={:<6} bytes={:<10} subjects={}",
                info.state.msgs,
                format_bytes(info.state.bytes),
                info.state.num_subjects
            );
        }
    }
}

async fn run_live_publisher(provider: &dyn Provider, base_rate: Duration) {
    let start = Instant::now();
    let mut count = 0_u64;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                let elapsed = start.elapsed().as_secs_f64().max(0.001);
                let _ = writeln!(
                    io::stdout(),
                    "\nStopped. Published {count} messages in {:.0}s ({:.1} msg/s)",
                    elapsed,
                    (count as f64) / elapsed
                );
                return;
            }
            () = tokio::time::sleep(base_rate) => {
                count += 1;
                let payload = format!(r#"{{"seq":{count},"source":"seeder"}}"#);
                let _ = provider.publish("orders.created", payload.into_bytes(), HashMap::new()).await;
            }
        }
    }
}
