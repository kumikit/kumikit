//! The data each instance's store carries, and the host imports (`kumikit:host`).
//!
//! Every import that touches something outside the plugin checks the grants of the
//! plugin the instance acts for (for a delegated session, the contributing plugin) and
//! logs each refusal with the plugin id and the operation.

use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use kumikit_kernel::grants::Grants;
use kumikit_kernel::process::{self, OwnerId, ProcessError, SpawnContext};
use kumikit_kernel::provider::{EventSink, ProviderEvent};
use kumikit_kernel::{Kernel, KernelError};
use kumikit_protocol::model::{ApprovalId, Decision, ModelUsage, Timestamp};
use tokio::sync::Notify;
use wasmtime::component::{Resource, ResourceTable};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

use super::bindings::plugin::kumikit::host::types::{Error, ErrorCode};
use super::bindings::plugin::kumikit::host::{
    bus, core, events, kv, log, plugins, process as wit_process, pty, secrets, settings, timers,
    types,
};
use super::bindings::plugin::kumikit::plugin::types as plugin_types;
use super::bindings::provider::kumikit::plugin::input as wit_input;
use crate::engine::{HasLimits, Limits};

pub(crate) fn err(code: ErrorCode, message: impl Into<String>) -> Error {
    Error {
        code,
        message: message.into(),
    }
}

pub(crate) fn kernel_err(e: KernelError) -> Error {
    match e {
        KernelError::Limit(m) => err(ErrorCode::Limit, m),
        KernelError::NotFound(m) => err(ErrorCode::NotFound, m),
        KernelError::InvalidParams(m) => err(ErrorCode::InvalidArgument, m),
        KernelError::Conflict(m) => err(ErrorCode::Conflict, m),
        KernelError::PermissionDenied(m) => err(ErrorCode::PermissionDenied, m),
        KernelError::Io(m) => err(ErrorCode::Io, m),
        other => err(ErrorCode::Internal, other.to_string()),
    }
}

fn process_err(e: ProcessError) -> Error {
    match e {
        ProcessError::PermissionDenied(m) => err(ErrorCode::PermissionDenied, m),
        ProcessError::NotFound(m) => err(ErrorCode::NotFound, m),
        ProcessError::InvalidArgument(m) => err(ErrorCode::InvalidArgument, m),
        ProcessError::Io(m) => err(ErrorCode::Io, m),
    }
}

#[derive(Debug)]
enum ApprovalOutcome {
    Decision(Decision),
    Form(serde_json::Value),
}

