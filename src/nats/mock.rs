//! In-memory `MockProvider` pre-populated with the exact `cmd/seeder` dataset for `--mock` mode
//! and deterministic unit and integration testing.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{TimeDelta, Utc};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use crate::config::ConnectionConfig;
use crate::nats::provider::{
    AccountInfo, AccountLimits, AckPolicy, Advisory, ApiStats, ClusterInfo, ConnectionStats,
    ConsumerConfig, ConsumerInfo, DeliverPolicy, DiscardPolicy, KVEntry, KVOperation, KVWatchEvent,
    KVWatcher, KeyValueConfig, KeyValueStoreStatus, LiveMessage, NatsError, ObjectInfo,
    ObjectStoreConfig, ObjectStoreStatus, PeerInfo, Provider, RawMessage, RequestResponse, Result,
    RetentionPolicy, SequencePair, ServerInfo, StorageType, StreamConfig, StreamInfo, StreamState,
    Subscription, subject_matches,
};

/// Generates the long JSON KV test value (`>= 10_000` bytes, 80 items) matching `longKVTestValue()`
/// in `cmd/seeder/seeder.go` and verified by `TestLongKVTestValue`.
pub fn long_kv_test_value() -> String {
    let mut items = Vec::with_capacity(80);
    for i in 0..80 {
        items.push(json!({
            "id": format!("item-{:03}", i + 1),
            "name": format!("Scrolling test item {}", i + 1),
            "enabled": i % 3 != 0,
            "priority": (i % 10) + 1,
            "description": "This entry provides enough formatted JSON lines to verify preview scrolling and pane focus.",
            "tags": ["gnat", "kv", "scrolling", format!("group-{}", i % 5)],
        }));
    }
    let val = json!({
        "title": "Long KV preview scrolling test",
        "items": items,
    });
    serde_json::to_string(&val).unwrap_or_else(|_| "{}".to_string())
}

#[derive(Debug, Clone)]
struct MockStreamData {
    info: StreamInfo,
    messages: Vec<RawMessage>,
    consumers: BTreeMap<String, ConsumerInfo>,
}

#[derive(Debug, Clone)]
struct MockKVData {
    status: KeyValueStoreStatus,
    history: BTreeMap<String, Vec<KVEntry>>,
    next_rev: u64,
}

#[derive(Debug, Clone)]
struct MockObjStoreData {
    status: ObjectStoreStatus,
    objects: BTreeMap<String, (ObjectInfo, Vec<u8>)>,
}

struct MockSubEntry {
    pattern: String,
    stream_filter: Option<String>,
    active: Arc<AtomicBool>,
    tx: mpsc::Sender<LiveMessage>,
}

struct MockKVWatchSub {
    bucket: String,
    active: Arc<AtomicBool>,
    tx: mpsc::Sender<KVWatchEvent>,
}

struct MockState {
    connected: bool,
    server_url: String,
    domain: String,
    stats: ConnectionStats,
    api_total: u64,
    api_errors: u64,
    streams: BTreeMap<String, MockStreamData>,
    kv_stores: BTreeMap<String, MockKVData>,
    obj_stores: BTreeMap<String, MockObjStoreData>,
    advisories: Vec<Advisory>,
    advisory_tx: Option<mpsc::Sender<Advisory>>,
    subs: Vec<MockSubEntry>,
    kv_watchers: Vec<MockKVWatchSub>,
}

/// Full in-memory [`Provider`] implementation seeded with the `cmd/seeder` dataset.
#[derive(Clone)]
pub struct MockProvider {
    state: Arc<RwLock<MockState>>,
}

impl Default for MockProvider {
    fn default() -> Self {
        Self::new_seeded()
    }
}

