//! The local core: where it is installed, where it listens, and reaching it
//! (`docs/spec/06-client.md#the-local-core`).
//!
//! The desktop bundles a core only to seed it (ADR 0053): when the user has no `kumikit`
//! installed where the desktop looks, or one older than the bundled core, it installs its
//! bundled core and core plugins there first. After that the installed core updates
//! itself, and the desktop starts that one.
//! The shell reaches it the way it reaches an SSH core: it runs `kumikit bridge --start`
//! by absolute path (ADR 0013) and talks over the bridge's stdio. The bridge starts the
//! core when none answers; the core keeps running when the window closes.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use kumikit_protocol::local::{Env, Platform, default_address};

use crate::ssh::{self, SshStream};

/// The core binary's file name.
pub const CORE_BIN: &str = if cfg!(windows) {
    "kumikit.exe"
} else {
    "kumikit"
};

/// Default grace period (in milliseconds) before a desktop-started local core exits once
/// all clients disconnect and no agent turns or ready queued messages remain.
pub const LOCAL_IDLE_EXIT_MS: u64 = 2_000;

/// The core the desktop bundles, to install when none is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seed {
    /// The bundled `kumikit` binary.
    pub core_bin: PathBuf,
    /// The bundled `core-plugins/` directory, if any.
    pub core_plugins: Option<PathBuf>,
}

/// Where the local core is and how to start it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalCore {
    /// Socket path (Unix) or pipe name (Windows).
    pub address: String,
    /// The core binary to start: the user's installed core, or `KUMIKIT_CORE_BIN`.
    pub core_bin: PathBuf,
    /// The bundled core to install at `core_bin` when nothing is there yet.
    pub seed: Option<Seed>,
    /// `--data-dir` for a started core; `None` lets the core use its default.
    pub data_dir: Option<PathBuf>,
    /// `--bundled-plugins` for a started core. Only with `KUMIKIT_CORE_BIN`: an installed
    /// core keeps the plugins installed with it.
    pub bundled_plugins: Option<PathBuf>,
    /// `--exit-when-idle-ms` for a started core; `None` leaves it running indefinitely.
    pub idle_exit_ms: Option<u64>,
}

impl LocalCore {
    /// The defaults for this machine, with the overrides in 06-client:
    /// `KUMIKIT_SOCKET`, `KUMIKIT_CORE_DATA_DIR`, `KUMIKIT_CORE_BIN`,
    /// `KUMIKIT_CORE_INSTALL_DIR` and `KUMIKIT_LOCAL_IDLE_EXIT_MS`. `exe_dir` is the
    /// directory of the shell's executable, where the seed core is bundled, and `bundled`
    /// the bundled `core-plugins/`.
    ///
    /// With `KUMIKIT_CORE_BIN` that binary runs as is (with `bundled` passed to it) and
    /// nothing is installed. Otherwise the core is the user's installed one
    /// ([`core_install_dir`]), seeded from the bundle when missing.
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
        let bundled_bin = exe_dir.join(CORE_BIN);
        let (core_bin, seed, bundled_plugins) = match (
            env("KUMIKIT_CORE_BIN"),
            core_install_dir(Platform::current(), env),
        ) {
            (Some(bin), _) => (PathBuf::from(bin), None, bundled),
            (None, Some(dir)) => (
                dir.join(CORE_BIN),
                Some(Seed {
                    core_bin: bundled_bin,
                    core_plugins: bundled,
                }),
                None,
            ),
            // Nowhere to install (no home directory): run the bundled core.
            (None, None) => (bundled_bin, None, bundled),
        };
        LocalCore {
            address: env("KUMIKIT_SOCKET")
                .unwrap_or_else(|| default_address(Platform::current(), env, uid)),
            core_bin,
            seed,
            data_dir: env("KUMIKIT_CORE_DATA_DIR").map(PathBuf::from),
            bundled_plugins,
            idle_exit_ms,
        }
    }

    /// Installs the seed core at `core_bin` when nothing is there yet, or when the
    /// installed core is older than the seed (a desktop update that needs a newer
    /// protocol than the core the user has). A core as new as the seed or newer is never
    /// replaced: it updates itself. Returns whether it installed the seed.
    pub async fn ensure_installed(&self) -> Result<bool, LocalError> {
        let seed = self.seed.clone().filter(|s| s.core_bin.is_file());
        if self.core_bin.is_file() {
            let Some(seed) = &seed else {
                return Ok(false);
            };
            let (installed, bundled) =
                tokio::join!(core_version(&self.core_bin), core_version(&seed.core_bin));
            let older = match (installed, bundled) {
                (Some(installed), Some(bundled)) => {
                    kumikit_registry::release::is_newer(&installed, &bundled).unwrap_or(false)
                }
                // A core that cannot say its version is left alone.
                _ => false,
            };
            if !older {
                return Ok(false);
            }
        }
        let Some(seed) = seed else {
            return Err(LocalError::MissingBinary(self.core_bin.clone()));
        };
        let target = self.core_bin.clone();
        tokio::task::spawn_blocking(move || install_seed(&seed, &target))
            .await
            .map_err(|e| LocalError::Seed(e.to_string()))?
            .map_err(|e| LocalError::Seed(format!("{}: {e}", self.core_bin.display())))?;
        Ok(true)
    }
}

