//! Plugin API 0.6 bus routing (lazy activation, `activate = false`, workspace scoping,
//! default deny) and plugin calls (shared wall deadline, delegated provider routing,
//! default deny for `uses`).

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kumikit_kernel::grants::{Grants, SubscribeGrant, WorkspacesGrant};
use kumikit_kernel::process::SupervisorConfig;
use kumikit_kernel::{Kernel, KernelConfig};
use kumikit_plugin_host::engine::EngineConfig;
use kumikit_plugin_host::lifecycle::{HostConfig, PluginHost};
use kumikit_plugin_host::manager::{Dirs, Manager};
use kumikit_plugin_host::package;
use kumikit_plugin_host::runtime::{Caller, RpcContext, Runtime};
use kumikit_protocol::ErrorCode;
use serde_json::json;

struct Env {
    _tmp: tempfile::TempDir,
    kernel: Kernel,
    host: PluginHost,
}

impl Env {
    async fn new(plugin_call_deadline: Duration) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let fake_dir = Path::new(kumikit_test_plugins::FAKE_ACP_AGENT)
            .parent()
            .unwrap()
            .to_path_buf();
        let path_env = std::env::join_paths(std::iter::once(fake_dir).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap_or_else(|_| OsString::new());
        let mut env = vec![(OsString::from("PATH"), path_env)];
        for k in ["HOME", "USERPROFILE", "SYSTEMROOT", "TEMP", "TMP"] {
            if let Some(v) = std::env::var_os(k) {
                env.push((k.into(), v));
            }
        }
        let kernel = Kernel::open(KernelConfig {
            supervisor: SupervisorConfig {
                env,
                kill_grace: Duration::from_secs(2),
                login_shell: false,
                login_shell_timeout: Duration::from_secs(10),
            },
            ..KernelConfig::new(data.join("core.sqlite"))
        })
        .await
        .unwrap();
        let dirs = Dirs::new(&data);
        let runtime = Arc::new(Runtime::new(EngineConfig::default(), dirs.cache.clone()));
        let manager = Manager::open(kernel.clone(), dirs, runtime).await.unwrap();
        let host = PluginHost::open(
            manager,
            HostConfig {
                plugin_call_deadline,
                ..HostConfig::default()
            },
        )
        .await;
        Env {
            _tmp: tmp,
            kernel,
            host,
        }
    }

