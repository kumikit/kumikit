//! Core updates: the rules and steps `kumikit update` and `core.update.*` share
//! (`docs/spec/10-distribution.md#core-updates`,
//! [ADR 0031](../../../docs/decisions/0031-signed-release-manifest-and-updates.md),
//! [ADR 0053](../../../docs/decisions/0053-core-and-client-release-independently.md)).
//!
//! Both paths check the same signed channel, apply the same downgrade rule, wait for the
//! same idle gate as `core.shutdown { ifIdle }`, and install with the same atomic
//! replacement. Only `core.update.apply` restarts the core afterwards.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kumikit_protocol::methods::{
    CoreActivityResult, CoreDowngradeOffer, CoreUpdateApplyParams, CoreUpdateCheckParams,
    CoreUpdateCheckResult, CoreUpdatePhase, CoreUpdateProgressParams, UpdateChannel,
};
use kumikit_protocol::{ErrorCode, RpcError};
use kumikit_registry::release::{
    DowngradeRefused, ExtractedCore, ReleaseChannel, ReleaseClient, ReleaseError, ReleaseManifest,
    UpdateCheck, check_downgrade, current_target, extract_core_bundle, is_newer, normalize_version,
};
use tokio::sync::broadcast;

/// An update that cannot go ahead, with the protocol error code it maps to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateError {
    /// The protocol error code.
    pub code: ErrorCode,
    /// What happened, in plain words.
    pub message: String,
}

impl UpdateError {
    /// Creates an update error.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        UpdateError {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for UpdateError {}

impl From<UpdateError> for RpcError {
    fn from(e: UpdateError) -> Self {
        RpcError::new(e.code, e.message)
    }
}

impl From<ReleaseError> for UpdateError {
    fn from(e: ReleaseError) -> Self {
        let code = match &e {
            ReleaseError::Fetch(_) => ErrorCode::Unavailable,
            ReleaseError::Untrusted(_) => ErrorCode::Untrusted,
            ReleaseError::Unsupported(_) => ErrorCode::Unsupported,
            ReleaseError::Invalid(_) | ReleaseError::Io(_) => ErrorCode::Internal,
        };
        UpdateError::new(code, e.to_string())
    }
}

/// What to do with the release a check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// Nothing to install.
    UpToDate,
    /// Install the newer release.
    Update,
    /// Move back to the older stable release (allowed by the caller and the data).
    Downgrade,
}

/// Decides whether to install `check`'s release. A newer release is an update. An older
/// one is installed only with `allow_downgrade`, and only when [`check_downgrade`] allows
/// it for the data schema `data` returns (`None`: no data yet).
pub fn plan(
    check: &UpdateCheck,
    current_version: &str,
    allow_downgrade: bool,
    data: impl FnOnce() -> Result<Option<u32>, UpdateError>,
) -> Result<Plan, UpdateError> {
    if check.update_available {
        return Ok(Plan::Update);
    }
    let older = is_newer(&check.latest_version, current_version).unwrap_or(false);
    if older && allow_downgrade {
        check_downgrade(current_version, &check.manifest, data()?).map_err(|e| {
            UpdateError::new(
                ErrorCode::Conflict,
                format!("not moving back to Kumikit {}: {e}", check.latest_version),
            )
        })?;
        return Ok(Plan::Downgrade);
    }
    Ok(Plan::UpToDate)
}

/// Why the core is busy, when it is: the gate of `core.shutdown { ifIdle }`, which
/// `kumikit update` and `core.update.apply { ifIdle }` wait on too.
pub fn busy(activity: &CoreActivityResult) -> Option<String> {
    (!activity.idle).then(|| {
        format!(
            "{} active turn(s) and {} queued message(s) are pending",
            activity.active_turns, activity.ready_queued
        )
    })
}

