//! Client tool routing with fake connections (ADR 0051). Calls are made on a running
//! kernel without a provider: the turn id is only a label here; ending a turn is covered
//! in `turns/tests.rs`.

use std::sync::Arc;

use kumikit_protocol::methods::{ClientTool, ToolContent, ToolEffect};
use kumikit_protocol::model::{ThreadId, TurnId, WorkspaceId};
use serde_json::json;
use tokio::sync::mpsc;

use super::{CALL_TIME, ClientCall, ClientConnection, ClientMessage};
use crate::clock::{SequentialIds, StepClock};
use crate::{Kernel, KernelConfig};

async fn kernel() -> (tempfile::TempDir, Kernel) {
    let dir = tempfile::tempdir().unwrap();
    let config = KernelConfig {
        clock: Arc::new(StepClock::default()),
        ids: Arc::new(SequentialIds::new("ID")),
        ..KernelConfig::new(dir.path().join("core.sqlite"))
    };
    let kernel = Kernel::open(config).await.unwrap();
    (dir, kernel)
}

fn tool(name: &str) -> ClientTool {
    ClientTool {
        plugin: "acme.browser".into(),
        name: name.into(),
        title: None,
        description: format!("{name} the page"),
        input_schema: json!({ "type": "object" }),
        effect: ToolEffect::Read,
    }
}

/// A fake client connection: its handle and what the kernel sent it.
struct Fake {
    conn: ClientConnection,
    rx: mpsc::UnboundedReceiver<ClientMessage>,
}

fn connect(k: &Kernel, tools: &[&str]) -> Fake {
    let (tx, rx) = mpsc::unbounded_channel();
    let conn = k.client_connect(tx);
    conn.register(tools.iter().map(|t| tool(t)).collect());
    Fake { conn, rx }
}

fn call(thread: &str, name: &str) -> ClientCall {
    ClientCall {
        thread: ThreadId(thread.into()),
        workspace: WorkspaceId("W".into()),
        turn: TurnId(format!("turn-{thread}")),
        plugin: "acme.browser".into(),
        tool: name.into(),
        display: format!("acme_browser__{name}"),
        input: json!({}),
    }
}

fn text(t: &str) -> Vec<ToolContent> {
    vec![ToolContent::Text { text: t.into() }]
}

/// Waits for the next message sent to `fake`, which must be a call; returns its id.
async fn next_call(fake: &mut Fake) -> String {
    match fake.rx.recv().await {
        Some(ClientMessage::Call(c)) => c.id,
        other => panic!("expected a call, got {other:?}"),
    }
}

#[tokio::test]
async fn the_connection_that_focused_the_thread_last_serves_the_call() {
    let (_dir, k) = kernel().await;
    let mut a = connect(&k, &["read"]);
    let mut b = connect(&k, &["read"]);
    a.conn.focus(Some(ThreadId("T".into())));
    b.conn.focus(Some(ThreadId("T".into())));
    // A later focus of another thread on `b` does not make `a` more recent for T.
    b.conn.focus(Some(ThreadId("U".into())));
    b.conn.focus(None);

    let k2 = k.clone();
    let pending = tokio::spawn(async move { k2.client_tool_call(call("T", "read")).await });
    let id = next_call(&mut b).await;
    assert!(
        a.rx.try_recv().is_err(),
        "only one connection gets the call"
    );
    assert!(
        !a.conn.result(&id, Ok(text("wrong"))),
        "another connection cannot answer"
    );
    assert!(b.conn.result(&id, Ok(text("page"))));
    assert_eq!(pending.await.unwrap(), Ok(text("page")));
    assert!(
        !b.conn.result(&id, Ok(text("again"))),
        "a call is answered once"
    );

    // When `a` focuses T again it is the latest.
    a.conn.focus(Some(ThreadId("T".into())));
    let k2 = k.clone();
    let pending = tokio::spawn(async move { k2.client_tool_call(call("T", "read")).await });
    let id = next_call(&mut a).await;
    assert!(a.conn.result(&id, Err("no element".into())));
    assert_eq!(pending.await.unwrap(), Err("no element".into()));
}

