//! The kernel service: workspaces, threads, the event log and subscriptions.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use kumikit_protocol::event::{ApprovalResolved, QueueHeld, QueueHold, ThreadChange, TurnEnded};
use kumikit_protocol::local::{Platform, default_home_dir};
use kumikit_protocol::methods::{
    CoreActivityResult, CoreConfigResult, CoreFsListResult, FsDirEntry, ThreadSnapshot,
};
use kumikit_protocol::model::{
    ApprovalId, PermissionMode, Resolution, Thread, ThreadId, ThreadStatus, Timestamp, TurnOutcome,
    Workspace, WorkspaceId,
};
use kumikit_protocol::{PluginTopicEvent, ThreadEvent, WorkspaceEvent};
use tokio::sync::{broadcast, watch};

use crate::clock::{Clock, IdGen, SystemClock, UlidGen};
use crate::error::{KernelError, KernelResult};
use crate::fold::Fold;
use crate::process::{Supervisor, SupervisorConfig};
use crate::provider::Provider;
use crate::repo::{self, StoredEvent};
use crate::secrets::SecretStore;
use crate::store::{MIGRATIONS, Store, StoreError};
use crate::turns::ThreadRun;

/// Error text of `turn.ended` for turns a previous run of the core left open.
pub const CORE_RESTARTED: &str = "core_restarted";

/// Events returned per read while replaying.
const REPLAY_BATCH: usize = 256;

/// Workspace changes buffered per listener before it lags.
const WORKSPACE_EVENTS: usize = 256;

/// Plugin topic events buffered per listener before it lags.
const PLUGIN_TOPIC_EVENTS: usize = 512;

/// Maximum number of subdirectories returned by `core.fs.list`.
const MAX_FS_LIST_ENTRIES: usize = 500;

/// Maximum number of raw directory entries inspected by `core.fs.list`.
const MAX_FS_LIST_SCAN: usize = 20_000;

/// One live event published by a plugin on a `plugin:<id>/<name>[/<workspace>]` topic
/// (ADR 0040).
#[derive(Debug, Clone)]
pub struct PluginTopicMessage {
    /// The plugin id that published it.
    pub plugin: String,
    /// The topic name declared in its manifest.
    pub name: String,
    /// The workspace id, for a `workspace`-scoped topic.
    pub workspace: Option<WorkspaceId>,
    /// When the core received it.
    pub time: Timestamp,
    /// The plugin-defined kind and JSON data.
    pub event: PluginTopicEvent,
}

/// How to open a kernel.
#[derive(Debug, Clone)]
pub struct KernelConfig {
    /// Path of the SQLite database file.
    pub database: PathBuf,
    /// Time source.
    pub clock: Arc<dyn Clock>,
    /// Id source.
    pub ids: Arc<dyn IdGen>,
    /// Secret store file.
    pub secrets: PathBuf,
    /// Process supervisor settings.
    pub supervisor: SupervisorConfig,
    /// Platform default Kumikit home directory (for example `~/.kumikit`).
    pub default_home_dir: PathBuf,
}

impl KernelConfig {
    /// System clock and ULIDs, database at `database`, secrets in `secrets.json` next to
    /// it, the supervisor using this process's environment.
    pub fn new(database: impl Into<PathBuf>) -> Self {
        let database = database.into();
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let default_home_dir = default_home_dir(Platform::current(), &env)
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                database
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."))
            });
        KernelConfig {
            secrets: database.with_file_name("secrets.json"),
            database,
            clock: Arc::new(SystemClock),
            ids: Arc::new(UlidGen::default()),
            supervisor: SupervisorConfig::from_process(),
            default_home_dir,
        }
    }
}

/// The kernel. Cheap to clone; all clones share state.
#[derive(Clone, Debug)]
pub struct Kernel {
    pub(crate) inner: Arc<Inner>,
}

#[derive(Debug)]
pub(crate) struct Inner {
    pub(crate) store: Store,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) ids: Arc<dyn IdGen>,
    /// Last committed seq per thread, bumped after each commit. Subscriptions wait on it.
    heads: Mutex<HashMap<ThreadId, watch::Sender<u64>>>,
    /// Registered providers.
    providers: Mutex<Vec<Arc<dyn Provider>>>,
    /// Live changes to threads, for `workspace:<id>` topics. Nothing is kept for late
    /// listeners.
    workspace_events: broadcast::Sender<WorkspaceEvent>,
    /// Live events published by plugins on `plugin:<id>/<name>[/<workspace>]` topics.
    plugin_topics: broadcast::Sender<PluginTopicMessage>,
    /// Ids of revoked devices, for closing their connections.
    pub(crate) revocations: broadcast::Sender<String>,
    /// Threads with a running turn.
    runs: Mutex<HashMap<ThreadId, ThreadRun>>,
    /// Serialises queue changes with the decision of what runs next, so a message queued
    /// while a turn ends is never left behind (`turns.rs`).
    pub(crate) dispatch: tokio::sync::Mutex<()>,
    /// Provider session per thread, started on first use in this process.
    sessions: Mutex<HashMap<ThreadId, Session>>,
    pub(crate) secrets: SecretStore,
    pub(crate) supervisor: Supervisor,
    pub(crate) schedules: crate::schedule::State,
    pub(crate) defer: crate::defer::State,
    pub(crate) gateway: crate::gateway::State,
    pub(crate) usage: crate::usage::State,
    pub(crate) default_home_dir: PathBuf,
    /// The database file, for its size in `stats`.
    database: PathBuf,
    /// Recent log lines per plugin.
    plugin_logs: crate::plugin_logs::PluginLogs,
}

/// What a kernel uses and runs now, for `core.stats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KernelStats {
    /// Bytes of the database file with its write-ahead log and shared-memory files.
    pub database_bytes: u64,
    /// Turns running or awaiting approval.
    pub active_turns: u32,
    /// Programs the process supervisor runs now.
    pub processes: u32,
}

/// A started provider session.
#[derive(Debug, Clone)]
pub(crate) struct Session {
    /// The provider's id.
    pub(crate) provider: String,
    /// The provider's session id.
    pub(crate) id: String,
}

