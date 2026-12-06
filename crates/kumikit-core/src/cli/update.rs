//! `kumikit update`: check for and install a newer signed `kumikit` core release
//! (`docs/spec/10-distribution.md#application-updates`,
//! [ADR 0031](../../../docs/decisions/0031-signed-release-manifest-and-updates.md)).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use kumikit_protocol::APP_VERSION;
use kumikit_protocol::methods::{CoreActivity, CoreShutdown, Empty, ShutdownParams};
use kumikit_registry::release::{
    ReleaseChannel, ReleaseClient, UpdateCheck, check_downgrade, current_target,
    extract_core_bundle, is_newer,
};

use super::{Out, Rpc, Target, confirm};

/// Options for `kumikit update`.
#[derive(Debug, Clone, Copy, Default)]
pub struct UpdateOptions {
    /// Only check for updates; do not download or install.
    pub check: bool,
    /// Proceed without interactive confirmation.
    pub yes: bool,
    /// Poll `core.activity` until all agents are idle before shutting down a running core.
    pub wait_idle: bool,
    /// Stop a running core even if agents are active.
    pub force: bool,
    /// Release channel to follow; default: the channel of the running build.
    pub channel: Option<ReleaseChannel>,
    /// Install an older stable release over a nightly build when it can read the data.
    pub allow_downgrade: bool,
}

/// What `kumikit update` does with the release it found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    /// Nothing to install.
    UpToDate,
    /// Install the newer release.
    Update,
    /// Move back to the older stable release (`--allow-downgrade`).
    Downgrade,
}

/// Decides whether to install `check`'s release. A release older than this build is only
/// installed with `allow_downgrade`, and only when [`check_downgrade`] allows it for the
/// data in `data_dir` (`docs/spec/10-distribution.md#application-updates`).
fn plan(
    check: &UpdateCheck,
    current_version: &str,
    options: UpdateOptions,
    data_dir: &Path,
    out: &mut dyn Out,
) -> Result<Plan> {
    if check.update_available {
        return Ok(Plan::Update);
    }
    let older = is_newer(&check.latest_version, current_version).unwrap_or(false);
    if older && options.allow_downgrade {
        let database = data_dir.join(crate::serve::DATABASE);
        let data = kumikit_kernel::store::data_schema(&database)
            .with_context(|| format!("cannot read the data in {}", data_dir.display()))?;
        check_downgrade(current_version, &check.manifest, data)
            .with_context(|| format!("not moving back to Kumikit {}", check.latest_version))?;
        return Ok(Plan::Downgrade);
    }
    out.line(&format!(
        "Kumikit {} is up to date (latest signed release: {}).",
        check.current_version, check.latest_version
    ));
    if older && check_downgrade(current_version, &check.manifest, None).is_ok() {
        out.line("Pass --allow-downgrade to move back to it now.");
    }
    Ok(Plan::UpToDate)
}

/// The line announcing what will be installed.
fn announce(plan: Plan, check: &UpdateCheck) -> String {
    let what = if plan == Plan::Downgrade {
        "Older stable release"
    } else {
        "Update available"
    };
    format!(
        "{what}: {} -> {} ({})",
        check.current_version, check.latest_version, check.manifest.notes_url
    )
}

/// Checks for and installs a newer signed `kumikit` binary (or the enclosing AppImage
/// when invoked through an AppImage's CLI forwarding) for the current platform.
pub async fn self_update(target: &Target, options: UpdateOptions, out: &mut dyn Out) -> Result<()> {
    let channel = options
        .channel
        .unwrap_or_else(|| ReleaseChannel::of_version(APP_VERSION));
    let client = ReleaseClient::from_env(&crate::paths::process_env, channel)
        .context("cannot configure release client")?;
    let exe = std::env::current_exe().context("cannot determine current kumikit binary path")?;
    if let Some((appimage_path, asset_key)) =
        appimage_update_target(&exe, &crate::paths::process_env, current_target())
    {
        return self_update_appimage_with(
            &client,
            APP_VERSION,
            asset_key,
            &appimage_path,
            target,
            options,
            out,
        )
        .await;
    }
    self_update_with(
        &client,
        APP_VERSION,
        current_target(),
        &exe,
        target,
        options,
        out,
    )
    .await
}

