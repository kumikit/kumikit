//! Desktop application updates (`docs/spec/06-client.md#shell-rust-kumikit-shell`,
//! [ADR 0031](../../../docs/decisions/0031-signed-release-manifest-and-updates.md)).
//!
//! Fetches and verifies the Ed25519-signed `release.json` manifest, stages verified
//! platform installers in `<client data>/updates/`, guards local core shutdown with
//! `core.shutdown { ifIdle }` so active agents are never interrupted, and applies updates
//! in-place on AppImage, macOS `.app`, and Windows NSIS (or hands off the verified package
//! path on `.deb`/`.rpm` system installs).

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kumikit_protocol::local::Platform;
use kumikit_protocol::{APP_VERSION, PROTOCOL_VERSION};
use kumikit_registry::release::{
    DowngradeRefused, ReleaseAsset, ReleaseChannel, ReleaseClient, ReleaseError, ReleaseManifest,
    check_downgrade, compare_versions, current_target, is_newer, normalize_version,
    sha256_file_hex,
};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::connections::CommandError;
use crate::local::{self, LocalCore};
use crate::transport;

/// How the desktop app is installed on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectedInstall {
    /// Linux AppImage at a writable path (supports atomic self-replacement and relaunch).
    AppImage(PathBuf),
    /// Linux system package (`.deb`); download and verify only.
    Deb,
    /// Linux system package (`.rpm`); download and verify only.
    Rpm,
    /// macOS `.app` bundle at a writable path (supports in-place swap from `.app.tar.gz`).
    MacApp(PathBuf),
    /// Windows NSIS installation (supports silent `-setup.exe /S` upgrade).
    WindowsNsis,
    /// Development build or read-only/unrecognized layout.
    Unsupported,
}

impl DetectedInstall {
    /// Stable wire identifier for the UI.
    pub fn kind_str(&self) -> &'static str {
        match self {
            DetectedInstall::AppImage(_) => "appimage",
            DetectedInstall::Deb => "deb",
            DetectedInstall::Rpm => "rpm",
            DetectedInstall::MacApp(_) => "macos_app",
            DetectedInstall::WindowsNsis => "windows_nsis",
            DetectedInstall::Unsupported => "unsupported",
        }
    }

    /// Key in `ReleaseManifest::desktop` for this install kind, if any.
    pub fn desktop_asset_key(&self) -> Option<&'static str> {
        match self {
            DetectedInstall::AppImage(_) => Some("linux-x86_64-appimage"),
            DetectedInstall::Deb => Some("linux-x86_64-deb"),
            DetectedInstall::Rpm => Some("linux-x86_64-rpm"),
            DetectedInstall::MacApp(_) => Some("macos-aarch64-app"),
            DetectedInstall::WindowsNsis => Some("windows-x86_64-nsis"),
            DetectedInstall::Unsupported => None,
        }
    }

    /// Whether the shell can replace the running app and relaunch automatically.
    pub fn can_auto_install(&self) -> bool {
        matches!(
            self,
            DetectedInstall::AppImage(_)
                | DetectedInstall::MacApp(_)
                | DetectedInstall::WindowsNsis
        )
    }
}

/// Detects how the desktop app was installed (`KUMIKIT_UPDATE_INSTALL_KIND` overrides in tests).
pub fn detect_install(
    env: &dyn Fn(&str) -> Option<String>,
    current_exe: Option<&Path>,
) -> DetectedInstall {
    if let Some(raw) = env("KUMIKIT_UPDATE_INSTALL_KIND") {
        let raw = raw.trim();
        if let Some(p) = raw.strip_prefix("appimage:") {
            return DetectedInstall::AppImage(PathBuf::from(p));
        }
        if let Some(p) = raw.strip_prefix("macos_app:") {
            return DetectedInstall::MacApp(PathBuf::from(p));
        }
        return match raw {
            "deb" => DetectedInstall::Deb,
            "rpm" => DetectedInstall::Rpm,
            "windows_nsis" => DetectedInstall::WindowsNsis,
            _ => DetectedInstall::Unsupported,
        };
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(appimage) = env("APPIMAGE") {
            let p = PathBuf::from(appimage);
            if p.is_file() && dir_is_writable(p.parent()) {
                return DetectedInstall::AppImage(p);
            }
        }
        if let Some(exe) = current_exe {
            let s = exe.to_string_lossy();
            if s.starts_with("/usr/") {
                if Path::new("/var/lib/dpkg/status").is_file() {
                    return DetectedInstall::Deb;
                }
                if Path::new("/var/lib/rpm").is_dir() || Path::new("/usr/bin/rpm").is_file() {
                    return DetectedInstall::Rpm;
                }
            }
        }
        DetectedInstall::Unsupported
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(exe) = current_exe {
            for ancestor in exe.ancestors() {
                if ancestor.extension().and_then(|e| e.to_str()) == Some("app")
                    && dir_is_writable(ancestor.parent())
                {
                    return DetectedInstall::MacApp(ancestor.to_path_buf());
                }
            }
        }
        DetectedInstall::Unsupported
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(exe) = current_exe {
            let s = exe.to_string_lossy().to_ascii_lowercase();
            if !s.contains("\\target\\debug\\") && !s.contains("\\target\\release\\") {
                return DetectedInstall::WindowsNsis;
            }
        }
        DetectedInstall::Unsupported
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = current_exe;
        DetectedInstall::Unsupported
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn dir_is_writable(dir: Option<&Path>) -> bool {
    let Some(dir) = dir else { return false };
    tempfile::NamedTempFile::new_in(dir).is_ok()
}

/// Static info about this app build (`app_update_info`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    /// Current stamped version (without leading `v`).
    pub current_version: String,
    /// Target triple (`x86_64-unknown-linux-gnu`, etc.).
    pub target: String,
    /// Install kind (`appimage`, `deb`, `rpm`, `macos_app`, `windows_nsis`, `unsupported`).
    pub install_kind: &'static str,
    /// Whether this installation can be updated and relaunched automatically.
    pub can_auto_install: bool,
    /// Channel this build belongs to (`stable` or `nightly`), the default to follow.
    pub channel: ReleaseChannel,
    /// Version already downloaded and verified in `<client data>/updates/`, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub staged_version: Option<String>,
}

/// Result of `app_update_check`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    /// Current version.
    pub current_version: String,
    /// Latest signed release version.
    pub latest_version: String,
    /// True when `latest_version > current_version`.
    pub update_available: bool,
    /// Channel that was checked.
    pub channel: ReleaseChannel,
    /// Release tag (for example `v0.1.0-m8`).
    pub tag: String,
    /// Release publication timestamp (RFC 3339).
    pub published_at: String,
    /// Link to release notes.
    pub notes_url: String,
    /// Optional short summary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Install kind of this app.
    pub install_kind: &'static str,
    /// Whether in-place auto-install is supported here.
    pub can_auto_install: bool,
    /// Whether the manifest contains an installer asset for this platform/kind.
    pub asset_available: bool,
    /// Size of the downloadable installer asset in bytes, if available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset_size: Option<u64>,
    /// Present when this is a nightly build and the checked stable release is older: moving
    /// back to it (`app_update_apply { allowDowngrade }`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downgrade: Option<DowngradeOffer>,
}

