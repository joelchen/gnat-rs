//! NATS & JetStream `Provider` trait and domain data models.

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc;

use crate::config::ConnectionConfig;

#[derive(Debug, Error)]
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

pub type Result<T> = std::result::Result<T, NatsError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RetentionPolicy {
    #[default]
    Limits,
    Interest,
    WorkQueue,
}

impl RetentionPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Limits => "Limits",
            Self::Interest => "Interest",
            Self::WorkQueue => "WorkQueue",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum StorageType {
    #[default]
    File,
    Memory,
}

impl StorageType {
    pub fn label(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Memory => "Memory",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DiscardPolicy {
    #[default]
    Old,
    New,
}

impl DiscardPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Old => "Old",
            Self::New => "New",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AckPolicy {
    #[default]
    Explicit,
    None,
    All,
}

impl AckPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Explicit => "Explicit",
            Self::None => "None",
            Self::All => "All",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DeliverPolicy {
    #[default]
    All,
    Last,
    New,
    ByStartSequence,
    ByStartTime,
    LastPerSubject,
}

impl DeliverPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Last => "Last",
            Self::New => "New",
            Self::ByStartSequence => "ByStartSequence",
            Self::ByStartTime => "ByStartTime",
            Self::LastPerSubject => "LastPerSubject",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Last => "Last",
            Self::New => "New",
            Self::ByStartSequence => "StartSeq",
            Self::ByStartTime => "StartTime",
            Self::LastPerSubject => "LastPerSubj",
        }
    }

    pub fn cycle_next(self) -> Self {
        match self {
            Self::All => Self::Last,
            Self::Last => Self::New,
            Self::New => Self::LastPerSubject,
            Self::LastPerSubject | Self::ByStartSequence | Self::ByStartTime => Self::All,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ReplayPolicy {
    #[default]
    Instant,
    Original,
}

impl ReplayPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Instant => "Instant",
            Self::Original => "Original",
        }
    }
}

/// Stream configuration matching NATS JetStream `StreamConfig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamConfig {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub subjects: Vec<String>,
    #[serde(default)]
    pub retention: RetentionPolicy,
    #[serde(default)]
    pub storage: StorageType,
    #[serde(default = "default_replicas")]
    pub replicas: usize,
    #[serde(default)]
    pub discard: DiscardPolicy,
    #[serde(default = "default_unlimited")]
    pub max_msgs: i64,
    #[serde(default = "default_unlimited")]
    pub max_bytes: i64,
    #[serde(default)]
    pub max_age: Duration,
    #[serde(default = "default_unlimited_i32")]
    pub max_msg_size: i32,
    #[serde(default = "default_unlimited_i32")]
    pub max_consumers: i32,
    #[serde(default = "default_unlimited")]
    pub max_msgs_per_subject: i64,
    #[serde(default)]
    pub duplicates: Duration,
    #[serde(default)]
    pub sealed: bool,
    #[serde(default)]
    pub deny_delete: bool,
    #[serde(default)]
    pub deny_purge: bool,
    #[serde(default)]
    pub allow_rollup: bool,
    #[serde(default)]
    pub allow_direct: bool,
    #[serde(default)]
    pub no_ack: bool,
}

fn default_replicas() -> usize {
    1
}

fn default_unlimited() -> i64 {
    -1
}

fn default_unlimited_i32() -> i32 {
    -1
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            subjects: Vec::new(),
            retention: RetentionPolicy::Limits,
            storage: StorageType::File,
            replicas: 1,
            discard: DiscardPolicy::Old,
            max_msgs: -1,
            max_bytes: -1,
            max_age: Duration::ZERO,
            max_msg_size: -1,
            max_consumers: -1,
            max_msgs_per_subject: -1,
            duplicates: Duration::ZERO,
            sealed: false,
            deny_delete: false,
            deny_purge: false,
            allow_rollup: false,
            allow_direct: false,
            no_ack: false,
        }
    }
}

