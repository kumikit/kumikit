//! One client connection: newline-delimited JSON-RPC 2.0 over any byte stream
//! (`docs/spec/02-protocol.md`). Transport-independent, so tests drive it in memory.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use kumikit_kernel::process::{ProcessError, PtySession, PtySessionInfo, PtyStreamEvent};
use kumikit_kernel::{Kernel, KernelError, ThreadSubscription};
use kumikit_plugin_host::lifecycle::PluginHost;
use kumikit_plugin_host::manifest::Scope as ManifestScope;
use kumikit_plugin_host::runtime::{ConfirmPrompt, Confirmer};
use kumikit_protocol::event::{EventNotification, ThreadChange};
use kumikit_protocol::jsonrpc::{Notification, Request, RequestId, Response};
use kumikit_protocol::methods::{
    self as m, CoreInfo, Empty, HelloResult, Method, ModelInfo, NotificationMethod,
    PluginListResult, PluginResult, PluginsChanged, ProviderListResult, ProviderModelsResult,
    SubscribeResult, ThreadCreateResult, ThreadListResult, ThreadUpdateResult, WorkspaceListResult,
    WorkspaceOpenResult,
};
use kumikit_protocol::model::WorkspaceId;
use kumikit_protocol::{ErrorCode, PROTOCOL_VERSION, ProtocolVersion, RpcError, Topic};
use kumikit_protocol::{PtyEvent, UsageEvent, WorkspaceEvent};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::messages::{Close, LineReader, LineWriter, MessageReader, MessageWriter, Received};
use tokio::sync::{Notify, broadcast, mpsc, watch};
use tokio::task::JoinHandle;

/// Longest accepted message, in bytes (`docs/spec/02-protocol.md#transports`).
pub const MAX_MESSAGE: usize = 8 * 1024 * 1024;

/// Outbound messages buffered per connection before subscriptions wait for the client.
const OUTBOUND: usize = 256;

/// Capability strings this core reports in `core.hello`.
pub const CAPABILITIES: &[&str] = &[
    "threads",
    "approvals",
    "plugins",
    "providers",
    "workspace_events",
    "secrets",
    "settings",
    "commands",
    "schedules",
    "gateway",
    "plugin_topics",
    "confirm",
    "pty",
];

/// What `core.hello` says about this core.
#[derive(Debug, Clone)]
pub struct ServerInfo {
    /// Core version.
    pub version: String,
    /// Display name, usually the host name.
    pub name: String,
    /// `linux`, `macos` or `windows`.
    pub os: String,
    /// Notified when a client asks the core to stop (`core.shutdown`), after the reply
    /// has been written.
    pub shutdown: Arc<Notify>,
    /// Number of active RPC connections (local and remote).
    pub active_clients: Arc<AtomicUsize>,
    /// Notified whenever `active_clients` changes.
    pub clients_changed: Arc<Notify>,
    /// Becomes `true` when the core is shutting down so active connections close cleanly.
    pub stop_clients: watch::Receiver<bool>,
    /// Remote access, when the core runs with `--listen`.
    pub remote: Option<Arc<crate::remote::Remote>>,
    /// Plugin registries; set by `serve` from the data directory.
    pub registry: Option<Arc<crate::registry::CoreRegistry>>,
    /// Open port proxies of every connection (ADR 0042).
    pub proxies: crate::proxy::Proxies,
    /// The core's own updates (`core.update.*`); set by `serve`.
    pub updates: Option<Arc<crate::update::CoreUpdates>>,
}

/// Who is on the other end of a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Peer {
    /// A local transport (socket, pipe, or SSH arriving on them): the core's own user.
    Local,
    /// A paired device on the remote transport, by device id.
    Device(String),
}

impl ServerInfo {
    /// Info for this process and machine.
    pub fn current() -> Self {
        ServerInfo {
            version: kumikit_protocol::APP_VERSION.to_owned(),
            name: crate::paths::host_name(),
            os: std::env::consts::OS.to_owned(),
            shutdown: Arc::new(Notify::new()),
            active_clients: Arc::new(AtomicUsize::new(0)),
            clients_changed: Arc::new(Notify::new()),
            stop_clients: watch::channel(false).1,
            remote: None,
            registry: None,
            proxies: crate::proxy::Proxies::default(),
            updates: None,
        }
    }
}

/// Resolves when the core signals active connections to close for shutdown.
pub(crate) async fn wait_shutdown(mut rx: watch::Receiver<bool>) -> Close {
    while !*rx.borrow_and_update() {
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
    Close {
        code: 1001,
        reason: "the core is shutting down".into(),
    }
}

/// Keeps `ServerInfo::active_clients` accurate across normal exit, errors, and cancellation.
struct ClientGuard {
    active: Arc<AtomicUsize>,
    changed: Arc<Notify>,
}

impl ClientGuard {
    fn enter(info: &ServerInfo) -> Self {
        info.active_clients.fetch_add(1, Ordering::AcqRel);
        info.clients_changed.notify_waiters();
        ClientGuard {
            active: Arc::clone(&info.active_clients),
            changed: Arc::clone(&info.clients_changed),
        }
    }
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
        self.changed.notify_waiters();
    }
}

/// Serves one newline-delimited connection (socket, pipe, `kumikit bridge`) until the
/// client disconnects, the stream fails, the core shuts down, or a message is too long.
pub async fn serve_connection<S>(host: PluginHost, info: Arc<ServerInfo>, stream: S)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (read, write) = tokio::io::split(stream);
    let stop = wait_shutdown(info.stop_clients.clone());
    serve_messages(
        host,
        info,
        LineReader::new(read),
        LineWriter::new(write),
        Peer::Local,
        stop,
    )
    .await;
}

/// Serves one connection over any message transport, until the client disconnects, the
/// transport fails, a message is too long or not text, or `stop` resolves (the device was
/// revoked); then the transport closes with `stop`'s reason. `stop` is polled next to
/// `reader.recv()`, so a reader whose `recv` is not cancel-safe must get a `stop` that
/// never resolves.
pub async fn serve_messages<R, W>(
    host: PluginHost,
    info: Arc<ServerInfo>,
    mut reader: R,
    writer: W,
    peer: Peer,
    stop: impl Future<Output = Close> + Send,
) where
    R: MessageReader,
    W: MessageWriter,
{
    let client_guard = ClientGuard::enter(&info);
    let (tx, rx) = mpsc::channel::<String>(OUTBOUND);
    let (close_tx, close_rx) = tokio::sync::oneshot::channel();
    let writer = tokio::spawn(writer.run(rx, close_rx));
    tokio::pin!(stop);
    let mut close_tx = Some(close_tx);
    let confirmer = Arc::new(ConnConfirmer::new(tx.clone()));
    // Client tool calls routed to this connection (ADR 0051) become notifications.
    let (client_tx, client_rx) = mpsc::unbounded_channel();
    let client = host.manager().kernel().client_connect(client_tx);
    let client_pump = tokio::spawn(pump_client_tools(client_rx, tx.clone()));
    let mut conn = Conn {
        client,
        kernel: host.manager().kernel().clone(),
        host,
        info,
        tx,
        hello: false,
        device: match peer {
            Peer::Local => None,
            Peer::Device(id) => Some(id),
        },
        stop: false,
        subs: HashMap::new(),
        deferred: None,
        plugins_watch: None,
        update_watch: None,
        plugin_changes: None,
        confirmer,
        in_flight: Vec::new(),
        proxies: Vec::new(),
    };
    let mut first = true;
    loop {
        let received = tokio::select! {
            biased;
            close = &mut stop => {
                tracing::debug!(device = ?conn.device, code = close.code, "closing the connection");
                if let Some(tx) = close_tx.take() {
                    let _ = tx.send(close);
                }
                break;
            }
            r = reader.recv() => r,
        };
        let message = match received {
            Ok(Received::Message(m)) => m,
            Ok(Received::Eof) => {
                tracing::debug!(device = ?conn.device, "the client closed the connection");
                break;
            }
            Ok(Received::Refused(why)) => {
                tracing::debug!(device = ?conn.device, why, "closing the connection");
                let err = RpcError::new(ErrorCode::InvalidRequest, why);
                let _ = conn.tx.send(encode(&Response::error(None, err))).await;
                break;
            }
            Err(e) => {
                tracing::debug!(error = %e, "connection read failed");
                break;
            }
        };
        if message.is_empty() {
            continue;
        }
        // A local connection whose first message is `gateway.attach` carries MCP from
        // then on (`docs/spec/03-kernel.md#tool-gateway`).
        if std::mem::take(&mut first)
            && let Some((id, token)) = attach_request(&message)
        {
            let session = match (&conn.device, conn.kernel.gateway_session(&token)) {
                (Some(_), _) => Err(RpcError::new(
                    ErrorCode::PermissionDenied,
                    "the tool gateway is only for local connections",
                )),
                (None, None) => Err(RpcError::new(
                    ErrorCode::Unauthenticated,
                    "this gateway token is not valid (its session ended, or it never existed)",
                )),
                (None, Some(s)) => Ok(s),
            };
            match session {
                Ok(session) => {
                    let ok = Response::success(id, Value::Object(Default::default()));
                    if conn.tx.send(encode(&ok)).await.is_ok() {
                        crate::gateway::serve(conn.host.clone(), session, reader, conn.tx.clone())
                            .await;
                    }
                }
                Err(err) => {
                    tracing::warn!(device = ?conn.device, "gateway.attach refused");
                    let _ = conn.tx.send(encode(&Response::error(Some(id), err))).await;
                }
            }
            break;
        }
        if let Some(response) = conn.handle(&message).await
            && conn.tx.send(response).await.is_err()
        {
            break;
        }
        // A subscription starts only after its result is queued, so the client sees the
        // result before any event of the topic.
        if let Some((topic, sub)) = conn.deferred.take() {
            conn.start(topic, sub);
        }
        if conn.stop {
            break;
        }
        // Likewise, plugin changes are announced only after the hello result.
        if let Some(changes) = conn.plugin_changes.take() {
            conn.plugins_watch = Some(tokio::spawn(announce_plugin_changes(
                conn.host.clone(),
                changes,
                conn.tx.clone(),
            )));
        }
    }
    conn.confirmer.cancel_all();
    client_pump.abort();
    for task in conn.in_flight.drain(..) {
        task.abort();
    }
    for (_, task) in conn.subs.drain() {
        task.abort();
    }
    if let Some(task) = conn.plugins_watch.take() {
        task.abort();
    }
    if let Some(task) = conn.update_watch.take() {
        task.abort();
    }
    // A connection's port proxies, and their tunnels, end with it.
    for id in conn.proxies.drain(..) {
        conn.info.proxies.close(&id);
    }
    let stop = conn.stop;
    let info = Arc::clone(&conn.info);
    drop(conn);
    let _ = writer.await;
    drop(client_guard);
    // Only now: the `core.shutdown` reply has been written.
    if stop {
        info.shutdown.notify_one();
    }
}