/// Whether the desktop app can move back to an older stable release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DowngradeOffer {
    /// True when the release can read the local core's data and has an installer here.
    pub allowed: bool,
    /// Why not, when not allowed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Result of `app_update_download`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDownloadResult {
    /// Downloaded version.
    pub version: String,
    /// Local path of the verified installer file.
    pub path: String,
    /// Whether this installation supports automatic in-place apply.
    pub can_auto_install: bool,
    /// True when verified and staged.
    pub ready_to_install: bool,
}

/// Request for `app_update_apply`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateApplyRequest {
    /// Version to apply (must have been downloaded & verified).
    pub version: String,
    /// When true, refuse with `busy` if any agent turn is running or queued on the local core.
    #[serde(default = "default_true")]
    pub if_idle: bool,
    /// Install `version` even though it is older than this app: a nightly moving back to
    /// the stable release last checked, when that release can read the local core's data.
    #[serde(default)]
    pub allow_downgrade: bool,
}

fn default_true() -> bool {
    true
}

/// Result of `app_update_apply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateApplyResult {
    /// True when the update was applied in place.
    pub applied: bool,
    /// True when the app is exiting and relaunching into the new version.
    pub relaunching: bool,
    /// Human-readable status or manual install instruction.
    pub message: String,
    /// Path to the verified package for package-managed installs (`.deb`/`.rpm`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StagedRecord {
    version: String,
    file_name: String,
    sha256: String,
    format: String,
}

/// Manages signed app update checks, downloads, and idle-gated installs for `kumikit-shell`.
#[derive(Debug, Clone)]
pub struct AppUpdater {
    updates_dir: PathBuf,
    local_core_address: String,
    local_core_data_dir: Option<PathBuf>,
    local_core_bin: Option<PathBuf>,
    current_version: String,
    target: String,
    detected: DetectedInstall,
    /// Channel followed by `download` when nothing was checked yet: the last channel given
    /// to `check`, else the build's own channel.
    channel: Arc<Mutex<ReleaseChannel>>,
    release: Option<ReleaseClient>,
    release_err: Option<String>,
    last_manifest: Arc<Mutex<Option<ReleaseManifest>>>,
    /// True in tests and `web-relay` so `apply` never spawns or kills the test process.
    skip_relaunch: bool,
}