/// Live state counters for a JetStream stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StreamState {
    pub msgs: u64,
    pub bytes: u64,
    pub first_seq: u64,
    pub first_time: Option<DateTime<Utc>>,
    pub last_seq: u64,
    pub last_time: Option<DateTime<Utc>>,
    pub consumers: usize,
    pub num_deleted: usize,
    pub num_subjects: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StreamSourceInfo {
    pub name: String,
    pub lag: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PeerInfo {
    pub name: String,
    pub current: bool,
    pub offline: bool,
    pub active: Duration,
    pub lag: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ClusterInfo {
    pub name: String,
    pub leader: String,
    pub replicas: Vec<PeerInfo>,
}

/// Full stream metadata (`Config` + `State` + `Cluster` + `Sources`/`Mirror`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub config: StreamConfig,
    pub created: DateTime<Utc>,
    pub state: StreamState,
    pub cluster: Option<ClusterInfo>,
    pub mirror: Option<StreamSourceInfo>,
    pub sources: Vec<StreamSourceInfo>,
}

/// Consumer configuration matching NATS JetStream `ConsumerConfig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsumerConfig {
    pub name: String,
    #[serde(default)]
    pub durable: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub deliver_policy: DeliverPolicy,
    #[serde(default)]
    pub ack_policy: AckPolicy,
    #[serde(default = "default_ack_wait")]
    pub ack_wait: Duration,
    #[serde(default = "default_unlimited")]
    pub max_deliver: i64,
    #[serde(default)]
    pub filter_subject: String,
    #[serde(default)]
    pub filter_subjects: Vec<String>,
    #[serde(default)]
    pub replay_policy: ReplayPolicy,
    #[serde(default)]
    pub max_waiting: usize,
    #[serde(default = "default_max_ack_pending")]
    pub max_ack_pending: usize,
    #[serde(default)]
    pub inactive_threshold: Duration,
    #[serde(default)]
    pub max_request_batch: usize,
    #[serde(default)]
    pub max_request_expires: Duration,
}

fn default_ack_wait() -> Duration {
    Duration::from_secs(30)
}

fn default_max_ack_pending() -> usize {
    1000
}

impl Default for ConsumerConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            durable: String::new(),
            description: String::new(),
            deliver_policy: DeliverPolicy::All,
            ack_policy: AckPolicy::Explicit,
            ack_wait: Duration::from_secs(30),
            max_deliver: -1,
            filter_subject: String::new(),
            filter_subjects: Vec::new(),
            replay_policy: ReplayPolicy::Instant,
            max_waiting: 512,
            max_ack_pending: 1000,
            inactive_threshold: Duration::ZERO,
            max_request_batch: 0,
            max_request_expires: Duration::ZERO,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SequencePair {
    pub consumer: u64,
    pub stream: u64,
}

/// Full consumer metadata (`Config` + delivery/ack state).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsumerInfo {
    pub stream_name: String,
    pub name: String,
    pub created: DateTime<Utc>,
    pub config: ConsumerConfig,
    pub delivered: SequencePair,
    pub ack_floor: SequencePair,
    pub num_ack_pending: usize,
    pub num_redelivered: usize,
    pub num_waiting: usize,
    pub num_pending: u64,
}

impl ConsumerInfo {
    pub fn display_name(&self) -> &str {
        if !self.config.name.is_empty() {
            &self.config.name
        } else if !self.config.durable.is_empty() {
            &self.config.durable
        } else if !self.name.is_empty() {
            &self.name
        } else {
            "(ephemeral)"
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AccountLimits {
    pub max_memory: i64,
    pub max_store: i64,
    pub max_streams: i32,
    pub max_consumers: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ApiStats {
    pub total: u64,
    pub errors: u64,
}

/// JetStream account resource usage and limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AccountInfo {
    pub memory: u64,
    pub store: u64,
    pub streams: usize,
    pub consumers: usize,
    pub domain: String,
    pub api: ApiStats,
    pub limits: AccountLimits,
}

/// Key-Value bucket creation settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyValueConfig {
    pub bucket: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_kv_history")]
    pub history: u8,
    #[serde(default)]
    pub ttl: Duration,
    #[serde(default)]
    pub max_value_size: i32,
    #[serde(default)]
    pub max_bytes: i64,
    #[serde(default = "default_replicas")]
    pub replicas: usize,
    #[serde(default)]
    pub compressed: bool,
}

fn default_kv_history() -> u8 {
    1
}

impl Default for KeyValueConfig {
    fn default() -> Self {
        Self {
            bucket: String::new(),
            description: String::new(),
            history: 1,
            ttl: Duration::ZERO,
            max_value_size: -1,
            max_bytes: -1,
            replicas: 1,
            compressed: false,
        }
    }
}

/// Status summary for a Key-Value bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct KeyValueStoreStatus {
    pub bucket: String,
    pub description: String,
    pub key_count: u64,
    pub bytes: u64,
    pub history: u8,
    pub ttl: Duration,
    pub compressed: bool,
    pub replicas: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum KVOperation {
    #[default]
    Put,
    Delete,
    Purge,
}

impl KVOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Put => "PUT",
            Self::Delete => "DELETE",
            Self::Purge => "PURGE",
        }
    }

    pub fn short_str(self) -> &'static str {
        match self {
            Self::Put => "PUT",
            Self::Delete => "DEL",
            Self::Purge => "PURGE",
        }
    }
}