/// Locks a mutex, recovering from poisoning. Every kernel mutex guards plain maps or
/// lists that stay consistent even if a holder panicked mid-update.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Kernel {
    /// Opens the database (running migrations) and ends turns a previous run left open.
    pub async fn open(config: KernelConfig) -> KernelResult<Kernel> {
        let database = config.database.clone();
        let path = config.database.clone();
        let store = tokio::task::spawn_blocking(move || Store::open(&path, MIGRATIONS))
            .await
            .map_err(|e| StoreError::Task(e.to_string()))??;
        let kernel = Kernel {
            inner: Arc::new(Inner {
                store,
                clock: config.clock,
                ids: config.ids,
                heads: Mutex::new(HashMap::new()),
                providers: Mutex::new(Vec::new()),
                workspace_events: broadcast::Sender::new(WORKSPACE_EVENTS),
                plugin_topics: broadcast::Sender::new(PLUGIN_TOPIC_EVENTS),
                revocations: broadcast::Sender::new(crate::devices::REVOCATIONS),
                runs: Mutex::new(HashMap::new()),
                dispatch: tokio::sync::Mutex::new(()),
                sessions: Mutex::new(HashMap::new()),
                secrets: SecretStore::new(config.secrets),
                supervisor: Supervisor::new(config.supervisor),
                schedules: Default::default(),
                defer: Default::default(),
                gateway: Default::default(),
                usage: Default::default(),
                default_home_dir: config.default_home_dir,
                database,
                plugin_logs: Default::default(),
            }),
        };
        kernel.recover().await?;
        kernel.apply_program_settings().await?;
        if let Err(e) = kernel.inner.secrets.preload().await {
            tracing::warn!(error = %e, "cannot read the secret store");
        }
        Ok(kernel)
    }

    /// Abandons running turns (the next start ends them as `core_restarted`), ends
    /// provider sessions and subscriptions, kills supervised processes, and closes the
    /// database after queued writes.
    pub async fn close(&self) {
        self.stop_scheduler();
        self.stop_defer_timer();
        self.stop_turns().await;
        self.inner.supervisor.shutdown().await;
        self.lock_heads().clear();
        self.inner.store.close().await;
    }

    fn lock_heads(&self) -> MutexGuard<'_, HashMap<ThreadId, watch::Sender<u64>>> {
        lock(&self.inner.heads)
    }

    pub(crate) fn lock_providers(&self) -> MutexGuard<'_, Vec<Arc<dyn Provider>>> {
        lock(&self.inner.providers)
    }

    pub(crate) fn lock_runs(&self) -> MutexGuard<'_, HashMap<ThreadId, ThreadRun>> {
        lock(&self.inner.runs)
    }

    pub(crate) fn lock_sessions(&self) -> MutexGuard<'_, HashMap<ThreadId, Session>> {
        lock(&self.inner.sessions)
    }

    /// The secret store.
    pub fn secrets(&self) -> &SecretStore {
        &self.inner.secrets
    }

    /// The process supervisor.
    pub fn supervisor(&self) -> &Supervisor {
        &self.inner.supervisor
    }

    /// A new id from the configured generator.
    pub(crate) fn new_id(&self) -> String {
        self.inner.ids.next()
    }

    /// The current time from the configured clock.
    pub fn now(&self) -> Timestamp {
        self.inner.clock.now()
    }

    /// Recent log lines per plugin (`plugin.logs`).
    pub fn plugin_logs(&self) -> &crate::plugin_logs::PluginLogs {
        &self.inner.plugin_logs
    }

    /// Adds a line to a plugin's log buffer, stamped with the kernel's clock.
    pub fn plugin_log(&self, plugin: &str, level: crate::plugin_logs::LogLevel, message: &str) {
        self.inner
            .plugin_logs
            .push(plugin, self.now().0, level, message);
    }

    // ---- core config & activity ----

    /// Summarises live agent turns and ready unheld queued messages across all workspaces.
    pub async fn activity(&self) -> KernelResult<CoreActivityResult> {
        let active_turns = {
            let runs = self.inner.runs.lock().unwrap_or_else(|p| p.into_inner());
            u32::try_from(runs.len()).unwrap_or(u32::MAX)
        };
        let ready_queued = self
            .inner
            .store
            .read(repo::count_ready_unheld_queue)
            .await?;
        Ok(CoreActivityResult {
            active_turns,
            ready_queued,
            idle: active_turns == 0 && ready_queued == 0,
        })
    }

    /// What the kernel uses and runs now: the database size, active turns and supervised
    /// processes.
    pub async fn stats(&self) -> KernelResult<KernelStats> {
        let active_turns = u32::try_from(lock(&self.inner.runs).len()).unwrap_or(u32::MAX);
        let processes = u32::try_from(
            self.inner.supervisor.processes().len() + self.inner.supervisor.running_pty_count(),
        )
        .unwrap_or(u32::MAX);
        let db = self.inner.database.clone();
        let database_bytes = tokio::task::spawn_blocking(move || {
            let mut total = 0u64;
            for suffix in ["", "-wal", "-shm"] {
                let mut name = db.clone().into_os_string();
                name.push(suffix);
                // A missing WAL or shared-memory file is normal; it adds nothing.
                total += std::fs::metadata(PathBuf::from(name)).map_or(0, |m| m.len());
            }
            total
        })
        .await
        .map_err(|e| StoreError::Task(e.to_string()))?;
        Ok(KernelStats {
            database_bytes,
            active_turns,
            processes,
        })
    }

    /// Reads core-level configuration (active and default Kumikit home directory, remote
    /// terminal policy).
    pub async fn core_config(&self) -> KernelResult<CoreConfigResult> {
        let default_home = self.inner.default_home_dir.to_string_lossy().into_owned();
        let (saved_home, saved_pty, saved_ports, saved_login) = self
            .inner
            .store
            .read(|c| {
                let h = repo::core_setting_get(c, "home_dir")?;
                let p = repo::core_setting_get(c, "allow_remote_terminals")?;
                let f = repo::core_setting_get(c, "allow_remote_ports")?;
                let l = repo::core_setting_get(c, LOGIN_SHELL_PATH)?;
                Ok::<_, KernelError>((h, p, f, l))
            })
            .await?;
        let home_dir = saved_home.unwrap_or_else(|| default_home.clone());
        Ok(CoreConfigResult {
            home_dir,
            default_home_dir: default_home,
            allow_remote_terminals: saved_pty.as_deref() == Some("true"),
            allow_remote_ports: saved_ports.as_deref() == Some("true"),
            login_shell_path: Some(saved_login.as_deref() != Some("false")),
        })
    }

    /// Whether paired remote connections (TLS/relay) are allowed to use PTY sessions
    /// (default `false`; ADR 0041).
    pub async fn allow_remote_terminals(&self) -> KernelResult<bool> {
        let saved = self
            .inner
            .store
            .read(|c| repo::core_setting_get(c, "allow_remote_terminals"))
            .await?;
        Ok(saved.as_deref() == Some("true"))
    }

    /// Applies the saved program settings to the supervisor (ADR 0043).
    async fn apply_program_settings(&self) -> KernelResult<()> {
        let (login, paths) = self
            .inner
            .store
            .read(|c| {
                let l = repo::core_setting_get(c, LOGIN_SHELL_PATH)?;
                let p = repo::core_setting_get(c, PROGRAM_PATHS)?;
                Ok::<_, KernelError>((l, p))
            })
            .await?;
        if login.as_deref() == Some("false") {
            self.inner.supervisor.set_login_shell(false);
        }
        self.inner
            .supervisor
            .set_program_paths(flatten_program_paths(&parse_program_paths(
                paths.as_deref(),
            )));
        Ok(())
    }

    /// The program paths the user set for `plugin`'s programs (ADR 0043).
    pub async fn program_paths(&self, plugin: &str) -> KernelResult<BTreeMap<String, String>> {
        let all = self.read_program_paths().await?;
        Ok(all.get(plugin).cloned().unwrap_or_default())
    }

    async fn read_program_paths(&self) -> KernelResult<ProgramPaths> {
        let saved = self
            .inner
            .store
            .read(|c| repo::core_setting_get(c, PROGRAM_PATHS))
            .await?;
        Ok(parse_program_paths(saved.as_deref()))
    }

    /// Sets (or with `None` clears) the user's path for `program` of `plugin`. The caller
    /// checks that the plugin may start `program`; this checks the path.
    pub async fn set_program_path(
        &self,
        plugin: &str,
        program: &str,
        path: Option<&str>,
    ) -> KernelResult<()> {
        let path = path.map(str::trim).filter(|p| !p.is_empty());
        if let Some(p) = path {
            let file = expand_tilde(p);
            crate::process::check_program_path(program, Path::new(&file))
                .map_err(KernelError::InvalidParams)?;
        }
        let mut all = self.read_program_paths().await?;
        let entry = all.entry(plugin.to_owned()).or_default();
        match path {
            Some(p) => {
                entry.insert(program.to_owned(), expand_tilde(p));
            }
            None => {
                entry.remove(program);
            }
        }
        all.retain(|_, m| !m.is_empty());
        let text = serde_json::to_string(&all)
            .map_err(|e| KernelError::Io(format!("program paths: {e}")))?;
        self.inner
            .store
            .write(move |c| repo::core_setting_set(c, PROGRAM_PATHS, &text))
            .await?;
        self.inner
            .supervisor
            .set_program_paths(flatten_program_paths(&all));
        Ok(())
    }

    /// Whether paired remote connections (TLS/relay) may forward the core's loopback ports
    /// (`proxy.open`; default `false`; ADR 0042).
    pub async fn allow_remote_ports(&self) -> KernelResult<bool> {
        let saved = self
            .inner
            .store
            .read(|c| repo::core_setting_get(c, "allow_remote_ports"))
            .await?;
        Ok(saved.as_deref() == Some("true"))
    }

    /// Updates the Kumikit home directory (`None` or empty resets to the platform default).
    pub async fn set_core_config(
        &self,
        home_dir: Option<String>,
    ) -> KernelResult<CoreConfigResult> {
        self.set_core_config_params(kumikit_protocol::methods::CoreConfigSetParams {
            home_dir,
            ..Default::default()
        })
        .await
    }

    /// Applies `core.config.set` parameters. Passing `{}` resets `homeDir` to default for
    /// backwards compatibility; passing only `allowRemoteTerminals` or `allowRemotePorts`
    /// leaves `homeDir` intact.
    pub async fn set_core_config_params(
        &self,
        params: kumikit_protocol::methods::CoreConfigSetParams,
    ) -> KernelResult<CoreConfigResult> {
        let touch_home = params.home_dir.is_some()
            || (params.allow_remote_terminals.is_none()
                && params.allow_remote_ports.is_none()
                && params.login_shell_path.is_none());
        if touch_home {
            let cleaned = params
                .home_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            match cleaned {
                None => {
                    self.inner
                        .store
                        .write(|c| repo::core_setting_delete(c, "home_dir"))
                        .await?;
                }
                Some(raw) => {
                    if raw.chars().any(|c| c.is_control()) {
                        return Err(KernelError::InvalidParams(
                            "home directory contains control characters".into(),
                        ));
                    }
                    let expanded = expand_tilde(raw);
                    if !Path::new(&expanded).is_absolute() {
                        return Err(KernelError::InvalidParams(format!(
                            "home directory must be an absolute path: `{raw}`"
                        )));
                    }
                    let val = expanded;
                    self.inner
                        .store
                        .write(move |c| repo::core_setting_set(c, "home_dir", &val))
                        .await?;
                }
            }
        }
        if let Some(allow) = params.allow_remote_terminals {
            let val = if allow { "true" } else { "false" };
            self.inner
                .store
                .write(move |c| repo::core_setting_set(c, "allow_remote_terminals", val))
                .await?;
        }
        if let Some(on) = params.login_shell_path {
            let val = if on { "true" } else { "false" };
            self.inner
                .store
                .write(move |c| repo::core_setting_set(c, LOGIN_SHELL_PATH, val))
                .await?;
            self.inner.supervisor.set_login_shell(on);
        }
        if let Some(allow) = params.allow_remote_ports {
            let val = if allow { "true" } else { "false" };
            self.inner
                .store
                .write(move |c| repo::core_setting_set(c, "allow_remote_ports", val))
                .await?;
        }
        self.core_config().await
    }

    /// Ends turns left open by a previous run (`docs/spec/03-kernel.md`, turn rules).
    async fn recover(&self) -> KernelResult<()> {
        let open = self.inner.store.read(repo::open_turns).await?;
        for (thread, turn) in open {
            let t = turn.clone();
            let pending = self
                .inner
                .store
                .read(move |c| repo::pending_approvals_of_turn(c, &t))
                .await?;
            for approval in pending {
                self.append(
                    &thread,
                    ThreadEvent::ApprovalResolved(ApprovalResolved {
                        approval,
                        decision: Resolution::Cancelled,
                        by: None,
                        plugin: None,
                        answers: None,
                    }),
                )
                .await?;
            }
            self.append(
                &thread,
                ThreadEvent::TurnEnded(TurnEnded {
                    turn,
                    outcome: TurnOutcome::Failed,
                    error: Some(CORE_RESTARTED.into()),
                }),
            )
            .await?;
        }
        // Messages that were waiting (and command triggers interrupted) when the core
        // stopped wait for the user again.
        self.inner.store.write(repo::pause_command_triggers).await?;
        let queued = self.inner.store.read(repo::threads_with_open_queue).await?;
        for thread in queued {
            self.append(
                &thread,
                ThreadEvent::QueueHeld(QueueHeld {
                    reason: QueueHold::Restarted,
                }),
            )
            .await?;
        }
        Ok(())
    }

    // ---- filesystem browsing ----

    /// Lists subdirectories of `path` on the core's machine (defaulting to the user's home
    /// directory when `path` is omitted or empty; expanding leading `~`).
    pub async fn fs_list(
        &self,
        path: Option<&str>,
        show_hidden: bool,
    ) -> KernelResult<CoreFsListResult> {
        let requested = path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        tokio::task::spawn_blocking(move || {
            list_directories_blocking(requested.as_deref(), show_hidden)
        })
        .await
        .map_err(|e| StoreError::Task(e.to_string()))?
    }

    // ---- workspaces ----

    /// Opens a workspace for an absolute directory path. The same root returns the same
    /// workspace, reopening it if it was closed.
    pub async fn workspace_open(&self, path: &str) -> KernelResult<Workspace> {
        let root = canonical_dir(path).await?;
        let name = Path::new(&root)
            .file_name()
            .map_or_else(|| root.clone(), |n| n.to_string_lossy().into_owned());
        let id = WorkspaceId(self.new_id());
        let created = self.now();
        self.inner
            .store
            .write(move |c| {
                if let Some(existing) = repo::workspace_by_root(c, &root)? {
                    if existing.closed {
                        repo::workspace_set_closed(c, &existing.workspace.id, false)?;
                    }
                    return Ok(existing.workspace);
                }
                let ws = Workspace {
                    id,
                    name,
                    root,
                    kind: None,
                };
                repo::workspace_insert(c, &ws, &created)?;
                Ok(ws)
            })
            .await
    }

    /// Opens or creates the core-managed chat workspace under `<homeDir>/chats` so users
    /// can start standalone chats without selecting a project folder.
    pub async fn workspace_chat(&self) -> KernelResult<Workspace> {
        if let Some(existing) = self.inner.store.read(repo::workspace_chat).await? {
            let root = PathBuf::from(&existing.workspace.root);
            tokio::task::spawn_blocking(move || std::fs::create_dir_all(&root))
                .await
                .map_err(|e| StoreError::Task(e.to_string()))?
                .map_err(|e| KernelError::Io(format!("cannot prepare chats folder: {e}")))?;
            if existing.closed {
                let id = existing.workspace.id.clone();
                self.inner
                    .store
                    .write(move |c| repo::workspace_set_closed(c, &id, false))
                    .await?;
            }
            return Ok(existing.workspace);
        }
        let cfg = self.core_config().await?;
        let chats_dir = PathBuf::from(&cfg.home_dir).join("chats");
        let dir_to_create = chats_dir.clone();
        tokio::task::spawn_blocking(move || std::fs::create_dir_all(&dir_to_create))
            .await
            .map_err(|e| StoreError::Task(e.to_string()))?
            .map_err(|e| KernelError::Io(format!("cannot create chats folder: {e}")))?;
        let root = canonical_dir(&chats_dir.to_string_lossy()).await?;
        let id = WorkspaceId(self.new_id());
        let created = self.now();
        self.inner
            .store
            .write(move |c| {
                if let Some(existing) = repo::workspace_chat(c)? {
                    if existing.closed {
                        repo::workspace_set_closed(c, &existing.workspace.id, false)?;
                    }
                    return Ok(existing.workspace);
                }
                if let Some(existing) = repo::workspace_by_root(c, &root)? {
                    if existing.closed {
                        repo::workspace_set_closed(c, &existing.workspace.id, false)?;
                    }
                    return Ok(existing.workspace);
                }
                let ws = Workspace {
                    id,
                    name: "Chats".into(),
                    root,
                    kind: Some(kumikit_protocol::model::WorkspaceKind::Chat),
                };
                repo::workspace_insert(c, &ws, &created)?;
                Ok(ws)
            })
            .await
    }

    /// Open workspaces.
    pub async fn workspace_list(&self) -> KernelResult<Vec<Workspace>> {
        self.inner.store.read(repo::workspace_list).await
    }

    /// Lists workspace-relative file paths for `@` mentions, optionally scoped to a linked
    /// worktree `path`. Skips common build/VCS directories and respects top-level `.gitignore`
    /// patterns. Results are sorted and capped at `limit` (default 50, max 500).
    pub async fn workspace_files_list(
        &self,
        workspace: &WorkspaceId,
        worktree_path: Option<&str>,
        query: Option<&str>,
        limit: Option<u32>,
    ) -> KernelResult<(Vec<String>, bool)> {
        let ws = self.workspace_get(workspace).await?;
        let root = match worktree_path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => PathBuf::from(canonical_dir(p).await?),
            None => PathBuf::from(&ws.root),
        };
        let query = query.unwrap_or("").trim().to_ascii_lowercase();
        let cap = usize::try_from(limit.unwrap_or(50).clamp(1, 500)).unwrap_or(50);
        tokio::task::spawn_blocking(move || list_files_under(&root, &query, cap))
            .await
            .map_err(|e| StoreError::Task(e.to_string()))?
    }

    /// An open workspace: `not_found` if there is none with this id, `conflict` if it is
    /// closed.
    pub async fn workspace_get(&self, id: &WorkspaceId) -> KernelResult<Workspace> {
        let ws = id.clone();
        let row = self
            .inner
            .store
            .read(move |c| repo::workspace_get(c, &ws))
            .await?
            .ok_or_else(|| KernelError::NotFound(format!("no workspace {id}")))?;
        if row.closed {
            return Err(KernelError::Conflict(format!("workspace {id} is closed")));
        }
        Ok(row.workspace)
    }

    /// Resolves the effective checkout root for a workspace-scoped plugin method or
    /// command (`docs/spec/03-kernel.md`, ADR 0050).
    ///
    /// When `thread` is given, verifies that it belongs to `workspace` (`invalid_params`
    /// otherwise) and, if the thread has a `worktree_path`, returns that canonical
    /// worktree root instead of the workspace root.
    pub async fn resolve_checkout_root(
        &self,
        workspace: &WorkspaceId,
        thread: Option<&ThreadId>,
    ) -> KernelResult<(Workspace, PathBuf)> {
        let ws = self.workspace_get(workspace).await?;
        let Some(tid) = thread else {
            let root = PathBuf::from(&ws.root);
            return Ok((ws, root));
        };
        let row = self.thread_row(tid).await?;
        if row.thread.workspace != *workspace {
            return Err(KernelError::InvalidParams(format!(
                "thread {tid} does not belong to workspace {workspace}"
            )));
        }
        let Some(wt) = row
            .thread
            .worktree_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            let root = PathBuf::from(&ws.root);
            return Ok((ws, root));
        };
        let canon = canonical_dir(wt).await?;
        Ok((ws, PathBuf::from(canon)))
    }

    /// The workspace a thread belongs to.
    pub async fn thread_workspace(&self, thread: &ThreadId) -> KernelResult<WorkspaceId> {
        Ok(self.thread_row(thread).await?.thread.workspace)
    }

    /// The thread an approval belongs to.
    pub async fn approval_thread(&self, approval: &ApprovalId) -> KernelResult<ThreadId> {
        let id = approval.clone();
        self.inner
            .store
            .read(move |c| repo::approval_get(c, &id))
            .await?
            .map(|row| row.thread)
            .ok_or_else(|| KernelError::NotFound(format!("no approval {approval}")))
    }

    /// Hides a workspace from the list; its threads and events are kept.
    pub async fn workspace_close(&self, id: &WorkspaceId) -> KernelResult<()> {
        let id = id.clone();
        self.inner
            .store
            .write(move |c| repo::workspace_set_closed(c, &id, true))
            .await
    }

    /// Permanently deletes a workspace and all its threads, turns, approvals, and events,
    /// removing any managed worktrees under `<homeDir>/worktrees/` exclusively referenced
    /// by those threads. Fails with `conflict` if any thread has a running or waiting turn.
    pub async fn workspace_delete(&self, id: &WorkspaceId) -> KernelResult<()> {
        let threads = self.thread_list_opts(id, true, true).await?;
        for t in &threads {
            if self.has_run(&t.id) {
                return Err(KernelError::Conflict(format!(
                    "thread {} in workspace {id} has a running turn",
                    t.id
                )));
            }
        }
        let mut sessions = Vec::new();
        {
            let mut guard = self.lock_sessions();
            for t in &threads {
                if let Some(session) = guard.remove(&t.id) {
                    sessions.push(session);
                }
                self.gateway_revoke(&t.id);
            }
        }
        for session in sessions {
            let provider = self
                .lock_providers()
                .iter()
                .find(|p| p.id() == session.provider)
                .cloned();
            if let Some(provider) = provider {
                provider.end_session(session.id).await;
            }
        }
        let ws = id.clone();
        let deleted = self
            .inner
            .store
            .write(move |c| repo::workspace_delete(c, &ws))
            .await?;
        {
            let mut heads = lock(&self.inner.heads);
            for t in &deleted {
                heads.remove(&t.id);
            }
        }
        let mut worktrees: std::collections::HashSet<String> = std::collections::HashSet::new();
        for t in &deleted {
            if let Some(wt) = &t.worktree_path {
                worktrees.insert(wt.clone());
            }
        }
        for wt_path in worktrees {
            let wt_check = wt_path.clone();
            let remaining = self
                .inner
                .store
                .read(move |c| repo::threads_using_worktree(c, &wt_check))
                .await
                .unwrap_or(1);
            if remaining == 0 {
                self.remove_worktree_if_managed(&wt_path).await;
            }
        }
        for t in deleted {
            self.announce(WorkspaceEvent::ThreadDeleted(ThreadChange { thread: t }));
        }
        Ok(())
    }

    // ---- threads ----

    /// Creates a thread with a concrete provider and model (test helper).
    #[cfg(test)]
    pub(crate) async fn thread_insert(
        &self,
        workspace: &WorkspaceId,
        provider: String,
        model: String,
        title: Option<String>,
        permission_mode: Option<PermissionMode>,
    ) -> KernelResult<Thread> {
        self.thread_insert_with_worktree(workspace, provider, model, title, permission_mode, None)
            .await
    }

    #[cfg(test)]
    pub(crate) async fn thread_insert_with_worktree(
        &self,
        workspace: &WorkspaceId,
        provider: String,
        model: String,
        title: Option<String>,
        permission_mode: Option<PermissionMode>,
        worktree_path: Option<String>,
    ) -> KernelResult<Thread> {
        self.thread_insert_opts(
            workspace,
            provider,
            model,
            title,
            permission_mode,
            BTreeMap::new(),
            worktree_path,
            None,
            false,
        )
        .await
    }

    /// Creates a thread with full options (worktree, parent, side flag).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn thread_insert_opts(
        &self,
        workspace: &WorkspaceId,
        provider: String,
        model: String,
        title: Option<String>,
        permission_mode: Option<PermissionMode>,
        options: BTreeMap<String, String>,
        worktree_path: Option<String>,
        parent: Option<ThreadId>,
        side: bool,
    ) -> KernelResult<Thread> {
        let now = self.now();
        let permission_mode = permission_mode.filter(|m| *m != PermissionMode::Standard);
        let worktree_path = match worktree_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(p) => Some(canonical_dir(p).await?),
            None => None,
        };
        let thread = Thread {
            id: ThreadId(self.new_id()),
            workspace: workspace.clone(),
            title,
            title_source: None,
            provider,
            model,
            permission_mode,
            options,
            worktree_path,
            forked_from: None,
            parent,
            side: side.then_some(true),
            status: ThreadStatus::Idle,
            created: now.clone(),
            updated: now,
        };
        let t = thread.clone();
        self.inner
            .store
            .write(move |c| {
                match repo::workspace_get(c, &t.workspace)? {
                    None => {
                        return Err(KernelError::NotFound(format!(
                            "no workspace {}",
                            t.workspace
                        )));
                    }
                    Some(ws) if ws.closed => {
                        return Err(KernelError::Conflict(format!(
                            "workspace {} is closed",
                            t.workspace
                        )));
                    }
                    Some(_) => {}
                }
                repo::thread_insert(c, &t)
            })
            .await?;
        self.announce(WorkspaceEvent::ThreadCreated(ThreadChange {
            thread: thread.clone(),
        }));
        Ok(thread)
    }

    /// The thread's effective permission mode (`standard` when unset).
    pub async fn thread_permission_mode(&self, id: &ThreadId) -> KernelResult<PermissionMode> {
        Ok(self
            .thread_row(id)
            .await?
            .thread
            .permission_mode
            .unwrap_or_default())
    }

    /// Reads up to `limit` (clamped to 200) events of `id` with `seq > after`.
    pub async fn thread_read_events(
        &self,
        id: &ThreadId,
        after: u64,
        limit: usize,
    ) -> KernelResult<Vec<StoredEvent>> {
        let tid = id.clone();
        let limit = limit.clamp(1, 200);
        self.inner
            .store
            .read(move |c| {
                repo::thread_require(c, &tid)?;
                repo::read_events(c, &tid, after, limit)
            })
            .await
    }

    /// Sets a thread's title as agent-suggested unless the user explicitly renamed it
    /// (`titleSource == user`, ADR 0030). Returns `true` when updated.
    pub async fn thread_suggest_title(&self, id: &ThreadId, title: &str) -> KernelResult<bool> {
        let trimmed = title.trim();
        if trimmed.is_empty() || trimmed.len() > 200 {
            return Err(KernelError::InvalidParams(
                "suggested title must be 1..=200 bytes".into(),
            ));
        }
        let tid = id.clone();
        let t = trimmed.to_owned();
        let updated = self.now();
        let (changed, row) = self
            .inner
            .store
            .write(move |c| repo::thread_suggest_title(c, &tid, &t, &updated))
            .await?;
        if changed {
            self.announce(WorkspaceEvent::ThreadUpdated(ThreadChange {
                thread: row.public(),
            }));
        }
        Ok(changed)
    }

    /// Threads of a workspace, most recently updated first (hides side threads by default).
    pub async fn thread_list(
        &self,
        workspace: &WorkspaceId,
        include_archived: bool,
    ) -> KernelResult<Vec<Thread>> {
        self.thread_list_opts(workspace, include_archived, false)
            .await
    }

    /// Threads of a workspace with optional archived and side-thread inclusion.
    pub async fn thread_list_opts(
        &self,
        workspace: &WorkspaceId,
        include_archived: bool,
        include_side: bool,
    ) -> KernelResult<Vec<Thread>> {
        let ws = workspace.clone();
        self.inner
            .store
            .read(move |c| {
                if repo::workspace_get(c, &ws)?.is_none() {
                    return Err(KernelError::NotFound(format!("no workspace {ws}")));
                }
                Ok(repo::thread_list(c, &ws, include_archived, include_side)?
                    .iter()
                    .map(repo::ThreadRow::public)
                    .collect())
            })
            .await
    }

    /// The stored thread row.
    pub(crate) async fn thread_row(&self, id: &ThreadId) -> KernelResult<repo::ThreadRow> {
        let id = id.clone();
        self.inner
            .store
            .read(move |c| repo::thread_require(c, &id))
            .await
    }

    /// A snapshot folded from the log, with the `seq` it reflects.
    pub async fn thread_get(&self, id: &ThreadId) -> KernelResult<ThreadSnapshot> {
        let id = id.clone();
        self.inner
            .store
            .read(move |c| {
                // One read transaction, so the row and the events are from the same commit.
                let tx = c.unchecked_transaction()?;
                let row = repo::thread_require(&tx, &id)?;
                let mut fold = Fold::new(id.clone());
                let mut after = 0;
                loop {
                    let batch = repo::read_events(&tx, &id, after, 4096)?;
                    let Some(last) = batch.last() else { break };
                    after = last.seq;
                    for e in &batch {
                        fold.apply(e.seq, &e.time, &e.event);
                    }
                }
                tx.finish()?;
                let mut thread = row.thread.clone();
                thread.status = if row.archived {
                    ThreadStatus::Archived
                } else {
                    fold.status
                };
                if let Some(updated) = &fold.updated
                    && updated > &thread.updated
                {
                    thread.updated = updated.clone();
                }
                Ok(ThreadSnapshot {
                    thread,
                    pending_approvals: fold.pending().cloned().collect(),
                    queue: fold.queue,
                    queue_hold: fold.queue_hold,
                    turns: fold.turns,
                    seq: fold.seq,
                })
            })
            .await
    }

    /// Archives a thread. Fails with `conflict` while a turn runs or waits. Ends any
    /// repeating deferred series and cancels pending deferred command tasks.
    pub async fn thread_archive(&self, id: &ThreadId) -> KernelResult<()> {
        let _dispatch = self.inner.dispatch.lock().await;
        if self.has_run(id) {
            return Err(KernelError::Conflict(format!(
                "thread {id} has a running turn"
            )));
        }
        let row = self.thread_row(id).await?;
        if matches!(
            row.thread.status,
            ThreadStatus::Running | ThreadStatus::AwaitingApproval
        ) {
            return Err(KernelError::Conflict(format!(
                "thread {id} has a running turn"
            )));
        }
        if !row.archived {
            self.end_repeats_on_archive(id).await?;
        }
        let thread = id.clone();
        self.inner
            .store
            .write(move |c| repo::thread_set_archived(c, &thread))
            .await?;
        self.announce_row(id, WorkspaceEvent::ThreadArchived).await;
        Ok(())
    }

    /// Restores an archived thread back into its workspace's active threads.
    pub async fn thread_unarchive(&self, id: &ThreadId) -> KernelResult<Thread> {
        let thread = id.clone();
        let updated = self.now();
        let row = self
            .inner
            .store
            .write(move |c| repo::thread_set_unarchived(c, &thread, &updated))
            .await?;
        let public = row.public();
        self.announce(WorkspaceEvent::ThreadUpdated(ThreadChange {
            thread: public.clone(),
        }));
        Ok(public)
    }

    /// Permanently deletes a thread and its history. Fails with `conflict` while a turn runs.
    pub async fn thread_delete(&self, id: &ThreadId) -> KernelResult<()> {
        if self.has_run(id) {
            return Err(KernelError::Conflict(format!(
                "thread {id} has a running turn"
            )));
        }
        let session = self.lock_sessions().remove(id);
        self.gateway_revoke(id);
        if let Some(session) = session {
            let provider = self
                .lock_providers()
                .iter()
                .find(|p| p.id() == session.provider)
                .cloned();
            if let Some(provider) = provider {
                provider.end_session(session.id).await;
            }
        }
        let thread = id.clone();
        let deleted = self
            .inner
            .store
            .write(move |c| repo::thread_delete(c, &thread))
            .await?;
        lock(&self.inner.heads).remove(id);
        if let Some(wt_path) = deleted.worktree_path.as_deref() {
            let wt_check = wt_path.to_owned();
            let remaining = self
                .inner
                .store
                .read(move |c| repo::threads_using_worktree(c, &wt_check))
                .await
                .unwrap_or(1);
            if remaining == 0 {
                self.remove_worktree_if_managed(wt_path).await;
            }
        }
        self.announce(WorkspaceEvent::ThreadDeleted(ThreadChange {
            thread: deleted,
        }));
        Ok(())
    }

    // ---- workspace events ----

    /// Live changes to threads on every workspace: created, status or title changed,
    /// archived. A listener that falls more than a buffer behind gets `Lagged` and should
    /// list the threads again.
    pub fn workspace_changes(&self) -> broadcast::Receiver<WorkspaceEvent> {
        self.inner.workspace_events.subscribe()
    }

    /// Live events published by plugins on `plugin:<id>/<name>[/<workspace>]` topics
    /// (ADR 0040). Listeners filter by plugin, topic name and workspace.
    pub fn plugin_topic_changes(&self) -> broadcast::Receiver<PluginTopicMessage> {
        self.inner.plugin_topics.subscribe()
    }

    /// Publishes one live event on a plugin topic. No listener is not an error.
    pub fn publish_plugin_topic(
        &self,
        plugin: String,
        name: String,
        workspace: Option<WorkspaceId>,
        event: PluginTopicEvent,
    ) {
        if self.inner.plugin_topics.receiver_count() == 0 {
            return;
        }
        let _ = self.inner.plugin_topics.send(PluginTopicMessage {
            plugin,
            name,
            workspace,
            time: self.inner.clock.now(),
            event,
        });
    }

    /// Fails with `not_found` if the workspace does not exist.
    pub async fn workspace_require(&self, id: &WorkspaceId) -> KernelResult<()> {
        let ws = id.clone();
        self.inner
            .store
            .read(move |c| match repo::workspace_get(c, &ws)? {
                Some(_) => Ok(()),
                None => Err(KernelError::NotFound(format!("no workspace {ws}"))),
            })
            .await
    }

    pub(crate) fn announce(&self, event: WorkspaceEvent) {
        // No listener is not an error.
        let _ = self.inner.workspace_events.send(event);
    }

    /// Announces a thread as it is stored now.
    async fn announce_row(&self, id: &ThreadId, make: fn(ThreadChange) -> WorkspaceEvent) {
        if self.inner.workspace_events.receiver_count() == 0 {
            return;
        }
        match self.thread_row(id).await {
            Ok(row) => self.announce(make(ThreadChange {
                thread: row.public(),
            })),
            Err(e) => tracing::warn!(thread = %id, error = %e, "cannot announce a thread change"),
        }
    }

    // ---- the log ----

    /// Appends an event, assigning `seq` and `time`, and wakes subscribers after the
    /// commit. Kernel-internal: providers emit through `EventSink`, which validates.
    pub(crate) async fn append(&self, thread: &ThreadId, event: ThreadEvent) -> KernelResult<u64> {
        let time = self.now();
        let id = thread.clone();
        // Only these kinds move a thread's derived status.
        let changes_status = matches!(
            event,
            ThreadEvent::TurnStarted(_)
                | ThreadEvent::ApprovalRequested(_)
                | ThreadEvent::ApprovalResolved(_)
                | ThreadEvent::LimitReached(_)
                | ThreadEvent::QueueResumed(_)
                | ThreadEvent::TurnEnded(_)
        );
        let usage = match &event {
            ThreadEvent::Usage(u) => Some(u.clone()),
            _ => None,
        };
        let seq = self
            .inner
            .store
            .write(move |c| repo::append_event(c, &id, &time, &event))
            .await?;
        self.bump_head(thread, seq);
        if changes_status {
            self.announce_row(thread, WorkspaceEvent::ThreadUpdated)
                .await;
        }
        if let Some(u) = usage {
            self.usage_recorded(thread, &u).await;
        }
        Ok(seq)
    }

    fn bump_head(&self, thread: &ThreadId, seq: u64) {
        let mut heads = self.lock_heads();
        match heads.get(thread) {
            Some(tx) => {
                tx.send_if_modified(|h| {
                    let newer = seq > *h;
                    if newer {
                        *h = seq;
                    }
                    newer
                });
            }
            None => {
                heads.insert(thread.clone(), watch::Sender::new(seq));
            }
        }
    }

    fn head_receiver(&self, thread: &ThreadId) -> watch::Receiver<u64> {
        self.lock_heads()
            .entry(thread.clone())
            .or_insert_with(|| watch::Sender::new(0))
            .subscribe()
    }

    /// Subscribes to a thread's log after `after`. Replay and live delivery are the same
    /// path: the subscription reads the log whenever the thread's head moves, so there is
    /// no gap or duplicate at the switchover.
    pub async fn subscribe(
        &self,
        thread: &ThreadId,
        after: u64,
    ) -> KernelResult<ThreadSubscription> {
        let head = self.thread_row(thread).await?.head;
        // The first `next_batch` reads the log after this receiver exists, so a commit
        // between the head read above and this line is still delivered.
        let rx = self.head_receiver(thread);
        Ok(ThreadSubscription {
            kernel: self.clone(),
            thread: thread.clone(),
            cursor: after,
            head,
            rx,
        })
    }
}

