//! Pre-0.6 plugin adapter tests (ADR 0052, C2 -> C3 migration).
//!
//! Proves that pre-0.6 plugins emitting limits via `kumikit:usage/report` and asking
//! questions via `kumikit:ask/questions` work seamlessly through the 0.6 contract bus and
//! form paths.

// C3: remove

use std::future::Future;

use serde_json::{Value, json};

use crate::support::{Client, Core, DEADLINE, Dirs, PROBE, install, probe_kkp};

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
async fn legacy_emit_limits_reaches_contract_bus_and_retained_subscribers() {
    within(async {
        let dirs = Dirs::new();
        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &probe_kkp(&dirs)).await;

        // `plugin.list` surfaces the usage contract for the pre-0.6 limits reader.
        let list = c.call("plugin.list", json!({})).await;
        let probe_entry = list["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "test.probe")
            .expect("test.probe installed");
        let provides = probe_entry["contracts"]["provides"].as_array().unwrap();
        assert!(
            provides.iter().any(|p| {
                p["id"] == "kumikit.usage@1"
                    && p["methods"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|m| m == "read-limits")
            }),
            "legacy reader should appear under kumikit.usage@1: {probe_entry}"
        );

        // Live subscriber on the contract topic receives the bridged snapshot.
        c.call(
            "events.subscribe",
            json!({ "topic": "contract:kumikit.usage@1/limits", "after": 0 }),
        )
        .await;

        let ws = c
            .call("workspace.open", json!({ "path": dirs.workspace() }))
            .await["workspace"]["id"]
            .clone();
        let thread = c
            .call(
                "thread.create",
                json!({ "workspace": ws, "provider": PROBE, "model": "probe" }),
            )
            .await["thread"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        c.call(
            "thread.send",
            json!({ "thread": thread, "input": { "text": "limits 37" } }),
        )
        .await;

        let ev = next_on(&mut c, "contract:kumikit.usage@1/limits").await;
        assert_eq!(ev["kind"], "bus.message");
        assert_eq!(ev["data"]["key"], format!("test.probe/{PROBE}"));
        assert_eq!(ev["data"]["kind"], "limits");
        assert!(
            ev["data"]["retained"].is_null(),
            "live event omits retained: {ev}"
        );
        assert_eq!(ev["data"]["data"]["provider"], PROBE);
        assert_eq!(ev["data"]["data"]["limits"]["plan"], "Probe plan");
        assert_eq!(
            ev["data"]["data"]["limits"]["windows"][0]["usedPercent"],
            37.0
        );

        // A late subscriber gets the retained snapshot first.
        let mut c2 = Client::hello(&dirs.address).await;
        c2.call(
            "events.subscribe",
            json!({ "topic": "contract:kumikit.usage@1/limits", "after": 0 }),
        )
        .await;
        let retained = next_on(&mut c2, "contract:kumikit.usage@1/limits").await;
        assert_eq!(retained["kind"], "bus.message");
        assert_eq!(retained["data"]["retained"], true);
        assert_eq!(retained["data"]["key"], format!("test.probe/{PROBE}"));
        assert_eq!(
            retained["data"]["data"]["limits"]["windows"][0]["usedPercent"],
            37.0
        );

        core.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_questions_emit_form_and_accept_form_values_response() {
    within(async {
        let dirs = Dirs::new();
        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &probe_kkp(&dirs)).await;

        let ws = c
            .call("workspace.open", json!({ "path": dirs.workspace() }))
            .await["workspace"]["id"]
            .clone();
        let thread = c
            .call(
                "thread.create",
                json!({ "workspace": ws, "provider": PROBE, "model": "probe" }),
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

        c.call(
            "thread.send",
            json!({ "thread": thread, "input": { "text": "ask" } }),
        )
        .await;

        let events = c.events_until("approval.requested").await;
        let approval = &events.last().unwrap()["data"]["approval"];
        let id = approval["id"].as_str().unwrap().to_owned();

        // Pre-0.6 questions are mirrored onto the ADR 0052 §7 `form` field.
        assert_eq!(approval["form"]["type"], "object");
        assert!(approval["form"]["properties"]["auth"].is_object());
        assert!(approval["form"]["properties"]["scopes"].is_object());

        // Answering with `values` (the 0.6 form path) delivers the expected answers back to
        // the pre-0.6 provider.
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

        core.stop().await;
    })
    .await;
}