/// Single entry revision in a Key-Value store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KVEntry {
    pub bucket: String,
    pub key: String,
    pub value: Vec<u8>,
    pub revision: u64,
    pub created: DateTime<Utc>,
    pub operation: KVOperation,
}

/// Real-time change notification from watching a Key-Value bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KVWatchEvent {
    pub key: String,
    pub operation: String,
    pub value_size: usize,
    pub revision: u64,
    pub timestamp: DateTime<Utc>,
}

/// Active Key-Value watch handle.
pub trait KVWatcher: Send + Sync {
    fn stop(&self);
}

/// Object Store bucket creation settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectStoreConfig {
    pub bucket: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub max_bytes: i64,
    #[serde(default = "default_replicas")]
    pub replicas: usize,
}

impl Default for ObjectStoreConfig {
    fn default() -> Self {
        Self {
            bucket: String::new(),
            description: String::new(),
            max_bytes: -1,
            replicas: 1,
        }
    }
}

/// Status summary for an Object Store bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ObjectStoreStatus {
    pub bucket: String,
    pub description: String,
    pub size: u64,
    pub replicas: usize,
    pub sealed: bool,
}

/// Metadata for a stored object in an Object Store bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectInfo {
    pub bucket: String,
    pub name: String,
    pub description: String,
    pub size: u64,
    pub chunks: u32,
    pub digest: String,
    pub nuid: String,
    pub mod_time: DateTime<Utc>,
    pub deleted: bool,
}

/// Message retrieved directly by sequence from a JetStream stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawMessage {
    pub subject: String,
    pub sequence: u64,
    pub data: Vec<u8>,
    pub headers: HashMap<String, Vec<String>>,
    pub time: DateTime<Utc>,
}

/// Message received from a live Core NATS or JetStream subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveMessage {
    pub subject: String,
    pub data: Vec<u8>,
    pub headers: HashMap<String, Vec<String>>,
    pub timestamp: DateTime<Utc>,
    pub sequence: u64,
    pub stream: String,
}

/// Response from a NATS Request/Reply interaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestResponse {
    pub subject: String,
    pub data: Vec<u8>,
    pub headers: HashMap<String, Vec<String>>,
}

/// Active subscription handle.
pub trait Subscription: Send + Sync {
    fn unsubscribe(&self);
}

/// Basic cumulative connection traffic statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ConnectionStats {
    pub in_msgs: u64,
    pub out_msgs: u64,
    pub in_bytes: u64,
    pub out_bytes: u64,
    pub reconnects: u64,
}

/// Identity and configuration of the connected NATS server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ServerInfo {
    pub name: String,
    pub id: String,
    pub version: String,
    pub cluster: String,
    pub host: String,
    pub rtt: Duration,
    pub tls: bool,
    pub max_payload: i64,
    pub client_id: u64,
    pub servers: Vec<String>,
    pub domain: String,
    pub reconnects: u64,
}

/// JetStream advisory event (`$JS.EVENT.ADVISORY.>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Advisory {
    #[serde(rename = "type")]
    pub advisory_type: String,
    pub stream: String,
    pub consumer: String,
    pub message: String,
    pub timestamp: DateTime<Utc>,
}

/// Abstracts all NATS and JetStream operations for the TUI (`RealClient` and `MockProvider`).
#[async_trait]
pub trait Provider: Send + Sync {
    // Connection & Server
    fn close(&self);
    fn is_connected(&self) -> bool;
    fn connection_stats(&self) -> ConnectionStats;
    fn server_info(&self) -> ServerInfo;
    async fn rtt(&self) -> Result<Duration>;
    fn server_url(&self) -> String;
    async fn reconnect(&self, cfg: &ConnectionConfig) -> Result<()>;

    // JetStream Availability & Account
    async fn jetstream_enabled(&self) -> bool;
    async fn account_info(&self) -> Result<AccountInfo>;

    // Streams
    async fn list_streams(&self) -> Result<Vec<StreamInfo>>;
    async fn get_stream_info(&self, name: &str) -> Result<StreamInfo>;
    async fn create_stream(&self, cfg: StreamConfig) -> Result<StreamInfo>;
    async fn update_stream(&self, cfg: StreamConfig) -> Result<StreamInfo>;
    async fn delete_stream(&self, name: &str) -> Result<()>;
    async fn stream_name_by_subject(&self, subject: &str) -> Result<String>;

