//! Live NATS & JetStream client implementing [`Provider`] via `async-nats`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use async_nats::jetstream::consumer::{
    AckPolicy as JsAckPolicy, DeliverPolicy as JsDeliverPolicy, ReplayPolicy as JsReplayPolicy,
    pull,
};
use async_nats::jetstream::kv::{Config as JsKvConfig, Operation as JsKvOp};
use async_nats::jetstream::object_store::Config as JsObjConfig;
use async_nats::jetstream::stream::{
    Config as JsStreamConfig, DiscardPolicy as JsDiscardPolicy,
    RetentionPolicy as JsRetentionPolicy, StorageType as JsStorageType,
};
use async_nats::jetstream::{self, Context as JetStream};
use async_nats::{ConnectOptions, HeaderMap, HeaderName, HeaderValue};
use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use futures::{StreamExt, TryStreamExt};
use serde::Deserialize;
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use tokio::task::JoinHandle;

use crate::config::ConnectionConfig;
use crate::nats::provider::{
    AccountInfo, AccountLimits, AckPolicy, Advisory, ApiStats, ClusterInfo, ConnectionStats,
    ConsumerConfig, ConsumerInfo, DeliverPolicy, DiscardPolicy, KVEntry, KVOperation, KVWatchEvent,
    KVWatcher, KeyValueConfig, KeyValueStoreStatus, LiveMessage, NatsError, ObjectInfo,
    ObjectStoreConfig, ObjectStoreStatus, PeerInfo, Provider, RawMessage, ReplayPolicy,
    RequestResponse, Result, RetentionPolicy, SequencePair, ServerInfo, StorageType, StreamConfig,
    StreamInfo, StreamSourceInfo, StreamState, Subscription,
};

struct InnerConn {
    client: async_nats::Client,
    js: JetStream,
    url: String,
    domain: String,
    tls: bool,
}

/// Live NATS JetStream client backed by `async-nats`.
pub struct RealClient {
    conn: RwLock<Arc<InnerConn>>,
    adv_task: AsyncMutex<Option<JoinHandle<()>>>,
    js_probe: AsyncMutex<Option<bool>>,
}

impl RealClient {
    /// Connects to a NATS server and initializes a JetStream context from `cfg`.
    pub async fn connect(cfg: &ConnectionConfig) -> Result<Arc<Self>> {
        let inner = Self::dial(cfg).await?;
        Ok(Arc::new(Self {
            conn: RwLock::new(Arc::new(inner)),
            adv_task: AsyncMutex::new(None),
            js_probe: AsyncMutex::new(None),
        }))
    }

    async fn dial(cfg: &ConnectionConfig) -> Result<InnerConn> {
        let expanded = cfg.expand_env();
        let mut opts = ConnectOptions::new()
            .name("gnat-tui")
            .retry_on_initial_connect();

        if !expanded.credentials.is_empty() {
            opts = opts
                .credentials_file(PathBuf::from(&expanded.credentials))
                .await
                .map_err(|e| NatsError::Connection(format!("loading credentials: {e}")))?;
        }
        if !expanded.token.is_empty() {
            opts = opts.token(expanded.token.clone());
        }
        if !expanded.user.is_empty() && !expanded.password.is_empty() {
            opts = opts.user_and_password(expanded.user.clone(), expanded.password.clone());
        }
        if !expanded.nkey.is_empty() {
            let seed = std::fs::read_to_string(&expanded.nkey)
                .map_err(|e| NatsError::Connection(format!("reading nkey file: {e}")))?;
            opts = opts.nkey(seed.trim().to_string());
        }

        let mut tls_enabled = expanded.url.starts_with("tls://");
        if !expanded.tls.ca.is_empty() {
            tls_enabled = true;
            opts = opts
                .add_root_certificates(PathBuf::from(&expanded.tls.ca))
                .require_tls(true);
        }
        if !expanded.tls.cert.is_empty() && !expanded.tls.key.is_empty() {
            tls_enabled = true;
            opts = opts
                .add_client_certificate(
                    PathBuf::from(&expanded.tls.cert),
                    PathBuf::from(&expanded.tls.key),
                )
                .require_tls(true);
        }

        let url = if expanded.url.is_empty() {
            "nats://localhost:4222".to_string()
        } else {
            expanded.url.clone()
        };

        let client = opts
            .connect(&url)
            .await
            .map_err(|e| NatsError::Connection(format!("connecting to NATS ({url}): {e}")))?;

        let js = if expanded.domain.is_empty() {
            jetstream::new(client.clone())
        } else {
            jetstream::with_domain(client.clone(), expanded.domain.clone())
        };

        Ok(InnerConn {
            client,
            js,
            url,
            domain: expanded.domain,
            tls: tls_enabled,
        })
    }

    fn current_conn(&self) -> Result<Arc<InnerConn>> {
        self.conn
            .read()
            .map(|g| Arc::clone(&g))
            .map_err(|_| NatsError::Connection("connection lock poisoned".to_string()))
    }
}

struct TaskSubscription {
    active: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

impl Subscription for TaskSubscription {
    fn unsubscribe(&self) {
        self.active.store(false, Ordering::SeqCst);
        self.handle.abort();
    }
}

struct TaskKVWatcher {
    active: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

impl KVWatcher for TaskKVWatcher {
    fn stop(&self) {
        self.active.store(false, Ordering::SeqCst);
        self.handle.abort();
    }
}

#[async_trait]
impl Provider for RealClient {
    fn close(&self) {}

