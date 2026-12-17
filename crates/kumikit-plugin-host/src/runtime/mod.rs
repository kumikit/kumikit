//! Running components (`docs/spec/04-plugin-host.md#execution-model`).
//!
//! - [`Runtime`] creates the engine and linkers on first use, so a core whose plugins
//!   are never used does no WASM work at all.
//! - [`Runtime::prepare`] compiles a component (into the cache) and checks that its
//!   imports can be satisfied and its exports match its world; enabling a plugin calls
//!   it, so problems show at install time, and activation loads compiled code.
//! - [`Instance`] is one component instance driven by its own task: calls are sent to
//!   it and run one at a time. A caller that stops waiting never interrupts a guest
//!   mid-call; a trap or limit breach ends the instance and kills its processes.

pub mod bindings;
pub mod client;
pub mod core_request;
pub mod files;
pub mod host;
pub mod host_v06;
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
use crate::manifest::{WORLD_PLUGIN, WORLD_PROVIDER, WORLD_TOOL, WORLD_USAGE_READER};
use bindings::base::kumikit::host::types::Error as GuestError;
pub use bindings::base::kumikit::plugin::types::{CallContext, CommandResult, WorkspaceRef};
use bindings::provider::kumikit::provider::types::{Model, ProviderRef, SessionConfig, UserInput};
pub use host::{ConfirmPrompt, Confirmer, HostState, Identity, ModelOptions, SessionShared};

/// Where a guest's data directory appears inside the sandbox.
pub const GUEST_DATA_DIR: &str = "/data";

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

/// A compiled, linked component, ready to instantiate.
#[derive(Clone)]
pub enum Prepared {
    /// Pre-0.6 base world.
    Base(bindings::base::PluginPre<HostState>),
    /// Pre-0.6 provider world.
    Provider(bindings::provider::PluginPre<HostState>),
    /// Pre-0.6 tool world.
    Tool(bindings::tool::PluginPre<HostState>),
    /// Pre-0.6 plan limits reader (ADR 0035): a plugin's component linked a second time, for
    /// `read-limits` only. Its instances are never activated.
    Reader(bindings::usage_reader::ReaderPre<HostState>),
    /// Plugin API 0.6 base world (`kumikit:plugin/plugin@0.6.0`).
    V06Plugin(bindings::v06::PluginPre<HostState>),
    /// Plugin API 0.6 provider world (`kumikit:plugin/provider-plugin@0.6.0`).
    V06Provider(bindings::v06_provider::ProviderPluginPre<HostState>),
}

impl Prepared {
    /// Whether this component uses plugin API 0.6.
    pub fn is_v06(&self) -> bool {
        matches!(self, Prepared::V06Plugin(_) | Prepared::V06Provider(_))
    }

    /// Whether this component exports the provider interface.
    pub fn is_provider(&self) -> bool {
        matches!(self, Prepared::Provider(_) | Prepared::V06Provider(_))
    }
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Prepared::Base(_) => "Prepared::Base",
            Prepared::Provider(_) => "Prepared::Provider",
            Prepared::Tool(_) => "Prepared::Tool",
            Prepared::Reader(_) => "Prepared::Reader",
            Prepared::V06Plugin(_) => "Prepared::V06Plugin",
            Prepared::V06Provider(_) => "Prepared::V06Provider",
        })
    }
}

