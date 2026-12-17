//! Running components (`docs/spec/04-plugin-host.md#execution-model`).
//!
//! - [`Runtime`] creates the engine and linkers on first use, so a core whose plugins
//!   are never used does no WASM work at all.
//! - [`Runtime::prepare`] compiles a component (into the cache) and checks that its
//!   imports can be satisfied and its exports match plugin API 0.6; enabling a plugin
//!   calls it, so problems show at install time, and activation loads compiled code.
//! - [`Instance`] is one component instance driven by its own task: calls are sent to
//!   it and run one at a time. A caller that stops waiting never interrupts a guest
//!   mid-call; a trap or limit breach ends the instance and kills its processes.

pub mod bindings;
pub mod client;
pub mod core_request;
pub mod files;
pub mod host;
pub mod outbound;
pub mod search;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use kumikit_kernel::Kernel;
use kumikit_kernel::process::OwnerId;
use tokio::sync::{mpsc, oneshot};
use wasmtime::Store;
use wasmtime::component::{Component, HasSelf, Linker, ResourceTable};
use wasmtime_wasi::{FsPerms, WasiCtx};

use crate::engine::{self, EngineConfig, Limits, PluginEngine, TickGuard};
use bindings::plugin::kumikit::host::types::{Error as GuestError, ErrorCode};
use bindings::plugin::kumikit::plugin::types as wit;
pub use bindings::plugin::kumikit::plugin::types::{
    McpServer, ProviderRef, SessionConfig, UserInput, WorkspaceRef,
};
pub use host::{ConfirmPrompt, Confirmer, HostState, Identity, SessionShared};

/// Where a guest's data directory appears inside the sandbox.
pub const GUEST_DATA_DIR: &str = "/data";

/// The plugin world (ADR 0052).
pub const WORLD_PLUGIN: &str = "kumikit:plugin/plugin@0.6.0";
/// The provider world: the plugin world plus the `provider` export and `input` import.
pub const WORLD_PROVIDER: &str = "kumikit:plugin/provider-plugin@0.6.0";

/// A failure to compile or link a component.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct PrepareError(pub String);

/// Why a call into an instance did not return a value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// The guest trapped or broke a limit; the instance is gone.
    #[error("plugin {plugin} failed: {message}")]
    Trap {
        /// The plugin.
        plugin: String,
        /// What happened.
        message: String,
        /// Whether the call-time limit stopped it.
        timed_out: bool,
    },
    /// The instance ended earlier (after a trap, or it was stopped).
    #[error("plugin instance is no longer running")]
    Gone,
    /// The plugin does not implement the world this call needs.
    #[error("plugin does not implement {0}")]
    WrongWorld(&'static str),
}

/// What a command returned: a message and a view (JSON text) to show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandResult {
    /// A short message.
    pub message: Option<String>,
    /// A declarative view, as JSON text.
    pub view: Option<String>,
}

/// A tool gateway call (`rpc.handle("tool/<name>")`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    /// The tool's name in the manifest.
    pub name: String,
    /// Its input, JSON text.
    pub input: String,
    /// The calling thread.
    pub thread: String,
    /// The calling thread's checkout root.
    pub workspace_root: String,
}

/// What a tool returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    /// Text for the agent.
    pub text: String,
    /// Structured result, JSON text.
    pub structured: Option<String>,
    /// The tool failed.
    pub is_error: bool,
}

/// A compiled, linked component, ready to instantiate.
#[derive(Clone)]
pub enum Prepared {
    /// `kumikit:plugin/plugin@0.6.0`.
    Plugin(bindings::plugin::PluginPre<HostState>),
    /// `kumikit:plugin/provider-plugin@0.6.0`.
    Provider(bindings::provider::ProviderPluginPre<HostState>),
}

impl Prepared {
    /// Whether this component exports the provider interface.
    pub fn is_provider(&self) -> bool {
        matches!(self, Prepared::Provider(_))
    }
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Prepared::Plugin(_) => "Prepared::Plugin",
            Prepared::Provider(_) => "Prepared::Provider",
        })
    }
}

struct Linkers {
    engine: PluginEngine,
    plugin: Linker<HostState>,
    provider: Linker<HostState>,
}

/// The lazily started WASM runtime.
pub struct Runtime {
    config: EngineConfig,
    cache_dir: PathBuf,
    linkers: OnceLock<Result<Linkers, String>>,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runtime")
            .field("started", &self.is_started())
            .finish_non_exhaustive()
    }
}