/// A subscription whose result is queued but whose events must wait for it.
enum Deferred {
    Thread(ThreadSubscription),
    Workspace(WorkspaceId, broadcast::Receiver<WorkspaceEvent>),
    Usage(broadcast::Receiver<UsageEvent>),
    Bus {
        retained: Vec<kumikit_kernel::bus::RetainedValue>,
        sub: kumikit_kernel::bus::BusSubscription,
    },
    Pty {
        session: Arc<PtySession>,
        after: u64,
    },
}

struct PendingConfirm {
    form: Option<Value>,
    tx: tokio::sync::oneshot::Sender<kumikit_plugin_host::runtime::host::ConfirmResponse>,
}

/// Routes `kumikit:host/confirm` and `events.ask` prompts to this connection and delivers
/// `confirm.respond` answers back to waiting plugin calls (ADR 0040, ADR 0052 §7).
#[derive(Debug)]
struct ConnConfirmer {
    tx: mpsc::Sender<String>,
    pending: Arc<Mutex<HashMap<String, PendingConfirm>>>,
    next_id: AtomicU64,
}

impl std::fmt::Debug for PendingConfirm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingConfirm")
            .field("has_form", &self.form.is_some())
            .finish_non_exhaustive()
    }
}

impl ConnConfirmer {
    fn new(tx: mpsc::Sender<String>) -> Self {
        ConnConfirmer {
            tx,
            pending: Arc::new(Mutex::new(HashMap::new())),
            next_id: AtomicU64::new(1),
        }
    }

    fn respond(&self, id: &str, confirmed: bool, values: Option<Value>) -> Result<(), RpcError> {
        let mut map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = map.get(id) else {
            return Err(RpcError::new(
                ErrorCode::NotFound,
                format!("no pending confirmation {id}"),
            ));
        };
        // Validate BEFORE removing so invalid values leave the prompt pending (ADR 0052 §7).
        let checked =
            kumikit_kernel::forms::check_confirm_values(entry.form.as_ref(), confirmed, values)
                .map_err(kernel_err)?;
        if let Some(removed) = map.remove(id) {
            let _ = removed
                .tx
                .send(kumikit_plugin_host::runtime::host::ConfirmResponse {
                    confirmed,
                    values: checked,
                });
        }
        Ok(())
    }

    fn cancel_all(&self) {
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }
}

impl Confirmer for ConnConfirmer {
    fn confirm(
        &self,
        prompt: ConfirmPrompt,
    ) -> Pin<
        Box<
            dyn Future<Output = Option<kumikit_plugin_host::runtime::host::ConfirmResponse>>
                + Send
                + '_,
        >,
    > {
        Box::pin(async move {
            let id = format!("cfm_{}", self.next_id.fetch_add(1, Ordering::Relaxed));
            let (ans_tx, ans_rx) = tokio::sync::oneshot::channel();
            {
                let mut map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
                map.insert(
                    id.clone(),
                    PendingConfirm {
                        form: prompt.form.clone(),
                        tx: ans_tx,
                    },
                );
            }
            struct Guard {
                pending: Arc<Mutex<HashMap<String, PendingConfirm>>>,
                id: String,
            }
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.pending
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .remove(&self.id);
                }
            }
            let _guard = Guard {
                pending: Arc::clone(&self.pending),
                id: id.clone(),
            };
            let req = m::ConfirmRequest {
                id,
                plugin: prompt.plugin,
                summary: prompt.summary,
                detail: prompt.detail,
                form: prompt.form,
            };
            let params = serde_json::to_value(req).ok()?;
            let line = encode(&Notification::new(m::ConfirmRequested::NAME, params));
            if self.tx.send(line).await.is_err() {
                return None;
            }
            ans_rx.await.ok()
        })
    }
}

struct Conn {
    /// This connection's client tools and focus (ADR 0051); dropped with it.
    client: kumikit_kernel::client_tools::ClientConnection,
    kernel: Kernel,
    host: PluginHost,
    info: Arc<ServerInfo>,
    tx: mpsc::Sender<String>,
    hello: bool,
    /// The paired device on a remote connection; `None` on local ones.
    device: Option<String>,
    /// Set by `core.shutdown`: close this connection, then stop the core.
    stop: bool,
    subs: HashMap<String, JoinHandle<()>>,
    deferred: Option<(String, Deferred)>,
    /// Sends `core.pluginsChanged`; started after `core.hello`.
    plugins_watch: Option<JoinHandle<()>>,
    /// Forwards `core.update.progress`; started after `core.hello`.
    update_watch: Option<JoinHandle<()>>,
    /// Taken in `core.hello` before its plugin list is built, so no change between the
    /// two can be missed; handed to `plugins_watch` once the result is queued.
    plugin_changes: Option<watch::Receiver<u64>>,
    /// Pending `confirm.requested` prompts on this connection.
    confirmer: Arc<ConnConfirmer>,
    /// Concurrent plugin method / command calls that may await `confirm.respond`.
    in_flight: Vec<JoinHandle<()>>,
    /// Port proxies this connection opened; closed with it.
    proxies: Vec<String>,
}

/// Sends `tool.client.call` and `tool.client.cancel` for the calls the kernel routes to
/// this connection.
async fn pump_client_tools(
    mut rx: mpsc::UnboundedReceiver<kumikit_kernel::client_tools::ClientMessage>,
    tx: mpsc::Sender<String>,
) {
    use kumikit_kernel::client_tools::ClientMessage;
    while let Some(message) = rx.recv().await {
        let note = match message {
            ClientMessage::Call(p) => {
                serde_json::to_value(p).map(|v| Notification::new(m::ToolClientCall::NAME, v))
            }
            ClientMessage::Cancel(p) => {
                serde_json::to_value(p).map(|v| Notification::new(m::ToolClientCancel::NAME, v))
            }
        };
        let Ok(note) = note else { continue };
        if tx.send(encode(&note)).await.is_err() {
            return;
        }
    }
}

/// Sends `core.update.progress` to this connection.
async fn forward_update_progress(
    mut rx: broadcast::Receiver<m::CoreUpdateProgressParams>,
    tx: mpsc::Sender<String>,
) {
    loop {
        let progress = match rx.recv().await {
            Ok(p) => p,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let Ok(params) = serde_json::to_value(progress) else {
            continue;
        };
        let note = Notification::new(m::CoreUpdateProgress::NAME, params);
        if tx.send(encode(&note)).await.is_err() {
            return;
        }
    }
}

/// Serves `core.update.check` and `core.update.apply` on their own task (they download).
/// After a successful apply the reply is queued first, then the core stops and restarts
/// into the new binary; every connection closes and clients reconnect.
async fn run_update_call(
    kernel: &Kernel,
    info: &ServerInfo,
    local: bool,
    method: &str,
    params: Option<Value>,
    id: RequestId,
    tx: &mpsc::Sender<String>,
) {
    let Some(updates) = info.updates.clone() else {
        let err = RpcError::new(ErrorCode::Unsupported, "this core does not update itself");
        let _ = tx.send(encode(&Response::error(Some(id), err))).await;
        return;
    };
    let response = if method == m::CoreUpdateCheck::NAME {
        match parse::<m::CoreUpdateCheck>(params) {
            Ok(p) => match updates.check(&p, local).await {
                Ok(r) => reply::<m::CoreUpdateCheck>(r),
                Err(e) => Err(e.into()),
            },
            Err(e) => Err(e),
        }
    } else {
        let p = match parse::<m::CoreUpdateApply>(params) {
            Ok(p) => p,
            Err(e) => {
                let _ = tx.send(encode(&Response::error(Some(id), e))).await;
                return;
            }
        };
        let activity = || async {
            kernel
                .activity()
                .await
                .map_err(|e| crate::update::UpdateError::new(ErrorCode::Internal, e.to_string()))
        };
        match updates.apply(&p, local, activity).await {
            Ok(exe) => {
                let version = kumikit_registry::release::normalize_version(&p.version).to_owned();
                tracing::info!(version = %version, "core updated; restarting");
                updates.restarting(exe, &version);
                let ok = reply::<m::CoreUpdateApply>(m::CoreUpdateApplyResult { version });
                let response = match ok {
                    Ok(result) => Response::success(id, result),
                    Err(err) => Response::error(Some(id), err),
                };
                let _ = tx.send(encode(&response)).await;
                info.shutdown.notify_one();
                return;
            }
            Err(e) => Err(e.into()),
        }
    };
    let response = match response {
        Ok(result) => Response::success(id, result),
        Err(err) => Response::error(Some(id), err),
    };
    let _ = tx.send(encode(&response)).await;
}

/// Checks a `tool.client.register` list: names, MCP name length, schemas, sizes.
fn check_client_tools(tools: &[m::ClientTool]) -> Result<(), RpcError> {
    const MAX_TOOLS: usize = 256;
    const MAX_SCHEMA: usize = 64 * 1024;
    let mut problems = Vec::new();
    if tools.len() > MAX_TOOLS {
        problems.push(format!("at most {MAX_TOOLS} tools"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for t in tools {
        let mcp = kumikit_plugin_host::manifest::mcp_tool_name(&t.plugin, &t.name);
        if !kumikit_plugin_host::manifest::is_plugin_id(&t.plugin) {
            problems.push(format!("`{}` is not a plugin id", t.plugin));
        }
        if !kumikit_plugin_host::manifest::is_tool_name(&t.name) {
            problems.push(format!(
                "tool name `{}` is not valid ([a-z0-9_], at most 32)",
                t.name
            ));
        }
        if mcp.len() > 64 {
            problems.push(format!(
                "tool `{mcp}`: its MCP name is longer than 64 characters"
            ));
        }
        if !seen.insert(mcp.clone()) {
            problems.push(format!("tool `{mcp}` appears twice"));
        }
        if t.description.trim().is_empty() || t.description.len() > 4096 {
            problems.push(format!("tool `{mcp}` needs a description of at most 4 KiB"));
        }
        if t.input_schema.to_string().len() > MAX_SCHEMA {
            problems.push(format!(
                "tool `{mcp}`: its input schema is larger than 64 KiB"
            ));
        } else if !t.input_schema.is_object() || jsonschema::validator_for(&t.input_schema).is_err()
        {
            problems.push(format!(
                "tool `{mcp}`: its input schema is not a valid JSON Schema"
            ));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(RpcError::new(ErrorCode::InvalidParams, problems.join("; ")))
    }
}

/// Sends `core.pluginsChanged` whenever the enabled plugins change, until the
/// connection closes.
async fn announce_plugin_changes(
    host: PluginHost,
    mut changes: watch::Receiver<u64>,
    tx: mpsc::Sender<String>,
) {
    while changes.changed().await.is_ok() {
        let params = PluginsChanged {
            plugins: crate::plugins::infos(&host),
        };
        let params = match serde_json::to_value(params) {
            Ok(v) => v,
            Err(e) => {
                tracing::error!(error = %e, "failed to encode core.pluginsChanged");
                continue;
            }
        };
        let note = Notification::new(m::CorePluginsChanged::NAME, params);
        if tx.send(encode(&note)).await.is_err() {
            return;
        }
    }
}

fn encode<T: serde::Serialize>(value: &T) -> String {
    // Protocol types serialize infallibly (no maps with non-string keys, no custom
    // serializers that fail); keep the connection alive with an error line if one ever
    // does.
    serde_json::to_string(value).unwrap_or_else(|e| {
        tracing::error!(error = %e, "failed to encode a message");
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32000,"message":"encoding failed","data":{"code":"internal"}}}"#.to_owned()
    })
}

fn kernel_err(e: KernelError) -> RpcError {
    if let KernelError::ConflictWithFiles { message, conflicts } = e {
        return RpcError::with_conflicts(ErrorCode::Conflict, message, conflicts);
    }
    if e.code() == ErrorCode::Internal {
        tracing::error!(error = %e, "request failed");
    }
    RpcError::new(e.code(), e.to_string())
}

/// A kernel device record as the protocol shows it; `current` marks the caller's own.
fn device_info(d: kumikit_kernel::devices::DeviceRecord, current: Option<&str>) -> m::Device {
    m::Device {
        current: (current == Some(d.id.as_str())).then_some(true),
        id: d.id,
        name: d.name,
        created: d.created,
        last_seen: d.last_seen,
    }
}

/// The id and token of a `gateway.attach` request; `None` for any other message.
fn attach_request(message: &[u8]) -> Option<(RequestId, String)> {
    let request: Request = serde_json::from_slice(message).ok()?;
    if request.method != m::GatewayAttach::NAME {
        return None;
    }
    let id = request.id?;
    let params: m::GatewayAttachParams = serde_json::from_value(request.params?).ok()?;
    Some((id, params.token))
}

fn check_secret_name(name: &str) -> Result<(), RpcError> {
    if kumikit_plugin_host::manifest::is_secret_name(name) {
        Ok(())
    } else {
        Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!("secret name `{name}` is not valid"),
        ))
    }
}

fn parse<M: Method>(params: Option<Value>) -> Result<M::Params, RpcError> {
    let value = params.unwrap_or_else(|| Value::Object(Default::default()));
    serde_json::from_value(value)
        .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))
}

