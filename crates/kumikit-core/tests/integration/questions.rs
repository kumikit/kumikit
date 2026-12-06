//! Structured questions on approvals over the protocol (ADR 0047), against the real core
//! binary and the probe provider (`kumikit:ask/questions@0.1.0`).

use std::future::Future;

use serde_json::{Value, json};

use crate::support::{Client, Core, DEADLINE, Dirs, install, kinds, probe_kkp};

async fn within<F: Future<Output = ()>>(f: F) {
    tokio::time::timeout(DEADLINE, f)
        .await
        .expect("test exceeded its deadline");
}

async fn thread(c: &mut Client, dirs: &Dirs) -> String {
    let ws = c
        .call("workspace.open", json!({ "path": dirs.workspace() }))
        .await["workspace"]["id"]
        .clone();
    let thread = c
        .call(
            "thread.create",
            json!({ "workspace": ws, "provider": "test.probe/probe", "model": "probe" }),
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
    thread
}

async fn send(c: &mut Client, thread: &str, text: &str) -> Value {
    c.call(
        "thread.send",
        json!({ "thread": thread, "input": { "text": text } }),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn questions_round_trip_through_core_and_wasm_provider() {
    within(async {
        let dirs = Dirs::new();
        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &probe_kkp(&dirs)).await;

        let thread = thread(&mut c, &dirs).await;
        send(&mut c, &thread, "ask").await;
        let events = c.events_until("approval.requested").await;
        let approval = &events.last().unwrap()["data"]["approval"];
        let id = approval["id"].as_str().unwrap().to_owned();
        assert_eq!(approval["questions"].as_array().unwrap().len(), 2);
        assert_eq!(approval["questions"][0]["id"], "auth");
        assert_eq!(approval["questions"][1]["multiSelect"], true);

        // Answering without answers is refused and leaves the approval open.
        let bad = c
            .request(
                "thread.respondApproval",
                json!({ "approval": id, "decision": "allow" }),
            )
            .await;
        assert_eq!(bad["error"]["data"]["code"], "invalid_params", "{bad}");

        // Answering with `allow_always` is refused.
        let always = c
            .request(
                "thread.respondApproval",
                json!({
                    "approval": id,
                    "decision": "allow_always",
                    "answers": [
                        { "question": "auth", "values": ["OAuth"] },
                        { "question": "scopes", "values": ["read"] }
                    ]
                }),
            )
            .await;
        assert_eq!(
            always["error"]["data"]["code"], "invalid_params",
            "{always}"
        );

        // Valid answers resolve the approval and reach the WASM guest.
        let answers = json!([
            { "question": "auth", "values": ["OAuth"] },
            { "question": "scopes", "values": ["read", "custom-scope"] }
        ]);
        c.call(
            "thread.respondApproval",
            json!({ "approval": id, "decision": "allow", "answers": answers }),
        )
        .await;

        let rest = c.events_until("turn.ended").await;
        assert_eq!(
            kinds(&rest),
            ["approval.resolved", "text.done", "turn.ended"]
        );
        assert_eq!(rest[0]["data"]["decision"], "allow");
        assert_eq!(rest[0]["data"]["answers"], answers);
        assert_eq!(
            rest[1]["data"]["text"],
            "answered: auth=OAuth;scopes=read,custom-scope"
        );
        assert_eq!(rest[2]["data"]["outcome"], "done");
        core.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn questions_can_be_declined_or_cancelled_and_empty_is_refused() {
    within(async {
        let dirs = Dirs::new();
        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &probe_kkp(&dirs)).await;

        let thread = thread(&mut c, &dirs).await;

        // Decline path.
        send(&mut c, &thread, "ask").await;
        let events = c.events_until("approval.requested").await;
        let id = events.last().unwrap()["data"]["approval"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        c.call(
            "thread.respondApproval",
            json!({ "approval": id, "decision": "deny" }),
        )
        .await;
        let rest = c.events_until("turn.ended").await;
        assert_eq!(
            kinds(&rest),
            ["approval.resolved", "text.done", "turn.ended"]
        );
        assert_eq!(rest[0]["data"]["decision"], "deny");
        assert!(rest[0]["data"].get("answers").is_none());
        assert_eq!(rest[1]["data"]["text"], "declined");
        assert_eq!(rest[2]["data"]["outcome"], "done");

        // Cancel path.
        send(&mut c, &thread, "ask").await;
        c.events_until("approval.requested").await;
        c.call("thread.cancel", json!({ "thread": thread })).await;
        let rest = c.events_until("turn.ended").await;
        assert_eq!(kinds(&rest), ["approval.resolved", "turn.ended"]);
        assert_eq!(rest[0]["data"]["decision"], "cancelled");
        assert_eq!(rest[1]["data"]["outcome"], "cancelled");

        // Empty question list fails the turn with an error from the host.
        send(&mut c, &thread, "ask-empty").await;
        let rest = c.events_until("turn.ended").await;
        assert_eq!(rest.last().unwrap()["data"]["outcome"], "failed");
        core.stop().await;
    })
    .await;
}
