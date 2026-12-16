//! The core message bus and retained value store (`docs/spec/03-kernel.md`, ADR 0052).
//!
//! - **Retained store:** values are persisted in `bus_retained` keyed by
//!   `(topic, scope, <publisher>/<key>)`. Caps: 1 MiB per value, 256 values and 4 MiB
//!   total per publishing plugin. A message with `key` and JSON `null` deletes the row.
//!   Values of disabled plugins are kept in the database but omitted on read; values are
//!   deleted when their plugin is uninstalled or their workspace is deleted.
//! - **Delivery:** asynchronous and at-most-once. Publishing never blocks. Every
//!   subscriber (a client subscription or a subscribed plugin) has a bounded queue of
//!   [`SUBSCRIBER_QUEUE_CAPACITY`] (256) messages; when full, the oldest item is dropped
//!   and logged. Order is preserved per publisher and topic.
//! - **Footprint:** costs nothing until subscribed or published; no background tasks are
//!   spawned unless messages are delivered.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kumikit_protocol::model::{Timestamp, WorkspaceId};
use rusqlite::params;
use serde_json::Value;
use tokio::sync::Notify;

use crate::error::{KernelError, KernelResult};
use crate::kernel::{Kernel, lock};

/// Maximum JSON payload size for one bus message or retained value (1 MiB).
pub const MAX_PAYLOAD_BYTES: usize = 1 << 20;
/// Maximum number of retained values per publishing plugin.
pub const MAX_RETAINED_VALUES_PER_PLUGIN: usize = 256;
/// Maximum total JSON bytes of retained values per publishing plugin (4 MiB).
pub const MAX_RETAINED_BYTES_PER_PLUGIN: usize = 4 << 20;
/// Maximum byte length of a message `kind`.
pub const MAX_KIND_BYTES: usize = 64;
/// Maximum byte length of a plugin-provided retained `key`.
pub const MAX_KEY_BYTES: usize = 1024;
/// Bounded queue capacity per subscriber (drop-oldest when full).
pub const SUBSCRIBER_QUEUE_CAPACITY: usize = 256;

/// Validates a bus message `kind`: `[a-z][a-z0-9._-]*`, at most 64 bytes.
pub fn is_valid_kind(kind: &str) -> bool {
    !kind.is_empty()
        && kind.len() <= MAX_KIND_BYTES
        && kind.starts_with(|c: char| c.is_ascii_lowercase())
        && kind.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

/// One message published on the bus (host-stamped `publisher` and `time`).
#[derive(Debug, Clone, PartialEq)]
pub struct BusMessage {
    /// Topic string (`plugin:<id>/<name>`, `contract:<id>/<name>`, or `kernel:<name>`).
    pub topic: String,
    /// Workspace id for workspace-scoped topics; `None` for core-scoped topics.
    pub scope: Option<WorkspaceId>,
    /// Publisher plugin id, or `"kernel"` for `kernel:` topics.
    pub publisher: String,
    /// Short event kind.
    pub kind: String,
    /// Full retained key (`<publisher>/<key>`), if the message carried a key.
    pub key: Option<String>,
    /// JSON payload text (validated JSON, ≤1 MiB).
    pub data: String,
    /// RFC 3339 UTC timestamp stamped by the host.
    pub time: Timestamp,
}

/// A retained value read from the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetainedValue {
    /// Publisher plugin id stamped by the host.
    pub publisher: String,
    /// Full retained key (`<publisher>/<key>`).
    pub key: String,
    /// Event kind.
    pub kind: String,
    /// JSON payload text.
    pub data: String,
    /// RFC 3339 UTC timestamp stamped by the host.
    pub time: Timestamp,
}

/// Hook the plugin host registers with the kernel so published bus messages (including
/// `kernel:` topics) are routed to subscribed plugins without `kumikit-kernel` depending
/// on `kumikit-plugin-host`.
pub trait BusRouter: Send + Sync + std::fmt::Debug {
    /// Whether any enabled plugin subscribes to `topic` (avoids serializing `kernel:`
    /// payloads when nobody listens).
    fn has_subscribers(&self, topic: &str) -> bool;
    /// Enqueues `message` into every matching subscribed plugin's bounded queue. Must not
    /// block.
    fn dispatch(&self, message: &BusMessage);
}