fn reply<M: Method>(result: M::Result) -> Result<Value, RpcError> {
    serde_json::to_value(result).map_err(|e| RpcError::new(ErrorCode::Internal, e.to_string()))
}

impl Conn {
    /// The core's registries, or `unsupported` where none are configured (unit tests).
    fn registry(&self) -> Result<Arc<crate::registry::CoreRegistry>, RpcError> {
        self.info.registry.clone().ok_or_else(|| {
            RpcError::new(ErrorCode::Unsupported, "this core has no plugin registries")
        })
    }

    /// Handles one line; returns the response to send, if any.
    async fn handle(&mut self, line: &[u8]) -> Option<String> {
        let value: Value = match serde_json::from_slice(line) {
            Ok(v) => v,
            Err(e) => {
                let err = RpcError::new(ErrorCode::ParseError, e.to_string());
                return Some(encode(&Response::error(None, err)));
            }
        };
        if value.is_array() {
            let err = RpcError::new(ErrorCode::InvalidRequest, "batches are not supported");
            return Some(encode(&Response::error(None, err)));
        }
        let id: Option<RequestId> = value
            .get("id")
            .and_then(|v| serde_json::from_value(v.clone()).ok());
        let request: Request = match serde_json::from_value(value) {
            Ok(r) => r,
            Err(e) => {
                let err = RpcError::new(ErrorCode::InvalidRequest, e.to_string());
                return Some(encode(&Response::error(id, err)));
            }
        };
        // Client notifications have no id and get no response.
        let Some(id) = request.id else {
            if self.hello && request.method == m::ClientFocus::NAME {
                match request
                    .params
                    .map(serde_json::from_value::<m::ClientFocusParams>)
                {
                    Some(Ok(p)) => self.client.focus(p.thread),
                    None => self.client.focus(None),
                    Some(Err(e)) => tracing::debug!(error = %e, "a client.focus with bad params"),
                }
            }
            return None;
        };
        // Method names and timing only: params and results are never logged here.
        let started = std::time::Instant::now();
        tracing::debug!(device = ?self.device, method = %request.method, "request");
        // Plugin methods and `command.run` may call `kumikit:host/confirm`, which waits
        // for a `confirm.respond` RPC on this same connection. Run them on a spawned task
        // so the read loop stays free to receive `confirm.respond` and other requests.
        if self.hello
            && (request.method == m::CommandRun::NAME
                || request.method.contains('/')
                || request.method == m::CoreUpdateCheck::NAME
                || request.method == m::CoreUpdateApply::NAME)
        {
            self.in_flight.retain(|h| !h.is_finished());
            let kernel = self.kernel.clone();
            let host = self.host.clone();
            let tx = self.tx.clone();
            let confirmer: Arc<dyn Confirmer> = Arc::clone(&self.confirmer) as Arc<dyn Confirmer>;
            let device = self.device.clone();
            let method = request.method;
            let params = request.params;
            let info = Arc::clone(&self.info);
            let task = tokio::spawn(async move {
                if method == m::CoreUpdateCheck::NAME || method == m::CoreUpdateApply::NAME {
                    run_update_call(&kernel, &info, device.is_none(), &method, params, id, &tx)
                        .await;
                    return;
                }
                let outcome = if method == m::CommandRun::NAME {
                    run_command_call(&kernel, &host, params, Some(confirmer)).await
                } else if let Some((plugin, name)) = method.split_once('/') {
                    run_plugin_method(&kernel, &host, plugin, name, params, Some(confirmer)).await
                } else {
                    Err(RpcError::new(
                        ErrorCode::MethodNotFound,
                        format!("no method {method}"),
                    ))
                };
                let response = match outcome {
                    Ok(result) => Response::success(id, result),
                    Err(err) => Response::error(Some(id), err),
                };
                tracing::debug!(
                    device = ?device,
                    method = %method,
                    ms = started.elapsed().as_millis() as u64,
                    "answered"
                );
                let _ = tx.send(encode(&response)).await;
            });
            self.in_flight.push(task);
            return None;
        }
        let response = match self.dispatch(&request.method, request.params).await {
            Ok(result) => Response::success(id, result),
            Err(err) => Response::error(Some(id), err),
        };
        tracing::debug!(
            device = ?self.device,
            method = %request.method,
            ms = started.elapsed().as_millis() as u64,
            "answered"
        );
        Some(encode(&response))
    }