struct Linkers {
    engine: PluginEngine,
    base: Linker<HostState>,
    provider: Linker<HostState>,
    tool: Linker<HostState>,
    v06: Linker<HostState>,
    v06_provider: Linker<HostState>,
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

/// The base world's Kumikit imports, one interface at a time: its `wasi:io/poll` import
/// (through `client`) is already in the linker from wasmtime-wasi.
fn add_base_imports(l: &mut Linker<HostState>) -> wasmtime::Result<()> {
    use bindings::base::kumikit::{host, plugin};
    type D = HasSelf<HostState>;
    host::types::add_to_linker::<HostState, D>(l, |s| s)?;
    host::log::add_to_linker::<HostState, D>(l, |s| s)?;
    host::kv::add_to_linker::<HostState, D>(l, |s| s)?;
    host::process::add_to_linker::<HostState, D>(l, |s| s)?;
    host::secrets::add_to_linker::<HostState, D>(l, |s| s)?;
    host::settings::add_to_linker::<HostState, D>(l, |s| s)?;
    host::client::add_to_linker::<HostState, D>(l, |s| s)?;
    host::timers::add_to_linker::<HostState, D>(l, |s| s)?;
    plugin::types::add_to_linker::<HostState, D>(l, |s| s)?;
    Ok(())
}

fn add_host_v3_imports(l: &mut Linker<HostState>) -> wasmtime::Result<()> {
    use bindings::host_v3::kumikit::host0_3_0 as host;
    type D = HasSelf<HostState>;
    host::topics::add_to_linker::<HostState, D>(l, |s| s)?;
    host::files::add_to_linker::<HostState, D>(l, |s| s)?;
    host::confirm::add_to_linker::<HostState, D>(l, |s| s)?;
    Ok(())
}

fn add_host_v4_imports(l: &mut Linker<HostState>) -> wasmtime::Result<()> {
    use bindings::host_v4::kumikit::host0_4_0 as host;
    type D = HasSelf<HostState>;
    host::pty::add_to_linker::<HostState, D>(l, |s| s)?;
    Ok(())
}

fn add_host_v5_imports(l: &mut Linker<HostState>) -> wasmtime::Result<()> {
    use bindings::host_v5::kumikit::host0_5_0 as host;
    type D = HasSelf<HostState>;
    host::search::add_to_linker::<HostState, D>(l, |s| s)?;
    Ok(())
}

/// Plugin API 0.6 host imports, added one interface at a time so `wasi:io/poll` stays
/// linked once by wasmtime-wasi.
fn add_v06_imports(l: &mut Linker<HostState>) -> wasmtime::Result<()> {
    use bindings::v06::kumikit::{host, plugin};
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
                let mut base = wasi_linker(engine.engine()).map_err(|e| e.to_string())?;
                add_base_imports(&mut base).map_err(|e| e.to_string())?;
                add_host_v3_imports(&mut base).map_err(|e| e.to_string())?;
                add_host_v4_imports(&mut base).map_err(|e| e.to_string())?;
                add_host_v5_imports(&mut base).map_err(|e| e.to_string())?;
                bindings::turn_client::kumikit::turn::client::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut base, |s| s)
                .map_err(|e| e.to_string())?;
                bindings::threads_client::kumikit::threads::client::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut base, |s| s)
                .map_err(|e| e.to_string())?;
                bindings::threads_client_v2::kumikit::threads::client::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut base, |s| s)
                .map_err(|e| e.to_string())?;
                // Types a limits reader built on the base world refers to (ADR 0035).
                bindings::provider::kumikit::provider::types::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut base, |s| s)
                .map_err(|e| e.to_string())?;
                bindings::usage_report::kumikit::usage::types::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut base, |s| s)
                .map_err(|e| e.to_string())?;
                let mut provider = wasi_linker(engine.engine()).map_err(|e| e.to_string())?;
                bindings::provider::Plugin::add_to_linker::<HostState, HasSelf<HostState>>(
                    &mut provider,
                    |s| s,
                )
                .map_err(|e| e.to_string())?;
                // Steering providers import it; others never see it.
                bindings::turn::kumikit::turn::input::add_to_linker::<HostState, HasSelf<HostState>>(
                    &mut provider,
                    |s| s,
                )
                .map_err(|e| e.to_string())?;
                // Providers reporting commands or limits import it; others never see it.
                bindings::session_events::kumikit::session::events::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut provider, |s| s)
                .map_err(|e| e.to_string())?;
                // Providers whose models have settings import it (ADR 0033).
                bindings::models::kumikit::models::options::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut provider, |s| s)
                .map_err(|e| e.to_string())?;
                // Providers reporting plan limits or usage by model import it (ADR 0035).
                bindings::usage_report::Reporter::add_to_linker::<HostState, HasSelf<HostState>>(
                    &mut provider,
                    |s| s,
                )
                .map_err(|e| e.to_string())?;
                // Providers asking structured questions on approvals import it (ADR 0047).
                bindings::ask::kumikit::ask::questions::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut provider, |s| s)
                .map_err(|e| e.to_string())?;
                add_host_v3_imports(&mut provider).map_err(|e| e.to_string())?;
                add_host_v4_imports(&mut provider).map_err(|e| e.to_string())?;
                add_host_v5_imports(&mut provider).map_err(|e| e.to_string())?;
                let mut tool = wasi_linker(engine.engine()).map_err(|e| e.to_string())?;
                bindings::tool::Plugin::add_to_linker::<HostState, HasSelf<HostState>>(
                    &mut tool,
                    |s| s,
                )
                .map_err(|e| e.to_string())?;
                add_host_v3_imports(&mut tool).map_err(|e| e.to_string())?;
                add_host_v4_imports(&mut tool).map_err(|e| e.to_string())?;
                add_host_v5_imports(&mut tool).map_err(|e| e.to_string())?;
                bindings::base::kumikit::host::client::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut tool, |s| s)
                .map_err(|e| e.to_string())?;
                bindings::turn_client::kumikit::turn::client::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut tool, |s| s)
                .map_err(|e| e.to_string())?;
                bindings::threads_client::kumikit::threads::client::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut tool, |s| s)
                .map_err(|e| e.to_string())?;
                bindings::threads_client_v2::kumikit::threads::client::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut tool, |s| s)
                .map_err(|e| e.to_string())?;
                let mut v06 = wasi_linker(engine.engine()).map_err(|e| e.to_string())?;
                add_v06_imports(&mut v06).map_err(|e| e.to_string())?;
                let mut v06_provider = wasi_linker(engine.engine()).map_err(|e| e.to_string())?;
                add_v06_imports(&mut v06_provider).map_err(|e| e.to_string())?;
                bindings::v06_provider::kumikit::plugin::input::add_to_linker::<
                    HostState,
                    HasSelf<HostState>,
                >(&mut v06_provider, |s| s)
                .map_err(|e| e.to_string())?;
                tracing::debug!("WASM engine started");
                Ok(Linkers {
                    engine,
                    base,
                    provider,
                    tool,
                    v06,
                    v06_provider,
                })
            })
            .as_ref()
            .map_err(|e| PrepareError(format!("cannot start the WASM engine: {e}")))
    }

    /// Compiles the component at `wasm` and links it for `world` (or auto-detects 0.6).
    pub async fn prepare(&self, wasm: &Path, world: &str) -> Result<Prepared, PrepareError> {
        self.prepare_component(wasm, Some(world)).await
    }

    /// Compiles the component at `wasm`, detecting plugin API 0.6 from its imports and
    /// exports (`runtime.worlds` optional). Falls back to `legacy_world` for pre-0.6
    /// components.
    pub async fn prepare_component(
        &self,
        wasm: &Path,
        legacy_world: Option<&str>,
    ) -> Result<Prepared, PrepareError> {
        let linkers = self.linkers()?;
        let engine = linkers.engine.engine().clone();
        let path = wasm.to_path_buf();
        let component = tokio::task::spawn_blocking(move || Component::from_file(&engine, &path))
            .await
            .map_err(|e| PrepareError(e.to_string()))?
            .map_err(|e| PrepareError(format!("not a valid component: {e:#}")))?;
        let unsupported = |e: wasmtime::Error| {
            PrepareError(format!(
                "the component needs something this core does not provide: {e:#}"
            ))
        };
        let eng = linkers.engine.engine();
        let ty = component.component_type();
        let is_v06 = ty
            .imports(eng)
            .any(|(name, _)| name.starts_with("kumikit:host/") && name.ends_with("@0.6.0"))
            || ty
                .exports(eng)
                .any(|(name, _)| name.starts_with("kumikit:plugin/") && name.ends_with("@0.6.0"));
        if is_v06 {
            let exports_provider = ty
                .exports(eng)
                .any(|(name, _)| name == "kumikit:plugin/provider@0.6.0");
            if legacy_world == Some(WORLD_PROVIDER) && !exports_provider {
                return Err(PrepareError(
                    "does not implement kumikit:plugin/provider-plugin@0.6.0".into(),
                ));
            }
            return if exports_provider {
                let pre = linkers
                    .v06_provider
                    .instantiate_pre(&component)
                    .map_err(unsupported)?;
                bindings::v06_provider::ProviderPluginPre::new(pre)
                    .map(Prepared::V06Provider)
                    .map_err(|e| {
                        PrepareError(format!(
                            "does not implement kumikit:plugin/provider-plugin@0.6.0: {e:#}"
                        ))
                    })
            } else {
                let pre = linkers
                    .v06
                    .instantiate_pre(&component)
                    .map_err(unsupported)?;
                bindings::v06::PluginPre::new(pre)
                    .map(Prepared::V06Plugin)
                    .map_err(|e| {
                        PrepareError(format!(
                            "does not implement kumikit:plugin/plugin@0.6.0: {e:#}"
                        ))
                    })
            };
        }
        let world = legacy_world.ok_or_else(|| {
            PrepareError(
                "component does not target plugin API 0.6 and manifest has no runtime.worlds"
                    .into(),
            )
        })?;
        match world {
            WORLD_PLUGIN => {
                let pre = linkers
                    .base
                    .instantiate_pre(&component)
                    .map_err(unsupported)?;
                bindings::base::PluginPre::new(pre)
                    .map(Prepared::Base)
                    .map_err(|e| PrepareError(format!("does not implement {WORLD_PLUGIN}: {e:#}")))
            }
            WORLD_PROVIDER => {
                let pre = linkers
                    .provider
                    .instantiate_pre(&component)
                    .map_err(unsupported)?;
                bindings::provider::PluginPre::new(pre)
                    .map(Prepared::Provider)
                    .map_err(|e| {
                        PrepareError(format!("does not implement {WORLD_PROVIDER}: {e:#}"))
                    })
            }
            WORLD_TOOL => {
                let pre = linkers
                    .tool
                    .instantiate_pre(&component)
                    .map_err(unsupported)?;
                bindings::tool::PluginPre::new(pre)
                    .map(Prepared::Tool)
                    .map_err(|e| PrepareError(format!("does not implement {WORLD_TOOL}: {e:#}")))
            }
            other => Err(PrepareError(format!("world {other} is not supported"))),
        }
    }

    /// Compiles the component at `wasm` and links it as a limits reader (ADR 0035), with
    /// the imports of its main world `main` (`kumikit:provider/plugin` or
    /// `kumikit:plugin/plugin`).
    pub async fn prepare_reader(&self, wasm: &Path, main: &str) -> Result<Prepared, PrepareError> {
        let linkers = self.linkers()?;
        let engine = linkers.engine.engine().clone();
        let path = wasm.to_path_buf();
        let component = tokio::task::spawn_blocking(move || Component::from_file(&engine, &path))
            .await
            .map_err(|e| PrepareError(e.to_string()))?
            .map_err(|e| PrepareError(format!("not a valid component: {e:#}")))?;
        let linker = match main {
            WORLD_PROVIDER => &linkers.provider,
            WORLD_PLUGIN => &linkers.base,
            other => {
                return Err(PrepareError(format!(
                    "a limits reader runs with {WORLD_PROVIDER} or {WORLD_PLUGIN}, not {other}"
                )));
            }
        };
        let pre = linker.instantiate_pre(&component).map_err(|e| {
            PrepareError(format!(
                "the component needs something this core does not provide: {e:#}"
            ))
        })?;
        bindings::usage_reader::ReaderPre::new(pre)
            .map(Prepared::Reader)
            .map_err(|e| PrepareError(format!("does not implement {WORLD_USAGE_READER}: {e:#}")))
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

enum Bindings {
    Base(bindings::base::Plugin),
    Provider(bindings::provider::Plugin),
    Tool(bindings::tool::Plugin),
    Reader(bindings::usage_reader::Reader),
    V06Plugin(bindings::v06::Plugin),
    V06Provider(bindings::v06_provider::ProviderPlugin),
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

/// Full context passed to a plugin's `rpc.handle` in plugin API 0.6.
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
    /// Converts a legacy [`CallContext`] into an [`RpcContext`] with the given `caller`.
    pub fn from_legacy(caller: Caller, ctx: &CallContext) -> Self {
        RpcContext {
            caller,
            workspace: ctx.workspace.clone(),
            thread: None,
            provider: None,
        }
    }

    fn to_v06(&self) -> bindings::v06::kumikit::plugin::types::CallContext {
        use bindings::v06::kumikit::plugin::types as t;
        t::CallContext {
            caller: match &self.caller {
                Caller::Kernel => t::Caller::Kernel,
                Caller::Client => t::Caller::Client,
                Caller::Plugin(id) => t::Caller::Plugin(id.clone()),
            },
            workspace: self.workspace.as_ref().map(|w| t::WorkspaceRef {
                id: w.id.clone(),
                root: w.root.clone(),
            }),
            thread: self.thread.clone(),
            provider: self.provider.as_ref().map(|p| t::ProviderRef {
                id: p.id.clone(),
                plugin: p.plugin.clone(),
                config: p.config.clone(),
            }),
        }
    }

    fn to_legacy(&self) -> CallContext {
        CallContext {
            workspace: self.workspace.clone(),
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
            model_options: None,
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
            Prepared::Base(pre) => pre.instantiate_async(&mut store).await.map(Bindings::Base),
            Prepared::Provider(pre) => pre
                .instantiate_async(&mut store)
                .await
                .map(Bindings::Provider),
            Prepared::Tool(pre) => pre.instantiate_async(&mut store).await.map(Bindings::Tool),
            Prepared::Reader(pre) => pre
                .instantiate_async(&mut store)
                .await
                .map(Bindings::Reader),
            Prepared::V06Plugin(pre) => pre
                .instantiate_async(&mut store)
                .await
                .map(Bindings::V06Plugin),
            Prepared::V06Provider(pre) => pre
                .instantiate_async(&mut store)
                .await
                .map(Bindings::V06Provider),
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
                let r = match b {
                    Bindings::Base(p) => {
                        p.kumikit_plugin_lifecycle()
                            .call_activate(&mut *store)
                            .await
                    }
                    Bindings::Provider(p) => {
                        p.kumikit_plugin_lifecycle()
                            .call_activate(&mut *store)
                            .await
                    }

                    Bindings::Tool(p) => {
                        p.kumikit_plugin_lifecycle()
                            .call_activate(&mut *store)
                            .await
                    }
                    // A reader instance runs `read-limits` only; it is never activated.
                    Bindings::Reader(_) => Ok(Ok(())),
                    Bindings::V06Plugin(p) => p
                        .kumikit_plugin_lifecycle()
                        .call_activate(&mut *store)
                        .await
                        .map(|r| r.map_err(host_v06::from_v06_err)),
                    Bindings::V06Provider(p) => p
                        .kumikit_plugin_lifecycle()
                        .call_activate(&mut *store)
                        .await
                        .map(|r| r.map_err(host_v06::from_v06_err)),
                };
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
                let r = match b {
                    Bindings::Base(p) => {
                        p.kumikit_plugin_lifecycle()
                            .call_deactivate(&mut *store)
                            .await
                    }
                    Bindings::Provider(p) => {
                        p.kumikit_plugin_lifecycle()
                            .call_deactivate(&mut *store)
                            .await
                    }

                    Bindings::Tool(p) => {
                        p.kumikit_plugin_lifecycle()
                            .call_deactivate(&mut *store)
                            .await
                    }
                    Bindings::Reader(_) => Ok(()),
                    Bindings::V06Plugin(p) => {
                        p.kumikit_plugin_lifecycle()
                            .call_deactivate(&mut *store)
                            .await
                    }
                    Bindings::V06Provider(p) => {
                        p.kumikit_plugin_lifecycle()
                            .call_deactivate(&mut *store)
                            .await
                    }
                };
                finish(&plugin, store, r)
            })
        })
        .await
    }

    /// Calls `rpc.handle`, acting for `workspace` (its root) during the call.
    pub async fn handle_rpc(
        &self,
        method: String,
        params: String,
        ctx: CallContext,
        confirmer: Option<Arc<dyn Confirmer>>,
    ) -> Result<Result<String, GuestError>, CallError> {
        let rpc_ctx = RpcContext::from_legacy(Caller::Client, &ctx);
        self.handle_rpc_with_context(method, params, rpc_ctx, confirmer)
            .await
    }

    /// Calls `rpc.handle` with full plugin API 0.6 [`RpcContext`] (used for plugin
    /// methods, contract methods, and plugin-to-plugin calls).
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

    /// Calls `rpc.handle` with full plugin API 0.6 [`RpcContext`] and [`CallFrame`]
    /// (propagating call chain, depth, wall-clock deadline, and cancellation flags).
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
                            bindings::base::kumikit::host::types::ErrorCode::Cancelled,
                            "plugin call expired before starting",
                        ))),
                        true,
                    );
                }
                if let Some(started) = &frame.started {
                    started.store(true, Ordering::Release);
                }
                store.data().session.clear_cancel();
                let legacy_ctx = ctx.to_legacy();
                // Provider-routed contract calls (e.g. `read-limits`) run in a short-lived
                // probe instance whose workspace is the isolated empty `probe_dir`: keep it
                // when the call carries no explicit workspace (ADR 0035 / ADR 0052 §5).
                let (acting, prev_ws) = if ctx.workspace.is_none() && ctx.provider.is_some() {
                    (
                        store.data().id.workspaces.clone(),
                        store.data().call_workspace.clone(),
                    )
                } else {
                    act_for(store, &legacy_ctx)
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
                let r = match b {
                    Bindings::Base(p) => {
                        p.kumikit_plugin_rpc()
                            .call_handle(&mut *store, &method, &params, &legacy_ctx)
                            .await
                    }
                    Bindings::Provider(p) => {
                        p.kumikit_plugin_rpc()
                            .call_handle(&mut *store, &method, &params, &legacy_ctx)
                            .await
                    }
                    Bindings::Tool(p) => {
                        p.kumikit_plugin_rpc()
                            .call_handle(&mut *store, &method, &params, &legacy_ctx)
                            .await
                    }
                    Bindings::V06Plugin(p) => {
                        let v06_ctx = ctx.to_v06();
                        p.kumikit_plugin_rpc()
                            .call_handle(&mut *store, &method, &params, &v06_ctx)
                            .await
                            .map(|r| r.map_err(host_v06::from_v06_err))
                    }
                    Bindings::V06Provider(p) => {
                        let v06_ctx = ctx.to_v06();
                        p.kumikit_plugin_rpc()
                            .call_handle(&mut *store, &method, &params, &v06_ctx)
                            .await
                            .map(|r| r.map_err(host_v06::from_v06_err))
                    }
                    Bindings::Reader(_) => {
                        let data = store.data_mut();
                        data.call_deadline = prev_deadline;
                        data.call_depth = prev_depth;
                        data.call_chain = prev_chain;
                        data.call_thread = prev_thread;
                        data.call_workspace_ref = prev_ws_ref;
                        restore_call_scope(store, acting, prev_ws, prev_confirm);
                        return (Err(CallError::WrongWorld(WORLD_PLUGIN)), true);
                    }
                };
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

    /// Delivers one bus event to a 0.6 plugin's `subscriber.on-event` export.
    pub async fn deliver_bus_event(
        &self,
        event: bindings::v06::kumikit::plugin::types::BusEvent,
    ) -> Result<Result<(), GuestError>, CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                let prev_chain =
                    std::mem::replace(&mut store.data_mut().call_chain, vec![plugin.clone()]);
                let prev_depth = std::mem::replace(&mut store.data_mut().call_depth, 0);
                let prev_deadline = store.data_mut().call_deadline.take();
                let r = match b {
                    Bindings::V06Plugin(p) => p
                        .kumikit_plugin_subscriber()
                        .call_on_event(&mut *store, &event)
                        .await
                        .map(|r| r.map_err(host_v06::from_v06_err)),
                    Bindings::V06Provider(p) => p
                        .kumikit_plugin_subscriber()
                        .call_on_event(&mut *store, &event)
                        .await
                        .map(|r| r.map_err(host_v06::from_v06_err)),
                    _ => {
                        let data = store.data_mut();
                        data.call_deadline = prev_deadline;
                        data.call_depth = prev_depth;
                        data.call_chain = prev_chain;
                        return (
                            Err(CallError::WrongWorld("kumikit:plugin/plugin@0.6.0")),
                            true,
                        );
                    }
                };
                let data = store.data_mut();
                data.call_deadline = prev_deadline;
                data.call_depth = prev_depth;
                data.call_chain = prev_chain;
                finish(&plugin, store, r)
            })
        })
        .await
    }

    /// Calls `commands.run`, acting for the context's workspace during the call.
    pub async fn run_command(
        &self,
        id: String,
        args: String,
        ctx: CallContext,
        confirmer: Option<Arc<dyn Confirmer>>,
    ) -> Result<Result<CommandResult, GuestError>, CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                let (acting, prev_ws) = act_for(store, &ctx);
                let prev_ws_ref = std::mem::replace(
                    &mut store.data_mut().call_workspace_ref,
                    ctx.workspace.clone(),
                );
                let prev_confirm = std::mem::replace(&mut store.data_mut().confirmer, confirmer);
                let prev_chain =
                    std::mem::replace(&mut store.data_mut().call_chain, vec![plugin.clone()]);
                let prev_depth = std::mem::replace(&mut store.data_mut().call_depth, 0);
                let prev_deadline = store.data_mut().call_deadline.take();
                let r = match b {
                    Bindings::Base(p) => {
                        p.kumikit_plugin_commands()
                            .call_run(&mut *store, &id, &args, &ctx)
                            .await
                    }
                    Bindings::Provider(p) => {
                        p.kumikit_plugin_commands()
                            .call_run(&mut *store, &id, &args, &ctx)
                            .await
                    }

                    Bindings::Tool(p) => {
                        p.kumikit_plugin_commands()
                            .call_run(&mut *store, &id, &args, &ctx)
                            .await
                    }
                    Bindings::V06Plugin(p) => {
                        let v06_ctx = RpcContext::from_legacy(Caller::Client, &ctx).to_v06();
                        let method = format!("command/{id}");
                        p.kumikit_plugin_rpc()
                            .call_handle(&mut *store, &method, &args, &v06_ctx)
                            .await
                            .map(parse_v06_command_result)
                    }
                    Bindings::V06Provider(p) => {
                        let v06_ctx = RpcContext::from_legacy(Caller::Client, &ctx).to_v06();
                        let method = format!("command/{id}");
                        p.kumikit_plugin_rpc()
                            .call_handle(&mut *store, &method, &args, &v06_ctx)
                            .await
                            .map(parse_v06_command_result)
                    }
                    Bindings::Reader(_) => {
                        let data = store.data_mut();
                        data.call_deadline = prev_deadline;
                        data.call_depth = prev_depth;
                        data.call_chain = prev_chain;
                        data.call_workspace_ref = prev_ws_ref;
                        restore_call_scope(store, acting, prev_ws, prev_confirm);
                        return (Err(CallError::WrongWorld(WORLD_PLUGIN)), true);
                    }
                };
                let data = store.data_mut();
                data.call_deadline = prev_deadline;
                data.call_depth = prev_depth;
                data.call_chain = prev_chain;
                data.call_workspace_ref = prev_ws_ref;
                restore_call_scope(store, acting, prev_ws, prev_confirm);
                finish(&plugin, store, r)
            })
        })
        .await
    }

    /// Calls `timers.fire`.
    pub async fn fire_timer(
        &self,
        key: String,
        due: String,
    ) -> Result<Result<(), GuestError>, CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                let prev_chain =
                    std::mem::replace(&mut store.data_mut().call_chain, vec![plugin.clone()]);
                let prev_depth = std::mem::replace(&mut store.data_mut().call_depth, 0);
                let prev_deadline = store.data_mut().call_deadline.take();
                let r = match b {
                    Bindings::Base(p) => {
                        p.kumikit_plugin_timers()
                            .call_fire(&mut *store, &key, &due)
                            .await
                    }
                    Bindings::Provider(p) => {
                        p.kumikit_plugin_timers()
                            .call_fire(&mut *store, &key, &due)
                            .await
                    }

                    Bindings::Tool(p) => {
                        p.kumikit_plugin_timers()
                            .call_fire(&mut *store, &key, &due)
                            .await
                    }
                    Bindings::V06Plugin(p) => {
                        let v06_ctx = RpcContext {
                            caller: Caller::Kernel,
                            workspace: None,
                            thread: None,
                            provider: None,
                        }
                        .to_v06();
                        let method = format!("timer/{key}");
                        let params = serde_json::json!({ "due": due }).to_string();
                        p.kumikit_plugin_rpc()
                            .call_handle(&mut *store, &method, &params, &v06_ctx)
                            .await
                            .map(|r| r.map(|_| ()).map_err(host_v06::from_v06_err))
                    }
                    Bindings::V06Provider(p) => {
                        let v06_ctx = RpcContext {
                            caller: Caller::Kernel,
                            workspace: None,
                            thread: None,
                            provider: None,
                        }
                        .to_v06();
                        let method = format!("timer/{key}");
                        let params = serde_json::json!({ "due": due }).to_string();
                        p.kumikit_plugin_rpc()
                            .call_handle(&mut *store, &method, &params, &v06_ctx)
                            .await
                            .map(|r| r.map(|_| ()).map_err(host_v06::from_v06_err))
                    }
                    Bindings::Reader(_) => {
                        let data = store.data_mut();
                        data.call_deadline = prev_deadline;
                        data.call_depth = prev_depth;
                        data.call_chain = prev_chain;
                        return (Err(CallError::WrongWorld(WORLD_PLUGIN)), true);
                    }
                };
                let data = store.data_mut();
                data.call_deadline = prev_deadline;
                data.call_depth = prev_depth;
                data.call_chain = prev_chain;
                finish(&plugin, store, r)
            })
        })
        .await
    }

    /// Calls `tool.call` (or `rpc.handle("tool/<name>")` on 0.6), acting for
    /// `workspace_root` during the call.
    pub async fn call_tool(
        &self,
        call: bindings::tool::exports::kumikit::tool::tool::ToolCall,
    ) -> Result<
        Result<bindings::tool::exports::kumikit::tool::tool::ToolResult, GuestError>,
        CallError,
    > {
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
                let r = match b {
                    Bindings::Tool(p) => p.kumikit_tool_tool().call_call(&mut *store, &call).await,
                    Bindings::V06Plugin(p) => {
                        let v06_ctx = RpcContext {
                            caller: Caller::Kernel,
                            workspace: ws_ref,
                            thread: Some(call.thread.clone()),
                            provider: None,
                        }
                        .to_v06();
                        let method = format!("tool/{}", call.name);
                        p.kumikit_plugin_rpc()
                            .call_handle(&mut *store, &method, &call.input, &v06_ctx)
                            .await
                            .map(parse_v06_tool_result)
                    }
                    Bindings::V06Provider(p) => {
                        let v06_ctx = RpcContext {
                            caller: Caller::Kernel,
                            workspace: ws_ref,
                            thread: Some(call.thread.clone()),
                            provider: None,
                        }
                        .to_v06();
                        let method = format!("tool/{}", call.name);
                        p.kumikit_plugin_rpc()
                            .call_handle(&mut *store, &method, &call.input, &v06_ctx)
                            .await
                            .map(parse_v06_tool_result)
                    }
                    _ => {
                        let data = store.data_mut();
                        data.call_deadline = prev_deadline;
                        data.call_depth = prev_depth;
                        data.call_chain = prev_chain;
                        data.call_thread = prev_call_thread;
                        data.call_workspace_ref = prev_ws_ref;
                        data.call_workspace = prev_call_ws;
                        data.id.workspaces = acting;
                        return (Err(CallError::WrongWorld(WORLD_TOOL)), true);
                    }
                };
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

    /// Calls `list-models`; also returns the settings the guest attached to its models
    /// (inline `model.options` in 0.6, or via `kumikit:models/options.set-options` in 0.2).
    pub async fn list_models(
        &self,
        provider: ProviderRef,
    ) -> Result<Result<(Vec<Model>, ModelOptions), GuestError>, CallError> {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                match b {
                    Bindings::Provider(p) => {
                        store.data_mut().model_options = Some(ModelOptions::new());
                        let r = p
                            .kumikit_provider_provider()
                            .call_list_models(&mut *store, &provider)
                            .await;
                        let options = store.data_mut().model_options.take().unwrap_or_default();
                        let (r, alive) = finish(&plugin, store, r);
                        (r.map(|r| r.map(|models| (models, options))), alive)
                    }
                    Bindings::V06Provider(p) => {
                        let pref = to_v06_provider_ref(&provider);
                        let r = p
                            .kumikit_plugin_provider()
                            .call_list_models(&mut *store, &pref)
                            .await
                            .map(|res| res.map(from_v06_models).map_err(host_v06::from_v06_err));
                        finish(&plugin, store, r)
                    }
                    _ => (Err(CallError::WrongWorld(WORLD_PROVIDER)), true),
                }
            })
        })
        .await
    }

    /// Calls `read-limits` on a reader instance (ADR 0035).
    pub async fn read_limits(
        &self,
        provider: ProviderRef,
    ) -> Result<
        Result<Option<bindings::usage_report::kumikit::usage::types::Limits>, GuestError>,
        CallError,
    > {
        let plugin = self.inner.plugin.clone();
        self.call(move |store, b| {
            Box::pin(async move {
                let Bindings::Reader(p) = b else {
                    return (Err(CallError::WrongWorld(WORLD_USAGE_READER)), true);
                };
                let r = p
                    .kumikit_usage_probe()
                    .call_read_limits(&mut *store, &provider)
                    .await;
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
                let r = match b {
                    Bindings::Provider(p) => {
                        p.kumikit_provider_provider()
                            .call_start_session(&mut *store, &provider, &config)
                            .await
                    }
                    Bindings::V06Provider(p) => {
                        let pref = to_v06_provider_ref(&provider);
                        let cfg = to_v06_session_config(&config);
                        p.kumikit_plugin_provider()
                            .call_start_session(&mut *store, &pref, &cfg)
                            .await
                            .map(|r| r.map_err(host_v06::from_v06_err))
                    }
                    _ => return (Err(CallError::WrongWorld(WORLD_PROVIDER)), true),
                };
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
                let r = match b {
                    Bindings::Provider(p) => {
                        p.kumikit_provider_provider()
                            .call_send(&mut *store, &session, &input)
                            .await
                    }
                    Bindings::V06Provider(p) => {
                        let inp =
                            bindings::v06::kumikit::plugin::types::UserInput { text: input.text };
                        p.kumikit_plugin_provider()
                            .call_send(&mut *store, &session, &inp)
                            .await
                            .map(|r| r.map_err(host_v06::from_v06_err))
                    }
                    _ => return (Err(CallError::WrongWorld(WORLD_PROVIDER)), true),
                };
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
                let r = match b {
                    Bindings::Provider(p) => {
                        p.kumikit_provider_provider()
                            .call_end_session(&mut *store, &session)
                            .await
                    }
                    Bindings::V06Provider(p) => {
                        p.kumikit_plugin_provider()
                            .call_end_session(&mut *store, &session)
                            .await
                    }
                    _ => return (Err(CallError::WrongWorld(WORLD_PROVIDER)), true),
                };
                finish(&plugin, store, r)
            })
        })
        .await
    }
}