impl AppUpdater {
    /// Creates an updater from environment overrides (`KUMIKIT_UPDATE_URL`,
    /// `KUMIKIT_UPDATE_KEY`, `KUMIKIT_UPDATE_INSTALL_KIND`). Does zero network I/O.
    pub fn from_env(
        client_dir: &Path,
        local: &LocalCore,
        env: &dyn Fn(&str) -> Option<String>,
        skip_relaunch: bool,
    ) -> Self {
        let exe = std::env::current_exe().ok();
        let detected = detect_install(env, exe.as_deref());
        let current_version = env("KUMIKIT_TEST_APP_VERSION")
            .filter(|s| !s.trim().is_empty())
            .map(|s| normalize_version(&s).to_owned())
            .unwrap_or_else(|| normalize_version(APP_VERSION).to_owned());
        let channel = ReleaseChannel::of_version(&current_version);
        let (release, release_err) = match ReleaseClient::from_env(env, channel) {
            Ok(c) => (Some(c), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let local_core_data_dir = local.effective_data_dir(Platform::current(), env);
        AppUpdater {
            updates_dir: client_dir.join("updates"),
            local_core_address: local.address.clone(),
            local_core_data_dir,
            local_core_bin: Some(local.core_bin.clone()),
            current_version,
            target: current_target().to_owned(),
            detected,
            channel: Arc::new(Mutex::new(channel)),
            release,
            release_err,
            last_manifest: Arc::new(Mutex::new(None)),
            skip_relaunch,
        }
    }

    /// Creates an updater with an explicit [`ReleaseClient`] and install kind (tests).
    pub fn with_client(
        client_dir: &Path,
        local_core_address: String,
        current_version: impl Into<String>,
        detected: DetectedInstall,
        release: ReleaseClient,
    ) -> Self {
        let current_version = normalize_version(&current_version.into()).to_owned();
        let channel = ReleaseChannel::of_version(&current_version);
        AppUpdater {
            updates_dir: client_dir.join("updates"),
            local_core_address,
            local_core_data_dir: None,
            local_core_bin: None,
            current_version,
            target: current_target().to_owned(),
            detected,
            channel: Arc::new(Mutex::new(channel)),
            release: Some(release),
            release_err: None,
            last_manifest: Arc::new(Mutex::new(None)),
            skip_relaunch: true,
        }
    }

    /// The underlying release client (reused by SSH remote sync).
    pub fn release_client(&self) -> Result<&ReleaseClient, CommandError> {
        self.release.as_ref().ok_or_else(|| {
            CommandError::new(
                "invalid",
                self.release_err
                    .clone()
                    .unwrap_or_else(|| "release client is not configured".into()),
            )
        })
    }

    /// Current stamped version of the desktop app.
    pub fn current_version(&self) -> &str {
        &self.current_version
    }

    /// Static app and staging info (`app_update_info`).
    pub fn info(&self) -> UpdateInfo {
        UpdateInfo {
            current_version: self.current_version.clone(),
            target: self.target.clone(),
            install_kind: self.detected.kind_str(),
            can_auto_install: self.detected.can_auto_install(),
            channel: ReleaseChannel::of_version(&self.current_version),
            staged_version: self.latest_staged_version(),
        }
    }

    /// The release client following the current channel.
    fn channel_client(&self) -> Result<ReleaseClient, CommandError> {
        let channel = *self.channel.lock().unwrap_or_else(|p| p.into_inner());
        Ok(self.release_client()?.clone().with_channel(channel))
    }

    /// Fetches and verifies the latest signed release manifest of `channel` (default: the
    /// last channel checked, else this build's channel) (`app_update_check`). Moving to
    /// a channel whose latest release is older than this build offers no update: there are
    /// no downgrades.
    pub async fn check(
        &self,
        channel: Option<ReleaseChannel>,
    ) -> Result<UpdateCheckResult, CommandError> {
        if let Some(channel) = channel {
            let mut current = self.channel.lock().unwrap_or_else(|p| p.into_inner());
            if *current != channel {
                *current = channel;
                // A manifest from the other channel must not be downloaded.
                *self.last_manifest.lock().unwrap_or_else(|p| p.into_inner()) = None;
            }
        }
        let client = self.channel_client()?;
        let check = client
            .check_update(&self.current_version)
            .await
            .map_err(release_err)?;
        let asset = self.pick_desktop_asset(&check.manifest);
        let downgrade = self.downgrade_offer(&check.manifest, asset.is_some()).await;
        let result = UpdateCheckResult {
            current_version: check.current_version,
            latest_version: check.latest_version,
            update_available: check.update_available,
            channel: client.channel(),
            tag: check.manifest.tag.clone(),
            published_at: check.manifest.published_at.clone(),
            notes_url: check.manifest.notes_url.clone(),
            notes: check.manifest.notes.clone(),
            install_kind: self.detected.kind_str(),
            can_auto_install: self.detected.can_auto_install() && asset.is_some(),
            asset_available: asset.is_some(),
            asset_size: asset.map(|a| a.size),
            downgrade,
        };
        *self.last_manifest.lock().unwrap_or_else(|p| p.into_inner()) = Some(check.manifest);
        Ok(result)
    }

    /// Whether this nightly can move back to `manifest`'s older stable release: `None` when
    /// that is no such move, else whether it is allowed for the local core's data.
    async fn downgrade_offer(
        &self,
        manifest: &ReleaseManifest,
        asset_available: bool,
    ) -> Option<DowngradeOffer> {
        match check_downgrade(&self.current_version, manifest, None) {
            Err(DowngradeRefused::NotNightlyToStable | DowngradeRefused::NotOlder { .. }) => {
                return None;
            }
            Err(refused) => {
                return Some(DowngradeOffer {
                    allowed: false,
                    reason: Some(refused.to_string()),
                });
            }
            Ok(()) => {}
        }
        if !asset_available {
            return Some(DowngradeOffer {
                allowed: false,
                reason: Some(format!(
                    "Kumikit {} has no installer for this kind of installation",
                    manifest.version
                )),
            });
        }
        Some(match self.check_local_data(manifest).await {
            Ok(()) => DowngradeOffer {
                allowed: true,
                reason: None,
            },
            Err(e) => DowngradeOffer {
                allowed: false,
                reason: Some(e.message),
            },
        })
    }

    /// Checks that `manifest`'s release can read the local core's data, as the running core
    /// reports it in `core.hello`.
    async fn check_local_data(&self, manifest: &ReleaseManifest) -> Result<(), CommandError> {
        let Some(data) = local_data_schema(&self.local_core_address).await else {
            return Err(CommandError::new(
                "unavailable",
                "cannot tell which data Kumikit's local core has; open Kumikit again and retry",
            ));
        };
        check_downgrade(&self.current_version, manifest, Some(data))
            .map_err(|e| CommandError::new("conflict", e.to_string()))
    }

    /// Downloads and SHA-256-verifies the latest release installer (`app_update_download`).
    pub async fn download(&self) -> Result<UpdateDownloadResult, CommandError> {
        let client = self.channel_client()?;
        let manifest = {
            let cached = self
                .last_manifest
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            match cached {
                Some(m) => m,
                None => {
                    let check = client
                        .check_update(&self.current_version)
                        .await
                        .map_err(release_err)?;
                    *self.last_manifest.lock().unwrap_or_else(|p| p.into_inner()) =
                        Some(check.manifest.clone());
                    check.manifest
                }
            }
        };
        let Some(asset) = self.pick_desktop_asset(&manifest) else {
            return Err(CommandError::new(
                "unsupported",
                format!(
                    "release {} does not provide an installer for {} ({})",
                    manifest.version,
                    self.target,
                    self.detected.kind_str()
                ),
            ));
        };
        let file_name = asset
            .url
            .rsplit(['/', '\\'])
            .next()
            .filter(|s| !s.is_empty() && !s.contains("..") && !s.contains(':'))
            .unwrap_or("kumikit-update")
            .to_owned();
        let ver_dir = self.updates_dir.join(&manifest.version);
        let dest = ver_dir.join(&file_name);
        client
            .download_verified(asset, &dest)
            .await
            .map_err(release_err)?;
        let record = StagedRecord {
            version: manifest.version.clone(),
            file_name,
            sha256: asset.sha256.clone(),
            format: asset.format.clone(),
        };
        let meta_bytes = serde_json::to_vec_pretty(&record)
            .map_err(|e| CommandError::new("internal", e.to_string()))?;
        tokio::fs::write(ver_dir.join("staged.json"), meta_bytes)
            .await
            .map_err(|e| CommandError::new("internal", e.to_string()))?;
        Ok(UpdateDownloadResult {
            version: manifest.version,
            path: dest.to_string_lossy().into_owned(),
            can_auto_install: self.detected.can_auto_install(),
            ready_to_install: true,
        })
    }

    /// Applies a previously downloaded and verified update (`app_update_apply`).
    /// When `if_idle` is true and any local agent turn or ready queued message is active,
    /// returns `code: "busy"` without stopping the core or touching the app.
    pub async fn apply(&self, req: UpdateApplyRequest) -> Result<UpdateApplyResult, CommandError> {
        self.apply_with_hook(req, || {}).await
    }

    /// Like [`Self::apply`], invoking `on_core_stopping` right after the local core accepts
    /// `core.shutdown` (so the shell can immediately close its local bridge handles before
    /// waiting for the core process to exit).
    pub async fn apply_with_hook(
        &self,
        req: UpdateApplyRequest,
        on_core_stopping: impl FnOnce() + Send,
    ) -> Result<UpdateApplyResult, CommandError> {
        let version = normalize_version(&req.version).to_owned();
        let downgrade = !is_newer(&self.current_version, &version).unwrap_or(false);
        if downgrade && !req.allow_downgrade {
            return Err(CommandError::new(
                "invalid",
                format!(
                    "{version} is not newer than this app ({}); only newer releases are installed",
                    self.current_version
                ),
            ));
        }
        if downgrade {
            let manifest = self
                .last_manifest
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
                .filter(|m| m.version == version)
                .ok_or_else(|| {
                    CommandError::new(
                        "not_found",
                        format!("check for updates again before moving back to {version}"),
                    )
                })?;
            self.check_local_data(&manifest).await?;
        }
        let ver_dir = self.updates_dir.join(&version);
        let record_bytes = tokio::fs::read(ver_dir.join("staged.json"))
            .await
            .map_err(|_| {
                CommandError::new(
                    "not_found",
                    format!("update {version} has not been downloaded yet"),
                )
            })?;
        let record: StagedRecord = serde_json::from_slice(&record_bytes)
            .map_err(|e| CommandError::new("invalid", e.to_string()))?;
        let staged_path = ver_dir.join(&record.file_name);
        let actual = sha256_file_hex(&staged_path).map_err(|e| {
            CommandError::new("internal", format!("cannot read staged update: {e}"))
        })?;
        if actual != record.sha256 {
            return Err(CommandError::new(
                "untrusted",
                "the staged update file failed SHA-256 verification; download it again",
            ));
        }

        match &self.detected {
            DetectedInstall::Deb => {
                let p = staged_path.to_string_lossy().into_owned();
                return Ok(UpdateApplyResult {
                    applied: false,
                    relaunching: false,
                    message: if downgrade {
                        format!(
                            "Verified .deb package downloaded to {p}. Install it with: sudo apt install --allow-downgrades \"{p}\""
                        )
                    } else {
                        format!(
                            "Verified .deb package downloaded to {p}. Install it with: sudo apt install \"{p}\""
                        )
                    },
                    package_path: Some(p),
                });
            }
            DetectedInstall::Rpm => {
                let p = staged_path.to_string_lossy().into_owned();
                return Ok(UpdateApplyResult {
                    applied: false,
                    relaunching: false,
                    message: if downgrade {
                        format!(
                            "Verified .rpm package downloaded to {p}. Install it with: sudo dnf downgrade \"{p}\""
                        )
                    } else {
                        format!(
                            "Verified .rpm package downloaded to {p}. Install it with: sudo dnf install \"{p}\""
                        )
                    },
                    package_path: Some(p),
                });
            }
            DetectedInstall::Unsupported => {
                return Err(CommandError::new(
                    "unsupported",
                    "in-place updates are not supported for this installation; download the release from GitHub",
                ));
            }
            DetectedInstall::AppImage(_)
            | DetectedInstall::MacApp(_)
            | DetectedInstall::WindowsNsis => {}
        }

        // Stop the local core cleanly first (refuses with `busy` if `if_idle` and agents are working).
        shutdown_local_core_full(
            &self.local_core_address,
            req.if_idle,
            self.local_core_data_dir.as_deref(),
            self.local_core_bin.as_deref(),
            on_core_stopping,
        )
        .await?;

        match &self.detected {
            DetectedInstall::AppImage(appimage_path) => {
                let target = appimage_path.clone();
                let src = staged_path.clone();
                tokio::task::spawn_blocking(move || replace_executable(&src, &target))
                    .await
                    .map_err(|e| CommandError::new("internal", e.to_string()))?
                    .map_err(|e| {
                        CommandError::new("internal", format!("cannot replace AppImage: {e}"))
                    })?;
                if !self.skip_relaunch {
                    spawn_relaunch_appimage(appimage_path);
                }
                Ok(UpdateApplyResult {
                    applied: true,
                    relaunching: !self.skip_relaunch,
                    message: format!("Updated Kumikit to {version}."),
                    package_path: None,
                })
            }
            DetectedInstall::MacApp(app_bundle) => {
                let bundle = app_bundle.clone();
                let src = staged_path.clone();
                tokio::task::spawn_blocking(move || replace_macos_app(&src, &bundle))
                    .await
                    .map_err(|e| CommandError::new("internal", e.to_string()))?
                    .map_err(|e| {
                        CommandError::new("internal", format!("cannot update macOS app: {e}"))
                    })?;
                if !self.skip_relaunch {
                    spawn_relaunch_macos(app_bundle);
                }
                Ok(UpdateApplyResult {
                    applied: true,
                    relaunching: !self.skip_relaunch,
                    message: format!("Updated Kumikit to {version}."),
                    package_path: None,
                })
            }
            DetectedInstall::WindowsNsis => {
                if !self.skip_relaunch {
                    spawn_windows_nsis(&staged_path).map_err(|e| {
                        CommandError::new("internal", format!("cannot launch installer: {e}"))
                    })?;
                }
                Ok(UpdateApplyResult {
                    applied: true,
                    relaunching: !self.skip_relaunch,
                    message: format!("Installing Kumikit {version}…"),
                    package_path: None,
                })
            }
            DetectedInstall::Deb | DetectedInstall::Rpm | DetectedInstall::Unsupported => {
                unreachable!("handled above")
            }
        }
    }

    fn pick_desktop_asset<'a>(&self, manifest: &'a ReleaseManifest) -> Option<&'a ReleaseAsset> {
        let key = self.detected.desktop_asset_key()?;
        manifest.desktop.get(key)
    }