/// A bounded FIFO queue that drops the oldest item when full (never blocks publishers).
#[derive(Debug)]
pub struct BoundedQueue<T> {
    capacity: usize,
    label: String,
    inner: Mutex<QueueInner<T>>,
    notify: Notify,
}

#[derive(Debug)]
struct QueueInner<T> {
    items: VecDeque<T>,
    closed: bool,
    dropped: u64,
}

impl<T> BoundedQueue<T> {
    /// Creates an empty queue with the given `capacity` and subscriber `label` (for drop logs).
    pub fn new(capacity: usize, label: impl Into<String>) -> Arc<Self> {
        Arc::new(BoundedQueue {
            capacity: capacity.max(1),
            label: label.into(),
            inner: Mutex::new(QueueInner {
                items: VecDeque::new(),
                closed: false,
                dropped: 0,
            }),
            notify: Notify::new(),
        })
    }

    /// Pushes `item` without blocking. Returns `true` if the oldest item was dropped to
    /// make room.
    pub fn push(&self, item: T, topic: &str) -> bool {
        let mut g = lock(&self.inner);
        if g.closed {
            return false;
        }
        let dropped = if g.items.len() >= self.capacity {
            g.items.pop_front();
            g.dropped += 1;
            true
        } else {
            false
        };
        g.items.push_back(item);
        let total_dropped = g.dropped;
        drop(g);
        if dropped {
            tracing::warn!(
                subscriber = %self.label,
                topic,
                dropped = total_dropped,
                "bus subscriber queue full; dropped oldest message"
            );
        }
        self.notify.notify_one();
        dropped
    }

    /// Closes the queue; waiting receivers return `None` once remaining items are drained.
    pub fn close(&self) {
        lock(&self.inner).closed = true;
        self.notify.notify_waiters();
    }

    /// Receives the next item, waiting until one arrives or the queue closes and drains.
    pub async fn recv(&self) -> Option<T> {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut g = lock(&self.inner);
                if let Some(item) = g.items.pop_front() {
                    return Some(item);
                }
                if g.closed {
                    return None;
                }
            }
            notified.await;
        }
    }

    /// Pops an item if one is ready immediately without waiting.
    pub fn try_recv(&self) -> Option<T> {
        lock(&self.inner).items.pop_front()
    }

    /// Total number of items dropped due to overflow so far.
    pub fn dropped_count(&self) -> u64 {
        lock(&self.inner).dropped
    }
}

type SubKey = (String, String);
type SubscriberList = Vec<(u64, Arc<BoundedQueue<BusMessage>>)>;

/// In-memory client subscriptions and the plugin-host bus router.
#[derive(Debug, Default)]
pub(crate) struct State {
    next_id: AtomicU64,
    subscribers: Mutex<HashMap<SubKey, SubscriberList>>,
    router: Mutex<Option<Arc<dyn BusRouter>>>,
}

/// A live client subscription to one bus `(topic, scope)`. Removes itself on drop.
#[derive(Debug)]
pub struct BusSubscription {
    id: u64,
    key: SubKey,
    queue: Arc<BoundedQueue<BusMessage>>,
    state: Arc<crate::kernel::Inner>,
}

impl BusSubscription {
    /// Waits for the next live message on this subscription.
    pub async fn recv(&self) -> Option<BusMessage> {
        self.queue.recv().await
    }

    /// Number of messages dropped because this subscription's queue hit 256.
    pub fn dropped_count(&self) -> u64 {
        self.queue.dropped_count()
    }
}

impl Drop for BusSubscription {
    fn drop(&mut self) {
        self.queue.close();
        let mut map = lock(&self.state.bus.subscribers);
        if let Some(list) = map.get_mut(&self.key) {
            list.retain(|(id, _)| *id != self.id);
            if list.is_empty() {
                map.remove(&self.key);
            }
        }
    }
}

fn scope_str(scope: Option<&WorkspaceId>) -> &str {
    scope.map_or("", |w| w.0.as_str())
}