    // Stream Operations
    async fn stream_subjects(&self, stream_name: &str) -> Result<HashMap<String, u64>>;
    async fn purge_stream(&self, name: &str) -> Result<()>;
    async fn purge_stream_subject(&self, name: &str, subject: &str) -> Result<()>;
    async fn get_message(&self, stream_name: &str, seq: u64) -> Result<RawMessage>;
    async fn get_last_message_for_subject(
        &self,
        stream_name: &str,
        subject: &str,
    ) -> Result<RawMessage>;
    async fn get_recent_messages_for_subject(
        &self,
        stream_name: &str,
        subject: &str,
        max_bytes: usize,
        max_msgs: usize,
    ) -> Result<Vec<RawMessage>>;
    async fn delete_message(&self, stream_name: &str, seq: u64) -> Result<()>;

    // Consumers
    async fn list_consumers(&self, stream_name: &str) -> Result<Vec<ConsumerInfo>>;
    async fn get_consumer_info(
        &self,
        stream_name: &str,
        consumer_name: &str,
    ) -> Result<ConsumerInfo>;
    async fn create_consumer(&self, stream_name: &str, cfg: ConsumerConfig)
    -> Result<ConsumerInfo>;
    async fn update_consumer(&self, stream_name: &str, cfg: ConsumerConfig)
    -> Result<ConsumerInfo>;
    async fn delete_consumer(&self, stream_name: &str, consumer_name: &str) -> Result<()>;

    // Key-Value
    async fn list_kv_stores(&self) -> Result<Vec<KeyValueStoreStatus>>;
    async fn list_kv_keys(&self, bucket: &str) -> Result<Vec<String>>;
    async fn get_kv_entry(&self, bucket: &str, key: &str) -> Result<KVEntry>;
    async fn get_kv_revision(&self, bucket: &str, key: &str, revision: u64) -> Result<KVEntry>;
    async fn get_kv_history(&self, bucket: &str, key: &str) -> Result<Vec<KVEntry>>;
    async fn put_kv(&self, bucket: &str, key: &str, value: Vec<u8>) -> Result<u64>;
    async fn delete_kv_key(&self, bucket: &str, key: &str) -> Result<()>;
    async fn create_kv(&self, cfg: KeyValueConfig) -> Result<KeyValueStoreStatus>;
    async fn delete_kv(&self, bucket: &str) -> Result<()>;
    async fn watch_kv(
        &self,
        bucket: &str,
        tx: mpsc::Sender<KVWatchEvent>,
    ) -> Result<Box<dyn KVWatcher>>;

    // Object Store
    async fn list_object_stores(&self) -> Result<Vec<ObjectStoreStatus>>;
    async fn create_object_store(&self, cfg: ObjectStoreConfig) -> Result<ObjectStoreStatus>;
    async fn delete_object_store(&self, bucket: &str) -> Result<()>;
    async fn list_objects(&self, bucket: &str) -> Result<Vec<ObjectInfo>>;
    async fn delete_object(&self, bucket: &str, name: &str) -> Result<()>;
    async fn put_object(&self, bucket: &str, name: &str, data: Vec<u8>) -> Result<ObjectInfo>;

    // Request/Reply & Publishing
    async fn request(
        &self,
        subject: &str,
        data: Vec<u8>,
        headers: HashMap<String, Vec<String>>,
        timeout: Duration,
    ) -> Result<RequestResponse>;
    async fn publish(
        &self,
        subject: &str,
        data: Vec<u8>,
        headers: HashMap<String, Vec<String>>,
    ) -> Result<()>;

    // Advisories & Live Subscriptions
    async fn subscribe_advisories(&self, tx: mpsc::Sender<Advisory>) -> Result<()>;
    fn unsubscribe_advisories(&self);

    async fn subscribe(
        &self,
        subject: &str,
        tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>>;
    async fn subscribe_jetstream(
        &self,
        subject: &str,
        policy: DeliverPolicy,
        tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>>;
    async fn subscribe_jetstream_stream(
        &self,
        stream_name: &str,
        policy: DeliverPolicy,
        tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>>;
}

/// Checks if a NATS concrete subject matches a NATS subject pattern (supporting `*` and `>`).
pub fn subject_matches(pattern: &str, subject: &str) -> bool {
    if pattern.is_empty() || pattern == ">" {
        return true;
    }
    let pat_parts: Vec<&str> = pattern.split('.').collect();
    let sub_parts: Vec<&str> = subject.split('.').collect();

    for (i, &p) in pat_parts.iter().enumerate() {
        if p == ">" {
            return i < sub_parts.len();
        }
        if i >= sub_parts.len() {
            return false;
        }
        if p != "*" && p != sub_parts[i] {
            return false;
        }
    }
    pat_parts.len() == sub_parts.len()
}
