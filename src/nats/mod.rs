//! NATS & JetStream client layer, provider trait, and mock data provider.

pub mod client;
pub mod mock;
pub mod provider;

pub use client::{RealClient, parse_advisory};
pub use mock::{MockProvider, long_kv_test_value};
pub use provider::{
    AccountInfo, AccountLimits, AckPolicy, Advisory, ApiStats, ClusterInfo, ConnectionStats,
    ConsumerConfig, ConsumerInfo, DeliverPolicy, DiscardPolicy, KVEntry, KVOperation, KVWatchEvent,
    KVWatcher, KeyValueConfig, KeyValueStoreStatus, LiveMessage, NatsError, ObjectInfo,
    ObjectStoreConfig, ObjectStoreStatus, PeerInfo, Provider, RawMessage, ReplayPolicy,
    RequestResponse, Result, RetentionPolicy, SequencePair, ServerInfo, StorageType, StreamConfig,
    StreamInfo, StreamSourceInfo, StreamState, Subscription, subject_matches,
};
