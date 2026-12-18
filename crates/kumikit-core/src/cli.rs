//! `kumikit plugin add/list/remove/pack/check/logs` (`docs/spec/10-distribution.md#local-packages`),
//! and the authoring commands `init/docs/skill/registry-entry` (`authoring`).
//!
//! The commands talk `plugin.*` to the running core. When none runs, they take the data
//! directory's lock and open the plugin host in-process, then do the same calls; both
//! paths share [`Backend`]. Prompts appear only on a terminal: without one, and without
//! `--yes`, nothing is granted and data is kept.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use kumikit_plugin_host::lifecycle::PluginHost;
use kumikit_plugin_host::manifest::{MANIFEST_FILE, Manifest, PLUGIN_API};
use kumikit_plugin_host::package;
use kumikit_protocol::methods::{
    FilesAccess, InstalledPlugin, Method, Permissions, PluginEnable, PluginInstall, PluginList,
    PluginState, PluginUninstall, WorkspacesAccess,
};
use kumikit_protocol::{ErrorCode, PROTOCOL_VERSION, RpcError};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::lock::DataDirLock;

mod authoring;
mod registry;
mod update;
pub use authoring::{EntryOptions, docs, init, registry_entry, skill};
pub use registry::{
    add_by_id, is_package_path, lock_export, lock_import, registry_add, registry_list,
    registry_remove, search, update,
};
pub use update::{UpdateOptions, replace_binary, self_update};

/// Where the core is.
#[derive(Debug, Clone)]
pub struct Target {
    /// The core's data directory (used when no core runs).
    pub data_dir: PathBuf,
    /// The core's socket or pipe.
    pub address: String,
}

/// Where the commands write. Tests capture it.
pub trait Out {
    /// Writes one line.
    fn line(&mut self, text: &str);
}

/// Standard output.
#[derive(Debug)]
pub struct Stdout;

impl Out for Stdout {
    #[allow(clippy::print_stdout)]
    fn line(&mut self, text: &str) {
        println!("{text}");
    }
}

/// Asks yes/no questions on a terminal; answers no when stdin is not one.
fn confirm(question: &str) -> bool {
    if !std::io::stdin().is_terminal() {
        return false;
    }
    #[allow(clippy::print_stdout)]
    {
        print!("{question} [y/N] ");
    }
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer).is_err() {
        return false;
    }
    matches!(answer.trim(), "y" | "Y" | "yes" | "Yes")
}

/// A running core reached over the local transport, or the data directory opened here.
enum Backend {
    Remote(Rpc),
    Local {
        host: PluginHost,
        registry: crate::registry::CoreRegistry,
        _lock: DataDirLock,
    },
}

/// A minimal NDJSON JSON-RPC client.
struct Rpc {
    reader: Box<dyn tokio::io::AsyncBufRead + Unpin + Send>,
    writer: Box<dyn tokio::io::AsyncWrite + Unpin + Send>,
    next: i64,
}

impl Rpc {
    async fn connect(address: &str) -> Result<Self> {
        let stream = crate::transport::connect(address)
            .await
            .with_context(|| format!("cannot connect to core at {address}"))?;
        let (read, write) = tokio::io::split(stream);
        let mut rpc = Rpc {
            reader: Box::new(BufReader::new(read)),
            writer: Box::new(write),
            next: 0,
        };
        rpc.request(
            "core.hello",
            json!({"protocol": PROTOCOL_VERSION.to_string(),
                   "client": {"name": "kumikit-cli", "version": kumikit_protocol::APP_VERSION}}),
        )
        .await
        .map_err(rpc_err)
        .context("the running core refused the connection")?;
        Ok(rpc)
    }

    async fn call<M: Method>(&mut self, params: &M::Params) -> Result<M::Result, RpcError> {
        let value = self
            .request(M::NAME, serde_json::to_value(params).map_err(internal)?)
            .await?;
        serde_json::from_value(value).map_err(internal)
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.next += 1;
        let id = self.next;
        let mut line =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .await
            .map_err(internal)?;
        self.writer.flush().await.map_err(internal)?;
        loop {
            let mut buf = String::new();
            if self.reader.read_line(&mut buf).await.map_err(internal)? == 0 {
                return Err(RpcError::new(
                    ErrorCode::Internal,
                    "the core closed the connection",
                ));
            }
            let v: Value = serde_json::from_str(&buf).map_err(internal)?;
            if v["id"] != id {
                continue; // a notification
            }
            if let Some(e) = v.get("error") {
                let code: ErrorCode = serde_json::from_value(e["data"]["code"].clone())
                    .unwrap_or(ErrorCode::Internal);
                let message = e["message"].as_str().unwrap_or_default().to_owned();
                return Err(RpcError::new(code, message));
            }
            return Ok(v["result"].clone());
        }
    }
}

fn internal(e: impl std::fmt::Display) -> RpcError {
    RpcError::new(ErrorCode::Internal, e.to_string())
}

fn rpc_err(e: RpcError) -> anyhow::Error {
    anyhow!("{}", e.message)
}

