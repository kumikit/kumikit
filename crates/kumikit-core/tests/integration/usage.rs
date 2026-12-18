//! Usage statistics and plan limits through the real binary
//! (`docs/spec/02-protocol.md#usage`, ADR 0052): limits a provider reports during a turn
//! reach the `kumikit.usage@1` contract topic; usage by model reaches `usage.summary`; a
//! refresh through `kumikit.usage` calls `read-limits` on the provider's own component or
//! on a declarative provider's small component.

// Integration-test crate: clippy's allow-*-in-tests does not cover helper functions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use serde_json::{Value, json};
use support::{
    Client, Core, DEADLINE, Dirs, PROBE, install, kkp, probe_kkp, provider_acp_kkp, usage_kkp,
};

/// `kumikit.usage`'s refresh method, which calls `read-limits` on the provider.
const REFRESH: &str = "kumikit.usage/kumikit.usage@1/refresh";

async fn within<F: Future<Output = ()>>(f: F) {
    tokio::time::timeout(DEADLINE, f)
        .await
        .expect("test exceeded its deadline");
}

/// The next event on `topic`, skipping events of other topics.
async fn next_on(c: &mut Client, topic: &str) -> Value {
    loop {
        let e = c.event().await;
        if e["topic"] == topic {
            return e;
        }
    }
}

async fn send(c: &mut Client, thread: &str, text: &str) {
    c.call(
        "thread.send",
        json!({ "thread": thread, "input": { "text": text } }),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_providers_limits_and_usage_reach_clients() {
    within(async {
        let dirs = Dirs::new();
        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &usage_kkp(&dirs)).await;
        install(&mut c, &probe_kkp(&dirs)).await;

        let ws = c
            .call("workspace.open", json!({ "path": dirs.workspace() }))
            .await;
        let thread = c
            .call(
                "thread.create",
                json!({ "workspace": ws["workspace"]["id"], "provider": PROBE, "model": "probe" }),
            )
            .await["thread"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let sub = c
            .call("events.subscribe", json!({ "topic": "usage", "after": 0 }))
            .await;
        assert_eq!(sub["head"], 0);
        c.call(
            "events.subscribe",
            json!({ "topic": "contract:kumikit.usage@1/limits", "after": 0 }),
        )
        .await;

        // Limits seen during a turn (published on the 0.6 contract bus topic).
        send(&mut c, &thread, "limits 26").await;
        let e = next_on(&mut c, "contract:kumikit.usage@1/limits").await;
        assert_eq!(e["kind"], "bus.message");
        assert_eq!(e["data"]["data"]["provider"], PROBE);
        assert_eq!(e["data"]["data"]["limits"]["plan"], "Probe plan");
        assert_eq!(
            e["data"]["data"]["limits"]["windows"][0]["usedPercent"],
            26.0
        );

        // Usage by model.
        send(&mut c, &thread, "usage-models").await;
        let e = next_on(&mut c, "usage").await;
        assert_eq!(e["kind"], "usage.recorded");
        assert_eq!(e["data"], json!({ "provider": PROBE, "thread": thread }));
        let summary = c.call("usage.summary", json!({ "days": 30 })).await;
        assert_eq!(summary["totals"]["inputTokens"], 110);
        assert_eq!(summary["totals"]["cachedInputTokens"], 60);
        assert_eq!(summary["totals"]["cost"], 1.0);
        assert_eq!(summary["threads"], 1);
        let models: Vec<&str> = summary["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["model"].as_str().unwrap())
            .collect();
        assert_eq!(models, ["probe", "probe-small"]);
        assert_eq!(summary["daily"].as_array().unwrap().len(), 1);

        // Within a minute of the last snapshot, a refresh returns it without reading again
        // (`contracts_e2e` covers a refresh that reads).
        let first = c.call(REFRESH, json!({ "provider": PROBE })).await;
        assert_eq!(first["limits"]["windows"][0]["usedPercent"], 26.0);

        let bad = c.request("usage.summary", json!({ "days": 0 })).await;
        assert_eq!(bad["error"]["data"]["code"], "invalid_params", "{bad}");
        let bad = c
            .request("events.subscribe", json!({ "topic": "usage", "after": 3 }))
            .await;
        assert_eq!(bad["error"]["data"]["code"], "invalid_params", "{bad}");
        let bad = c.request(REFRESH, json!({ "provider": "nope/nope" })).await;
        assert!(bad.get("error").is_some(), "{bad}");
        core.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declarative_providers_reader_answers_refreshes() {
    within(async {
        let dirs = Dirs::new();
        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &usage_kkp(&dirs)).await;
        install(&mut c, &provider_acp_kkp(&dirs)).await;
        let wasm = std::fs::read(kumikit_test_plugins::LIMITS_WASM).unwrap();
        let limits = kkp(
            &dirs,
            "limits",
            kumikit_test_plugins::LIMITS_MANIFEST,
            &[("plugin.wasm", &wasm)],
        );
        install(&mut c, &limits).await;
        // A declarative provider without `read-limits`, for contrast.
        let plain = kkp(
            &dirs,
            "plain",
            r#"id = "test.plain"
name = "Plain"
version = "0.1.0"
kind = ["provider"]
api = "^0.6"
[permissions]
spawn = ["fake-acp-agent"]
[contributes]
providers = [{ id = "plain", name = "Plain", acp = { command = "fake-acp-agent", args = [] } }]
"#,
            &[],
        );
        install(&mut c, &plain).await;

        let got = c
            .call(REFRESH, json!({ "provider": "test.limits/agent" }))
            .await;
        assert_eq!(got["provider"], "test.limits/agent");
        let window = &got["limits"]["windows"][0];
        assert_eq!(window["id"], "agent-weekly");
        assert_eq!(window["group"], "Gemini models");
        assert_eq!(window["model"], "gemini");
        assert_eq!(got["limits"]["accountUrl"], "https://example.com/plans");

        let none = c
            .call(REFRESH, json!({ "provider": "test.limits/none" }))
            .await;
        assert!(none["limits"].is_null(), "{none}");

        let broken = c
            .request(REFRESH, json!({ "provider": "test.limits/broken" }))
            .await;
        assert!(broken.get("error").is_some(), "{broken}");

        let plain = c
            .request(REFRESH, json!({ "provider": "test.plain/plain" }))
            .await;
        assert!(plain.get("error").is_some(), "{plain}");
        core.stop().await;
    })
    .await;
}