fn to_v06_provider_ref(p: &ProviderRef) -> bindings::v06::kumikit::plugin::types::ProviderRef {
    bindings::v06::kumikit::plugin::types::ProviderRef {
        id: p.id.clone(),
        plugin: p.plugin.clone(),
        config: p.config.clone(),
    }
}

fn to_v06_session_config(
    c: &SessionConfig,
) -> bindings::v06::kumikit::plugin::types::SessionConfig {
    use bindings::v06::kumikit::plugin::types as t;
    t::SessionConfig {
        thread: c.thread.clone(),
        workspace_root: c.workspace_root.clone(),
        model: c.model.clone(),
        resume: c.resume.clone(),
        mcp_server: c.mcp_server.as_ref().map(|m| t::McpServer {
            name: m.name.clone(),
            command: m.command.clone(),
            args: m.args.clone(),
            env: m.env.clone(),
        }),
        options: c.options.clone(),
    }
}

fn from_v06_models(
    models: Vec<bindings::v06::kumikit::plugin::types::Model>,
) -> (Vec<Model>, ModelOptions) {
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

fn parse_v06_command_result(
    r: Result<String, bindings::v06::kumikit::host::types::Error>,
) -> Result<CommandResult, GuestError> {
    #[derive(serde::Deserialize)]
    struct WireCommandResult {
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        view: Option<serde_json::Value>,
    }
    let raw = r.map_err(host_v06::from_v06_err)?;
    let parsed: WireCommandResult = serde_json::from_str(&raw).map_err(|e| {
        host::err(
            bindings::base::kumikit::host::types::ErrorCode::InvalidArgument,
            format!("command result is not valid JSON: {e}"),
        )
    })?;
    Ok(CommandResult {
        message: parsed.message,
        view: parsed.view.map(|v| match v {
            serde_json::Value::String(s) => s,
            other => other.to_string(),
        }),
    })
}

fn parse_v06_tool_result(
    r: Result<String, bindings::v06::kumikit::host::types::Error>,
) -> Result<bindings::tool::exports::kumikit::tool::tool::ToolResult, GuestError> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct WireToolResult {
        text: String,
        #[serde(default)]
        structured: Option<serde_json::Value>,
        #[serde(default)]
        is_error: bool,
    }
    let raw = r.map_err(host_v06::from_v06_err)?;
    let parsed: WireToolResult = serde_json::from_str(&raw).map_err(|e| {
        host::err(
            bindings::base::kumikit::host::types::ErrorCode::InvalidArgument,
            format!("tool result is not valid JSON: {e}"),
        )
    })?;
    Ok(bindings::tool::exports::kumikit::tool::tool::ToolResult {
        text: parsed.text,
        structured: parsed.structured.map(|v| match v {
            serde_json::Value::String(s) => s,
            other => other.to_string(),
        }),
        is_error: parsed.is_error,
    })
}