impl Backend {
    async fn open(target: &Target) -> Result<Backend> {
        if let Ok(stream) = crate::transport::connect(&target.address).await {
            let (read, write) = tokio::io::split(stream);
            let mut rpc = Rpc {
                reader: Box::new(BufReader::new(read)),
                writer: Box::new(write),
                next: 0,
            };
            rpc.request(
                "core.hello",
                json!({"protocol": PROTOCOL_VERSION.to_string(),
                       "client": {"name": "kumikit-cli", "version": env!("CARGO_PKG_VERSION")}}),
            )
            .await
            .map_err(rpc_err)
            .context("the running core refused the connection")?;
            return Ok(Backend::Remote(rpc));
        }
        // No core runs: work on the data directory, holding its lock.
        crate::serve::prepare_data_dir(&target.data_dir)?;
        let lock = DataDirLock::acquire(&target.data_dir)?;
        let host = crate::serve::open_core(&target.data_dir).await?;
        let registry =
            crate::registry::CoreRegistry::new(&target.data_dir, &crate::paths::process_env);
        Ok(Backend::Local {
            host,
            registry,
            _lock: lock,
        })
    }

    async fn list(&mut self) -> Result<Vec<InstalledPlugin>> {
        match self {
            Backend::Remote(rpc) => Ok(rpc
                .call::<PluginList>(&Default::default())
                .await
                .map_err(rpc_err)?
                .plugins),
            Backend::Local { host, .. } => Ok(crate::plugins::list(host).await),
        }
    }

    async fn install(&mut self, path: &str, replace: bool) -> Result<InstalledPlugin, RpcError> {
        match self {
            Backend::Remote(rpc) => Ok(rpc
                .call::<PluginInstall>(&kumikit_protocol::methods::PluginInstallParams {
                    path: Some(path.to_owned()),
                    package: None,
                    registry: None,
                    replace: replace.then_some(true),
                })
                .await?
                .plugin),
            Backend::Local { host, .. } => crate::plugins::install(host, path, replace).await,
        }
    }

    async fn enable(&mut self, id: &str, grant: &Permissions) -> Result<InstalledPlugin> {
        match self {
            Backend::Remote(rpc) => Ok(rpc
                .call::<PluginEnable>(&kumikit_protocol::methods::PluginEnableParams {
                    plugin: id.to_owned(),
                    grant: grant.clone(),
                })
                .await
                .map_err(rpc_err)?
                .plugin),
            Backend::Local { host, .. } => crate::plugins::enable(host, id, grant)
                .await
                .map_err(rpc_err),
        }
    }

    async fn devices(&mut self) -> Result<Vec<kumikit_protocol::methods::Device>> {
        match self {
            Backend::Remote(rpc) => Ok(rpc
                .call::<kumikit_protocol::methods::AuthDevicesList>(&Default::default())
                .await
                .map_err(rpc_err)?
                .devices),
            Backend::Local { host, .. } => Ok(host
                .manager()
                .kernel()
                .device_list()
                .await
                .map_err(|e| anyhow!("{e}"))?
                .into_iter()
                .map(|d| kumikit_protocol::methods::Device {
                    id: d.id,
                    name: d.name,
                    created: d.created,
                    last_seen: d.last_seen,
                    current: None,
                })
                .collect()),
        }
    }

    async fn revoke(&mut self, id: &str) -> Result<()> {
        match self {
            Backend::Remote(rpc) => {
                rpc.call::<kumikit_protocol::methods::AuthDevicesRevoke>(
                    &kumikit_protocol::methods::DeviceRef {
                        device: id.to_owned(),
                    },
                )
                .await
                .map_err(rpc_err)?;
                Ok(())
            }
            Backend::Local { host, .. } => host
                .manager()
                .kernel()
                .device_revoke(id)
                .await
                .map_err(|e| anyhow!("{e}")),
        }
    }

    async fn uninstall(&mut self, id: &str, delete_data: bool) -> Result<()> {
        match self {
            Backend::Remote(rpc) => {
                rpc.call::<PluginUninstall>(&kumikit_protocol::methods::PluginUninstallParams {
                    plugin: id.to_owned(),
                    delete_data: Some(delete_data),
                })
                .await
                .map_err(rpc_err)?;
                Ok(())
            }
            Backend::Local { host, .. } => host
                .uninstall(id, delete_data)
                .await
                .map_err(|e| anyhow!("{e}")),
        }
    }
}

