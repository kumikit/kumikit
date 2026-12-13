//! Client tools (`docs/spec/03-kernel.md#client-tools`, ADR 0051): agent tools that a
//! client's UI plugins serve. Each client connection registers its list and reports which
//! thread it shows; a call goes to the connection that registered the tool and focused
//! the calling thread most recently, and waits for its answer, the turn's end, or 60 s.
//!
//! The kernel holds the routing only. The core's gateway lists these tools next to core
//! plugins' tools and runs the usual checks (schema, approvals, events, limits) before it
//! calls [`Kernel::client_tool_call`].

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use kumikit_protocol::methods::{
    ClientTool, ToolClientCallParams, ToolClientCancelParams, ToolContent,
};
use kumikit_protocol::model::{ThreadId, TurnId, WorkspaceId};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};

use crate::kernel::{Kernel, lock};

/// How long a client has to answer a call.
pub const CALL_TIME: Duration = Duration::from_secs(60);

/// Threads one connection remembers having focused; the oldest is forgotten first.
const FOCUS_MEMORY: usize = 256;

/// What the kernel sends a client connection; the core turns these into notifications.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientMessage {
    /// `tool.client.call`.
    Call(ToolClientCallParams),
    /// `tool.client.cancel`.
    Cancel(ToolClientCancelParams),
}

/// A client tool call the gateway has checked and is ready to send.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientCall {
    /// The calling agent's thread.
    pub thread: ThreadId,
    /// Its workspace.
    pub workspace: WorkspaceId,
    /// The running turn the call belongs to; it ends with it.
    pub turn: TurnId,
    /// The UI plugin serving the tool.
    pub plugin: String,
    /// The tool's name within the plugin.
    pub tool: String,
    /// What the agent sees as the tool's name, for messages.
    pub display: String,
    /// The input, already checked against the schema.
    pub input: Value,
}

type Answer = Result<Vec<ToolContent>, String>;

struct Conn {
    sink: mpsc::UnboundedSender<ClientMessage>,
    tools: Vec<ClientTool>,
    /// Thread → the focus sequence number of its latest focus on this connection.
    focus: HashMap<ThreadId, u64>,
}

struct Pending {
    conn: u64,
    turn: TurnId,
    tx: oneshot::Sender<Answer>,
}

#[derive(Default)]
struct Inner {
    conns: BTreeMap<u64, Conn>,
    calls: HashMap<String, Pending>,
}

pub(crate) struct State {
    next_conn: AtomicU64,
    next_call: AtomicU64,
    focus_seq: AtomicU64,
    inner: Mutex<Inner>,
    changes: watch::Sender<u64>,
}

impl Default for State {
    fn default() -> Self {
        State {
            next_conn: AtomicU64::new(1),
            next_call: AtomicU64::new(1),
            focus_seq: AtomicU64::new(1),
            inner: Mutex::new(Inner::default()),
            changes: watch::channel(0).0,
        }
    }
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let inner = lock(&self.inner);
        f.debug_struct("client_tools::State")
            .field("connections", &inner.conns.len())
            .field("calls", &inner.calls.len())
            .finish_non_exhaustive()
    }
}

impl State {
    fn changed(&self) {
        self.changes.send_modify(|n| *n = n.wrapping_add(1));
    }
}

/// One client connection's part in client tools. Dropping it unregisters the
/// connection's tools and fails its calls in flight.
#[derive(Debug)]
pub struct ClientConnection {
    kernel: Kernel,
    id: u64,
}

impl ClientConnection {
    /// Replaces this connection's tools (`tool.client.register`).
    pub fn register(&self, tools: Vec<ClientTool>) {
        let state = self.kernel.client_state();
        let changed = {
            let mut inner = lock(&state.inner);
            match inner.conns.get_mut(&self.id) {
                Some(c) if c.tools != tools => {
                    c.tools = tools;
                    true
                }
                _ => false,
            }
        };
        if changed {
            state.changed();
        }
    }

    /// Records that this connection now shows `thread` (`client.focus`); `None` (another
    /// kind of tab) changes nothing.
    pub fn focus(&self, thread: Option<ThreadId>) {
        let Some(thread) = thread else {
            return;
        };
        let state = self.kernel.client_state();
        let seq = state.focus_seq.fetch_add(1, Ordering::Relaxed);
        let mut inner = lock(&state.inner);
        if let Some(c) = inner.conns.get_mut(&self.id) {
            c.focus.insert(thread, seq);
            if c.focus.len() > FOCUS_MEMORY
                && let Some(oldest) = c
                    .focus
                    .iter()
                    .min_by_key(|(_, s)| **s)
                    .map(|(t, _)| t.clone())
            {
                c.focus.remove(&oldest);
            }
        }
    }

    /// Hands a `tool.client.result` to the waiting call. False when no call by that id
    /// waits for this connection (it timed out, its turn ended, or it is another's).
    pub fn result(&self, id: &str, answer: Answer) -> bool {
        let state = self.kernel.client_state();
        let pending = {
            let mut inner = lock(&state.inner);
            match inner.calls.get(id) {
                Some(p) if p.conn == self.id => inner.calls.remove(id),
                _ => None,
            }
        };
        match pending {
            Some(p) => {
                let _ = p.tx.send(answer);
                true
            }
            None => false,
        }
    }
}