/// State shared between a session's instance and the host side of its provider: the
/// running turn's sink, approval answers and the cancel signal. Anything that must reach
/// a guest during `send` goes through here, because the instance itself is busy.
#[derive(Debug, Default)]
pub struct SessionShared {
    turn: Mutex<Option<EventSink>>,
    outcomes: Mutex<HashMap<ApprovalId, ApprovalOutcome>>,
    decided: Notify,
    cancel_pending: AtomicBool,
    cancelled: Notify,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // The maps stay consistent if a holder panicked.
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl SessionShared {
    /// A turn starts: events go to `sink`. Clears a cancel left from an earlier turn.
    pub fn begin_turn(&self, sink: EventSink) {
        self.cancel_pending.store(false, Ordering::Release);
        *lock(&self.turn) = Some(sink);
    }

    /// The turn is over; later emits fail with `conflict`.
    pub fn end_turn(&self) {
        lock(&self.turn).take();
        lock(&self.outcomes).clear();
    }

    /// Delivers an approval decision, possibly before the guest waits for it.
    pub fn answer(&self, approval: ApprovalId, decision: Decision) {
        lock(&self.outcomes).insert(approval, ApprovalOutcome::Decision(decision));
        self.decided.notify_waiters();
    }

    /// Delivers validated form values to a form approval (ADR 0052 §7).
    pub fn answer_form(&self, approval: ApprovalId, values: serde_json::Value) {
        lock(&self.outcomes).insert(approval, ApprovalOutcome::Form(values));
        self.decided.notify_waiters();
    }

    /// Cancels the running turn: the import the guest is blocked in (or its next
    /// blocking import) returns `cancelled`, once.
    pub fn cancel(&self) {
        self.cancel_pending.store(true, Ordering::Release);
        self.cancelled.notify_waiters();
    }

    /// Clears any pending cancellation flag before starting a fresh call on a reused
    /// control instance.
    pub(crate) fn clear_cancel(&self) {
        self.cancel_pending.store(false, Ordering::Release);
    }

    pub(crate) fn take_cancel(&self) -> bool {
        self.cancel_pending.swap(false, Ordering::AcqRel)
    }

    pub(crate) async fn decision(&self, id: &ApprovalId) -> Result<Decision, Error> {
        Ok(match self.wait_outcome(id).await? {
            ApprovalOutcome::Decision(d) => d,
            ApprovalOutcome::Form(_) => Decision::Allow,
        })
    }

    fn sink(&self) -> Option<EventSink> {
        lock(&self.turn).clone()
    }

    /// Runs `fut` unless the turn or plugin call is cancelled first.
    pub(crate) async fn cancellable<T>(&self, fut: impl Future<Output = T>) -> Result<T, Error> {
        let notified = self.cancelled.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.take_cancel() {
            return Err(cancelled());
        }
        tokio::select! {
            v = fut => Ok(v),
            () = notified => {
                self.take_cancel();
                Err(cancelled())
            }
        }
    }

    async fn wait_outcome(&self, id: &ApprovalId) -> Result<ApprovalOutcome, Error> {
        loop {
            let notified = self.decided.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(o) = lock(&self.outcomes).remove(id) {
                return Ok(o);
            }
            self.cancellable(notified).await?;
        }
    }

    pub(crate) async fn form_response(
        &self,
        id: &ApprovalId,
    ) -> Result<Option<serde_json::Value>, Error> {
        Ok(match self.wait_outcome(id).await? {
            ApprovalOutcome::Form(v) => Some(v),
            ApprovalOutcome::Decision(_) => None,
        })
    }
}

pub(crate) fn cancelled() -> Error {
    err(ErrorCode::Cancelled, "the turn was cancelled")
}

/// A dialog a plugin asks with `events.ask` outside a turn, during a client-initiated
/// method, command or plugin call (ADR 0040, with an optional form in ADR 0052 §7).
#[derive(Debug, Clone, PartialEq)]
pub struct ConfirmPrompt {
    /// The plugin asking.
    pub plugin: String,
    /// Short summary of the action.
    pub summary: String,
    /// Optional longer detail.
    pub detail: Option<String>,
    /// Optional JSON Schema form to show in the confirmation dialog (ADR 0052 §7).
    pub form: Option<serde_json::Value>,
}

/// The user's answer to a [`ConfirmPrompt`].
#[derive(Debug, Clone, PartialEq)]
pub struct ConfirmResponse {
    /// True if confirmed, false if declined.
    pub confirmed: bool,
    /// Validated form values when confirmed with a form.
    pub values: Option<serde_json::Value>,
}

/// Routes a confirmation prompt to the calling client connection and waits for an answer.
/// Returns `None` when no client is attached or the connection closes before answering.
pub trait Confirmer: Send + Sync + std::fmt::Debug {
    /// Asks the user to confirm `prompt`.
    fn confirm(
        &self,
        prompt: ConfirmPrompt,
    ) -> Pin<Box<dyn Future<Output = Option<ConfirmResponse>> + Send + '_>>;
}

/// Who an instance is and what it may do.
#[derive(Debug, Clone)]
pub struct Identity {
    /// The plugin whose code runs (kv namespace, data directory, logs).
    pub plugin: String,
    /// The plugin whose grants apply; differs from `plugin` for delegated sessions.
    pub grants_from: String,
    /// The grants.
    pub grants: Grants,
    /// Workspace roots the instance acts for (a session's workspace, or none).
    pub workspaces: Vec<PathBuf>,
    /// Topics declared in this plugin's manifest (`name -> scope`).
    pub topics: HashMap<String, crate::manifest::Scope>,
    /// Contract topics this plugin provides (`(contract_id, topic_name) -> Option<Scope>`).
    /// `Some(scope)` when the contract schema is known; `None` for external custom contracts
    /// whose schema is not loaded by the core.
    pub contract_topics: HashMap<(String, String), Option<crate::manifest::Scope>>,
}

/// The data in each instance's store.
pub struct HostState {
    pub(crate) wasi: WasiCtx,
    pub(crate) http: wasmtime_wasi_http::WasiHttpCtx,
    pub(crate) outbound: super::outbound::Outbound,
    pub(crate) table: ResourceTable,
    pub(crate) limits: Limits,
    pub(crate) kernel: Kernel,
    pub(crate) id: Identity,
    pub(crate) owner: OwnerId,
    pub(crate) session: Arc<SessionShared>,
    pub(crate) settings_schema: Option<PathBuf>,
    /// Workspace of the current call (gateway `tool.call` or `workspace`-scoped method/command).
    pub(crate) call_workspace: Option<kumikit_protocol::model::WorkspaceId>,
    /// The calling thread during a gateway `tool.call`, if any. A thread a tool creates
    /// is bound to it (ADR 0034, ADR 0036).
    pub(crate) call_thread: Option<kumikit_protocol::model::ThreadId>,
    /// Confirmation handler of the calling connection during `rpc.handle` or `commands.run`.
    pub(crate) confirmer: Option<Arc<dyn Confirmer>>,
    /// Count of open plugin-owned resources (file watches, etc.) keeping this instance alive.
    pub(crate) owned_resources: Arc<AtomicUsize>,
    /// Weak reference back to the owning [`crate::lifecycle::PluginHost`], for `plugins.call`,
    /// `plugins.providers-of`, and `core.request("events.subscribe", ...)`.
    pub(crate) host: Option<std::sync::Weak<crate::lifecycle::Inner>>,
    /// Full workspace ref of the current call, passed down `plugins.call` chains.
    pub(crate) call_workspace_ref: Option<super::WorkspaceRef>,
    /// Active plugin call chain (plugin ids currently on the stack), for re-entry detection.
    pub(crate) call_chain: Vec<String>,
    /// Number of nested `plugins.call` hops in the current chain (max 4, ADR 0052 §5).
    pub(crate) call_depth: usize,
    /// Shared wall-clock deadline for the current `plugins.call` chain (60 s default).
    pub(crate) call_deadline: Option<tokio::time::Instant>,
}

impl std::fmt::Debug for HostState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostState")
            .field("id", &self.id)
            .field("owner", &self.owner)
            .finish_non_exhaustive()
    }
}

impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl wasmtime_wasi_http::WasiHttpView for HostState {
    fn http(&mut self) -> wasmtime_wasi_http::WasiHttpCtxView<'_> {
        wasmtime_wasi_http::WasiHttpCtxView {
            ctx: &mut self.http,
            table: &mut self.table,
            hooks: &mut self.outbound,
        }
    }
}

impl HasLimits for HostState {
    fn limits(&mut self) -> &mut Limits {
        &mut self.limits
    }
}

impl HostState {
    pub(crate) fn deny(&self, op: &str, reason: String) -> Error {
        tracing::warn!(
            plugin = %self.id.plugin,
            grants = %self.id.grants_from,
            op,
            %reason,
            "permission denied"
        );
        self.kernel.plugin_log(
            &self.id.plugin,
            kumikit_kernel::plugin_logs::LogLevel::Warn,
            &format!("permission denied ({op}): {reason}"),
        );
        err(ErrorCode::PermissionDenied, reason)
    }
}

// ---- types, log, kv ----

impl types::Host for HostState {}
impl plugin_types::Host for HostState {}

impl log::Host for HostState {
    async fn log(&mut self, level: log::Level, message: String) {
        use kumikit_kernel::plugin_logs::LogLevel;
        let plugin = self.id.plugin.as_str();
        let kept = match level {
            log::Level::Trace => LogLevel::Trace,
            log::Level::Debug => LogLevel::Debug,
            log::Level::Info => LogLevel::Info,
            log::Level::Warn => LogLevel::Warn,
            log::Level::Error => LogLevel::Error,
        };
        self.kernel.plugin_log(plugin, kept, &message);
        match level {
            log::Level::Trace => tracing::trace!(target: "plugin", plugin, "{message}"),
            log::Level::Debug => tracing::debug!(target: "plugin", plugin, "{message}"),
            log::Level::Info => tracing::info!(target: "plugin", plugin, "{message}"),
            log::Level::Warn => tracing::warn!(target: "plugin", plugin, "{message}"),
            log::Level::Error => tracing::error!(target: "plugin", plugin, "{message}"),
        }
    }
}

impl kv::Host for HostState {
    async fn get(&mut self, key: String) -> Result<Option<Vec<u8>>, Error> {
        self.kernel
            .kv_get(&self.id.plugin, &key)
            .await
            .map_err(kernel_err)
    }

    async fn set(&mut self, key: String, value: Vec<u8>) -> Result<(), Error> {
        self.kernel
            .kv_set(&self.id.plugin, &key, value)
            .await
            .map_err(kernel_err)
    }

    async fn delete(&mut self, key: String) -> Result<(), Error> {
        self.kernel
            .kv_delete(&self.id.plugin, &key)
            .await
            .map_err(kernel_err)
    }

    async fn list(&mut self, prefix: String) -> Result<Vec<String>, Error> {
        self.kernel
            .kv_list(&self.id.plugin, &prefix)
            .await
            .map_err(kernel_err)
    }
}

// ---- secrets ----

impl secrets::Host for HostState {
    async fn get(&mut self, name: String) -> Result<Option<String>, Error> {
        if !self.id.grants.may_read_secret(&name) {
            return Err(self.deny(
                "secrets.get",
                format!("secret `{name}` is not in permissions.secrets"),
            ));
        }
        self.kernel.secrets().get(&name).await.map_err(kernel_err)
    }
}

// ---- settings ----

impl settings::Host for HostState {
    async fn get(&mut self) -> Result<String, Error> {
        let Some(path) = self.settings_schema.clone() else {
            return Ok("{}".into());
        };
        let text = tokio::task::spawn_blocking(move || std::fs::read_to_string(path))
            .await
            .map_err(|e| err(ErrorCode::Internal, e.to_string()))?
            .map_err(|e| {
                err(
                    ErrorCode::Io,
                    format!("cannot read the settings schema: {e}"),
                )
            })?;
        let schema: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| err(ErrorCode::Internal, format!("settings schema: {e}")))?;
        let stored = self
            .kernel
            .settings_get(&self.id.plugin)
            .await
            .map_err(kernel_err)?;
        Ok(crate::settings::with_defaults(&schema, stored).to_string())
    }
}

// ---- process ----

/// The `child` resource: a supervised process.
#[derive(Debug, Clone)]
pub struct ChildRes(pub(crate) process::Child);

