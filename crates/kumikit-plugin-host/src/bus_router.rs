//! Manifest-driven bus routing table for core plugins (`docs/spec/04-plugin-host.md`,
//! ADR 0052).
//!
//! Built from enabled plugins' manifests (`permissions.subscribe` and
//! `permissions.workspaces`) without instantiating anything. Each subscribed plugin has a
//! bounded queue of 256 messages (dropping the oldest when full, logged with the plugin
//! id) and a delivery task spawned lazily only when messages arrive.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use kumikit_kernel::bus::{BoundedQueue, BusMessage, BusRouter, SUBSCRIBER_QUEUE_CAPACITY};
use kumikit_kernel::grants::WorkspacesGrant;
use kumikit_kernel::plugins::PluginRecord;

use crate::lifecycle::PluginHost;
use crate::manifest::Manifest;
use crate::runtime::bindings::plugin::kumikit::plugin::types::BusEvent;

#[derive(Debug, Clone)]
struct SubscriberEntry {
    plugin: String,
    activate: bool,
    workspaces: WorkspacesGrant,
}

#[derive(Debug)]
struct DeliveryItem {
    message: BusMessage,
    activate: bool,
    workspaces: WorkspacesGrant,
}

struct PluginQueue {
    queue: Arc<BoundedQueue<DeliveryItem>>,
    running: bool,
}

#[derive(Default)]
struct RouterState {
    by_topic: HashMap<String, Vec<SubscriberEntry>>,
    queues: HashMap<String, PluginQueue>,
}

/// Routes kernel and plugin bus messages to subscribed plugins.
pub(crate) struct HostBusRouter {
    host: Mutex<Option<Weak<crate::lifecycle::Inner>>>,
    state: Mutex<RouterState>,
}

impl std::fmt::Debug for HostBusRouter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostBusRouter").finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl HostBusRouter {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(HostBusRouter {
            host: Mutex::new(None),
            state: Mutex::new(RouterState::default()),
        })
    }

    pub(crate) fn attach(&self, inner: &Arc<crate::lifecycle::Inner>) {
        *lock(&self.host) = Some(Arc::downgrade(inner));
    }

    /// Rebuilds the routing table from enabled plugins' manifests without instantiating
    /// anything. Drops queues for plugins that are no longer subscribed to anything.
    pub(crate) fn rebuild(&self, enabled: &[(PluginRecord, Arc<Manifest>)]) {
        let mut by_topic: HashMap<String, Vec<SubscriberEntry>> = HashMap::new();
        let mut active_plugins = std::collections::HashSet::new();
        for (record, manifest) in enabled {
            if manifest.wasm().is_none() {
                continue;
            }
            let grants = record.granted.as_ref();
            let workspaces = grants.map_or(WorkspacesGrant::None, |g| g.workspaces);
            let subs = grants.map(|g| &g.subscribe);
            let Some(subs) = subs else {
                continue;
            };
            for sub in subs {
                active_plugins.insert(record.id.clone());
                by_topic
                    .entry(sub.topic.clone())
                    .or_default()
                    .push(SubscriberEntry {
                        plugin: record.id.clone(),
                        activate: sub.activate,
                        workspaces,
                    });
            }
        }
        let mut st = lock(&self.state);
        st.by_topic = by_topic;
        st.queues.retain(|plugin, pq| {
            if active_plugins.contains(plugin) {
                true
            } else {
                pq.queue.close();
                false
            }
        });
    }

    fn host(&self) -> Option<PluginHost> {
        lock(&self.host)
            .as_ref()
            .and_then(Weak::upgrade)
            .map(PluginHost::from_inner)
    }

    /// Enqueues a direct event (from a `core.request("events.subscribe", ...)` subscription)
    /// into `plugin`'s bounded queue of 256 messages and delivers it to `subscriber.on-event`.
    pub(crate) fn deliver_direct(&self, plugin: &str, message: BusMessage) {
        let Some(host) = self.host() else {
            return;
        };
        let to_spawn = {
            let mut st = lock(&self.state);
            let pq = st
                .queues
                .entry(plugin.to_owned())
                .or_insert_with(|| PluginQueue {
                    queue: BoundedQueue::new(SUBSCRIBER_QUEUE_CAPACITY, format!("plugin:{plugin}")),
                    running: false,
                });
            pq.queue.push(
                DeliveryItem {
                    message,
                    activate: true,
                    workspaces: WorkspacesGrant::All, // workspace was checked on subscribe
                },
                "core.subscribe",
            );
            if !pq.running {
                pq.running = true;
                Some(Arc::clone(&pq.queue))
            } else {
                None
            }
        };
        if let Some(queue) = to_spawn
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            let plugin = plugin.to_owned();
            handle.spawn(async move {
                drain_plugin_queue(host, plugin, queue).await;
            });
        }
    }
}