/// A cursor over one thread's log that waits for new events.
#[derive(Debug)]
pub struct ThreadSubscription {
    kernel: Kernel,
    thread: ThreadId,
    cursor: u64,
    head: u64,
    rx: watch::Receiver<u64>,
}

impl ThreadSubscription {
    /// The thread's last `seq` when the subscription started.
    pub fn head(&self) -> u64 {
        self.head
    }

    /// The thread.
    pub fn thread(&self) -> &ThreadId {
        &self.thread
    }

    /// The next events after the cursor, waiting until there is at least one. Returns
    /// `None` when the kernel closes.
    pub async fn next_batch(&mut self) -> KernelResult<Option<Vec<StoredEvent>>> {
        loop {
            // Mark the current head as seen *before* reading, so a commit that lands after
            // the read is guaranteed to wake `changed()` below.
            self.rx.borrow_and_update();
            let (thread, after) = (self.thread.clone(), self.cursor);
            let batch = self
                .kernel
                .inner
                .store
                .read(move |c| repo::read_events(c, &thread, after, REPLAY_BATCH))
                .await;
            let batch = match batch {
                Ok(b) => b,
                Err(KernelError::Store(StoreError::Closed)) => return Ok(None),
                Err(e) => return Err(e),
            };
            if let Some(last) = batch.last() {
                self.cursor = last.seq;
                return Ok(Some(batch));
            }
            if self.rx.changed().await.is_err() {
                return Ok(None);
            }
        }
    }
}

