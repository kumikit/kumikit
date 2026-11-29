//! End-to-end tests for `kumikit:host@0.3.0`: workspace files (permissions, path escapes,
//! `.gitignore`, ranged reads, writes, watches), plugin topics (workspace filtering) and
//! confirmations outside a turn (`ADR 0040`).

use std::fs;
use std::path::Path;
use std::time::Duration;

use kumikit_test_plugins::{FILES_MANIFEST, FILES_WASM};
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::support::{Client, Core, DEADLINE, Dirs, kkp, plugin_cli};

fn manifest_with_files(level: &str) -> String {
    FILES_MANIFEST.replace("files = \"workspace\"", &format!("files = \"{level}\""))
}

async fn install_files_plugin(dirs: &Dirs, level: &str) {
    let manifest = manifest_with_files(level);
    let wasm = fs::read(FILES_WASM).unwrap();
    let pkg = kkp(
        dirs,
        &format!("files-{level}"),
        &manifest,
        &[("plugin.wasm", &wasm)],
    );
    let (ok, out, err) = plugin_cli(dirs, &["add", pkg.to_str().unwrap(), "--yes"]).await;
    assert!(ok, "{out}{err}");
}

fn err_code(v: &Value) -> &str {
    v["error"]["data"]["code"].as_str().unwrap_or("")
}