    fn is_connected(&self) -> bool {
        self.current_conn()
            .is_ok_and(|c| c.client.connection_state() == async_nats::connection::State::Connected)
    }

    fn connection_stats(&self) -> ConnectionStats {
        let Ok(c) = self.current_conn() else {
            return ConnectionStats::default();
        };
        let s = c.client.statistics();
        ConnectionStats {
            in_msgs: s.in_messages.load(Ordering::Relaxed),
            out_msgs: s.out_messages.load(Ordering::Relaxed),
            in_bytes: s.in_bytes.load(Ordering::Relaxed),
            out_bytes: s.out_bytes.load(Ordering::Relaxed),
            reconnects: s.connects.load(Ordering::Relaxed).saturating_sub(1),
        }
    }

    fn server_info(&self) -> ServerInfo {
        let Ok(c) = self.current_conn() else {
            return ServerInfo::default();
        };
        let info = c.client.server_info();
        let stats = c.client.statistics();
        ServerInfo {
            name: info.server_name,
            id: info.server_id,
            version: info.version,
            cluster: String::new(),
            host: format!("{}:{}", info.host, info.port),
            rtt: Duration::from_millis(1),
            tls: c.tls || info.tls_required,
            max_payload: info.max_payload as i64,
            client_id: info.client_id,
            servers: info.connect_urls,
            domain: c.domain.clone(),
            reconnects: stats.connects.load(Ordering::Relaxed).saturating_sub(1),
        }
    }

    async fn rtt(&self) -> Result<Duration> {
        let c = self.current_conn()?;
        let start = Instant::now();
        c.client
            .flush()
            .await
            .map_err(|e| NatsError::Connection(e.to_string()))?;
        Ok(start.elapsed())
    }

    fn server_url(&self) -> String {
        self.current_conn()
            .map(|c| c.url.clone())
            .unwrap_or_else(|_| "nats://localhost:4222".to_string())
    }

    async fn reconnect(&self, cfg: &ConnectionConfig) -> Result<()> {
        let new_inner = Self::dial(cfg).await?;
        if let Ok(mut guard) = self.conn.write() {
            *guard = Arc::new(new_inner);
        }
        let mut probe = self.js_probe.lock().await;
        *probe = None;
        Ok(())
    }

    async fn jetstream_enabled(&self) -> bool {
        let mut guard = self.js_probe.lock().await;
        if let Some(cached) = *guard {
            return cached;
        }
        let Ok(c) = self.current_conn() else {
            return false;
        };
        let enabled = tokio::time::timeout(Duration::from_secs(5), c.js.query_account())
            .await
            .is_ok_and(|r| r.is_ok());
        *guard = Some(enabled);
        enabled
    }

    async fn account_info(&self) -> Result<AccountInfo> {
        let c = self.current_conn()?;
        let acct =
            c.js.query_account()
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(AccountInfo {
            memory: acct.memory,
            store: acct.storage,
            streams: acct.streams as usize,
            consumers: acct.consumers as usize,
            domain: acct.domain.unwrap_or_default(),
            api: ApiStats {
                total: acct.requests.total,
                errors: acct.requests.errors,
            },
            limits: AccountLimits {
                max_memory: acct.limits.max_memory.unwrap_or(-1),
                max_store: acct.limits.max_storage.unwrap_or(-1),
                max_streams: acct.limits.max_streams.unwrap_or(-1) as i32,
                max_consumers: acct.limits.max_consumers.unwrap_or(-1) as i32,
            },
        })
    }

    async fn list_streams(&self) -> Result<Vec<StreamInfo>> {
        let c = self.current_conn()?;
        let mut lister = c.js.streams();
        let mut out = Vec::new();
        while let Some(info) = lister
            .try_next()
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?
        {
            out.push(convert_stream_info(info));
        }
        out.sort_by(|a, b| a.config.name.cmp(&b.config.name));
        Ok(out)
    }

    async fn get_stream_info(&self, name: &str) -> Result<StreamInfo> {
        let c = self.current_conn()?;
        let mut stream =
            c.js.get_stream(name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let info = stream
            .info()
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(convert_stream_info(info.clone()))
    }

    async fn create_stream(&self, cfg: StreamConfig) -> Result<StreamInfo> {
        let c = self.current_conn()?;
        let js_cfg = to_js_stream_config(&cfg);
        let mut stream =
            c.js.create_stream(js_cfg)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let info = stream
            .info()
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(convert_stream_info(info.clone()))
    }

    async fn update_stream(&self, cfg: StreamConfig) -> Result<StreamInfo> {
        let c = self.current_conn()?;
        let js_cfg = to_js_stream_config(&cfg);
        let info =
            c.js.update_stream(js_cfg)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(convert_stream_info(info))
    }

    async fn delete_stream(&self, name: &str) -> Result<()> {
        let c = self.current_conn()?;
        c.js.delete_stream(name)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(())
    }

    async fn stream_name_by_subject(&self, subject: &str) -> Result<String> {
        let c = self.current_conn()?;
        c.js.stream_by_subject(subject)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))
    }