impl Kernel {
    /// Installs the plugin host's bus router (called once by `PluginHost::open`).
    pub fn set_bus_router(&self, router: Arc<dyn BusRouter>) {
        *lock(&self.inner.bus.router) = Some(router);
    }

    /// Whether any client subscription or plugin subscriber is listening on `topic`.
    pub fn bus_has_listeners(&self, topic: &str) -> bool {
        let has_plugin = lock(&self.inner.bus.router)
            .as_ref()
            .is_some_and(|r| r.has_subscribers(topic));
        if has_plugin {
            return true;
        }
        lock(&self.inner.bus.subscribers)
            .keys()
            .any(|(t, _)| t == topic)
    }

    /// Publishes a bus message: validates kind/JSON/caps, persists/deletes when `key` is
    /// set, and enqueues to matching client and plugin subscribers without blocking.
    pub async fn bus_publish(
        &self,
        topic: String,
        scope: Option<WorkspaceId>,
        publisher: String,
        kind: String,
        key: Option<String>,
        data: String,
    ) -> KernelResult<BusMessage> {
        if !is_valid_kind(&kind) {
            return Err(KernelError::InvalidParams(format!(
                "bus message kind `{kind}` must match `[a-z][a-z0-9._-]*` and be at most {MAX_KIND_BYTES} bytes"
            )));
        }
        if data.len() > MAX_PAYLOAD_BYTES {
            return Err(KernelError::Limit(format!(
                "bus message payload exceeds {MAX_PAYLOAD_BYTES} bytes"
            )));
        }
        let parsed: Value = serde_json::from_str(&data).map_err(|e| {
            KernelError::InvalidParams(format!("bus message data is not JSON: {e}"))
        })?;

        let full_key = match key {
            Some(k) => {
                if k.is_empty() || k.len() > MAX_KEY_BYTES {
                    return Err(KernelError::InvalidParams(format!(
                        "retained key must be 1..={MAX_KEY_BYTES} bytes"
                    )));
                }
                Some(format!("{publisher}/{k}"))
            }
            None => None,
        };

        let time = self.now();
        if let Some(ref fk) = full_key {
            let t = topic.clone();
            let s = scope_str(scope.as_ref()).to_owned();
            let k = fk.clone();
            let pub_id = publisher.clone();
            let kind_c = kind.clone();
            let data_c = data.clone();
            let time_c = time.0.clone();
            let is_delete = parsed.is_null();
            self.inner
                .store
                .write(move |c| {
                    if is_delete {
                        c.execute(
                            "DELETE FROM bus_retained WHERE topic = ?1 AND scope = ?2 AND key = ?3",
                            params![t, s, k],
                        )?;
                        return Ok(());
                    }
                    let (count, bytes): (i64, i64) = c.query_row(
                        "SELECT count(*), coalesce(sum(length(CAST(data AS BLOB))), 0)
                         FROM bus_retained
                         WHERE publisher = ?1 AND NOT (topic = ?2 AND scope = ?3 AND key = ?4)",
                        params![pub_id, t, s, k],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_RETAINED_VALUES_PER_PLUGIN {
                        return Err(KernelError::Limit(format!(
                            "plugin `{pub_id}` reached the retained value cap ({MAX_RETAINED_VALUES_PER_PLUGIN})"
                        )));
                    }
                    let existing_bytes = usize::try_from(bytes).unwrap_or(usize::MAX);
                    if existing_bytes.saturating_add(data_c.len()) > MAX_RETAINED_BYTES_PER_PLUGIN {
                        return Err(KernelError::Limit(format!(
                            "plugin `{pub_id}` reached the retained storage cap ({MAX_RETAINED_BYTES_PER_PLUGIN} bytes)"
                        )));
                    }
                    c.execute(
                        "INSERT INTO bus_retained (topic, scope, key, publisher, kind, data, time)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                         ON CONFLICT (topic, scope, key) DO UPDATE SET
                             kind = excluded.kind,
                             data = excluded.data,
                             time = excluded.time",
                        params![t, s, k, pub_id, kind_c, data_c, time_c],
                    )?;
                    Ok(())
                })
                .await?;
        }

        let msg = BusMessage {
            topic,
            scope,
            publisher,
            kind,
            key: full_key,
            data,
            time,
        };
        self.bus_dispatch(&msg);
        Ok(msg)
    }

    /// Publishes a non-retained message synchronously (used by file-watcher forwarding).
    pub fn bus_publish_live(
        &self,
        topic: String,
        scope: Option<WorkspaceId>,
        publisher: String,
        kind: String,
        data: String,
    ) {
        let msg = BusMessage {
            topic,
            scope,
            publisher,
            kind,
            key: None,
            data,
            time: self.now(),
        };
        self.bus_dispatch(&msg);
    }

    /// Publishes a non-retained `kernel:` lifecycle topic synchronously if anyone listens.
    pub(crate) fn bus_publish_kernel(
        &self,
        name: &str,
        workspace: WorkspaceId,
        data: impl FnOnce() -> Value,
    ) {
        let topic = format!("kernel:{name}");
        if !self.bus_has_listeners(&topic) {
            return;
        }
        let msg = BusMessage {
            topic,
            scope: Some(workspace),
            publisher: "kernel".into(),
            kind: name.to_owned(),
            key: None,
            data: data().to_string(),
            time: self.now(),
        };
        self.bus_dispatch(&msg);
    }

    fn bus_dispatch(&self, msg: &BusMessage) {
        let key = (msg.topic.clone(), scope_str(msg.scope.as_ref()).to_owned());
        let queues: Vec<Arc<BoundedQueue<BusMessage>>> = lock(&self.inner.bus.subscribers)
            .get(&key)
            .map(|list| list.iter().map(|(_, q)| Arc::clone(q)).collect())
            .unwrap_or_default();
        for q in queues {
            q.push(msg.clone(), &msg.topic);
        }
        let router = lock(&self.inner.bus.router).clone();
        if let Some(router) = router {
            router.dispatch(msg);
        }
    }

    /// Reads all currently retained values for `(topic, scope)`, omitting values whose
    /// publishing plugin is disabled (or not yet enabled).
    pub async fn bus_current(
        &self,
        topic: &str,
        scope: Option<&WorkspaceId>,
    ) -> KernelResult<Vec<RetainedValue>> {
        let t = topic.to_owned();
        let s = scope_str(scope).to_owned();
        self.inner
            .store
            .read(move |c| {
                let mut stmt = c.prepare(
                    "SELECT r.publisher, r.key, r.kind, r.data, r.time
                     FROM bus_retained r
                     WHERE r.topic = ?1 AND r.scope = ?2
                       AND NOT EXISTS (
                           SELECT 1 FROM plugins p
                           WHERE p.id = r.publisher AND p.state != 'enabled'
                       )
                     ORDER BY r.key",
                )?;
                let rows = stmt
                    .query_map(params![t, s], |r| {
                        Ok(RetainedValue {
                            publisher: r.get(0)?,
                            key: r.get(1)?,
                            kind: r.get(2)?,
                            data: r.get(3)?,
                            time: Timestamp(r.get(4)?),
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .await
    }

    /// Subscribes to live messages on `(topic, scope)` and returns the current retained
    /// values captured right after registering the live queue (no gap).
    pub async fn bus_subscribe(
        &self,
        topic: &str,
        scope: Option<&WorkspaceId>,
        label: impl Into<String>,
    ) -> KernelResult<(Vec<RetainedValue>, BusSubscription)> {
        let id = self.inner.bus.next_id.fetch_add(1, Ordering::Relaxed);
        let key = (topic.to_owned(), scope_str(scope).to_owned());
        let queue = BoundedQueue::new(SUBSCRIBER_QUEUE_CAPACITY, label);
        lock(&self.inner.bus.subscribers)
            .entry(key.clone())
            .or_default()
            .push((id, Arc::clone(&queue)));
        let sub = BusSubscription {
            id,
            key,
            queue,
            state: Arc::clone(&self.inner),
        };
        let retained = self.bus_current(topic, scope).await?;
        Ok((retained, sub))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::StepClock;
    use crate::plugins::{PluginRecord, PluginSource, PluginState};
    use crate::{Kernel, KernelConfig};

    async fn test_kernel() -> (tempfile::TempDir, Kernel) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = KernelConfig::new(dir.path().join("core.sqlite"));
        cfg.clock = Arc::new(StepClock::default());
        let k = Kernel::open(cfg).await.unwrap();
        (dir, k)
    }

    #[tokio::test]
    async fn retained_publish_read_delete_and_prefix_isolation() {
        let (_dir, k) = test_kernel().await;
        k.bus_publish(
            "contract:acme.metrics@1/stats".into(),
            None,
            "acme.a".into(),
            "stats".into(),
            Some("cpu".into()),
            r#"{"v":1}"#.into(),
        )
        .await
        .unwrap();
        // Another publisher using the same local key gets its own prefixed key.
        k.bus_publish(
            "contract:acme.metrics@1/stats".into(),
            None,
            "acme.b".into(),
            "stats".into(),
            Some("cpu".into()),
            r#"{"v":2}"#.into(),
        )
        .await
        .unwrap();

        let cur = k
            .bus_current("contract:acme.metrics@1/stats", None)
            .await
            .unwrap();
        assert_eq!(cur.len(), 2);
        assert_eq!(cur[0].key, "acme.a/cpu");
        assert_eq!(cur[0].data, r#"{"v":1}"#);
        assert_eq!(cur[1].key, "acme.b/cpu");
        assert_eq!(cur[1].data, r#"{"v":2}"#);

        // Overwrite acme.a/cpu.
        k.bus_publish(
            "contract:acme.metrics@1/stats".into(),
            None,
            "acme.a".into(),
            "stats".into(),
            Some("cpu".into()),
            r#"{"v":3}"#.into(),
        )
        .await
        .unwrap();
        let cur = k
            .bus_current("contract:acme.metrics@1/stats", None)
            .await
            .unwrap();
        assert_eq!(cur.len(), 2);
        assert_eq!(cur[0].data, r#"{"v":3}"#);

        // Delete with data: null.
        k.bus_publish(
            "contract:acme.metrics@1/stats".into(),
            None,
            "acme.a".into(),
            "stats".into(),
            Some("cpu".into()),
            "null".into(),
        )
        .await
        .unwrap();
        let cur = k
            .bus_current("contract:acme.metrics@1/stats", None)
            .await
            .unwrap();
        assert_eq!(cur.len(), 1);
        assert_eq!(cur[0].key, "acme.b/cpu");
    }

    #[tokio::test]
    async fn retained_caps_return_limit_and_store_nothing() {
        let (_dir, k) = test_kernel().await;
        // Over 1 MiB per value fails with Limit.
        let huge = format!("\"{}\"", "a".repeat(MAX_PAYLOAD_BYTES));
        let err = k
            .bus_publish(
                "plugin:acme.p/t".into(),
                None,
                "acme.p".into(),
                "ev".into(),
                Some("big".into()),
                huge,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, KernelError::Limit(_)), "{err:?}");

        // 256 values fit; the 257th fails with Limit.
        for i in 0..MAX_RETAINED_VALUES_PER_PLUGIN {
            k.bus_publish(
                "plugin:acme.p/t".into(),
                None,
                "acme.p".into(),
                "ev".into(),
                Some(format!("k{i}")),
                "1".into(),
            )
            .await
            .unwrap();
        }
        // Replacing an existing key still succeeds at the cap.
        k.bus_publish(
            "plugin:acme.p/t".into(),
            None,
            "acme.p".into(),
            "ev".into(),
            Some("k0".into()),
            "2".into(),
        )
        .await
        .unwrap();
        // A 257th distinct key fails with Limit.
        let err = k
            .bus_publish(
                "plugin:acme.p/t".into(),
                None,
                "acme.p".into(),
                "ev".into(),
                Some("overflow".into()),
                "1".into(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, KernelError::Limit(_)), "{err:?}");
        assert_eq!(
            k.bus_current("plugin:acme.p/t", None).await.unwrap().len(),
            MAX_RETAINED_VALUES_PER_PLUGIN
        );

        // 4 MiB total per plugin cap.
        let chunk = format!("\"{}\"", "x".repeat(900_000));
        for i in 0..4 {
            k.bus_publish(
                "plugin:acme.q/t".into(),
                None,
                "acme.q".into(),
                "ev".into(),
                Some(format!("c{i}")),
                chunk.clone(),
            )
            .await
            .unwrap();
        }
        let err = k
            .bus_publish(
                "plugin:acme.q/t".into(),
                None,
                "acme.q".into(),
                "ev".into(),
                Some("c4".into()),
                chunk,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, KernelError::Limit(_)), "{err:?}");
        assert_eq!(
            k.bus_current("plugin:acme.q/t", None).await.unwrap().len(),
            4
        );
    }

    #[tokio::test]
    async fn disabled_plugin_values_are_hidden_and_uninstall_or_workspace_delete_removes_them() {
        let (dir, k) = test_kernel().await;
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir(&ws_dir).unwrap();
        let ws = k.workspace_open(ws_dir.to_str().unwrap()).await.unwrap();

        k.plugin_insert(PluginRecord {
            id: "acme.p".into(),
            version: "0.1.0".into(),
            state: PluginState::Enabled,
            sha256: "00".into(),
            source: PluginSource::File,
            granted: None,
            publisher_key: None,
            installed: Timestamp("t".into()),
        })
        .await
        .unwrap();

        k.bus_publish(
            "plugin:acme.p/core".into(),
            None,
            "acme.p".into(),
            "ev".into(),
            Some("k".into()),
            "1".into(),
        )
        .await
        .unwrap();
        k.bus_publish(
            "plugin:acme.p/ws".into(),
            Some(ws.id.clone()),
            "acme.p".into(),
            "ev".into(),
            Some("k".into()),
            "2".into(),
        )
        .await
        .unwrap();

        // Disabling hides values without deleting them.
        k.plugin_set_state("acme.p", PluginState::Disabled, None)
            .await
            .unwrap();
        assert!(
            k.bus_current("plugin:acme.p/core", None)
                .await
                .unwrap()
                .is_empty()
        );

        // Re-enabling makes them visible again.
        k.plugin_set_state("acme.p", PluginState::Enabled, None)
            .await
            .unwrap();
        assert_eq!(
            k.bus_current("plugin:acme.p/core", None)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            k.bus_current("plugin:acme.p/ws", Some(&ws.id))
                .await
                .unwrap()
                .len(),
            1
        );

        // Deleting workspace deletes workspace-scoped retained values.
        k.workspace_delete(&ws.id).await.unwrap();
        assert!(
            k.bus_current("plugin:acme.p/ws", Some(&ws.id))
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            k.bus_current("plugin:acme.p/core", None)
                .await
                .unwrap()
                .len(),
            1
        );

        // Uninstalling plugin deletes its retained values.
        k.plugin_delete("acme.p", false).await.unwrap();
        assert!(
            k.bus_current("plugin:acme.p/core", None)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn subscription_delivers_retained_then_live_in_order_and_drops_oldest_over_256() {
        let (_dir, k) = test_kernel().await;
        k.bus_publish(
            "plugin:acme.p/t".into(),
            None,
            "acme.p".into(),
            "snap".into(),
            Some("init".into()),
            "0".into(),
        )
        .await
        .unwrap();

        let (retained, sub) = k
            .bus_subscribe("plugin:acme.p/t", None, "test-client")
            .await
            .unwrap();
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].data, "0");

        // Publish 260 live messages without draining: oldest 4 are dropped, newest 256 kept in order.
        for i in 1..=260 {
            k.bus_publish(
                "plugin:acme.p/t".into(),
                None,
                "acme.p".into(),
                "tick".into(),
                None,
                i.to_string(),
            )
            .await
            .unwrap();
        }
        assert_eq!(sub.dropped_count(), 4);
        let first = sub.recv().await.unwrap();
        assert_eq!(first.data, "5");
        let mut last = first.data;
        for _ in 1..SUBSCRIBER_QUEUE_CAPACITY {
            last = sub.recv().await.unwrap().data;
        }
        assert_eq!(last, "260");
    }
}