    /// The newest downloaded update that is newer than this app, if any. Downloads that
    /// are not newer (left from before an update, or older releases) are deleted, so they
    /// are never offered or installed over a newer app.
    fn latest_staged_version(&self) -> Option<String> {
        let current = semver::Version::parse(normalize_version(&self.current_version)).ok();
        let entries = std::fs::read_dir(&self.updates_dir).ok()?;
        let mut best: Option<(semver::Version, String)> = None;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.join("staged.json").is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Ok(ver) = semver::Version::parse(normalize_version(name)) else {
                continue;
            };
            if current
                .as_ref()
                .is_some_and(|c| compare_versions(&ver, c) != Ordering::Greater)
            {
                // Best effort: a file still in use is retried at the next start.
                let _ = std::fs::remove_dir_all(&path);
                continue;
            }
            if best
                .as_ref()
                .is_none_or(|(b, _)| compare_versions(&ver, b) == Ordering::Greater)
            {
                best = Some((ver, name.to_owned()));
            }
        }
        best.map(|(_, s)| s)
    }
}

/// Parses an optional `stable` / `nightly` channel name from a client command.
pub fn parse_channel(raw: Option<&str>) -> Result<Option<ReleaseChannel>, CommandError> {
    match raw {
        None => Ok(None),
        Some(name) => ReleaseChannel::parse(name).map(Some).ok_or_else(|| {
            CommandError::new(
                "invalid",
                format!("unknown update channel `{name}` (expected `stable` or `nightly`)"),
            )
        }),
    }
}