    async fn dispatch(&mut self, method: &str, params: Option<Value>) -> Result<Value, RpcError> {
        if !self.hello && method != m::CoreHello::NAME {
            return Err(RpcError::new(
                ErrorCode::HandshakeRequired,
                "call core.hello first",
            ));
        }
        let k = self.kernel.clone();
        match method {
            m::CoreHello::NAME => {
                let p = parse::<m::CoreHello>(params)?;
                let theirs = ProtocolVersion::parse(&p.protocol).ok_or_else(|| {
                    RpcError::new(ErrorCode::InvalidParams, "protocol must be MAJOR.MINOR")
                })?;
                if !PROTOCOL_VERSION.compatible_with(theirs) {
                    return Err(RpcError::new(
                        ErrorCode::ProtocolMismatch,
                        format!("core speaks protocol {PROTOCOL_VERSION}"),
                    ));
                }
                if !self.hello {
                    let mut changes = self.host.changes();
                    changes.mark_unchanged();
                    self.plugin_changes = Some(changes);
                    if let Some(updates) = &self.info.updates {
                        self.update_watch = Some(tokio::spawn(forward_update_progress(
                            updates.subscribe(),
                            self.tx.clone(),
                        )));
                    }
                }
                self.hello = true;
                tracing::debug!(client = %p.client.name, version = %p.client.version, "hello");
                reply::<m::CoreHello>(HelloResult {
                    protocol: PROTOCOL_VERSION.to_string(),
                    core: CoreInfo {
                        version: self.info.version.clone(),
                        name: self.info.name.clone(),
                        os: self.info.os.clone(),
                        // Opening the store migrated the data to exactly this schema.
                        data_schema: Some(kumikit_kernel::store::DATA_SCHEMA),
                    },
                    plugins: crate::plugins::infos(&self.host),
                    capabilities: CAPABILITIES
                        .iter()
                        .copied()
                        .chain(self.info.registry.is_some().then_some("registry"))
                        .chain(self.info.remote.is_some().then_some("devices"))
                        .chain(self.info.updates.is_some().then_some("updates"))
                        .map(str::to_owned)
                        .collect(),
                })
            }
            m::CoreActivity::NAME => {
                parse::<m::CoreActivity>(params)?;
                let activity = k.activity().await.map_err(kernel_err)?;
                reply::<m::CoreActivity>(activity)
            }
            m::CoreStats::NAME => {
                parse::<m::CoreStats>(params)?;
                let stats = k.stats().await.map_err(kernel_err)?;
                reply::<m::CoreStats>(m::CoreStatsResult {
                    memory_bytes: crate::stats::memory_bytes(),
                    database_bytes: stats.database_bytes,
                    active_turns: stats.active_turns,
                    processes: stats.processes,
                    uptime_seconds: crate::stats::uptime_seconds(),
                })
            }
            m::CoreShutdown::NAME => {
                let p = parse::<m::CoreShutdown>(params)?;
                if p.if_idle == Some(true) {
                    let activity = k.activity().await.map_err(kernel_err)?;
                    if let Some(why) = crate::update::busy(&activity) {
                        return Err(RpcError::new(
                            ErrorCode::Conflict,
                            format!("cannot shut down while {why}"),
                        ));
                    }
                }
                tracing::info!("shutdown requested by a client");
                self.stop = true;
                reply::<m::CoreShutdown>(Empty {})
            }
            m::CoreConfigGet::NAME => {
                parse::<m::CoreConfigGet>(params)?;
                let config = k.core_config().await.map_err(kernel_err)?;
                reply::<m::CoreConfigGet>(config)
            }
            m::CoreConfigSet::NAME => {
                let p = parse::<m::CoreConfigSet>(params)?;
                let config = k.set_core_config_params(p).await.map_err(kernel_err)?;
                reply::<m::CoreConfigSet>(config)
            }
            m::CoreFsList::NAME => {
                let p = parse::<m::CoreFsList>(params)?;
                let list = k
                    .fs_list(p.path.as_deref(), p.show_hidden.unwrap_or(false))
                    .await
                    .map_err(kernel_err)?;
                reply::<m::CoreFsList>(list)
            }
            m::PluginPrograms::NAME => {
                let p = parse::<m::PluginPrograms>(params)?;
                reply::<m::PluginPrograms>(self.plugin_programs(&p.plugin).await?)
            }
            m::PluginProgramsSet::NAME => {
                let p = parse::<m::PluginProgramsSet>(params)?;
                let current = self.plugin_programs(&p.plugin).await?;
                if !current.programs.iter().any(|x| x.name == p.program) {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        format!(
                            "`{}` is not in the permissions.spawn of {}",
                            p.program, p.plugin
                        ),
                    ));
                }
                k.set_program_path(&p.plugin, &p.program, p.path.as_deref())
                    .await
                    .map_err(kernel_err)?;
                reply::<m::PluginProgramsSet>(self.plugin_programs(&p.plugin).await?)
            }
            m::CoreWorktreesList::NAME => {
                parse::<m::CoreWorktreesList>(params)?;
                let list = k.list_managed_worktrees().await.map_err(kernel_err)?;
                reply::<m::CoreWorktreesList>(list)
            }
            m::CoreWorktreesDelete::NAME => {
                let p = parse::<m::CoreWorktreesDelete>(params)?;
                k.delete_managed_worktree(&p.path)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::CoreWorktreesDelete>(Empty {})
            }
            m::ProviderList::NAME => {
                parse::<m::ProviderList>(params)?;
                reply::<m::ProviderList>(ProviderListResult {
                    providers: k.provider_list(),
                })
            }
            m::UsageSummaryGet::NAME => {
                let p = parse::<m::UsageSummaryGet>(params)?;
                let summary = k.usage_summary(p).await.map_err(kernel_err)?;
                reply::<m::UsageSummaryGet>(summary)
            }
            m::ProviderModels::NAME => {
                let p = parse::<m::ProviderModels>(params)?;
                let models = k.provider_models(&p.provider).await.map_err(kernel_err)?;
                reply::<m::ProviderModels>(ProviderModelsResult {
                    models: models
                        .into_iter()
                        .map(|m| ModelInfo {
                            id: m.id,
                            label: m.label,
                            capabilities: m.capabilities,
                            options: m.options,
                        })
                        .collect(),
                })
            }
            m::WorkspaceList::NAME => {
                parse::<m::WorkspaceList>(params)?;
                let workspaces = k.workspace_list().await.map_err(kernel_err)?;
                reply::<m::WorkspaceList>(WorkspaceListResult { workspaces })
            }
            m::WorkspaceOpen::NAME => {
                let p = parse::<m::WorkspaceOpen>(params)?;
                let workspace = k.workspace_open(&p.path).await.map_err(kernel_err)?;
                reply::<m::WorkspaceOpen>(WorkspaceOpenResult { workspace })
            }
            m::WorkspaceChat::NAME => {
                parse::<m::WorkspaceChat>(params)?;
                let workspace = k.workspace_chat().await.map_err(kernel_err)?;
                reply::<m::WorkspaceChat>(WorkspaceOpenResult { workspace })
            }
            m::WorkspaceClose::NAME => {
                let p = parse::<m::WorkspaceClose>(params)?;
                k.workspace_close(&p.workspace).await.map_err(kernel_err)?;
                reply::<m::WorkspaceClose>(Empty {})
            }
            m::WorkspaceDelete::NAME => {
                let p = parse::<m::WorkspaceDelete>(params)?;
                k.workspace_delete(&p.workspace).await.map_err(kernel_err)?;
                reply::<m::WorkspaceDelete>(Empty {})
            }
            m::WorkspaceGitStatus::NAME => {
                let p = parse::<m::WorkspaceGitStatus>(params)?;
                let info = k
                    .workspace_git_status(&p.workspace, p.path.as_deref())
                    .await
                    .map_err(kernel_err)?;
                reply::<m::WorkspaceGitStatus>(info)
            }
            m::WorkspaceGitCheckout::NAME => {
                let p = parse::<m::WorkspaceGitCheckout>(params)?;
                let info = k
                    .workspace_git_checkout(&p.workspace, &p.branch, p.path.as_deref())
                    .await
                    .map_err(kernel_err)?;
                reply::<m::WorkspaceGitCheckout>(info)
            }
            m::WorkspaceGitWorktreeCreate::NAME => {
                let p = parse::<m::WorkspaceGitWorktreeCreate>(params)?;
                let created = k
                    .workspace_git_worktree_create(
                        &p.workspace,
                        &p.branch,
                        p.base_branch.as_deref(),
                    )
                    .await
                    .map_err(kernel_err)?;
                reply::<m::WorkspaceGitWorktreeCreate>(created)
            }
            m::WorkspaceGitWorktreeStatus::NAME => {
                let p = parse::<m::WorkspaceGitWorktreeStatus>(params)?;
                let status = k
                    .workspace_git_worktree_status(&p.workspace, &p.path)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::WorkspaceGitWorktreeStatus>(status)
            }
            m::WorkspaceGitMerge::NAME => {
                let p = parse::<m::WorkspaceGitMerge>(params)?;
                let merged = k
                    .workspace_git_merge(&p.workspace, &p.path)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::WorkspaceGitMerge>(merged)
            }
            m::WorkspaceGitWorktreeRemove::NAME => {
                let p = parse::<m::WorkspaceGitWorktreeRemove>(params)?;
                let removed = k
                    .workspace_git_worktree_remove(&p.workspace, &p.path, p.delete_branch)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::WorkspaceGitWorktreeRemove>(removed)
            }
            m::WorkspaceGitWorktreeRecreate::NAME => {
                let p = parse::<m::WorkspaceGitWorktreeRecreate>(params)?;
                let recreated = k
                    .workspace_git_worktree_recreate(&p.workspace, &p.thread)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::WorkspaceGitWorktreeRecreate>(recreated)
            }
            m::WorkspaceFilesList::NAME => {
                let p = parse::<m::WorkspaceFilesList>(params)?;
                let (files, truncated) = k
                    .workspace_files_list(
                        &p.workspace,
                        p.path.as_deref(),
                        p.query.as_deref(),
                        p.limit,
                    )
                    .await
                    .map_err(kernel_err)?;
                reply::<m::WorkspaceFilesList>(m::WorkspaceFilesListResult { files, truncated })
            }
            m::ThreadList::NAME => {
                let p = parse::<m::ThreadList>(params)?;
                let threads = k
                    .thread_list_opts(
                        &p.workspace,
                        p.include_archived.unwrap_or(false),
                        p.include_side.unwrap_or(false),
                    )
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ThreadList>(ThreadListResult { threads })
            }
            m::ThreadCreate::NAME => {
                let p = parse::<m::ThreadCreate>(params)?;
                let thread = k
                    .thread_create_opts(
                        &p.workspace,
                        p.provider,
                        p.model,
                        p.title,
                        p.permission_mode,
                        p.options,
                        p.worktree_path,
                        p.parent,
                        p.side.unwrap_or(false),
                    )
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ThreadCreate>(ThreadCreateResult { thread })
            }
            m::ThreadFork::NAME => {
                let p = parse::<m::ThreadFork>(params)?;
                let thread = k
                    .thread_fork(&p.thread, p.at_turn, p.before_turn, p.title)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ThreadFork>(ThreadCreateResult { thread })
            }
            m::ThreadUpdate::NAME => {
                let p = parse::<m::ThreadUpdate>(params)?;
                let thread = k
                    .thread_update_with_detach(
                        &p.thread,
                        p.provider,
                        p.model,
                        p.permission_mode,
                        p.title,
                        p.handoff,
                        p.options,
                        p.detach_worktree,
                    )
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ThreadUpdate>(ThreadUpdateResult { thread })
            }
            m::ThreadGet::NAME => {
                let p = parse::<m::ThreadGet>(params)?;
                let snapshot = k.thread_get(&p.thread).await.map_err(kernel_err)?;
                reply::<m::ThreadGet>(snapshot)
            }
            m::ThreadEvents::NAME => {
                let p = parse::<m::ThreadEvents>(params)?;
                let limit = p.limit.map(|n| (n as usize).min(200)).unwrap_or(200);
                let stored = k
                    .thread_read_events(&p.thread, p.after, limit)
                    .await
                    .map_err(kernel_err)?;
                let events = stored
                    .into_iter()
                    .map(|e| m::ThreadEventRecord {
                        seq: e.seq,
                        time: e.time,
                        event: e.event,
                    })
                    .collect();
                reply::<m::ThreadEvents>(m::ThreadEventsResult { events })
            }
            m::ThreadSuggestTitle::NAME => {
                let p = parse::<m::ThreadSuggestTitle>(params)?;
                let updated = k
                    .thread_suggest_title(&p.thread, &p.title)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ThreadSuggestTitle>(m::ThreadSuggestTitleResult { updated })
            }
            m::ThreadSend::NAME => {
                let p = parse::<m::ThreadSend>(params)?;
                let sent = k
                    .thread_send(&p.thread, p.input)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ThreadSend>(sent)
            }
            m::ThreadCancel::NAME => {
                let p = parse::<m::ThreadCancel>(params)?;
                k.thread_cancel(&p.thread).await.map_err(kernel_err)?;
                reply::<m::ThreadCancel>(Empty {})
            }
            m::ThreadSteer::NAME => {
                let p = parse::<m::ThreadSteer>(params)?;
                let steered = k
                    .thread_steer(&p.thread, p.input)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ThreadSteer>(steered)
            }
            m::ThreadDefer::NAME => {
                let p = parse::<m::ThreadDefer>(params)?;
                let entry = k
                    .thread_defer(&p.thread, p.input, p.trigger)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ThreadDefer>(m::QueueEntryResult { entry })
            }
            m::ThreadQueueUpdate::NAME => {
                let p = parse::<m::ThreadQueueUpdate>(params)?;
                let entry = k
                    .queue_update(&p.thread, &p.entry, p.input)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ThreadQueueUpdate>(m::QueueEntryResult { entry })
            }
            m::ThreadQueueRemove::NAME => {
                let p = parse::<m::ThreadQueueRemove>(params)?;
                k.queue_remove(&p.thread, &p.entry)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ThreadQueueRemove>(Empty {})
            }
            m::ThreadQueueMove::NAME => {
                let p = parse::<m::ThreadQueueMove>(params)?;
                k.queue_move(&p.thread, &p.entry, p.before.as_ref())
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ThreadQueueMove>(Empty {})
            }
            m::ThreadQueueSendNow::NAME => {
                let p = parse::<m::ThreadQueueSendNow>(params)?;
                let sent = k
                    .queue_send_now(&p.thread, &p.entry)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ThreadQueueSendNow>(sent)
            }
            m::ThreadQueueResume::NAME => {
                let p = parse::<m::ThreadQueueResume>(params)?;
                k.queue_resume(&p.thread).await.map_err(kernel_err)?;
                reply::<m::ThreadQueueResume>(Empty {})
            }
            m::ThreadRespondApproval::NAME => {
                let p = parse::<m::ThreadRespondApproval>(params)?;
                // Local connections have no device id.
                k.respond_approval_with_values(
                    &p.approval,
                    p.decision,
                    p.values,
                    self.device.clone(),
                )
                .await
                .map_err(kernel_err)?;
                reply::<m::ThreadRespondApproval>(Empty {})
            }
            m::ThreadArchive::NAME => {
                let p = parse::<m::ThreadArchive>(params)?;
                k.thread_archive(&p.thread).await.map_err(kernel_err)?;
                reply::<m::ThreadArchive>(Empty {})
            }
            m::ThreadUnarchive::NAME => {
                let p = parse::<m::ThreadUnarchive>(params)?;
                let thread = k.thread_unarchive(&p.thread).await.map_err(kernel_err)?;
                reply::<m::ThreadUnarchive>(ThreadUpdateResult { thread })
            }
            m::ThreadDelete::NAME => {
                let p = parse::<m::ThreadDelete>(params)?;
                k.thread_delete(&p.thread).await.map_err(kernel_err)?;
                reply::<m::ThreadDelete>(Empty {})
            }
            m::EventsSubscribe::NAME => {
                let p = parse::<m::EventsSubscribe>(params)?;
                let topic = Topic::parse(&p.topic).ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        format!("unknown topic {}", p.topic),
                    )
                })?;
                let (deferred, head) = match &topic {
                    Topic::Thread(t) => {
                        let sub = k.subscribe(t, p.after).await.map_err(kernel_err)?;
                        let head = sub.head();
                        (Deferred::Thread(sub), head)
                    }
                    Topic::Workspace(w) => {
                        if p.after != 0 {
                            return Err(RpcError::new(
                                ErrorCode::InvalidParams,
                                "workspace topics have no log; subscribe with after: 0",
                            ));
                        }
                        // Listen before checking, so no change after the result is missed.
                        let rx = k.workspace_changes();
                        k.workspace_require(w).await.map_err(kernel_err)?;
                        (Deferred::Workspace(w.clone(), rx), 0)
                    }
                    Topic::Usage => {
                        if p.after != 0 {
                            return Err(RpcError::new(
                                ErrorCode::InvalidParams,
                                "the usage topic has no log; subscribe with after: 0",
                            ));
                        }
                        (Deferred::Usage(k.usage_changes()), 0)
                    }
                    Topic::Plugin {
                        plugin,
                        name,
                        workspace,
                    } => {
                        if p.after != 0 {
                            return Err(RpcError::new(
                                ErrorCode::InvalidParams,
                                "plugin topics have no log; subscribe with after: 0",
                            ));
                        }
                        let scope = self
                            .host
                            .topic_scope(plugin, name)
                            .map_err(crate::plugins::host_err)?;
                        match (scope, workspace) {
                            (ManifestScope::Core, Some(_)) => {
                                return Err(RpcError::new(
                                    ErrorCode::InvalidParams,
                                    format!(
                                        "topic plugin:{plugin}/{name} is core-scoped; omit the workspace"
                                    ),
                                ));
                            }
                            (ManifestScope::Workspace, None) => {
                                return Err(RpcError::new(
                                    ErrorCode::InvalidParams,
                                    format!(
                                        "topic plugin:{plugin}/{name} is workspace-scoped; include the workspace id"
                                    ),
                                ));
                            }
                            _ => {}
                        }
                        if let Some(ws) = workspace {
                            k.workspace_require(ws).await.map_err(kernel_err)?;
                        }
                        let base_topic = format!("plugin:{plugin}/{name}");
                        let label = self.device.clone().unwrap_or_else(|| "local".to_owned());
                        let (retained, sub) = k
                            .bus_subscribe(&base_topic, workspace.as_ref(), label)
                            .await
                            .map_err(kernel_err)?;
                        (Deferred::Bus { retained, sub }, 0)
                    }
                    Topic::Contract {
                        contract,
                        name,
                        workspace,
                    } => {
                        if p.after != 0 {
                            return Err(RpcError::new(
                                ErrorCode::InvalidParams,
                                "contract topics have no log; subscribe with after: 0",
                            ));
                        }
                        let scope = self
                            .host
                            .contract_topic_scope(contract, name)
                            .map_err(crate::plugins::host_err)?;
                        match (scope, workspace) {
                            (Some(ManifestScope::Core), Some(_)) => {
                                return Err(RpcError::new(
                                    ErrorCode::InvalidParams,
                                    format!(
                                        "topic contract:{contract}/{name} is core-scoped; omit the workspace"
                                    ),
                                ));
                            }
                            (Some(ManifestScope::Workspace), None) => {
                                return Err(RpcError::new(
                                    ErrorCode::InvalidParams,
                                    format!(
                                        "topic contract:{contract}/{name} is workspace-scoped; include the workspace id"
                                    ),
                                ));
                            }
                            _ => {}
                        }
                        if let Some(ws) = workspace {
                            k.workspace_require(ws).await.map_err(kernel_err)?;
                        }
                        let base_topic = format!("contract:{contract}/{name}");
                        let label = self.device.clone().unwrap_or_else(|| "local".to_owned());
                        let (retained, sub) = k
                            .bus_subscribe(&base_topic, workspace.as_ref(), label)
                            .await
                            .map_err(kernel_err)?;
                        (Deferred::Bus { retained, sub }, 0)
                    }
                    Topic::Kernel(_) => {
                        return Err(RpcError::new(
                            ErrorCode::PermissionDenied,
                            "kernel topics are for plugins only",
                        ));
                    }
                    Topic::Pty(id) => {
                        self.require_pty_access().await?;
                        let session = k.supervisor().get_pty(id).ok_or_else(|| {
                            RpcError::new(
                                ErrorCode::NotFound,
                                format!("PTY session `{id}` not found"),
                            )
                        })?;
                        k.workspace_require(session.workspace())
                            .await
                            .map_err(kernel_err)?;
                        let head = session.info().last_seq;
                        (
                            Deferred::Pty {
                                session,
                                after: p.after,
                            },
                            head,
                        )
                    }
                    Topic::Reserved(name) => {
                        return Err(RpcError::new(
                            ErrorCode::Unsupported,
                            format!("topic {name} is reserved"),
                        ));
                    }
                };
                let key = topic.to_string();
                if let Some(old) = self.subs.remove(&key) {
                    old.abort();
                }
                self.deferred = Some((key, deferred));
                reply::<m::EventsSubscribe>(SubscribeResult { head })
            }
            m::EventsUnsubscribe::NAME => {
                let p = parse::<m::EventsUnsubscribe>(params)?;
                if let Some(task) = self.subs.remove(&p.topic) {
                    task.abort();
                }
                reply::<m::EventsUnsubscribe>(Empty {})
            }
            m::PluginList::NAME => {
                parse::<m::PluginList>(params)?;
                reply::<m::PluginList>(PluginListResult {
                    plugins: crate::plugins::list(&self.host).await,
                })
            }
            m::PluginInstall::NAME => {
                let p = parse::<m::PluginInstall>(params)?;
                let replace = p.replace.unwrap_or(false);
                let plugin = match (&p.path, &p.package, &p.registry) {
                    (Some(path), None, None) => {
                        crate::plugins::install(&self.host, path, replace).await?
                    }
                    (None, Some(package), None) => {
                        crate::plugins::install_package(&self.host, package, replace).await?
                    }
                    (None, None, Some(_)) if replace => {
                        return Err(RpcError::new(
                            ErrorCode::InvalidParams,
                            "replace is for path and package; use plugin.update for registry plugins",
                        ));
                    }
                    (None, None, Some(r)) => self.registry()?.install(&self.host, r).await?,
                    _ => {
                        return Err(RpcError::new(
                            ErrorCode::InvalidParams,
                            "give exactly one of path, package and registry",
                        ));
                    }
                };
                reply::<m::PluginInstall>(PluginResult { plugin })
            }
            m::PluginLogs::NAME => {
                let p = parse::<m::PluginLogs>(params)?;
                reply::<m::PluginLogs>(crate::plugins::logs(&self.host, &p.plugin, p.limit)?)
            }
            m::PluginEnable::NAME => {
                let p = parse::<m::PluginEnable>(params)?;
                let plugin = crate::plugins::enable(&self.host, &p.plugin, &p.grant).await?;
                reply::<m::PluginEnable>(PluginResult { plugin })
            }
            m::PluginDisable::NAME => {
                let p = parse::<m::PluginDisable>(params)?;
                let plugin = crate::plugins::disable(&self.host, &p.plugin).await?;
                reply::<m::PluginDisable>(PluginResult { plugin })
            }
            m::PluginUninstall::NAME => {
                let p = parse::<m::PluginUninstall>(params)?;
                self.host
                    .uninstall(&p.plugin, p.delete_data.unwrap_or(false))
                    .await
                    .map_err(crate::plugins::host_err)?;
                reply::<m::PluginUninstall>(Empty {})
            }
            m::PluginUpdates::NAME => {
                let p = parse::<m::PluginUpdates>(params)?;
                let updates = self
                    .registry()?
                    .updates(&self.host, p.refresh.unwrap_or(false))
                    .await?;
                reply::<m::PluginUpdates>(m::PluginUpdatesResult { updates })
            }
            m::PluginUpdate::NAME => {
                let p = parse::<m::PluginUpdate>(params)?;
                let plugin = self
                    .registry()?
                    .update(&self.host, &p.plugin, &p.version, p.grant.as_ref())
                    .await?;
                reply::<m::PluginUpdate>(PluginResult { plugin })
            }
            m::PluginLock::NAME => {
                parse::<m::PluginLock>(params)?;
                reply::<m::PluginLock>(m::PluginLockResult {
                    lock: self.host.manager().lock_text(),
                })
            }
            m::SecretSet::NAME => {
                let p = parse::<m::SecretSet>(params)?;
                check_secret_name(&p.name)?;
                if p.value.is_empty() {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "a secret cannot be empty",
                    ));
                }
                k.secrets()
                    .set(&p.name, &p.value)
                    .await
                    .map_err(kernel_err)?;
                tracing::info!(device = ?self.device, name = %p.name, "secret set");
                reply::<m::SecretSet>(Empty {})
            }
            m::SecretDelete::NAME => {
                let p = parse::<m::SecretDelete>(params)?;
                check_secret_name(&p.name)?;
                k.secrets().delete(&p.name).await.map_err(kernel_err)?;
                tracing::info!(device = ?self.device, name = %p.name, "secret deleted");
                reply::<m::SecretDelete>(Empty {})
            }
            m::SecretList::NAME => {
                parse::<m::SecretList>(params)?;
                let secrets = self
                    .host
                    .manager()
                    .secret_list()
                    .await
                    .map_err(crate::plugins::host_err)?
                    .into_iter()
                    .map(|(name, set, plugins)| m::SecretInfo { name, set, plugins })
                    .collect();
                reply::<m::SecretList>(m::SecretListResult { secrets })
            }
            m::SettingsSchema::NAME => {
                let p = parse::<m::SettingsSchema>(params)?;
                let schema = self
                    .host
                    .manager()
                    .settings_schema(&p.plugin)
                    .await
                    .map_err(crate::plugins::host_err)?;
                reply::<m::SettingsSchema>(m::SettingsSchemaResult { schema })
            }
            m::SettingsGet::NAME => {
                let p = parse::<m::SettingsGet>(params)?;
                let values = self
                    .host
                    .manager()
                    .settings_get(&p.plugin)
                    .await
                    .map_err(crate::plugins::host_err)?;
                reply::<m::SettingsGet>(m::SettingsGetResult { values })
            }
            m::SettingsSet::NAME => {
                let p = parse::<m::SettingsSet>(params)?;
                self.host
                    .manager()
                    .settings_set(&p.plugin, &p.values)
                    .await
                    .map_err(crate::plugins::host_err)?;
                reply::<m::SettingsSet>(Empty {})
            }
            m::RegistryList::NAME => {
                parse::<m::RegistryList>(params)?;
                let registries = self.registry()?.list().await?;
                reply::<m::RegistryList>(m::RegistryListResult { registries })
            }
            m::RegistryAdd::NAME => {
                let p = parse::<m::RegistryAdd>(params)?;
                self.registry()?.add(&p.url).await?;
                reply::<m::RegistryAdd>(Empty {})
            }
            m::RegistryRemove::NAME => {
                let p = parse::<m::RegistryRemove>(params)?;
                self.registry()?.remove(&p.url).await?;
                reply::<m::RegistryRemove>(Empty {})
            }
            m::RegistrySearch::NAME => {
                let p = parse::<m::RegistrySearch>(params)?;
                let result = self
                    .registry()?
                    .search(p.query.as_deref(), p.refresh.unwrap_or(false))
                    .await?;
                reply::<m::RegistrySearch>(result)
            }
            m::AuthPair::NAME | m::AuthToken::NAME => Err(match self.device {
                None => RpcError::new(
                    ErrorCode::Unsupported,
                    "local connections need no authentication",
                ),
                Some(_) => RpcError::new(ErrorCode::Conflict, "already authenticated"),
            }),
            m::AuthPairingCreate::NAME => {
                parse::<m::AuthPairingCreate>(params)?;
                if self.device.is_some() {
                    return Err(RpcError::new(
                        ErrorCode::PermissionDenied,
                        "pairing codes are made on the core's machine (kumikit pair)",
                    ));
                }
                let Some(remote) = &self.info.remote else {
                    return Err(RpcError::new(
                        ErrorCode::Unsupported,
                        "remote access is off; start the core with --listen",
                    ));
                };
                let code = remote
                    .create_code()
                    .map_err(|e| RpcError::new(ErrorCode::Internal, e.to_string()))?;
                reply::<m::AuthPairingCreate>(code)
            }
            m::AuthDevicesList::NAME => {
                parse::<m::AuthDevicesList>(params)?;
                let devices = k
                    .device_list()
                    .await
                    .map_err(kernel_err)?
                    .into_iter()
                    .map(|d| device_info(d, self.device.as_deref()))
                    .collect();
                reply::<m::AuthDevicesList>(m::DeviceListResult { devices })
            }
            m::AuthDevicesRevoke::NAME => {
                let p = parse::<m::AuthDevicesRevoke>(params)?;
                k.device_revoke(&p.device).await.map_err(kernel_err)?;
                reply::<m::AuthDevicesRevoke>(Empty {})
            }
            m::PluginWorkspaces::NAME => {
                let p = parse::<m::PluginWorkspaces>(params)?;
                self.host
                    .manager()
                    .get(&p.plugin)
                    .map_err(crate::plugins::host_err)?;
                let workspaces = k.plugin_workspaces(&p.plugin).await.map_err(kernel_err)?;
                reply::<m::PluginWorkspaces>(m::PluginWorkspacesResult { workspaces })
            }
            m::PluginSetWorkspaces::NAME => {
                let p = parse::<m::PluginSetWorkspaces>(params)?;
                self.host
                    .manager()
                    .get(&p.plugin)
                    .map_err(crate::plugins::host_err)?;
                k.plugin_set_workspaces(&p.plugin, &p.workspaces)
                    .await
                    .map_err(kernel_err)?;
                tracing::info!(device = ?self.device, plugin = %p.plugin, count = p.workspaces.len(), "linked workspaces set");
                reply::<m::PluginSetWorkspaces>(Empty {})
            }
            m::ScheduleList::NAME => {
                parse::<m::ScheduleList>(params)?;
                let schedules = k
                    .schedule_list()
                    .await
                    .map_err(kernel_err)?
                    .into_iter()
                    .map(|r| m::ScheduleInfo {
                        missed: match r.spec.missed {
                            kumikit_kernel::schedule::Missed::Skip => "skip".into(),
                            kumikit_kernel::schedule::Missed::Once => "once".into(),
                        },
                        source: match r.source {
                            kumikit_kernel::schedule::Source::Manifest => "manifest".into(),
                            kumikit_kernel::schedule::Source::Plugin => "plugin".into(),
                        },
                        plugin: r.plugin,
                        key: r.key,
                        description: r.spec.description,
                        cron: r.spec.cron,
                        time_zone: r.spec.zone,
                        enabled: r.enabled,
                        next_run: r.next_run,
                        last_run: r.last_run,
                        last_outcome: r.last_outcome,
                    })
                    .collect();
                reply::<m::ScheduleList>(m::ScheduleListResult { schedules })
            }
            m::ScheduleSetEnabled::NAME => {
                let p = parse::<m::ScheduleSetEnabled>(params)?;
                k.schedule_set_enabled(&p.plugin, &p.key, p.enabled, jiff::Timestamp::now())
                    .await
                    .map_err(kernel_err)?;
                tracing::info!(device = ?self.device, plugin = %p.plugin, key = %p.key, enabled = p.enabled, "schedule changed");
                reply::<m::ScheduleSetEnabled>(Empty {})
            }
            m::ScheduleDelete::NAME => {
                let p = parse::<m::ScheduleDelete>(params)?;
                if p.key.starts_with(kumikit_kernel::schedule::MANIFEST_PREFIX) {
                    return Err(RpcError::new(
                        ErrorCode::Conflict,
                        "a manifest schedule cannot be deleted; pause it instead",
                    ));
                }
                k.schedule_delete(&p.plugin, &p.key)
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ScheduleDelete>(Empty {})
            }
            m::ScheduleRun::NAME => {
                let p = parse::<m::ScheduleRun>(params)?;
                k.schedule_run_now(&p.plugin, &p.key, jiff::Timestamp::now())
                    .await
                    .map_err(kernel_err)?;
                reply::<m::ScheduleRun>(Empty {})
            }
            m::GatewayAttach::NAME => Err(RpcError::new(
                ErrorCode::InvalidRequest,
                "gateway.attach must be a local connection's first message",
            )),
            m::CommandList::NAME => {
                parse::<m::CommandList>(params)?;
                let commands = self
                    .host
                    .commands()
                    .into_iter()
                    .map(|c| m::CommandInfo {
                        plugin: c.plugin,
                        id: c.id,
                        title: c.title,
                        scope: if c.workspace {
                            m::Scope::Workspace
                        } else {
                            m::Scope::Core
                        },
                        when: c.when,
                    })
                    .collect();
                reply::<m::CommandList>(m::CommandListResult { commands })
            }
            m::CommandRun::NAME => run_command_call(&self.kernel, &self.host, params, None).await,
            m::ConfirmRespond::NAME => {
                let p = parse::<m::ConfirmRespond>(params)?;
                self.confirmer.respond(&p.id, p.confirmed, p.values)?;
                reply::<m::ConfirmRespond>(Empty {})
            }
            m::PtyList::NAME => {
                self.require_pty_access().await?;
                let p = parse::<m::PtyList>(params)?;
                if let Some(ws) = &p.workspace {
                    k.workspace_require(ws).await.map_err(kernel_err)?;
                }
                let open_ws: std::collections::HashSet<WorkspaceId> = k
                    .workspace_list()
                    .await
                    .map_err(kernel_err)?
                    .into_iter()
                    .map(|w| w.id)
                    .collect();
                let sessions = k
                    .supervisor()
                    .list_ptys()
                    .into_iter()
                    .filter(|s| open_ws.contains(&s.workspace))
                    .filter(|s| p.workspace.as_ref().is_none_or(|w| &s.workspace == w))
                    .filter(|s| p.plugin.as_deref().is_none_or(|pl| s.plugin == pl))
                    .map(pty_info)
                    .collect();
                reply::<m::PtyList>(m::PtyListResult { sessions })
            }
            m::PtyWrite::NAME => {
                self.require_pty_access().await?;
                let p = parse::<m::PtyWrite>(params)?;
                let data = match (p.text, p.bytes) {
                    (Some(text), None) => text.into_bytes(),
                    (None, Some(b64)) => base64::engine::general_purpose::STANDARD
                        .decode(&b64)
                        .map_err(|e| {
                            RpcError::new(
                                ErrorCode::InvalidParams,
                                format!("bytes is not valid base64: {e}"),
                            )
                        })?,
                    _ => {
                        return Err(RpcError::new(
                            ErrorCode::InvalidParams,
                            "give exactly one of text and bytes",
                        ));
                    }
                };
                let session = k.supervisor().get_pty(&p.id).ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::NotFound,
                        format!("PTY session `{}` not found", p.id),
                    )
                })?;
                k.workspace_require(session.workspace())
                    .await
                    .map_err(kernel_err)?;
                session.write(data).await.map_err(process_rpc_err)?;
                reply::<m::PtyWrite>(Empty {})
            }
            m::PtyResize::NAME => {
                self.require_pty_access().await?;
                let p = parse::<m::PtyResize>(params)?;
                let session = k.supervisor().get_pty(&p.id).ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::NotFound,
                        format!("PTY session `{}` not found", p.id),
                    )
                })?;
                k.workspace_require(session.workspace())
                    .await
                    .map_err(kernel_err)?;
                session
                    .resize(p.cols, p.rows)
                    .await
                    .map_err(process_rpc_err)?;
                reply::<m::PtyResize>(Empty {})
            }
            m::PtyClose::NAME => {
                self.require_pty_access().await?;
                let p = parse::<m::PtyClose>(params)?;
                let session = k.supervisor().get_pty(&p.id).ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::NotFound,
                        format!("PTY session `{}` not found", p.id),
                    )
                })?;
                k.workspace_require(session.workspace())
                    .await
                    .map_err(kernel_err)?;
                k.supervisor()
                    .close_pty(&p.id)
                    .await
                    .map_err(process_rpc_err)?;
                reply::<m::PtyClose>(Empty {})
            }
            m::ProxyOpen::NAME => {
                let p = parse::<m::ProxyOpen>(params)?;
                if p.port == 0 {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "port must be between 1 and 65535",
                    ));
                }
                self.require_ports_access().await?;
                let opened = self
                    .info
                    .proxies
                    .open(p.port, self.device.clone())
                    .map_err(|e| RpcError::new(ErrorCode::Internal, e.to_string()))?;
                self.proxies.push(opened.id.clone());
                reply::<m::ProxyOpen>(m::ProxyOpenResult {
                    id: opened.id,
                    port: p.port,
                    ticket: opened.ticket,
                })
            }
            m::ProxyClose::NAME => {
                let p = parse::<m::ProxyClose>(params)?;
                let Some(at) = self.proxies.iter().position(|id| *id == p.id) else {
                    return Err(RpcError::new(
                        ErrorCode::NotFound,
                        format!("no port proxy `{}` on this connection", p.id),
                    ));
                };
                self.proxies.swap_remove(at);
                self.info.proxies.close(&p.id);
                reply::<m::ProxyClose>(Empty {})
            }
            m::ProxyListeners::NAME => {
                parse::<m::ProxyListeners>(params)?;
                self.require_ports_access().await?;
                let listeners = k.listening_ports().await.map_err(kernel_err)?;
                reply::<m::ProxyListeners>(m::ProxyListenersResult { listeners })
            }
            m::ToolClientRegister::NAME => {
                let p = parse::<m::ToolClientRegister>(params)?;
                check_client_tools(&p.tools)?;
                self.client.register(p.tools);
                reply::<m::ToolClientRegister>(Empty {})
            }
            m::ToolClientResult::NAME => {
                let p = parse::<m::ToolClientResult>(params)?;
                let answer = match (p.content, p.error) {
                    (_, Some(error)) => Err(error),
                    (Some(content), None) => Ok(content),
                    (None, None) => Ok(Vec::new()),
                };
                if !self.client.result(&p.id, answer) {
                    return Err(RpcError::new(
                        ErrorCode::NotFound,
                        format!("no pending client tool call {}", p.id),
                    ));
                }
                reply::<m::ToolClientResult>(Empty {})
            }
            m::ProxyAttach::NAME => Err(RpcError::new(
                ErrorCode::InvalidRequest,
                "proxy.attach is only the first message of a /proxy WebSocket",
            )),
            other => match other.split_once('/') {
                Some((plugin, name)) => {
                    run_plugin_method(&self.kernel, &self.host, plugin, name, params, None).await
                }
                None => Err(RpcError::new(
                    ErrorCode::MethodNotFound,
                    format!("no method {other}"),
                )),
            },
        }
    }

    fn start(&mut self, topic: String, deferred: Deferred) {
        let task = match deferred {
            Deferred::Thread(sub) => tokio::spawn(pump(sub, topic.clone(), self.tx.clone())),
            Deferred::Workspace(ws, rx) => tokio::spawn(pump_workspace(
                self.kernel.clone(),
                ws,
                rx,
                topic.clone(),
                self.tx.clone(),
            )),
            Deferred::Usage(rx) => tokio::spawn(pump_usage(
                self.kernel.clone(),
                rx,
                topic.clone(),
                self.tx.clone(),
            )),
            Deferred::Bus { retained, sub } => {
                tokio::spawn(pump_bus(retained, sub, topic.clone(), self.tx.clone()))
            }
            Deferred::Pty { session, after } => tokio::spawn(pump_pty(
                self.kernel.clone(),
                session,
                after,
                topic.clone(),
                self.tx.clone(),
            )),
        };
        self.subs.insert(topic, task);
    }

    /// Refuses PTY operations over paired remote connections (TLS/relay) unless the user
    /// turned on **Allow terminals over remote access** for this core (ADR 0041). Local
    /// and SSH connections (`self.device.is_none()`) are always allowed.
    async fn require_pty_access(&self) -> Result<(), RpcError> {
        if self.device.is_some()
            && !self
                .kernel
                .allow_remote_terminals()
                .await
                .map_err(kernel_err)?
        {
            return Err(RpcError::new(
                ErrorCode::PermissionDenied,
                "terminals are disabled over remote access; enable \"Allow terminals over remote access\" for this core",
            ));
        }
        Ok(())
    }
}

