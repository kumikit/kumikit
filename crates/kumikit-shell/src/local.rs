//! The local core: where it listens, and starting it when no core answers
//! (`docs/spec/06-client.md#shell-rust-kumikit-shell`).
//!
//! The shell starts only the core binary bundled with it, by absolute path, detached so
//! it keeps running when the window closes (ADR 0013).

use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kumikit_protocol::local::{Env, Platform, default_address};
use kumikit_protocol::{APP_VERSION, PROTOCOL_VERSION};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use crate::transport::{self, Stream};

/// The core binary's file name.
pub const CORE_BIN: &str = if cfg!(windows) {
    "kumikit.exe"
} else {
    "kumikit"
};

/// Default grace period (in milliseconds) before a desktop-started local core exits once
/// all clients disconnect and no agent turns or ready queued messages remain.
pub const LOCAL_IDLE_EXIT_MS: u64 = 2_000;

/// Where the local core is and how to start it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalCore {
    /// Socket path (Unix) or pipe name (Windows).
    pub address: String,
    /// The core binary to start.
    pub core_bin: PathBuf,
    /// `--data-dir` for a started core; `None` lets the core use its default.
    pub data_dir: Option<PathBuf>,
    /// `--bundled-plugins` for a started core.
    pub bundled_plugins: Option<PathBuf>,
    /// `--exit-when-idle-ms` for a started core; `None` leaves it running indefinitely.
    pub idle_exit_ms: Option<u64>,
}

impl LocalCore {
    /// The defaults for this machine, with the overrides in 06-client:
    /// `KUMIKIT_SOCKET`, `KUMIKIT_CORE_DATA_DIR`, `KUMIKIT_CORE_BIN` and
    /// `KUMIKIT_LOCAL_IDLE_EXIT_MS`.
    /// `exe_dir` is the directory of the shell's executable, where the core is bundled.
    pub fn from_env(env: Env<'_>, uid: u32, exe_dir: &Path, bundled: Option<PathBuf>) -> Self {
        let idle_exit_ms = match env("KUMIKIT_LOCAL_IDLE_EXIT_MS") {
            Some(raw) => {
                let t = raw.trim();
                if t.eq_ignore_ascii_case("off") || t == "0" {
                    None
                } else {
                    t.parse::<u64>().ok().or(Some(LOCAL_IDLE_EXIT_MS))
                }
            }
            None => Some(LOCAL_IDLE_EXIT_MS),
        };
        LocalCore {
            address: env("KUMIKIT_SOCKET")
                .unwrap_or_else(|| default_address(Platform::current(), env, uid)),
            core_bin: env("KUMIKIT_CORE_BIN")
                .map(PathBuf::from)
                .unwrap_or_else(|| exe_dir.join(CORE_BIN)),
            data_dir: env("KUMIKIT_CORE_DATA_DIR").map(PathBuf::from),
            bundled_plugins: bundled,
            idle_exit_ms,
        }
    }

    /// Resolves the data directory this local core uses (`data_dir`, or the platform
    /// default for `kumikit serve`).
    pub fn effective_data_dir(&self, platform: Platform, env: Env<'_>) -> Option<PathBuf> {
        self.data_dir
            .clone()
            .or_else(|| core_data_dir(platform, env))
    }
}

/// The core's default data directory (`docs/spec/01-architecture.md#data-directories`), or
/// `KUMIKIT_CORE_DATA_DIR`.
pub fn core_data_dir(platform: Platform, env: Env<'_>) -> Option<PathBuf> {
    if let Some(dir) = env("KUMIKIT_CORE_DATA_DIR") {
        return Some(PathBuf::from(dir));
    }
    match platform {
        Platform::Linux => env("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| env("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .map(|d| d.join("kumikit").join("core")),
        Platform::MacOs => env("HOME").map(|h| {
            PathBuf::from(h)
                .join("Library/Application Support")
                .join("dev.kumikit")
                .join("core")
        }),
        Platform::Windows => env("APPDATA").map(|d| PathBuf::from(d).join("kumikit").join("core")),
    }
}

/// This computer's name, the default name of a paired device.
pub fn host_name() -> String {
    #[cfg(unix)]
    {
        rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned()
    }
    #[cfg(not(unix))]
    {
        std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Kumikit desktop".into())
    }
}

/// How a connection to the local core came about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// A core was already running.
    Running,
    /// This call started the core.
    Started,
}

