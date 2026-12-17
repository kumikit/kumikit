//! Pre-0.6 plugin adapter tests (ADR 0052, C2 -> C3 migration).
//!
//! Uses the real pre-0.6 WASM component `test-plugins/legacy` (`test.legacy/legacy`) to
//! prove that pre-0.6 providers emitting limits (`kumikit:usage/report`), reading limits
//! (`kumikit:usage/probe`), emitting slash commands & rate limits (`kumikit:session/events`),
//! and asking questions (`kumikit:ask/questions`) continue to work through the 0.6 bus,
//! contract calls, and form paths.

// C3: remove

use std::future::Future;

use serde_json::{Value, json};

use crate::support::{Client, Core, DEADLINE, Dirs, install, legacy_kkp};

const LEGACY: &str = "test.legacy/legacy";

async fn within<F: Future<Output = ()>>(f: F) {
    tokio::time::timeout(DEADLINE, f)
        .await
        .expect("test exceeded its deadline");
}

async fn next_on(c: &mut Client, topic: &str) -> Value {
    loop {
        let e = c.event().await;
        if e["topic"] == topic {
            return e;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_emit_limits_commands_and_limit_reached_bridge_to_0_6() {
    within(async {
        let dirs = Dirs::new();
        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &legacy_kkp(&dirs)).await;

        // `plugin.list` surfaces the usage contract for the pre-0.6 limits reader.
        let list = c.call("plugin.list", json!({})).await;
        let legacy_entry = list["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "test.legacy")
            .expect("test.legacy installed");
        let provides = legacy_entry["contracts"]["provides"].as_array().unwrap();
        assert!(
            provides.iter().any(|p| {
                p["id"] == "kumikit.usage@1"
                    && p["methods"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|m| m == "read-limits")
            }),
            "legacy reader should appear under kumikit.usage@1: {legacy_entry}"
        );

        let ws = c
            .call("workspace.open", json!({ "path": dirs.workspace() }))
            .await["workspace"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let thread = c
            .call(
                "thread.create",
                json!({ "workspace": ws, "provider": LEGACY, "model": "legacy" }),
            )
            .await["thread"]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        // Subscribe to contract topics and the thread log.
        c.call(
            "events.subscribe",
            json!({ "topic": "contract:kumikit.usage@1/limits", "after": 0 }),
        )
        .await;
        let cmd_topic = format!("contract:kumikit.agent-commands@1/commands/{ws}");
        c.call(
            "events.subscribe",
            json!({ "topic": cmd_topic, "after": 0 }),
        )
        .await;
        c.call(
            "events.subscribe",
            json!({ "topic": format!("thread:{thread}"), "after": 0 }),
        )
        .await;

        // 1. Pre-0.6 `usage.emit-limits` reaches `contract:kumikit.usage@1/limits`.
        c.call(
            "thread.send",
            json!({ "thread": thread, "input": { "text": "limits 37" } }),
        )
        .await;
        let ev = next_on(&mut c, "contract:kumikit.usage@1/limits").await;
        assert_eq!(ev["kind"], "bus.message");
        assert_eq!(ev["data"]["key"], format!("test.legacy/{LEGACY}"));
        assert_eq!(ev["data"]["kind"], "limits");
        assert!(ev["data"]["retained"].is_null());
        assert_eq!(ev["data"]["data"]["provider"], LEGACY);
        assert_eq!(ev["data"]["data"]["limits"]["plan"], "Legacy plan");
        assert_eq!(
            ev["data"]["data"]["limits"]["windows"][0]["usedPercent"],
            37.0
        );
        let _ = c.events_until("turn.ended").await;

        // Late subscriber receives the retained snapshot first.
        let mut c2 = Client::hello(&dirs.address).await;
        c2.call(
            "events.subscribe",
            json!({ "topic": "contract:kumikit.usage@1/limits", "after": 0 }),
        )
        .await;
        let retained = next_on(&mut c2, "contract:kumikit.usage@1/limits").await;
        assert_eq!(retained["kind"], "bus.message");
        assert_eq!(retained["data"]["retained"], true);
        assert_eq!(retained["data"]["key"], format!("test.legacy/{LEGACY}"));

        // 2. Pre-0.6 `session.emit-commands` reaches `contract:kumikit.agent-commands@1/commands/<ws>`.
        c.call(
            "thread.send",
            json!({ "thread": thread, "input": { "text": "commands" } }),
        )
        .await;
        let cmd_ev = next_on(&mut c, &cmd_topic).await;
        assert_eq!(cmd_ev["kind"], "bus.message");
        assert_eq!(cmd_ev["data"]["data"]["thread"], thread);
        assert_eq!(cmd_ev["data"]["data"]["commands"][0]["name"], "plan");
        assert_eq!(cmd_ev["data"]["data"]["commands"][0]["hint"], "<goal>");
        let _ = c.events_until("turn.ended").await;

        // 3. Pre-0.6 `session.emit-limit` emits `limit.reached`.
        c.call(
            "thread.send",
            json!({ "thread": thread, "input": { "text": "limit-reached" } }),
        )
        .await;
        let evs = c.events_until("turn.ended").await;
        assert!(
            evs.iter()
                .any(|e| e["kind"] == "limit.reached"
                    && e["data"]["message"] == "rate limit reached"),
            "expected limit.reached in {evs:?}"
        );

        // 4. Pre-0.6 `usage.probe` still answers `usage.refresh`.
        let refreshed = c.call("usage.refresh", json!({ "provider": LEGACY })).await;
        assert_eq!(refreshed["limits"]["windows"][0]["usedPercent"], 15.0);

        core.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_questions_emit_form_and_accept_both_values_and_answers() {
    within(async {
        let dirs = Dirs::new();
        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &legacy_kkp(&dirs)).await;

        let ws = c
            .call("workspace.open", json!({ "path": dirs.workspace() }))
            .await["workspace"]["id"]
            .clone();
        let thread = c
            .call(
                "thread.create",
                json!({ "workspace": ws, "provider": LEGACY, "model": "legacy" }),
            )
            .await["thread"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        c.call(
            "events.subscribe",
            json!({ "topic": format!("thread:{thread}"), "after": 0 }),
        )
        .await;

        // Turn 1: answer a pre-0.6 provider's questions using 0.6 form `values`.
        c.call(
            "thread.send",
            json!({ "thread": thread, "input": { "text": "ask" } }),
        )
        .await;

        let events = c.events_until("approval.requested").await;
        let approval = &events.last().unwrap()["data"]["approval"];
        let id = approval["id"].as_str().unwrap().to_owned();

        assert_eq!(approval["questions"].as_array().unwrap().len(), 2);
        assert_eq!(approval["form"]["type"], "object");
        assert!(approval["form"]["properties"]["auth"].is_object());
        assert!(approval["form"]["properties"]["scopes"].is_object());

        c.call(
            "thread.respondApproval",
            json!({
                "approval": id,
                "decision": "allow",
                "values": {
                    "auth": "API key",
                    "scopes": ["read", "custom"]
                }
            }),
        )
        .await;

        let rest = c.events_until("turn.ended").await;
        let text: String = rest
            .iter()
            .filter(|e| e["kind"] == "text.done" || e["kind"] == "text.delta")
            .filter_map(|e| e["data"]["text"].as_str())
            .collect();
        assert_eq!(
            text, "answered: auth=API key;scopes=read,custom",
            "provider should receive converted answers: {rest:?}"
        );

        // Turn 2: answering with legacy `answers` still works too.
        c.call(
            "thread.send",
            json!({ "thread": thread, "input": { "text": "ask" } }),
        )
        .await;
        let events = c.events_until("approval.requested").await;
        let id = events.last().unwrap()["data"]["approval"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        c.call(
            "thread.respondApproval",
            json!({
                "approval": id,
                "decision": "allow",
                "answers": [
                    { "question": "auth", "values": ["OAuth"] },
                    { "question": "scopes", "values": ["write"] }
                ]
            }),
        )
        .await;
        let rest = c.events_until("turn.ended").await;
        let text: String = rest
            .iter()
            .filter(|e| e["kind"] == "text.done" || e["kind"] == "text.delta")
            .filter_map(|e| e["data"]["text"].as_str())
            .collect();
        assert_eq!(text, "answered: auth=OAuth;scopes=write");

        core.stop().await;
    })
    .await;
}