/// Canonicalizes an absolute directory path (expanding leading `~`) into the string stored as a
/// workspace root.
async fn canonical_dir(path: &str) -> KernelResult<String> {
    let expanded = expand_tilde(path);
    let p = PathBuf::from(&expanded);
    if !p.is_absolute() {
        return Err(KernelError::InvalidParams(format!(
            "path must be absolute: {path}"
        )));
    }
    let shown = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let canonical = std::fs::canonicalize(&p)
            .map_err(|e| KernelError::NotFound(format!("cannot open {shown}: {e}")))?;
        if !canonical.is_dir() {
            return Err(KernelError::InvalidParams(format!(
                "not a directory: {shown}"
            )));
        }
        let s = canonical
            .to_str()
            .ok_or_else(|| KernelError::InvalidParams(format!("path is not UTF-8: {shown}")))?;
        Ok(strip_verbatim(s).to_owned())
    })
    .await
    .map_err(|e| StoreError::Task(e.to_string()))?
}

fn user_home_dir() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var("USERPROFILE").ok().filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

fn list_directories_blocking(
    requested: Option<&str>,
    show_hidden: bool,
) -> KernelResult<CoreFsListResult> {
    let (target, shown) = match requested {
        Some(raw) => {
            let expanded = expand_tilde(raw);
            let p = PathBuf::from(&expanded);
            if !p.is_absolute() {
                return Err(KernelError::InvalidParams(format!(
                    "path must be absolute: {raw}"
                )));
            }
            (p, raw.to_owned())
        }
        None => {
            let dir = match user_home_dir() {
                Some(h) => h,
                None => std::env::current_dir().map_err(|e| {
                    KernelError::Io(format!("cannot determine home directory: {e}"))
                })?,
            };
            let shown = dir.to_string_lossy().into_owned();
            (dir, shown)
        }
    };

    let canonical = std::fs::canonicalize(&target).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => KernelError::NotFound(format!("cannot open {shown}: {e}")),
        std::io::ErrorKind::PermissionDenied => {
            KernelError::PermissionDenied(format!("cannot open {shown}: {e}"))
        }
        _ => KernelError::Io(format!("cannot open {shown}: {e}")),
    })?;
    if !canonical.is_dir() {
        return Err(KernelError::InvalidParams(format!(
            "not a directory: {shown}"
        )));
    }
    let path_str = canonical
        .to_str()
        .ok_or_else(|| KernelError::InvalidParams(format!("path is not UTF-8: {shown}")))?;
    let path_clean = strip_verbatim(path_str).to_owned();

    let read_dir = std::fs::read_dir(&canonical).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => {
            KernelError::PermissionDenied(format!("cannot read {path_clean}: {e}"))
        }
        std::io::ErrorKind::NotFound => {
            KernelError::NotFound(format!("cannot read {path_clean}: {e}"))
        }
        _ => KernelError::Io(format!("cannot read {path_clean}: {e}")),
    })?;

    let mut dirs: Vec<(String, PathBuf)> = Vec::new();
    let mut truncated = false;
    let mut scanned = 0usize;

    for entry in read_dir {
        scanned += 1;
        if scanned > MAX_FS_LIST_SCAN {
            truncated = true;
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let entry_path = entry.path();
        if !show_hidden && is_hidden_dir_entry(name, &entry_path) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&entry_path) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        dirs.push((name.to_owned(), entry_path));
    }

    dirs.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });
    if dirs.len() > MAX_FS_LIST_ENTRIES {
        dirs.truncate(MAX_FS_LIST_ENTRIES);
        truncated = true;
    }

    let entries = dirs
        .into_iter()
        .filter_map(|(name, entry_path)| {
            let s = entry_path.to_str()?;
            let is_git = entry_path.join(".git").symlink_metadata().is_ok();
            Some(FsDirEntry {
                name,
                path: strip_verbatim(s).to_owned(),
                is_git,
            })
        })
        .collect();

    let parent = canonical
        .parent()
        .and_then(|p| p.to_str())
        .map(|s| strip_verbatim(s).to_owned());

    let home = user_home_dir()
        .and_then(|h| std::fs::canonicalize(&h).ok().or(Some(h)))
        .and_then(|h| h.to_str().map(|s| strip_verbatim(s).to_owned()));

    Ok(CoreFsListResult {
        path: path_clean,
        parent,
        home,
        entries,
        truncated,
    })
}