impl MockProvider {
    /// Creates a new `MockProvider` pre-populated with all streams, consumers, messages,
    /// KV buckets, object stores, advisories, and request/reply responders from `cmd/seeder`.
    pub fn new_seeded() -> Self {
        let now = Utc::now();
        let mut streams = BTreeMap::new();

        // 1. ORDERS stream (50 representative nested JSON messages out of 200)
        let statuses = [
            "created",
            "processing",
            "completed",
            "cancelled",
            "refunded",
        ];
        let regions = ["us-east", "us-west", "eu-west", "ap-south"];
        let mut order_msgs = Vec::new();
        let mut order_bytes = 0_u64;
        for i in 1..=60_u64 {
            let status = statuses[(i as usize) % statuses.len()];
            let region = regions[(i as usize) % regions.len()];
            let amount = 25.50 + (i as f64) * 7.25;
            let payload = format!(
                r#"{{"order_id":"ORD-{i:06}","status":"{status}","region":"{region}","amount":{amount:.2},"items":[{{"sku":"ITEM-{sku:04}","name":"Product 1","qty":{qty},"price":19.99}}],"customer":{{"id":"cust-{cid:04}","name":"Customer {i}","email":"c{i}@example.com"}},"metadata":{{"source":"web","version":"2.1.0","trace_id":"{trace:08x}"}}}}"#,
                sku = 1000 + i,
                qty = (i % 4) + 1,
                cid = 100 + i,
                trace = 0xdead_0000 + i
            );
            let data = payload.into_bytes();
            order_bytes += data.len() as u64;
            order_msgs.push(RawMessage {
                subject: format!("orders.{status}"),
                sequence: i,
                data,
                headers: HashMap::new(),
                time: now - TimeDelta::seconds((60 - i) as i64),
            });
        }
        let mut order_consumers = BTreeMap::new();
        order_consumers.insert(
            "order-processor".to_string(),
            ConsumerInfo {
                stream_name: "ORDERS".to_string(),
                name: "order-processor".to_string(),
                created: now - TimeDelta::hours(2),
                config: ConsumerConfig {
                    name: "order-processor".to_string(),
                    durable: "order-processor".to_string(),
                    description: "Main order processing worker".to_string(),
                    deliver_policy: DeliverPolicy::All,
                    ack_policy: AckPolicy::Explicit,
                    ack_wait: Duration::from_secs(30),
                    max_deliver: 5,
                    filter_subject: "orders.created".to_string(),
                    max_ack_pending: 1000,
                    max_waiting: 512,
                    ..ConsumerConfig::default()
                },
                delivered: SequencePair {
                    consumer: 48,
                    stream: 48,
                },
                ack_floor: SequencePair {
                    consumer: 42,
                    stream: 42,
                },
                num_ack_pending: 6,
                num_redelivered: 2,
                num_waiting: 1,
                num_pending: 12,
            },
        );
        order_consumers.insert(
            "order-analytics".to_string(),
            ConsumerInfo {
                stream_name: "ORDERS".to_string(),
                name: "order-analytics".to_string(),
                created: now - TimeDelta::hours(2),
                config: ConsumerConfig {
                    name: "order-analytics".to_string(),
                    durable: "order-analytics".to_string(),
                    description: "Analytics consumer for order data".to_string(),
                    deliver_policy: DeliverPolicy::All,
                    ack_policy: AckPolicy::Explicit,
                    ack_wait: Duration::from_secs(60),
                    max_deliver: 3,
                    filter_subjects: vec![
                        "orders.created".to_string(),
                        "orders.completed".to_string(),
                        "orders.cancelled".to_string(),
                    ],
                    max_ack_pending: 500,
                    ..ConsumerConfig::default()
                },
                delivered: SequencePair {
                    consumer: 30,
                    stream: 30,
                },
                ack_floor: SequencePair {
                    consumer: 15,
                    stream: 15,
                },
                num_ack_pending: 15,
                num_redelivered: 5,
                num_waiting: 0,
                num_pending: 170,
            },
        );
        order_consumers.insert(
            "order-notifications".to_string(),
            ConsumerInfo {
                stream_name: "ORDERS".to_string(),
                name: "order-notifications".to_string(),
                created: now - TimeDelta::hours(2),
                config: ConsumerConfig {
                    name: "order-notifications".to_string(),
                    durable: "order-notifications".to_string(),
                    description: "Sends notifications on order status changes".to_string(),
                    deliver_policy: DeliverPolicy::New,
                    ack_policy: AckPolicy::Explicit,
                    ack_wait: Duration::from_secs(10),
                    max_deliver: 10,
                    filter_subject: "orders.>".to_string(),
                    max_ack_pending: 200,
                    ..ConsumerConfig::default()
                },
                delivered: SequencePair {
                    consumer: 0,
                    stream: 0,
                },
                ack_floor: SequencePair {
                    consumer: 0,
                    stream: 0,
                },
                num_ack_pending: 0,
                num_redelivered: 0,
                num_waiting: 2,
                num_pending: 60,
            },
        );

        streams.insert(
            "ORDERS".to_string(),
            MockStreamData {
                info: StreamInfo {
                    config: StreamConfig {
                        name: "ORDERS".to_string(),
                        description: "Order processing pipeline".to_string(),
                        subjects: vec!["orders.>".to_string()],
                        retention: RetentionPolicy::Limits,
                        storage: StorageType::File,
                        replicas: 1,
                        discard: DiscardPolicy::Old,
                        max_age: Duration::from_secs(24 * 3600),
                        max_bytes: 100 * 1024 * 1024,
                        max_msg_size: 64 * 1024,
                        ..StreamConfig::default()
                    },
                    created: now - TimeDelta::hours(24),
                    state: StreamState {
                        msgs: order_msgs.len() as u64,
                        bytes: order_bytes,
                        first_seq: 1,
                        first_time: Some(now - TimeDelta::seconds(60)),
                        last_seq: order_msgs.len() as u64,
                        last_time: Some(now),
                        consumers: order_consumers.len(),
                        num_deleted: 0,
                        num_subjects: 5,
                    },
                    cluster: Some(ClusterInfo {
                        name: "gnat-cluster".to_string(),
                        leader: "nats-1".to_string(),
                        replicas: vec![PeerInfo {
                            name: "nats-1".to_string(),
                            current: true,
                            offline: false,
                            active: Duration::from_secs(1),
                            lag: 0,
                        }],
                    }),
                    mirror: None,
                    sources: Vec::new(),
                },
                messages: order_msgs,
                consumers: order_consumers,
            },
        );

        // 2. EVENTS stream ("events.>" and "audit.>")
        let event_types = [
            "user.signup",
            "user.login",
            "user.logout",
            "payment.success",
            "payment.failed",
            "item.viewed",
            "item.purchased",
            "cart.updated",
        ];
        let audit_actions = [
            "login",
            "logout",
            "permission.grant",
            "permission.revoke",
            "config.change",
        ];
        let mut event_msgs = Vec::new();
        let mut event_bytes = 0_u64;
        for i in 1..=50_u64 {
            let (subject, payload) = if i % 4 == 0 {
                let act = audit_actions[(i as usize) % audit_actions.len()];
                let res = if i % 2 == 0 { "allow" } else { "deny" };
                (
                    format!("audit.{act}"),
                    format!(
                        r#"{{"action":"{act}","actor":"admin-{:03}","target":"usr-{:05}","ip":"10.0.1.{}","result":"{res}"}}"#,
                        i % 10,
                        1000 + i,
                        i % 250
                    ),
                )
            } else {
                let evt = event_types[(i as usize) % event_types.len()];
                let region = regions[(i as usize) % regions.len()];
                (
                    format!("events.{evt}"),
                    format!(
                        r#"{{"event":"{evt}","user_id":"usr-{:05}","region":"{region}","session":"{:08x}","metadata":{{"source":"web","version":"2.1.0"}}}}"#,
                        1000 + i,
                        0xcafe_0000 + i
                    ),
                )
            };
            let data = payload.into_bytes();
            event_bytes += data.len() as u64;
            event_msgs.push(RawMessage {
                subject,
                sequence: i,
                data,
                headers: HashMap::new(),
                time: now - TimeDelta::seconds((50 - i) as i64),
            });
        }
        let mut event_consumers = BTreeMap::new();
        event_consumers.insert(
            "event-handler".to_string(),
            ConsumerInfo {
                stream_name: "EVENTS".to_string(),
                name: "event-handler".to_string(),
                created: now - TimeDelta::hours(2),
                config: ConsumerConfig {
                    name: "event-handler".to_string(),
                    durable: "event-handler".to_string(),
                    description: "Primary event handler".to_string(),
                    deliver_policy: DeliverPolicy::All,
                    ack_policy: AckPolicy::Explicit,
                    ack_wait: Duration::from_secs(15),
                    max_deliver: 3,
                    max_ack_pending: 256,
                    ..ConsumerConfig::default()
                },
                delivered: SequencePair {
                    consumer: 40,
                    stream: 40,
                },
                ack_floor: SequencePair {
                    consumer: 35,
                    stream: 35,
                },
                num_ack_pending: 5,
                num_redelivered: 1,
                num_waiting: 1,
                num_pending: 10,
            },
        );
        event_consumers.insert(
            "event-archiver".to_string(),
            ConsumerInfo {
                stream_name: "EVENTS".to_string(),
                name: "event-archiver".to_string(),
                created: now - TimeDelta::hours(2),
                config: ConsumerConfig {
                    name: "event-archiver".to_string(),
                    durable: "event-archiver".to_string(),
                    description: "Archives events to cold storage".to_string(),
                    deliver_policy: DeliverPolicy::All,
                    ack_policy: AckPolicy::All,
                    ack_wait: Duration::from_secs(120),
                    max_deliver: 2,
                    max_ack_pending: 2000,
                    ..ConsumerConfig::default()
                },
                delivered: SequencePair {
                    consumer: 20,
                    stream: 20,
                },
                ack_floor: SequencePair {
                    consumer: 10,
                    stream: 10,
                },
                num_ack_pending: 10,
                num_redelivered: 8,
                num_waiting: 0,
                num_pending: 330,
            },
        );
        streams.insert(
            "EVENTS".to_string(),
            MockStreamData {
                info: StreamInfo {
                    config: StreamConfig {
                        name: "EVENTS".to_string(),
                        description: "Application event bus".to_string(),
                        subjects: vec!["events.>".to_string(), "audit.>".to_string()],
                        retention: RetentionPolicy::Interest,
                        storage: StorageType::File,
                        replicas: 1,
                        max_age: Duration::from_secs(72 * 3600),
                        ..StreamConfig::default()
                    },
                    created: now - TimeDelta::hours(24),
                    state: StreamState {
                        msgs: event_msgs.len() as u64,
                        bytes: event_bytes,
                        first_seq: 1,
                        first_time: Some(now - TimeDelta::seconds(50)),
                        last_seq: event_msgs.len() as u64,
                        last_time: Some(now),
                        consumers: event_consumers.len(),
                        num_deleted: 0,
                        num_subjects: 13,
                    },
                    cluster: None,
                    mirror: None,
                    sources: Vec::new(),
                },
                messages: event_msgs,
                consumers: event_consumers,
            },
        );

        // 3. LOGS stream
        let levels = ["info", "warn", "error", "debug"];
        let services = ["api", "worker", "scheduler", "gateway", "auth"];
        let mut log_msgs = Vec::new();
        let mut log_bytes = 0_u64;
        for i in 1..=60_u64 {
            let level = levels[(i as usize) % levels.len()];
            let svc = services[(i as usize) % services.len()];
            let payload = format!(
                r#"{{"level":"{level}","service":"{svc}","message":"Sample log message #{i}","trace_id":"{:016x}","host":"host-{:02}"}}"#,
                0x1234_5678_0000 + i,
                (i % 10) + 1
            );
            let data = payload.into_bytes();
            log_bytes += data.len() as u64;
            log_msgs.push(RawMessage {
                subject: format!("logs.{level}.{svc}"),
                sequence: i,
                data,
                headers: HashMap::new(),
                time: now - TimeDelta::seconds((60 - i) as i64),
            });
        }
        let mut log_consumers = BTreeMap::new();
        log_consumers.insert(
            "log-indexer".to_string(),
            ConsumerInfo {
                stream_name: "LOGS".to_string(),
                name: "log-indexer".to_string(),
                created: now - TimeDelta::hours(2),
                config: ConsumerConfig {
                    name: "log-indexer".to_string(),
                    durable: "log-indexer".to_string(),
                    description: "Indexes logs for search".to_string(),
                    deliver_policy: DeliverPolicy::All,
                    ack_policy: AckPolicy::Explicit,
                    ack_wait: Duration::from_secs(20),
                    max_deliver: 3,
                    filter_subject: "logs.>".to_string(),
                    max_ack_pending: 5000,
                    ..ConsumerConfig::default()
                },
                delivered: SequencePair {
                    consumer: 50,
                    stream: 50,
                },
                ack_floor: SequencePair {
                    consumer: 45,
                    stream: 45,
                },
                num_ack_pending: 5,
                num_redelivered: 0,
                num_waiting: 1,
                num_pending: 10,
            },
        );
        log_consumers.insert(
            "log-alerts".to_string(),
            ConsumerInfo {
                stream_name: "LOGS".to_string(),
                name: "log-alerts".to_string(),
                created: now - TimeDelta::hours(2),
                config: ConsumerConfig {
                    name: "log-alerts".to_string(),
                    durable: "log-alerts".to_string(),
                    description: "Monitors logs for error patterns".to_string(),
                    deliver_policy: DeliverPolicy::New,
                    ack_policy: AckPolicy::Explicit,
                    ack_wait: Duration::from_secs(5),
                    max_deliver: 1,
                    filter_subject: "logs.error.>".to_string(),
                    max_ack_pending: 100,
                    ..ConsumerConfig::default()
                },
                delivered: SequencePair {
                    consumer: 15,
                    stream: 15,
                },
                ack_floor: SequencePair {
                    consumer: 15,
                    stream: 15,
                },
                num_ack_pending: 0,
                num_redelivered: 0,
                num_waiting: 1,
                num_pending: 0,
            },
        );
        streams.insert(
            "LOGS".to_string(),
            MockStreamData {
                info: StreamInfo {
                    config: StreamConfig {
                        name: "LOGS".to_string(),
                        description: "Centralized log aggregation".to_string(),
                        subjects: vec!["logs.>".to_string()],
                        retention: RetentionPolicy::Limits,
                        storage: StorageType::File,
                        replicas: 1,
                        discard: DiscardPolicy::Old,
                        max_age: Duration::from_secs(12 * 3600),
                        max_msgs: 50_000,
                        ..StreamConfig::default()
                    },
                    created: now - TimeDelta::hours(24),
                    state: StreamState {
                        msgs: log_msgs.len() as u64,
                        bytes: log_bytes,
                        first_seq: 1,
                        first_time: Some(now - TimeDelta::seconds(60)),
                        last_seq: log_msgs.len() as u64,
                        last_time: Some(now),
                        consumers: log_consumers.len(),
                        num_deleted: 0,
                        num_subjects: 20,
                    },
                    cluster: None,
                    mirror: None,
                    sources: Vec::new(),
                },
                messages: log_msgs,
                consumers: log_consumers,
            },
        );

        // 4. NOTIFICATIONS stream
        let channels = ["email", "sms", "push", "slack"];
        let mut notify_msgs = Vec::new();
        let mut notify_bytes = 0_u64;
        for i in 1..=25_u64 {
            let ch = channels[(i as usize) % channels.len()];
            let prio = ["low", "normal", "high"][(i as usize) % 3];
            let payload = format!(
                r#"{{"channel":"{ch}","recipient":"user-{:04}","template":"tmpl-{:02}","priority":"{prio}"}}"#,
                100 + i,
                (i % 10) + 1
            );
            let data = payload.into_bytes();
            notify_bytes += data.len() as u64;
            notify_msgs.push(RawMessage {
                subject: format!("notify.{ch}"),
                sequence: i,
                data,
                headers: HashMap::new(),
                time: now - TimeDelta::seconds((25 - i) as i64),
            });
        }
        streams.insert(
            "NOTIFICATIONS".to_string(),
            MockStreamData {
                info: StreamInfo {
                    config: StreamConfig {
                        name: "NOTIFICATIONS".to_string(),
                        description: "Transient notification delivery".to_string(),
                        subjects: vec!["notify.>".to_string()],
                        retention: RetentionPolicy::WorkQueue,
                        storage: StorageType::Memory,
                        replicas: 1,
                        max_age: Duration::from_secs(3600),
                        ..StreamConfig::default()
                    },
                    created: now - TimeDelta::hours(24),
                    state: StreamState {
                        msgs: notify_msgs.len() as u64,
                        bytes: notify_bytes,
                        first_seq: 1,
                        first_time: Some(now - TimeDelta::seconds(25)),
                        last_seq: notify_msgs.len() as u64,
                        last_time: Some(now),
                        consumers: 0,
                        num_deleted: 0,
                        num_subjects: 4,
                    },
                    cluster: None,
                    mirror: None,
                    sources: Vec::new(),
                },
                messages: notify_msgs,
                consumers: BTreeMap::new(),
            },
        );

        // 5. METRICS stream
        let metric_names = [
            "cpu_usage",
            "mem_usage",
            "disk_io",
            "net_rx",
            "net_tx",
            "req_latency",
            "queue_depth",
            "gc_pause",
        ];
        let mut metric_msgs = Vec::new();
        let mut metric_bytes = 0_u64;
        for i in 1..=50_u64 {
            let metric = metric_names[(i as usize) % metric_names.len()];
            let host = format!("host-{:02}", (i % 10) + 1);
            let unit = ["percent", "bytes", "ms", "count"][(i as usize) % 4];
            let region = regions[(i as usize) % regions.len()];
            let val = 12.3456 + (i as f64) * 1.45;
            let payload = format!(
                r#"{{"metric":"{metric}","host":"{host}","value":{val:.4},"unit":"{unit}","tags":{{"env":"prod","region":"{region}"}}}}"#
            );
            let data = payload.into_bytes();
            metric_bytes += data.len() as u64;
            metric_msgs.push(RawMessage {
                subject: format!("metrics.{host}.{metric}"),
                sequence: i,
                data,
                headers: HashMap::new(),
                time: now - TimeDelta::seconds((50 - i) as i64),
            });
        }
        let mut metric_consumers = BTreeMap::new();
        metric_consumers.insert(
            "metrics-aggregator".to_string(),
            ConsumerInfo {
                stream_name: "METRICS".to_string(),
                name: "metrics-aggregator".to_string(),
                created: now - TimeDelta::hours(2),
                config: ConsumerConfig {
                    name: "metrics-aggregator".to_string(),
                    durable: "metrics-aggregator".to_string(),
                    description: "Aggregates raw metrics into summaries".to_string(),
                    deliver_policy: DeliverPolicy::All,
                    ack_policy: AckPolicy::Explicit,
                    ack_wait: Duration::from_secs(10),
                    max_deliver: 2,
                    max_ack_pending: 10000,
                    ..ConsumerConfig::default()
                },
                delivered: SequencePair {
                    consumer: 25,
                    stream: 25,
                },
                ack_floor: SequencePair {
                    consumer: 10,
                    stream: 10,
                },
                num_ack_pending: 15,
                num_redelivered: 4,
                num_waiting: 0,
                num_pending: 250,
            },
        );
        streams.insert(
            "METRICS".to_string(),
            MockStreamData {
                info: StreamInfo {
                    config: StreamConfig {
                        name: "METRICS".to_string(),
                        description: "System metrics collection".to_string(),
                        subjects: vec!["metrics.>".to_string()],
                        retention: RetentionPolicy::Limits,
                        storage: StorageType::File,
                        replicas: 1,
                        discard: DiscardPolicy::Old,
                        max_age: Duration::from_secs(6 * 3600),
                        max_msgs: 100_000,
                        ..StreamConfig::default()
                    },
                    created: now - TimeDelta::hours(24),
                    state: StreamState {
                        msgs: metric_msgs.len() as u64,
                        bytes: metric_bytes,
                        first_seq: 1,
                        first_time: Some(now - TimeDelta::seconds(50)),
                        last_seq: metric_msgs.len() as u64,
                        last_time: Some(now),
                        consumers: metric_consumers.len(),
                        num_deleted: 0,
                        num_subjects: 16,
                    },
                    cluster: None,
                    mirror: None,
                    sources: Vec::new(),
                },
                messages: metric_msgs,
                consumers: metric_consumers,
            },
        );

        // KV Stores (4 buckets matching seedKV)
        let mut kv_stores = BTreeMap::new();
        let config_entries = [
            ("app.name", r#""gnat""#),
            ("app.version", r#""1.0.0""#),
            ("app.debug", "false"),
            ("database.host", r#""db.internal:5432""#),
            ("database.pool_size", "20"),
            ("database.timeout_ms", "5000"),
            ("cache.ttl_seconds", "300"),
            ("cache.max_size_mb", "512"),
            ("rate_limit.requests", "1000"),
            ("rate_limit.window_seconds", "60"),
            ("feature.dark_mode", "true"),
            ("feature.beta_access", "false"),
            ("feature.notifications", "true"),
        ];
        let mut config_hist: BTreeMap<String, Vec<KVEntry>> = BTreeMap::new();
        let mut rev = 1_u64;
        let mut config_bytes = 0_u64;
        for (k, v) in config_entries {
            let val_bytes = v.as_bytes().to_vec();
            config_bytes += val_bytes.len() as u64;
            config_hist.insert(
                k.to_string(),
                vec![KVEntry {
                    bucket: "config".to_string(),
                    key: k.to_string(),
                    value: val_bytes,
                    revision: rev,
                    created: now - TimeDelta::minutes(10),
                    operation: KVOperation::Put,
                }],
            );
            rev += 1;
        }
        let long_val = long_kv_test_value().into_bytes();
        config_bytes += long_val.len() as u64;
        config_hist.insert(
            "test.scroll.long-json".to_string(),
            vec![KVEntry {
                bucket: "config".to_string(),
                key: "test.scroll.long-json".to_string(),
                value: long_val,
                revision: rev,
                created: now - TimeDelta::minutes(9),
                operation: KVOperation::Put,
            }],
        );
        rev += 1;
        // Multi-revision history on app.version
        if let Some(vers) = config_hist.get_mut("app.version") {
            vers.clear();
            for v in [r#""0.9.0""#, r#""0.9.5""#, r#""1.0.0""#] {
                vers.push(KVEntry {
                    bucket: "config".to_string(),
                    key: "app.version".to_string(),
                    value: v.as_bytes().to_vec(),
                    revision: rev,
                    created: now - TimeDelta::minutes(5),
                    operation: KVOperation::Put,
                });
                rev += 1;
            }
        }
        kv_stores.insert(
            "config".to_string(),
            MockKVData {
                status: KeyValueStoreStatus {
                    bucket: "config".to_string(),
                    description: "Application configuration".to_string(),
                    key_count: config_hist.len() as u64,
                    bytes: config_bytes,
                    history: 5,
                    ttl: Duration::ZERO,
                    compressed: false,
                    replicas: 1,
                },
                history: config_hist,
                next_rev: rev,
            },
        );

        let sessions_entries = [
            (
                "sess-a1b2c3",
                r#"{"user_id":"usr-00042","role":"admin","ip":"10.0.1.5","started":"2025-01-15T10:00:00Z"}"#,
            ),
            (
                "sess-d4e5f6",
                r#"{"user_id":"usr-01337","role":"user","ip":"10.0.2.18","started":"2025-01-15T10:05:00Z"}"#,
            ),
            (
                "sess-g7h8i9",
                r#"{"user_id":"usr-00099","role":"editor","ip":"10.0.1.22","started":"2025-01-15T09:45:00Z"}"#,
            ),
            (
                "sess-j0k1l2",
                r#"{"user_id":"usr-02500","role":"user","ip":"192.168.1.100","started":"2025-01-15T10:12:00Z"}"#,
            ),
            (
                "sess-m3n4o5",
                r#"{"user_id":"usr-00001","role":"superadmin","ip":"10.0.0.1","started":"2025-01-15T08:00:00Z"}"#,
            ),
        ];
        kv_stores.insert(
            "sessions".to_string(),
            build_kv_bucket(
                "sessions",
                "Active user sessions",
                1,
                Duration::from_secs(1800),
                &sessions_entries,
            ),
        );

        let flags_entries = [
            (
                "new-dashboard",
                r#"{"enabled":true,"rollout":100,"description":"New dashboard UI"}"#,
            ),
            (
                "dark-mode",
                r#"{"enabled":true,"rollout":100,"description":"Dark mode support"}"#,
            ),
            (
                "export-csv",
                r#"{"enabled":true,"rollout":50,"description":"CSV export feature"}"#,
            ),
            (
                "ai-suggestions",
                r#"{"enabled":false,"rollout":0,"description":"AI-powered suggestions"}"#,
            ),
            (
                "multi-tenant",
                r#"{"enabled":true,"rollout":25,"description":"Multi-tenant support"}"#,
            ),
            (
                "websocket-streams",
                r#"{"enabled":false,"rollout":0,"description":"WebSocket streaming"}"#,
            ),
        ];
        kv_stores.insert(
            "feature-flags".to_string(),
            build_kv_bucket(
                "feature-flags",
                "Feature flag toggles",
                10,
                Duration::ZERO,
                &flags_entries,
            ),
        );

        let cache_entries = [
            (
                "user.42.profile",
                r#"{"name":"Alice","email":"alice@example.com","plan":"pro"}"#,
            ),
            (
                "user.1337.profile",
                r#"{"name":"Bob","email":"bob@example.com","plan":"free"}"#,
            ),
            (
                "product.101",
                r#"{"name":"Widget","price":9.99,"stock":142}"#,
            ),
            (
                "product.102",
                r#"{"name":"Gadget","price":24.99,"stock":37}"#,
            ),
            (
                "product.103",
                r#"{"name":"Doohickey","price":4.50,"stock":500}"#,
            ),
            (
                "stats.daily",
                r#"{"requests":145832,"errors":23,"p99_ms":142}"#,
            ),
            (
                "stats.hourly",
                r#"{"requests":6120,"errors":1,"p99_ms":98}"#,
            ),
        ];
        kv_stores.insert(
            "cache".to_string(),
            build_kv_bucket(
                "cache",
                "Application cache layer",
                1,
                Duration::from_secs(300),
                &cache_entries,
            ),
        );

        // Object Stores (3 buckets matching seedObjectStore)
        let mut obj_stores = BTreeMap::new();
        obj_stores.insert(
            "uploads".to_string(),
            build_obj_bucket(
                "uploads",
                "User file uploads",
                &[
                    (
                        "reports/2025-q1.csv",
                        b"date,revenue,orders\n2025-01-01,15234.50,142\n2025-01-02,18921.00,189\n2025-01-03,12003.75,98\n",
                    ),
                    (
                        "reports/2025-q2.csv",
                        b"date,revenue,orders\n2025-04-01,22100.00,201\n2025-04-02,19450.25,178\n",
                    ),
                    ("avatars/usr-00042.png", b"\x89PNG\r\n\x1a\nfake-png-128"),
                    ("avatars/usr-01337.png", b"\x89PNG\r\n\x1a\nfake-png-256"),
                    (
                        "docs/readme.txt",
                        b"This is a sample readme file for testing the object store.\nIt contains multiple lines of text.\n",
                    ),
                    (
                        "docs/changelog.md",
                        b"# Changelog\n\n## v1.0.0\n- Initial release\n- Added core features\n\n## v0.9.0\n- Beta release\n",
                    ),
                ],
            ),
        );
        obj_stores.insert(
            "backups".to_string(),
            build_obj_bucket(
                "backups",
                "Database backup snapshots",
                &[
                    (
                        "db-2025-01-14.sql.gz",
                        &[0x1f, 0x8b, 0x08, 0x00, 1, 2, 3, 4],
                    ),
                    (
                        "db-2025-01-15.sql.gz",
                        &[0x1f, 0x8b, 0x08, 0x00, 5, 6, 7, 8],
                    ),
                    ("config-2025-01-15.tar.gz", &[0x1f, 0x8b, 0x08, 0x00, 9, 10]),
                ],
            ),
        );
        obj_stores.insert(
            "templates".to_string(),
            build_obj_bucket(
                "templates",
                "Email and notification templates",
                &[
                    (
                        "email/welcome.html",
                        b"<html><body><h1>Welcome {{.Name}}!</h1><p>Thanks for signing up.</p></body></html>",
                    ),
                    (
                        "email/reset-password.html",
                        b"<html><body><h1>Password Reset</h1><p>Click <a href='{{.Link}}'>here</a> to reset.</p></body></html>",
                    ),
                    (
                        "email/order-confirmation.html",
                        b"<html><body><h1>Order #{{.OrderID}}</h1><p>Total: ${{.Total}}</p></body></html>",
                    ),
                    (
                        "sms/verification.txt",
                        b"Your verification code is {{.Code}}. Expires in 10 minutes.",
                    ),
                    (
                        "push/new-message.json",
                        br#"{"title":"New Message","body":"{{.Sender}} sent you a message","data":{"type":"message"}}"#,
                    ),
                ],
            ),
        );

        let advisories = vec![
            Advisory {
                advisory_type: "STREAM.CREATED".to_string(),
                stream: "ORDERS".to_string(),
                consumer: String::new(),
                message: "Stream ORDERS created".to_string(),
                timestamp: now - TimeDelta::minutes(15),
            },
            Advisory {
                advisory_type: "CONSUMER.CREATED".to_string(),
                stream: "ORDERS".to_string(),
                consumer: "order-processor".to_string(),
                message: "Consumer order-processor created".to_string(),
                timestamp: now - TimeDelta::minutes(14),
            },
        ];

        Self {
            state: Arc::new(RwLock::new(MockState {
                connected: true,
                server_url: "nats://localhost:4222".to_string(),
                domain: String::new(),
                stats: ConnectionStats {
                    in_msgs: 1580,
                    out_msgs: 1620,
                    in_bytes: 512_400,
                    out_bytes: 538_900,
                    reconnects: 0,
                },
                api_total: 42,
                api_errors: 0,
                streams,
                kv_stores,
                obj_stores,
                advisories,
                advisory_tx: None,
                subs: Vec::new(),
                kv_watchers: Vec::new(),
            })),
        }
    }
}

fn build_kv_bucket(
    bucket: &str,
    description: &str,
    history_limit: u8,
    ttl: Duration,
    entries: &[(&str, &str)],
) -> MockKVData {
    let now = Utc::now();
    let mut history = BTreeMap::new();
    let mut bytes = 0_u64;
    let mut rev = 1_u64;
    for &(k, v) in entries {
        let val = v.as_bytes().to_vec();
        bytes += val.len() as u64;
        history.insert(
            k.to_string(),
            vec![KVEntry {
                bucket: bucket.to_string(),
                key: k.to_string(),
                value: val,
                revision: rev,
                created: now - TimeDelta::minutes(5),
                operation: KVOperation::Put,
            }],
        );
        rev += 1;
    }
    MockKVData {
        status: KeyValueStoreStatus {
            bucket: bucket.to_string(),
            description: description.to_string(),
            key_count: history.len() as u64,
            bytes,
            history: history_limit,
            ttl,
            compressed: false,
            replicas: 1,
        },
        history,
        next_rev: rev,
    }
}

fn build_obj_bucket(bucket: &str, description: &str, items: &[(&str, &[u8])]) -> MockObjStoreData {
    let now = Utc::now();
    let mut objects = BTreeMap::new();
    let mut total_size = 0_u64;
    for (idx, &(name, data)) in items.iter().enumerate() {
        let mut hasher = Sha256::new();
        hasher.update(data);
        let digest = format!("SHA-256={}", hex::encode(hasher.finalize()));
        let size = data.len() as u64;
        total_size += size;
        let info = ObjectInfo {
            bucket: bucket.to_string(),
            name: name.to_string(),
            description: String::new(),
            size,
            chunks: 1,
            digest,
            nuid: format!("NUID-{bucket}-{idx:04}"),
            mod_time: now - TimeDelta::minutes((idx as i64) + 1),
            deleted: false,
        };
        objects.insert(name.to_string(), (info, data.to_vec()));
    }
    MockObjStoreData {
        status: ObjectStoreStatus {
            bucket: bucket.to_string(),
            description: description.to_string(),
            size: total_size,
            replicas: 1,
            sealed: false,
        },
        objects,
    }
}

struct MockSubHandle {
    active: Arc<AtomicBool>,
}

impl Subscription for MockSubHandle {
    fn unsubscribe(&self) {
        self.active.store(false, Ordering::SeqCst);
    }
}

struct MockKVWatcherHandle {
    active: Arc<AtomicBool>,
}

impl KVWatcher for MockKVWatcherHandle {
    fn stop(&self) {
        self.active.store(false, Ordering::SeqCst);
    }
}

#[async_trait]
impl Provider for MockProvider {
    fn close(&self) {
        if let Ok(mut st) = self.state.write() {
            st.connected = false;
        }
    }

    fn is_connected(&self) -> bool {
        self.state.read().map(|s| s.connected).unwrap_or(false)
    }

    fn connection_stats(&self) -> ConnectionStats {
        let Ok(mut st) = self.state.write() else {
            return ConnectionStats::default();
        };
        st.stats.in_msgs += 3;
        st.stats.out_msgs += 3;
        st.stats.in_bytes += 512;
        st.stats.out_bytes += 512;
        st.stats
    }

    fn server_info(&self) -> ServerInfo {
        let Ok(st) = self.state.read() else {
            return ServerInfo::default();
        };
        ServerInfo {
            name: "gnat-mock-server".to_string(),
            id: "ND6MOCKSERVERID123456".to_string(),
            version: "2.10.24".to_string(),
            cluster: "gnat-cluster".to_string(),
            host: st.server_url.clone(),
            rtt: Duration::from_micros(420),
            tls: false,
            max_payload: 1_048_576,
            client_id: 42,
            servers: vec![st.server_url.clone()],
            domain: st.domain.clone(),
            reconnects: st.stats.reconnects,
        }
    }

    async fn rtt(&self) -> Result<Duration> {
        Ok(Duration::from_micros(420))
    }

    fn server_url(&self) -> String {
        self.state
            .read()
            .map(|s| s.server_url.clone())
            .unwrap_or_else(|_| "nats://localhost:4222".to_string())
    }

    async fn reconnect(&self, cfg: &ConnectionConfig) -> Result<()> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::Connection("lock poisoned".to_string()))?;
        st.server_url = if cfg.url.is_empty() {
            "nats://localhost:4222".to_string()
        } else {
            cfg.url.clone()
        };
        st.domain = cfg.domain.clone();
        st.connected = true;
        st.stats.reconnects += 1;
        Ok(())
    }

    async fn jetstream_enabled(&self) -> bool {
        true
    }

    async fn account_info(&self) -> Result<AccountInfo> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let mut memory = 0_u64;
        let mut store = 0_u64;
        let mut consumers = 0_usize;
        for s in st.streams.values() {
            consumers += s.consumers.len();
            match s.info.config.storage {
                StorageType::Memory => memory += s.info.state.bytes,
                StorageType::File => store += s.info.state.bytes,
            }
        }
        for kv in st.kv_stores.values() {
            store += kv.status.bytes;
        }
        for obj in st.obj_stores.values() {
            store += obj.status.size;
        }
        Ok(AccountInfo {
            memory,
            store,
            streams: st.streams.len(),
            consumers,
            domain: st.domain.clone(),
            api: ApiStats {
                total: st.api_total,
                errors: st.api_errors,
            },
            limits: AccountLimits {
                max_memory: 1024 * 1024 * 1024,
                max_store: 10 * 1024 * 1024 * 1024,
                max_streams: -1,
                max_consumers: -1,
            },
        })
    }

