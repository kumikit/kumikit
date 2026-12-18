//! `kumikit serve`: open the kernel, listen on the local transport, serve connections
//! until asked to stop.

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use kumikit_kernel::{Kernel, KernelConfig};
use kumikit_plugin_host::engine::EngineConfig;
use kumikit_plugin_host::lifecycle::{HostConfig, PluginHost};
use kumikit_plugin_host::manager::{Dirs, Manager};
use kumikit_plugin_host::runtime::Runtime;

use crate::lock::DataDirLock;
use crate::rpc::{self, ServerInfo};
use crate::transport::{self, Listener};

/// Where the core keeps its data and listens.
#[derive(Debug, Clone)]
pub struct ServeOptions {
    /// Data directory (created if missing; 0700 on Unix).
    pub data_dir: PathBuf,
    /// Socket path (Unix) or pipe name (Windows).
    pub address: String,
    /// A directory of bundled `.kkp` files to preinstall once
    /// (`docs/spec/10-distribution.md#bundled-core-plugins`).
    pub bundled_plugins: Option<PathBuf>,
    /// Remote access (`--listen`); off when `None`.
    pub remote: Option<RemoteOptions>,
    /// When set (and remote access is off), exit cleanly after all clients have
    /// disconnected for this grace period and no agent turns or ready queued messages
    /// remain. Used by the desktop app so the local core stops when the last window closes.
    pub exit_when_idle: Option<Duration>,
    /// `--no-self-update`: the core is updated with the app that bundles it, so
    /// `core.update.apply` refuses (`docs/spec/10-distribution.md#core-updates`).
    pub no_self_update: bool,
}

/// How `serve` ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    /// Stopped: a signal, `core.shutdown`, or the idle exit.
    Stopped,
    /// `core.update.apply` installed a new binary: start it (with the same arguments) now
    /// that this core has released its socket and data directory.
    Restart(PathBuf),
}

/// Remote access settings for one run (`docs/spec/02-protocol.md#remote-transport`).
#[derive(Debug, Clone)]
pub struct RemoteOptions {
    /// `--listen`: `host[:port]`.
    pub listen: String,
    /// `--tls-cert` and `--tls-key`; a generated certificate when `None`.
    pub certificate: Option<(PathBuf, PathBuf)>,
    /// Time limits.
    pub limits: crate::remote::Limits,
    /// `--web`: the browser client's files, served on the remote port.
    pub web: Option<PathBuf>,
}

/// What `serve` tells its caller once it accepts connections.
#[derive(Debug, Clone)]
pub struct Ready {
    /// The local socket or pipe.
    pub address: String,
    /// With remote access: the URL and the certificate fingerprint.
    pub remote: Option<(String, String)>,
}

/// Database file name inside the data directory.
pub const DATABASE: &str = "core.sqlite";