impl Conn {
    /// A plugin's programs (`permissions.spawn`, granted, else requested), each with the
    /// user's path for it and where it is found now (ADR 0043).
    async fn plugin_programs(&self, plugin: &str) -> Result<m::PluginProgramsResult, RpcError> {
        let info = crate::plugins::list(&self.host)
            .await
            .into_iter()
            .find(|p| p.id == plugin)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("plugin `{plugin}` is not installed"),
                )
            })?;
        let names = info
            .granted
            .as_ref()
            .unwrap_or(&info.requested)
            .spawn
            .clone();
        let paths = self
            .kernel
            .program_paths(plugin)
            .await
            .map_err(kernel_err)?;
        let sup = self.kernel.supervisor();
        let mut programs = Vec::with_capacity(names.len());
        for name in names {
            let (resolved, error) = match sup.locate(plugin, &name).await {
                Ok(p) => (Some(p.display().to_string()), None),
                Err(e) => (None, Some(e.to_string())),
            };
            programs.push(m::ProgramInfo {
                path: paths.get(&name).cloned(),
                name,
                resolved,
                error,
            });
        }
        Ok(m::PluginProgramsResult {
            programs,
            search_path: sup.search_path().await.to_string_lossy().into_owned(),
        })
    }

    /// Refuses port proxies over paired remote connections (TLS/relay) unless the user
    /// turned on **Allow port forwarding over remote access** for this core (ADR 0042).
    async fn require_ports_access(&self) -> Result<(), RpcError> {
        if self.device.is_some() && !self.kernel.allow_remote_ports().await.map_err(kernel_err)? {
            return Err(RpcError::new(
                ErrorCode::PermissionDenied,
                "port forwarding is disabled over remote access; enable \"Allow port forwarding over remote access\" for this core",
            ));
        }
        Ok(())
    }
}