/// Where the desktop installs the user's core (`docs/spec/06-client.md#the-local-core`):
/// `KUMIKIT_CORE_INSTALL_DIR`, else `~/.local/bin` (Linux, macOS) or
/// `%LOCALAPPDATA%\Programs\kumikit` (Windows). `kumikit remote install` uses the same
/// `~/.local/bin` on SSH hosts.
pub fn core_install_dir(platform: Platform, env: Env<'_>) -> Option<PathBuf> {
    if let Some(dir) = env("KUMIKIT_CORE_INSTALL_DIR") {
        return Some(PathBuf::from(dir));
    }
    match platform {
        Platform::Linux | Platform::MacOs => {
            env("HOME").map(|h| PathBuf::from(h).join(".local").join("bin"))
        }
        Platform::Windows => {
            env("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs").join("kumikit"))
        }
    }
}

/// Where an installed core's bundled plugins live: `<prefix>/share/kumikit/core-plugins`
/// for a core in a `bin/` directory, else `core-plugins/` next to it. A core finds them
/// there by itself (`kumikit serve`), and `kumikit update` replaces them there.
pub fn core_plugins_dir(install_dir: &Path) -> PathBuf {
    match install_dir.parent() {
        Some(prefix) if install_dir.file_name().is_some_and(|n| n == "bin") => {
            prefix.join("share").join("kumikit").join("core-plugins")
        }
        _ => install_dir.join("core-plugins"),
    }
}

/// The version a core binary reports (`kumikit --version` prints `kumikit <version>`), or
/// `None` when it does not run or say.
pub async fn core_version(core_bin: &Path) -> Option<String> {
    let mut cmd = tokio::process::Command::new(core_bin);
    cmd.arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = tokio::time::timeout(std::time::Duration::from_secs(10), cmd.output())
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let version = text.trim().strip_prefix("kumikit ")?.trim();
    semver::Version::parse(version).ok()?;
    Some(version.to_owned())
}

/// Installs `seed` at `core_bin`: first its plugins (replacing the `.kkp` files there),
/// then the binary, so a binary in place means a complete install. Each file is written
/// to a temporary file and renamed, so a second window seeding at the same time is safe.
/// Files are copied by content, so no quarantine attribute comes along on macOS.
pub fn install_seed(seed: &Seed, core_bin: &Path) -> io::Result<()> {
    let dir = core_bin
        .parent()
        .ok_or_else(|| io::Error::other("the core has no directory"))?;
    std::fs::create_dir_all(dir)?;
    if let Some(src) = seed.core_plugins.as_deref().filter(|d| d.is_dir()) {
        let dest = core_plugins_dir(dir);
        std::fs::create_dir_all(&dest)?;
        for entry in std::fs::read_dir(&dest)?.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().is_some_and(|e| e == "kkp") {
                std::fs::remove_file(&path)?;
            }
        }
        for entry in std::fs::read_dir(src)?.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().is_some_and(|e| e == "kkp") {
                copy_atomic(&path, &dest.join(entry.file_name()), false)?;
            }
        }
    }
    copy_atomic(&seed.core_bin, core_bin, true)
}