#[tokio::test]
async fn no_focus_or_no_tool_is_an_error_for_the_agent() {
    let (_dir, k) = kernel().await;
    let mut a = connect(&k, &["read"]);
    a.conn.focus(Some(ThreadId("U".into())));
    let err = k.client_tool_call(call("T", "read")).await.unwrap_err();
    assert_eq!(
        err,
        "Open this thread in a Kumikit window to use `acme_browser__read`"
    );
    // A connection that focused the thread but does not serve the tool is not asked.
    a.conn.focus(Some(ThreadId("T".into())));
    assert!(k.client_tool_call(call("T", "click")).await.is_err());
    assert!(a.rx.try_recv().is_err());
}

#[tokio::test]
async fn disconnecting_unregisters_and_fails_calls_in_flight() {
    let (_dir, k) = kernel().await;
    let mut changes = k.client_tool_changes();
    changes.mark_unchanged();
    let mut a = connect(&k, &["read", "click"]);
    assert!(changes.has_changed().unwrap());
    changes.mark_unchanged();
    let names: Vec<String> = k.client_tools().into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["read", "click"]);

    // Registering the same list again is no change.
    a.conn.register(vec![tool("read"), tool("click")]);
    assert!(!changes.has_changed().unwrap());

    a.conn.focus(Some(ThreadId("T".into())));
    let k2 = k.clone();
    let pending = tokio::spawn(async move { k2.client_tool_call(call("T", "read")).await });
    next_call(&mut a).await;
    drop(a);
    assert_eq!(
        pending.await.unwrap(),
        Err("the Kumikit window serving this tool closed".into())
    );
    assert!(k.client_tools().is_empty());
    assert!(changes.has_changed().unwrap());
}

#[tokio::test]
async fn two_connections_with_the_same_tool_list_it_once() {
    let (_dir, k) = kernel().await;
    let _a = connect(&k, &["read"]);
    let b = connect(&k, &["read", "type"]);
    let names: Vec<String> = k.client_tools().into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["read", "type"]);
    b.conn.register(Vec::new());
    let names: Vec<String> = k.client_tools().into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["read"]);
}

#[tokio::test(start_paused = true)]
async fn a_call_times_out_after_a_minute_and_is_cancelled() {
    let (_dir, k) = kernel().await;
    let mut a = connect(&k, &["read"]);
    a.conn.focus(Some(ThreadId("T".into())));
    let k2 = k.clone();
    let pending = tokio::spawn(async move { k2.client_tool_call(call("T", "read")).await });
    let id = next_call(&mut a).await;
    // The paused clock jumps ahead when every task waits: just short of the limit first.
    tokio::time::sleep(CALL_TIME - std::time::Duration::from_millis(1)).await;
    assert!(!pending.is_finished());
    let err = pending.await.unwrap().unwrap_err();
    assert_eq!(err, "`acme_browser__read` did not answer within 60 s");
    match a.rx.recv().await {
        Some(ClientMessage::Cancel(c)) => assert_eq!(c.id, id),
        other => panic!("expected a cancel, got {other:?}"),
    }
    assert!(
        !a.conn.result(&id, Ok(text("late"))),
        "a late answer is refused"
    );
}

#[tokio::test]
async fn ending_the_turn_cancels_its_calls() {
    let (_dir, k) = kernel().await;
    let mut a = connect(&k, &["read"]);
    a.conn.focus(Some(ThreadId("T".into())));
    a.conn.focus(Some(ThreadId("U".into())));
    let (k1, k2) = (k.clone(), k.clone());
    let on_t = tokio::spawn(async move { k1.client_tool_call(call("T", "read")).await });
    let t_id = next_call(&mut a).await;
    let on_u = tokio::spawn(async move { k2.client_tool_call(call("U", "read")).await });
    let u_id = next_call(&mut a).await;

    k.client_tools_turn_ended(&TurnId("turn-T".into()));
    assert_eq!(
        on_t.await.unwrap(),
        Err("the turn ended before the tool answered".into())
    );
    match a.rx.recv().await {
        Some(ClientMessage::Cancel(c)) => assert_eq!(c.id, t_id),
        other => panic!("expected a cancel, got {other:?}"),
    }
    // The other turn's call is untouched.
    assert!(a.conn.result(&u_id, Ok(text("u"))));
    assert_eq!(on_u.await.unwrap(), Ok(text("u")));
}