impl wit_process::Host for HostState {
    async fn spawn(&mut self, req: wit_process::SpawnRequest) -> Result<Resource<ChildRes>, Error> {
        // Fetch only the secrets the grants allow; the supervisor refuses the rest.
        let mut values = HashMap::new();
        for (_, name) in &req.secret_env {
            if self.id.grants.may_read_secret(name)
                && let Some(v) = self.kernel.secrets().get(name).await.map_err(kernel_err)?
            {
                values.insert(name.clone(), v);
            }
        }
        let lookup = move |name: &str| values.get(name).cloned();
        let ctx = SpawnContext {
            plugin: &self.id.plugin,
            grants_from: &self.id.grants_from,
            owner: &self.owner,
            grants: &self.id.grants,
            workspaces: &self.id.workspaces,
            secret: &lookup,
        };
        let request = process::SpawnRequest {
            program: req.program,
            args: req.args,
            cwd: req.cwd,
            env: req.env,
            secret_env: req.secret_env,
        };
        let child = self
            .kernel
            .supervisor()
            .spawn(&ctx, request)
            .await
            .map_err(|e| self.process_refused("process.spawn", e))?;
        self.table
            .push(ChildRes(child))
            .map_err(|e| err(ErrorCode::Internal, e.to_string()))
    }
}

impl HostState {
    /// A process error as a guest error; a refusal is a denial, logged as one.
    fn process_refused(&self, op: &str, e: ProcessError) -> Error {
        match e {
            ProcessError::PermissionDenied(reason) => self.deny(op, reason),
            other => process_err(other),
        }
    }

    fn child(&self, r: &Resource<ChildRes>) -> Result<process::Child, Error> {
        self.table
            .get(r)
            .map(|c| c.0.clone())
            .map_err(|e| err(ErrorCode::Internal, e.to_string()))
    }
}

fn read_size(max: u32) -> usize {
    (max as usize).clamp(1, 1 << 20)
}

impl wit_process::HostChild for HostState {
    async fn write_stdin(&mut self, r: Resource<ChildRes>, data: Vec<u8>) -> Result<(), Error> {
        let child = self.child(&r)?;
        self.session
            .cancellable(child.write_stdin(&data))
            .await?
            .map_err(process_err)
    }

    async fn close_stdin(&mut self, r: Resource<ChildRes>) {
        if let Ok(child) = self.child(&r) {
            child.close_stdin().await;
        }
    }

    async fn read_stdout(
        &mut self,
        r: Resource<ChildRes>,
        max: u32,
    ) -> Result<Option<Vec<u8>>, Error> {
        let child = self.child(&r)?;
        self.session
            .cancellable(child.read_stdout(read_size(max)))
            .await
    }

    async fn read_stderr(
        &mut self,
        r: Resource<ChildRes>,
        max: u32,
    ) -> Result<Option<Vec<u8>>, Error> {
        let child = self.child(&r)?;
        self.session
            .cancellable(child.read_stderr(read_size(max)))
            .await
    }

    async fn wait(&mut self, r: Resource<ChildRes>) -> Result<wit_process::ExitStatus, Error> {
        let child = self.child(&r)?;
        let status = self.session.cancellable(child.wait()).await?;
        Ok(wit_process::ExitStatus { code: status.code })
    }

    async fn kill(&mut self, r: Resource<ChildRes>) {
        if let Ok(child) = self.child(&r) {
            child.kill().await;
        }
    }

    async fn drop(&mut self, r: Resource<ChildRes>) -> wasmtime::Result<()> {
        // Dropping the last handle kills the process tree.
        self.table.delete(r)?;
        Ok(())
    }
}

// ---- steering (`input`, ADR 0028) ----

use plugin_types::UserInput as WitUserInput;

/// Steering carries text only: inputs with attachments are queued by the kernel instead.
fn wit_user_input(input: kumikit_protocol::model::UserInput) -> WitUserInput {
    WitUserInput { text: input.text }
}

impl wit_input::Host for HostState {
    async fn take(&mut self) -> Result<Option<WitUserInput>, Error> {
        let Some(sink) = self.session.sink() else {
            return Ok(None);
        };
        let taken = sink.take_input().await.map_err(kernel_err)?;
        Ok(taken.map(wit_user_input))
    }

    async fn read_stdout(
        &mut self,
        r: Resource<ChildRes>,
        max: u32,
    ) -> Result<wit_input::Read, Error> {
        let child = self.child(&r)?;
        let n = read_size(max);
        let Some(sink) = self.session.sink() else {
            // Outside a turn there is no input: a plain read.
            let out = self.session.cancellable(child.read_stdout(n)).await?;
            return Ok(out.map_or(wit_input::Read::Eof, wit_input::Read::Stdout));
        };
        loop {
            // Reading stdout is cancel-safe (a channel receive), so losing the race
            // drops no output.
            let next = self
                .session
                .cancellable(async {
                    // Input first: an agent that streams output nonstop is still steered.
                    tokio::select! {
                        biased;
                        () = sink.input_ready() => Err(()),
                        out = child.read_stdout(n) => Ok(out),
                    }
                })
                .await?;
            match next {
                Ok(Some(bytes)) => return Ok(wit_input::Read::Stdout(bytes)),
                Ok(None) => return Ok(wit_input::Read::Eof),
                Err(()) => {
                    if let Some(input) = sink.take_input().await.map_err(kernel_err)? {
                        return Ok(wit_input::Read::Input(wit_user_input(input)));
                    }
                    // Someone else took it first: keep reading.
                }
            }
        }
    }
}