/// Returns `(appimage_path, desktop_asset_key)` when `exe` is running from inside a
/// mounted AppImage (`APPIMAGE` and `APPDIR` are set and `exe` lives under `APPDIR`).
fn appimage_update_target(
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

/// Testable AppImage self-update path used when `kumikit update` runs through an AppImage.
pub async fn self_update_appimage_with(
    client: &ReleaseClient,
    current_version: &str,
    asset_key: &str,
    appimage_path: &Path,
    core_target: &Target,
    options: UpdateOptions,
    out: &mut dyn Out,
) -> Result<()> {
    let check = client
        .check_update(current_version)
        .await
        .context("update check failed")?;
    let plan = plan(&check, current_version, options, &core_target.data_dir, out)?;
    if plan == Plan::UpToDate {
        return Ok(());
    }
    let Some(asset) = check.manifest.desktop.get(asset_key) else {
        bail!(
            "release {} does not include an AppImage for {asset_key}",
            check.latest_version
        );
    };
    out.line(&announce(plan, &check));
    if options.check {
        return Ok(());
    }
    if !options.yes
        && !confirm(&format!(
            "Download and install Kumikit {} to {}?",
            check.latest_version,
            appimage_path.display()
        ))
    {
        out.line("Update cancelled.");
        return Ok(());
    }

    let stage = tempfile::tempdir().context("cannot create staging directory")?;
    let downloaded = stage.path().join("Kumikit.AppImage");
    out.line(&format!("Downloading and verifying {}...", asset.url));
    client
        .download_verified(asset, &downloaded)
        .await
        .context("failed to download or verify AppImage release")?;

    let was_running = stop_running_core(core_target, options, out).await?;
    replace_binary(&downloaded, appimage_path)
        .with_context(|| format!("failed to replace {}", appimage_path.display()))?;
    out.line(&format!(
        "Installed Kumikit {} to {}.",
        check.latest_version,
        appimage_path.display()
    ));
    if was_running {
        out.line("Stopped the previous running core. Start it again with `kumikit serve` (or relaunch the AppImage).");
    }
    Ok(())
}

/// Testable core of [`self_update`].
pub async fn self_update_with(
    client: &ReleaseClient,
    current_version: &str,
    target_triple: &str,
    target_exe: &Path,
    core_target: &Target,
    options: UpdateOptions,
    out: &mut dyn Out,
) -> Result<()> {
    let check = client
        .check_update(current_version)
        .await
        .context("update check failed")?;
    let plan = plan(&check, current_version, options, &core_target.data_dir, out)?;
    if plan == Plan::UpToDate {
        return Ok(());
    }
    let Some(asset) = check.manifest.core.get(target_triple) else {
        bail!(
            "release {} does not include a binary for {target_triple}",
            check.latest_version
        );
    };
    out.line(&announce(plan, &check));
    if options.check {
        return Ok(());
    }
    if !options.yes
        && !confirm(&format!(
            "Download and install Kumikit {}?",
            check.latest_version
        ))
    {
        out.line("Update cancelled.");
        return Ok(());
    }

    let stage = tempfile::tempdir().context("cannot create staging directory")?;
    let archive_name = if asset.format == "zip" {
        "kumikit.zip"
    } else {
        "kumikit.tar.gz"
    };
    let archive_path = stage.path().join(archive_name);
    out.line(&format!("Downloading and verifying {}...", asset.url));
    client
        .download_verified(asset, &archive_path)
        .await
        .context("failed to download or verify release archive")?;
    let extracted = extract_core_bundle(&archive_path, &asset.format, &stage.path().join("bin"))
        .context("failed to extract kumikit binary")?;

    let was_running = stop_running_core(core_target, options, out).await?;
    replace_binary(&extracted.binary, target_exe)
        .with_context(|| format!("failed to replace {}", target_exe.display()))?;
    if !extracted.core_plugins.is_empty() {
        let dest_plugins = bundled_plugins_dest(target_exe);
        sync_core_plugins(&extracted.core_plugins, &dest_plugins).with_context(|| {
            format!(
                "failed to update bundled core plugins in {}",
                dest_plugins.display()
            )
        })?;
    }
    out.line(&format!(
        "Installed Kumikit {} to {}.",
        check.latest_version,
        target_exe.display()
    ));
    if was_running {
        out.line("Stopped the previous running core. Start it again with `kumikit serve` (or reconnect from the desktop app).");
    }
    Ok(())
}

/// Checks if a local core is running and shuts it down cleanly, respecting idle guards.
async fn stop_running_core(
    target: &Target,
    options: UpdateOptions,
    out: &mut dyn Out,
) -> Result<bool> {
    let mut rpc = match Rpc::connect(&target.address).await {
        Ok(r) => r,
        Err(_) => return Ok(false),
    };
    let mut announced_wait = false;
    loop {
        let activity = rpc
            .call::<CoreActivity>(&Empty {})
            .await
            .context("cannot query running core activity")?;
        if activity.idle || options.force {
            match rpc
                .call::<CoreShutdown>(&ShutdownParams {
                    if_idle: (!options.force).then_some(true),
                })
                .await
            {
                Ok(_) => break,
                Err(e)
                    if e.data.code == kumikit_protocol::ErrorCode::Conflict
                        && options.wait_idle =>
                {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
                Err(e) => bail!("cannot stop running core: {}", e.message),
            }
        }
        if !options.wait_idle {
            bail!(
                "refusing to interrupt {} active turn(s) and {} queued message(s); re-run with --wait-idle or --force",
                activity.active_turns,
                activity.ready_queued
            );
        }
        if !announced_wait {
            out.line(&format!(
                "Waiting for {} active turn(s) and {} queued message(s) to finish...",
                activity.active_turns, activity.ready_queued
            ));
            announced_wait = true;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    drop(rpc);
    // Give the core a moment to exit and release its socket/file handles.
    for _ in 0..40 {
        if crate::transport::connect(&target.address).await.is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(true)
}

/// Chooses where bundled `core-plugins/*.kkp` from a CLI archive live relative to `target_exe`:
/// `<prefix>/share/kumikit/core-plugins` when installed under a `bin/` directory (unless a
/// sibling `core-plugins/` already exists), otherwise `<exe dir>/core-plugins`.
fn bundled_plugins_dest(target_exe: &Path) -> PathBuf {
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
/// directory so `rename` stays on one filesystem).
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use kumikit_package::signature::SigningKey;
    use kumikit_registry::fetch::Fetcher;
    use kumikit_registry::release::{
        RELEASE_MANIFEST_FORMAT, ReleaseAsset, ReleaseManifest, sha256_bytes_hex, sign_manifest,
    };

    use super::*;

    struct Capture(Vec<String>);
    impl Out for Capture {
        fn line(&mut self, text: &str) {
            self.0.push(text.to_owned());
        }
    }

    fn make_archive(dir: &Path, payload: &[u8]) -> std::path::PathBuf {
        let archive = dir.join("kumikit.tar.gz");
        let f = std::fs::File::create(&archive).unwrap();
        let enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
        let mut tar = tar::Builder::new(enc);
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        let name = if cfg!(windows) {
            "kumikit.exe"
        } else {
            "kumikit"
        };
        tar.append_data(&mut header, name, payload).unwrap();
        let plugin_bytes = b"bundled-plugin-kkp";
        let mut pheader = tar::Header::new_gnu();
        pheader.set_size(plugin_bytes.len() as u64);
        pheader.set_mode(0o644);
        pheader.set_cksum();
        tar.append_data(
            &mut pheader,
            "core-plugins/example-0.2.0.kkp",
            &plugin_bytes[..],
        )
        .unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        archive
    }

    fn file_url(path: &Path) -> String {
        let s = path.to_string_lossy().replace('\\', "/");
        if s.starts_with('/') {
            format!("file://{s}")
        } else {
            format!("file:///{s}")
        }
    }

    #[tokio::test]
    async fn self_update_verifies_and_replaces_binary() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();
        let payload = b"#!/bin/sh\necho updated-binary\n";
        let archive = make_archive(dir.path(), payload);
        let archive_bytes = std::fs::read(&archive).unwrap();

        let mut core = BTreeMap::new();
        core.insert(
            current_target().to_owned(),
            ReleaseAsset {
                url: file_url(&archive),
                sha256: sha256_bytes_hex(&archive_bytes),
                size: archive_bytes.len() as u64,
                format: "tar.gz".into(),
            },
        );
        let manifest = ReleaseManifest {
            format: RELEASE_MANIFEST_FORMAT,
            version: "0.2.0".into(),
            tag: "v0.2.0".into(),
            published_at: "2026-11-25T00:00:00Z".into(),
            notes_url: "https://github.com/kumikit/kumikit/releases/tag/v0.2.0".into(),
            notes: None,
            channel: None,
            data_schema: None,
            core,
            desktop: BTreeMap::new(),
        };
        let (json, sig) = sign_manifest(&manifest, &key).unwrap();
        let manifest_path = dir.path().join("release.json");
        std::fs::write(&manifest_path, &json).unwrap();
        std::fs::write(dir.path().join("release.json.sig"), &sig).unwrap();

        let client =
            ReleaseClient::with_config(Fetcher::default(), file_url(&manifest_path), key.public());

        let target_exe = dir.path().join("kumikit");
        std::fs::write(&target_exe, b"old-binary").unwrap();
        let core_target = Target {
            data_dir: dir.path().join("data"),
            address: dir
                .path()
                .join("no-core.sock")
                .to_string_lossy()
                .into_owned(),
        };

        // Check-only leaves binary untouched.
        let mut out = Capture(Vec::new());
        self_update_with(
            &client,
            "0.1.0",
            current_target(),
            &target_exe,
            &core_target,
            UpdateOptions {
                check: true,
                yes: true,
                wait_idle: false,
                force: false,
                channel: None,
                allow_downgrade: false,
            },
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&target_exe).unwrap(), b"old-binary");
        assert!(
            out.0
                .iter()
                .any(|l| l.contains("Update available: 0.1.0 -> 0.2.0"))
        );

        // Full update replaces binary atomically.
        let mut out = Capture(Vec::new());
        self_update_with(
            &client,
            "0.1.0",
            current_target(),
            &target_exe,
            &core_target,
            UpdateOptions {
                check: false,
                yes: true,
                wait_idle: false,
                force: false,
                channel: None,
                allow_downgrade: false,
            },
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&target_exe).unwrap(), payload);
        assert_eq!(
            std::fs::read(dir.path().join("core-plugins/example-0.2.0.kkp")).unwrap(),
            b"bundled-plugin-kkp"
        );
    }

    /// A nightly following stable moves back to the older stable release only with
    /// `allow_downgrade`, and only when that release reads the data's schema.
    #[tokio::test]
    async fn a_nightly_moves_back_to_stable_only_when_asked_and_the_data_allows() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();
        let payload = b"#!/bin/sh\necho stable-binary\n";
        let archive = make_archive(dir.path(), payload);
        let archive_bytes = std::fs::read(&archive).unwrap();
        let mut core = BTreeMap::new();
        core.insert(
            current_target().to_owned(),
            ReleaseAsset {
                url: file_url(&archive),
                sha256: sha256_bytes_hex(&archive_bytes),
                size: archive_bytes.len() as u64,
                format: "tar.gz".into(),
            },
        );
        let readable = kumikit_kernel::store::DATA_SCHEMA;
        let manifest = ReleaseManifest {
            format: RELEASE_MANIFEST_FORMAT,
            version: "0.2.0".into(),
            tag: "v0.2.0".into(),
            published_at: "2026-12-01T00:00:00Z".into(),
            notes_url: "https://github.com/kumikit/kumikit/releases/tag/v0.2.0".into(),
            notes: None,
            channel: Some(ReleaseChannel::Stable),
            data_schema: Some(readable),
            core,
            desktop: BTreeMap::new(),
        };
        let (json, sig) = sign_manifest(&manifest, &key).unwrap();
        let manifest_path = dir.path().join("release.json");
        std::fs::write(&manifest_path, &json).unwrap();
        std::fs::write(dir.path().join("release.json.sig"), &sig).unwrap();
        let client =
            ReleaseClient::with_config(Fetcher::default(), file_url(&manifest_path), key.public());

        let target_exe = dir.path().join("kumikit");
        std::fs::write(&target_exe, b"nightly-binary").unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let core_target = Target {
            data_dir: data_dir.clone(),
            address: dir
                .path()
                .join("no-core.sock")
                .to_string_lossy()
                .into_owned(),
        };
        let options = |allow_downgrade| UpdateOptions {
            check: false,
            yes: true,
            wait_idle: false,
            force: false,
            channel: Some(ReleaseChannel::Stable),
            allow_downgrade,
        };
        let nightly = "0.3.0-nightly.20270105";
        let set_schema = |version: u32| {
            let db = rusqlite::Connection::open(data_dir.join(crate::serve::DATABASE)).unwrap();
            db.pragma_update(None, "user_version", version).unwrap();
        };

        // Without the flag: up to date, with a hint.
        let mut out = Capture(Vec::new());
        self_update_with(
            &client,
            nightly,
            current_target(),
            &target_exe,
            &core_target,
            options(false),
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&target_exe).unwrap(), b"nightly-binary");
        assert!(
            out.0.iter().any(|l| l.contains("--allow-downgrade")),
            "{:?}",
            out.0
        );

        // Data the stable release cannot read: refused, nothing replaced.
        set_schema(readable + 1);
        let mut out = Capture(Vec::new());
        let err = self_update_with(
            &client,
            nightly,
            current_target(),
            &target_exe,
            &core_target,
            options(true),
            &mut out,
        )
        .await
        .unwrap_err();
        assert!(
            format!("{err:#}").contains("past what Kumikit 0.2.0 can read"),
            "{err:#}"
        );
        assert_eq!(std::fs::read(&target_exe).unwrap(), b"nightly-binary");

        // Data it reads: installed.
        set_schema(readable);
        let mut out = Capture(Vec::new());
        self_update_with(
            &client,
            nightly,
            current_target(),
            &target_exe,
            &core_target,
            options(true),
            &mut out,
        )
        .await
        .unwrap();
        assert!(
            out.0
                .iter()
                .any(|l| l.contains("Older stable release: 0.3.0-nightly.20270105 -> 0.2.0")),
            "{:?}",
            out.0
        );
        assert_eq!(std::fs::read(&target_exe).unwrap(), payload);
    }

    #[test]
    fn appimage_target_requires_exe_inside_appdir() {
        let dir = tempfile::tempdir().unwrap();
        let appdir = dir.path().join("mount");
        let bin_dir = appdir.join("usr/bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let inside = bin_dir.join("kumikit");
        std::fs::write(&inside, b"").unwrap();
        let outside = dir.path().join("kumikit");
        std::fs::write(&outside, b"").unwrap();
        let appimage = dir.path().join("Kumikit.AppImage");

        let env = |k: &str| match k {
            "APPIMAGE" => Some(appimage.to_string_lossy().into_owned()),
            "APPDIR" => Some(appdir.to_string_lossy().into_owned()),
            _ => None,
        };
        assert_eq!(
            appimage_update_target(&inside, &env, "x86_64-unknown-linux-gnu"),
            Some((appimage.clone(), "linux-x86_64-appimage"))
        );
        assert_eq!(
            appimage_update_target(&outside, &env, "x86_64-unknown-linux-gnu"),
            None
        );
        assert_eq!(
            appimage_update_target(&inside, &env, "aarch64-apple-darwin"),
            None
        );
    }

    #[tokio::test]
    async fn self_update_appimage_verifies_and_replaces_appimage_file() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();
        let new_image_bytes = b"#!/bin/sh\necho new-appimage\n";
        let source_image = dir.path().join("Kumikit-0.2.0.AppImage");
        std::fs::write(&source_image, new_image_bytes).unwrap();

        let mut desktop = BTreeMap::new();
        desktop.insert(
            "linux-x86_64-appimage".to_owned(),
            ReleaseAsset {
                url: file_url(&source_image),
                sha256: sha256_bytes_hex(new_image_bytes),
                size: new_image_bytes.len() as u64,
                format: "appimage".into(),
            },
        );
        let manifest = ReleaseManifest {
            format: RELEASE_MANIFEST_FORMAT,
            version: "0.2.0".into(),
            tag: "v0.2.0".into(),
            published_at: "2026-11-27T00:00:00Z".into(),
            notes_url: "https://github.com/kumikit/kumikit/releases/tag/v0.2.0".into(),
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
        let appimage_path = dir.path().join("Kumikit.AppImage");
        std::fs::write(&appimage_path, b"old-appimage").unwrap();
        let core_target = Target {
            data_dir: dir.path().join("data"),
            address: dir
                .path()
                .join("no-core.sock")
                .to_string_lossy()
                .into_owned(),
        };

        let mut out = Capture(Vec::new());
        self_update_appimage_with(
            &client,
            "0.1.0",
            "linux-x86_64-appimage",
            &appimage_path,
            &core_target,
            UpdateOptions {
                check: false,
                yes: true,
                wait_idle: false,
                force: false,
                channel: None,
                allow_downgrade: false,
            },
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&appimage_path).unwrap(), new_image_bytes);
    }
}