/// Downloads `manifest`'s core archive for `target_triple` into `stage`, verifies its
/// signature and hash, and extracts the binary and bundled plugins.
pub async fn download(
    client: &ReleaseClient,
    manifest: &ReleaseManifest,
    target_triple: &str,
    stage: &Path,
) -> Result<ExtractedCore, UpdateError> {
    let Some(asset) = manifest.core.get(target_triple) else {
        return Err(UpdateError::new(
            ErrorCode::Unsupported,
            format!(
                "release {} does not include a binary for {target_triple}",
                manifest.version
            ),
        ));
    };
    let archive = stage.join(if asset.format == "zip" {
        "kumikit.zip"
    } else {
        "kumikit.tar.gz"
    });
    client.download_verified(asset, &archive).await?;
    let format = asset.format.clone();
    let bin = stage.join("bin");
    tokio::task::spawn_blocking(move || extract_core_bundle(&archive, &format, &bin))
        .await
        .map_err(|e| UpdateError::new(ErrorCode::Internal, e.to_string()))?
        .map_err(UpdateError::from)
}

/// Installs an extracted core over `target_exe`, and its bundled plugins where the core
/// looks for them. Blocking.
pub fn install(extracted: &ExtractedCore, target_exe: &Path) -> std::io::Result<()> {
    replace_binary(&extracted.binary, target_exe)?;
    if !extracted.core_plugins.is_empty() {
        sync_core_plugins(&extracted.core_plugins, &bundled_plugins_dest(target_exe))?;
    }
    Ok(())
}

/// Chooses where bundled `core-plugins/*.kkp` from a core archive live relative to
/// `target_exe`: `<prefix>/share/kumikit/core-plugins` when installed under a `bin/`
/// directory (unless a sibling `core-plugins/` already exists), otherwise
/// `<exe dir>/core-plugins`.
pub fn bundled_plugins_dest(target_exe: &Path) -> PathBuf {
    let exe_dir = target_exe
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let sibling = exe_dir.join("core-plugins");
    if sibling.is_dir() {
        return sibling;
    }
    if exe_dir.file_name().is_some_and(|n| n == "bin")
        && let Some(prefix) = exe_dir.parent()
    {
        return prefix.join("share").join("kumikit").join("core-plugins");
    }
    sibling
}

/// Replaces the `.kkp` files in `dest_dir` with the verified bundled packages from `files`.
fn sync_core_plugins(files: &[PathBuf], dest_dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest_dir)?;
    for entry in std::fs::read_dir(dest_dir)?.flatten() {
        let path = entry.path();
        if path.is_file() && path.extension().is_some_and(|e| e == "kkp") {
            let _ = std::fs::remove_file(&path);
        }
    }
    for src in files {
        let Some(name) = src.file_name() else {
            continue;
        };
        let dest = dest_dir.join(name);
        let mut tmp = tempfile::NamedTempFile::new_in(dest_dir)?;
        let mut reader = std::fs::File::open(src)?;
        std::io::copy(&mut reader, tmp.as_file_mut())?;
        tmp.as_file().sync_all()?;
        tmp.persist(&dest).map_err(|e| e.error)?;
    }
    Ok(())
}

/// Atomically replaces `target_exe` with `new_bin` (creating the temp file in the same
/// directory so `rename` stays on one filesystem). A running program keeps its old image.
pub fn replace_binary(new_bin: &Path, target_exe: &Path) -> std::io::Result<()> {
    let parent = target_exe
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut src = std::fs::File::open(new_bin)?;
    std::io::copy(&mut src, tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o755))?;
        tmp.persist(target_exe).map_err(|e| e.error)?;
    }
    #[cfg(windows)]
    {
        // Windows cannot overwrite a running executable directly, but it can be renamed aside.
        let backup = target_exe.with_extension("old.exe");
        let _ = std::fs::remove_file(&backup);
        if target_exe.exists() {
            std::fs::rename(target_exe, &backup)?;
        }
        if let Err(e) = tmp.persist(target_exe) {
            let _ = std::fs::rename(&backup, target_exe);
            return Err(e.error);
        }
    }
    Ok(())
}