// ---- events ----

pub(crate) fn json(what: &str, text: &str) -> Result<serde_json::Value, Error> {
    serde_json::from_str(text).map_err(|e| {
        err(
            ErrorCode::InvalidArgument,
            format!("{what} is not JSON: {e}"),
        )
    })
}

impl HostState {
    pub(crate) fn turn_sink(&self) -> Result<EventSink, Error> {
        self.session
            .sink()
            .ok_or_else(|| err(ErrorCode::Conflict, "no turn is running"))
    }
}

impl events::Host for HostState {
    async fn emit(&mut self, event: events::Event) -> Result<(), types::Error> {
        let sink = self.turn_sink()?;
        if self.session.take_cancel() {
            return Err(cancelled());
        }
        let pe = match event {
            events::Event::TextDelta(text) => ProviderEvent::TextDelta { text },
            events::Event::TextDone(text) => ProviderEvent::TextDone { text },
            events::Event::ReasoningDelta(text) => ProviderEvent::ReasoningDelta { text },
            events::Event::ToolStarted(t) => ProviderEvent::ToolStarted {
                call: t.call,
                name: t.name,
                input: json("tool input", &t.input)?,
            },
            events::Event::ToolOutput(t) => ProviderEvent::ToolOutput {
                call: t.call,
                chunk: t.chunk,
            },
            events::Event::ToolFinished(t) => ProviderEvent::ToolFinished {
                call: t.call,
                ok: t.ok,
                result: t
                    .result
                    .as_deref()
                    .map(|r| json("tool result", r))
                    .transpose()?,
            },
            events::Event::FileChanged(f) => ProviderEvent::FileChanged {
                path: f.path,
                diff: f.diff,
            },
            events::Event::Usage(u) => {
                if !u.models.is_empty() {
                    ProviderEvent::UsageByModel {
                        models: u
                            .models
                            .into_iter()
                            .map(|m| ModelUsage {
                                model: m.model,
                                input_tokens: m.input_tokens,
                                output_tokens: m.output_tokens,
                                cached_input_tokens: Some(m.cached_input_tokens),
                                cost: m.cost,
                            })
                            .collect(),
                    }
                } else {
                    ProviderEvent::Usage {
                        input_tokens: u.input_tokens,
                        output_tokens: u.output_tokens,
                        cost: u.cost,
                    }
                }
            }
            events::Event::LimitReached(l) => ProviderEvent::LimitReached {
                reset_at: l.reset_at.map(Timestamp),
                message: l.message,
            },
            events::Event::Plugin(p) => ProviderEvent::Plugin {
                kind: p.kind,
                data: json("plugin event data", &p.data)?,
            },
        };
        sink.emit(pe).await.map(|_| ()).map_err(kernel_err)
    }

    async fn ask(&mut self, request: events::AskRequest) -> Result<events::Answer, types::Error> {
        let form = match request.form.as_deref() {
            Some(raw) => {
                let parsed = json("ask form", raw)?;
                kumikit_kernel::forms::check_form(&parsed).map_err(kernel_err)?;
                Some(parsed)
            }
            None => None,
        };
        // Inside a turn: an approval (plain or with a form, ADR 0052 §7).
        if let Ok(sink) = self.turn_sink() {
            let detail = request
                .detail
                .as_deref()
                .map(|d| json("approval detail", d))
                .transpose()?;
            if let Some(form) = form {
                let id = sink
                    .request_form(request.kind, request.summary, detail, form)
                    .await
                    .map_err(kernel_err)?;
                return Ok(match self.session.form_response(&id).await? {
                    Some(values) => events::Answer::Allow(Some(values.to_string())),
                    None => events::Answer::Deny,
                });
            }
            let id = sink
                .request_approval(request.kind, request.summary, detail)
                .await
                .map_err(kernel_err)?;
            return Ok(match self.session.decision(&id).await? {
                Decision::Allow => events::Answer::Allow(None),
                Decision::AllowAlways => events::Answer::AllowAlways,
                Decision::Deny => events::Answer::Deny,
            });
        }
        // Outside a turn: dialog on the calling client connection (cancellable on deadline).
        let Some(confirmer) = self.confirmer.clone() else {
            return Err(err(
                ErrorCode::Cancelled,
                "no client is attached to answer this prompt",
            ));
        };
        let prompt = ConfirmPrompt {
            plugin: self.id.plugin.clone(),
            summary: request.summary,
            detail: request.detail,
            form,
        };
        let session = std::sync::Arc::clone(&self.session);
        match session.cancellable(confirmer.confirm(prompt)).await? {
            Some(resp) if resp.confirmed => {
                Ok(events::Answer::Allow(resp.values.map(|v| v.to_string())))
            }
            Some(_) => Ok(events::Answer::Deny),
            None => Err(err(
                ErrorCode::Cancelled,
                "the client disconnected before answering",
            )),
        }
    }
}