/// The host imports, added one interface at a time so `wasi:io/poll` stays linked once,
/// by wasmtime-wasi.
fn add_imports(l: &mut Linker<HostState>) -> wasmtime::Result<()> {
    use bindings::plugin::kumikit::{host, plugin};
    type D = HasSelf<HostState>;
    host::types::add_to_linker::<HostState, D>(l, |s| s)?;
    host::log::add_to_linker::<HostState, D>(l, |s| s)?;
    host::kv::add_to_linker::<HostState, D>(l, |s| s)?;
    host::secrets::add_to_linker::<HostState, D>(l, |s| s)?;
    host::settings::add_to_linker::<HostState, D>(l, |s| s)?;
    host::process::add_to_linker::<HostState, D>(l, |s| s)?;
    host::pty::add_to_linker::<HostState, D>(l, |s| s)?;
    host::files::add_to_linker::<HostState, D>(l, |s| s)?;
    host::search::add_to_linker::<HostState, D>(l, |s| s)?;
    host::timers::add_to_linker::<HostState, D>(l, |s| s)?;
    host::bus::add_to_linker::<HostState, D>(l, |s| s)?;
    host::plugins::add_to_linker::<HostState, D>(l, |s| s)?;
    host::core::add_to_linker::<HostState, D>(l, |s| s)?;
    host::events::add_to_linker::<HostState, D>(l, |s| s)?;
    plugin::types::add_to_linker::<HostState, D>(l, |s| s)?;
    Ok(())
}

fn wasi_linker(engine: &wasmtime::Engine) -> wasmtime::Result<Linker<HostState>> {
    let mut linker = Linker::new(engine);
    wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
    wasmtime_wasi_http::p2::add_only_http_to_linker_async(&mut linker)?;
    Ok(linker)
}

/// The `kumikit:` packages a component names that are not plugin API 0.6, for an error
/// that says what to do instead of which import is missing.
fn retired_packages(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = names
        .filter(|n| n.starts_with("kumikit:") && !n.ends_with("@0.6.0"))
        .collect();
    out.sort();
    out.dedup();
    out
}

impl Runtime {
    /// A runtime that will keep compiled code in `cache_dir`. Starts nothing.
    pub fn new(config: EngineConfig, cache_dir: impl Into<PathBuf>) -> Self {
        Runtime {
            config,
            cache_dir: cache_dir.into(),
            linkers: OnceLock::new(),
        }
    }

    /// Whether the engine exists yet.
    pub fn is_started(&self) -> bool {
        self.linkers.get().is_some()
    }

    fn linkers(&self) -> Result<&Linkers, PrepareError> {
        self.linkers
            .get_or_init(|| {
                std::fs::create_dir_all(&self.cache_dir).map_err(|e| e.to_string())?;
                let engine =
                    PluginEngine::new(&self.config, &self.cache_dir).map_err(|e| e.to_string())?;
                let mut plugin = wasi_linker(engine.engine()).map_err(|e| e.to_string())?;
                add_imports(&mut plugin).map_err(|e| e.to_string())?;
                let mut provider = wasi_linker(engine.engine()).map_err(|e| e.to_string())?;
                add_imports(&mut provider).map_err(|e| e.to_string())?;
                bindings::provider::kumikit::plugin::input::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut provider, |s| s)
                .map_err(|e| e.to_string())?;
                tracing::debug!("WASM engine started");
                Ok(Linkers {
                    engine,
                    plugin,
                    provider,
                })
            })
            .as_ref()
            .map_err(|e| PrepareError(format!("cannot start the WASM engine: {e}")))
    }

    /// Compiles the component at `wasm` and links it for the world its exports name: a
    /// component that exports `provider` is a provider. Fails for a component built for
    /// an earlier plugin API.
    pub async fn prepare(&self, wasm: &Path) -> Result<Prepared, PrepareError> {
        let linkers = self.linkers()?;
        let engine = linkers.engine.engine().clone();
        let path = wasm.to_path_buf();
        let component = tokio::task::spawn_blocking(move || Component::from_file(&engine, &path))
            .await
            .map_err(|e| PrepareError(e.to_string()))?
            .map_err(|e| PrepareError(format!("not a valid component: {e:#}")))?;
        let eng = linkers.engine.engine();
        let ty = component.component_type();
        let retired = retired_packages(
            ty.imports(eng)
                .map(|(n, _)| n.to_owned())
                .chain(ty.exports(eng).map(|(n, _)| n.to_owned())),
        );
        if !retired.is_empty() {
            return Err(PrepareError(format!(
                "the component is built for an earlier plugin API ({}); this core runs plugin API 0.6 only: rebuild it with the 0.6 SDK",
                retired.join(", ")
            )));
        }
        let unsupported = |e: wasmtime::Error| {
            PrepareError(format!(
                "the component needs something this core does not provide: {e:#}"
            ))
        };
        let exports_provider = ty
            .exports(eng)
            .any(|(name, _)| name == "kumikit:plugin/provider@0.6.0");
        if exports_provider {
            let pre = linkers
                .provider
                .instantiate_pre(&component)
                .map_err(unsupported)?;
            bindings::provider::ProviderPluginPre::new(pre)
                .map(Prepared::Provider)
                .map_err(|e| PrepareError(format!("does not implement {WORLD_PROVIDER}: {e:#}")))
        } else {
            let pre = linkers
                .plugin
                .instantiate_pre(&component)
                .map_err(unsupported)?;
            bindings::plugin::PluginPre::new(pre)
                .map(Prepared::Plugin)
                .map_err(|e| PrepareError(format!("does not implement {WORLD_PLUGIN}: {e:#}")))
        }
    }

    fn engine(&self) -> Result<&PluginEngine, PrepareError> {
        Ok(&self.linkers()?.engine)
    }
}