/// Returns `(appimage_path, desktop_asset_key)` when `exe` runs from inside a mounted
/// AppImage (`APPIMAGE` and `APPDIR` are set and `exe` lives under `APPDIR`).
pub fn appimage_update_target(
    exe: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    target_triple: &str,
) -> Option<(PathBuf, &'static str)> {
    let appimage = env("APPIMAGE").filter(|s| !s.is_empty())?;
    let appdir = env("APPDIR").filter(|s| !s.is_empty())?;
    let appdir_path = Path::new(&appdir);
    let exe_canon = std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    let dir_canon =
        std::fs::canonicalize(appdir_path).unwrap_or_else(|_| appdir_path.to_path_buf());
    if !exe_canon.starts_with(&dir_canon) {
        return None;
    }
    let key = match target_triple {
        "x86_64-unknown-linux-gnu" => "linux-x86_64-appimage",
        "aarch64-unknown-linux-gnu" => "linux-aarch64-appimage",
        _ => return None,
    };
    Some((PathBuf::from(appimage), key))
}

/// The registry's channel for a protocol channel.
pub fn channel(channel: UpdateChannel) -> ReleaseChannel {
    match channel {
        UpdateChannel::Stable => ReleaseChannel::Stable,
        UpdateChannel::Nightly => ReleaseChannel::Nightly,
    }
}

fn protocol_channel(channel: ReleaseChannel) -> UpdateChannel {
    match channel {
        ReleaseChannel::Stable => UpdateChannel::Stable,
        ReleaseChannel::Nightly => UpdateChannel::Nightly,
    }
}

/// What `core.update.*` needs in a serving core: its own binary, whether it may replace
/// it, the progress channel every connection forwards, and the binary to restart into.
#[derive(Debug)]
pub struct CoreUpdates {
    /// The running core's version.
    version: String,
    /// The binary this core runs, found at start (before anything replaces it).
    exe: Option<PathBuf>,
    /// Why this core never replaces its own binary, when it does not.
    managed: Option<String>,
    /// Environment for the release client (`KUMIKIT_UPDATE_URL`, `KUMIKIT_UPDATE_KEY`).
    env: fn(&str) -> Option<String>,
    progress: broadcast::Sender<CoreUpdateProgressParams>,
    /// Held while one `core.update.apply` runs.
    applying: tokio::sync::Mutex<()>,
    /// The binary to start once the core has stopped, after an apply.
    restart: Mutex<Option<PathBuf>>,
}

impl CoreUpdates {
    /// For this process. `no_self_update` is `kumikit serve --no-self-update`: the core is
    /// updated with the app that bundles it, never by `core.update.apply`.
    pub fn current(no_self_update: bool) -> Self {
        let env = crate::paths::process_env;
        let exe = std::env::current_exe().ok();
        let managed = if no_self_update {
            Some(
                "this core is updated together with the app that started it; update the app".into(),
            )
        } else {
            match &exe {
                None => Some("cannot find the core's binary".into()),
                Some(exe) if appimage_update_target(exe, &env, current_target()).is_some() => {
                    Some("this core runs inside an AppImage; update the AppImage".into())
                }
                Some(_) => None,
            }
        };
        Self::with(kumikit_protocol::APP_VERSION.to_owned(), exe, managed, env)
    }

    /// With explicit parts (tests).
    pub fn with(
        version: String,
        exe: Option<PathBuf>,
        managed: Option<String>,
        env: fn(&str) -> Option<String>,
    ) -> Self {
        CoreUpdates {
            version: normalize_version(&version).to_owned(),
            exe,
            managed,
            env,
            progress: broadcast::Sender::new(16),
            applying: tokio::sync::Mutex::new(()),
            restart: Mutex::new(None),
        }
    }

    /// Progress of `core.update.apply`, for one connection to forward.
    pub fn subscribe(&self) -> broadcast::Receiver<CoreUpdateProgressParams> {
        self.progress.subscribe()
    }

    /// The binary to start after the core has stopped, if an apply installed one.
    pub fn take_restart(&self) -> Option<PathBuf> {
        self.restart
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }

    /// Records that the core restarts into `exe` and tells every client.
    pub fn restarting(&self, exe: PathBuf, version: &str) {
        *self.restart.lock().unwrap_or_else(|p| p.into_inner()) = Some(exe);
        self.announce(CoreUpdatePhase::Restarting, version, None);
    }

    fn announce(&self, phase: CoreUpdatePhase, version: &str, message: Option<String>) {
        let _ = self.progress.send(CoreUpdateProgressParams {
            phase,
            version: version.to_owned(),
            message,
        });
    }

    fn client(&self, channel: ReleaseChannel) -> Result<ReleaseClient, UpdateError> {
        ReleaseClient::from_env(&self.env, channel).map_err(UpdateError::from)
    }

    fn channel_of(&self, requested: Option<UpdateChannel>) -> ReleaseChannel {
        requested.map_or_else(|| ReleaseChannel::of_version(&self.version), channel)
    }

    /// Why this connection cannot apply an update, if it cannot: a paired device, or a
    /// core that does not replace its own binary.
    fn cannot_apply(&self, local: bool) -> Option<(ErrorCode, String)> {
        if !local {
            return Some((
                ErrorCode::PermissionDenied,
                "a paired device cannot replace the core's binary; update it on its computer or over SSH"
                    .into(),
            ));
        }
        if let Some(why) = &self.managed {
            return Some((ErrorCode::Unsupported, why.clone()));
        }
        let Some(exe) = &self.exe else {
            return Some((
                ErrorCode::Unsupported,
                "cannot find the core's binary".into(),
            ));
        };
        let dir = exe.parent().unwrap_or_else(|| Path::new("."));
        if tempfile::NamedTempFile::new_in(dir).is_err() {
            return Some((
                ErrorCode::Unsupported,
                format!(
                    "cannot write {}; update Kumikit with whatever installed it",
                    dir.display()
                ),
            ));
        }
        None
    }

    /// `core.update.check`. `local` is false for a paired device's connection.
    pub async fn check(
        &self,
        params: &CoreUpdateCheckParams,
        local: bool,
    ) -> Result<CoreUpdateCheckResult, UpdateError> {
        let client = self.client(self.channel_of(params.channel))?;
        let check = client.check_update(&self.version).await?;
        let cannot = self.cannot_apply(local);
        let downgrade = self.downgrade_offer(&check.manifest);
        Ok(CoreUpdateCheckResult {
            current_version: check.current_version,
            latest_version: check.latest_version,
            update_available: check.update_available,
            channel: protocol_channel(client.channel()),
            tag: check.manifest.tag.clone(),
            published_at: check.manifest.published_at.clone(),
            notes_url: check.manifest.notes_url.clone(),
            notes: check.manifest.notes.clone(),
            can_apply: cannot.is_none(),
            reason: cannot.map(|(_, why)| why),
            downgrade,
        })
    }

    /// Whether this nightly can move back to `manifest`'s older stable release.
    fn downgrade_offer(&self, manifest: &ReleaseManifest) -> Option<CoreDowngradeOffer> {
        let refused = |reason: String| {
            Some(CoreDowngradeOffer {
                allowed: false,
                reason: Some(reason),
            })
        };
        match check_downgrade(&self.version, manifest, None) {
            Err(DowngradeRefused::NotNightlyToStable | DowngradeRefused::NotOlder { .. }) => {
                return None;
            }
            Err(e) => return refused(e.to_string()),
            Ok(()) => {}
        }
        if !manifest.core.contains_key(current_target()) {
            return refused(format!(
                "Kumikit {} has no binary for {}",
                manifest.version,
                current_target()
            ));
        }
        match check_downgrade(
            &self.version,
            manifest,
            Some(kumikit_kernel::store::DATA_SCHEMA),
        ) {
            Ok(()) => Some(CoreDowngradeOffer {
                allowed: true,
                reason: None,
            }),
            Err(e) => refused(e.to_string()),
        }
    }

