//! Finding and starting the local core with the real `kumikit` binary.

// Integration-test crate: clippy's allow-*-in-tests does not cover helper functions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kumikit_protocol::PROTOCOL_VERSION;
use kumikit_shell::local::{
    CORE_BIN, LOCAL_IDLE_EXIT_MS, LocalCore, LocalError, connect_or_start, wait_until_stopped,
};
use kumikit_shell::ssh::{SshStream, Stderr};
use kumikit_shell::updater::{
    AppUpdater, DetectedInstall, UpdateApplyRequest, local_data_schema, shutdown_local_core_full,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};

/// Generous; only reached if something hangs.
const DEADLINE: Duration = Duration::from_secs(60);

/// The core binary next to this test: built in the core workspace, which shares `target/`.
pub(crate) fn core_bin() -> PathBuf {
    // Tests run from somewhere under the profile directory (`deps/` or `build/…`); the
    // binaries sit in the profile directory itself.
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .skip(1)
        .map(|d| d.join(CORE_BIN))
        .find(|p| p.is_file())
        .unwrap_or_else(|| {
            panic!(
                "no {CORE_BIN} above {}; run `cargo build -p kumikit-core` in the core workspace (the repository root)",
                exe.display()
            )
        })
}

struct Dirs {
    _root: tempfile::TempDir,
    core: LocalCore,
}

fn dirs() -> Dirs {
    // Unix socket paths are limited to about 104 bytes, and the core wants a private
    // directory.
    let root = tempfile::Builder::new()
        .prefix("kks")
        .tempdir_in(short_tmp())
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    #[cfg(unix)]
    let address = root.path().join("s.sock").to_str().unwrap().to_owned();
    #[cfg(windows)]
    let address = format!(
        r"\\.\pipe\kumikit-test-{}",
        root.path().file_name().unwrap().to_str().unwrap()
    );
    let core = LocalCore {
        address,
        core_bin: core_bin(),
        data_dir: Some(root.path().join("data")),
        bundled_plugins: None,
        idle_exit_ms: Some(LOCAL_IDLE_EXIT_MS),
    };
    Dirs { _root: root, core }
}

pub(crate) fn short_tmp() -> PathBuf {
    if cfg!(unix) {
        PathBuf::from("/tmp")
    } else {
        std::env::temp_dir()
    }
}

/// A connection through `kumikit bridge --start`.
struct Conn {
    lines: tokio::io::Lines<BufReader<ChildStdout>>,
    stdin: ChildStdin,
    stderr: Stderr,
}

impl Conn {
    fn new(s: SshStream) -> Self {
        Conn {
            lines: BufReader::new(s.stdout).lines(),
            stdin: s.stdin,
            stderr: s.stderr,
        }
    }

    /// Sends a request and returns its response, skipping notifications.
    async fn call(&mut self, id: u64, method: &str, params: Value) -> Value {
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.stdin
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .unwrap();
        self.stdin.flush().await.unwrap();
        loop {
            let line = self.lines.next_line().await.unwrap().expect("a response");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == id {
                return v;
            }
        }
    }

    /// Whether the core closed the connection.
    async fn closed(&mut self) -> bool {
        loop {
            match self.lines.next_line().await {
                Ok(Some(_)) => continue,
                Ok(None) | Err(_) => return true,
            }
        }
    }
}

async fn hello(stream: SshStream) -> Conn {
    let mut s = Conn::new(stream);
    let r = s
        .call(
            1,
            "core.hello",
            json!({"protocol": PROTOCOL_VERSION.to_string(), "client": {"name": "shell-test", "version": "0"}}),
        )
        .await;
    assert_eq!(r["result"]["protocol"], PROTOCOL_VERSION.to_string(), "{r}");
    s
}

/// Stops the core through the protocol and waits until it has closed the connection.
async fn shutdown(mut s: Conn) {
    let r = s.call(99, "core.shutdown", json!({})).await;
    assert_eq!(r["result"], json!({}), "{r}");
    assert!(s.closed().await, "connection closed");
}