fn copy_atomic(src: &Path, dest: &Path, executable: bool) -> io::Result<()> {
    let dir = dest
        .parent()
        .ok_or_else(|| io::Error::other("no directory"))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    io::copy(&mut std::fs::File::open(src)?, tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o755))?;
    }
    // Windows cannot replace a running executable, but it can rename it aside (as
    // `kumikit update` does); the old core keeps running from there until it restarts.
    #[cfg(windows)]
    if executable && dest.exists() {
        let aside = dest.with_extension("old.exe");
        let _ = std::fs::remove_file(&aside);
        std::fs::rename(dest, &aside)?;
    }
    #[cfg(not(any(unix, windows)))]
    let _ = executable;
    tmp.persist(dest).map_err(|e| e.error)?;
    Ok(())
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
    /// No core is installed and none is bundled to seed it.
    #[error("the core program is missing: {0}")]
    MissingBinary(PathBuf),
    /// The bundled core could not be installed.
    #[error("cannot install the bundled core: {0}")]
    Seed(String),
    /// `kumikit bridge` could not be started.
    #[error("the core did not start: {0}")]
    Start(String),
}

/// Serializes reaching the local core within this app, so two windows starting at once
/// seed the core only once.
#[derive(Debug, Default)]
pub struct LocalConnectGate {
    lock: tokio::sync::Mutex<()>,
}

impl LocalConnectGate {
    /// Installs the seed core if needed, then connects to or starts the local core.
    pub async fn connect_or_start(&self, core: &LocalCore) -> Result<SshStream, LocalError> {
        let _guard = self.lock.lock().await;
        connect_or_start(core).await
    }

    /// Installs the seed core if needed (before running `kumikit remote …`).
    pub async fn ensure_installed(&self, core: &LocalCore) -> Result<bool, LocalError> {
        let _guard = self.lock.lock().await;
        core.ensure_installed().await
    }
}

