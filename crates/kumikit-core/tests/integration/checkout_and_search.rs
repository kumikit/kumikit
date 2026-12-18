//! End-to-end tests for checkout context (`thread` on workspace-scoped plugin calls and
//! `command.run`) and `kumikit:host/search` (`search.text`, `search.names`, denied path;
//! ADR 0050).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use kumikit_test_plugins::{FILES_MANIFEST, FILES_WASM};
use serde_json::{Value, json};

use crate::support::{Client, Core, Dirs, kkp, plugin_cli};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .args(args)
        .output()
        .expect("git should be installed for tests");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn manifest_with_files(level: &str) -> String {
    FILES_MANIFEST.replace("files = \"workspace\"", &format!("files = \"{level}\""))
}

async fn install_files_plugin(dirs: &Dirs, level: &str) {
    let manifest = manifest_with_files(level);
    let wasm = fs::read(FILES_WASM).unwrap();
    let pkg = kkp(
        dirs,
        &format!("files-v5-{level}"),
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
async fn checkout_context_routes_plugin_methods_commands_and_search_to_worktree() {
    let dirs = Dirs::new();
    let main_repo = PathBuf::from(dirs.workspace());
    git(&main_repo, &["init", "-b", "main"]);
    git(&main_repo, &["config", "user.name", "Test"]);
    git(&main_repo, &["config", "user.email", "test@example.com"]);
    fs::write(main_repo.join("shared.txt"), "main-only-token\n").unwrap();
    git(&main_repo, &["add", "shared.txt"]);
    git(&main_repo, &["commit", "-m", "initial"]);

    let other_ws_dir = dirs.root().join("other-ws");
    fs::create_dir_all(&other_ws_dir).unwrap();

    install_files_plugin(&dirs, "read-workspace").await;

    let core = Core::start(&dirs).await;
    let mut c = Client::hello(&dirs.address).await;

    // Configure kumikit home inside the temp dir so worktrees stay isolated.
    let home = dirs.root().join("kk-home");
    c.call(
        "core.config.set",
        json!({ "homeDir": home.to_str().unwrap() }),
    )
    .await;

    let ws_main = c
        .call("workspace.open", json!({ "path": dirs.workspace() }))
        .await["workspace"]
        .clone();
    let ws_id = ws_main["id"].as_str().unwrap().to_owned();
    let ws_root = ws_main["root"].as_str().unwrap().to_owned();

    let ws_other = c
        .call(
            "workspace.open",
            json!({ "path": other_ws_dir.to_str().unwrap() }),
        )
        .await["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Create a linked worktree with distinct content.
    let wt = c
        .call(
            "workspace.git.worktreeCreate",
            json!({ "workspace": ws_id, "branch": "feat/ctx", "baseBranch": "main" }),
        )
        .await;
    let wt_path = wt["path"].as_str().unwrap().to_owned();
    fs::write(
        Path::new(&wt_path).join("shared.txt"),
        "worktree-only-token\n",
    )
    .unwrap();
    fs::write(
        Path::new(&wt_path).join("wt_unique_file.rs"),
        "fn wt() {}\n",
    )
    .unwrap();

    // Seed a provider so thread.create works, or create a thread with provider via probe?
    // Wait: let's check if probe is needed; let's install probe or check if a thread needs
    // a provider — `thread.create` requires an enabled provider. Install `test.probe`!
    let probe_wasm = fs::read(kumikit_test_plugins::PROBE_WASM).unwrap();
    let probe_pkg = kkp(
        &dirs,
        "probe-ctx",
        crate::support::PROBE_MANIFEST,
        &[("plugin.wasm", &probe_wasm)],
    );
    let installed = c
        .call(
            "plugin.install",
            json!({ "path": probe_pkg.to_str().unwrap() }),
        )
        .await["plugin"]
        .clone();
    c.call(
        "plugin.enable",
        json!({ "plugin": installed["id"], "grant": installed["requested"] }),
    )
    .await;

    let thread_wt = c
        .call(
            "thread.create",
            json!({
                "workspace": ws_id,
                "title": "worktree thread",
                "worktreePath": wt_path,
            }),
        )
        .await["thread"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let thread_other = c
        .call(
            "thread.create",
            json!({
                "workspace": ws_other,
                "title": "other workspace thread",
            }),
        )
        .await["thread"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 1. Without `thread`, plugin sees the main workspace root.
    let root_main = c
        .call("test.files/root", json!({ "workspace": ws_id }))
        .await;
    assert_eq!(root_main["root"].as_str().unwrap(), ws_root);

    // 2. With `thread`, plugin sees the worktree root in call-context, files, search, and command.run.
    let root_wt = c
        .call(
            "test.files/root",
            json!({ "workspace": ws_id, "thread": thread_wt }),
        )
        .await;
    assert_eq!(root_wt["root"].as_str().unwrap(), wt_path);

    let cmd_wt = c
        .call(
            "command.run",
            json!({
                "plugin": "test.files",
                "command": "root-cmd",
                "workspace": ws_id,
                "thread": thread_wt,
            }),
        )
        .await;
    assert_eq!(cmd_wt["message"].as_str().unwrap(), wt_path);

    let read_wt = c
        .call(
            "test.files/read",
            json!({ "workspace": ws_id, "thread": thread_wt, "path": "shared.txt" }),
        )
        .await;
    assert_eq!(read_wt["text"].as_str().unwrap(), "worktree-only-token\n");

    // 3. `search.text` and `search.names` act in the worktree checkout.
    let text_wt = c
        .call(
            "test.files/search-text",
            json!({
                "workspace": ws_id,
                "thread": thread_wt,
                "query": "worktree-only-token",
            }),
        )
        .await;
    assert_eq!(text_wt["matches"].as_array().unwrap().len(), 1);
    assert_eq!(text_wt["matches"][0]["path"], "shared.txt");
    assert_eq!(text_wt["matches"][0]["line"], 1);
    assert_eq!(text_wt["matches"][0]["column"], 1);

    let text_main_miss = c
        .call(
            "test.files/search-text",
            json!({
                "workspace": ws_id,
                "query": "worktree-only-token",
            }),
        )
        .await;
    assert!(text_main_miss["matches"].as_array().unwrap().is_empty());

    let names_wt = c
        .call(
            "test.files/search-names",
            json!({
                "workspace": ws_id,
                "thread": thread_wt,
                "query": "wt_unique",
                "max": 10,
            }),
        )
        .await;
    assert_eq!(names_wt["paths"], json!(["wt_unique_file.rs"]));

    // 4. Thread from another workspace is refused with invalid_params.
    let cross = c
        .request(
            "test.files/root",
            json!({ "workspace": ws_id, "thread": thread_other }),
        )
        .await;
    assert_eq!(
        err_code(&cross),
        "invalid_params",
        "cross-ws method: {cross}"
    );

    let cross_cmd = c
        .request(
            "command.run",
            json!({
                "plugin": "test.files",
                "command": "root-cmd",
                "workspace": ws_id,
                "thread": thread_other,
            }),
        )
        .await;
    assert_eq!(
        err_code(&cross_cmd),
        "invalid_params",
        "cross-ws command: {cross_cmd}"
    );

    // 5. Path escape from the worktree root is refused with permission_denied.
    let escape = c
        .request(
            "test.files/search-text",
            json!({
                "workspace": ws_id,
                "thread": thread_wt,
                "path": "../",
                "query": "x",
            }),
        )
        .await;
    assert_eq!(
        err_code(&escape),
        "permission_denied",
        "escape from worktree: {escape}"
    );

    drop(c);
    core.stop().await;
}

#[tokio::test]
async fn search_denied_without_files_permission() {
    let dirs = Dirs::new();
    fs::write(Path::new(&dirs.workspace()).join("a.txt"), "hello\n").unwrap();
    install_files_plugin(&dirs, "none").await;

    let core = Core::start(&dirs).await;
    let mut c = Client::hello(&dirs.address).await;
    let ws_id = c
        .call("workspace.open", json!({ "path": dirs.workspace() }))
        .await["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let r_text = c
        .request(
            "test.files/search-text",
            json!({ "workspace": ws_id, "query": "hello" }),
        )
        .await;
    assert_eq!(
        err_code(&r_text),
        "permission_denied",
        "search.text without files grant: {r_text}"
    );

    let r_names = c
        .request(
            "test.files/search-names",
            json!({ "workspace": ws_id, "query": "a", "max": 10 }),
        )
        .await;
    assert_eq!(
        err_code(&r_names),
        "permission_denied",
        "search.names without files grant: {r_names}"
    );

    drop(c);
    core.stop().await;
}