fn pty_info(s: PtySessionInfo) -> m::PtyInfo {
    m::PtyInfo {
        id: s.id,
        plugin: s.plugin,
        workspace: s.workspace,
        program: s.program,
        title: s.title,
        cols: s.cols,
        rows: s.rows,
        running: s.running,
        exit_code: s.exit_code,
        last_seq: s.last_seq,
    }
}

fn process_rpc_err(e: ProcessError) -> RpcError {
    match e {
        ProcessError::PermissionDenied(m) => RpcError::new(ErrorCode::PermissionDenied, m),
        ProcessError::NotFound(m) => RpcError::new(ErrorCode::NotFound, m),
        ProcessError::InvalidArgument(m) => RpcError::new(ErrorCode::InvalidParams, m),
        ProcessError::Io(m) => RpcError::new(ErrorCode::Internal, m),
    }
}

/// The workspace (and optional thread checkout root) a `workspace`-scoped call acts for:
/// required, open, with its effective checkout root (worktree path when the thread has
/// one, else the workspace root; ADR 0050).
async fn acting_workspace(
    kernel: &Kernel,
    scoped: bool,
    workspace: Option<&WorkspaceId>,
    thread: Option<&kumikit_protocol::model::ThreadId>,
) -> Result<Option<kumikit_plugin_host::runtime::WorkspaceRef>, RpcError> {
    if !scoped {
        return Ok(None);
    }
    let id = workspace
        .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "this call needs a workspace"))?;
    let (ws, root) = kernel
        .resolve_checkout_root(id, thread)
        .await
        .map_err(kernel_err)?;
    let root = root
        .to_str()
        .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "checkout root is not UTF-8"))?
        .to_owned();
    Ok(Some(kumikit_plugin_host::runtime::WorkspaceRef {
        id: ws.id.0,
        root,
    }))
}