/// The permissions in plain words, one line each (`docs/spec/04-plugin-host.md#permissions`).
pub fn describe(p: &Permissions) -> Vec<String> {
    let mut lines = Vec::new();
    for prog in &p.spawn {
        lines.push(format!(
            "can start the `{prog}` program, which runs with your full user access, outside the sandbox"
        ));
    }
    for prog in &p.pty {
        lines.push(format!(
            "can run an interactive shell (`{prog}`), which runs with your full user access, outside the sandbox"
        ));
    }
    for host in &p.network {
        lines.push(format!("can connect to {host}"));
    }
    match p.files {
        FilesAccess::None => {}
        FilesAccess::ReadWorkspace => lines.push("can read files in your workspaces".into()),
        FilesAccess::Workspace => {
            lines.push("can read and change files in your workspaces".into());
        }
    }
    for s in &p.secrets {
        lines.push(format!("can read the secret `{s}`"));
    }
    if p.tools {
        lines.push("can let its agent use tools that other plugins contribute".into());
    }
    for op in &p.client {
        lines.push(
            match op.as_str() {
                "workspaces.list" => "can list your workspaces",
                "threads.read" => "can read threads",
                "threads.create" => "can start threads",
                "threads.send" => "can send messages to threads",
                "threads.steer" => "can steer running turns",
                "threads.defer" => "can schedule deferred messages on threads",
                "threads.queue" => "can inspect and edit thread message queues",
                "threads.title.suggest" => "can suggest titles for threads",
                "threads.cancel" => "can cancel running turns",
                "approvals.respond" => "can answer approvals (allow or deny)",
                other => return vec![format!("asks for an unknown client operation `{other}`")],
            }
            .into(),
        );
    }
    if !p.client.is_empty() {
        match p.workspaces {
            WorkspacesAccess::None => {}
            WorkspacesAccess::Linked => lines.push("only in the workspaces you link to it".into()),
            WorkspacesAccess::All => lines.push("in every workspace".into()),
        }
    }
    if p.schedules {
        lines.push("can run on a schedule, even when you are not using Kumikit".into());
    }
    for contract in &p.uses {
        match kumikit_plugin_host::contracts::contract_title(contract) {
            Some(title) => lines.push(format!(
                "can read and use {title} (`{contract}`) from other plugins"
            )),
            None => lines.push(format!("can read and use `{contract}` from other plugins")),
        }
    }
    let scope_words = match p.workspaces {
        WorkspacesAccess::All => "in all workspaces",
        WorkspacesAccess::Linked | WorkspacesAccess::None => "in your linked workspaces",
    };
    for sub in &p.subscribe {
        let mut line = if let Some(rest) = sub.topic.strip_prefix("contract:") {
            if let Some((cid, name)) = rest.split_once('/') {
                match kumikit_plugin_host::contracts::contract_title(cid) {
                    Some(title) => format!("is told about {title}: {name} (`{}`)", sub.topic),
                    None => format!("is told about `{}`", sub.topic),
                }
            } else {
                format!("is told about `{}`", sub.topic)
            }
        } else if let Some(rest) = sub.topic.strip_prefix("plugin:") {
            if let Some((pid, name)) = rest.split_once('/') {
                format!("is told about `{name}` from `{pid}`")
            } else {
                format!("is told about `{}`", sub.topic)
            }
        } else if let Some(name) = sub.topic.strip_prefix("kernel:") {
            match name {
                "thread.created" => format!("is told when threads are created {scope_words}"),
                "turn.finished" => format!("is told when agent turns finish {scope_words}"),
                "usage" => format!("is told how many tokens agent turns use {scope_words}"),
                _ => format!("is told about `{}`", sub.topic),
            }
        } else {
            format!("is told about `{}`", sub.topic)
        };
        if sub.activate {
            line.push_str(", and may start to handle it");
        }
        lines.push(line);
    }
    if let Some(l) = p.limits {
        if let Some(mb) = l.memory_mb {
            lines.push(format!(
                "may use up to {mb} MiB of memory per instance (default 64)"
            ));
        }
        if let Some(s) = l.call_timeout_s {
            lines.push(format!("may compute for up to {s} s per call (default 10)"));
        }
    }
    if lines.is_empty() {
        lines.push("needs no permissions".into());
    }
    lines
}

/// Reads the manifest inside a package without installing it.
fn peek_manifest(file: &Path) -> Result<Manifest> {
    crate::plugins::peek_manifest(file).map_err(|e| anyhow!(e))
}

/// Whether a package file or plugin folder holds a UI plugin (`kind = ["ui"]`), which
/// goes to this computer's client plugin store rather than to a core.
fn is_ui_target(path: &Path) -> Result<bool> {
    if path.is_dir() {
        return Ok(is_client_package(path));
    }
    let dir = tempfile::tempdir()?;
    package::unpack(path, dir.path()).map_err(|e| anyhow!("{e}"))?;
    Ok(is_client_package(dir.path()))
}