#[tokio::test]
async fn files_denied_paths_per_operation() {
    // 1. With `files = "none"`, EVERY files operation is refused with permission_denied.
    let dirs = Dirs::new();
    let ws_path = Path::new(&dirs.workspace()).to_path_buf();
    fs::write(ws_path.join("hello.txt"), "world").unwrap();
    install_files_plugin(&dirs, "none").await;

    let core = Core::start(&dirs).await;
    let mut c = Client::hello(&dirs.address).await;
    let ws_id = c
        .call("workspace.open", json!({ "path": dirs.workspace() }))
        .await["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    for (method, params) in [
        ("test.files/list", json!({ "workspace": ws_id, "path": "" })),
        (
            "test.files/stat",
            json!({ "workspace": ws_id, "path": "hello.txt" }),
        ),
        (
            "test.files/read",
            json!({ "workspace": ws_id, "path": "hello.txt" }),
        ),
        (
            "test.files/watch",
            json!({ "workspace": ws_id, "path": "" }),
        ),
        (
            "test.files/write",
            json!({ "workspace": ws_id, "path": "a.txt", "content": "x" }),
        ),
        (
            "test.files/rename",
            json!({ "workspace": ws_id, "source": "hello.txt", "dest": "b.txt" }),
        ),
        (
            "test.files/remove",
            json!({ "workspace": ws_id, "path": "hello.txt" }),
        ),
        (
            "test.files/create-dir",
            json!({ "workspace": ws_id, "path": "sub" }),
        ),
    ] {
        let r = c.request(method, params).await;
        assert_eq!(
            err_code(&r),
            "permission_denied",
            "{method} with files=none: {r}"
        );
    }
    drop(c);
    core.stop().await;

    // 2. With `files = "read-workspace"`, reads & watch succeed, while ALL writes are refused.
    let dirs = Dirs::new();
    let ws_path = Path::new(&dirs.workspace()).to_path_buf();
    fs::write(ws_path.join("hello.txt"), "world").unwrap();
    install_files_plugin(&dirs, "read-workspace").await;

    let core = Core::start(&dirs).await;
    let mut c = Client::hello(&dirs.address).await;
    let ws_id = c
        .call("workspace.open", json!({ "path": dirs.workspace() }))
        .await["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let listed = c
        .call("test.files/list", json!({ "workspace": ws_id }))
        .await;
    assert_eq!(listed["entries"].as_array().unwrap().len(), 1);
    let st = c
        .call(
            "test.files/stat",
            json!({ "workspace": ws_id, "path": "hello.txt" }),
        )
        .await;
    assert_eq!(st["size"], 5);
    let rd = c
        .call(
            "test.files/read",
            json!({ "workspace": ws_id, "path": "hello.txt" }),
        )
        .await;
    assert_eq!(rd["text"], "world");
    let w = c
        .call("test.files/watch", json!({ "workspace": ws_id }))
        .await;
    let wid = w["id"].as_str().unwrap().to_owned();
    c.call("test.files/unwatch", json!({ "id": wid })).await;

    // Calling files from a core-scoped method (no acting workspace) is also refused.
    let no_ws = c.request("test.files/list-no-ws", json!({})).await;
    assert_eq!(err_code(&no_ws), "permission_denied", "{no_ws}");

    for (method, params) in [
        (
            "test.files/write",
            json!({ "workspace": ws_id, "path": "a.txt", "content": "x" }),
        ),
        (
            "test.files/rename",
            json!({ "workspace": ws_id, "source": "hello.txt", "dest": "b.txt" }),
        ),
        (
            "test.files/remove",
            json!({ "workspace": ws_id, "path": "hello.txt" }),
        ),
        (
            "test.files/create-dir",
            json!({ "workspace": ws_id, "path": "sub" }),
        ),
    ] {
        let r = c.request(method, params).await;
        assert_eq!(
            err_code(&r),
            "permission_denied",
            "{method} with files=read-workspace: {r}"
        );
    }
    drop(c);
    core.stop().await;
}

#[tokio::test]
async fn files_operations_gitignore_and_escapes() {
    let dirs = Dirs::new();
    let ws_path = Path::new(&dirs.workspace()).to_path_buf();
    let outside = dirs.root().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "top-secret").unwrap();

    fs::write(ws_path.join(".gitignore"), "*.log\nignored_dir/\n").unwrap();
    fs::write(ws_path.join("visible.txt"), "0123456789abcdef").unwrap();
    fs::write(ws_path.join("debug.log"), "ignored").unwrap();
    fs::create_dir(ws_path.join("ignored_dir")).unwrap();
    fs::write(ws_path.join("ignored_dir/a.txt"), "in ignored dir").unwrap();

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.join("secret.txt"), ws_path.join("escape_file"))
            .unwrap();
        std::os::unix::fs::symlink(&outside, ws_path.join("escape_dir")).unwrap();
    }

    install_files_plugin(&dirs, "workspace").await;
    let core = Core::start(&dirs).await;
    let mut c = Client::hello(&dirs.address).await;
    let ws_id = c
        .call("workspace.open", json!({ "path": dirs.workspace() }))
        .await["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // `.gitignore` respected vs ignored.
    let res = c
        .call(
            "test.files/list",
            json!({ "workspace": ws_id, "respectGitignore": true, "includeHidden": false }),
        )
        .await;
    let names: Vec<&str> = res["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"visible.txt"), "{names:?}");
    assert!(!names.contains(&"debug.log"), "{names:?}");
    assert!(!names.contains(&"ignored_dir"), "{names:?}");
    assert!(!names.contains(&".gitignore"), "{names:?}");

    let all = c
        .call(
            "test.files/list",
            json!({ "workspace": ws_id, "respectGitignore": false, "includeHidden": true }),
        )
        .await;
    let log_entry = all["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "debug.log")
        .unwrap();
    assert_eq!(log_entry["ignored"], true);

    // Ranged read.
    let r1 = c
        .call(
            "test.files/read",
            json!({ "workspace": ws_id, "path": "visible.txt", "offset": 4, "max": 6 }),
        )
        .await;
    assert_eq!(r1["text"], "456789");
    assert_eq!(r1["totalSize"], 16);
    assert_eq!(r1["eof"], false);

    let r2 = c
        .call(
            "test.files/read",
            json!({ "workspace": ws_id, "path": "visible.txt", "offset": 10, "max": 100 }),
        )
        .await;
    assert_eq!(r2["text"], "abcdef");
    assert_eq!(r2["eof"], true);

    // Create dir, write, rename, remove.
    c.call(
        "test.files/create-dir",
        json!({ "workspace": ws_id, "path": "a/b", "parents": true }),
    )
    .await;
    c.call(
        "test.files/write",
        json!({ "workspace": ws_id, "path": "a/b/note.txt", "content": "hello" }),
    )
    .await;
    c.call(
        "test.files/rename",
        json!({ "workspace": ws_id, "source": "a/b/note.txt", "dest": "a/b/renamed.txt" }),
    )
    .await;
    assert_eq!(
        fs::read_to_string(ws_path.join("a/b/renamed.txt")).unwrap(),
        "hello"
    );
    c.call(
        "test.files/remove",
        json!({ "workspace": ws_id, "path": "a", "recursive": true }),
    )
    .await;
    assert!(!ws_path.join("a").exists());

    // Traversal and absolute paths refused.
    for bad in [
        "../outside/secret.txt",
        "/etc/passwd",
        "a/../../outside/secret.txt",
    ] {
        let r = c
            .request(
                "test.files/read",
                json!({ "workspace": ws_id, "path": bad }),
            )
            .await;
        assert_eq!(err_code(&r), "permission_denied", "read {bad}: {r}");
        let w = c
            .request(
                "test.files/write",
                json!({ "workspace": ws_id, "path": bad, "content": "x" }),
            )
            .await;
        assert_eq!(err_code(&w), "permission_denied", "write {bad}: {w}");
    }

    // Symlink escapes refused on read, write, stat and watch.
    #[cfg(unix)]
    {
        for (method, params) in [
            (
                "test.files/read",
                json!({ "workspace": ws_id, "path": "escape_file" }),
            ),
            (
                "test.files/stat",
                json!({ "workspace": ws_id, "path": "escape_file" }),
            ),
            (
                "test.files/read",
                json!({ "workspace": ws_id, "path": "escape_dir/secret.txt" }),
            ),
            (
                "test.files/write",
                json!({ "workspace": ws_id, "path": "escape_dir/pwn.txt", "content": "no" }),
            ),
            (
                "test.files/write",
                json!({ "workspace": ws_id, "path": "escape_file", "content": "no" }),
            ),
            (
                "test.files/watch",
                json!({ "workspace": ws_id, "path": "escape_dir" }),
            ),
        ] {
            let r = c.request(method, params).await;
            assert_eq!(err_code(&r), "permission_denied", "{method}: {r}");
        }
        assert_eq!(
            fs::read_to_string(outside.join("secret.txt")).unwrap(),
            "top-secret"
        );
        assert!(!outside.join("pwn.txt").exists());
    }

    drop(c);
    core.stop().await;
}

#[tokio::test]
async fn plugin_topics_workspace_filtering_and_live_watch() {
    let dirs = Dirs::new();
    let ws2_dir = dirs.root().join("workspace2");
    fs::create_dir(&ws2_dir).unwrap();
    install_files_plugin(&dirs, "workspace").await;

    let core = Core::start(&dirs).await;
    let mut c = Client::hello(&dirs.address).await;
    let ws1 = c
        .call("workspace.open", json!({ "path": dirs.workspace() }))
        .await["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ws2 = c
        .call(
            "workspace.open",
            json!({ "path": ws2_dir.to_str().unwrap() }),
        )
        .await["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Validation checks on subscribe.
    let bad_after = c
        .request(
            "events.subscribe",
            json!({ "topic": "plugin:test.files/status", "after": 1 }),
        )
        .await;
    assert_eq!(err_code(&bad_after), "invalid_params");
    let bad_scope = c
        .request(
            "events.subscribe",
            json!({ "topic": "plugin:test.files/changes", "after": 0 }),
        )
        .await;
    assert_eq!(err_code(&bad_scope), "invalid_params");
    let bad_topic = c
        .request(
            "events.subscribe",
            json!({ "topic": "plugin:test.files/missing", "after": 0 }),
        )
        .await;
    assert_eq!(err_code(&bad_topic), "not_found");

    // Subscribe to core topic and ws1 topic.
    c.call(
        "events.subscribe",
        json!({ "topic": "plugin:test.files/status", "after": 0 }),
    )
    .await;
    c.call(
        "events.subscribe",
        json!({ "topic": format!("plugin:test.files/changes/{ws1}"), "after": 0 }),
    )
    .await;

    // Publish to ws2 (must NOT be delivered to ws1 subscriber), then ws1, then core status.
    c.call(
        "test.files/publish",
        json!({ "name": "changes", "workspace": ws2, "kind": "custom", "data": { "from": "ws2" } }),
    )
    .await;
    c.call(
        "test.files/publish",
        json!({ "name": "changes", "workspace": ws1, "kind": "custom", "data": { "from": "ws1" } }),
    )
    .await;
    c.call(
        "test.files/publish",
        json!({ "name": "status", "kind": "ready", "data": { "ok": true } }),
    )
    .await;

    let e1 = timeout(DEADLINE, c.event()).await.unwrap();
    let e2 = timeout(DEADLINE, c.event()).await.unwrap();
    let got = [e1, e2];
    assert!(
        got.iter().any(|e| {
            e["topic"] == format!("plugin:test.files/changes/{ws1}")
                && e["kind"] == "plugin.topic"
                && e["data"]["plugin"] == "test.files"
                && e["data"]["kind"] == "custom"
                && e["data"]["data"]["from"] == "ws1"
        }),
        "{got:?}"
    );
    assert!(
        got.iter().any(|e| {
            e["topic"] == "plugin:test.files/status"
                && e["kind"] == "plugin.topic"
                && e["data"]["kind"] == "ready"
                && e["data"]["data"]["ok"] == true
        }),
        "{got:?}"
    );

    // Start a debounced watch forwarded directly to `changes` and write a file on disk.
    let w = c
        .call(
            "test.files/watch",
            json!({ "workspace": ws1, "path": "", "recursive": true, "forward": "changes" }),
        )
        .await;
    let wid = w["id"].as_str().unwrap().to_owned();

    fs::write(Path::new(&dirs.workspace()).join("watched.txt"), "live!").unwrap();

    let change = timeout(Duration::from_secs(10), async {
        loop {
            let ev = c.event().await;
            if ev["topic"] == format!("plugin:test.files/changes/{ws1}")
                && ev["data"]["kind"] == "files.changed"
            {
                let events = ev["data"]["data"]["events"].as_array().unwrap();
                if events.iter().any(|item| item["path"] == "watched.txt") {
                    return ev;
                }
            }
        }
    })
    .await
    .expect("received forwarded file watch event");
    assert_eq!(change["kind"], "plugin.topic");

    c.call("test.files/unwatch", json!({ "id": wid })).await;
    drop(c);
    core.stop().await;
}

#[tokio::test]
async fn confirm_outside_a_turn_answers_and_cancels_on_disconnect() {
    let dirs = Dirs::new();
    install_files_plugin(&dirs, "workspace").await;

    let core = Core::start(&dirs).await;
    let mut c = Client::hello(&dirs.address).await;
    let ws_id = c
        .call("workspace.open", json!({ "path": dirs.workspace() }))
        .await["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    fs::write(Path::new(&dirs.workspace()).join("victim.txt"), "bye").unwrap();

    // 1. Declining confirmation keeps the file intact.
    let req_id = c
        .send_request(
            "test.files/remove",
            json!({ "workspace": ws_id, "path": "victim.txt", "confirm": true }),
        )
        .await;
    let prompt = timeout(DEADLINE, c.next_raw()).await.unwrap();
    assert_eq!(prompt["method"], "confirm.requested", "{prompt}");
    assert_eq!(prompt["params"]["plugin"], "test.files");
    assert_eq!(prompt["params"]["summary"], "Delete victim.txt?");
    let cid = prompt["params"]["id"].as_str().unwrap().to_owned();

    let resp_id = c
        .send_request("confirm.respond", json!({ "id": cid, "confirmed": false }))
        .await;
    let mut got_remove = None;
    let mut got_resp = false;
    while got_remove.is_none() || !got_resp {
        let m = timeout(DEADLINE, c.next_raw()).await.unwrap();
        if m["id"] == req_id {
            got_remove = Some(m);
        } else if m["id"] == resp_id {
            got_resp = true;
        }
    }
    assert_eq!(got_remove.unwrap()["result"]["removed"], false);
    assert!(Path::new(&dirs.workspace()).join("victim.txt").exists());

    // 2. Confirming removes the file.
    let req_id = c
        .send_request(
            "test.files/remove",
            json!({ "workspace": ws_id, "path": "victim.txt", "confirm": true }),
        )
        .await;
    let prompt = timeout(DEADLINE, c.next_raw()).await.unwrap();
    assert_eq!(prompt["method"], "confirm.requested");
    let cid = prompt["params"]["id"].as_str().unwrap().to_owned();
    let resp_id = c
        .send_request("confirm.respond", json!({ "id": cid, "confirmed": true }))
        .await;
    let mut got_remove = None;
    let mut got_resp = false;
    while got_remove.is_none() || !got_resp {
        let m = timeout(DEADLINE, c.next_raw()).await.unwrap();
        if m["id"] == req_id {
            got_remove = Some(m);
        } else if m["id"] == resp_id {
            got_resp = true;
        }
    }
    assert_eq!(got_remove.unwrap()["result"]["removed"], true);
    assert!(!Path::new(&dirs.workspace()).join("victim.txt").exists());

    // 3. Disconnecting while a confirm is pending cancels the guest call cleanly so the
    //    plugin stays responsive for the next connection.
    c.send_request(
        "test.files/confirm",
        json!({ "summary": "Will disconnect" }),
    )
    .await;
    let prompt = timeout(DEADLINE, c.next_raw()).await.unwrap();
    assert_eq!(prompt["method"], "confirm.requested");
    drop(c);

    let mut c2 = Client::hello(&dirs.address).await;
    let listed = timeout(
        DEADLINE,
        c2.call("test.files/list", json!({ "workspace": ws_id })),
    )
    .await
    .unwrap();
    assert!(listed["entries"].is_array());
    drop(c2);
    core.stop().await;
}