/// Opaque weak reference back to the owning [`crate::lifecycle::PluginHost`].
#[derive(Clone)]
pub struct HostRef(pub(crate) Weak<crate::lifecycle::Inner>);

impl std::fmt::Debug for HostRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostRef").finish_non_exhaustive()
    }
}

/// How to start an instance.
#[derive(Debug, Clone)]
pub struct InstanceConfig {
    /// Who it is and what it may do.
    pub identity: Identity,
    /// Its private data directory on the host (created if missing).
    pub data_dir: PathBuf,
    /// Linear memory limit, bytes.
    pub memory: usize,
    /// Guest time per call.
    pub call_timeout: std::time::Duration,
    /// Session state shared with the host side of a provider.
    pub session: Arc<SessionShared>,
    /// The plugin's settings schema file, if it has one (`kumikit:host/settings`).
    pub settings_schema: Option<PathBuf>,
    /// Isolated empty directory for `list-models` probes, exposed as `KUMIKIT_PROBE_DIR`.
    pub probe_dir: Option<PathBuf>,
    /// Weak reference back to the owning plugin host (for `plugins.*` and `core.request`).
    pub host: Option<HostRef>,
}

/// A model a provider offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// Id.
    pub id: String,
    /// Display label.
    pub label: String,
    /// Capability strings.
    pub capabilities: Vec<String>,
}

/// The settings each model offers, by model id.
pub type ModelOptions =
    std::collections::HashMap<String, Vec<kumikit_protocol::methods::ModelOption>>;

enum Bindings {
    Plugin(bindings::plugin::Plugin),
    Provider(bindings::provider::ProviderPlugin),
}

/// Runs the same expression on either world's bindings.
macro_rules! on_both {
    ($b:expr, $p:ident => $e:expr) => {
        match $b {
            Bindings::Plugin($p) => $e,
            Bindings::Provider($p) => $e,
        }
    };
}

/// Host-stamped identity of the caller for an `rpc.handle` call (ADR 0052).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// The kernel (timers, tool gateway, internal dispatch).
    Kernel,
    /// A connected client.
    Client,
    /// Another plugin calling via `plugins.call`.
    Plugin(String),
}

/// The context passed to a plugin's `rpc.handle`.
#[derive(Debug, Clone)]
pub struct RpcContext {
    /// Host-stamped caller identity.
    pub caller: Caller,
    /// Acting workspace, when workspace-scoped.
    pub workspace: Option<WorkspaceRef>,
    /// Thread id, when the call has a thread context.
    pub thread: Option<String>,
    /// Provider ref, when the call was routed for a qualified provider id.
    pub provider: Option<ProviderRef>,
}

impl RpcContext {
    /// A context for `caller` with nothing else set.
    pub fn of(caller: Caller) -> Self {
        RpcContext {
            caller,
            workspace: None,
            thread: None,
            provider: None,
        }
    }

    fn to_wit(&self) -> wit::CallContext {
        wit::CallContext {
            caller: match &self.caller {
                Caller::Kernel => wit::Caller::Kernel,
                Caller::Client => wit::Caller::Client,
                Caller::Plugin(id) => wit::Caller::Plugin(id.clone()),
            },
            workspace: self.workspace.clone(),
            thread: self.thread.clone(),
            provider: self.provider.clone(),
        }
    }
}

/// Per-call metadata for `plugins.call` chains (ADR 0052 §5).
#[derive(Debug, Default)]
pub struct CallFrame {
    /// Confirmation handler routed to the calling client connection, if any.
    pub confirmer: Option<Arc<dyn Confirmer>>,
    /// Active plugin ids on the call stack (used to detect re-entry).
    pub call_chain: Vec<String>,
    /// Number of nested `plugins.call` hops so far (max 4).
    pub call_depth: usize,
    /// Shared wall-clock deadline across the call chain.
    pub call_deadline: Option<tokio::time::Instant>,
    /// Set to `true` once the instance task begins executing this call.
    pub started: Option<Arc<AtomicBool>>,
    /// Set to `true` by the caller if the deadline expired while queued.
    pub aborted: Option<Arc<AtomicBool>>,
}

type Job = Box<
    dyn for<'a> FnOnce(
            &'a mut Store<HostState>,
            &'a Bindings,
        ) -> std::pin::Pin<Box<dyn Future<Output = bool> + Send + 'a>>
        + Send,