/// `kumikit plugin add <file|dir> [--replace] [--yes]`: a core plugin goes to the core; a
/// UI plugin to this computer's client plugin store (ADR 0049).
pub async fn add(
    target: &Target,
    path: &Path,
    replace: bool,
    yes: bool,
    out: &mut dyn Out,
) -> Result<()> {
    let path =
        std::fs::canonicalize(path).with_context(|| format!("cannot read {}", path.display()))?;
    if is_ui_target(&path)? {
        return add_ui(&ui_store(&crate::paths::process_env)?, &path, replace, out).await;
    }
    let manifest = if path.is_dir() {
        Manifest::load(&path).map_err(|e| anyhow!("{e}"))?
    } else {
        peek_manifest(&path)?
    };
    // The core verifies the package itself; this is only to say who signed it. A folder
    // is packed unsigned.
    let signer = if path.is_dir() {
        None
    } else {
        package::verify_package(&path)
            .map_err(|e| anyhow!("{e}"))?
            .key()
    };
    let mut backend = Backend::open(target).await?;
    let path_str = path
        .to_str()
        .ok_or_else(|| anyhow!("the path is not UTF-8"))?;
    let plugin = match backend.install(path_str, replace).await {
        Ok(p) if replace && p.state == PluginState::Enabled => {
            out.line(&format!(
                "Replaced {} with {} {}; its permissions are no wider, so it stays enabled.",
                p.id, p.id, p.version
            ));
            return Ok(());
        }
        Ok(p) => p,
        Err(e) if e.data.code == ErrorCode::Conflict && !replace => {
            // Installed earlier; finish granting it if that never happened.
            let existing = backend
                .list()
                .await?
                .into_iter()
                .find(|p| p.id == manifest.id)
                .ok_or_else(|| rpc_err(e))?;
            let local = existing.source == Some(kumikit_protocol::methods::PluginSource::File);
            if existing.state == PluginState::Enabled {
                out.line(&format!(
                    "{} {} is already installed and enabled.{}",
                    existing.id,
                    existing.version,
                    if local {
                        " Add --replace to install this build over it."
                    } else {
                        ""
                    }
                ));
                return Ok(());
            }
            if existing.version != manifest.version {
                bail!(
                    "{} {} is installed; {} to install {}",
                    existing.id,
                    existing.version,
                    if local {
                        "add --replace"
                    } else {
                        "remove it first"
                    },
                    manifest.version
                );
            }
            existing
        }
        Err(e) => return Err(rpc_err(e)),
    };

    out.line(&format!(
        "{} {} ({})",
        plugin.name, plugin.version, plugin.id
    ));
    if let Some(d) = &plugin.description {
        out.line(d);
    }
    let publisher = plugin.id.split('.').next().unwrap_or_default();
    out.line(&format!("Publisher: {publisher}"));
    if publisher == LOCAL_PUBLISHER {
        out.line("A local-only plugin: no registry accepts `local.` ids.");
    }
    if let Some(r) = &plugin.repository {
        out.line(&format!("Repository: {r}"));
    }
    match signer {
        Some(key) => out.line(&format!(
            "Signed by key {}; not checked against a registry.",
            key.grouped()
        )),
        None => out.line("This package is not signed; Kumikit cannot check who made it."),
    }
    if replace && plugin.granted.is_none() && plugin.state != PluginState::Installed {
        out.line("This build asks for more permissions than the one it replaced.");
    }
    if !manifest.contributes.contracts.is_empty() {
        for c in &manifest.contributes.contracts {
            match kumikit_plugin_host::contracts::contract_title(&c.id) {
                Some(title) => out.line(&format!("Provides {title} (`{}`).", c.id)),
                None => out.line(&format!("Provides `{}`.", c.id)),
            }
        }
    }
    out.line("It asks for these permissions. It:");
    for line in describe(&plugin.requested) {
        out.line(&format!("  - {line}"));
    }
    if !yes && !confirm("Grant these permissions and enable it?") {
        out.line(&format!(
            "{} is installed but not enabled. Run `kumikit plugin add {} --yes` to grant and enable it.",
            plugin.id,
            path.display()
        ));
        return Ok(());
    }
    let enabled = backend.enable(&plugin.id, &plugin.requested).await?;
    out.line(&format!("Enabled {}.", enabled.id));
    for p in &enabled.contributes.providers {
        out.line(&format!("Provider: {p}"));
    }
    Ok(())
}

/// The publisher of local-only plugins, which no registry accepts.
const LOCAL_PUBLISHER: &str = "local";

/// This computer's client plugin store: `<client data>/ui-plugins/`, with the UI plugins
/// bundled with the desktop app (which cannot be replaced) when they can be found.
pub fn ui_store(env: crate::paths::Env<'_>) -> Result<kumikit_registry::client_store::Store> {
    let client = kumikit_protocol::local::client_data_dir(crate::paths::Platform::current(), env)
        .ok_or_else(|| {
        anyhow!("cannot find the client data directory; set KUMIKIT_CLIENT_DATA_DIR")
    })?;
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf));
    Ok(kumikit_registry::client_store::Store {
        bundled: bundled_ui_plugins(env, exe_dir.as_deref()),
        installed: client.join("ui-plugins"),
    })
}

/// The desktop app's bundled UI plugins: `KUMIKIT_BUNDLED_UI_PLUGINS`, else a
/// `ui-plugins/` directory where the app's resources sit relative to the `kumikit` binary
/// next to it (Windows and archives, macOS, Linux packages).
fn bundled_ui_plugins(env: crate::paths::Env<'_>, exe_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = env("KUMIKIT_BUNDLED_UI_PLUGINS") {
        return Some(PathBuf::from(dir));
    }
    let exe_dir = exe_dir?;
    [
        exe_dir.join("ui-plugins"),
        exe_dir.join("../Resources/ui-plugins"),
        exe_dir.join("../lib/kumikit/ui-plugins"),
        exe_dir.join("../lib/Kumikit/ui-plugins"),
        exe_dir.join("../share/kumikit/ui-plugins"),
    ]
    .into_iter()
    .find(|d| d.is_dir())
}

