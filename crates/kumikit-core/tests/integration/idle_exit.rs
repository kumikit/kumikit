//! `--exit-when-idle-ms` lifecycle and clean multi-client shutdown (`docs/spec/06-client.md`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::ffi::OsStr;
use std::time::Duration;

use kumikit_protocol::PROTOCOL_VERSION;
use serde_json::json;

use crate::support::{Client, Core, DEADLINE, Dirs, PROBE, install, probe_kkp};

async fn within<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(DEADLINE, f).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn exits_when_last_client_disconnects_and_idle() {
    within(async {
        let dirs = Dirs::new();
        let (core, _) = Core::start_with_args(
            &dirs,
            None,
            &[OsStr::new("--exit-when-idle-ms"), OsStr::new("150")],
        )
        .await;
        let c = Client::hello(&dirs.address).await;
        drop(c);
        assert!(core.wait().await, "core should exit cleanly when idle");
        // Data-directory lock is released on exit.
        kumikit_core::lock::DataDirLock::acquire(&dirs.data()).unwrap();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stays_alive_while_another_client_is_connected_then_exits() {
    within(async {
        let dirs = Dirs::new();
        let (core, _) = Core::start_with_args(
            &dirs,
            None,
            &[OsStr::new("--exit-when-idle-ms"), OsStr::new("150")],
        )
        .await;
        let a = Client::hello(&dirs.address).await;
        let mut b = Client::hello(&dirs.address).await;
        // First client leaves: second client keeps the core alive past the grace period.
        drop(a);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let activity = b.call("core.activity", json!({})).await;
        assert_eq!(activity["idle"], true, "{activity}");
        // Last client leaves: core exits cleanly.
        drop(b);
        assert!(
            core.wait().await,
            "core should exit after last client leaves"
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stays_alive_while_turn_is_active_then_exits_once_finished() {
    within(async {
        let dirs = Dirs::new();
        let (core, _) = Core::start_with_args(
            &dirs,
            None,
            &[OsStr::new("--exit-when-idle-ms"), OsStr::new("150")],
        )
        .await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &probe_kkp(&dirs)).await;
        let ws = c
            .call("workspace.open", json!({ "path": dirs.workspace() }))
            .await["workspace"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let thread = c
            .call(
                "thread.create",
                json!({ "workspace": ws, "provider": PROBE, "model": "tool-approval" }),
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
            json!({ "thread": thread, "input": { "text": "hold for approval" } }),
        )
        .await;
        let events = c.events_until("approval.requested").await;
        let approval_id = events.last().unwrap()["data"]["approval"]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        // Disconnect while the turn is waiting for approval: core MUST stay alive past grace.
        drop(c);
        tokio::time::sleep(Duration::from_millis(350)).await;

        let mut c2 = Client::hello(&dirs.address).await;
        c2.call(
            "events.subscribe",
            json!({ "topic": format!("thread:{thread}"), "after": 0 }),
        )
        .await;
        c2.call(
            "thread.respondApproval",
            json!({ "approval": approval_id, "decision": "allow" }),
        )
        .await;
        c2.events_until("turn.ended").await;

        // Now idle: disconnecting lets the core exit cleanly.
        drop(c2);
        assert!(
            core.wait().await,
            "core should exit once the active turn finishes and no clients remain"
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_flag_stays_alive_after_client_disconnects() {
    within(async {
        let dirs = Dirs::new();
        let core = Core::start(&dirs).await;
        let c = Client::hello(&dirs.address).await;
        drop(c);
        tokio::time::sleep(Duration::from_millis(250)).await;
        let mut c2 = Client::hello(&dirs.address).await;
        assert_eq!(c2.call("core.shutdown", json!({})).await, json!({}));
        assert!(core.wait().await);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn core_shutdown_closes_other_connected_clients() {
    within(async {
        let dirs = Dirs::new();
        let core = Core::start(&dirs).await;
        let _observer_client = Client::hello(&dirs.address).await;
        // Connect a raw second client so we can assert it observes EOF when another client
        // calls `core.shutdown`.
        let stream = kumikit_core::transport::connect(&dirs.address)
            .await
            .unwrap();
        let (read, mut write) = tokio::io::split(stream);
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let hello = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "core.hello",
            "params": { "protocol": PROTOCOL_VERSION.to_string(), "client": { "name": "observer", "version": "0" } }
        });
        write
            .write_all(format!("{hello}\n").as_bytes())
            .await
            .unwrap();
        let mut lines = BufReader::new(read).lines();
        assert!(lines.next_line().await.unwrap().is_some());

        let mut stopper = Client::hello(&dirs.address).await;
        assert_eq!(stopper.call("core.shutdown", json!({})).await, json!({}));
        drop(stopper);

        // The other open connection must be closed promptly by the core without waiting
        // for the client to disconnect first.
        let next = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .expect("other client closed promptly")
            .unwrap();
        assert!(next.is_none(), "expected EOF on other client, got {next:?}");
        drop(_observer_client);
        assert!(core.wait().await);
    })
    .await;
}