    async fn install_enabled(
        &self,
        name: &str,
        manifest: &str,
        files: &[(&str, &[u8])],
        grants: Grants,
    ) {
        let src = self._tmp.path().join(format!("{name}-src"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("plugin.toml"), manifest).unwrap();
        for (p, data) in files {
            let full = src.join(p);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(full, data).unwrap();
        }
        let kkp = self._tmp.path().join(format!("{name}.kkp"));
        package::pack(&src, &kkp).unwrap();
        let view = self
            .host
            .install(&kkp, kumikit_kernel::plugins::PluginSource::File)
            .await
            .unwrap();
        self.host.enable(&view.record.id, &grants).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bus_lazy_activation_and_activate_false_behave_as_specified() {
    let e = Env::new(Duration::from_secs(10)).await;
    let client_wasm = std::fs::read(kumikit_test_plugins::CLIENT_WASM).unwrap();

    // Subscriber A: activate = false (must NOT start when idle).
    let manifest_passive = r#"
id = "test.sub-passive"
name = "Passive subscriber"
version = "0.1.0"
kind = ["integration"]
api = "^0.6"
[runtime]
wasm = "plugin.wasm"
[permissions]
subscribe = [{ topic = "plugin:test.pub/pings", activate = false }]
"#;
    e.install_enabled(
        "sub-passive",
        manifest_passive,
        &[("plugin.wasm", &client_wasm)],
        Grants {
            subscribe: [SubscribeGrant {
                topic: "plugin:test.pub/pings".into(),
                activate: false,
            }]
            .into_iter()
            .collect(),
            ..Grants::default()
        },
    )
    .await;

    // Subscriber B: activate = true (default; wakes on first matching publish).
    let manifest_active = r#"
id = "test.sub-active"
name = "Active subscriber"
version = "0.1.0"
kind = ["integration"]
api = "^0.6"
[runtime]
wasm = "plugin.wasm"
[permissions]
subscribe = [{ topic = "plugin:test.pub/pings", activate = true }]
[contributes]
commands = [{ id = "follow", title = "Follow" }]
"#;
    e.install_enabled(
        "sub-active",
        manifest_active,
        &[("plugin.wasm", &client_wasm)],
        Grants {
            subscribe: [SubscribeGrant {
                topic: "plugin:test.pub/pings".into(),
                activate: true,
            }]
            .into_iter()
            .collect(),
            ..Grants::default()
        },
    )
    .await;

    // Neither plugin is instantiated yet (lazy by default).
    assert_eq!(e.host.instances("test.sub-passive"), (false, 0));
    assert_eq!(e.host.instances("test.sub-active"), (false, 0));

    // Publish one event on `plugin:test.pub/pings`.
    e.kernel
        .bus_publish(
            "plugin:test.pub/pings".into(),
            None,
            "test.pub".into(),
            "ping".into(),
            None,
            r#"{"n":1}"#.into(),
        )
        .await
        .unwrap();

    // Wait briefly (polling the router state, not sleeping for timing) for active subscriber.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if e.host.instances("test.sub-active").0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "active subscriber was not woken by bus publish"
        );
        tokio::task::yield_now().await;
    }

    // Active subscriber was started AND received the event; passive stayed unloaded.
    assert_eq!(e.host.instances("test.sub-passive"), (false, 0));
    let (msg, _) = e
        .host
        .run_command(
            "test.sub-active",
            "follow",
            &json!({ "topic": "plugin:test.pub/pings", "drain": true }),
            None,
        )
        .await
        .unwrap();
    let kinds: Vec<String> = serde_json::from_str(msg.as_deref().unwrap()).unwrap();
    assert_eq!(kinds, vec!["ping".to_owned()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_wall_deadline_cancels_hanging_callee_and_returns_limit() {
    let e = Env::new(Duration::from_millis(150)).await;
    let probe_wasm = std::fs::read(kumikit_test_plugins::PROBE_WASM).unwrap();
    let limits_wasm = std::fs::read(kumikit_test_plugins::LIMITS_WASM).unwrap();
    let usage_wasm = std::fs::read(kumikit_test_plugins::USAGE_WASM).unwrap();
    let usage_manifest =
        std::fs::read_to_string(Path::new(kumikit_test_plugins::USAGE_DIR).join("plugin.toml"))
            .unwrap();

    let backend_manifest = r#"
id = "test.backend"
name = "Backend"
version = "0.1.0"
kind = ["provider"]
api = "^0.6"
[runtime]
wasm = "plugin.wasm"
[contributes]
provider-backends = [{ key = "probe-backend", schema = "entry.schema.json" }]
"#;
    let schema = r#"{ "type": "object", "properties": { "env": { "type": "object" } } }"#;
    e.install_enabled(
        "backend",
        backend_manifest,
        &[
            ("plugin.wasm", &probe_wasm),
            ("entry.schema.json", schema.as_bytes()),
        ],
        Grants::default(),
    )
    .await;

    let hang_manifest = r#"
id = "test.hang"
name = "Hang"
version = "0.1.0"
kind = ["provider"]
api = "^0.6"
[runtime]
wasm = "plugin.wasm"
[permissions]
spawn = ["fake-acp-agent"]
[contributes]
contracts = [{ id = "kumikit.usage@1", topics = [], methods = ["read-limits"] }]
providers = [{ id = "hang", name = "Hang", probe-backend = { env = { LIMITS = "hang" } } }]
"#;
    e.install_enabled(
        "hang",
        hang_manifest,
        &[("plugin.wasm", &limits_wasm)],
        Grants {
            spawn: ["fake-acp-agent".into()].into_iter().collect(),
            ..Grants::default()
        },
    )
    .await;

    e.install_enabled(
        "usage",
        &usage_manifest,
        &[("plugin.wasm", &usage_wasm)],
        Grants {
            uses: ["kumikit.usage@1".into()].into_iter().collect(),
            ..Grants::default()
        },
    )
    .await;

    // Client calls `kumikit.usage/kumikit.usage@1/refresh` -> `plugins.call` -> `test.hang/hang`,
    // which spawns `fake-acp-agent hang` and blocks. The shared 150 ms wall deadline cancels it.
    let err = e
        .host
        .call_contract_method(
            "kumikit.usage",
            "kumikit.usage@1",
            "refresh",
            &json!({ "provider": "test.hang/hang" }),
            RpcContext {
                caller: Caller::Client,
                workspace: None,
                thread: None,
                provider: None,
            },
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err.code(),
            ErrorCode::InvalidParams | ErrorCode::PluginFailed
        ),
        "expected wall-deadline error, got: {err:?}"
    );

    // Wait briefly for the spawned cleanup task to kill the child process.
    let cleanup_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !e.kernel.supervisor().processes().is_empty() {
        assert!(
            tokio::time::Instant::now() < cleanup_deadline,
            "hanging callee child process was not cleaned up"
        );
        tokio::task::yield_now().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_through_a_trapping_or_invalid_provider_fails_cleanly() {
    let e = Env::new(Duration::from_secs(30)).await;
    let probe_wasm = std::fs::read(kumikit_test_plugins::PROBE_WASM).unwrap();
    let limits_wasm = std::fs::read(kumikit_test_plugins::LIMITS_WASM).unwrap();
    let usage_wasm = std::fs::read(kumikit_test_plugins::USAGE_WASM).unwrap();
    let usage_manifest =
        std::fs::read_to_string(Path::new(kumikit_test_plugins::USAGE_DIR).join("plugin.toml"))
            .unwrap();
    let backend_manifest = r#"
id = "test.backend"
name = "Backend"
version = "0.1.0"
kind = ["provider"]
api = "^0.6"
[runtime]
wasm = "plugin.wasm"
[contributes]
provider-backends = [{ key = "probe-backend", schema = "entry.schema.json" }]
"#;
    let schema = r#"{ "type": "object", "properties": { "env": { "type": "object" } } }"#;
    e.install_enabled(
        "backend",
        backend_manifest,
        &[
            ("plugin.wasm", &probe_wasm),
            ("entry.schema.json", schema.as_bytes()),
        ],
        Grants::default(),
    )
    .await;
    let fault_manifest = r#"
id = "test.limits-fault"
name = "Faulting limits"
version = "0.1.0"
kind = ["provider"]
api = "^0.6"
[runtime]
wasm = "plugin.wasm"
[permissions]
spawn = ["fake-acp-agent"]
[contributes]
contracts = [{ id = "kumikit.usage@1", topics = [], methods = ["read-limits"] }]
providers = [
  { id = "invalid", name = "Invalid", probe-backend = { env = { LIMITS = "invalid" } } },
  { id = "trap", name = "Trap", probe-backend = { env = { LIMITS = "trap" } } },
]
"#;
    e.install_enabled(
        "limits-fault",
        fault_manifest,
        &[("plugin.wasm", &limits_wasm)],
        Grants {
            spawn: ["fake-acp-agent".into()].into_iter().collect(),
            ..Grants::default()
        },
    )
    .await;
    e.install_enabled(
        "usage",
        &usage_manifest,
        &[("plugin.wasm", &usage_wasm)],
        Grants {
            uses: ["kumikit.usage@1".into()].into_iter().collect(),
            ..Grants::default()
        },
    )
    .await;
    async fn refresh(
        host: &kumikit_plugin_host::lifecycle::PluginHost,
        provider: &str,
    ) -> Result<serde_json::Value, kumikit_plugin_host::manager::HostError> {
        let params = json!({ "provider": provider });
        let ctx = RpcContext {
            caller: Caller::Client,
            workspace: None,
            thread: None,
            provider: None,
        };
        host.call_contract_method(
            "kumikit.usage",
            "kumikit.usage@1",
            "refresh",
            &params,
            ctx,
            None,
        )
        .await
    }

    // An invalid snapshot is refused and is not a plugin failure.
    refresh(&e.host, "test.limits-fault/invalid")
        .await
        .unwrap_err();
    assert!(e.host.failure("test.limits-fault").is_none());

    // A trap fails the call, records the failure, and leaves no instance behind.
    refresh(&e.host, "test.limits-fault/trap")
        .await
        .unwrap_err();
    let failure = e
        .host
        .failure("test.limits-fault")
        .expect("a trapping provider records a plugin failure");
    assert!(failure.retry_in.is_some());
    assert_eq!(e.host.instances("test.limits-fault"), (false, 0));
    assert!(
        e.kernel
            .bus_current("contract:kumikit.usage@1/limits", None)
            .await
            .unwrap()
            .is_empty(),
        "nothing is published for a failed refresh"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn default_deny_refuses_uses_and_kernel_subscribe_without_grants() {
    let e = Env::new(Duration::from_secs(10)).await;
    let usage_wasm = std::fs::read(kumikit_test_plugins::USAGE_WASM).unwrap();
    let usage_manifest =
        std::fs::read_to_string(Path::new(kumikit_test_plugins::USAGE_DIR).join("plugin.toml"))
            .unwrap()
            .replace("uses = [\"kumikit.usage@1\"]", "uses = []");

    // Enable `kumikit.usage` WITHOUT `uses = ["kumikit.usage@1"]`!
    e.install_enabled(
        "usage-denied",
        &usage_manifest,
        &[("plugin.wasm", &usage_wasm)],
        Grants::default(),
    )
    .await;

    // Calling `refresh` calls `plugins.call`, which MUST fail with permission_denied.
    let err = e
        .host
        .call_contract_method(
            "kumikit.usage",
            "kumikit.usage@1",
            "refresh",
            &json!({ "provider": "test.probe/probe" }),
            RpcContext {
                caller: Caller::Client,
                workspace: None,
                thread: None,
                provider: None,
            },
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::PermissionDenied, "{err:?}");

    // Installing a plugin subscribing to a `kernel:` topic with `workspaces = "none"` is refused.
    let kernel_sub_no_ws = r#"
id = "test.kernel-no-ws"
name = "Kernel sub no ws"
version = "0.1.0"
kind = ["integration"]
api = "^0.6"
[runtime]
wasm = "plugin.wasm"
[permissions]
subscribe = [{ topic = "kernel:turn.finished" }]
workspaces = "none"
"#;
    let src = e._tmp.path().join("kernel-no-ws-src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("plugin.toml"), kernel_sub_no_ws).unwrap();
    std::fs::write(src.join("plugin.wasm"), &usage_wasm).unwrap();
    let kkp = e._tmp.path().join("kernel-no-ws.kkp");
    package::pack(&src, &kkp).unwrap();
    let err = e
        .host
        .install(&kkp, kumikit_kernel::plugins::PluginSource::File)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("workspaces"),
        "kernel: subscribe without workspaces must be refused: {err}"
    );
    let _ = Arc::new(WorkspacesGrant::None);
}