/// Installs (or with `replace`, reinstalls) a UI plugin into the client plugin store.
/// Trust for inline code is the app's to ask for; nothing here grants it.
async fn add_ui(
    store: &kumikit_registry::client_store::Store,
    path: &Path,
    replace: bool,
    out: &mut dyn Out,
) -> Result<()> {
    let store = store.clone();
    let p = path.to_owned();
    let entry = tokio::task::spawn_blocking(move || store.install_local(&p, replace))
        .await?
        .map_err(|e| match e {
            kumikit_registry::client_store::StoreError::Conflict(m) if !replace => {
                anyhow!("{m}; add --replace to install this build over a local one")
            }
            other => anyhow!("{other}"),
        })?;
    let name = entry.manifest["name"].as_str().unwrap_or(&entry.id);
    out.line(&format!(
        "Installed the UI plugin {name} {} ({}) on this computer.",
        entry.version, entry.id
    ));
    if entry.id.split('.').next() == Some(LOCAL_PUBLISHER) {
        out.line("A local-only plugin: no registry accepts `local.` ids.");
    }
    let inline = entry.manifest["ui"]["isolation"]
        .as_str()
        .unwrap_or("inline")
        == "inline";
    if inline {
        out.line("Its code runs inside the app, so the app asks you to trust it before it runs.");
    }
    out.line("In the desktop app, choose Reload on it in Plugins, or run `Reload local UI plugins` from the command palette.");
    Ok(())
}

/// `kumikit plugin logs <id> [-n <lines>]`: the plugin's recent log lines, kept in memory
/// by the running core.
pub async fn logs(target: &Target, id: &str, limit: Option<u32>, out: &mut dyn Out) -> Result<()> {
    let mut rpc = Rpc::connect(&target.address).await.map_err(|_| {
        anyhow!(
            "no core is running at {}; plugin logs are kept by the running core only",
            target.address
        )
    })?;
    let r = rpc
        .call::<kumikit_protocol::methods::PluginLogs>(
            &kumikit_protocol::methods::PluginLogsParams {
                plugin: id.to_owned(),
                limit,
            },
        )
        .await
        .map_err(rpc_err)?;
    if r.lines.is_empty() {
        out.line(&format!(
            "{id} has written no log lines since the core started."
        ));
        return Ok(());
    }
    if r.truncated {
        out.line("(older lines are not shown)");
    }
    for l in r.lines {
        let level = serde_json::to_value(l.level)
            .ok()
            .and_then(|v| v.as_str().map(str::to_uppercase))
            .unwrap_or_default();
        out.line(&format!("{} {level:5} {}", l.time, l.message));
    }
    Ok(())
}

/// `kumikit plugin list`.
pub async fn list(target: &Target, out: &mut dyn Out) -> Result<()> {
    let mut backend = Backend::open(target).await?;
    let plugins = backend.list().await?;
    if plugins.is_empty() {
        out.line("No plugins are installed.");
    }
    for p in plugins {
        let state = match p.state {
            PluginState::Installed => "installed (not enabled)",
            PluginState::Enabled => "enabled",
            PluginState::Disabled => "disabled",
        };
        out.line(&format!("{} {}  {state}", p.id, p.version));
        for prov in &p.contributes.providers {
            out.line(&format!("  provider {prov}"));
        }
        if let Some(f) = &p.failure {
            out.line(&format!("  failed: {}", f.message));
        }
        if let Some(e) = &p.error {
            out.line(&format!("  cannot be loaded: {e}"));
        }
    }
    Ok(())
}

/// `kumikit plugin remove <id> [--yes] [--keep-data]`.
pub async fn remove(
    target: &Target,
    id: &str,
    yes: bool,
    keep_data: bool,
    out: &mut dyn Out,
) -> Result<()> {
    let mut backend = Backend::open(target).await?;
    let delete_data = !keep_data
        && (yes
            || confirm(&format!(
                "Also delete {id}'s data (its stored state and files)?"
            )));
    backend.uninstall(id, delete_data).await?;
    out.line(&if delete_data {
        format!("Removed {id} and its data.")
    } else {
        format!("Removed {id}; its data was kept.")
    });
    Ok(())
}

/// `kumikit plugin pack <dir> [-o <file>]`: validates the manifest and writes a `.kkp`.
pub fn pack(
    dir: &Path,
    output: Option<&Path>,
    key: Option<&package::SigningKey>,
    out: &mut dyn Out,
) -> Result<()> {
    // UI plugins and themes are checked as the app's plugin store checks them; anything
    // else as a core plugin.
    let (id, version) = match kumikit_assets::ui_manifest::check(dir) {
        Ok((id, version, _)) => (id, version),
        Err(ui_problems) if is_client_package(dir) => bail!("{ui_problems}"),
        Err(_) => {
            let m = Manifest::load(dir).map_err(|e| anyhow!("{e}"))?;
            (m.id, m.version)
        }
    };
    let file = output.map_or_else(
        || PathBuf::from(format!("{id}-{version}.kkp")),
        Path::to_path_buf,
    );
    package::pack_signed(dir, &file, key).map_err(|e| anyhow!("{e}"))?;
    match key {
        Some(k) => out.line(&format!(
            "Wrote {}, signed by {}",
            file.display(),
            k.public()
        )),
        None => out.line(&format!("Wrote {}", file.display())),
    }
    Ok(())
}

