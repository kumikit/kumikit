//! Integration tests for M10 Phase C (`kumikit:host@0.4.0` `pty.open`, `pty.*` protocol
//! methods, `pty:<id>` scrollback reattach, disable cleanup, and remote-access opt-in;
//! ADR 0041).

use crate::support;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use kumikit_protocol::PROTOCOL_VERSION;
use serde_json::{Value, json};
use support::{Client, Core, DEADLINE, Dirs, kkp, ws};
use tokio_tungstenite::tungstenite::Message;

async fn within<F: Future<Output = ()>>(f: F) {
    tokio::time::timeout(DEADLINE, f)
        .await
        .expect("test exceeded its deadline");
}

fn err_code(r: &Value) -> &str {
    r["error"]["data"]["code"].as_str().unwrap_or("")
}

fn test_shell() -> (&'static str, Vec<&'static str>) {
    #[cfg(unix)]
    {
        ("sh", vec!["-s"])
    }
    #[cfg(windows)]
    {
        ("cmd.exe", vec!["/Q"])
    }
}

fn pty_kkp(dirs: &Dirs, name: &str, pty_perms: &str) -> std::path::PathBuf {
    let wasm = std::fs::read(kumikit_test_plugins::PTY_WASM).unwrap();
    let manifest = kumikit_test_plugins::PTY_MANIFEST.replace(
        r#"pty = ["$SHELL", "sh", "cmd.exe"]"#,
        &format!("pty = [{pty_perms}]"),
    );
    kkp(dirs, name, &manifest, &[("plugin.wasm", &wasm)])
}

