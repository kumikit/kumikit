//! Desktop application updates (`docs/spec/06-client.md#shell-rust-kumikit-shell`,
//! [ADR 0031](../../../docs/decisions/0031-signed-release-manifest-and-updates.md),
//! [ADR 0053](../../../docs/decisions/0053-core-and-client-release-independently.md)).
//!
//! Fetches and verifies the Ed25519-signed `release.json` manifest and reads only its
//! desktop entry: the core updates itself (`core.update.*`). Stages verified platform
//! installers in `<client data>/updates/` and applies them in place on AppImage, macOS
//! `.app` and Windows NSIS (or hands off the verified package path on `.deb`/`.rpm` system
//! installs). The local core runs from its own install, so it keeps running meanwhile.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kumikit_registry::release::{
    Product, Release, ReleaseAsset, ReleaseChannel, ReleaseClient, ReleaseError, UpdateCheck,
    compare_versions, current_target, is_newer, normalize_version, sha256_file_hex,
};
use serde::{Deserialize, Serialize};

use crate::connections::CommandError;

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

    /// Key in the desktop release's `assets` for this install kind, if any.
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
    /// True when the release has an installer for this kind of installation.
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
    /// Install `version` even though it is older than this app: a nightly moving back to
    /// the stable release last checked.
    #[serde(default)]
    pub allow_downgrade: bool,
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
    current_version: String,
    target: String,
    detected: DetectedInstall,
    /// Channel followed by `download` when nothing was checked yet: the last channel given
    /// to `check`, else the build's own channel.
    channel: Arc<Mutex<ReleaseChannel>>,
    release: Option<ReleaseClient>,
    release_err: Option<String>,
    /// The desktop release last checked, on `channel`.
    last_release: Arc<Mutex<Option<Release>>>,
    /// True in tests and `web-relay` so `apply` never spawns or kills the test process.
    skip_relaunch: bool,
}

impl AppUpdater {
    /// Creates an updater from environment overrides (`KUMIKIT_UPDATE_URL`,
    /// `KUMIKIT_UPDATE_KEY`, `KUMIKIT_UPDATE_INSTALL_KIND`). Does zero network I/O.
    pub fn from_env(
        client_dir: &Path,
        env: &dyn Fn(&str) -> Option<String>,
        skip_relaunch: bool,
    ) -> Self {
        let exe = std::env::current_exe().ok();
        let detected = detect_install(env, exe.as_deref());
        let current_version = env("KUMIKIT_TEST_APP_VERSION")
            .filter(|s| !s.trim().is_empty())
            .map(|s| normalize_version(&s).to_owned())
            .unwrap_or_else(|| normalize_version(crate::VERSION).to_owned());
        let channel = ReleaseChannel::of_version(&current_version);
        let (release, release_err) = match ReleaseClient::from_env(env, channel) {
            Ok(c) => (Some(c), None),
            Err(e) => (None, Some(e.to_string())),
        };
        AppUpdater {
            updates_dir: client_dir.join("updates"),
            current_version,
            target: current_target().to_owned(),
            detected,
            channel: Arc::new(Mutex::new(channel)),
            release,
            release_err,
            last_release: Arc::new(Mutex::new(None)),
            skip_relaunch,
        }
    }

    /// Creates an updater with an explicit [`ReleaseClient`] and install kind (tests).
    pub fn with_client(
        client_dir: &Path,
        current_version: impl Into<String>,
        detected: DetectedInstall,
        release: ReleaseClient,
    ) -> Self {
        let current_version = normalize_version(&current_version.into()).to_owned();
        let channel = ReleaseChannel::of_version(&current_version);
        AppUpdater {
            updates_dir: client_dir.join("updates"),
            current_version,
            target: current_target().to_owned(),
            detected,
            channel: Arc::new(Mutex::new(channel)),
            release: Some(release),
            release_err: None,
            last_release: Arc::new(Mutex::new(None)),
            skip_relaunch: true,
        }
    }