    /// `core.update.apply` up to the restart: checks, downloads, verifies and installs.
    /// Returns the binary to restart into; the caller replies, then calls
    /// [`Self::restarting`] and stops the core. `activity` reads the idle gate.
    pub async fn apply<F, Fut>(
        &self,
        params: &CoreUpdateApplyParams,
        local: bool,
        activity: F,
    ) -> Result<PathBuf, UpdateError>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<CoreActivityResult, UpdateError>>,
    {
        if let Some((code, why)) = self.cannot_apply(local) {
            return Err(UpdateError::new(code, why));
        }
        let Some(exe) = self.exe.clone() else {
            return Err(UpdateError::new(
                ErrorCode::Unsupported,
                "cannot find the core's binary",
            ));
        };
        let Ok(_applying) = self.applying.try_lock() else {
            return Err(UpdateError::new(
                ErrorCode::Conflict,
                "an update is already being installed",
            ));
        };
        let if_idle = params.if_idle.unwrap_or(true);
        let gate = || async {
            if if_idle && let Some(why) = busy(&activity().await?) {
                return Err(UpdateError::new(
                    ErrorCode::Conflict,
                    format!("cannot update while {why}"),
                ));
            }
            Ok(())
        };
        gate().await?;
        let want = normalize_version(&params.version).to_owned();
        let client = self.client(self.channel_of(params.channel))?;
        let check = client.check_update(&self.version).await?;
        if check.latest_version != want {
            return Err(UpdateError::new(
                ErrorCode::Conflict,
                format!(
                    "the latest release on {} is {}, not {want}; check again",
                    client.channel(),
                    check.latest_version
                ),
            ));
        }
        let allow_downgrade = params.allow_downgrade.unwrap_or(false);
        let plan = plan(&check, &self.version, allow_downgrade, || {
            Ok(Some(kumikit_kernel::store::DATA_SCHEMA))
        })?;
        if plan == Plan::UpToDate {
            return Err(UpdateError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{want} is not newer than this core ({}); only allowDowngrade installs an older stable release",
                    self.version
                ),
            ));
        }
        let result = self.download_and_install(&client, &check, &exe, gate).await;
        if let Err(e) = &result {
            self.announce(CoreUpdatePhase::Failed, &want, Some(e.message.clone()));
        }
        result.map(|()| exe)
    }

    async fn download_and_install<G, GFut>(
        &self,
        client: &ReleaseClient,
        check: &UpdateCheck,
        exe: &Path,
        gate: G,
    ) -> Result<(), UpdateError>
    where
        G: Fn() -> GFut,
        GFut: std::future::Future<Output = Result<(), UpdateError>>,
    {
        let version = &check.latest_version;
        self.announce(CoreUpdatePhase::Downloading, version, None);
        let stage = tempfile::tempdir()
            .map_err(|e| UpdateError::new(ErrorCode::Internal, e.to_string()))?;
        let extracted = download(client, &check.manifest, current_target(), stage.path()).await?;
        // Agents may have started while the release downloaded.
        gate().await?;
        self.announce(CoreUpdatePhase::Installing, version, None);
        let target = exe.to_path_buf();
        tokio::task::spawn_blocking(move || install(&extracted, &target))
            .await
            .map_err(|e| UpdateError::new(ErrorCode::Internal, e.to_string()))?
            .map_err(|e| {
                UpdateError::new(
                    ErrorCode::Internal,
                    format!("cannot replace {}: {e}", exe.display()),
                )
            })?;
        drop(stage);
        Ok(())
    }
}