fn release_err(e: ReleaseError) -> CommandError {
    let code = match &e {
        ReleaseError::Fetch(_) => "unavailable",
        ReleaseError::Untrusted(_) => "untrusted",
        ReleaseError::Invalid(_) => "invalid",
        ReleaseError::Unsupported(_) => "unsupported",
        ReleaseError::Io(_) => "internal",
    };
    CommandError::new(code, e.to_string())
}

/// The data schema the local core reports in `core.hello`; `None` when no core answers or
/// it does not say (a core before protocol 0.19).
pub async fn local_data_schema(address: &str) -> Option<u32> {
    let stream = transport::connect(address).await.ok()?;
    let (read, mut write) = tokio::io::split(stream);
    let mut lines = BufReader::new(read).lines();
    let hello = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "core.hello",
        "params": {
            "protocol": PROTOCOL_VERSION.to_string(),
            "client": { "name": "kumikit-desktop", "version": APP_VERSION }
        }
    });
    write
        .write_all(format!("{hello}\n").as_bytes())
        .await
        .ok()?;
    write.flush().await.ok()?;
    let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .ok()?
        .ok()??;
    let reply: serde_json::Value = serde_json::from_str(&line).ok()?;
    reply["result"]["core"]["dataSchema"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
}

/// Sends `core.shutdown { ifIdle }` to the local core if one is running, and waits until
/// it stops accepting connections.
pub async fn shutdown_local_core(address: &str, if_idle: bool) -> Result<bool, CommandError> {
    shutdown_local_core_full(address, if_idle, None, None, || {}).await
}

