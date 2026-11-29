//! Host-level tests for `kumikit:host@0.3.0` lifetimes and `confirm` with no client
//! attached (`ADR 0040`).

use std::fs;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kumikit_kernel::{Kernel, KernelConfig};
use kumikit_plugin_host::engine::EngineConfig;
use kumikit_plugin_host::lifecycle::{HostConfig, PluginHost};
use kumikit_plugin_host::manager::{Dirs, HostError, Manager};
use kumikit_plugin_host::runtime::{Runtime, WorkspaceRef};
use kumikit_test_plugins::{FILES_MANIFEST, FILES_WASM};
use serde_json::json;

async fn setup(idle_after: Duration) -> (tempfile::TempDir, PluginHost, Arc<Mutex<Instant>>) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Mutex::new(Instant::now()));
    let clock_fn = Arc::clone(&clock);
    let kernel = Kernel::open(KernelConfig::new(dir.path().join("core.db")))
        .await
        .unwrap();
    let dirs = Dirs::new(&dir.path().join("data"));
    let runtime = Arc::new(Runtime::new(EngineConfig::default(), dirs.cache.clone()));
    let manager = Manager::open(kernel, dirs, runtime).await.unwrap();
    let host = PluginHost::open(
        manager,
        HostConfig {
            idle_after,
            now: Arc::new(move || *clock_fn.lock().unwrap()),
            ..HostConfig::default()
        },
    )
    .await;

    let src = dir.path().join("pkg-src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("plugin.toml"), FILES_MANIFEST).unwrap();
    fs::copy(FILES_WASM, src.join("plugin.wasm")).unwrap();
    let kkp = dir.path().join("files.kkp");
    kumikit_package::pack(&src, &kkp).unwrap();

    host.install(&kkp, kumikit_kernel::plugins::PluginSource::File)
        .await
        .unwrap();
    let perms = host
        .manager()
        .get("test.files")
        .unwrap()
        .manifest
        .unwrap()
        .permissions
        .to_grants();
    host.enable("test.files", &perms).await.unwrap();
    (dir, host, clock)
}

#[tokio::test]
async fn open_watch_keeps_instance_loaded_until_closed_or_disabled() {
    let (dir, host, clock) = setup(Duration::from_secs(60)).await;
    let ws_dir = dir.path().join("ws");
    fs::create_dir(&ws_dir).unwrap();
    let ws = host
        .manager()
        .kernel()
        .workspace_open(ws_dir.to_str().unwrap())
        .await
        .unwrap();
    let ws_ref = WorkspaceRef {
        id: ws.id.0.clone(),
        root: ws.root.clone(),
    };

    // Open a watch on the control instance.
    let res = host
        .call_method(
            "test.files",
            "watch",
            &json!({ "path": "", "recursive": true }),
            Some(ws_ref.clone()),
        )
        .await
        .unwrap();
    let wid = res["id"].as_str().unwrap().to_owned();
    assert_eq!(host.instances("test.files"), (true, 0));

    // Advance well past idle_after: the open watch keeps the instance alive.
    let now = {
        let mut c = clock.lock().unwrap();
        *c += Duration::from_secs(600);
        *c
    };
    let dropped = host.unload_idle(now).await;
    assert_eq!(dropped, 0);
    assert_eq!(host.instances("test.files"), (true, 0));

    // Closing the watch lets idle eviction unload the instance.
    host.call_method("test.files", "unwatch", &json!({ "id": wid }), None)
        .await
        .unwrap();
    let now = {
        let mut c = clock.lock().unwrap();
        *c += Duration::from_secs(600);
        *c
    };
    let dropped = host.unload_idle(now).await;
    assert_eq!(dropped, 1);
    assert_eq!(host.instances("test.files"), (false, 0));

    // Re-open a watch, then disable the plugin: instance unloads cleanly and releases handles.
    host.call_method(
        "test.files",
        "watch",
        &json!({ "path": "", "recursive": true }),
        Some(ws_ref),
    )
    .await
    .unwrap();
    assert_eq!(host.instances("test.files"), (true, 0));
    host.disable("test.files").await.unwrap();
    assert_eq!(host.instances("test.files"), (false, 0));
}

#[tokio::test]
async fn confirm_without_client_returns_cancelled() {
    let (_dir, host, _clock) = setup(Duration::from_secs(60)).await;
    let err = host
        .call_method(
            "test.files",
            "confirm",
            &json!({ "summary": "Proceed without client?" }),
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, HostError::Conflict(ref m) if m.contains("no client")),
        "expected cancelled/conflict error, got {err:?}"
    );
}