/// `kumikit plugin check <dir>`: every problem `pack` and install would find in a plugin
/// folder, at once: the manifest (core or UI), its JSON Schemas, worlds, the files it
/// names (component, icons, entry, settings schema) and the package layout. Fails if
/// there is any.
pub fn check(dir: &Path, out: &mut dyn Out) -> Result<()> {
    if !dir.join(MANIFEST_FILE).is_file() {
        bail!("{} has no {MANIFEST_FILE}", dir.display());
    }
    let mut problems: Vec<String> = Vec::new();
    let mut what = None;
    if is_client_package(dir) {
        match kumikit_assets::ui_manifest::check(dir) {
            Ok((id, version, manifest)) => {
                if let Some(file) = manifest["contributes"]["settings"].as_str() {
                    match std::fs::read_to_string(dir.join(file)) {
                        Ok(text) => problems.extend(
                            kumikit_plugin_host::settings::schema_file_problems(&text, &[]),
                        ),
                        Err(e) => problems.push(format!("cannot read {file}: {e}")),
                    }
                }
                let isolation = manifest["ui"]["isolation"].as_str().unwrap_or("inline");
                what = Some((id, version, format!("UI plugin ({isolation})")));
            }
            Err(e) => problems.extend(e.split("; ").map(str::to_owned)),
        }
    } else {
        match Manifest::load(dir) {
            Ok(m) => {
                let kind = if m.wasm().is_some() {
                    format!("core plugin, plugin API {PLUGIN_API}")
                } else {
                    "core plugin, no component".to_owned()
                };
                what = Some((m.id, m.version, kind));
            }
            Err(e) => problems.extend(e.problems),
        }
    }
    // The package layout: what `pack` would refuse (links, unsafe paths, sizes).
    let scratch = tempfile::tempdir()?;
    if let Err(e) = package::pack(dir, &scratch.path().join("check.kkp")) {
        problems.push(format!("cannot be packed: {e}"));
    }
    if !problems.is_empty() {
        for p in &problems {
            out.line(&format!("problem: {p}"));
        }
        bail!(
            "{} has {} problem{}",
            dir.display(),
            problems.len(),
            if problems.len() == 1 { "" } else { "s" }
        );
    }
    if let Some((id, version, kind)) = what {
        out.line(&format!("{id} {version}: {kind}; no problems found."));
        if id.split('.').next() == Some(LOCAL_PUBLISHER) {
            out.line("`local.` ids are for this computer only: registries do not accept them.");
        }
    }
    Ok(())
}

/// Whether the manifest in `dir` says `kind = ["ui"]`.
fn is_client_package(dir: &Path) -> bool {
    #[derive(serde::Deserialize)]
    struct Kind {
        kind: Vec<String>,
    }
    std::fs::read_to_string(dir.join("plugin.toml"))
        .ok()
        .and_then(|t| toml::from_str::<Kind>(&t).ok())
        .is_some_and(|k| k.kind.len() == 1 && k.kind[0] == "ui")
}

/// Connects to the running core and completes the handshake; fails if none runs.
async fn running(target: &Target) -> Result<Rpc> {
    let stream = crate::transport::connect(&target.address)
        .await
        .map_err(|_| {
            anyhow!(
                "no core is running at {}; start one with `kumikit serve --listen <host>`",
                target.address
            )
        })?;
    let (read, write) = tokio::io::split(stream);
    let mut rpc = Rpc {
        reader: Box::new(BufReader::new(read)),
        writer: Box::new(write),
        next: 0,
    };
    rpc.request(
        "core.hello",
        json!({"protocol": PROTOCOL_VERSION.to_string(),
               "client": {"name": "kumikit-cli", "version": env!("CARGO_PKG_VERSION")}}),
    )
    .await
    .map_err(rpc_err)
    .context("the running core refused the connection")?;
    Ok(rpc)
}

/// `kumikit pair [--json]` (`docs/spec/02-protocol.md#pairing`).
pub async fn pair(target: &Target, as_json: bool, out: &mut dyn Out) -> Result<()> {
    let mut rpc = running(target).await?;
    let code = rpc
        .call::<kumikit_protocol::methods::AuthPairingCreate>(&Default::default())
        .await
        .map_err(rpc_err)?;
    if as_json {
        out.line(&serde_json::to_string(&code)?);
        return Ok(());
    }
    out.line(&format!("Pairing code: {}", code.code));
    out.line(&format!("Valid until:  {} (works once)", code.expires));
    out.line(&format!("Fingerprint:  {}", code.fingerprint));
    out.line(&format!("Address:      {}", code.url));
    out.line("");
    out.line("In the Kumikit app, add a core with this address and code. Before you confirm,");
    out.line("check that the fingerprint the app shows is the one above.");
    Ok(())
}