impl Drop for ClientConnection {
    fn drop(&mut self) {
        let state = self.kernel.client_state();
        let (had_tools, orphans) = {
            let mut inner = lock(&state.inner);
            let had_tools = inner
                .conns
                .remove(&self.id)
                .is_some_and(|c| !c.tools.is_empty());
            let ids: Vec<String> = inner
                .calls
                .iter()
                .filter(|(_, p)| p.conn == self.id)
                .map(|(id, _)| id.clone())
                .collect();
            let orphans: Vec<Pending> =
                ids.iter().filter_map(|id| inner.calls.remove(id)).collect();
            (had_tools, orphans)
        };
        for p in orphans {
            let _ =
                p.tx.send(Err("the Kumikit window serving this tool closed".into()));
        }
        if had_tools {
            state.changed();
        }
    }
}

/// Removes a call that is no longer awaited and tells its connection to stop.
struct CallGuard<'a> {
    state: &'a State,
    id: String,
}

impl Drop for CallGuard<'_> {
    fn drop(&mut self) {
        let mut inner = lock(&self.state.inner);
        if let Some(p) = inner.calls.remove(&self.id)
            && let Some(c) = inner.conns.get(&p.conn)
        {
            let _ = c.sink.send(ClientMessage::Cancel(ToolClientCancelParams {
                id: self.id.clone(),
            }));
        }
    }
}

impl Kernel {
    fn client_state(&self) -> &State {
        &self.inner.client_tools
    }

    /// A new client connection; `sink` receives the calls routed to it.
    pub fn client_connect(&self, sink: mpsc::UnboundedSender<ClientMessage>) -> ClientConnection {
        let state = self.client_state();
        let id = state.next_conn.fetch_add(1, Ordering::Relaxed);
        lock(&state.inner).conns.insert(
            id,
            Conn {
                sink,
                tools: Vec::new(),
                focus: HashMap::new(),
            },
        );
        ClientConnection {
            kernel: self.clone(),
            id,
        }
    }

    /// Every tool some connection serves, once per plugin and name (the earliest
    /// connection's description wins).
    pub fn client_tools(&self) -> Vec<ClientTool> {
        let inner = lock(&self.client_state().inner);
        let mut out: Vec<ClientTool> = Vec::new();
        for c in inner.conns.values() {
            for t in &c.tools {
                if !out.iter().any(|o| o.plugin == t.plugin && o.name == t.name) {
                    out.push(t.clone());
                }
            }
        }
        out
    }

    /// Changes whenever the set of client tools may have changed.
    pub fn client_tool_changes(&self) -> watch::Receiver<u64> {
        self.client_state().changes.subscribe()
    }

    /// Sends a call to the connection that registered the tool and focused the thread
    /// most recently, and waits for its answer, the end of the call's turn, or
    /// [`CALL_TIME`]. The error is a message for the agent.
    pub async fn client_tool_call(&self, call: ClientCall) -> Answer {
        let state = self.client_state();
        let id = format!("ct-{}", state.next_call.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        {
            let mut inner = lock(&state.inner);
            let chosen = inner
                .conns
                .iter()
                .filter(|(_, c)| {
                    c.tools
                        .iter()
                        .any(|t| t.plugin == call.plugin && t.name == call.tool)
                })
                .filter_map(|(id, c)| c.focus.get(&call.thread).map(|seq| (*seq, *id)))
                .max();
            let Some((_, conn)) = chosen else {
                return Err(format!(
                    "Open this thread in a Kumikit window to use `{}`",
                    call.display
                ));
            };
            let message = ClientMessage::Call(ToolClientCallParams {
                id: id.clone(),
                plugin: call.plugin.clone(),
                tool: call.tool.clone(),
                thread: call.thread.clone(),
                workspace: call.workspace.clone(),
                input: call.input.clone(),
            });
            let sent = inner
                .conns
                .get(&conn)
                .is_some_and(|c| c.sink.send(message).is_ok());
            if !sent {
                return Err("the Kumikit window serving this tool closed".into());
            }
            inner.calls.insert(
                id.clone(),
                Pending {
                    conn,
                    turn: call.turn.clone(),
                    tx,
                },
            );
        }
        let _guard = CallGuard {
            state,
            id: id.clone(),
        };
        match tokio::time::timeout(CALL_TIME, rx).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err("the call was abandoned".into()),
            Err(_) => Err(format!(
                "`{}` did not answer within {} s",
                call.display,
                CALL_TIME.as_secs()
            )),
        }
    }

    /// The turn ended: its client tool calls are cancelled.
    pub(crate) fn client_tools_turn_ended(&self, turn: &TurnId) {
        let state = self.client_state();
        let ended: Vec<(
            Pending,
            Option<mpsc::UnboundedSender<ClientMessage>>,
            String,
        )> = {
            let mut inner = lock(&state.inner);
            let ids: Vec<String> = inner
                .calls
                .iter()
                .filter(|(_, p)| &p.turn == turn)
                .map(|(id, _)| id.clone())
                .collect();
            ids.into_iter()
                .filter_map(|id| {
                    let p = inner.calls.remove(&id)?;
                    let sink = inner.conns.get(&p.conn).map(|c| c.sink.clone());
                    Some((p, sink, id))
                })
                .collect()
        };
        for (p, sink, id) in ended {
            if let Some(sink) = sink {
                let _ = sink.send(ClientMessage::Cancel(ToolClientCancelParams { id }));
            }
            let _ =
                p.tx.send(Err("the turn ended before the tool answered".into()));
        }
    }
}

#[cfg(test)]
mod tests;
