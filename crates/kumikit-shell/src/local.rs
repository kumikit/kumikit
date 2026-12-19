//! The local core: where it listens, and reaching it (`docs/spec/06-client.md#shell-rust-kumikit-shell`).
//!
//! The shell reaches the local core the way it reaches an SSH core: it runs `kumikit
//! bridge --start` and talks over the bridge's stdio. The bridge starts the core when none
//! answers (ADR 0053). The shell runs only the core binary bundled with it, by absolute
//! path (ADR 0013); the core it starts keeps running when the window closes.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kumikit_protocol::local::{Env, Platform, default_address};

use crate::ssh::{self, SshStream};
use crate::transport;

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

/// Errors reaching the local core.
#[derive(Debug, thiserror::Error)]
pub enum LocalError {
    /// The bundled core binary is missing.
    #[error("the core program is missing: {0}")]
    MissingBinary(PathBuf),
    /// `kumikit bridge` could not be started.
    #[error("the core did not start: {0}")]
    Start(String),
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
    pub async fn connect_or_start(&self, core: &LocalCore) -> Result<SshStream, LocalError> {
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

impl LocalCore {
    /// The arguments of `kumikit bridge --start` for this core, exactly. The core is
    /// started with `--no-self-update`: it is bundled with the app and updated with it,
    /// until the app only seeds a core (#131).
    pub fn bridge_args(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![
            "bridge".into(),
            "--start".into(),
            "--no-self-update".into(),
            "--socket".into(),
            self.address.clone().into(),
        ];
        if let Some(dir) = &self.data_dir {
            args.extend(["--data-dir".into(), dir.clone().into_os_string()]);
        }
        if let Some(dir) = &self.bundled_plugins {
            args.extend(["--bundled-plugins".into(), dir.clone().into_os_string()]);
        }
        if let Some(ms) = self.idle_exit_ms {
            args.extend(["--exit-when-idle-ms".into(), ms.to_string().into()]);
        }
        args
    }
}

/// Connects to the local core through `kumikit bridge --start`, which starts the core
/// first if nothing answers. The connection is the bridge's stdio; why it closed (for
/// example a core that refused to start) is the bridge's stderr.
///
/// Whether the core speaks this client's protocol is decided by `core.hello` alone: a
/// core on another protocol shows as `mismatch` in the UI, and no app versions are
/// compared (ADR 0053).
pub async fn connect_or_start(core: &LocalCore) -> Result<SshStream, LocalError> {
    if !core.core_bin.is_file() {
        return Err(LocalError::MissingBinary(core.core_bin.clone()));
    }
    ssh::spawn_args(&core.core_bin, core.bridge_args())
        .map_err(|e| LocalError::Start(e.to_string()))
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

pub use kumikit_protocol::local::client_data_dir;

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
    fn the_bridge_arguments_are_exact() {
        let core = LocalCore {
            address: "/tmp/s.sock".into(),
            core_bin: "/b/kumikit".into(),
            data_dir: Some("/d".into()),
            bundled_plugins: Some("/r".into()),
            idle_exit_ms: Some(2_000),
        };
        assert_eq!(
            core.bridge_args(),
            [
                "bridge",
                "--start",
                "--no-self-update",
                "--socket",
                "/tmp/s.sock",
                "--data-dir",
                "/d",
                "--bundled-plugins",
                "/r",
                "--exit-when-idle-ms",
                "2000"
            ]
            .map(OsString::from)
        );
        let bare = LocalCore {
            data_dir: None,
            bundled_plugins: None,
            idle_exit_ms: None,
            ..core
        };
        assert_eq!(
            bare.bridge_args(),
            [
                "bridge",
                "--start",
                "--no-self-update",
                "--socket",
                "/tmp/s.sock"
            ]
            .map(OsString::from)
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