    async fn stream_subjects(&self, stream_name: &str) -> Result<HashMap<String, u64>> {
        let c = self.current_conn()?;
        let api_subject = format!("$JS.API.STREAM.INFO.{stream_name}");
        let mut all = HashMap::new();
        let mut offset = 0_usize;

        #[derive(Default, Deserialize)]
        struct JsSubjectsState {
            #[serde(default)]
            subjects: HashMap<String, u64>,
        }
        #[derive(Deserialize)]
        struct JsError {
            description: String,
        }
        #[derive(Deserialize)]
        struct JsStreamInfoResp {
            #[serde(default)]
            total: usize,
            #[serde(default)]
            state: JsSubjectsState,
            error: Option<JsError>,
        }

        loop {
            let req = format!(r#"{{"subjects_filter":">","offset":{offset}}}"#);
            let msg = match c
                .client
                .request(api_subject.clone(), Bytes::from(req))
                .await
            {
                Ok(m) => m,
                Err(e) => {
                    if !all.is_empty() {
                        return Ok(all);
                    }
                    return Err(NatsError::JetStream(e.to_string()));
                }
            };

            let resp: JsStreamInfoResp = match serde_json::from_slice(&msg.payload) {
                Ok(r) => r,
                Err(e) => {
                    if !all.is_empty() {
                        return Ok(all);
                    }
                    return Err(NatsError::JetStream(e.to_string()));
                }
            };

            if let Some(err) = resp.error {
                return Err(NatsError::JetStream(format!(
                    "stream {stream_name} subjects: {}",
                    err.description
                )));
            }

            let page_len = resp.state.subjects.len();
            for (subj, count) in resp.state.subjects {
                all.insert(subj, count);
            }
            if page_len == 0 || all.len() >= resp.total {
                break;
            }
            offset = all.len();
        }

        Ok(all)
    }

    async fn purge_stream(&self, name: &str) -> Result<()> {
        let c = self.current_conn()?;
        let stream =
            c.js.get_stream(name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        stream
            .purge()
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(())
    }

    async fn purge_stream_subject(&self, name: &str, subject: &str) -> Result<()> {
        let c = self.current_conn()?;
        let stream =
            c.js.get_stream(name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        stream
            .purge()
            .filter(subject)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(())
    }

    async fn get_message(&self, stream_name: &str, seq: u64) -> Result<RawMessage> {
        let c = self.current_conn()?;
        let stream =
            c.js.get_stream(stream_name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let raw = stream
            .get_raw_message(seq)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(convert_raw_stream_msg(raw))
    }

    async fn get_last_message_for_subject(
        &self,
        stream_name: &str,
        subject: &str,
    ) -> Result<RawMessage> {
        let c = self.current_conn()?;
        let stream =
            c.js.get_stream(stream_name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let raw = stream
            .get_last_raw_message_by_subject(subject)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(convert_raw_stream_msg(raw))
    }

    async fn get_recent_messages_for_subject(
        &self,
        stream_name: &str,
        subject: &str,
        max_bytes: usize,
        max_msgs: usize,
    ) -> Result<Vec<RawMessage>> {
        let c = self.current_conn()?;
        let stream =
            c.js.get_stream(stream_name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;

        let cons = match stream
            .create_consumer(pull::Config {
                filter_subject: subject.to_string(),
                deliver_policy: JsDeliverPolicy::LastPerSubject,
                ack_policy: JsAckPolicy::None,
                inactive_threshold: Duration::from_secs(30),
                ..pull::Config::default()
            })
            .await
        {
            Ok(cons) => cons,
            Err(_) => stream
                .create_consumer(pull::Config {
                    filter_subject: subject.to_string(),
                    deliver_policy: JsDeliverPolicy::All,
                    ack_policy: JsAckPolicy::None,
                    inactive_threshold: Duration::from_secs(30),
                    ..pull::Config::default()
                })
                .await
                .map_err(|e| NatsError::JetStream(format!("creating consumer: {e}")))?,
        };

        let cons_name = cons.cached_info().name.clone();
        let mut batch = cons
            .fetch()
            .max_bytes(max_bytes)
            .max_messages(if max_msgs > 0 { max_msgs } else { 50 })
            .expires(Duration::from_secs(2))
            .messages()
            .await
            .map_err(|e| NatsError::JetStream(format!("fetching messages: {e}")))?;

        let mut msgs = Vec::new();
        while let Some(Ok(msg)) = batch.next().await {
            let mut headers = HashMap::new();
            if let Some(ref hmap) = msg.headers {
                for (k, vals) in hmap.iter() {
                    headers.insert(
                        k.to_string(),
                        vals.iter().map(ToString::to_string).collect(),
                    );
                }
            }
            let (seq, ts) = if let Ok(info) = msg.info() {
                (info.stream_sequence, system_time_to_utc(info.published))
            } else {
                (0, Utc::now())
            };
            msgs.push(RawMessage {
                subject: msg.subject.to_string(),
                sequence: seq,
                data: msg.payload.to_vec(),
                headers,
                time: ts,
            });
            if max_msgs > 0 && msgs.len() >= max_msgs {
                break;
            }
        }

        let _ = stream.delete_consumer(&cons_name).await;
        Ok(msgs)
    }

    async fn delete_message(&self, stream_name: &str, seq: u64) -> Result<()> {
        let c = self.current_conn()?;
        let stream =
            c.js.get_stream(stream_name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        stream
            .delete_message(seq)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(())
    }

    async fn list_consumers(&self, stream_name: &str) -> Result<Vec<ConsumerInfo>> {
        let c = self.current_conn()?;
        let stream =
            c.js.get_stream(stream_name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let mut lister = stream.consumers();
        let mut out = Vec::new();
        while let Some(info) = lister
            .try_next()
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?
        {
            out.push(convert_consumer_info(info));
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    async fn get_consumer_info(
        &self,
        stream_name: &str,
        consumer_name: &str,
    ) -> Result<ConsumerInfo> {
        let c = self.current_conn()?;
        let stream =
            c.js.get_stream(stream_name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let mut consumer: async_nats::jetstream::consumer::Consumer<pull::Config> = stream
            .get_consumer(consumer_name)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let info = consumer
            .info()
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(convert_consumer_info(info.clone()))
    }

    async fn create_consumer(
        &self,
        stream_name: &str,
        cfg: ConsumerConfig,
    ) -> Result<ConsumerInfo> {
        let c = self.current_conn()?;
        let stream =
            c.js.get_stream(stream_name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let js_cfg = to_js_consumer_config(&cfg);
        let mut cons = stream
            .create_consumer(js_cfg)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let info = cons
            .info()
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(convert_consumer_info(info.clone()))
    }

    async fn update_consumer(
        &self,
        stream_name: &str,
        cfg: ConsumerConfig,
    ) -> Result<ConsumerInfo> {
        let c = self.current_conn()?;
        let stream =
            c.js.get_stream(stream_name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let js_cfg = to_js_consumer_config(&cfg);
        let mut cons = stream
            .create_consumer(js_cfg)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let info = cons
            .info()
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(convert_consumer_info(info.clone()))
    }

    async fn delete_consumer(&self, stream_name: &str, consumer_name: &str) -> Result<()> {
        let c = self.current_conn()?;
        let stream =
            c.js.get_stream(stream_name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        stream
            .delete_consumer(consumer_name)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(())
    }

    async fn list_kv_stores(&self) -> Result<Vec<KeyValueStoreStatus>> {
        let streams = self.list_streams().await?;
        let mut stores = Vec::new();
        for s in streams {
            if let Some(bucket) = s.config.name.strip_prefix("KV_") {
                let keys = self.list_kv_keys(bucket).await.unwrap_or_default();
                stores.push(KeyValueStoreStatus {
                    bucket: bucket.to_string(),
                    description: s.config.description,
                    key_count: keys.len() as u64,
                    bytes: s.state.bytes,
                    history: s.config.max_msgs_per_subject.clamp(1, 64) as u8,
                    ttl: s.config.max_age,
                    compressed: false,
                    replicas: s.config.replicas,
                });
            }
        }
        Ok(stores)
    }

    async fn list_kv_keys(&self, bucket: &str) -> Result<Vec<String>> {
        let c = self.current_conn()?;
        let store =
            c.js.get_key_value(bucket)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let mut keys_stream = store
            .keys()
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let mut keys = Vec::new();
        while let Some(Ok(k)) = keys_stream.next().await {
            keys.push(k);
        }
        Ok(keys)
    }

    async fn get_kv_entry(&self, bucket: &str, key: &str) -> Result<KVEntry> {
        let c = self.current_conn()?;
        let store =
            c.js.get_key_value(bucket)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let entry = store
            .entry(key)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?
            .ok_or_else(|| NatsError::NotFound(format!("key {key:?} not found")))?;
        Ok(convert_kv_entry(entry))
    }

    async fn get_kv_revision(&self, bucket: &str, key: &str, revision: u64) -> Result<KVEntry> {
        let c = self.current_conn()?;
        let store =
            c.js.get_key_value(bucket)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let entry = store
            .entry_for_revision(key, revision)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?
            .ok_or_else(|| NatsError::NotFound(format!("key {key:?} rev {revision} not found")))?;
        Ok(convert_kv_entry(entry))
    }

    async fn get_kv_history(&self, bucket: &str, key: &str) -> Result<Vec<KVEntry>> {
        let c = self.current_conn()?;
        let store =
            c.js.get_key_value(bucket)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let mut hist = store
            .history(key)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let mut entries = Vec::new();
        while let Some(Ok(e)) = hist.next().await {
            entries.push(convert_kv_entry(e));
        }
        Ok(entries)
    }

    async fn put_kv(&self, bucket: &str, key: &str, value: Vec<u8>) -> Result<u64> {
        let c = self.current_conn()?;
        let store =
            c.js.get_key_value(bucket)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        store
            .put(key, Bytes::from(value))
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))
    }

    async fn delete_kv_key(&self, bucket: &str, key: &str) -> Result<()> {
        let c = self.current_conn()?;
        let store =
            c.js.get_key_value(bucket)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        store
            .delete(key)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))
    }

    async fn create_kv(&self, cfg: KeyValueConfig) -> Result<KeyValueStoreStatus> {
        let c = self.current_conn()?;
        let _store =
            c.js.create_key_value(JsKvConfig {
                bucket: cfg.bucket.clone(),
                description: cfg.description.clone(),
                history: i64::from(cfg.history.max(1)),
                max_age: cfg.ttl,
                max_value_size: cfg.max_value_size,
                max_bytes: cfg.max_bytes,
                num_replicas: cfg.replicas.max(1),
                ..JsKvConfig::default()
            })
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(KeyValueStoreStatus {
            bucket: cfg.bucket,
            description: cfg.description,
            key_count: 0,
            bytes: 0,
            history: cfg.history.max(1),
            ttl: cfg.ttl,
            compressed: cfg.compressed,
            replicas: cfg.replicas.max(1),
        })
    }

    async fn delete_kv(&self, bucket: &str) -> Result<()> {
        let c = self.current_conn()?;
        c.js.delete_key_value(bucket)
            .await
            .map(|_| ())
            .map_err(|e| NatsError::JetStream(e.to_string()))
    }

    async fn watch_kv(
        &self,
        bucket: &str,
        tx: mpsc::Sender<KVWatchEvent>,
    ) -> Result<Box<dyn KVWatcher>> {
        let c = self.current_conn()?;
        let store =
            c.js.get_key_value(bucket)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let mut watcher = store
            .watch_all()
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let active = Arc::new(AtomicBool::new(true));
        let active_clone = Arc::clone(&active);

        let handle = tokio::spawn(async move {
            while active_clone.load(Ordering::SeqCst) {
                let Some(Ok(entry)) = watcher.next().await else {
                    break;
                };
                let op = match entry.operation {
                    JsKvOp::Put => "PUT",
                    JsKvOp::Delete => "DELETE",
                    JsKvOp::Purge => "PURGE",
                };
                let evt = KVWatchEvent {
                    key: entry.key,
                    operation: op.to_string(),
                    value_size: entry.value.len(),
                    revision: entry.revision,
                    timestamp: system_time_to_utc(entry.created),
                };
                if tx.send(evt).await.is_err() {
                    break;
                }
            }
        });

        Ok(Box::new(TaskKVWatcher { active, handle }))
    }

    async fn list_object_stores(&self) -> Result<Vec<ObjectStoreStatus>> {
        let streams = self.list_streams().await?;
        let mut stores = Vec::new();
        for s in streams {
            if let Some(bucket) = s.config.name.strip_prefix("OBJ_") {
                stores.push(ObjectStoreStatus {
                    bucket: bucket.to_string(),
                    description: s.config.description,
                    size: s.state.bytes,
                    replicas: s.config.replicas,
                    sealed: s.config.sealed,
                });
            }
        }
        Ok(stores)
    }

    async fn create_object_store(&self, cfg: ObjectStoreConfig) -> Result<ObjectStoreStatus> {
        let c = self.current_conn()?;
        let _store =
            c.js.create_object_store(JsObjConfig {
                bucket: cfg.bucket.clone(),
                description: Some(cfg.description.clone()),
                max_bytes: cfg.max_bytes,
                num_replicas: cfg.replicas.max(1),
                ..JsObjConfig::default()
            })
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(ObjectStoreStatus {
            bucket: cfg.bucket,
            description: cfg.description,
            size: 0,
            replicas: cfg.replicas.max(1),
            sealed: false,
        })
    }

    async fn delete_object_store(&self, bucket: &str) -> Result<()> {
        let c = self.current_conn()?;
        c.js.delete_object_store(bucket)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))
    }

    async fn list_objects(&self, bucket: &str) -> Result<Vec<ObjectInfo>> {
        let c = self.current_conn()?;
        let store =
            c.js.get_object_store(bucket)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let mut list = store
            .list()
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let mut out = Vec::new();
        while let Some(Ok(info)) = list.next().await {
            out.push(ObjectInfo {
                bucket: info.bucket,
                name: info.name,
                description: info.description.unwrap_or_default(),
                size: info.size as u64,
                chunks: info.chunks as u32,
                digest: info.digest.unwrap_or_default(),
                nuid: info.nuid,
                mod_time: info.modified.map_or_else(Utc::now, system_time_to_utc),
                deleted: info.deleted,
            });
        }
        Ok(out)
    }

    async fn delete_object(&self, bucket: &str, name: &str) -> Result<()> {
        let c = self.current_conn()?;
        let store =
            c.js.get_object_store(bucket)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        store
            .delete(name)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))
    }

    async fn put_object(&self, bucket: &str, name: &str, data: Vec<u8>) -> Result<ObjectInfo> {
        let c = self.current_conn()?;
        let store =
            c.js.get_object_store(bucket)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let mut cursor = std::io::Cursor::new(data);
        let info = store
            .put(name, &mut cursor)
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        Ok(ObjectInfo {
            bucket: info.bucket,
            name: info.name,
            description: info.description.unwrap_or_default(),
            size: info.size as u64,
            chunks: info.chunks as u32,
            digest: info.digest.unwrap_or_default(),
            nuid: info.nuid,
            mod_time: info.modified.map_or_else(Utc::now, system_time_to_utc),
            deleted: info.deleted,
        })
    }

    async fn request(
        &self,
        subject: &str,
        data: Vec<u8>,
        headers: HashMap<String, Vec<String>>,
        timeout: Duration,
    ) -> Result<RequestResponse> {
        let c = self.current_conn()?;
        let hmap = to_header_map(&headers);
        let fut = c
            .client
            .request_with_headers(subject.to_string(), hmap, Bytes::from(data));
        let resp = tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| NatsError::Timeout(format!("request timed out after {timeout:?}")))?
            .map_err(|e| NatsError::Connection(e.to_string()))?;
        Ok(RequestResponse {
            subject: resp.subject.to_string(),
            data: resp.payload.to_vec(),
            headers: from_header_map(resp.headers.as_ref()),
        })
    }

    async fn publish(
        &self,
        subject: &str,
        data: Vec<u8>,
        headers: HashMap<String, Vec<String>>,
    ) -> Result<()> {
        let c = self.current_conn()?;
        if headers.is_empty() {
            c.client
                .publish(subject.to_string(), Bytes::from(data))
                .await
                .map_err(|e| NatsError::Connection(e.to_string()))
        } else {
            let hmap = to_header_map(&headers);
            c.client
                .publish_with_headers(subject.to_string(), hmap, Bytes::from(data))
                .await
                .map_err(|e| NatsError::Connection(e.to_string()))
        }
    }

    async fn subscribe_advisories(&self, tx: mpsc::Sender<Advisory>) -> Result<()> {
        let c = self.current_conn()?;
        let mut sub = c
            .client
            .subscribe("$JS.EVENT.ADVISORY.>")
            .await
            .map_err(|e| NatsError::Connection(e.to_string()))?;
        let mut guard = self.adv_task.lock().await;
        if let Some(old) = guard.take() {
            old.abort();
        }
        let handle = tokio::spawn(async move {
            while let Some(msg) = sub.next().await {
                let adv = parse_advisory(&msg.subject, &msg.payload);
                if tx.send(adv).await.is_err() {
                    break;
                }
            }
        });
        *guard = Some(handle);
        Ok(())
    }

    fn unsubscribe_advisories(&self) {
        if let Ok(mut guard) = self.adv_task.try_lock()
            && let Some(old) = guard.take()
        {
            old.abort();
        }
    }

    async fn subscribe(
        &self,
        subject: &str,
        tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>> {
        let c = self.current_conn()?;
        let mut sub = c
            .client
            .subscribe(subject.to_string())
            .await
            .map_err(|e| NatsError::Connection(e.to_string()))?;
        let active = Arc::new(AtomicBool::new(true));
        let active_clone = Arc::clone(&active);
        let handle = tokio::spawn(async move {
            while active_clone.load(Ordering::SeqCst) {
                let Some(msg) = sub.next().await else {
                    break;
                };
                let live = LiveMessage {
                    subject: msg.subject.to_string(),
                    data: msg.payload.to_vec(),
                    headers: from_header_map(msg.headers.as_ref()),
                    timestamp: Utc::now(),
                    sequence: 0,
                    stream: String::new(),
                };
                if tx.send(live).await.is_err() {
                    break;
                }
            }
        });
        Ok(Box::new(TaskSubscription { active, handle }))
    }

    async fn subscribe_jetstream(
        &self,
        subject: &str,
        policy: DeliverPolicy,
        tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>> {
        let stream_name = self.stream_name_by_subject(subject).await?;
        self.subscribe_js_ephemeral(&stream_name, subject, policy, tx)
            .await
    }

    async fn subscribe_jetstream_stream(
        &self,
        stream_name: &str,
        policy: DeliverPolicy,
        tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>> {
        self.subscribe_js_ephemeral(stream_name, "", policy, tx)
            .await
    }
}

impl RealClient {
    async fn subscribe_js_ephemeral(
        &self,
        stream_name: &str,
        filter_subject: &str,
        policy: DeliverPolicy,
        tx: mpsc::Sender<LiveMessage>,
    ) -> Result<Box<dyn Subscription>> {
        let c = self.current_conn()?;
        let stream =
            c.js.get_stream(stream_name)
                .await
                .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let js_policy = match policy {
            DeliverPolicy::All | DeliverPolicy::ByStartSequence | DeliverPolicy::ByStartTime => {
                JsDeliverPolicy::All
            }
            DeliverPolicy::Last => JsDeliverPolicy::Last,
            DeliverPolicy::New => JsDeliverPolicy::New,
            DeliverPolicy::LastPerSubject => JsDeliverPolicy::LastPerSubject,
        };
        let consumer = stream
            .create_consumer(pull::Config {
                filter_subject: filter_subject.to_string(),
                deliver_policy: js_policy,
                ack_policy: JsAckPolicy::None,
                inactive_threshold: Duration::from_secs(300),
                ..pull::Config::default()
            })
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let mut messages = consumer
            .messages()
            .await
            .map_err(|e| NatsError::JetStream(e.to_string()))?;
        let active = Arc::new(AtomicBool::new(true));
        let active_clone = Arc::clone(&active);
        let s_name = stream_name.to_string();

        let handle = tokio::spawn(async move {
            while active_clone.load(Ordering::SeqCst) {
                let Some(Ok(msg)) = messages.next().await else {
                    break;
                };
                let (seq, ts) = if let Ok(info) = msg.info() {
                    (info.stream_sequence, system_time_to_utc(info.published))
                } else {
                    (0, Utc::now())
                };
                let live = LiveMessage {
                    subject: msg.subject.to_string(),
                    data: msg.payload.to_vec(),
                    headers: from_header_map(msg.headers.as_ref()),
                    timestamp: ts,
                    sequence: seq,
                    stream: s_name.clone(),
                };
                if tx.send(live).await.is_err() {
                    break;
                }
            }
        });

        Ok(Box::new(TaskSubscription { active, handle }))
    }
}

fn system_time_to_utc(t: time::OffsetDateTime) -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(t.unix_timestamp(), t.nanosecond()).unwrap_or_else(Utc::now)
}

fn convert_stream_info(info: async_nats::jetstream::stream::Info) -> StreamInfo {
    let cfg = info.config;
    let st = info.state;
    StreamInfo {
        config: StreamConfig {
            name: cfg.name,
            description: cfg.description.unwrap_or_default(),
            subjects: cfg.subjects,
            retention: match cfg.retention {
                JsRetentionPolicy::Limits => RetentionPolicy::Limits,
                JsRetentionPolicy::Interest => RetentionPolicy::Interest,
                JsRetentionPolicy::WorkQueue => RetentionPolicy::WorkQueue,
            },
            storage: match cfg.storage {
                JsStorageType::File => StorageType::File,
                JsStorageType::Memory => StorageType::Memory,
            },
            replicas: cfg.num_replicas,
            discard: match cfg.discard {
                JsDiscardPolicy::Old => DiscardPolicy::Old,
                JsDiscardPolicy::New => DiscardPolicy::New,
            },
            max_msgs: cfg.max_messages,
            max_bytes: cfg.max_bytes,
            max_age: cfg.max_age,
            max_msg_size: cfg.max_message_size,
            max_consumers: cfg.max_consumers,
            max_msgs_per_subject: cfg.max_messages_per_subject,
            duplicates: cfg.duplicate_window,
            sealed: cfg.sealed,
            deny_delete: cfg.deny_delete,
            deny_purge: cfg.deny_purge,
            allow_rollup: cfg.allow_rollup,
            allow_direct: cfg.allow_direct,
            no_ack: cfg.no_ack,
        },
        created: system_time_to_utc(info.created),
        state: StreamState {
            msgs: st.messages,
            bytes: st.bytes,
            first_seq: st.first_sequence,
            first_time: Some(system_time_to_utc(st.first_timestamp)),
            last_seq: st.last_sequence,
            last_time: Some(system_time_to_utc(st.last_timestamp)),
            consumers: st.consumer_count,
            num_deleted: st.deleted_count.unwrap_or(0) as usize,
            num_subjects: st.subjects_count as usize,
        },
        cluster: info.cluster.map(|cl| ClusterInfo {
            name: cl.name.unwrap_or_default(),
            leader: cl.leader.unwrap_or_default(),
            replicas: cl
                .replicas
                .into_iter()
                .map(|r| PeerInfo {
                    name: r.name,
                    current: r.current,
                    offline: r.offline,
                    active: r.active,
                    lag: r.lag.unwrap_or(0),
                })
                .collect(),
        }),
        mirror: info.mirror.map(|m| StreamSourceInfo {
            name: m.name,
            lag: m.lag,
        }),
        sources: info
            .sources
            .into_iter()
            .map(|s| StreamSourceInfo {
                name: s.name,
                lag: s.lag,
            })
            .collect(),
    }
}

fn to_js_stream_config(cfg: &StreamConfig) -> JsStreamConfig {
    JsStreamConfig {
        name: cfg.name.clone(),
        description: if cfg.description.is_empty() {
            None
        } else {
            Some(cfg.description.clone())
        },
        subjects: cfg.subjects.clone(),
        retention: match cfg.retention {
            RetentionPolicy::Limits => JsRetentionPolicy::Limits,
            RetentionPolicy::Interest => JsRetentionPolicy::Interest,
            RetentionPolicy::WorkQueue => JsRetentionPolicy::WorkQueue,
        },
        storage: match cfg.storage {
            StorageType::File => JsStorageType::File,
            StorageType::Memory => JsStorageType::Memory,
        },
        num_replicas: cfg.replicas.max(1),
        discard: match cfg.discard {
            DiscardPolicy::Old => JsDiscardPolicy::Old,
            DiscardPolicy::New => JsDiscardPolicy::New,
        },
        max_messages: cfg.max_msgs,
        max_bytes: cfg.max_bytes,
        max_age: cfg.max_age,
        max_message_size: cfg.max_msg_size,
        max_consumers: cfg.max_consumers,
        max_messages_per_subject: cfg.max_msgs_per_subject,
        duplicate_window: cfg.duplicates,
        sealed: cfg.sealed,
        deny_delete: cfg.deny_delete,
        deny_purge: cfg.deny_purge,
        allow_rollup: cfg.allow_rollup,
        allow_direct: cfg.allow_direct,
        no_ack: cfg.no_ack,
        ..JsStreamConfig::default()
    }
}

fn convert_consumer_info(info: async_nats::jetstream::consumer::Info) -> ConsumerInfo {
    let cfg = info.config;
    ConsumerInfo {
        stream_name: info.stream_name,
        name: info.name,
        created: system_time_to_utc(info.created),
        config: ConsumerConfig {
            name: cfg.name.unwrap_or_default(),
            durable: cfg.durable_name.unwrap_or_default(),
            description: cfg.description.unwrap_or_default(),
            deliver_policy: match cfg.deliver_policy {
                JsDeliverPolicy::All => DeliverPolicy::All,
                JsDeliverPolicy::Last => DeliverPolicy::Last,
                JsDeliverPolicy::New => DeliverPolicy::New,
                JsDeliverPolicy::ByStartSequence { .. } => DeliverPolicy::ByStartSequence,
                JsDeliverPolicy::ByStartTime { .. } => DeliverPolicy::ByStartTime,
                JsDeliverPolicy::LastPerSubject => DeliverPolicy::LastPerSubject,
            },
            ack_policy: match cfg.ack_policy {
                JsAckPolicy::Explicit => AckPolicy::Explicit,
                JsAckPolicy::None => AckPolicy::None,
                JsAckPolicy::All => AckPolicy::All,
            },
            ack_wait: cfg.ack_wait,
            max_deliver: cfg.max_deliver,
            filter_subject: cfg.filter_subject,
            filter_subjects: cfg.filter_subjects,
            replay_policy: match cfg.replay_policy {
                JsReplayPolicy::Instant => ReplayPolicy::Instant,
                JsReplayPolicy::Original => ReplayPolicy::Original,
            },
            max_waiting: cfg.max_waiting as usize,
            max_ack_pending: cfg.max_ack_pending as usize,
            inactive_threshold: cfg.inactive_threshold,
            max_request_batch: cfg.max_batch as usize,
            max_request_expires: cfg.max_expires,
        },
        delivered: SequencePair {
            consumer: info.delivered.consumer_sequence,
            stream: info.delivered.stream_sequence,
        },
        ack_floor: SequencePair {
            consumer: info.ack_floor.consumer_sequence,
            stream: info.ack_floor.stream_sequence,
        },
        num_ack_pending: info.num_ack_pending,
        num_redelivered: info.num_redelivered,
        num_waiting: info.num_waiting,
        num_pending: info.num_pending,
    }
}

fn to_js_consumer_config(cfg: &ConsumerConfig) -> pull::Config {
    pull::Config {
        name: if cfg.name.is_empty() {
            None
        } else {
            Some(cfg.name.clone())
        },
        durable_name: if cfg.durable.is_empty() {
            Some(cfg.name.clone())
        } else {
            Some(cfg.durable.clone())
        },
        description: if cfg.description.is_empty() {
            None
        } else {
            Some(cfg.description.clone())
        },
        deliver_policy: match cfg.deliver_policy {
            DeliverPolicy::All | DeliverPolicy::ByStartSequence | DeliverPolicy::ByStartTime => {
                JsDeliverPolicy::All
            }
            DeliverPolicy::Last => JsDeliverPolicy::Last,
            DeliverPolicy::New => JsDeliverPolicy::New,
            DeliverPolicy::LastPerSubject => JsDeliverPolicy::LastPerSubject,
        },
        ack_policy: match cfg.ack_policy {
            AckPolicy::Explicit => JsAckPolicy::Explicit,
            AckPolicy::None => JsAckPolicy::None,
            AckPolicy::All => JsAckPolicy::All,
        },
        ack_wait: cfg.ack_wait,
        max_deliver: cfg.max_deliver,
        filter_subject: cfg.filter_subject.clone(),
        filter_subjects: cfg.filter_subjects.clone(),
        replay_policy: match cfg.replay_policy {
            ReplayPolicy::Instant => JsReplayPolicy::Instant,
            ReplayPolicy::Original => JsReplayPolicy::Original,
        },
        max_waiting: cfg.max_waiting as i64,
        max_ack_pending: cfg.max_ack_pending as i64,
        inactive_threshold: cfg.inactive_threshold,
        max_batch: cfg.max_request_batch as i64,
        max_expires: cfg.max_request_expires,
        ..pull::Config::default()
    }
}

fn convert_raw_stream_msg(msg: async_nats::jetstream::message::StreamMessage) -> RawMessage {
    let headers = from_header_map(Some(&msg.headers));
    RawMessage {
        subject: msg.subject.to_string(),
        sequence: msg.sequence,
        data: msg.payload.to_vec(),
        headers,
        time: system_time_to_utc(msg.time),
    }
}

fn convert_kv_entry(e: async_nats::jetstream::kv::Entry) -> KVEntry {
    KVEntry {
        bucket: e.bucket,
        key: e.key,
        value: e.value.to_vec(),
        revision: e.revision,
        created: system_time_to_utc(e.created),
        operation: match e.operation {
            JsKvOp::Put => KVOperation::Put,
            JsKvOp::Delete => KVOperation::Delete,
            JsKvOp::Purge => KVOperation::Purge,
        },
    }
}

fn to_header_map(headers: &HashMap<String, Vec<String>>) -> HeaderMap {
    let mut hmap = HeaderMap::new();
    for (k, vals) in headers {
        if let Ok(hname) = k.parse::<HeaderName>() {
            for v in vals {
                if let Ok(hval) = v.parse::<HeaderValue>() {
                    hmap.append(hname.clone(), hval);
                }
            }
        }
    }
    hmap
}

fn from_header_map(hmap: Option<&HeaderMap>) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    if let Some(m) = hmap {
        for (k, vals) in m.iter() {
            out.insert(
                k.to_string(),
                vals.iter().map(ToString::to_string).collect(),
            );
        }
    }
    out
}

/// Parses a `$JS.EVENT.ADVISORY.>` NATS message into an [`Advisory`].
pub fn parse_advisory(subject: &str, payload: &[u8]) -> Advisory {
    let parts: Vec<&str> = subject.split('.').collect();
    let mut adv = Advisory {
        advisory_type: subject.to_string(),
        stream: String::new(),
        consumer: String::new(),
        message: String::new(),
        timestamp: Utc::now(),
    };
    if parts.len() >= 5 {
        adv.advisory_type = parts[3..parts.len() - 1].join(".");
    }
    if parts.len() >= 6 {
        adv.stream = parts[parts.len() - 1].to_string();
    }
    if parts.len() >= 7 {
        adv.consumer = parts[parts.len() - 1].to_string();
        adv.stream = parts[parts.len() - 2].to_string();
    }
    if let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(payload)
        && let Some(serde_json::Value::String(t)) = map.get("type")
    {
        adv.advisory_type = t.clone();
    }
    adv
}