/// Runs the core. Calls `on_ready` once connections are accepted, and returns after
/// `shutdown` resolves (or a client calls `core.shutdown` or `core.update.apply`) and the
/// kernel has closed.
pub async fn serve(
    options: ServeOptions,
    on_ready: impl FnOnce(&Ready),
    shutdown: impl Future<Output = ()>,
) -> io::Result<Exit> {
    crate::stats::mark_start();
    prepare_data_dir(&options.data_dir)?;
    // A second core on this data directory fails here, before it binds or touches the
    // database. Held until `serve` returns.
    let _lock = DataDirLock::acquire(&options.data_dir)?;
    // Bind next: a second core on this address fails here.
    #[cfg(unix)]
    let listener = Listener::bind(std::path::Path::new(&options.address)).await?;
    #[cfg(windows)]
    let mut listener = Listener::bind(&options.address).await?;

    // Then the remote port and certificate, so a busy port or a bad certificate fails
    // before the core opens anything else.
    let remote = match prepare_remote(&options).await {
        Ok(r) => r,
        Err(e) => {
            listener.remove();
            return Err(e);
        }
    };
    let host = match open_core(&options.data_dir).await {
        Ok(h) => h,
        Err(e) => {
            listener.remove();
            return Err(e);
        }
    };
    let kernel = host.manager().kernel().clone();
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let mut info = ServerInfo::current();
    info.stop_clients = stop_rx;
    info.registry = Some(Arc::new(crate::registry::CoreRegistry::new(
        &options.data_dir,
        &crate::paths::process_env,
    )));
    info.updates = Some(Arc::new(crate::update::CoreUpdates::current(
        options.no_self_update,
    )));
    let remote_task = remote.map(|(tcp, tls, state)| {
        let state = Arc::new(state);
        info.remote = Some(Arc::clone(&state));
        (tcp, tls, state)
    });
    let info = Arc::new(info);
    let remote_task = remote_task.map(|(tcp, tls, state)| {
        tokio::spawn(crate::remote::run(
            tcp,
            tls,
            host.clone(),
            Arc::clone(&info),
            state,
        ))
    });
    on_ready(&Ready {
        address: options.address.clone(),
        remote: info.remote.as_ref().map(|r| {
            (
                format!("wss://{}{}", r.bound, kumikit_protocol::remote::RPC_PATH),
                r.fingerprint.clone(),
            )
        }),
    });
    // An enabled plugin that may start programs will likely start one: read the login
    // shell's PATH now, in the background, so the first start does not wait (ADR 0043).
    let starts_programs = host.manager().enabled().iter().any(|(record, _)| {
        record
            .granted
            .as_ref()
            .is_some_and(|g| !g.spawn.is_empty() || !g.pty.is_empty())
    });
    if starts_programs {
        host.manager().kernel().supervisor().prefetch_search_path();
    }
    // Schedules and deferred-message timers run only in a serving core; the first tick
    // handles runs missed while it was down.
    host.start_scheduler();
    host.manager().kernel().start_defer_timer();
    // Provider sessions get the tool gateway through this binary's `mcp` command.
    match std::env::current_exe() {
        Ok(exe) => host
            .manager()
            .kernel()
            .set_gateway(kumikit_kernel::gateway::GatewayConfig {
                command: exe.to_string_lossy().into_owned(),
                args: vec!["mcp".into(), "--socket".into(), options.address.clone()],
            }),
        Err(e) => tracing::warn!(error = %e, "cannot find this binary; agents get no tool gateway"),
    }
    // Seeding compiles components, so it runs after the core accepts connections;
    // clients learn about the new plugins through `core.pluginsChanged`.
    let seeding = options
        .bundled_plugins
        .clone()
        .map(|dir| tokio::spawn(crate::bundled::seed(host.clone(), dir)));
    let idle_watcher = options
        .exit_when_idle
        .filter(|_| options.remote.is_none())
        .map(|grace| tokio::spawn(watch_idle_exit(kernel.clone(), Arc::clone(&info), grace)));

    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(stream) => {
                    tokio::spawn(rpc::serve_connection(host.clone(), Arc::clone(&info), stream));
                }
                Err(e) => tracing::warn!(error = %e, "accept failed"),
            },
            () = &mut shutdown => break,
            () = info.shutdown.notified() => break,
        }
    }
    if let Some(task) = idle_watcher {
        task.abort();
    }
    if let Some(task) = seeding {
        task.abort();
    }
    if let Some(task) = remote_task {
        task.abort();
    }
    // Stop accepting new connections and release the socket/named-pipe listener before
    // closing the kernel, then ask every open client connection to close cleanly.
    listener.remove();
    drop(listener);
    let _ = stop_tx.send(true);
    kernel.close().await;
    wait_clients_closed(&info, Duration::from_millis(500)).await;
    Ok(info
        .updates
        .as_ref()
        .and_then(|u| u.take_restart())
        .map_or(Exit::Stopped, Exit::Restart))
}