async fn wait_for_pty_output(client: &mut Client, topic: &str, needle: &str) -> (String, u64) {
    let mut acc = String::new();
    let mut last_seq = 0u64;
    while !acc.contains(needle) {
        let ev = client.notification("events.event").await;
        if ev["topic"].as_str() != Some(topic) {
            continue;
        }
        if let Some(s) = ev["seq"].as_u64() {
            last_seq = s;
        }
        if ev["kind"].as_str() == Some("pty.output")
            && let Some(b64) = ev["data"]["data"].as_str()
        {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .unwrap();
            acc.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    (acc, last_seq)
}

#[tokio::test(flavor = "multi_thread")]
async fn pty_open_write_resize_reattach_and_disable_cleanup() {
    within(async {
        let dirs = Dirs::new();
        let ws_dir = dirs.root().join("project");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let pkg = pty_kkp(&dirs, "pty-ok", r#""$SHELL", "sh", "cmd.exe""#);

        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;
        let ws_id = c
            .call(
                "workspace.open",
                json!({ "path": ws_dir.to_string_lossy() }),
            )
            .await["workspace"]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let installed = c
            .call("plugin.install", json!({ "path": pkg.to_string_lossy() }))
            .await;
        c.call(
            "plugin.enable",
            json!({ "plugin": "test.pty", "grant": installed["plugin"]["requested"] }),
        )
        .await;

        let (shell, args) = test_shell();
        let opened = c
            .call(
                "test.pty/open",
                json!({
                    "workspace": ws_id,
                    "program": shell,
                    "args": args,
                    "cols": 80,
                    "rows": 24,
                    "title": "Integration shell",
                }),
            )
            .await;
        let pty_id = opened["id"].as_str().unwrap().to_owned();
        let topic = format!("pty:{pty_id}");

        // Live PTY is counted in `core.stats.processes` and returned by `pty.list`.
        let stats = c.call("core.stats", json!({})).await;
        assert!(stats["processes"].as_u64().unwrap() >= 1, "{stats}");
        let listed = c.call("pty.list", json!({ "workspace": ws_id })).await;
        assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(listed["sessions"][0]["id"], pty_id);
        assert_eq!(listed["sessions"][0]["title"], "Integration shell");

        // Subscribe, write UTF-8 text, observe output.
        c.call("events.subscribe", json!({ "topic": topic, "after": 0 }))
            .await;
        c.call(
            "pty.write",
            json!({ "id": pty_id, "text": "echo KUMIKIT_PTY_ONE\r\n" }),
        )
        .await;
        let (_, seq1) = wait_for_pty_output(&mut c, &topic, "KUMIKIT_PTY_ONE").await;

        // Resize updates dimensions.
        c.call(
            "pty.resize",
            json!({ "id": pty_id, "cols": 120, "rows": 36 }),
        )
        .await;
        let listed = c.call("pty.list", json!({ "workspace": ws_id })).await;
        assert_eq!(listed["sessions"][0]["cols"], 120);
        assert_eq!(listed["sessions"][0]["rows"], 36);

        // Disconnect client while PTY stays alive, write via a second client with base64
        // `bytes`, and reattach from `seq1` to get only newer output.
        drop(c);
        let mut c2 = Client::hello(&dirs.address).await;
        let b64 = base64::engine::general_purpose::STANDARD.encode("echo KUMIKIT_PTY_TWO\r\n");
        c2.call("pty.write", json!({ "id": pty_id, "bytes": b64 }))
            .await;
        c2.call("events.subscribe", json!({ "topic": topic, "after": seq1 }))
            .await;
        let (reattached, _) = wait_for_pty_output(&mut c2, &topic, "KUMIKIT_PTY_TWO").await;
        assert!(reattached.contains("KUMIKIT_PTY_TWO"));

        // Disabling the owning plugin kills and removes its PTY sessions.
        c2.call("plugin.disable", json!({ "plugin": "test.pty" }))
            .await;
        let after_disable = c2.call("pty.list", json!({})).await;
        assert!(after_disable["sessions"].as_array().unwrap().is_empty());

        core.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pty_denied_without_grant_or_unlisted_program_or_no_workspace() {
    within(async {
        let dirs = Dirs::new();
        let ws_dir = dirs.root().join("project");
        let outside = dirs.root().join("outside");
        std::fs::create_dir_all(&ws_dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        // 1. Plugin with empty `permissions.pty` is refused with permission_denied.
        let pkg_none = pty_kkp(&dirs, "pty-none", "");
        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;
        let ws_id = c
            .call(
                "workspace.open",
                json!({ "path": ws_dir.to_string_lossy() }),
            )
            .await["workspace"]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let installed = c
            .call(
                "plugin.install",
                json!({ "path": pkg_none.to_string_lossy() }),
            )
            .await;
        c.call(
            "plugin.enable",
            json!({ "plugin": "test.pty", "grant": installed["plugin"]["requested"] }),
        )
        .await;

        let (shell, _) = test_shell();
        let denied = c
            .request(
                "test.pty/open",
                json!({ "workspace": ws_id, "program": shell }),
            )
            .await;
        assert_eq!(err_code(&denied), "permission_denied", "{denied}");

        // 2. Replace with grant for `sh`/`cmd.exe` only: unlisted program, no-workspace
        // call, and cwd outside workspace are all denied.
        c.call(
            "plugin.uninstall",
            json!({ "plugin": "test.pty", "deleteData": true }),
        )
        .await;
        let pkg_one = pty_kkp(&dirs, "pty-one", &format!(r#""{shell}""#));
        let installed = c
            .call(
                "plugin.install",
                json!({ "path": pkg_one.to_string_lossy() }),
            )
            .await;
        c.call(
            "plugin.enable",
            json!({ "plugin": "test.pty", "grant": installed["plugin"]["requested"] }),
        )
        .await;

        let unlisted = c
            .request(
                "test.pty/open",
                json!({ "workspace": ws_id, "program": "not-granted-shell" }),
            )
            .await;
        assert_eq!(err_code(&unlisted), "permission_denied", "{unlisted}");

        let no_ws = c
            .request("test.pty/open-no-ws", json!({ "program": shell }))
            .await;
        assert_eq!(err_code(&no_ws), "permission_denied", "{no_ws}");

        let escaped_cwd = c
            .request(
                "test.pty/open",
                json!({
                    "workspace": ws_id,
                    "program": shell,
                    "cwd": outside.to_string_lossy(),
                }),
            )
            .await;
        assert_eq!(err_code(&escaped_cwd), "permission_denied", "{escaped_cwd}");

        core.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pty_refused_over_remote_access_until_enabled() {
    within(async {
        let dirs = Dirs::new();
        let ws_dir = dirs.root().join("project");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let pkg = pty_kkp(&dirs, "pty-remote", r#""$SHELL", "sh", "cmd.exe""#);

        let (core, remote_info) = Core::start_remote(&dirs, &[], false).await;
        let mut local = Client::hello(&dirs.address).await;
        let ws_id = local
            .call(
                "workspace.open",
                json!({ "path": ws_dir.to_string_lossy() }),
            )
            .await["workspace"]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let installed = local
            .call("plugin.install", json!({ "path": pkg.to_string_lossy() }))
            .await;
        local
            .call(
                "plugin.enable",
                json!({ "plugin": "test.pty", "grant": installed["plugin"]["requested"] }),
            )
            .await;
        let (shell, args) = test_shell();
        let pty_id = local
            .call(
                "test.pty/open",
                json!({ "workspace": ws_id, "program": shell, "args": args }),
            )
            .await["id"]
            .as_str()
            .unwrap()
            .to_owned();

        // Pair a remote WebSocket client over TLS.
        let code = local.call("auth.pairing.create", json!({})).await["code"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut rws = ws(&remote_info).await;
        let mut next_id = 0i64;
        let mut rreq = async |method: &str, params: Value| -> Value {
            next_id += 1;
            let id = next_id;
            rws.send(Message::text(
                json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
            ))
            .await
            .unwrap();
            loop {
                match rws.next().await {
                    Some(Ok(Message::Text(t))) => {
                        let v: Value = serde_json::from_str(t.as_str()).unwrap();
                        if v["id"] == id {
                            return v;
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    other => panic!("remote closed unexpectedly: {other:?}"),
                }
            }
        };

        let paired = rreq("auth.pair", json!({ "code": code, "deviceName": "Laptop" })).await;
        assert!(paired.get("result").is_some(), "{paired}");
        let hello = rreq(
            "core.hello",
            json!({ "protocol": PROTOCOL_VERSION.to_string(), "client": { "name": "remote-test", "version": "0" } }),
        )
        .await;
        assert!(hello.get("result").is_some(), "{hello}");

        // By default, remote access refuses every pty.* call and pty:<id> subscribe.
        let cfg = local.call("core.config.get", json!({})).await;
        assert_ne!(cfg["allowRemoteTerminals"], json!(true));
        for (m, p) in [
            ("pty.list", json!({})),
            ("pty.write", json!({ "id": pty_id, "text": "hi\n" })),
            (
                "pty.resize",
                json!({ "id": pty_id, "cols": 90, "rows": 30 }),
            ),
            ("pty.close", json!({ "id": pty_id })),
            (
                "events.subscribe",
                json!({ "topic": format!("pty:{pty_id}"), "after": 0 }),
            ),
        ] {
            let res = rreq(m, p).await;
            assert_eq!(err_code(&res), "permission_denied", "{m}: {res}");
        }

        // Enable `allowRemoteTerminals` without changing `homeDir`.
        let home_before = cfg["homeDir"].clone();
        let updated = local
            .call("core.config.set", json!({ "allowRemoteTerminals": true }))
            .await;
        assert_eq!(updated["allowRemoteTerminals"], json!(true));
        assert_eq!(updated["homeDir"], home_before);

        // Now remote access can list, subscribe, resize, write, and close the PTY.
        let listed = rreq("pty.list", json!({})).await;
        assert_eq!(listed["result"]["sessions"][0]["id"], pty_id, "{listed}");
        let sub = rreq(
            "events.subscribe",
            json!({ "topic": format!("pty:{pty_id}"), "after": 0 }),
        )
        .await;
        assert!(sub.get("result").is_some(), "{sub}");
        let resized = rreq(
            "pty.resize",
            json!({ "id": pty_id, "cols": 90, "rows": 30 }),
        )
        .await;
        assert!(resized.get("result").is_some(), "{resized}");
        let closed = rreq("pty.close", json!({ "id": pty_id })).await;
        assert!(closed.get("result").is_some(), "{closed}");

        // Turning it off again refuses remote pty.list immediately.
        local
            .call("core.config.set", json!({ "allowRemoteTerminals": false }))
            .await;
        let denied_again = rreq("pty.list", json!({})).await;
        assert_eq!(
            err_code(&denied_again),
            "permission_denied",
            "{denied_again}"
        );

        core.stop().await;
    })
    .await;
}
