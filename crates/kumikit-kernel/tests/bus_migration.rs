//! Tests for data schema 21 (`provider_limits` → `bus_retained` migration) and
//! `kernel:` lifecycle topics (`kernel:thread.created`, `kernel:turn.finished`,
//! `kernel:usage`, ADR 0052).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use kumikit_kernel::bus::{BusMessage, BusRouter};
use kumikit_kernel::clock::StepClock;
use kumikit_kernel::provider::{
    BoxFuture, EventSink, Model, Provider, ProviderEvent, ProviderResult, SessionConfig,
};
use kumikit_kernel::store::{MIGRATIONS, migrate};
use kumikit_kernel::{Kernel, KernelConfig};
use kumikit_protocol::model::{Decision, ModelUsage, UserInput};
use rusqlite::{Connection, params};
use serde_json::Value;

#[test]
fn migration_21_moves_provider_limits_into_bus_retained() {
    let mut conn = Connection::open_in_memory().unwrap();
    migrate(&mut conn, &MIGRATIONS[..20]).unwrap();
    conn.execute(
        "INSERT INTO provider_limits (provider, limits, observed) VALUES (?1, ?2, ?3)",
        params![
            "acme.agent/main",
            r#"{"plan":"Pro","windows":[{"id":"5h","label":"5h","usedPercent":42.0}]}"#,
            "2026-12-16T00:00:00Z"
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO provider_limits (provider, limits, observed) VALUES (?1, NULL, ?2)",
        params!["acme.agent/api", "2026-12-16T00:01:00Z"],
    )
    .unwrap();

    assert_eq!(
        migrate(&mut conn, MIGRATIONS).unwrap(),
        MIGRATIONS.len() as u32
    );

    let mut stmt = conn
        .prepare(
            "SELECT topic, scope, key, publisher, kind, data, time FROM bus_retained ORDER BY key",
        )
        .unwrap();
    let rows: Vec<(String, String, String, String, String, String, String)> = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, "contract:kumikit.usage@1/limits");
    assert_eq!(rows[0].1, "");
    assert_eq!(rows[0].2, "kumikit.usage/acme.agent/api");
    assert_eq!(rows[0].3, "kumikit.usage");
    assert_eq!(rows[0].4, "limits");
    let v0: Value = serde_json::from_str(&rows[0].5).unwrap();
    assert_eq!(v0["provider"], "acme.agent/api");
    assert!(v0.get("limits").is_none());

    assert_eq!(rows[1].2, "kumikit.usage/acme.agent/main");
    let v1: Value = serde_json::from_str(&rows[1].5).unwrap();
    assert_eq!(v1["provider"], "acme.agent/main");
    assert_eq!(v1["limits"]["plan"], "Pro");
    assert_eq!(v1["limits"]["windows"][0]["usedPercent"], 42.0);
    assert_eq!(v1["observed"], "2026-12-16T00:00:00Z");
}

#[derive(Debug, Default)]
struct RecordingRouter {
    messages: Mutex<Vec<BusMessage>>,
}

impl BusRouter for RecordingRouter {
    fn has_subscribers(&self, topic: &str) -> bool {
        topic.starts_with("kernel:")
    }

    fn dispatch(&self, message: &BusMessage) {
        self.messages.lock().unwrap().push(message.clone());
    }
}

#[derive(Debug)]
struct TinyProvider;

impl Provider for TinyProvider {
    fn id(&self) -> &str {
        "acme.fake/main"
    }
    fn plugin_id(&self) -> &str {
        "acme.fake"
    }
    fn name(&self) -> &str {
        "Fake"
    }
    fn list_models(&self) -> BoxFuture<'_, ProviderResult<Vec<Model>>> {
        Box::pin(async {
            Ok(vec![Model {
                id: "m1".into(),
                label: "M1".into(),
                capabilities: vec![],
                options: vec![],
            }])
        })
    }
    fn start_session(&self, _config: SessionConfig) -> BoxFuture<'_, ProviderResult<String>> {
        Box::pin(async { Ok("s1".into()) })
    }
    fn send(
        &self,
        _session: String,
        _input: UserInput,
        events: EventSink,
    ) -> BoxFuture<'_, ProviderResult<()>> {
        Box::pin(async move {
            events
                .emit(ProviderEvent::UsageByModel {
                    models: vec![ModelUsage {
                        model: "m1".into(),
                        input_tokens: 100,
                        output_tokens: 50,
                        cached_input_tokens: Some(25),
                        cost: Some(0.01),
                    }],
                })
                .await
                .unwrap();
            events
                .emit(ProviderEvent::TextDone { text: "hi".into() })
                .await
                .unwrap();
            Ok(())
        })
    }
    fn respond_approval(
        &self,
        _session: String,
        _approval: kumikit_protocol::model::ApprovalId,
        _decision: Decision,
    ) -> BoxFuture<'_, ProviderResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn cancel(&self, _session: String) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
    fn end_session(&self, _session: String) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