/// Sends `core.shutdown { ifIdle }` to the local core if one is running, invokes
/// `on_accepted` as soon as the core accepts shutdown (to drop any other client handles in
/// this process), and waits until the core has completely exited: transport closed,
/// `core.lock` released, and (on Windows) `kumikit.exe` no longer mapped by a running process.
pub async fn shutdown_local_core_full(
    address: &str,
    if_idle: bool,
    data_dir: Option<&Path>,
    core_bin: Option<&Path>,
    on_accepted: impl FnOnce(),
) -> Result<bool, CommandError> {
    let Ok(stream) = transport::connect(address).await else {
        // The socket/pipe is already gone, but a core that was already shutting down may
        // still be finishing `kernel.close()` or unmapping its executable on Windows.
        if !local::wait_until_stopped(address, data_dir, core_bin, Duration::from_secs(5)).await {
            return Err(CommandError::new(
                "busy",
                "the local core is still shutting down; try installing the update again",
            ));
        }
        return Ok(false);
    };
    let (read, mut write) = tokio::io::split(stream);
    let mut lines = BufReader::new(read).lines();

    let hello = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "core.hello",
        "params": {
            "protocol": PROTOCOL_VERSION.to_string(),
            "client": { "name": "kumikit-desktop", "version": APP_VERSION }
        }
    });
    write
        .write_all(format!("{hello}\n").as_bytes())
        .await
        .map_err(|e| CommandError::new("internal", e.to_string()))?;
    write
        .flush()
        .await
        .map_err(|e| CommandError::new("internal", e.to_string()))?;
    let _ = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
        .await
        .map_err(|_| CommandError::new("unreachable", "local core did not answer core.hello"))?
        .map_err(|e| CommandError::new("internal", e.to_string()))?;

    let shutdown = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "core.shutdown",
        "params": { "ifIdle": if_idle }
    });
    write
        .write_all(format!("{shutdown}\n").as_bytes())
        .await
        .map_err(|e| CommandError::new("internal", e.to_string()))?;
    write
        .flush()
        .await
        .map_err(|e| CommandError::new("internal", e.to_string()))?;

    while let Ok(Ok(Some(line))) =
        tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await
    {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if v["id"] != 2 {
            continue;
        }
        if let Some(err) = v.get("error") {
            let code = err["data"]["code"].as_str().unwrap_or("internal");
            let msg = err["message"]
                .as_str()
                .unwrap_or("local core refused shutdown");
            if code == "conflict" {
                return Err(CommandError::new("busy", msg));
            }
            return Err(CommandError::new("internal", msg));
        }
        break;
    }
    on_accepted();
    // Wait until the core closes this shutdown connection so we know it entered shutdown.
    let _ = tokio::time::timeout(Duration::from_secs(2), lines.next_line()).await;
    drop(write);
    drop(lines);
    if !local::wait_until_stopped(address, data_dir, core_bin, Duration::from_secs(10)).await {
        return Err(CommandError::new(
            "busy",
            "the local core did not finish shutting down in time; close Kumikit and retry the update",
        ));
    }
    Ok(true)
}

fn replace_executable(src: &Path, dst: &Path) -> std::io::Result<()> {
    let parent = dst
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut input = std::fs::File::open(src)?;
    std::io::copy(&mut input, tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o755))?;
    }
    tmp.persist(dst).map_err(|e| e.error)?;
    Ok(())
}

fn replace_macos_app(tar_gz: &Path, app_bundle: &Path) -> std::io::Result<()> {
    let parent = app_bundle
        .parent()
        .unwrap_or_else(|| Path::new("/Applications"));
    let stage = tempfile::tempdir_in(parent)?;
    let status = std::process::Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(tar_gz)
        .arg("-C")
        .arg(stage.path())
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other(
            "failed to extract macOS update archive",
        ));
    }
    let mut extracted_app = None;
    for entry in std::fs::read_dir(stage.path())? {
        let entry = entry?;
        if entry.path().extension().and_then(|e| e.to_str()) == Some("app") {
            extracted_app = Some(entry.path());
            break;
        }
    }
    let Some(new_app) = extracted_app else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "no .app bundle found in update archive",
        ));
    };
    let backup = parent.join(format!(".kumikit-prev-{}.app", std::process::id()));
    let _ = std::fs::remove_dir_all(&backup);
    if app_bundle.exists() {
        std::fs::rename(app_bundle, &backup)?;
    }
    if let Err(e) = std::fs::rename(&new_app, app_bundle) {
        let _ = std::fs::rename(&backup, app_bundle);
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(&backup);
    Ok(())
}

fn spawn_relaunch_appimage(appimage_path: &Path) {
    let path = appimage_path.to_path_buf();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        let _ = std::process::Command::new(&path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        std::process::exit(0);
    });
}

fn spawn_relaunch_macos(app_bundle: &Path) {
    let path = app_bundle.to_path_buf();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        let _ = std::process::Command::new("open")
            .arg("-n")
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        std::process::exit(0);
    });
}

/// Arguments for Tauri's NSIS installer when updating, as Tauri's own updater passes
/// them: silent, update mode, and restart the app once installed.
pub const NSIS_UPDATE_ARGS: [&str; 3] = ["/S", "/UPDATE", "/R"];