impl BusRouter for HostBusRouter {
    fn has_subscribers(&self, topic: &str) -> bool {
        lock(&self.state)
            .by_topic
            .get(topic)
            .is_some_and(|v| !v.is_empty())
    }

    fn dispatch(&self, message: &BusMessage) {
        let Some(host) = self.host() else {
            return;
        };
        let mut to_spawn: Vec<(String, Arc<BoundedQueue<DeliveryItem>>)> = Vec::new();
        {
            let mut st = lock(&self.state);
            let Some(entries) = st.by_topic.get(&message.topic).cloned() else {
                return;
            };
            for entry in entries {
                if message.scope.is_some() && entry.workspaces == WorkspacesGrant::None {
                    continue;
                }
                // `activate = false` delivers only while the plugin has a loaded instance.
                if !entry.activate && !host.has_loaded_control(&entry.plugin) {
                    continue;
                }
                let pq = st
                    .queues
                    .entry(entry.plugin.clone())
                    .or_insert_with(|| PluginQueue {
                        queue: BoundedQueue::new(
                            SUBSCRIBER_QUEUE_CAPACITY,
                            format!("plugin:{}", entry.plugin),
                        ),
                        running: false,
                    });
                pq.queue.push(
                    DeliveryItem {
                        message: message.clone(),
                        activate: entry.activate,
                        workspaces: entry.workspaces,
                    },
                    &message.topic,
                );
                if !pq.running {
                    pq.running = true;
                    to_spawn.push((entry.plugin, Arc::clone(&pq.queue)));
                }
            }
        }
        if to_spawn.is_empty() {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        for (plugin, queue) in to_spawn {
            let host = host.clone();
            handle.spawn(async move {
                drain_plugin_queue(host, plugin, queue).await;
            });
        }
    }
}

async fn drain_plugin_queue(
    host: PluginHost,
    plugin: String,
    queue: Arc<BoundedQueue<DeliveryItem>>,
) {
    loop {
        let item = {
            let next = queue.try_recv();
            if next.is_none() {
                let router = host.bus_router();
                let mut st = lock(&router.state);
                if let Some(again) = queue.try_recv() {
                    Some(again)
                } else {
                    if let Some(pq) = st.queues.get_mut(&plugin) {
                        pq.running = false;
                    }
                    None
                }
            } else {
                next
            }
        };
        let Some(item) = item else {
            break;
        };
        deliver_one(&host, &plugin, item).await;
    }
}

async fn deliver_one(host: &PluginHost, plugin: &str, item: DeliveryItem) {
    let msg = item.message;
    // Workspace scoping check for workspace-scoped messages.
    if let Some(ref ws) = msg.scope {
        match item.workspaces {
            WorkspacesGrant::All => {}
            WorkspacesGrant::Linked => {
                let allowed = host
                    .manager()
                    .kernel()
                    .plugin_workspaces(plugin)
                    .await
                    .is_ok_and(|list| list.iter().any(|w| w == ws));
                if !allowed {
                    return;
                }
            }
            WorkspacesGrant::None => return,
        }
    }
    let instance = if item.activate {
        match host.control_for_bus(plugin).await {
            Ok(inst) => inst,
            Err(e) => {
                tracing::warn!(plugin, topic = %msg.topic, error = %e, "bus activation failed");
                return;
            }
        }
    } else {
        match host.loaded_control(plugin) {
            Some(inst) => inst,
            None => return,
        }
    };
    let event = BusEvent {
        topic: msg.topic.clone(),
        scope: msg.scope.map(|w| w.0),
        publisher: msg.publisher,
        kind: msg.kind,
        key: msg.key,
        data: msg.data,
        time: msg.time.0,
    };
    match instance.deliver_bus_event(event).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            tracing::warn!(
                plugin,
                topic = %msg.topic,
                code = ?e.code,
                error = %e.message,
                "bus subscriber returned error"
            );
        }
        Err(e) => {
            tracing::warn!(plugin, topic = %msg.topic, error = %e, "bus subscriber call failed");
            host.record_bus_failure(plugin, &e).await;
        }
    }
}