>;

/// One running component instance. Dropping the last handle stops its task and kills
/// its processes.
#[derive(Debug, Clone)]
pub struct Instance {
    inner: Arc<InstanceInner>,
}

#[derive(Debug)]
struct InstanceInner {
    jobs: mpsc::Sender<Job>,
    stopped: tokio::sync::watch::Receiver<bool>,
    plugin: String,
    owner: OwnerId,
    kernel: Kernel,
    in_flight: Arc<AtomicUsize>,
    owned_resources: Arc<AtomicUsize>,
    session: Arc<SessionShared>,
}

impl Drop for InstanceInner {
    fn drop(&mut self) {
        let (kernel, owner) = (self.kernel.clone(), self.owner.clone());
        // Kill in the background; the runtime may be shutting down, in which case the
        // trees are killed by their handles' drops anyway.
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move { kernel.supervisor().kill_owner(&owner).await });
        }
    }
}

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

fn trap(plugin: &str, store: &Store<HostState>, e: &wasmtime::Error) -> CallError {
    let timed_out = store.data().limits.timed_out();
    let message = if timed_out {
        "it ran longer than its call time limit without returning to the host".to_owned()
    } else {
        format!("{e:#}")
    };
    CallError::Trap {
        plugin: plugin.to_owned(),
        message,
        timed_out,
    }
}

impl Instance {
    /// Instantiates `prepared` and starts its task. Does not call `activate`.
    pub async fn start(
        runtime: &Runtime,
        prepared: &Prepared,
        config: InstanceConfig,
        kernel: Kernel,
    ) -> Result<Instance, CallError> {
        let plugin = config.identity.plugin.clone();
        let failed = |message: String| CallError::Trap {
            plugin: plugin.clone(),
            message,
            timed_out: false,
        };
        let engine = runtime.engine().map_err(|e| failed(e.0))?;
        let data_dir = config.data_dir.clone();
        tokio::task::spawn_blocking(move || std::fs::create_dir_all(&data_dir))
            .await
            .map_err(|e| failed(e.to_string()))?
            .map_err(|e| failed(format!("cannot create the data directory: {e}")))?;
        let mut wasi = WasiCtx::builder();
        wasi.stdout(host::LogStream {
            plugin: plugin.clone(),
            stream: "stdout",
        })
        .stderr(host::LogStream {
            plugin: plugin.clone(),
            stream: "stderr",
        })
        .allow_tcp(false)
        .allow_udp(false)
        .allow_ip_name_lookup(false)
        .socket_addr_check(|_, _| Box::pin(async { false }))
        .preopened_dir(&config.data_dir, GUEST_DATA_DIR, FsPerms::ReadWrite)
        .map_err(|e| failed(format!("cannot open the data directory: {e:#}")))?;
        if let Some(probe_dir) = &config.probe_dir {
            wasi.env("KUMIKIT_PROBE_DIR", probe_dir.to_string_lossy());
        }
        let owner = OwnerId(format!(
            "{plugin}#{}",
            NEXT_OWNER.fetch_add(1, Ordering::Relaxed)
        ));
        let owned_resources = Arc::new(AtomicUsize::new(0));
        let session_handle = Arc::clone(&config.session);
        let state = HostState {
            wasi: wasi.build(),
            http: wasmtime_wasi_http::WasiHttpCtx::new(),
            outbound: outbound::Outbound {
                plugin: config.identity.plugin.clone(),
                network: config.identity.grants.network.clone(),
            },
            table: ResourceTable::new(),
            limits: Limits::new(config.memory, config.call_timeout),
            kernel: kernel.clone(),
            id: config.identity,
            owner: owner.clone(),
            session: config.session,
            settings_schema: config.settings_schema,
            call_workspace: None,
            call_thread: None,
            confirmer: None,
            owned_resources: Arc::clone(&owned_resources),
            host: config.host.map(|h| h.0),
            call_workspace_ref: None,
            call_chain: Vec::new(),
            call_depth: 0,
            call_deadline: None,
        };
        let mut store = Store::new(engine.engine(), state);
        engine::apply_limits(&mut store);
        let tick = engine.ticking();
        let bindings = match prepared {
            Prepared::Plugin(pre) => pre
                .instantiate_async(&mut store)
                .await
                .map(Bindings::Plugin),
            Prepared::Provider(pre) => pre
                .instantiate_async(&mut store)
                .await
                .map(Bindings::Provider),
        }
        .map_err(|e| trap(&plugin, &store, &e))?;

        let (jobs, rx) = mpsc::channel::<Job>(8);
        let (stopped_tx, stopped) = tokio::sync::watch::channel(false);
        tokio::spawn(run(store, bindings, rx, tick, stopped_tx));
        Ok(Instance {
            inner: Arc::new(InstanceInner {
                jobs,
                stopped,
                plugin,
                owner,
                kernel,
                in_flight: Arc::new(AtomicUsize::new(0)),
                owned_resources,
                session: session_handle,
            }),
        })
    }