impl LocalCore {
    /// The arguments of `kumikit bridge --start` for this core, exactly. The core may
    /// update itself (`core.update.apply`): the desktop does not update it.
    pub fn bridge_args(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![
            "bridge".into(),
            "--start".into(),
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
/// first if nothing answers, after installing the seed core if none is installed. The
/// connection is the bridge's stdio; why it closed (for example a core that refused to
/// start) is the bridge's stderr.
///
/// Whether the core speaks this client's protocol is decided by `core.hello` alone: a
/// core on another protocol shows as `mismatch` in the UI, and no app versions are
/// compared (ADR 0053).
pub async fn connect_or_start(core: &LocalCore) -> Result<SshStream, LocalError> {
    core.ensure_installed().await?;
    ssh::spawn_args(&core.core_bin, core.bridge_args())
        .map_err(|e| LocalError::Start(e.to_string()))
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
            seed: None,
            data_dir: Some("/d".into()),
            bundled_plugins: Some("/r".into()),
            idle_exit_ms: Some(2_000),
        };
        assert_eq!(
            core.bridge_args(),
            [
                "bridge",
                "--start",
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
            ["bridge", "--start", "--socket", "/tmp/s.sock"].map(OsString::from)
        );
    }

    #[test]
    fn the_installed_core_runs_and_the_bundled_one_seeds_it() {
        let e = env(&[
            ("XDG_RUNTIME_DIR", "/run/user/7"),
            ("USERNAME", "u"),
            ("HOME", "/home/u"),
            ("LOCALAPPDATA", "C:\\Users\\u\\AppData\\Local"),
        ]);
        let core = LocalCore::from_env(&e, 7, Path::new("/opt/kk"), Some("/opt/kk/cp".into()));
        assert_eq!(core.address, default_address(Platform::current(), &e, 7));
        let dir = core_install_dir(Platform::current(), &e).unwrap();
        assert_eq!(core.core_bin, dir.join(CORE_BIN));
        assert_eq!(
            core.seed,
            Some(Seed {
                core_bin: Path::new("/opt/kk").join(CORE_BIN),
                core_plugins: Some("/opt/kk/cp".into()),
            })
        );
        // The installed core keeps its own plugins; the bundled ones only seed it.
        assert_eq!(core.bundled_plugins, None);
        assert_eq!(core.data_dir, None);
    }

    #[test]
    fn the_install_directory_per_platform() {
        let e = env(&[("HOME", "/home/u"), ("LOCALAPPDATA", "/lad")]);
        assert_eq!(
            core_install_dir(Platform::Linux, &e),
            Some(PathBuf::from("/home/u/.local/bin"))
        );
        assert_eq!(
            core_install_dir(Platform::MacOs, &e),
            Some(PathBuf::from("/home/u/.local/bin"))
        );
        assert_eq!(
            core_install_dir(Platform::Windows, &e),
            Some(Path::new("/lad").join("Programs").join("kumikit"))
        );
        let e = env(&[("HOME", "/home/u"), ("KUMIKIT_CORE_INSTALL_DIR", "/x/y")]);
        assert_eq!(
            core_install_dir(Platform::Linux, &e),
            Some(PathBuf::from("/x/y"))
        );
        assert_eq!(core_install_dir(Platform::Linux, &env(&[])), None);
        // Plugins go where the core looks for them.
        assert_eq!(
            core_plugins_dir(Path::new("/home/u/.local/bin")),
            Path::new("/home/u/.local/share/kumikit/core-plugins")
        );
        assert_eq!(
            core_plugins_dir(Path::new("/lad/Programs/kumikit")),
            Path::new("/lad/Programs/kumikit/core-plugins")
        );
    }

    #[test]
    fn overrides_win_over_defaults() {
        let e = env(&[
            ("HOME", "/home/u"),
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
                seed: None,
                data_dir: Some("/d".into()),
                bundled_plugins: Some("/r".into()),
                idle_exit_ms: Some(LOCAL_IDLE_EXIT_MS),
            }
        );
        // Nowhere to install: the bundled core runs as is.
        let core = LocalCore::from_env(&env(&[]), 7, Path::new("/opt/kk"), None);
        assert_eq!(core.core_bin, Path::new("/opt/kk").join(CORE_BIN));
        assert_eq!(core.seed, None);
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

    /// A fake `kumikit` that reports `version` (Unix: a shell script).
    #[cfg(unix)]
    fn fake_core(path: &Path, version: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, format!("#!/bin/sh\necho 'kumikit {version}'\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// First run: the bundled core and its plugins are installed. Later runs leave an
    /// installed core alone unless it is older than the seed; a newer one (it updated
    /// itself) is never replaced.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_seed_installs_once_and_only_replaces_an_older_core() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("bundle");
        std::fs::create_dir_all(bundle.join("core-plugins")).unwrap();
        fake_core(&bundle.join(CORE_BIN), "0.2.0");
        std::fs::write(bundle.join("core-plugins/a-0.1.0.kkp"), b"a").unwrap();
        std::fs::write(bundle.join("core-plugins/notes.txt"), b"skip").unwrap();
        let bin = dir.path().join("home/.local/bin");
        let core = LocalCore {
            address: "/tmp/unused.sock".into(),
            core_bin: bin.join(CORE_BIN),
            seed: Some(Seed {
                core_bin: bundle.join(CORE_BIN),
                core_plugins: Some(bundle.join("core-plugins")),
            }),
            data_dir: None,
            bundled_plugins: None,
            idle_exit_ms: None,
        };
        let gate = LocalConnectGate::default();
        assert!(gate.ensure_installed(&core).await.unwrap());
        assert_eq!(core_version(&core.core_bin).await.as_deref(), Some("0.2.0"));
        let plugins = dir.path().join("home/.local/share/kumikit/core-plugins");
        assert_eq!(std::fs::read(plugins.join("a-0.1.0.kkp")).unwrap(), b"a");
        assert!(!plugins.join("notes.txt").exists());
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&core.core_bin)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        // Same version: nothing to do.
        assert!(!gate.ensure_installed(&core).await.unwrap());

        // The core updated itself past the seed: left alone.
        fake_core(&core.core_bin, "0.2.3");
        assert!(!gate.ensure_installed(&core).await.unwrap());
        assert_eq!(core_version(&core.core_bin).await.as_deref(), Some("0.2.3"));

        // A newer desktop bundles a newer core than the installed one: it catches up.
        fake_core(&bundle.join(CORE_BIN), "0.3.0-nightly.20270101");
        assert!(gate.ensure_installed(&core).await.unwrap());
        assert_eq!(
            core_version(&core.core_bin).await.as_deref(),
            Some("0.3.0-nightly.20270101")
        );

        // A core that cannot say its version is left alone.
        std::fs::write(&core.core_bin, b"#!/bin/sh\nexit 1\n").unwrap();
        assert!(!gate.ensure_installed(&core).await.unwrap());
    }

    #[tokio::test]
    async fn nothing_installed_and_nothing_bundled_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let core = LocalCore {
            address: "/tmp/unused.sock".into(),
            core_bin: dir.path().join("bin").join(CORE_BIN),
            seed: Some(Seed {
                core_bin: dir.path().join("no-bundle").join(CORE_BIN),
                core_plugins: None,
            }),
            data_dir: None,
            bundled_plugins: None,
            idle_exit_ms: None,
        };
        assert!(matches!(
            LocalConnectGate::default().connect_or_start(&core).await,
            Err(LocalError::MissingBinary(p)) if p == core.core_bin
        ));
        assert!(!core.core_bin.exists());
    }
}