/// Errors finding or starting the local core.
#[derive(Debug, thiserror::Error)]
pub enum LocalError {
    /// The bundled core binary is missing.
    #[error("the core program is missing: {0}")]
    MissingBinary(PathBuf),
    /// The core could not be started or exited before it was ready.
    #[error("the core did not start: {0}")]
    Start(String),
    /// Connecting failed after the core reported it was ready.
    #[error("cannot connect to the core at {address}: {source}")]
    Connect {
        /// The address tried.
        address: String,
        /// Why.
        source: io::Error,
    },
    /// An application update is shutting down the local core; do not restart it.
    #[error("an update is being installed")]
    Updating,
}

/// Serializes local core connection/startup against application update shutdown so a
/// reconnecting webview can never restart `kumikit` while an update is stopping it.
#[derive(Debug, Default)]
pub struct LocalConnectGate {
    blocked: AtomicBool,
    lock: tokio::sync::Mutex<()>,
}

impl LocalConnectGate {
    /// Whether local core connections are currently blocked for an update.
    pub fn is_blocked(&self) -> bool {
        self.blocked.load(Ordering::Acquire)
    }

    /// Connects to or starts the local core unless an update shutdown is active.
    pub async fn connect_or_start(&self, core: &LocalCore) -> Result<(Stream, Found), LocalError> {
        if self.is_blocked() {
            return Err(LocalError::Updating);
        }
        let _guard = self.lock.lock().await;
        if self.is_blocked() {
            return Err(LocalError::Updating);
        }
        connect_or_start(core).await
    }

    /// Blocks new local core connections/starts and waits for any in-flight startup to
    /// finish. Dropping the returned guard unblocks connections unless [`LocalShutdownGuard::disarm`]
    /// was called (when the app is exiting into the installer).
    pub async fn begin_shutdown(&self) -> LocalShutdownGuard<'_> {
        self.blocked.store(true, Ordering::Release);
        let lock = self.lock.lock().await;
        LocalShutdownGuard {
            gate: self,
            _lock: lock,
            keep_blocked: false,
        }
    }
}

/// Keeps [`LocalConnectGate`] blocked during update shutdown; unblocks on drop unless disarmed.
#[derive(Debug)]
pub struct LocalShutdownGuard<'a> {
    gate: &'a LocalConnectGate,
    _lock: tokio::sync::MutexGuard<'a, ()>,
    keep_blocked: bool,
}

impl LocalShutdownGuard<'_> {
    /// Leaves the gate blocked after drop (used once the app has handed off to the updater
    /// and is about to exit).
    pub fn disarm(&mut self) {
        self.keep_blocked = true;
    }
}

impl Drop for LocalShutdownGuard<'_> {
    fn drop(&mut self) {
        if !self.keep_blocked {
            self.gate.blocked.store(false, Ordering::Release);
        }
    }
}