    /// The shared session/cancellation handle for this instance.
    pub fn session(&self) -> &Arc<SessionShared> {
        &self.inner.session
    }

    /// Whether a call is currently running or this instance holds plugin-owned resources
    /// (such as open file watches) that prevent idle unloading (ADR 0040).
    pub fn is_busy(&self) -> bool {
        self.inner.in_flight.load(Ordering::Acquire) > 0
            || self.inner.owned_resources.load(Ordering::Acquire) > 0
    }

    /// Number of open plugin-owned resources (file watches, etc.) held by this instance.
    pub fn owned_resources(&self) -> usize {
        self.inner.owned_resources.load(Ordering::Acquire)
    }

    /// Becomes `true` once the instance's task has dropped its store (closing its
    /// preopened data directory handle on Windows).
    pub fn stopped(&self) -> tokio::sync::watch::Receiver<bool> {
        self.inner.stopped.clone()
    }

    /// The supervisor owner of this instance's processes.
    pub fn owner(&self) -> &OwnerId {
        &self.inner.owner
    }

    /// The plugin whose code runs.
    pub fn plugin(&self) -> &str {
        &self.inner.plugin
    }

    /// Runs `f` on the instance's task. `f` returns the value and whether the instance
    /// is still usable.
    async fn call<T: Send + 'static>(
        &self,
        f: impl for<'a> FnOnce(
            &'a mut Store<HostState>,
            &'a Bindings,
        ) -> std::pin::Pin<
            Box<dyn Future<Output = (Result<T, CallError>, bool)> + Send + 'a>,
        > + Send
        + 'static,
    ) -> Result<T, CallError> {
        struct InFlight(Arc<AtomicUsize>);
        impl Drop for InFlight {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::AcqRel);
            }
        }
        self.inner.in_flight.fetch_add(1, Ordering::AcqRel);
        let _guard = InFlight(Arc::clone(&self.inner.in_flight));
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move |store, b| {
            Box::pin(async move {
                let (result, alive) = f(store, b).await;
                let _ = tx.send(result);
                alive
            })
        });
        self.inner
            .jobs
            .send(job)
            .await
            .map_err(|_| CallError::Gone)?;
        rx.await.map_err(|_| CallError::Gone)?
    }

    /// Calls `activate`.
    pub async fn activate(&self) -> Result<Result<(), GuestError>, CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                let r =
                    on_both!(b, p => p.kumikit_plugin_lifecycle().call_activate(&mut *store).await);
                finish(&plugin, store, r)
            })
        })
        .await
    }

    /// Calls `deactivate`.
    pub async fn deactivate(&self) -> Result<(), CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                let r = on_both!(b, p => p.kumikit_plugin_lifecycle().call_deactivate(&mut *store).await);
                finish(&plugin, store, r)
            })
        })
        .await
    }

    /// Calls `rpc.handle` for a client, acting for `workspace` (its root) during the call.
    pub async fn handle_rpc(
        &self,
        method: String,
        params: String,
        workspace: Option<WorkspaceRef>,
        confirmer: Option<Arc<dyn Confirmer>>,
    ) -> Result<Result<String, GuestError>, CallError> {
        let ctx = RpcContext {
            workspace,
            ..RpcContext::of(Caller::Client)
        };
        self.handle_rpc_with_context(method, params, ctx, confirmer)
            .await
    }

    /// Calls `rpc.handle` with a full [`RpcContext`] (plugin methods, contract methods
    /// and plugin-to-plugin calls).
    pub async fn handle_rpc_with_context(
        &self,
        method: String,
        params: String,
        ctx: RpcContext,
        confirmer: Option<Arc<dyn Confirmer>>,
    ) -> Result<Result<String, GuestError>, CallError> {
        self.handle_rpc_frame(
            method,
            params,
            ctx,
            CallFrame {
                confirmer,
                ..CallFrame::default()
            },
        )
        .await
    }

    /// Calls `rpc.handle` with a full [`RpcContext`] and [`CallFrame`] (propagating the
    /// call chain, depth, wall-clock deadline and cancellation flags).
    pub async fn handle_rpc_frame(
        &self,
        method: String,
        params: String,
        ctx: RpcContext,
        frame: CallFrame,
    ) -> Result<Result<String, GuestError>, CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                if frame
                    .aborted
                    .as_ref()
                    .is_some_and(|a| a.load(Ordering::Acquire))
                {
                    return (
                        Ok(Err(host::err(
                            ErrorCode::Cancelled,
                            "plugin call expired before starting",
                        ))),
                        true,
                    );
                }
                if let Some(started) = &frame.started {
                    started.store(true, Ordering::Release);
                }
                store.data().session.clear_cancel();
                // Provider-routed contract calls run in a short-lived probe instance whose
                // workspace is the isolated empty `probe_dir`: keep it when the call
                // carries no explicit workspace (ADR 0052 §5).
                let (acting, prev_ws) = if ctx.workspace.is_none() && ctx.provider.is_some() {
                    (
                        store.data().id.workspaces.clone(),
                        store.data().call_workspace.clone(),
                    )
                } else {
                    act_for(store, ctx.workspace.as_ref())
                };
                let prev_ws_ref = std::mem::replace(
                    &mut store.data_mut().call_workspace_ref,
                    ctx.workspace.clone(),
                );
                let prev_confirm =
                    std::mem::replace(&mut store.data_mut().confirmer, frame.confirmer);
                let prev_thread = std::mem::replace(
                    &mut store.data_mut().call_thread,
                    ctx.thread
                        .as_ref()
                        .map(|t| kumikit_protocol::model::ThreadId(t.clone())),
                );
                let chain = if frame.call_chain.is_empty() {
                    vec![plugin.clone()]
                } else {
                    frame.call_chain
                };
                let prev_chain = std::mem::replace(&mut store.data_mut().call_chain, chain);
                let prev_depth =
                    std::mem::replace(&mut store.data_mut().call_depth, frame.call_depth);
                let prev_deadline =
                    std::mem::replace(&mut store.data_mut().call_deadline, frame.call_deadline);
                let wit_ctx = ctx.to_wit();
                let r = on_both!(b, p => p
                    .kumikit_plugin_rpc()
                    .call_handle(&mut *store, &method, &params, &wit_ctx)
                    .await);
                let data = store.data_mut();
                data.call_deadline = prev_deadline;
                data.call_depth = prev_depth;
                data.call_chain = prev_chain;
                data.call_thread = prev_thread;
                data.call_workspace_ref = prev_ws_ref;
                restore_call_scope(store, acting, prev_ws, prev_confirm);
                finish(&plugin, store, r)
            })
        })
        .await
    }

    /// Delivers one bus event to the plugin's `subscriber.on-event` export.
    pub async fn deliver_bus_event(
        &self,
        event: wit::BusEvent,
    ) -> Result<Result<(), GuestError>, CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                let prev_chain =
                    std::mem::replace(&mut store.data_mut().call_chain, vec![plugin.clone()]);
                let prev_depth = std::mem::replace(&mut store.data_mut().call_depth, 0);
                let prev_deadline = store.data_mut().call_deadline.take();
                let r = on_both!(b, p => p
                    .kumikit_plugin_subscriber()
                    .call_on_event(&mut *store, &event)
                    .await);
                let data = store.data_mut();
                data.call_deadline = prev_deadline;
                data.call_depth = prev_depth;
                data.call_chain = prev_chain;
                finish(&plugin, store, r)
            })
        })
        .await
    }

    /// Runs a command through `rpc.handle("command/<id>")`, acting for `workspace`.
    pub async fn run_command(
        &self,
        id: String,
        args: String,
        workspace: Option<WorkspaceRef>,
        confirmer: Option<Arc<dyn Confirmer>>,
    ) -> Result<Result<CommandResult, GuestError>, CallError> {
        let r = self
            .handle_rpc(format!("command/{id}"), args, workspace, confirmer)
            .await?;
        Ok(r.and_then(|raw| parse_command_result(&raw)))
    }

    /// Fires a timer through `rpc.handle("timer/<key>")`.
    pub async fn fire_timer(
        &self,
        key: String,
        due: String,
    ) -> Result<Result<(), GuestError>, CallError> {
        let params = serde_json::json!({ "due": due }).to_string();
        let r = self
            .handle_rpc_with_context(
                format!("timer/{key}"),
                params,
                RpcContext::of(Caller::Kernel),
                None,
            )
            .await?;
        Ok(r.map(|_| ()))
    }

    /// Calls a tool through `rpc.handle("tool/<name>")`, acting for the thread's checkout
    /// root during the call.
    pub async fn call_tool(
        &self,
        call: ToolCall,
    ) -> Result<Result<ToolResult, GuestError>, CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                let acting = std::mem::replace(
                    &mut store.data_mut().id.workspaces,
                    vec![PathBuf::from(&call.workspace_root)],
                );
                let call_ws = store
                    .data()
                    .kernel
                    .thread_workspace(&kumikit_protocol::model::ThreadId(call.thread.clone()))
                    .await
                    .ok();
                let ws_ref = call_ws.as_ref().map(|id| WorkspaceRef {
                    id: id.0.clone(),
                    root: call.workspace_root.clone(),
                });
                let prev_call_ws = std::mem::replace(&mut store.data_mut().call_workspace, call_ws);
                let prev_ws_ref =
                    std::mem::replace(&mut store.data_mut().call_workspace_ref, ws_ref.clone());
                let prev_call_thread = store
                    .data_mut()
                    .call_thread
                    .replace(kumikit_protocol::model::ThreadId(call.thread.clone()));
                let prev_chain =
                    std::mem::replace(&mut store.data_mut().call_chain, vec![plugin.clone()]);
                let prev_depth = std::mem::replace(&mut store.data_mut().call_depth, 0);
                let prev_deadline = store.data_mut().call_deadline.take();
                let wit_ctx = RpcContext {
                    workspace: ws_ref,
                    thread: Some(call.thread.clone()),
                    ..RpcContext::of(Caller::Kernel)
                }
                .to_wit();
                let method = format!("tool/{}", call.name);
                let r = on_both!(b, p => p
                    .kumikit_plugin_rpc()
                    .call_handle(&mut *store, &method, &call.input, &wit_ctx)
                    .await)
                .map(|r| r.and_then(|raw| parse_tool_result(&raw)));
                let data = store.data_mut();
                data.call_deadline = prev_deadline;
                data.call_depth = prev_depth;
                data.call_chain = prev_chain;
                data.call_thread = prev_call_thread;
                data.call_workspace_ref = prev_ws_ref;
                data.call_workspace = prev_call_ws;
                data.id.workspaces = acting;
                finish(&plugin, store, r)
            })
        })
        .await
    }

    /// Calls `list-models`; also returns the settings the guest attached to its models.
    pub async fn list_models(
        &self,
        provider: ProviderRef,
    ) -> Result<Result<(Vec<Model>, ModelOptions), GuestError>, CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                let Bindings::Provider(p) = b else {
                    return (Err(CallError::WrongWorld(WORLD_PROVIDER)), true);
                };
                let r = p
                    .kumikit_plugin_provider()
                    .call_list_models(&mut *store, &provider)
                    .await
                    .map(|res| res.map(split_models));
                finish(&plugin, store, r)
            })
        })
        .await
    }

    /// Calls `start-session`.
    pub async fn start_session(
        &self,
        provider: ProviderRef,
        config: SessionConfig,
    ) -> Result<Result<String, GuestError>, CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                let Bindings::Provider(p) = b else {
                    return (Err(CallError::WrongWorld(WORLD_PROVIDER)), true);
                };
                let r = p
                    .kumikit_plugin_provider()
                    .call_start_session(&mut *store, &provider, &config)
                    .await;
                finish(&plugin, store, r)
            })
        })
        .await
    }

    /// Calls `send`; returns when the guest's turn is over.
    pub async fn send(
        &self,
        session: String,
        input: UserInput,
    ) -> Result<Result<(), GuestError>, CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                let Bindings::Provider(p) = b else {
                    return (Err(CallError::WrongWorld(WORLD_PROVIDER)), true);
                };
                let r = p
                    .kumikit_plugin_provider()
                    .call_send(&mut *store, &session, &input)
                    .await;
                finish(&plugin, store, r)
            })
        })
        .await
    }

    /// Calls `end-session`.
    pub async fn end_session(&self, session: String) -> Result<(), CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                let Bindings::Provider(p) = b else {
                    return (Err(CallError::WrongWorld(WORLD_PROVIDER)), true);
                };
                let r = p
                    .kumikit_plugin_provider()
                    .call_end_session(&mut *store, &session)
                    .await;
                finish(&plugin, store, r)
            })
        })
        .await
    }
}