async fn run_command_call(
    kernel: &Kernel,
    host: &PluginHost,
    params: Option<Value>,
    confirmer: Option<Arc<dyn Confirmer>>,
) -> Result<Value, RpcError> {
    let p = parse::<m::CommandRun>(params)?;
    let scoped = host
        .command_scope(&p.plugin, &p.command)
        .map_err(crate::plugins::host_err)?;
    let workspace =
        acting_workspace(kernel, scoped, p.workspace.as_ref(), p.thread.as_ref()).await?;
    let args = p.args.unwrap_or_else(|| Value::Object(Default::default()));
    let (message, view) = host
        .run_command_with_confirmer(&p.plugin, &p.command, &args, workspace, confirmer)
        .await
        .map_err(crate::plugins::host_err)?;
    reply::<m::CommandRun>(m::CommandResult { message, view })
}

/// `<plugin id>/<name>`: a method the enabled plugin declares
/// (`docs/spec/02-protocol.md#methods-added-in-06`).
async fn run_plugin_method(
    kernel: &Kernel,
    host: &PluginHost,
    plugin: &str,
    name: &str,
    params: Option<Value>,
    confirmer: Option<Arc<dyn Confirmer>>,
) -> Result<Value, RpcError> {
    let params = params.unwrap_or_else(|| Value::Object(Default::default()));
    // Contract method call: `<plugin id>/<contract id>/<method>` (ADR 0052 §5).
    if let Some((contract, contract_method)) = name.split_once('/')
        && contract.contains('@')
    {
        let workspace = match params.get("workspace") {
            Some(Value::String(w)) if !w.is_empty() => Some(WorkspaceId(w.clone())),
            _ => None,
        };
        let thread = match params.get("thread") {
            Some(Value::String(t)) if !t.is_empty() => {
                Some(kumikit_protocol::model::ThreadId(t.clone()))
            }
            _ => None,
        };
        let ws_ref = if workspace.is_some() || thread.is_some() {
            acting_workspace(kernel, false, workspace.as_ref(), thread.as_ref()).await?
        } else {
            None
        };
        let ctx = kumikit_plugin_host::runtime::RpcContext {
            caller: kumikit_plugin_host::runtime::Caller::Client,
            workspace: ws_ref,
            thread: thread.map(|t| t.0),
            provider: None,
        };
        return host
            .call_contract_method(plugin, contract, contract_method, &params, ctx, confirmer)
            .await
            .map_err(crate::plugins::host_err);
    }
    let Some(scoped) = host.method_scope(plugin, name) else {
        return Err(RpcError::new(
            ErrorCode::MethodNotFound,
            format!("no method {plugin}/{name}"),
        ));
    };
    let workspace = match params.get("workspace") {
        Some(Value::String(w)) => Some(WorkspaceId(w.clone())),
        _ => None,
    };
    let thread = match params.get("thread") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) if !t.is_empty() => {
            Some(kumikit_protocol::model::ThreadId(t.clone()))
        }
        Some(_) if scoped => {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "thread must be a non-empty string",
            ));
        }
        Some(_) => None,
    };
    let workspace = acting_workspace(kernel, scoped, workspace.as_ref(), thread.as_ref()).await?;
    host.call_method_with_confirmer(plugin, name, &params, workspace, confirmer)
        .await
        .map_err(crate::plugins::host_err)
}