    /// The underlying release client.
    fn release_client(&self) -> Result<&ReleaseClient, CommandError> {
        self.release.as_ref().ok_or_else(|| {
            CommandError::new(
                "invalid",
                self.release_err
                    .clone()
                    .unwrap_or_else(|| "release client is not configured".into()),
            )
        })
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
    /// last channel checked, else this build's channel) and reads its desktop release
    /// (`app_update_check`). The core's release is ignored: the core updates itself.
    /// Moving to a channel whose latest desktop is older than this build offers no update:
    /// there are no downgrades unless asked for.
    pub async fn check(
        &self,
        channel: Option<ReleaseChannel>,
    ) -> Result<UpdateCheckResult, CommandError> {
        if let Some(channel) = channel {
            let mut current = self.channel.lock().unwrap_or_else(|p| p.into_inner());
            if *current != channel {
                *current = channel;
                // A release from the other channel must not be downloaded.
                *self.last_release.lock().unwrap_or_else(|p| p.into_inner()) = None;
            }
        }
        let client = self.channel_client()?;
        let check = client
            .check_update(Product::Desktop, &self.current_version)
            .await
            .map_err(release_err)?;
        let asset = self.pick_desktop_asset(&check.release);
        let downgrade = self.downgrade_offer(&check, asset.is_some());
        let result = UpdateCheckResult {
            current_version: check.current_version.clone(),
            latest_version: check.latest_version.clone(),
            update_available: check.update_available,
            channel: client.channel(),
            tag: check.release.tag.clone(),
            published_at: check.release.published_at.clone(),
            notes_url: check.release.notes_url.clone(),
            notes: check.release.notes.clone(),
            install_kind: self.detected.kind_str(),
            can_auto_install: self.detected.can_auto_install() && asset.is_some(),
            asset_available: asset.is_some(),
            asset_size: asset.map(|a| a.size),
            downgrade,
        };
        *self.last_release.lock().unwrap_or_else(|p| p.into_inner()) = Some(check.release);
        Ok(result)
    }

    /// Whether this nightly can move back to the checked older stable release: `None` when
    /// that is no such move. The desktop holds no core data, so only an installer is
    /// needed; the core moves back on its own, when its data allows (ADR 0046).
    fn downgrade_offer(
        &self,
        check: &UpdateCheck,
        asset_available: bool,
    ) -> Option<DowngradeOffer> {
        let older = is_newer(&check.latest_version, &self.current_version).unwrap_or(false);
        if ReleaseChannel::of_version(&self.current_version) != ReleaseChannel::Nightly
            || check.channel != ReleaseChannel::Stable
            || !older
        {
            return None;
        }
        Some(if asset_available {
            DowngradeOffer {
                allowed: true,
                reason: None,
            }
        } else {
            DowngradeOffer {
                allowed: false,
                reason: Some(format!(
                    "Kumikit {} has no installer for this kind of installation",
                    check.latest_version
                )),
            }
        })
    }

    /// Downloads and SHA-256-verifies the latest release installer (`app_update_download`).
    pub async fn download(&self) -> Result<UpdateDownloadResult, CommandError> {
        let client = self.channel_client()?;
        let release = {
            let cached = self
                .last_release
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            match cached {
                Some(r) => r,
                None => {
                    let check = client
                        .check_update(Product::Desktop, &self.current_version)
                        .await
                        .map_err(release_err)?;
                    *self.last_release.lock().unwrap_or_else(|p| p.into_inner()) =
                        Some(check.release.clone());
                    check.release
                }
            }
        };
        let Some(asset) = self.pick_desktop_asset(&release) else {
            return Err(CommandError::new(
                "unsupported",
                format!(
                    "release {} does not provide an installer for {} ({})",
                    release.version,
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
        let ver_dir = self.updates_dir.join(&release.version);
        let dest = ver_dir.join(&file_name);
        client
            .download_verified(asset, &dest)
            .await
            .map_err(release_err)?;
        let record = StagedRecord {
            version: release.version.clone(),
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
            version: release.version,
            path: dest.to_string_lossy().into_owned(),
            can_auto_install: self.detected.can_auto_install(),
            ready_to_install: true,
        })
    }

    /// Applies a previously downloaded and verified update (`app_update_apply`). The local
    /// core is not stopped: it runs from its own install and keeps its agents working.
    pub async fn apply(&self, req: UpdateApplyRequest) -> Result<UpdateApplyResult, CommandError> {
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
            let checked = self
                .last_release
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
                .is_some_and(|r| r.version == version);
            let offered = ReleaseChannel::of_version(&self.current_version)
                == ReleaseChannel::Nightly
                && ReleaseChannel::of_version(&version) == ReleaseChannel::Stable;
            if !checked || !offered {
                return Err(CommandError::new(
                    "not_found",
                    format!(
                        "only a nightly moves back, to the stable release it checked last; check for updates again before moving back to {version}"
                    ),
                ));
            }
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

    fn pick_desktop_asset<'a>(&self, release: &'a Release) -> Option<&'a ReleaseAsset> {
        let key = self.detected.desktop_asset_key()?;
        release.assets.get(key)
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
    use kumikit_registry::release::{ReleaseManifest, sha256_bytes_hex, sign_manifest};

    use super::*;

    fn file_url(path: &Path) -> String {
        let s = path.to_string_lossy().replace('\\', "/");
        if s.starts_with('/') {
            format!("file://{s}")
        } else {
            format!("file:///{s}")
        }
    }

    fn release(version: &str, tag: &str, assets: BTreeMap<String, ReleaseAsset>) -> Release {
        Release {
            version: version.into(),
            tag: tag.into(),
            published_at: "2026-11-25T00:00:00Z".into(),
            notes_url: format!("https://github.com/kumikit/kumikit/releases/tag/{tag}"),
            notes: None,
            protocol: kumikit_protocol::PROTOCOL_VERSION.to_string(),
            data_schema: None,
            seed_core: None,
            assets,
        }
    }

    fn desktop(version: &str, assets: BTreeMap<String, ReleaseAsset>) -> Release {
        Release {
            seed_core: Some("0.1.0".into()),
            ..release(version, &format!("desktop-v{version}"), assets)
        }
    }

    /// A desktop release with one installer `key` holding `payload`.
    fn installer(
        dir: &Path,
        key: &str,
        format: &str,
        payload: &[u8],
    ) -> BTreeMap<String, ReleaseAsset> {
        let path = dir.join(format!("{key}.bin"));
        std::fs::write(&path, payload).unwrap();
        BTreeMap::from([(
            key.to_owned(),
            ReleaseAsset {
                url: file_url(&path),
                sha256: sha256_bytes_hex(payload),
                size: payload.len() as u64,
                format: format.into(),
            },
        )])
    }

    /// Signs `manifest` into `dir` and returns a client reading it.
    fn publish(dir: &Path, manifest: &ReleaseManifest) -> ReleaseClient {
        let (key, _) = SigningKey::generate().unwrap();
        let (json, sig) = sign_manifest(manifest, &key).unwrap();
        let path = dir.join("release.json");
        std::fs::write(&path, &json).unwrap();
        std::fs::write(dir.join("release.json.sig"), &sig).unwrap();
        ReleaseClient::with_config(Fetcher::default(), file_url(&path), key.public())
            .with_channel(manifest.channel)
    }

    fn apply_req(version: &str, allow_downgrade: bool) -> UpdateApplyRequest {
        UpdateApplyRequest {
            version: version.into(),
            allow_downgrade,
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
            .apply(apply_req("0.1.0-m8.1", false))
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
        let fake_appimage = dir.path().join("Kumikit.AppImage");
        std::fs::write(&fake_appimage, b"old-appimage").unwrap();
        let new_payload = b"new-verified-appimage-bytes";
        let assets = installer(dir.path(), "linux-x86_64-appimage", "appimage", new_payload);
        let client = publish(
            dir.path(),
            &ReleaseManifest::single(Product::Desktop, desktop("0.1.0-m8", assets)),
        );
        let updater = AppUpdater::with_client(
            &dir.path().join("client"),
            "0.1.0-m7.4",
            DetectedInstall::AppImage(fake_appimage.clone()),
            client,
        );

        let check = updater.check(None).await.unwrap();
        assert!(check.update_available);
        assert!(check.can_auto_install);
        assert_eq!(check.latest_version, "0.1.0-m8");
        assert_eq!(check.tag, "desktop-v0.1.0-m8");

        let dl = updater.download().await.unwrap();
        assert!(dl.ready_to_install);
        assert_eq!(updater.info().staged_version.as_deref(), Some("0.1.0-m8"));

        let applied = updater.apply(apply_req("0.1.0-m8", false)).await.unwrap();
        assert!(applied.applied);
        assert_eq!(std::fs::read(&fake_appimage).unwrap(), new_payload);
    }

    /// The desktop reads only the desktop entry: a newer core in the same manifest is not
    /// an update for it, and a channel with no desktop release offers nothing.
    #[tokio::test]
    async fn the_desktop_updater_ignores_core_releases() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Kumikit.AppImage");
        std::fs::write(&app, b"app-0.2.0").unwrap();
        let core_assets = installer(
            dir.path(),
            "x86_64-unknown-linux-gnu",
            "tar.gz",
            b"core-0.9.0",
        );
        let mut manifest = ReleaseManifest::single(
            Product::Core,
            release("0.9.0", "v0.9.0", core_assets.clone()),
        );
        manifest.desktop = Some(desktop("0.2.0", BTreeMap::new()));
        let client = publish(dir.path(), &manifest);
        let updater = AppUpdater::with_client(
            &dir.path().join("client"),
            "0.2.0",
            DetectedInstall::AppImage(app.clone()),
            client,
        );
        let check = updater.check(None).await.unwrap();
        assert!(!check.update_available, "{check:?}");
        assert_eq!(check.latest_version, "0.2.0");
        assert!(!check.asset_available);
        let err = updater.download().await.unwrap_err();
        assert_eq!(err.code, "unsupported", "{}", err.message);
        assert_eq!(std::fs::read(&app).unwrap(), b"app-0.2.0");

        // Only a core on the channel: nothing for the desktop.
        let only_core = dir.path().join("only-core");
        std::fs::create_dir_all(&only_core).unwrap();
        let client = publish(
            &only_core,
            &ReleaseManifest::single(Product::Core, release("0.9.0", "v0.9.0", core_assets)),
        );
        let updater = AppUpdater::with_client(
            &only_core.join("client"),
            "0.2.0",
            DetectedInstall::AppImage(app),
            client,
        );
        let err = updater.check(None).await.unwrap_err();
        assert_eq!(err.code, "unsupported", "{}", err.message);
        assert!(
            err.message.contains("no desktop release"),
            "{}",
            err.message
        );
    }

    /// A nightly build follows nightly by default, refuses a stable manifest there, and
    /// switching it to stable installs no older stable release unless asked to.
    #[tokio::test]
    async fn channel_switch_never_downgrades_by_itself() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Kumikit.AppImage");
        std::fs::write(&app, b"nightly").unwrap();
        let payload = b"stable-appimage";
        let assets = installer(dir.path(), "linux-x86_64-appimage", "appimage", payload);
        let client = publish(
            dir.path(),
            &ReleaseManifest::single(Product::Desktop, desktop("0.2.0", assets)),
        );
        let updater = AppUpdater::with_client(
            &dir.path().join("client"),
            "0.3.0-nightly.20270101",
            DetectedInstall::AppImage(app.clone()),
            client.with_channel(ReleaseChannel::Nightly),
        );
        assert_eq!(updater.info().channel, ReleaseChannel::Nightly);

        let err = updater.check(None).await.unwrap_err();
        assert!(err.message.contains("stable channel"), "{}", err.message);

        let check = updater.check(Some(ReleaseChannel::Stable)).await.unwrap();
        assert_eq!(check.channel, ReleaseChannel::Stable);
        assert_eq!(check.latest_version, "0.2.0");
        assert!(!check.update_available);
        // Moving back is offered: the desktop holds no core data.
        assert_eq!(
            check.downgrade,
            Some(DowngradeOffer {
                allowed: true,
                reason: None
            })
        );
        updater.download().await.unwrap();
        let err = updater.apply(apply_req("0.2.0", false)).await.unwrap_err();
        assert!(err.message.contains("not newer"), "{}", err.message);
        assert_eq!(std::fs::read(&app).unwrap(), b"nightly");
        // Asked to: installed over the nightly.
        let applied = updater.apply(apply_req("0.2.0", true)).await.unwrap();
        assert!(applied.applied, "{}", applied.message);
        assert_eq!(std::fs::read(&app).unwrap(), payload);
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
        let assets = installer(dir.path(), "linux-x86_64-deb", "deb", b"fake-deb-package");
        let client = publish(
            dir.path(),
            &ReleaseManifest::single(Product::Desktop, desktop("0.1.0-m8", assets)),
        );
        let updater = AppUpdater::with_client(
            &dir.path().join("client"),
            "0.1.0-m7.4",
            DetectedInstall::Deb,
            client,
        );
        let check = updater.check(None).await.unwrap();
        assert!(check.update_available);
        assert!(!check.can_auto_install);
        assert!(check.asset_available);

        updater.download().await.unwrap();
        let applied = updater.apply(apply_req("0.1.0-m8", false)).await.unwrap();
        assert!(!applied.applied);
        assert!(applied.package_path.is_some());
        assert!(applied.message.contains("apt install"));
    }
}