/// `kumikit devices list`.
pub async fn devices_list(target: &Target, out: &mut dyn Out) -> Result<()> {
    let mut backend = Backend::open(target).await?;
    let devices = backend.devices().await?;
    if devices.is_empty() {
        out.line("No devices are paired.");
    }
    for d in devices {
        let seen = d
            .last_seen
            .map(|t| format!("last seen {t}"))
            .unwrap_or_else(|| "never connected since pairing".into());
        out.line(&format!(
            "{}  {}  paired {}, {seen}",
            d.id, d.name, d.created
        ));
    }
    Ok(())
}

/// `kumikit devices revoke <id>`.
pub async fn devices_revoke(target: &Target, id: &str, out: &mut dyn Out) -> Result<()> {
    let mut backend = Backend::open(target).await?;
    backend.revoke(id).await?;
    out.line(&format!(
        "Revoked {id}. Its connections are closed and its token no longer works."
    ));
    Ok(())
}

/// `kumikit mcp`: what an agent starts as its MCP server for the tool gateway
/// (`docs/spec/03-kernel.md#tool-gateway`). Connects to the core on this machine, attaches
/// with `KUMIKIT_MCP_TOKEN`, then copies MCP lines between stdin/stdout and the core.
/// Nothing but MCP goes to stdout; problems go to stderr.
pub async fn mcp(target: &Target) -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let token = std::env::var(kumikit_kernel::gateway::TOKEN_VAR).map_err(|_| {
        anyhow!(
            "{} is not set; agents get it from their provider",
            kumikit_kernel::gateway::TOKEN_VAR
        )
    })?;
    let stream = crate::transport::connect(&target.address)
        .await
        .map_err(|_| anyhow!("no core is running on this machine (at {})", target.address))?;
    let (core_read, mut core_write) = tokio::io::split(stream);
    let attach = serde_json::json!({
        "jsonrpc": "2.0", "id": 0, "method": "gateway.attach", "params": { "token": token },
    });
    core_write
        .write_all(format!("{attach}\n").as_bytes())
        .await?;
    let mut core_read = BufReader::new(core_read);
    let mut line = String::new();
    core_read.read_line(&mut line).await?;
    let answer: serde_json::Value = serde_json::from_str(&line)
        .map_err(|_| anyhow!("the core did not answer gateway.attach"))?;
    if let Some(e) = answer.get("error") {
        return Err(anyhow!(
            "the core refused the tool gateway: {}",
            e["message"].as_str().unwrap_or("no reason")
        ));
    }
    copy_lines(core_read, core_write).await
}

/// How `kumikit bridge --start` starts a core when none answers: the `kumikit serve`
/// options a client may pass through (`docs/spec/02-protocol.md#starting-a-core`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartOptions {
    /// `--bundled-plugins` for the started core; `None` lets it look next to the binary.
    pub bundled_plugins: Option<PathBuf>,
    /// `--exit-when-idle-ms` for the started core; `None` keeps it running.
    pub exit_when_idle_ms: Option<u64>,
}

/// `kumikit bridge`: copies JSON-RPC lines between stdin/stdout and the core on this
/// machine (`docs/spec/02-protocol.md#stdio-over-ssh`). Clients run it locally and over
/// SSH. With `start` and no core running, it starts `kumikit serve` detached first and
/// waits for its `ready` line; when the core refuses to start, its `error` line becomes
/// the bridge's error.
pub async fn bridge(target: &Target, start: Option<&StartOptions>) -> Result<()> {
    let stream = match crate::transport::connect(&target.address).await {
        Ok(stream) => stream,
        Err(_) => match start {
            Some(options) => start_core(target, options).await?,
            None => bail!("no core is running on this machine (at {})", target.address),
        },
    };
    let (core_read, core_write) = tokio::io::split(stream);
    copy_lines(core_read, core_write).await
}

/// How long a started core may take to print `ready`.
const START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Starts `kumikit serve` detached, waits for its first `ready` or `error` line, and
/// connects to it.
async fn start_core(target: &Target, options: &StartOptions) -> Result<crate::transport::Stream> {
    let exe = std::env::current_exe().context("locating the kumikit binary")?;
    let mut child =
        spawn_detached_serve(&exe, target, options).context("starting kumikit serve")?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("the started core has no stdout"))?;
    let address = target.address.clone();
    let read = tokio::task::spawn_blocking(move || {
        let line = startup_line(std::io::BufReader::new(stdout), &address);
        // Reap the core whenever it exits, so it never lingers as a zombie of the bridge.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        line
    });
    let started = match tokio::time::timeout(START_TIMEOUT, read).await {
        Ok(Ok(result)) => result,
        Ok(Err(e)) => Err(anyhow!("waiting for the core: {e}")),
        Err(_) => Err(anyhow!(
            "started the core, but it was not ready within {} s",
            START_TIMEOUT.as_secs()
        )),
    };
    if let Err(why) = started {
        // A concurrent `bridge --start` may have won the data-directory lock (ours then
        // fails on it) and still be binding the socket; use that core if it answers.
        for _ in 0..40 {
            if let Ok(stream) = crate::transport::connect(&target.address).await {
                return Ok(stream);
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        return Err(why);
    }
    crate::transport::connect(&target.address)
        .await
        .with_context(|| format!("cannot connect to the core at {}", target.address))
}

/// Reads a starting core's stdout until `ready <address>` (started) or `error <message>`
/// (refused, with the reason) (`docs/spec/02-protocol.md#readiness`).
fn startup_line(mut out: impl BufRead, address: &str) -> Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        if out
            .read_line(&mut line)
            .context("reading the core's output")?
            == 0
        {
            bail!("the core exited before it was ready");
        }
        let text = line.trim_end();
        if let Some(bound) = text.strip_prefix("ready ") {
            if bound == address {
                return Ok(());
            }
            bail!("the core is listening at {bound}, not {address}");
        }
        if let Some(message) = text.strip_prefix("error ") {
            let message = message.trim();
            if message.is_empty() {
                bail!("the core exited before it was ready");
            }
            bail!("{message}");
        }
        // `remote <url> <fingerprint>` and anything else come before `ready`.
    }
}