fn is_hidden_dir_entry(name: &str, path: &Path) -> bool {
    if name.starts_with('.') {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            return (meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN) != 0;
        }
    }
    #[cfg(not(windows))]
    let _ = path;
    false
}

/// On Windows `canonicalize` returns `\\?\C:\…`; show the plain form for drive paths.
fn strip_verbatim(s: &str) -> &str {
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest,
        _ => s,
    }
}

fn expand_tilde(path: &str) -> String {
    let home = std::env::var("HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var("USERPROFILE").ok().filter(|v| !v.is_empty()));
    let Some(home) = home else {
        return path.to_owned();
    };
    if path == "~" {
        return home;
    }
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix(r"~\")) {
        return Path::new(&home).join(rest).to_string_lossy().into_owned();
    }
    path.to_owned()
}

/// Lists workspace-relative paths under `root` for `@` file mentions. Skips VCS and
/// build artifact directories and top-level `.gitignore` entries, matching `query_lower`
/// case-insensitively up to `limit` paths.
fn list_files_under(
    root: &Path,
    query_lower: &str,
    limit: usize,
) -> KernelResult<(Vec<String>, bool)> {
    const SKIP_DIRS: &[&str] = &[
        ".git",
        "node_modules",
        "target",
        "dist",
        "build",
        ".svelte-kit",
        ".next",
        ".nuxt",
        "__pycache__",
        ".venv",
        "venv",
    ];
    let ignored = load_simple_gitignore(root);
    let mut stack = vec![root.to_path_buf()];
    let mut matches = Vec::new();
    let mut visited = 0usize;
    const MAX_VISIT: usize = 20_000;

    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|x| x.path())).collect();
        children.sort();
        for path in children {
            visited += 1;
            if visited > MAX_VISIT {
                matches.sort();
                matches.truncate(limit);
                return Ok((matches, true));
            }
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let is_dir = path.is_dir();
            if is_dir && SKIP_DIRS.contains(&name) {
                continue;
            }
            if is_ignored(&rel_str, name, is_dir, &ignored) {
                continue;
            }
            if is_dir {
                stack.push(path);
            } else if query_lower.is_empty() || rel_str.to_ascii_lowercase().contains(query_lower) {
                matches.push(rel_str);
            }
        }
    }

    matches.sort();
    let truncated = matches.len() > limit;
    matches.truncate(limit);
    Ok((matches, truncated))
}