impl HostState {
    /// Checks whether this plugin may publish to `topic`. Returns the topic's scope when
    /// it is known (`None` for a contract whose schema the core has not loaded).
    pub(crate) fn check_publish_topic(
        &self,
        topic: &str,
    ) -> Result<Option<crate::manifest::Scope>, Error> {
        if topic.starts_with("kernel:") {
            return Err(self.deny(
                "bus.publish",
                format!("only the kernel may publish to `{topic}`"),
            ));
        }
        if let Some(rest) = topic.strip_prefix("plugin:") {
            let Some((pid, name)) = rest.split_once('/') else {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    format!("topic `{topic}` must be `plugin:<plugin id>/<name>`"),
                ));
            };
            if pid != self.id.plugin {
                return Err(self.deny(
                    "bus.publish",
                    format!(
                        "plugin `{}` cannot publish to another plugin's topic `{topic}`",
                        self.id.plugin
                    ),
                ));
            }
            let Some(&scope) = self.id.topics.get(name) else {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    format!("topic `{name}` is not declared in this plugin's manifest"),
                ));
            };
            return Ok(Some(scope));
        }
        if let Some(rest) = topic.strip_prefix("contract:") {
            let Some((cid, name)) = rest.split_once('/') else {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    format!("topic `{topic}` must be `contract:<contract id>/<name>`"),
                ));
            };
            let key = (cid.to_owned(), name.to_owned());
            let Some(&scope) = self.id.contract_topics.get(&key) else {
                return Err(self.deny(
                    "bus.publish",
                    format!(
                        "plugin `{}` does not provide `{topic}` in contributes.contracts",
                        self.id.plugin
                    ),
                ));
            };
            return Ok(scope);
        }
        Err(err(
            ErrorCode::InvalidArgument,
            format!("topic `{topic}` must start with `plugin:` or `contract:`"),
        ))
    }

    async fn check_workspace_readable(
        &mut self,
        op: &str,
        ws: &kumikit_protocol::model::WorkspaceId,
    ) -> Result<(), Error> {
        if self.call_workspace.as_ref() == Some(ws) {
            return Ok(());
        }
        match self.id.grants.workspaces {
            kumikit_kernel::grants::WorkspacesGrant::All => Ok(()),
            kumikit_kernel::grants::WorkspacesGrant::Linked => {
                if self
                    .kernel
                    .plugin_workspaces(&self.id.grants_from)
                    .await
                    .map_err(kernel_err)?
                    .iter()
                    .any(|w| w == ws)
                {
                    Ok(())
                } else {
                    Err(self.deny(
                        op,
                        format!("workspace `{}` is not linked to this plugin", ws.0),
                    ))
                }
            }
            kumikit_kernel::grants::WorkspacesGrant::None => {
                Err(self.deny(op, format!("plugin has no access to workspace `{}`", ws.0)))
            }
        }
    }
}

impl bus::Host for HostState {
    async fn publish(&mut self, message: bus::Message) -> Result<(), types::Error> {
        use crate::manifest::Scope;
        let known_scope = self.check_publish_topic(&message.topic)?;
        let ws = match known_scope {
            Some(Scope::Core) => {
                if message.scope.is_some() {
                    return Err(err(
                        ErrorCode::InvalidArgument,
                        format!(
                            "topic `{}` is core-scoped and must not name a workspace",
                            message.topic
                        ),
                    ));
                }
                None
            }
            Some(Scope::Workspace) => {
                let ws_id = match message.scope {
                    Some(w) => kumikit_protocol::model::WorkspaceId(w),
                    None => match self.call_workspace.clone() {
                        Some(w) => w,
                        None => match self.turn_sink().ok() {
                            Some(sink) => self
                                .kernel
                                .thread_workspace(sink.thread())
                                .await
                                .map_err(kernel_err)?,
                            None => {
                                return Err(err(
                                    ErrorCode::InvalidArgument,
                                    format!(
                                        "topic `{}` is workspace-scoped and needs a workspace id",
                                        message.topic
                                    ),
                                ));
                            }
                        },
                    },
                };
                self.kernel
                    .workspace_require(&ws_id)
                    .await
                    .map_err(kernel_err)?;
                Some(ws_id)
            }
            None => match message.scope {
                Some(w) => {
                    let ws_id = kumikit_protocol::model::WorkspaceId(w);
                    self.kernel
                        .workspace_require(&ws_id)
                        .await
                        .map_err(kernel_err)?;
                    Some(ws_id)
                }
                None => None,
            },
        };
        let _msg = self
            .kernel
            .bus_publish(
                message.topic,
                ws,
                self.id.plugin.clone(),
                message.kind,
                message.key,
                message.data,
            )
            .await
            .map_err(kernel_err)?;
        Ok(())
    }