#[tokio::test(flavor = "multi_thread")]
async fn starts_the_core_when_none_answers_then_reuses_it() {
    tokio::time::timeout(DEADLINE, async {
        let d = dirs();
        let stream = connect_or_start(&d.core).await.unwrap();
        let mut first = hello(stream).await;
        let started = first.call(2, "core.stats", json!({})).await;
        // A second window, while the first is open, reaches the same core.
        let stream = connect_or_start(&d.core).await.unwrap();
        let mut second = hello(stream).await;
        let again = second.call(2, "core.stats", json!({})).await;
        assert!(
            again["result"]["uptimeSeconds"].as_u64()
                >= started["result"]["uptimeSeconds"].as_u64(),
            "{started} {again}"
        );
        drop(first);
        shutdown(second).await;
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn two_windows_starting_at_once_share_one_core() {
    tokio::time::timeout(DEADLINE, async {
        let d = dirs();
        let (a, b) = tokio::join!(connect_or_start(&d.core), connect_or_start(&d.core));
        let (a, b) = (a.unwrap(), b.unwrap());
        let a = hello(a).await;
        let mut b = hello(b).await;
        // Both reach the same core: a workspace opened on one is listed on the other.
        let ws = d
            .core
            .data_dir
            .clone()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned();
        b.call(2, "workspace.open", json!({"path": ws})).await;
        let mut a = a;
        let list = a.call(2, "workspace.list", json!({})).await;
        assert_eq!(list["result"]["workspaces"].as_array().unwrap().len(), 1);
        drop(b);
        shutdown(a).await;
    })
    .await
    .unwrap();
}

/// A core that cannot read its data (written by a newer core) says why: the bridge
/// passes its `error` line on as the reason the connection closed.
#[tokio::test(flavor = "multi_thread")]
async fn a_core_refusing_newer_data_says_why() {
    tokio::time::timeout(DEADLINE, async {
        let d = dirs();
        let data = d.core.data_dir.clone().unwrap();
        std::fs::create_dir_all(&data).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        // Data a newer core migrated to schema 999.
        let db = rusqlite::Connection::open(data.join("core.sqlite")).unwrap();
        db.pragma_update(None, "user_version", 999).unwrap();
        drop(db);

        let mut conn = Conn::new(connect_or_start(&d.core).await.unwrap());
        assert!(conn.closed().await);
        let message = conn.stderr.explain_local("closed".into()).await;
        assert!(
            message.contains("newer Kumikit (data schema 999;")
                && message.contains(&data.display().to_string()),
            "{message}"
        );
    })
    .await
    .unwrap();
}

/// A nightly desktop app moves back to an older stable release only when that release
/// reads the data schema the running local core reports.
#[tokio::test(flavor = "multi_thread")]
async fn a_nightly_moves_back_to_stable_when_the_local_data_allows() {
    use std::collections::BTreeMap;

    use kumikit_package::signature::SigningKey;
    use kumikit_registry::fetch::Fetcher;
    use kumikit_registry::release::{
        RELEASE_MANIFEST_FORMAT, ReleaseAsset, ReleaseChannel, ReleaseClient, ReleaseManifest,
        sha256_bytes_hex, sign_manifest,
    };

    tokio::time::timeout(DEADLINE, async {
        let d = dirs();
        let stream = connect_or_start(&d.core).await.unwrap();
        drop(hello(stream).await);
        let data = local_data_schema(&d.core.address).await.unwrap();

        let root = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();
        let app = root.path().join("Kumikit.AppImage");
        std::fs::write(&app, b"nightly").unwrap();
        let payload = b"stable-appimage";
        let asset = root.path().join("Kumikit-v0.2.0-x86_64.AppImage");
        std::fs::write(&asset, payload).unwrap();
        let url = |p: &std::path::Path| {
            let s = p.to_string_lossy().replace('\\', "/");
            if s.starts_with('/') {
                format!("file://{s}")
            } else {
                format!("file:///{s}")
            }
        };
        let updater = |name: &str, readable: u32| {
            let mut desktop = BTreeMap::new();
            desktop.insert(
                "linux-x86_64-appimage".to_owned(),
                ReleaseAsset {
                    url: url(&asset),
                    sha256: sha256_bytes_hex(payload),
                    size: payload.len() as u64,
                    format: "appimage".into(),
                },
            );
            let manifest = ReleaseManifest {
                format: RELEASE_MANIFEST_FORMAT,
                version: "0.2.0".into(),
                tag: "v0.2.0".into(),
                published_at: "2026-12-01T00:00:00Z".into(),
                notes_url: "https://github.com/kumikit/kumikit/releases/tag/v0.2.0".into(),
                notes: None,
                channel: Some(ReleaseChannel::Stable),
                data_schema: Some(readable),
                core: BTreeMap::new(),
                desktop,
            };
            let dir = root.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let (json, sig) = sign_manifest(&manifest, &key).unwrap();
            std::fs::write(dir.join("release.json"), &json).unwrap();
            std::fs::write(dir.join("release.json.sig"), &sig).unwrap();
            let client = ReleaseClient::with_config(
                Fetcher::default(),
                url(&dir.join("release.json")),
                key.public(),
            );
            AppUpdater::with_client(
                &dir.join("client"),
                d.core.address.clone(),
                "0.3.0-nightly.20270105",
                DetectedInstall::AppImage(app.clone()),
                client,
            )
        };
        let back = UpdateApplyRequest {
            version: "0.2.0".into(),
            if_idle: true,
            allow_downgrade: true,
        };

        // The release reads an older schema than the core's data: refused, app untouched.
        let old = updater("old", data - 1);
        let check = old.check(Some(ReleaseChannel::Stable)).await.unwrap();
        assert!(!check.update_available);
        let offer = check.downgrade.unwrap();
        assert!(!offer.allowed);
        assert!(
            offer
                .reason
                .unwrap()
                .contains("past what Kumikit 0.2.0 can read")
        );
        old.download().await.unwrap();
        let err = old.apply(back.clone()).await.unwrap_err();
        assert_eq!(err.code, "conflict", "{}", err.message);
        assert_eq!(std::fs::read(&app).unwrap(), b"nightly");

        // It reads the data: installed over the nightly, after stopping the core.
        let ok = updater("ok", data);
        let check = ok.check(Some(ReleaseChannel::Stable)).await.unwrap();
        let offer = check.downgrade.unwrap();
        assert!(offer.allowed, "{:?}", offer.reason);
        ok.download().await.unwrap();
        let applied = ok.apply(back).await.unwrap();
        assert!(applied.applied, "{}", applied.message);
        assert_eq!(std::fs::read(&app).unwrap(), payload);
        assert!(local_data_schema(&d.core.address).await.is_none());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_missing_core_binary_is_reported() {
    let mut d = dirs();
    d.core.core_bin = d.core.core_bin.with_file_name("no-such-kumikit");
    match connect_or_start(&d.core).await {
        Err(LocalError::MissingBinary(p)) => assert!(p.ends_with("no-such-kumikit")),
        Err(e) => panic!("unexpected error {e}"),
        Ok(_) => panic!("connected without a core"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn desktop_started_core_exits_when_last_client_disconnects() {
    tokio::time::timeout(DEADLINE, async {
        let mut d = dirs();
        d.core.idle_exit_ms = Some(150);
        // On Windows a running program locks its executable, and `wait_until_stopped`
        // counts that lock as a running core. Other tests run cores from the shared
        // target/debug/kumikit.exe at the same time, so this core runs from its own copy.
        if cfg!(windows) {
            let own = d._root.path().join(CORE_BIN);
            std::fs::copy(&d.core.core_bin, &own).unwrap();
            d.core.core_bin = own;
        }
        let stream = connect_or_start(&d.core).await.unwrap();
        let first = hello(stream).await;
        drop(first);
        assert!(
            wait_until_stopped(
                &d.core.address,
                d.core.data_dir.as_deref(),
                Some(&d.core.core_bin),
                Duration::from_secs(5),
            )
            .await,
            "core started by the shell should exit once all clients disconnect"
        );
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_local_core_full_closes_core_and_releases_lock() {
    tokio::time::timeout(DEADLINE, async {
        let d = dirs();
        let stream = connect_or_start(&d.core).await.unwrap();
        let mut ui_conn = hello(stream).await;

        let hook_called = Arc::new(AtomicBool::new(false));
        let hook_flag = Arc::clone(&hook_called);
        let stopped = shutdown_local_core_full(
            &d.core.address,
            true,
            d.core.data_dir.as_deref(),
            Some(&d.core.core_bin),
            move || {
                hook_flag.store(true, Ordering::SeqCst);
            },
        )
        .await
        .unwrap();
        assert!(stopped);
        assert!(hook_called.load(Ordering::SeqCst));

        // The existing UI connection observes EOF and `core.lock` is already free.
        assert!(ui_conn.closed().await);
        let lock_file = std::fs::OpenOptions::new()
            .write(true)
            .open(d.core.data_dir.as_ref().unwrap().join("core.lock"))
            .unwrap();
        lock_file.try_lock().unwrap();
    })
    .await
    .unwrap();
}