    async fn list_streams(&self) -> Result<Vec<StreamInfo>> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        Ok(st.streams.values().map(|s| s.info.clone()).collect())
    }

    async fn get_stream_info(&self, name: &str) -> Result<StreamInfo> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        st.streams
            .get(name)
            .map(|s| s.info.clone())
            .ok_or_else(|| NatsError::NotFound(format!("stream {name:?} not found")))
    }

    async fn create_stream(&self, cfg: StreamConfig) -> Result<StreamInfo> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        st.api_total += 1;
        let info = StreamInfo {
            config: cfg.clone(),
            created: Utc::now(),
            state: StreamState::default(),
            cluster: None,
            mirror: None,
            sources: Vec::new(),
        };
        st.streams.insert(
            cfg.name.clone(),
            MockStreamData {
                info: info.clone(),
                messages: Vec::new(),
                consumers: BTreeMap::new(),
            },
        );
        Ok(info)
    }

    async fn update_stream(&self, cfg: StreamConfig) -> Result<StreamInfo> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        st.api_total += 1;
        let stream = st
            .streams
            .get_mut(&cfg.name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {:?} not found", cfg.name)))?;
        stream.info.config = cfg;
        Ok(stream.info.clone())
    }

    async fn delete_stream(&self, name: &str) -> Result<()> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        st.api_total += 1;
        if st.streams.remove(name).is_none() {
            return Err(NatsError::NotFound(format!("stream {name:?} not found")));
        }
        Ok(())
    }

    async fn stream_name_by_subject(&self, subject: &str) -> Result<String> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        for (name, stream) in &st.streams {
            if stream
                .info
                .config
                .subjects
                .iter()
                .any(|pat| subject_matches(pat, subject) || subject_matches(subject, pat))
            {
                return Ok(name.clone());
            }
        }
        Err(NatsError::NotFound(format!(
            "no stream found for subject {subject:?}"
        )))
    }

    async fn stream_subjects(&self, stream_name: &str) -> Result<HashMap<String, u64>> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let stream = st
            .streams
            .get(stream_name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {stream_name:?} not found")))?;
        let mut map = HashMap::new();
        for msg in &stream.messages {
            *map.entry(msg.subject.clone()).or_insert(0) += 1;
        }
        Ok(map)
    }

    async fn purge_stream(&self, name: &str) -> Result<()> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        st.api_total += 1;
        let stream = st
            .streams
            .get_mut(name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {name:?} not found")))?;
        stream.messages.clear();
        stream.info.state.msgs = 0;
        stream.info.state.bytes = 0;
        stream.info.state.num_subjects = 0;
        Ok(())
    }

    async fn purge_stream_subject(&self, name: &str, subject: &str) -> Result<()> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        st.api_total += 1;
        let stream = st
            .streams
            .get_mut(name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {name:?} not found")))?;
        stream
            .messages
            .retain(|m| !subject_matches(subject, &m.subject));
        stream.info.state.msgs = stream.messages.len() as u64;
        stream.info.state.bytes = stream.messages.iter().map(|m| m.data.len() as u64).sum();
        Ok(())
    }

    async fn get_message(&self, stream_name: &str, seq: u64) -> Result<RawMessage> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let stream = st
            .streams
            .get(stream_name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {stream_name:?} not found")))?;
        stream
            .messages
            .iter()
            .find(|m| m.sequence == seq)
            .cloned()
            .ok_or_else(|| NatsError::NotFound(format!("message seq {seq} not found")))
    }

    async fn get_last_message_for_subject(
        &self,
        stream_name: &str,
        subject: &str,
    ) -> Result<RawMessage> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let stream = st
            .streams
            .get(stream_name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {stream_name:?} not found")))?;
        stream
            .messages
            .iter()
            .rev()
            .find(|m| subject_matches(subject, &m.subject))
            .cloned()
            .ok_or_else(|| NatsError::NotFound(format!("no message for subject {subject:?}")))
    }

    async fn get_recent_messages_for_subject(
        &self,
        stream_name: &str,
        subject: &str,
        max_bytes: usize,
        max_msgs: usize,
    ) -> Result<Vec<RawMessage>> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let stream = st
            .streams
            .get(stream_name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {stream_name:?} not found")))?;
        let mut out = Vec::new();
        let mut bytes = 0_usize;
        for msg in stream.messages.iter().rev() {
            if subject_matches(subject, &msg.subject) {
                bytes += msg.data.len();
                out.push(msg.clone());
                if (max_msgs > 0 && out.len() >= max_msgs) || (max_bytes > 0 && bytes >= max_bytes)
                {
                    break;
                }
            }
        }
        out.reverse();
        Ok(out)
    }

    async fn delete_message(&self, stream_name: &str, seq: u64) -> Result<()> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let stream = st
            .streams
            .get_mut(stream_name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {stream_name:?} not found")))?;
        let before = stream.messages.len();
        stream.messages.retain(|m| m.sequence != seq);
        if stream.messages.len() == before {
            return Err(NatsError::NotFound(format!("message seq {seq} not found")));
        }
        stream.info.state.msgs = stream.messages.len() as u64;
        stream.info.state.bytes = stream.messages.iter().map(|m| m.data.len() as u64).sum();
        stream.info.state.num_deleted += 1;
        Ok(())
    }

    async fn list_consumers(&self, stream_name: &str) -> Result<Vec<ConsumerInfo>> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let stream = st
            .streams
            .get(stream_name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {stream_name:?} not found")))?;
        Ok(stream.consumers.values().cloned().collect())
    }

    async fn get_consumer_info(
        &self,
        stream_name: &str,
        consumer_name: &str,
    ) -> Result<ConsumerInfo> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let stream = st
            .streams
            .get(stream_name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {stream_name:?} not found")))?;
        stream
            .consumers
            .get(consumer_name)
            .cloned()
            .ok_or_else(|| NatsError::NotFound(format!("consumer {consumer_name:?} not found")))
    }

    async fn create_consumer(
        &self,
        stream_name: &str,
        cfg: ConsumerConfig,
    ) -> Result<ConsumerInfo> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        st.api_total += 1;
        let stream = st
            .streams
            .get_mut(stream_name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {stream_name:?} not found")))?;
        let info = ConsumerInfo {
            stream_name: stream_name.to_string(),
            name: cfg.name.clone(),
            created: Utc::now(),
            config: cfg.clone(),
            delivered: SequencePair::default(),
            ack_floor: SequencePair::default(),
            num_ack_pending: 0,
            num_redelivered: 0,
            num_waiting: 0,
            num_pending: stream.info.state.msgs,
        };
        stream.consumers.insert(cfg.name, info.clone());
        stream.info.state.consumers = stream.consumers.len();
        Ok(info)
    }

    async fn update_consumer(
        &self,
        stream_name: &str,
        cfg: ConsumerConfig,
    ) -> Result<ConsumerInfo> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        st.api_total += 1;
        let stream = st
            .streams
            .get_mut(stream_name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {stream_name:?} not found")))?;
        let consumer = stream
            .consumers
            .get_mut(&cfg.name)
            .ok_or_else(|| NatsError::NotFound(format!("consumer {:?} not found", cfg.name)))?;
        consumer.config = cfg;
        Ok(consumer.clone())
    }

    async fn delete_consumer(&self, stream_name: &str, consumer_name: &str) -> Result<()> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        st.api_total += 1;
        let stream = st
            .streams
            .get_mut(stream_name)
            .ok_or_else(|| NatsError::NotFound(format!("stream {stream_name:?} not found")))?;
        if stream.consumers.remove(consumer_name).is_none() {
            return Err(NatsError::NotFound(format!(
                "consumer {consumer_name:?} not found"
            )));
        }
        stream.info.state.consumers = stream.consumers.len();
        Ok(())
    }

    async fn list_kv_stores(&self) -> Result<Vec<KeyValueStoreStatus>> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        Ok(st.kv_stores.values().map(|k| k.status.clone()).collect())
    }

    async fn list_kv_keys(&self, bucket: &str) -> Result<Vec<String>> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let kv = st
            .kv_stores
            .get(bucket)
            .ok_or_else(|| NatsError::NotFound(format!("KV bucket {bucket:?} not found")))?;
        Ok(kv
            .history
            .iter()
            .filter(|(_, entries)| {
                entries
                    .last()
                    .is_some_and(|e| e.operation == KVOperation::Put)
            })
            .map(|(k, _)| k.clone())
            .collect())
    }

    async fn get_kv_entry(&self, bucket: &str, key: &str) -> Result<KVEntry> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let kv = st
            .kv_stores
            .get(bucket)
            .ok_or_else(|| NatsError::NotFound(format!("KV bucket {bucket:?} not found")))?;
        kv.history
            .get(key)
            .and_then(|revs| revs.last())
            .cloned()
            .ok_or_else(|| NatsError::NotFound(format!("key {key:?} not found in {bucket:?}")))
    }

    async fn get_kv_revision(&self, bucket: &str, key: &str, revision: u64) -> Result<KVEntry> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let kv = st
            .kv_stores
            .get(bucket)
            .ok_or_else(|| NatsError::NotFound(format!("KV bucket {bucket:?} not found")))?;
        kv.history
            .get(key)
            .and_then(|revs| revs.iter().find(|e| e.revision == revision))
            .cloned()
            .ok_or_else(|| {
                NatsError::NotFound(format!(
                    "key {key:?} rev {revision} not found in {bucket:?}"
                ))
            })
    }

    async fn get_kv_history(&self, bucket: &str, key: &str) -> Result<Vec<KVEntry>> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let kv = st
            .kv_stores
            .get(bucket)
            .ok_or_else(|| NatsError::NotFound(format!("KV bucket {bucket:?} not found")))?;
        kv.history
            .get(key)
            .cloned()
            .ok_or_else(|| NatsError::NotFound(format!("key {key:?} not found in {bucket:?}")))
    }

    async fn put_kv(&self, bucket: &str, key: &str, value: Vec<u8>) -> Result<u64> {
        let (rev, evt, watchers) = {
            let mut st = self
                .state
                .write()
                .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
            let kv = st
                .kv_stores
                .get_mut(bucket)
                .ok_or_else(|| NatsError::NotFound(format!("KV bucket {bucket:?} not found")))?;
            let rev = kv.next_rev;
            kv.next_rev += 1;
            let now = Utc::now();
            let entry = KVEntry {
                bucket: bucket.to_string(),
                key: key.to_string(),
                value: value.clone(),
                revision: rev,
                created: now,
                operation: KVOperation::Put,
            };
            let max_hist = (kv.status.history as usize).max(1);
            let revs = kv.history.entry(key.to_string()).or_default();
            revs.push(entry);
            if revs.len() > max_hist {
                let drop_count = revs.len() - max_hist;
                revs.drain(0..drop_count);
            }
            kv.status.key_count = kv
                .history
                .values()
                .filter(|r| r.last().is_some_and(|e| e.operation == KVOperation::Put))
                .count() as u64;
            kv.status.bytes = kv
                .history
                .values()
                .flat_map(|r| r.iter())
                .map(|e| e.value.len() as u64)
                .sum();

            let evt = KVWatchEvent {
                key: key.to_string(),
                operation: "PUT".to_string(),
                value_size: value.len(),
                revision: rev,
                timestamp: now,
            };
            let watchers: Vec<mpsc::Sender<KVWatchEvent>> = st
                .kv_watchers
                .iter()
                .filter(|w| w.bucket == bucket && w.active.load(Ordering::SeqCst))
                .map(|w| w.tx.clone())
                .collect();
            (rev, evt, watchers)
        };
        for tx in watchers {
            let _ = tx.try_send(evt.clone());
        }
        Ok(rev)
    }

    async fn delete_kv_key(&self, bucket: &str, key: &str) -> Result<()> {
        let (evt, watchers) = {
            let mut st = self
                .state
                .write()
                .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
            let kv = st
                .kv_stores
                .get_mut(bucket)
                .ok_or_else(|| NatsError::NotFound(format!("KV bucket {bucket:?} not found")))?;
            let rev = kv.next_rev;
            kv.next_rev += 1;
            let now = Utc::now();
            let entry = KVEntry {
                bucket: bucket.to_string(),
                key: key.to_string(),
                value: Vec::new(),
                revision: rev,
                created: now,
                operation: KVOperation::Delete,
            };
            kv.history.entry(key.to_string()).or_default().push(entry);
            kv.status.key_count = kv
                .history
                .values()
                .filter(|r| r.last().is_some_and(|e| e.operation == KVOperation::Put))
                .count() as u64;
            let evt = KVWatchEvent {
                key: key.to_string(),
                operation: "DELETE".to_string(),
                value_size: 0,
                revision: rev,
                timestamp: now,
            };
            let watchers: Vec<mpsc::Sender<KVWatchEvent>> = st
                .kv_watchers
                .iter()
                .filter(|w| w.bucket == bucket && w.active.load(Ordering::SeqCst))
                .map(|w| w.tx.clone())
                .collect();
            (evt, watchers)
        };
        for tx in watchers {
            let _ = tx.try_send(evt.clone());
        }
        Ok(())
    }

    async fn create_kv(&self, cfg: KeyValueConfig) -> Result<KeyValueStoreStatus> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let status = KeyValueStoreStatus {
            bucket: cfg.bucket.clone(),
            description: cfg.description,
            key_count: 0,
            bytes: 0,
            history: cfg.history.max(1),
            ttl: cfg.ttl,
            compressed: cfg.compressed,
            replicas: cfg.replicas.max(1),
        };
        st.kv_stores.insert(
            cfg.bucket,
            MockKVData {
                status: status.clone(),
                history: BTreeMap::new(),
                next_rev: 1,
            },
        );
        Ok(status)
    }

    async fn delete_kv(&self, bucket: &str) -> Result<()> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        if st.kv_stores.remove(bucket).is_none() {
            return Err(NatsError::NotFound(format!(
                "KV bucket {bucket:?} not found"
            )));
        }
        Ok(())
    }

    async fn watch_kv(
        &self,
        bucket: &str,
        tx: mpsc::Sender<KVWatchEvent>,
    ) -> Result<Box<dyn KVWatcher>> {
        let (initial, active) = {
            let mut st = self
                .state
                .write()
                .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
            let kv = st
                .kv_stores
                .get(bucket)
                .ok_or_else(|| NatsError::NotFound(format!("KV bucket {bucket:?} not found")))?;
            let mut initial = Vec::new();
            for entries in kv.history.values() {
                if let Some(last) = entries.last() {
                    initial.push(KVWatchEvent {
                        key: last.key.clone(),
                        operation: last.operation.as_str().to_string(),
                        value_size: last.value.len(),
                        revision: last.revision,
                        timestamp: last.created,
                    });
                }
            }
            let active = Arc::new(AtomicBool::new(true));
            st.kv_watchers.push(MockKVWatchSub {
                bucket: bucket.to_string(),
                active: Arc::clone(&active),
                tx: tx.clone(),
            });
            (initial, active)
        };
        for evt in initial {
            let _ = tx.try_send(evt);
        }
        Ok(Box::new(MockKVWatcherHandle { active }))
    }

    async fn list_object_stores(&self) -> Result<Vec<ObjectStoreStatus>> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        Ok(st.obj_stores.values().map(|o| o.status.clone()).collect())
    }

    async fn create_object_store(&self, cfg: ObjectStoreConfig) -> Result<ObjectStoreStatus> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let status = ObjectStoreStatus {
            bucket: cfg.bucket.clone(),
            description: cfg.description,
            size: 0,
            replicas: cfg.replicas.max(1),
            sealed: false,
        };
        st.obj_stores.insert(
            cfg.bucket,
            MockObjStoreData {
                status: status.clone(),
                objects: BTreeMap::new(),
            },
        );
        Ok(status)
    }

    async fn delete_object_store(&self, bucket: &str) -> Result<()> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        if st.obj_stores.remove(bucket).is_none() {
            return Err(NatsError::NotFound(format!(
                "object store {bucket:?} not found"
            )));
        }
        Ok(())
    }

    async fn list_objects(&self, bucket: &str) -> Result<Vec<ObjectInfo>> {
        let st = self
            .state
            .read()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let store = st
            .obj_stores
            .get(bucket)
            .ok_or_else(|| NatsError::NotFound(format!("object store {bucket:?} not found")))?;
        Ok(store
            .objects
            .values()
            .map(|(info, _)| info.clone())
            .collect())
    }

    async fn delete_object(&self, bucket: &str, name: &str) -> Result<()> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let store = st
            .obj_stores
            .get_mut(bucket)
            .ok_or_else(|| NatsError::NotFound(format!("object store {bucket:?} not found")))?;
        if store.objects.remove(name).is_none() {
            return Err(NatsError::NotFound(format!(
                "object {name:?} not found in {bucket:?}"
            )));
        }
        store.status.size = store.objects.values().map(|(i, _)| i.size).sum();
        Ok(())
    }

    async fn put_object(&self, bucket: &str, name: &str, data: Vec<u8>) -> Result<ObjectInfo> {
        let mut st = self
            .state
            .write()
            .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
        let store = st
            .obj_stores
            .get_mut(bucket)
            .ok_or_else(|| NatsError::NotFound(format!("object store {bucket:?} not found")))?;
        let mut hasher = Sha256::new();
        hasher.update(&data);
        let digest = format!("SHA-256={}", hex::encode(hasher.finalize()));
        let info = ObjectInfo {
            bucket: bucket.to_string(),
            name: name.to_string(),
            description: String::new(),
            size: data.len() as u64,
            chunks: 1,
            digest,
            nuid: format!("NUID-{bucket}-{}", store.objects.len() + 1),
            mod_time: Utc::now(),
            deleted: false,
        };
        store.objects.insert(name.to_string(), (info.clone(), data));
        store.status.size = store.objects.values().map(|(i, _)| i.size).sum();
        Ok(info)
    }

    async fn request(
        &self,
        subject: &str,
        data: Vec<u8>,
        headers: HashMap<String, Vec<String>>,
        _timeout: Duration,
    ) -> Result<RequestResponse> {
        let now = Utc::now().to_rfc3339();
        let req_str = String::from_utf8_lossy(&data);
        let payload_str = match subject {
            "echo" => {
                let valid_json = serde_json::from_slice::<serde_json::Value>(&data).is_ok();
                let payload_repr = if valid_json && !req_str.trim().is_empty() {
                    req_str.to_string()
                } else {
                    serde_json::to_string(&req_str).unwrap_or_else(|_| "\"\"".to_string())
                };
                format!(
                    r#"{{"echo":true,"received_bytes":{},"payload":{payload_repr},"server_time":"{now}"}}"#,
                    data.len()
                )
            }
            "orders.get" => {
                let order_id = if req_str.trim().is_empty() {
                    "ORD-000042"
                } else {
                    req_str.trim()
                };
                format!(
                    r#"{{"order_id":"{order_id}","status":"completed","region":"us-east","amount":149.99,"items":[{{"sku":"ITEM-1042","name":"Widget","qty":2,"price":49.99}},{{"sku":"ITEM-2048","name":"Gadget","qty":1,"price":50.01}}],"customer":{{"id":"cust-0042","name":"Test User","email":"test@example.com"}},"created_at":"{now}"}}"#
                )
            }
            "health.check" => {
                format!(
                    r#"{{"status":"healthy","uptime_seconds":86400,"version":"1.0.0","services":{{"database":"ok","cache":"ok","queue":"ok"}},"timestamp":"{now}"}}"#
                )
            }
            "users.get" => {
                let user_id = if req_str.trim().is_empty() {
                    "usr-00042"
                } else {
                    req_str.trim()
                };
                format!(
                    r#"{{"user":{{"id":"{user_id}","profile":{{"name":"User {user_id}","email":"{user_id}@example.com","avatar":"https://example.com/avatars/{user_id}.png","preferences":{{"theme":"dark","language":"en","notifications":{{"email":true,"push":false,"sms":true}}}}}},"account":{{"plan":"pro","created":"{now}","usage":{{"storage_mb":512,"api_calls":42000,"bandwidth_mb":1024}}}},"tags":["active","verified","premium"]}}}}"#
                )
            }
            "slow.echo" => {
                format!(
                    r#"{{"echo":true,"delay_ms":500,"payload":{}}}"#,
                    serde_json::to_string(&req_str).unwrap_or_else(|_| "\"\"".to_string())
                )
            }
            _ => {
                format!(
                    r#"{{"subject":"{subject}","ok":true,"received_bytes":{},"timestamp":"{now}"}}"#,
                    data.len()
                )
            }
        };

        Ok(RequestResponse {
            subject: format!("_INBOX.{subject}.reply"),
            data: payload_str.into_bytes(),
            headers,
        })
    }

    async fn publish(
        &self,
        subject: &str,
        data: Vec<u8>,
        headers: HashMap<String, Vec<String>>,
    ) -> Result<()> {
        let (live_msg, matching_subs) = {
            let mut st = self
                .state
                .write()
                .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
            st.stats.out_msgs += 1;
            st.stats.out_bytes += data.len() as u64;
            let now = Utc::now();

            let mut matched_stream = String::new();
            let mut assigned_seq = 0_u64;

            for (stream_name, stream) in &mut st.streams {
                if stream
                    .info
                    .config
                    .subjects
                    .iter()
                    .any(|pat| subject_matches(pat, subject))
                {
                    let next_seq = stream.info.state.last_seq + 1;
                    stream.info.state.last_seq = next_seq;
                    stream.info.state.msgs += 1;
                    stream.info.state.bytes += data.len() as u64;
                    stream.info.state.last_time = Some(now);
                    if stream.info.state.first_seq == 0 {
                        stream.info.state.first_seq = 1;
                        stream.info.state.first_time = Some(now);
                    }
                    stream.messages.push(RawMessage {
                        subject: subject.to_string(),
                        sequence: next_seq,
                        data: data.clone(),
                        headers: headers.clone(),
                        time: now,
                    });
                    matched_stream = stream_name.clone();
                    assigned_seq = next_seq;
                    break;
                }
            }

            let live_msg = LiveMessage {
                subject: subject.to_string(),
                data,
                headers,
                timestamp: now,
                sequence: assigned_seq,
                stream: matched_stream.clone(),
            };

            let matching_subs: Vec<mpsc::Sender<LiveMessage>> = st
                .subs
                .iter()
                .filter(|s| {
                    if !s.active.load(Ordering::SeqCst) {
                        return false;
                    }
                    if let Some(ref sf) = s.stream_filter {
                        return sf == &matched_stream;
                    }
                    subject_matches(&s.pattern, subject)
                })
                .map(|s| s.tx.clone())
                .collect();

            (live_msg, matching_subs)
        };

        for tx in matching_subs {
            let _ = tx.try_send(live_msg.clone());
        }
        Ok(())
    }

    async fn subscribe_advisories(&self, tx: mpsc::Sender<Advisory>) -> Result<()> {
        let existing = {
            let mut st = self
                .state
                .write()
                .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
            st.advisory_tx = Some(tx.clone());
            st.advisories.clone()
        };
        for adv in existing {
            let _ = tx.try_send(adv);
        }
        Ok(())
    }

    fn unsubscribe_advisories(&self) {
        if let Ok(mut st) = self.state.write() {
            st.advisory_tx = None;
        }
    }

    async fn subscribe(
        &self,
        subject: &str,
        tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>> {
        let active = Arc::new(AtomicBool::new(true));
        if let Ok(mut st) = self.state.write() {
            st.subs.push(MockSubEntry {
                pattern: subject.to_string(),
                stream_filter: None,
                active: Arc::clone(&active),
                tx,
            });
        }
        Ok(Box::new(MockSubHandle { active }))
    }

    async fn subscribe_jetstream(
        &self,
        subject: &str,
        policy: DeliverPolicy,
        tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>> {
        let stream_name = self.stream_name_by_subject(subject).await?;
        self.subscribe_js_internal(&stream_name, Some(subject), policy, tx)
    }

    async fn subscribe_jetstream_stream(
        &self,
        stream_name: &str,
        policy: DeliverPolicy,
        tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>> {
        self.subscribe_js_internal(stream_name, None, policy, tx)
    }
}

impl MockProvider {
    fn subscribe_js_internal(
        &self,
        stream_name: &str,
        filter_subject: Option<&str>,
        policy: DeliverPolicy,
        tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>> {
        let (replay, active) = {
            let mut st = self
                .state
                .write()
                .map_err(|_| NatsError::JetStream("lock poisoned".to_string()))?;
            let stream = st
                .streams
                .get(stream_name)
                .ok_or_else(|| NatsError::NotFound(format!("stream {stream_name:?} not found")))?;

            let matching: Vec<&RawMessage> = stream
                .messages
                .iter()
                .filter(|m| filter_subject.is_none_or(|pat| subject_matches(pat, &m.subject)))
                .collect();

            let selected: Vec<&RawMessage> = match policy {
                DeliverPolicy::All
                | DeliverPolicy::ByStartSequence
                | DeliverPolicy::ByStartTime => matching,
                DeliverPolicy::Last => matching.last().copied().into_iter().collect(),
                DeliverPolicy::New => Vec::new(),
                DeliverPolicy::LastPerSubject => {
                    let mut by_subj: BTreeMap<&str, &RawMessage> = BTreeMap::new();
                    for m in matching {
                        by_subj.insert(&m.subject, m);
                    }
                    by_subj.into_values().collect()
                }
            };

            let replay: Vec<LiveMessage> = selected
                .into_iter()
                .map(|m| LiveMessage {
                    subject: m.subject.clone(),
                    data: m.data.clone(),
                    headers: m.headers.clone(),
                    timestamp: m.time,
                    sequence: m.sequence,
                    stream: stream_name.to_string(),
                })
                .collect();

            let active = Arc::new(AtomicBool::new(true));
            st.subs.push(MockSubEntry {
                pattern: filter_subject.unwrap_or(">").to_string(),
                stream_filter: if filter_subject.is_none() {
                    Some(stream_name.to_string())
                } else {
                    None
                },
                active: Arc::clone(&active),
                tx: tx.clone(),
            });
            (replay, active)
        };

        for msg in replay {
            let _ = tx.try_send(msg);
        }
        Ok(Box::new(MockSubHandle { active }))
    }
}