    async fn current(
        &mut self,
        topic: String,
        scope: Option<String>,
    ) -> Result<Vec<bus::Retained>, types::Error> {
        use crate::manifest::Scope;
        let known_scope = if topic.starts_with("kernel:") {
            return Err(self.deny(
                "bus.current",
                format!("`{topic}` is a kernel topic and has no retained values"),
            ));
        } else if let Some(rest) = topic.strip_prefix("contract:") {
            let Some((cid, name)) = rest.split_once('/') else {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    format!("topic `{topic}` must be `contract:<contract id>/<name>`"),
                ));
            };
            if !self.id.grants.may_use(cid) {
                return Err(self.deny(
                    "bus.current",
                    format!("contract `{cid}` is not in permissions.uses"),
                ));
            }
            crate::contracts::builtin_contracts()
                .get(cid)
                .and_then(|s| s.topics.get(name))
                .map(|t| t.scope)
        } else if let Some(rest) = topic.strip_prefix("plugin:") {
            let Some((pid, name)) = rest.split_once('/') else {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    format!("topic `{topic}` must be `plugin:<plugin id>/<name>`"),
                ));
            };
            if pid != self.id.plugin && self.id.grants.subscription(&topic).is_none() {
                return Err(self.deny(
                    "bus.current",
                    format!("topic `{topic}` is not in permissions.subscribe"),
                ));
            }
            if pid == self.id.plugin {
                self.id.topics.get(name).copied()
            } else {
                None
            }
        } else {
            return Err(err(
                ErrorCode::InvalidArgument,
                format!("topic `{topic}` must start with `plugin:` or `contract:`"),
            ));
        };

        let ws = match known_scope {
            Some(Scope::Core) => {
                if scope.is_some() {
                    return Err(err(
                        ErrorCode::InvalidArgument,
                        format!("topic `{topic}` is core-scoped and must not name a workspace"),
                    ));
                }
                None
            }
            Some(Scope::Workspace) => {
                let ws_id = match scope {
                    Some(w) => kumikit_protocol::model::WorkspaceId(w),
                    None => self.call_workspace.clone().ok_or_else(|| {
                        err(
                            ErrorCode::InvalidArgument,
                            format!("topic `{topic}` is workspace-scoped and needs a workspace id"),
                        )
                    })?,
                };
                self.check_workspace_readable("bus.current", &ws_id).await?;
                Some(ws_id)
            }
            None => match scope {
                Some(w) => {
                    let ws_id = kumikit_protocol::model::WorkspaceId(w);
                    self.check_workspace_readable("bus.current", &ws_id).await?;
                    Some(ws_id)
                }
                None => None,
            },
        };

        let rows = self
            .kernel
            .bus_current(&topic, ws.as_ref())
            .await
            .map_err(kernel_err)?;
        Ok(rows
            .into_iter()
            .map(|r| bus::Retained {
                publisher: r.publisher,
                key: r.key,
                kind: r.kind,
                data: r.data,
                time: r.time.0,
            })
            .collect())
    }
}

impl plugins::Host for HostState {
    async fn providers_of(
        &mut self,
        contract: String,
    ) -> Result<Vec<plugins::Provided>, types::Error> {
        if !self.id.grants.may_use(&contract) {
            return Err(self.deny(
                "plugins.providers-of",
                format!("contract `{contract}` is not in permissions.uses"),
            ));
        }
        let Some(host) = self
            .host
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .map(crate::lifecycle::PluginHost::from_inner)
        else {
            return Ok(Vec::new());
        };
        Ok(host
            .providers_of(&contract)
            .into_iter()
            .map(|(plugin, topics, methods)| plugins::Provided {
                plugin,
                topics,
                methods,
            })
            .collect())
    }

    async fn call(
        &mut self,
        target: String,
        contract: String,
        method: String,
        params: String,
    ) -> Result<String, types::Error> {
        if !self.id.grants.may_use(&contract) {
            return Err(self.deny(
                "plugins.call",
                format!("contract `{contract}` is not in permissions.uses"),
            ));
        }
        if serde_json::from_str::<serde_json::Value>(&params).is_err() {
            return Err(err(
                ErrorCode::InvalidArgument,
                "plugins.call params must be valid JSON",
            ));
        }
        let Some(host) = self
            .host
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .map(crate::lifecycle::PluginHost::from_inner)
        else {
            return Err(err(
                ErrorCode::Internal,
                "plugins.call requires a plugin host",
            ));
        };
        let req = crate::lifecycle::PluginCallRequest {
            caller: self.id.plugin.clone(),
            target,
            contract,
            method,
            params,
            workspace: self.call_workspace_ref.clone(),
            thread: self.call_thread.as_ref().map(|t| t.0.clone()),
            confirmer: self.confirmer.clone(),
            call_chain: if self.call_chain.is_empty() {
                vec![self.id.plugin.clone()]
            } else {
                self.call_chain.clone()
            },
            call_depth: self.call_depth,
            call_deadline: self.call_deadline,
        };
        let session = std::sync::Arc::clone(&self.session);
        session.cancellable(host.call_plugin_contract(req)).await?
    }
}