fn split_models(models: Vec<wit::Model>) -> (Vec<Model>, ModelOptions) {
    let mut out = Vec::with_capacity(models.len());
    let mut opts = ModelOptions::new();
    for m in models {
        if !m.options.is_empty() {
            opts.insert(
                m.id.clone(),
                m.options
                    .into_iter()
                    .map(|o| kumikit_protocol::methods::ModelOption {
                        id: o.id,
                        label: o.label,
                        kind: o.kind,
                        values: o
                            .values
                            .into_iter()
                            .map(|v| kumikit_protocol::methods::ModelOptionValue {
                                value: v.value,
                                label: v.label,
                                description: v.description,
                            })
                            .collect(),
                        default: o.default,
                    })
                    .collect(),
            );
        }
        out.push(Model {
            id: m.id,
            label: m.label,
            capabilities: m.capabilities,
        });
    }
    (out, opts)
}

/// A JSON object or string as JSON text: views and structured results may arrive either
/// way.
fn json_text(v: serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s,
        other => other.to_string(),
    }
}

fn parse_command_result(raw: &str) -> Result<CommandResult, GuestError> {
    #[derive(serde::Deserialize)]
    struct Wire {
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        view: Option<serde_json::Value>,
    }
    let parsed: Wire = serde_json::from_str(raw).map_err(|e| {
        host::err(
            ErrorCode::InvalidArgument,
            format!("command result is not valid JSON: {e}"),
        )
    })?;
    Ok(CommandResult {
        message: parsed.message,
        view: parsed.view.map(json_text),
    })
}