/// Connects to the local core, starting it first if nothing answers.
///
/// If an older local core is already running and completely idle, it is asked to shut down
/// (`core.shutdown { ifIdle: true }`) so the app starts its matching bundled core binary and
/// upgrades bundled plugins. Busy cores (with active turns or ready queued messages) are left
/// untouched.
pub async fn connect_or_start(core: &LocalCore) -> Result<(Stream, Found), LocalError> {
    if let Ok(stream) = transport::connect(&core.address).await {
        if core.core_bin.is_file() && maybe_restart_older_idle_core(stream, core).await {
            // The older idle core shut down; fall through to start the bundled binary.
        } else if let Ok(fresh) = transport::connect(&core.address).await {
            return Ok((fresh, Found::Running));
        }
    }
    let started = {
        let core = core.clone();
        tokio::task::spawn_blocking(move || start(&core))
            .await
            .map_err(|e| LocalError::Start(e.to_string()))?
    };
    match started {
        Ok(()) => {}
        // Another window may have started a core at the same moment; ours then fails on
        // the data-directory lock or the socket. Use theirs if it answers.
        // The other core holds the lock before it binds, so give it a moment to bind.
        Err(e) => {
            for _ in 0..40 {
                if let Ok(stream) = transport::connect(&core.address).await {
                    return Ok((stream, Found::Running));
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            return Err(e);
        }
    }
    transport::connect(&core.address)
        .await
        .map(|s| (s, Found::Started))
        .map_err(|source| LocalError::Connect {
            address: core.address.clone(),
            source,
        })
}

/// Returns `true` if `running` is a strictly older version than `bundled` (milestone
/// numbers compare as numbers, see `compare_versions`).
fn is_older_version(running: &str, bundled: &str) -> bool {
    let parse = |s: &str| semver::Version::parse(s.trim().trim_start_matches('v')).ok();
    match (parse(running), parse(bundled)) {
        (Some(r), Some(b)) => {
            kumikit_registry::release::compare_versions(&r, &b) == std::cmp::Ordering::Less
        }
        _ => false,
    }
}

/// Probes an already-running local core via `core.hello`. If it reports an older version than
/// this desktop build, requests `core.shutdown { ifIdle: true }` and waits for it to stop.
/// Returns `true` only when the old core accepted shutdown and stopped.
async fn maybe_restart_older_idle_core(stream: Stream, core: &LocalCore) -> bool {
    let (read, mut write) = tokio::io::split(stream);
    let mut lines = tokio::io::BufReader::new(read).lines();
    let hello = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "core.hello",
        "params": {
            "protocol": PROTOCOL_VERSION.to_string(),
            "client": { "name": "kumikit-desktop", "version": APP_VERSION }
        }
    });
    if write
        .write_all(format!("{hello}\n").as_bytes())
        .await
        .is_err()
        || write.flush().await.is_err()
    {
        return false;
    }
    let Ok(Ok(Some(line))) = tokio::time::timeout(Duration::from_secs(2), lines.next_line()).await
    else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
        return false;
    };
    let Some(running_ver) = v["result"]["core"]["version"].as_str() else {
        return false;
    };
    if !is_older_version(running_ver, APP_VERSION) {
        return false;
    }
    let shutdown = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "core.shutdown",
        "params": { "ifIdle": true }
    });
    if write
        .write_all(format!("{shutdown}\n").as_bytes())
        .await
        .is_err()
        || write.flush().await.is_err()
    {
        return false;
    }
    let mut accepted = false;
    while let Ok(Ok(Some(reply))) =
        tokio::time::timeout(Duration::from_secs(2), lines.next_line()).await
    {
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(&reply) else {
            continue;
        };
        if msg["id"] != 2 {
            continue;
        }
        accepted = msg.get("error").is_none();
        break;
    }
    if !accepted {
        return false;
    }
    // Wait for the core to close this connection, then drop our handle and wait until the
    // transport, `core.lock`, and (on Windows) executable image lock are released.
    let _ = tokio::time::timeout(Duration::from_secs(2), lines.next_line()).await;
    drop(write);
    drop(lines);
    let data_dir = core.effective_data_dir(Platform::current(), &process_env);
    wait_until_stopped(
        &core.address,
        data_dir.as_deref(),
        Some(&core.core_bin),
        Duration::from_secs(5),
    )
    .await
}

fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// Waits until the local core has completely exited: its transport no longer accepts
/// connections, its `core.lock` (when `data_dir` is known) can be exclusively locked, and
/// on Windows its executable binary (when `core_bin` is known) is no longer locked by a
/// running process.
pub async fn wait_until_stopped(
    address: &str,
    data_dir: Option<&Path>,
    core_bin: Option<&Path>,
    timeout: Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    let lock_path = data_dir.map(|d| d.join("core.lock"));
    let bin_path = core_bin.map(Path::to_path_buf);
    loop {
        // Check `core.lock` and (on Windows) executable lock passively first so polling
        // does not open dummy transport connections that would reset `--exit-when-idle-ms`
        // or open Windows named-pipe handles while the core is shutting down.
        let lp = lock_path.clone();
        let bp = bin_path.clone();
        let files_free = tokio::task::spawn_blocking(move || {
            core_lock_is_free(lp.as_deref()) && core_binary_is_unlocked(bp.as_deref())
        })
        .await
        .unwrap_or(false);
        if files_free {
            // Bounded connect probe so Windows ERROR_PIPE_BUSY loops cannot hang past deadline.
            let transport_gone = matches!(
                tokio::time::timeout(Duration::from_millis(200), transport::connect(address)).await,
                Ok(Err(_))
            );
            if transport_gone {
                return true;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Returns `true` when `core.lock` does not exist or is not locked by a running core.
fn core_lock_is_free(lock_path: Option<&Path>) -> bool {
    let Some(path) = lock_path else {
        return true;
    };
    if !path.exists() {
        return true;
    }
    match std::fs::OpenOptions::new().write(true).open(path) {
        Ok(file) => match file.try_lock() {
            Ok(()) => true,
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(std::fs::TryLockError::Error(e)) => e.raw_os_error() != Some(32),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        // Windows ERROR_SHARING_VIOLATION (32) means another process still holds the file.
        Err(e) if e.raw_os_error() == Some(32) => false,
        Err(_) => true,
    }
}

/// On Windows, returns `false` while any running process maps `core_bin` as an executable
/// image (preventing NSIS from overwriting `kumikit.exe`). On Unix, running executables can
/// always be replaced by rename/unlink.
#[cfg(windows)]
fn core_binary_is_unlocked(core_bin: Option<&Path>) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let Some(path) = core_bin else {
        return true;
    };
    if !path.is_file() {
        return true;
    }
    match std::fs::OpenOptions::new().write(true).open(path) {
        Ok(_) => true,
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => false,
        // Access denied (e.g. per-machine install in Program Files) is not a running lock.
        Err(_) => true,
    }
}

#[cfg(not(windows))]
fn core_binary_is_unlocked(_core_bin: Option<&Path>) -> bool {
    true
}

/// Starts the core detached and waits for its `ready <address>` line. Blocking.
fn start(core: &LocalCore) -> Result<(), LocalError> {
    if !core.core_bin.is_file() {
        return Err(LocalError::MissingBinary(core.core_bin.clone()));
    }
    let mut command = Command::new(&core.core_bin);
    command.arg("serve").arg("--socket").arg(&core.address);
    if let Some(dir) = &core.data_dir {
        command.arg("--data-dir").arg(dir);
    }
    if let Some(dir) = &core.bundled_plugins {
        command.arg("--bundled-plugins").arg(dir);
    }
    if let Some(ms) = core.idle_exit_ms {
        command.arg("--exit-when-idle-ms").arg(ms.to_string());
    }
    // stdout only until `ready`; logs are not kept (a closed stderr would make the core's
    // log writes fail once the shell is gone).
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = spawn_detached(&mut command).map_err(|e| LocalError::Start(e.to_string()))?;
    let Some(stdout) = child.stdout.take() else {
        return Err(LocalError::Start("no stdout".into()));
    };
    let mut line = String::new();
    let read = BufReader::new(stdout).read_line(&mut line);
    // Reap the core whenever it exits, so it never lingers as a zombie of the shell.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    match read {
        Ok(n) if n > 0 => startup_line(&line, &core.address),
        Ok(_) => Err(LocalError::Start(
            "the core exited before it was ready".into(),
        )),
        Err(e) => Err(LocalError::Start(e.to_string())),
    }
}

/// Reads the core's first stdout line: `ready <address>`, or `error <message>` when it
/// could not start (`docs/spec/02-protocol.md`, Readiness).
fn startup_line(line: &str, address: &str) -> Result<(), LocalError> {
    let line = line.trim_end();
    if line == format!("ready {address}") {
        return Ok(());
    }
    match line.strip_prefix("error ") {
        Some(message) if !message.trim().is_empty() => {
            Err(LocalError::Start(message.trim().to_owned()))
        }
        _ => Err(LocalError::Start(
            "the core exited before it was ready".into(),
        )),
    }
}

#[cfg(unix)]
fn spawn_detached(command: &mut Command) -> io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    // Its own process group: signals to the shell's group (a terminal's Ctrl+C) do not
    // reach the core.
    command.process_group(0).spawn()
}

#[cfg(windows)]
fn spawn_detached(command: &mut Command) -> io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    // Leave the shell's job object if there is one (a terminal or a test runner), so
    // closing the shell does not kill the core. A job that forbids breaking away refuses
    // the flag; start inside it then.
    let base = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
    match command
        .creation_flags(base | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
    {
        Ok(child) => Ok(child),
        Err(_) => command.creation_flags(base).spawn(),
    }
}

/// The client data directory (`docs/spec/01-architecture.md#data-directories`), or
/// `KUMIKIT_CLIENT_DATA_DIR`.
pub fn client_data_dir(platform: Platform, env: Env<'_>) -> Option<PathBuf> {
    if let Some(dir) = env("KUMIKIT_CLIENT_DATA_DIR") {
        return Some(PathBuf::from(dir));
    }
    match platform {
        Platform::Linux => env("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| env("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .map(|d| d.join("kumikit").join("client")),
        Platform::MacOs => env("HOME").map(|h| {
            PathBuf::from(h)
                .join("Library/Application Support")
                .join("dev.kumikit")
                .join("client")
        }),
        Platform::Windows => {
            env("APPDATA").map(|d| PathBuf::from(d).join("kumikit").join("client"))
        }
    }
}

/// The current user id (Unix); 0 elsewhere, where the address does not use it.
pub fn current_uid() -> u32 {
    #[cfg(unix)]
    {
        rustix::process::getuid().as_raw()
    }
    #[cfg(not(unix))]
    {
        0
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn the_first_line_says_ready_or_why_not() {
        assert!(startup_line("ready /tmp/s.sock\n", "/tmp/s.sock").is_ok());
        let err = |line: &str| match startup_line(line, "/tmp/s.sock") {
            Err(LocalError::Start(m)) => m,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            err("error kumikit serve: the data was written by a newer Kumikit\n"),
            "kumikit serve: the data was written by a newer Kumikit"
        );
        assert_eq!(
            err("ready /other.sock\n"),
            "the core exited before it was ready"
        );
        assert_eq!(err("error \n"), "the core exited before it was ready");
    }

    #[test]
    fn client_data_dirs() {
        let e = env(&[("HOME", "/home/u")]);
        assert_eq!(
            client_data_dir(Platform::Linux, &e).unwrap(),
            PathBuf::from("/home/u/.local/share/kumikit/client")
        );
        let e = env(&[("HOME", "/Users/u")]);
        assert_eq!(
            client_data_dir(Platform::MacOs, &e).unwrap(),
            PathBuf::from("/Users/u/Library/Application Support/dev.kumikit/client")
        );
        let e = env(&[("APPDATA", "C:/A")]);
        assert_eq!(
            client_data_dir(Platform::Windows, &e).unwrap(),
            PathBuf::from("C:/A/kumikit/client")
        );
        let e = env(&[("HOME", "/h"), ("KUMIKIT_CLIENT_DATA_DIR", "/x")]);
        assert_eq!(
            client_data_dir(Platform::Linux, &e).unwrap(),
            PathBuf::from("/x")
        );
    }

    #[test]
    fn overrides_win_over_defaults() {
        let e = env(&[("XDG_RUNTIME_DIR", "/run/user/7"), ("USERNAME", "u")]);
        let core = LocalCore::from_env(&e, 7, Path::new("/opt/kk"), None);
        assert_eq!(core.address, default_address(Platform::current(), &e, 7));
        assert_eq!(core.core_bin, Path::new("/opt/kk").join(CORE_BIN));
        assert_eq!(core.data_dir, None);
        let e = env(&[
            ("KUMIKIT_SOCKET", "/tmp/s.sock"),
            ("KUMIKIT_CORE_BIN", "/b/kumikit"),
            ("KUMIKIT_CORE_DATA_DIR", "/d"),
        ]);
        let core = LocalCore::from_env(&e, 7, Path::new("/opt/kk"), Some("/r".into()));
        assert_eq!(
            core,
            LocalCore {
                address: "/tmp/s.sock".into(),
                core_bin: "/b/kumikit".into(),
                data_dir: Some("/d".into()),
                bundled_plugins: Some("/r".into()),
                idle_exit_ms: Some(LOCAL_IDLE_EXIT_MS),
            }
        );
    }

    #[test]
    fn older_version_comparison() {
        assert!(is_older_version("0.1.0-m7", "0.1.0-m8"));
        assert!(is_older_version("0.1.0-m8", "0.1.0-m8.1"));
        assert!(is_older_version("0.1.0-m8.1", "0.1.0"));
        assert!(is_older_version("v0.1.0-m8", "0.1.0-m8.1"));
        assert!(!is_older_version("0.1.0-m8.1", "0.1.0-m8.1"));
        assert!(!is_older_version("0.1.0-m9", "0.1.0-m8.1"));
        // An m9 core is older than an m10 desktop app (milestones compare as numbers).
        assert!(is_older_version("0.1.0-m9.3", "0.1.0-m10.1"));
        assert!(!is_older_version("0.1.0-m10.1", "0.1.0-m9.3"));
        assert!(!is_older_version("not-a-version", "0.1.0-m8.1"));
    }

    #[test]
    fn idle_exit_env_overrides() {
        let e = env(&[("KUMIKIT_LOCAL_IDLE_EXIT_MS", "0")]);
        assert_eq!(
            LocalCore::from_env(&e, 7, Path::new("/opt/kk"), None).idle_exit_ms,
            None
        );
        let e = env(&[("KUMIKIT_LOCAL_IDLE_EXIT_MS", "off")]);
        assert_eq!(
            LocalCore::from_env(&e, 7, Path::new("/opt/kk"), None).idle_exit_ms,
            None
        );
        let e = env(&[("KUMIKIT_LOCAL_IDLE_EXIT_MS", "500")]);
        assert_eq!(
            LocalCore::from_env(&e, 7, Path::new("/opt/kk"), None).idle_exit_ms,
            Some(500)
        );
    }

    #[tokio::test]
    async fn connect_gate_blocks_during_shutdown_and_unblocks_on_drop() {
        let gate = LocalConnectGate::default();
        let dummy = LocalCore {
            address: "/tmp/nonexistent-kumikit-gate-test.sock".into(),
            core_bin: PathBuf::from("/no-such-kumikit"),
            data_dir: None,
            bundled_plugins: None,
            idle_exit_ms: None,
        };
        {
            let _guard = gate.begin_shutdown().await;
            assert!(gate.is_blocked());
            assert!(matches!(
                gate.connect_or_start(&dummy).await,
                Err(LocalError::Updating)
            ));
        }
        assert!(!gate.is_blocked());
        assert!(matches!(
            gate.connect_or_start(&dummy).await,
            Err(LocalError::MissingBinary(_))
        ));

        // Once disarmed (app is exiting into the installer), the gate stays blocked.
        {
            let mut guard = gate.begin_shutdown().await;
            guard.disarm();
        }
        assert!(gate.is_blocked());
        assert!(matches!(
            gate.connect_or_start(&dummy).await,
            Err(LocalError::Updating)
        ));
    }

    #[tokio::test]
    async fn wait_until_stopped_waits_for_core_lock_release() {
        let dir = tempfile::tempdir().unwrap();
        let lock_path = dir.path().join("core.lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .unwrap();
        file.try_lock().unwrap();

        let missing_addr = dir
            .path()
            .join("missing.sock")
            .to_string_lossy()
            .into_owned();
        // While locked, a short timeout returns false.
        assert!(
            !wait_until_stopped(
                &missing_addr,
                Some(dir.path()),
                None,
                Duration::from_millis(120)
            )
            .await
        );

        // Release the lock asynchronously; wait_until_stopped returns true once free.
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            drop(file);
        });
        assert!(
            wait_until_stopped(
                &missing_addr,
                Some(dir.path()),
                None,
                Duration::from_secs(2)
            )
            .await
        );
    }
}