fn load_simple_gitignore(root: &Path) -> Vec<String> {
    let Ok(raw) = std::fs::read_to_string(root.join(".gitignore")) else {
        return Vec::new();
    };
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('!'))
        .map(|l| l.trim_start_matches('/').to_owned())
        .collect()
}

fn is_ignored(rel: &str, name: &str, is_dir: bool, patterns: &[String]) -> bool {
    for pat in patterns {
        let dir_only = pat.ends_with('/');
        let p = pat.trim_end_matches('/');
        if dir_only && !is_dir {
            continue;
        }
        if let Some(ext) = p.strip_prefix("*.") {
            if name.ends_with(&format!(".{ext}")) {
                return true;
            }
        } else if p.contains('/') {
            if rel == p || rel.starts_with(&format!("{p}/")) {
                return true;
            }
        } else if name == p {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests;

/// Core setting: whether programs are also searched for on the login shell's `PATH`.
const LOGIN_SHELL_PATH: &str = "login_shell_path";
/// Core setting: the user's program paths, `{ plugin: { program: path } }` as JSON.
const PROGRAM_PATHS: &str = "program_paths";

type ProgramPaths = BTreeMap<String, BTreeMap<String, String>>;

fn parse_program_paths(saved: Option<&str>) -> ProgramPaths {
    saved
        .and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or_default()
}

fn flatten_program_paths(all: &ProgramPaths) -> HashMap<(String, String), PathBuf> {
    all.iter()
        .flat_map(|(plugin, m)| {
            m.iter()
                .map(move |(prog, path)| ((plugin.clone(), prog.clone()), PathBuf::from(path)))
        })
        .collect()
}