#[tokio::test]
async fn kernel_lifecycle_topics_emit_on_thread_created_usage_and_turn_finished() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir(&ws_dir).unwrap();
    let mut cfg = KernelConfig::new(dir.path().join("core.sqlite"));
    cfg.clock = Arc::new(StepClock::default());
    let k = Kernel::open(cfg).await.unwrap();
    let router = Arc::new(RecordingRouter::default());
    k.set_bus_router(router.clone());
    k.register_provider(Arc::new(TinyProvider)).unwrap();

    let ws = k.workspace_open(ws_dir.to_str().unwrap()).await.unwrap();
    let thread = k
        .thread_create(
            &ws.id,
            Some("acme.fake/main".into()),
            Some("m1".into()),
            None,
            None,
        )
        .await
        .unwrap();
    let mut sub = k.subscribe(&thread.id, 0).await.unwrap();
    let sent = k
        .thread_send(&thread.id, UserInput::text("hello"))
        .await
        .unwrap();
    let turn_id = sent.turn;

    // Wait for turn.ended in the thread log.
    while let Ok(Some(batch)) = sub.next_batch().await {
        if batch
            .iter()
            .any(|e| matches!(e.event, kumikit_protocol::ThreadEvent::TurnEnded(_)))
        {
            break;
        }
    }

    // Fork also emits kernel:thread.created.
    let forked = k.thread_fork(&thread.id, None, None, None).await.unwrap();

    let msgs = router.messages.lock().unwrap().clone();
    let topics: Vec<&str> = msgs.iter().map(|m| m.topic.as_str()).collect();
    assert!(topics.contains(&"kernel:thread.created"), "{topics:?}");
    assert!(topics.contains(&"kernel:usage"), "{topics:?}");
    assert!(topics.contains(&"kernel:turn.finished"), "{topics:?}");

    // Verify thread.created fired for both the original thread and the fork.
    let created: Vec<Value> = msgs
        .iter()
        .filter(|m| m.topic == "kernel:thread.created")
        .map(|m| {
            assert_eq!(m.scope.as_ref(), Some(&ws.id));
            assert_eq!(m.publisher, "kernel");
            assert_eq!(m.key, None);
            serde_json::from_str(&m.data).unwrap()
        })
        .collect();
    assert_eq!(created.len(), 2);
    assert_eq!(created[0]["thread"]["id"], thread.id.0);
    assert_eq!(created[1]["thread"]["id"], forked.id.0);

    // Verify kernel:usage payload.
    let usage = msgs.iter().find(|m| m.topic == "kernel:usage").unwrap();
    assert_eq!(usage.scope.as_ref(), Some(&ws.id));
    let uv: Value = serde_json::from_str(&usage.data).unwrap();
    assert_eq!(uv["thread"], thread.id.0);
    assert_eq!(uv["turn"], turn_id.0);
    assert_eq!(uv["provider"], "acme.fake/main");
    assert_eq!(uv["model"], "m1");
    assert_eq!(uv["inputTokens"], 100);
    assert_eq!(uv["outputTokens"], 50);
    assert_eq!(uv["cachedInputTokens"], 25);
    assert_eq!(uv["models"].as_array().unwrap().len(), 1);

    // Verify kernel:turn.finished payload.
    let finished = msgs
        .iter()
        .find(|m| m.topic == "kernel:turn.finished")
        .unwrap();
    assert_eq!(finished.scope.as_ref(), Some(&ws.id));
    let fv: Value = serde_json::from_str(&finished.data).unwrap();
    assert_eq!(fv["thread"], thread.id.0);
    assert_eq!(fv["turn"], turn_id.0);
    assert_eq!(fv["outcome"], "done");
}