fn spawn_windows_nsis(setup_exe: &Path) -> std::io::Result<()> {
    // Verify the installer exists before returning Ok to the webview.
    std::fs::metadata(setup_exe)?;
    let path = setup_exe.to_path_buf();
    // Let the IPC reply flush to the webview first, then launch the NSIS installer detached
    // and exit immediately so `kumikit-desktop.exe` does not race NSIS's CheckIfAppIsRunning.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        let spawned = spawn_nsis_detached(&path);
        if spawned.is_ok() {
            std::process::exit(0);
        }
    });
    Ok(())
}

fn spawn_nsis_detached(setup_exe: &Path) -> std::io::Result<std::process::Child> {
    let mut cmd = std::process::Command::new(setup_exe);
    cmd.args(NSIS_UPDATE_ARGS)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        match cmd
            .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
            .spawn()
        {
            Ok(child) => Ok(child),
            Err(_) => cmd.creation_flags(CREATE_NEW_PROCESS_GROUP).spawn(),
        }
    }
    #[cfg(not(windows))]
    {
        cmd.spawn()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use kumikit_package::signature::SigningKey;
    use kumikit_registry::fetch::Fetcher;
    use kumikit_registry::release::{RELEASE_MANIFEST_FORMAT, sha256_bytes_hex, sign_manifest};

    use super::*;

    fn file_url(path: &Path) -> String {
        let s = path.to_string_lossy().replace('\\', "/");
        if s.starts_with('/') {
            format!("file://{s}")
        } else {
            format!("file:///{s}")
        }
    }

    /// A download left from an older release (here `m8.1`, staged before the app was
    /// updated to `m10.1` another way) must never be offered or installed: plain semver
    /// ordered `m8.1` after `m10.1`, so Windows offered and installed the old release.
    #[tokio::test]
    async fn older_staged_downloads_are_dropped_and_never_installed() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();
        let client = ReleaseClient::with_config(
            Fetcher::default(),
            file_url(&dir.path().join("missing.json")),
            key.public(),
        );
        let updater = AppUpdater::with_client(
            &dir.path().join("client"),
            dir.path()
                .join("no-core.sock")
                .to_string_lossy()
                .into_owned(),
            "0.1.0-m10.1",
            DetectedInstall::WindowsNsis,
            client,
        );
        let updates = dir.path().join("client/updates");
        for v in [
            "0.1.0-m8.1",
            "0.1.0-m9.3",
            "0.1.0-m10.1",
            "0.1.0-m10.2",
            "0.1.0-m11",
        ] {
            std::fs::create_dir_all(updates.join(v)).unwrap();
            std::fs::write(updates.join(v).join("staged.json"), "{}").unwrap();
        }
        assert_eq!(
            updater.info().staged_version.as_deref(),
            Some("0.1.0-m11"),
            "the newest download, with milestone numbers compared as numbers"
        );
        for gone in ["0.1.0-m8.1", "0.1.0-m9.3", "0.1.0-m10.1"] {
            assert!(
                !updates.join(gone).exists(),
                "{gone} is not newer and is deleted"
            );
        }
        assert!(updates.join("0.1.0-m10.2").exists());

        let err = updater
            .apply(UpdateApplyRequest {
                version: "0.1.0-m8.1".into(),
                if_idle: true,
                allow_downgrade: false,
            })
            .await
            .unwrap_err();
        assert_eq!(err.code, "invalid", "{}", err.message);
    }

    #[test]
    fn the_windows_installer_restarts_the_app() {
        assert_eq!(NSIS_UPDATE_ARGS, ["/S", "/UPDATE", "/R"]);
    }

    #[tokio::test]
    async fn appimage_check_download_and_atomic_apply() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();

        let fake_appimage = dir.path().join("Kumikit.AppImage");
        std::fs::write(&fake_appimage, b"old-appimage").unwrap();

        let new_payload = b"new-verified-appimage-bytes";
        let asset_path = dir.path().join("Kumikit-v0.1.0-m8-x86_64.AppImage");
        std::fs::write(&asset_path, new_payload).unwrap();

        let mut desktop = BTreeMap::new();
        desktop.insert(
            "linux-x86_64-appimage".into(),
            ReleaseAsset {
                url: file_url(&asset_path),
                sha256: sha256_bytes_hex(new_payload),
                size: new_payload.len() as u64,
                format: "appimage".into(),
            },
        );
        let manifest = ReleaseManifest {
            format: RELEASE_MANIFEST_FORMAT,
            version: "0.1.0-m8".into(),
            tag: "v0.1.0-m8".into(),
            published_at: "2026-11-25T00:00:00Z".into(),
            notes_url: "https://github.com/kumikit/kumikit/releases/tag/v0.1.0-m8".into(),
            notes: Some("M8 updates".into()),
            channel: None,
            data_schema: None,
            core: BTreeMap::new(),
            desktop,
        };
        let (json, sig) = sign_manifest(&manifest, &key).unwrap();
        let manifest_path = dir.path().join("release.json");
        std::fs::write(&manifest_path, &json).unwrap();
        std::fs::write(dir.path().join("release.json.sig"), &sig).unwrap();

        let client =
            ReleaseClient::with_config(Fetcher::default(), file_url(&manifest_path), key.public());
        let updater = AppUpdater::with_client(
            &dir.path().join("client"),
            dir.path()
                .join("no-core.sock")
                .to_string_lossy()
                .into_owned(),
            "0.1.0-m7.4",
            DetectedInstall::AppImage(fake_appimage.clone()),
            client,
        );

        let check = updater.check(None).await.unwrap();
        assert!(check.update_available);
        assert!(check.can_auto_install);
        assert_eq!(check.latest_version, "0.1.0-m8");

        let dl = updater.download().await.unwrap();
        assert!(dl.ready_to_install);
        assert_eq!(updater.info().staged_version.as_deref(), Some("0.1.0-m8"));

        let applied = updater
            .apply(UpdateApplyRequest {
                version: "0.1.0-m8".into(),
                if_idle: true,
                allow_downgrade: false,
            })
            .await
            .unwrap();
        assert!(applied.applied);
        assert_eq!(std::fs::read(&fake_appimage).unwrap(), new_payload);
    }

    /// A nightly build follows nightly by default, refuses a stable manifest there, and
    /// switching it to stable installs no older stable release unless asked to.
    #[tokio::test]
    async fn channel_switch_never_downgrades_by_itself() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();
        let manifest = ReleaseManifest {
            format: RELEASE_MANIFEST_FORMAT,
            version: "0.2.0".into(),
            tag: "v0.2.0".into(),
            published_at: "2026-12-06T00:00:00Z".into(),
            notes_url: "https://github.com/kumikit/kumikit/releases/tag/v0.2.0".into(),
            notes: None,
            channel: Some(ReleaseChannel::Stable),
            data_schema: None,
            core: BTreeMap::new(),
            desktop: BTreeMap::new(),
        };
        let (json, sig) = sign_manifest(&manifest, &key).unwrap();
        let manifest_path = dir.path().join("release.json");
        std::fs::write(&manifest_path, &json).unwrap();
        std::fs::write(dir.path().join("release.json.sig"), &sig).unwrap();
        let client =
            ReleaseClient::with_config(Fetcher::default(), file_url(&manifest_path), key.public());
        let updater = AppUpdater::with_client(
            &dir.path().join("client"),
            dir.path()
                .join("no-core.sock")
                .to_string_lossy()
                .into_owned(),
            "0.3.0-nightly.20270101",
            DetectedInstall::Unsupported,
            client,
        );
        assert_eq!(updater.info().channel, ReleaseChannel::Nightly);

        let err = updater.check(None).await.unwrap_err();
        assert!(err.message.contains("stable channel"), "{}", err.message);

        let check = updater.check(Some(ReleaseChannel::Stable)).await.unwrap();
        assert_eq!(check.channel, ReleaseChannel::Stable);
        assert_eq!(check.latest_version, "0.2.0");
        assert!(!check.update_available);
        // Moving back is offered, but this release does not say which data it reads.
        let offer = check.downgrade.unwrap();
        assert!(!offer.allowed);
        assert!(
            offer.reason.unwrap().contains("does not say which data"),
            "{:?}",
            check.channel
        );
        let err = updater
            .apply(UpdateApplyRequest {
                version: "0.2.0".into(),
                if_idle: true,
                allow_downgrade: false,
            })
            .await
            .unwrap_err();
        assert!(err.message.contains("not newer"), "{}", err.message);
        // The choice sticks for later checks.
        assert_eq!(
            updater.check(None).await.unwrap().channel,
            ReleaseChannel::Stable
        );
    }

    #[test]
    fn channel_names_are_validated() {
        assert_eq!(parse_channel(None).unwrap(), None);
        assert_eq!(
            parse_channel(Some("nightly")).unwrap(),
            Some(ReleaseChannel::Nightly)
        );
        assert_eq!(parse_channel(Some("beta")).unwrap_err().code, "invalid");
    }

    #[tokio::test]
    async fn deb_install_downloads_verified_package_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();
        let deb_bytes = b"fake-deb-package";
        let deb_path = dir.path().join("Kumikit-v0.1.0-m8-x86_64.deb");
        std::fs::write(&deb_path, deb_bytes).unwrap();

        let mut desktop = BTreeMap::new();
        desktop.insert(
            "linux-x86_64-deb".into(),
            ReleaseAsset {
                url: file_url(&deb_path),
                sha256: sha256_bytes_hex(deb_bytes),
                size: deb_bytes.len() as u64,
                format: "deb".into(),
            },
        );
        let manifest = ReleaseManifest {
            format: RELEASE_MANIFEST_FORMAT,
            version: "0.1.0-m8".into(),
            tag: "v0.1.0-m8".into(),
            published_at: "2026-11-25T00:00:00Z".into(),
            notes_url: "https://github.com/kumikit/kumikit/releases/tag/v0.1.0-m8".into(),
            notes: None,
            channel: None,
            data_schema: None,
            core: BTreeMap::new(),
            desktop,
        };
        let (json, sig) = sign_manifest(&manifest, &key).unwrap();
        let manifest_path = dir.path().join("release.json");
        std::fs::write(&manifest_path, &json).unwrap();
        std::fs::write(dir.path().join("release.json.sig"), &sig).unwrap();

        let client =
            ReleaseClient::with_config(Fetcher::default(), file_url(&manifest_path), key.public());
        let updater = AppUpdater::with_client(
            &dir.path().join("client"),
            dir.path()
                .join("no-core.sock")
                .to_string_lossy()
                .into_owned(),
            "0.1.0-m7.4",
            DetectedInstall::Deb,
            client,
        );
        let check = updater.check(None).await.unwrap();
        assert!(check.update_available);
        assert!(!check.can_auto_install);
        assert!(check.asset_available);

        updater.download().await.unwrap();
        let applied = updater
            .apply(UpdateApplyRequest {
                version: "0.1.0-m8".into(),
                if_idle: true,
                allow_downgrade: false,
            })
            .await
            .unwrap();
        assert!(!applied.applied);
        assert!(applied.package_path.is_some());
        assert!(applied.message.contains("apt install"));
    }
}