fn spawn_detached_serve(
    exe: &Path,
    target: &Target,
    options: &StartOptions,
) -> std::io::Result<std::process::Child> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(exe);
    cmd.arg("serve")
        .arg("--socket")
        .arg(&target.address)
        .arg("--data-dir")
        .arg(&target.data_dir);
    if let Some(dir) = &options.bundled_plugins {
        cmd.arg("--bundled-plugins").arg(dir);
    }
    if let Some(ms) = options.exit_when_idle_ms {
        cmd.arg("--exit-when-idle-ms").arg(ms.to_string());
    }
    // stdout only until `ready`; logs are not kept (a closed stderr would make the core's
    // log writes fail once the bridge is gone).
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Start a new session so closing the SSH channel (SIGHUP) or the client's process
        // group never stops the core.
        // SAFETY: `setsid(2)` is async-signal-safe (POSIX) and makes no allocations.
        #[allow(unsafe_code)]
        unsafe {
            cmd.pre_exec(|| {
                rustix::process::setsid().map_err(std::io::Error::from)?;
                Ok(())
            });
        }
        cmd.spawn()
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        // Leave the client's job object if there is one (a terminal or a test runner), so
        // closing the client does not kill the core. A job that forbids breaking away
        // refuses the flag; start inside it then.
        let base = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
        match cmd.creation_flags(base | CREATE_BREAKAWAY_FROM_JOB).spawn() {
            Ok(c) => Ok(c),
            Err(_) => cmd.creation_flags(base).spawn(),
        }
    }
}

/// Copies lines between stdin/stdout and a core connection until either side ends.
async fn copy_lines<R, W>(core_read: R, core_write: W) -> Result<()>
where
    R: tokio::io::AsyncRead + Send + Unpin + 'static,
    W: tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    use crate::messages::{LineReader, LineWriter, MessageReader, MessageWriter, Received};

    /// Copies whole messages from `from` into a writer task, until the end or an error.
    async fn copy<R: MessageReader, W: MessageWriter>(
        mut from: R,
        to: W,
        what: &str,
    ) -> Result<()> {
        let (tx, rx) = tokio::sync::mpsc::channel::<String>(64);
        let (_close, close_rx) = tokio::sync::oneshot::channel();
        let writer = tokio::spawn(to.run(rx, close_rx));
        let result = loop {
            match from.recv().await {
                Ok(Received::Message(m)) if m.is_empty() => {}
                Ok(Received::Message(m)) => {
                    let line = String::from_utf8(m)
                        .map_err(|_| anyhow!("{what} sent a message that is not UTF-8"))?;
                    if tx.send(line).await.is_err() {
                        break Ok(());
                    }
                }
                Ok(Received::Eof) => break Ok(()),
                Ok(Received::Refused(why)) => break Err(anyhow!("{what}: {why}")),
                Err(e) => break Err(anyhow!("{what}: {e}")),
            }
        };
        drop(tx);
        let _ = writer.await;
        result
    }

    let up = copy(
        LineReader::new(tokio::io::stdin()),
        LineWriter::new(core_write),
        "the client",
    );
    let down = copy(
        LineReader::new(core_read),
        LineWriter::new(tokio::io::stdout()),
        "the core",
    );
    // Either direction ending ends the bridge: the client left, or the core closed.
    tokio::select! {
        r = up => r,
        r = down => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_started_core_says_ready_or_why_not() {
        let read = |text: &str| startup_line(text.as_bytes(), "/tmp/s.sock");
        assert!(read("ready /tmp/s.sock\n").is_ok());
        assert!(read("remote wss://127.0.0.1:7463/rpc ab:cd\nready /tmp/s.sock\n").is_ok());
        let err = |text: &str| read(text).unwrap_err().to_string();
        assert_eq!(
            err("error kumikit serve: the data was written by a newer Kumikit\n"),
            "kumikit serve: the data was written by a newer Kumikit"
        );
        assert_eq!(err("error \n"), "the core exited before it was ready");
        assert_eq!(err(""), "the core exited before it was ready");
        assert!(err("ready /other.sock\n").contains("/other.sock"));
    }
}