/// Makes the instance act for the context's workspace (or none) for one call; returns
/// what it acted for before, to restore afterwards.
fn act_for(
    store: &mut Store<HostState>,
    ctx: &CallContext,
) -> (Vec<PathBuf>, Option<kumikit_protocol::model::WorkspaceId>) {
    let now = ctx
        .workspace
        .as_ref()
        .map(|w| vec![PathBuf::from(&w.root)])
        .unwrap_or_default();
    let ws_id = ctx
        .workspace
        .as_ref()
        .map(|w| kumikit_protocol::model::WorkspaceId(w.id.clone()));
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
    fn v06_command_and_tool_results_parse_json() {
        let cmd = parse_v06_command_result(Ok(
            r#"{"message":"done","view":{"kind":"markdown","body":"hi"}}"#.into(),
        ))
        .unwrap();
        assert_eq!(cmd.message.as_deref(), Some("done"));
        assert!(cmd.view.as_deref().unwrap().contains("\"markdown\""));

        let tool = parse_v06_tool_result(Ok(
            r#"{"text":"ok","structured":{"a":1},"isError":true}"#.into(),
        ))
        .unwrap();
        assert_eq!(tool.text, "ok");
        assert_eq!(tool.structured.as_deref(), Some("{\"a\":1}"));
        assert!(tool.is_error);

        let err = parse_v06_tool_result(Ok("not json".into())).unwrap_err();
        assert_eq!(
            err.code,
            bindings::base::kumikit::host::types::ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn v06_models_extract_inline_options() {
        use bindings::v06::kumikit::plugin::types as t;
        let (models, opts) = from_v06_models(vec![t::Model {
            id: "m1".into(),
            label: "M1".into(),
            capabilities: vec!["steer".into()],
            options: vec![t::ModelOption {
                id: "effort".into(),
                label: "Effort".into(),
                kind: Some("effort".into()),
                values: vec![t::OptionValue {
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
}