fn parse_tool_result(raw: &str) -> Result<ToolResult, GuestError> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Wire {
        text: String,
        #[serde(default)]
        structured: Option<serde_json::Value>,
        #[serde(default)]
        is_error: bool,
    }
    let parsed: Wire = serde_json::from_str(raw).map_err(|e| {
        host::err(
            ErrorCode::InvalidArgument,
            format!("tool result is not valid JSON: {e}"),
        )
    })?;
    Ok(ToolResult {
        text: parsed.text,
        structured: parsed.structured.map(json_text),
        is_error: parsed.is_error,
    })
}

/// Makes the instance act for `workspace` (or none) for one call; returns what it acted
/// for before, to restore afterwards.
fn act_for(
    store: &mut Store<HostState>,
    workspace: Option<&WorkspaceRef>,
) -> (Vec<PathBuf>, Option<kumikit_protocol::model::WorkspaceId>) {
    let now = workspace
        .map(|w| vec![PathBuf::from(&w.root)])
        .unwrap_or_default();
    let ws_id = workspace.map(|w| kumikit_protocol::model::WorkspaceId(w.id.clone()));
    let prev_roots = std::mem::replace(&mut store.data_mut().id.workspaces, now);
    let prev_ws = std::mem::replace(&mut store.data_mut().call_workspace, ws_id);
    (prev_roots, prev_ws)
}