impl core::Host for HostState {
    async fn request(&mut self, method: String, params: String) -> Result<String, types::Error> {
        let access = self.access();
        let host = self
            .host
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .map(crate::lifecycle::PluginHost::from_inner);
        let session = std::sync::Arc::clone(&self.session);
        session
            .cancellable(super::core_request::handle(access, host, &method, &params))
            .await?
    }
}

// ---- WASI stdout/stderr to the log ----

/// Sends a guest's stdout or stderr to the core's log at debug level.
#[derive(Debug, Clone)]
pub(crate) struct LogStream {
    pub(crate) plugin: String,
    pub(crate) stream: &'static str,
}

impl wasmtime_wasi::cli::IsTerminal for LogStream {
    fn is_terminal(&self) -> bool {
        false
    }
}

impl wasmtime_wasi::cli::StdoutStream for LogStream {
    fn async_stream(&self) -> Box<dyn tokio::io::AsyncWrite + Send + Sync> {
        Box::new(self.clone())
    }
}

impl tokio::io::AsyncWrite for LogStream {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let text = String::from_utf8_lossy(buf);
        for line in text.lines().filter(|l| !l.is_empty()) {
            tracing::debug!(target: "plugin", plugin = %self.plugin, stream = self.stream, "{line}");
        }
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

// ---- timers ----

impl timers::Host for HostState {
    async fn set(
        &mut self,
        key: String,
        schedule: timers::Schedule,
    ) -> Result<Option<String>, Error> {
        use kumikit_kernel::schedule as ks;
        use timers::Missed;
        if !self.id.grants.schedules {
            return Err(self.deny("timers.set", "permissions.schedules is not granted".into()));
        }
        if key.starts_with(ks::MANIFEST_PREFIX) {
            return Err(err(
                ErrorCode::InvalidArgument,
                format!(
                    "keys starting with `{}` belong to the manifest",
                    ks::MANIFEST_PREFIX
                ),
            ));
        }
        let spec = ks::Spec {
            cron: schedule.cron,
            zone: schedule.time_zone,
            description: schedule.description,
            missed: match schedule.missed {
                Missed::Skip => ks::Missed::Skip,
                Missed::Once => ks::Missed::Once,
            },
        };
        let kernel = self.kernel.clone();
        let plugin = self.id.plugin.clone();
        kernel
            .schedule_set(
                &plugin,
                &key,
                spec,
                ks::Source::Plugin,
                jiff::Timestamp::now(),
            )
            .await
            .map_err(kernel_err)
    }

    async fn delete(&mut self, key: String) -> Result<(), Error> {
        if !self.id.grants.schedules {
            return Err(self.deny(
                "timers.delete",
                "permissions.schedules is not granted".into(),
            ));
        }
        if key.starts_with(kumikit_kernel::schedule::MANIFEST_PREFIX) {
            return Err(err(
                ErrorCode::InvalidArgument,
                "manifest schedules cannot be deleted",
            ));
        }
        let kernel = self.kernel.clone();
        let plugin = self.id.plugin.clone();
        kernel
            .schedule_delete(&plugin, &key)
            .await
            .map_err(kernel_err)
    }

    async fn list(&mut self) -> Result<Vec<timers::Info>, Error> {
        use timers::{Info, Missed, Schedule};
        if !self.id.grants.schedules {
            return Err(self.deny("timers.list", "permissions.schedules is not granted".into()));
        }
        let kernel = self.kernel.clone();
        let plugin = self.id.plugin.clone();
        let rows = kernel.schedule_list().await.map_err(kernel_err)?;
        Ok(rows
            .into_iter()
            .filter(|r| r.plugin == plugin)
            .map(|r| Info {
                key: r.key,
                schedule: Schedule {
                    cron: r.spec.cron,
                    time_zone: r.spec.zone,
                    description: r.spec.description,
                    missed: match r.spec.missed {
                        kumikit_kernel::schedule::Missed::Skip => Missed::Skip,
                        kumikit_kernel::schedule::Missed::Once => Missed::Once,
                    },
                },
                enabled: r.enabled,
                next_run: r.next_run,
            })
            .collect())
    }
}

impl pty::Host for HostState {
    async fn open(&mut self, req: pty::OpenRequest) -> Result<pty::SessionInfo, Error> {
        let Some(workspace) = self.call_workspace.clone() else {
            return Err(self.deny(
                "pty.open",
                "a PTY can only be opened for a workspace".into(),
            ));
        };
        let ctx = process::PtyContext {
            plugin: &self.id.plugin,
            workspace,
            grants: &self.id.grants,
            workspaces: &self.id.workspaces,
        };
        let request = process::PtyOpenRequest {
            program: req.program,
            args: req.args,
            cwd: req.cwd,
            cols: req.cols,
            rows: req.rows,
            title: req.title,
            env: req.env,
        };
        let info = self
            .kernel
            .supervisor()
            .open_pty(&ctx, request)
            .await
            .map_err(|e| self.process_refused("pty.open", e))?;
        Ok(pty::SessionInfo {
            id: info.id,
            workspace: info.workspace.0,
            program: info.program,
            title: info.title,
            cols: info.cols,
            rows: info.rows,
        })
    }
}