/// Waits briefly for active RPC connection tasks to finish dropping their transport handles
/// before `serve` releases `core.lock`.
async fn wait_clients_closed(info: &ServerInfo, timeout: Duration) {
    let deadline = tokio::time::Instant::now() + timeout;
    while info.active_clients.load(Ordering::Acquire) > 0 {
        let notified = info.clients_changed.notified();
        tokio::pin!(notified);
        if info.active_clients.load(Ordering::Acquire) == 0 {
            break;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        if tokio::time::timeout(deadline - now, notified)
            .await
            .is_err()
        {
            break;
        }
    }
}

/// Waits for `duration`, returning `true` early if a client connects.
async fn wait_grace_or_client(info: &ServerInfo, duration: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + duration;
    loop {
        let notified = info.clients_changed.notified();
        tokio::pin!(notified);
        if info.active_clients.load(Ordering::Acquire) > 0 {
            return true;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return false;
        }
        if tokio::time::timeout(deadline - now, notified)
            .await
            .is_err()
        {
            return info.active_clients.load(Ordering::Acquire) > 0;
        }
    }
}

/// Shuts the core down cleanly once all clients have disconnected for `grace` and no agent
/// turns or ready queued messages remain.
async fn watch_idle_exit(kernel: Kernel, info: Arc<ServerInfo>, grace: Duration) {
    // Allow an initial startup window before expecting the first client (so an orphaned
    // core whose launcher crashed before connecting still cleans itself up).
    let initial_grace = grace.max(Duration::from_secs(15));
    let _ = wait_grace_or_client(&info, initial_grace).await;

    loop {
        while info.active_clients.load(Ordering::Acquire) > 0 {
            let notified = info.clients_changed.notified();
            tokio::pin!(notified);
            if info.active_clients.load(Ordering::Acquire) == 0 {
                break;
            }
            notified.await;
        }

        // Wait the disconnect grace window so version probes, quick reconnects, and
        // webview reloads reuse this core instead of restarting it.
        if wait_grace_or_client(&info, grace).await {
            continue;
        }

        // Keep running while any agent turn or ready queued message is active; shut down
        // as soon as work finishes if no client has reconnected.
        loop {
            if info.active_clients.load(Ordering::Acquire) > 0 {
                break;
            }
            match kernel.activity().await {
                Ok(activity) if activity.idle => {
                    if info.active_clients.load(Ordering::Acquire) == 0 {
                        tracing::info!("all clients disconnected and core is idle; shutting down");
                        info.shutdown.notify_one();
                        return;
                    }
                    break;
                }
                Ok(_) => {
                    let poll = grace.clamp(Duration::from_millis(50), Duration::from_millis(500));
                    if wait_grace_or_client(&info, poll).await {
                        break;
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "idle-exit activity check failed");
                    if wait_grace_or_client(&info, Duration::from_millis(500)).await {
                        break;
                    }
                }
            }
        }
    }
}

/// Binds the remote port and loads the certificate, if remote access is on.
async fn prepare_remote(
    options: &ServeOptions,
) -> io::Result<
    Option<(
        tokio::net::TcpListener,
        Arc<rustls::ServerConfig>,
        crate::remote::Remote,
    )>,
> {
    let Some(r) = &options.remote else {
        return Ok(None);
    };
    let tcp = crate::remote::bind(&r.listen).await?;
    let bound = tcp.local_addr()?;
    let source = match &r.certificate {
        Some((cert, key)) => crate::remote::tls::CertSource::Given {
            cert: cert.clone(),
            key: key.clone(),
        },
        None => crate::remote::tls::CertSource::Generated(options.data_dir.clone()),
    };
    let host_name = crate::paths::host_name();
    let tls = crate::remote::tls::load(&source, &host_name)?;
    let mut state = crate::remote::Remote::new(bound, tls.fingerprint, &host_name, r.limits);
    if let Some(web) = &r.web {
        if !web.join("index.html").is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "--web {}: no index.html there (build it with node scripts/bundle.mjs)",
                    web.display()
                ),
            ));
        }
        state.web = Some(web.clone());
    }
    Ok(Some((tcp, tls.config, state)))
}

/// Opens the kernel, the installed plugins and the plugin host on a data directory.
/// Registers the enabled plugins' providers; instantiates nothing (unless a plugin asks
/// for `startup` activation). The caller must hold the data directory's lock.
pub async fn open_core(data_dir: &Path) -> io::Result<PluginHost> {
    let kernel = Kernel::open(KernelConfig::new(data_dir.join(DATABASE)))
        .await
        .map_err(|e| {
            io::Error::other(format!(
                "cannot open the data in {}: {e}",
                data_dir.display()
            ))
        })?;
    let dirs = Dirs::new(data_dir);
    let runtime = Arc::new(Runtime::new(EngineConfig::default(), dirs.cache.clone()));
    let manager = Manager::open(kernel, dirs, runtime)
        .await
        .map_err(io::Error::other)?;
    Ok(PluginHost::open(manager, HostConfig::default()).await)
}

/// Creates the data directory if needed (0700 on Unix; an existing one must be private).
pub fn prepare_data_dir(dir: &std::path::Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        transport::ensure_private_dir(dir, transport::current_uid())
    }
    #[cfg(not(unix))]
    {
        let _ = transport::current_uid;
        std::fs::create_dir_all(dir)
    }
}