fn restore_call_scope(
    store: &mut Store<HostState>,
    acting: Vec<PathBuf>,
    prev_ws: Option<kumikit_protocol::model::WorkspaceId>,
    prev_confirm: Option<Arc<dyn Confirmer>>,
) {
    let data = store.data_mut();
    data.id.workspaces = acting;
    data.call_workspace = prev_ws;
    data.confirmer = prev_confirm;
}

fn finish<T>(
    plugin: &str,
    store: &Store<HostState>,
    r: wasmtime::Result<T>,
) -> (Result<T, CallError>, bool) {
    match r {
        Ok(v) => (Ok(v), true),
        Err(e) => {
            let e = trap(plugin, store, &e);
            tracing::warn!(plugin, error = %e, "plugin trapped");
            (Err(e), false)
        }
    }
}

/// The instance's task: runs jobs until a trap, or until every handle is gone.
async fn run(
    mut store: Store<HostState>,
    bindings: Bindings,
    mut jobs: mpsc::Receiver<Job>,
    _tick: TickGuard,
    stopped: tokio::sync::watch::Sender<bool>,
) {
    while let Some(job) = jobs.recv().await {
        if !job(&mut store, &bindings).await {
            break;
        }
    }
    let owner = store.data().owner.clone();
    let kernel = store.data().kernel.clone();
    drop(store);
    let _ = stopped.send(true);
    kernel.supervisor().kill_owner(&owner).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_and_tool_results_parse_json() {
        let cmd =
            parse_command_result(r#"{"message":"done","view":{"kind":"markdown","body":"hi"}}"#)
                .unwrap();
        assert_eq!(cmd.message.as_deref(), Some("done"));
        assert!(cmd.view.as_deref().unwrap().contains("\"markdown\""));

        let tool =
            parse_tool_result(r#"{"text":"ok","structured":{"a":1},"isError":true}"#).unwrap();
        assert_eq!(tool.text, "ok");
        assert_eq!(tool.structured.as_deref(), Some("{\"a\":1}"));
        assert!(tool.is_error);

        let err = parse_tool_result("not json").unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn models_split_inline_options() {
        let (models, opts) = split_models(vec![wit::Model {
            id: "m1".into(),
            label: "M1".into(),
            capabilities: vec!["steer".into()],
            options: vec![wit::ModelOption {
                id: "effort".into(),
                label: "Effort".into(),
                kind: Some("effort".into()),
                values: vec![wit::OptionValue {
                    value: "high".into(),
                    label: "High".into(),
                    description: None,
                }],
                default: Some("high".into()),
            }],
        }]);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "m1");
        assert_eq!(opts["m1"][0].id, "effort");
        assert_eq!(opts["m1"][0].default.as_deref(), Some("high"));
    }

    #[test]
    fn retired_packages_name_only_pre_0_6_kumikit_packages() {
        let names = [
            "wasi:io/poll@0.2.6",
            "kumikit:host/log@0.6.0",
            "kumikit:host/log@0.5.0",
            "kumikit:provider/provider@0.2.0",
            "kumikit:host/log@0.5.0",
        ];
        assert_eq!(
            retired_packages(names.iter().map(|s| s.to_string())),
            vec!["kumikit:host/log@0.5.0", "kumikit:provider/provider@0.2.0"]
        );
    }
}