/// Forwards a subscription's events to the connection. Waits when the client is slow:
/// the log is the buffer, so nothing is dropped.
async fn pump(mut sub: ThreadSubscription, topic: String, tx: mpsc::Sender<String>) {
    loop {
        let batch = match sub.next_batch().await {
            Ok(Some(batch)) => batch,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(%topic, error = %e, "subscription failed");
                return;
            }
        };
        for e in batch {
            let params = EventNotification {
                topic: topic.clone(),
                seq: e.seq,
                time: e.time,
                event: e.event.into(),
            };
            let params = match serde_json::to_value(params) {
                Ok(v) => v,
                Err(err) => {
                    tracing::error!(%topic, error = %err, "failed to encode an event");
                    return;
                }
            };
            let line = encode(&Notification::new(m::EventsEvent::NAME, params));
            if tx.send(line).await.is_err() {
                return;
            }
        }
    }
}

/// Forwards live changes to one workspace's threads. Nothing is logged: `seq` counts
/// within this subscription. A listener that lags re-sends every thread of the workspace
/// as `thread.updated`, so the client converges without a gap.
async fn pump_workspace(
    kernel: Kernel,
    workspace: WorkspaceId,
    mut rx: broadcast::Receiver<WorkspaceEvent>,
    topic: String,
    tx: mpsc::Sender<String>,
) {
    let mut seq = 0u64;
    loop {
        let events = match rx.recv().await {
            Ok(event) if event.thread().workspace == workspace => vec![event],
            Ok(_) => continue,
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                tracing::debug!(%topic, missed, "workspace listener lagged; resending threads");
                match kernel.thread_list(&workspace, true).await {
                    Ok(threads) => threads
                        .into_iter()
                        .map(|thread| WorkspaceEvent::ThreadUpdated(ThreadChange { thread }))
                        .collect(),
                    Err(e) => {
                        tracing::warn!(%topic, error = %e, "cannot resend threads");
                        return;
                    }
                }
            }
            Err(broadcast::error::RecvError::Closed) => return,
        };
        for event in events {
            seq += 1;
            let params = EventNotification {
                topic: topic.clone(),
                seq,
                time: kernel.now(),
                event: event.into(),
            };
            let params = match serde_json::to_value(params) {
                Ok(v) => v,
                Err(err) => {
                    tracing::error!(%topic, error = %err, "failed to encode an event");
                    return;
                }
            };
            if tx
                .send(encode(&Notification::new(m::EventsEvent::NAME, params)))
                .await
                .is_err()
            {
                return;
            }
        }
    }
}

/// Forwards live changes to the core's usage data. Nothing is logged: `seq` counts within
/// this subscription. A listener that lags skips what it missed; the client refetches
/// statistics on any event.
async fn pump_usage(
    kernel: Kernel,
    mut rx: broadcast::Receiver<UsageEvent>,
    topic: String,
    tx: mpsc::Sender<String>,
) {
    let mut seq = 0u64;
    loop {
        let events = match rx.recv().await {
            Ok(event) => vec![event],
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                // The client refetches statistics on the next event it gets.
                tracing::debug!(missed, "usage listener lagged");
                continue;
            }
            Err(broadcast::error::RecvError::Closed) => return,
        };
        for event in events {
            seq += 1;
            let params = EventNotification {
                topic: topic.clone(),
                seq,
                time: kernel.now(),
                event: event.into(),
            };
            let params = match serde_json::to_value(params) {
                Ok(v) => v,
                Err(err) => {
                    tracing::error!(error = %err, "failed to encode an event");
                    return;
                }
            };
            if tx
                .send(encode(&Notification::new(m::EventsEvent::NAME, params)))
                .await
                .is_err()
            {
                return;
            }
        }
    }
}

/// Forwards retained values (marked `retained: true`) followed by live messages on one
/// `plugin:` or `contract:` bus topic as `bus.message` events (ADR 0052 §4).
async fn pump_bus(
    retained: Vec<kumikit_kernel::bus::RetainedValue>,
    sub: kumikit_kernel::bus::BusSubscription,
    topic: String,
    tx: mpsc::Sender<String>,
) {
    let mut seq = 0u64;
    for r in retained {
        seq += 1;
        let data = serde_json::from_str(&r.data).unwrap_or(Value::Null);
        let params = EventNotification {
            topic: topic.clone(),
            seq,
            time: r.time,
            event: kumikit_protocol::BusEvent::Message(kumikit_protocol::BusMessageEvent {
                publisher: r.publisher,
                kind: r.kind,
                key: Some(r.key),
                data,
                retained: Some(true),
            })
            .into(),
        };
        let params = match serde_json::to_value(params) {
            Ok(v) => v,
            Err(err) => {
                tracing::error!(%topic, error = %err, "failed to encode a retained bus event");
                return;
            }
        };
        if tx
            .send(encode(&Notification::new(m::EventsEvent::NAME, params)))
            .await
            .is_err()
        {
            return;
        }
    }
    while let Some(msg) = sub.recv().await {
        seq += 1;
        let data = serde_json::from_str(&msg.data).unwrap_or(Value::Null);
        let params = EventNotification {
            topic: topic.clone(),
            seq,
            time: msg.time,
            event: kumikit_protocol::BusEvent::Message(kumikit_protocol::BusMessageEvent {
                publisher: msg.publisher,
                kind: msg.kind,
                key: msg.key,
                data,
                retained: None,
            })
            .into(),
        };
        let params = match serde_json::to_value(params) {
            Ok(v) => v,
            Err(err) => {
                tracing::error!(%topic, error = %err, "failed to encode a bus event");
                return;
            }
        };
        if tx
            .send(encode(&Notification::new(m::EventsEvent::NAME, params)))
            .await
            .is_err()
        {
            return;
        }
    }
}

/// Replays retained scrollback after `after` and streams live output/exit events on a
/// `pty:<id>` topic (ADR 0041).
async fn pump_pty(
    kernel: Kernel,
    session: Arc<PtySession>,
    mut cursor: u64,
    topic: String,
    tx: mpsc::Sender<String>,
) {
    while let Some(events) = session.poll_after(&mut cursor).await {
        for ev in events {
            let (seq, event) = match ev {
                PtyStreamEvent::Output { seq, data } => (
                    seq,
                    PtyEvent::Output {
                        data: base64::engine::general_purpose::STANDARD.encode(data),
                    }
                    .into(),
                ),
                PtyStreamEvent::Exited { seq, code } => (seq, PtyEvent::Exited { code }.into()),
            };
            let params = EventNotification {
                topic: topic.clone(),
                seq,
                time: kernel.now(),
                event,
            };
            let params = match serde_json::to_value(params) {
                Ok(v) => v,
                Err(err) => {
                    tracing::error!(%topic, error = %err, "failed to encode a PTY event");
                    return;
                }
            };
            if tx
                .send(encode(&Notification::new(m::EventsEvent::NAME, params)))
                .await
                .is_err()
            {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests;