/// Starts the updated core: `exe` with this process's arguments, detached, after the old
/// core has released its socket and data directory.
pub fn spawn_restarted(exe: &Path) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(std::env::args_os().skip(1))
        .stdin(std::process::Stdio::null())
        // Whoever read the old core's `ready` line is gone; a closed pipe would fail it.
        .stdout(std::process::Stdio::null());
    crate::detach::spawn(&mut cmd).map(|_| ())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use kumikit_registry::release::{RELEASE_MANIFEST_FORMAT, ReleaseAsset};

    use super::*;

    fn manifest(
        version: &str,
        channel: ReleaseChannel,
        data_schema: Option<u32>,
    ) -> ReleaseManifest {
        let mut core = BTreeMap::new();
        core.insert(
            current_target().to_owned(),
            ReleaseAsset {
                url: "https://example.invalid/kumikit.tar.gz".into(),
                sha256: "00".repeat(32),
                size: 1,
                format: "tar.gz".into(),
            },
        );
        ReleaseManifest {
            format: RELEASE_MANIFEST_FORMAT,
            version: version.into(),
            tag: format!("v{version}"),
            published_at: "2026-12-01T00:00:00Z".into(),
            notes_url: format!("https://github.com/kumikit/kumikit/releases/tag/v{version}"),
            notes: None,
            channel: Some(channel),
            data_schema,
            core,
            desktop: BTreeMap::new(),
        }
    }

    fn check(current: &str, m: ReleaseManifest) -> UpdateCheck {
        UpdateCheck {
            current_version: current.into(),
            latest_version: m.version.clone(),
            update_available: is_newer(current, &m.version).unwrap(),
            manifest: m,
        }
    }

    #[test]
    fn newer_releases_update_and_older_ones_need_permission_and_readable_data() {
        let nightly = "0.3.0-nightly.20270105";
        let newer = check("0.1.0", manifest("0.2.0", ReleaseChannel::Stable, None));
        assert_eq!(
            plan(&newer, "0.1.0", false, || unreachable!()),
            Ok(Plan::Update)
        );

        let older = check(nightly, manifest("0.2.0", ReleaseChannel::Stable, Some(23)));
        assert_eq!(
            plan(&older, nightly, false, || unreachable!()),
            Ok(Plan::UpToDate)
        );
        assert_eq!(
            plan(&older, nightly, true, || Ok(Some(23))),
            Ok(Plan::Downgrade)
        );
        let refused = plan(&older, nightly, true, || Ok(Some(24))).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert!(
            refused.message.contains("past what Kumikit 0.2.0 can read"),
            "{refused}"
        );
    }

    #[test]
    fn the_idle_gate_names_what_is_pending() {
        let idle = CoreActivityResult {
            idle: true,
            active_turns: 0,
            ready_queued: 0,
        };
        assert_eq!(busy(&idle), None);
        let working = CoreActivityResult {
            idle: false,
            active_turns: 1,
            ready_queued: 2,
        };
        assert_eq!(
            busy(&working).unwrap(),
            "1 active turn(s) and 2 queued message(s) are pending"
        );
    }

    #[tokio::test]
    async fn paired_devices_and_managed_cores_cannot_apply() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("kumikit");
        let never = || async {
            Ok(CoreActivityResult {
                idle: true,
                active_turns: 0,
                ready_queued: 0,
            })
        };
        let params = CoreUpdateApplyParams {
            version: "0.2.0".into(),
            channel: None,
            if_idle: None,
            allow_downgrade: None,
        };
        let free = CoreUpdates::with("0.1.0".into(), Some(exe.clone()), None, |_| None);
        let err = free.apply(&params, false, never).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::PermissionDenied);

        let managed = CoreUpdates::with(
            "0.1.0".into(),
            Some(exe),
            Some("updated with the app".into()),
            |_| None,
        );
        let err = managed.apply(&params, true, never).await.unwrap_err();
        assert_eq!(
            err,
            UpdateError::new(ErrorCode::Unsupported, "updated with the app")
        );
    }

    #[test]
    fn bundled_plugins_go_next_to_the_binary_or_under_share() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        assert_eq!(
            bundled_plugins_dest(&bin.join("kumikit")),
            dir.path().join("share/kumikit/core-plugins")
        );
        std::fs::create_dir_all(bin.join("core-plugins")).unwrap();
        assert_eq!(
            bundled_plugins_dest(&bin.join("kumikit")),
            bin.join("core-plugins")
        );
        assert_eq!(
            bundled_plugins_dest(&dir.path().join("kumikit")),
            dir.path().join("core-plugins")
        );
    }
}
