//! The plugin authoring loop (ADR 0049; `docs/spec/10-distribution.md#local-packages`):
//! `kumikit plugin check`, `add <folder> --replace`, `plugin.logs` and `kumikit plugin
//! logs`, and UI plugins routed to the client plugin store.

// Integration-test crate: clippy's allow-*-in-tests does not cover helper functions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{Value, json};
use support::{Client, Core, DEADLINE, Dirs, PROBE_MANIFEST, install, kkp};

async fn within<F: Future<Output = ()>>(f: F) {
    tokio::time::timeout(DEADLINE, f)
        .await
        .expect("test exceeded its deadline");
}

struct Run {
    ok: bool,
    out: String,
}

/// `kumikit plugin <args>` for this test's core, with the client data directory in the
/// test's root and no terminal.
async fn kumikit(dirs: &Dirs, args: &[&OsStr]) -> Run {
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_kumikit"))
        .arg("plugin")
        .args(args)
        .arg("--socket")
        .arg(&dirs.address)
        .arg("--data-dir")
        .arg(dirs.data())
        .env("KUMIKIT_CLIENT_DATA_DIR", dirs.root().join("client"))
        .env("KUMIKIT_BUNDLED_UI_PLUGINS", dirs.root().join("bundled-ui"))
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    Run {
        ok: out.status.success(),
        out: format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    }
}

async fn cli(dirs: &Dirs, args: &[&str]) -> Run {
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    kumikit(dirs, &args).await
}

/// The probe as an unpacked folder, with `manifest`.
fn probe_folder(dirs: &Dirs, manifest: &str) -> PathBuf {
    let dir = dirs.root().join("probe-folder");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
    std::fs::copy(kumikit_test_plugins::PROBE_WASM, dir.join("plugin.wasm")).unwrap();
    dir
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_is_installed_and_replaced_in_place_keeping_data_and_grant() {
    within(async {
        let dirs = Dirs::new();
        let folder = probe_folder(&dirs, PROBE_MANIFEST);
        let r = cli(&dirs, &["add", path(&folder), "--yes"]).await;
        assert!(r.ok, "{}", r.out);
        assert!(r.out.contains("Enabled test.probe."), "{}", r.out);
        assert!(r.out.contains("not signed"), "{}", r.out);

        let r = cli(&dirs, &["add", path(&folder), "--yes"]).await;
        assert!(r.ok, "{}", r.out);
        assert!(r.out.contains("Add --replace"), "{}", r.out);

        let data = dirs.data().join("plugin-data/test.probe");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("kept"), "yes").unwrap();

        // The same version again, from a running core: it stays enabled.
        let core = Core::start(&dirs).await;
        let mut watcher = Client::hello(&dirs.address).await;
        let r = cli(&dirs, &["add", path(&folder), "--replace"]).await;
        assert!(r.ok, "{}", r.out);
        assert!(r.out.contains("stays enabled"), "{}", r.out);
        watcher.notification("core.pluginsChanged").await;
        let list = watcher.call("plugin.list", json!({})).await;
        assert_eq!(list["plugins"][0]["state"], "enabled", "{list}");
        assert_eq!(list["plugins"][0]["source"], "file");

        // Wider permissions wait for a new grant; without a terminal or --yes, none.
        let wider = PROBE_MANIFEST.replace(
            "spawn = [\"fake-acp-agent\"]",
            "spawn = [\"fake-acp-agent\"]\nnetwork = [\"api.example.com\"]",
        );
        let folder = probe_folder(
            &dirs,
            &wider.replace("version = \"0.1.0\"", "version = \"0.2.0\""),
        );
        let r = cli(&dirs, &["add", path(&folder), "--replace"]).await;
        assert!(r.ok, "{}", r.out);
        assert!(r.out.contains("asks for more permissions"), "{}", r.out);
        assert!(
            r.out.contains("can connect to api.example.com"),
            "{}",
            r.out
        );
        assert!(r.out.contains("installed but not enabled"), "{}", r.out);
        let list = watcher.call("plugin.list", json!({})).await;
        assert_eq!(list["plugins"][0]["version"], "0.2.0");
        assert_ne!(list["plugins"][0]["state"], "enabled", "{list}");
        assert!(list["plugins"][0].get("granted").is_none(), "{list}");

        let r = cli(&dirs, &["add", path(&folder), "--replace", "--yes"]).await;
        assert!(r.ok, "{}", r.out);
        assert!(r.out.contains("Enabled test.probe."), "{}", r.out);
        assert_eq!(std::fs::read_to_string(data.join("kept")).unwrap(), "yes");
        assert!(
            !dirs.data().join("plugins/test.probe/0.1.0").exists(),
            "the old version's files are gone"
        );
        core.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn replace_refuses_bundled_plugins_and_registry_installs() {
    within(async {
        let dirs = Dirs::new();
        let bundle = dirs.root().join("bundle");
        std::fs::create_dir_all(&bundle).unwrap();
        // Asking for nothing, it is enabled when seeded, which is announced.
        let bare = PROBE_MANIFEST.replace("spawn = [\"fake-acp-agent\"]", "");
        let wasm = std::fs::read(kumikit_test_plugins::PROBE_WASM).unwrap();
        let package = kkp(&dirs, "bare-probe", &bare, &[("plugin.wasm", &wasm)]);
        std::fs::copy(package, bundle.join("probe.kkp")).unwrap();
        let args = [OsStr::new("--bundled-plugins"), bundle.as_os_str()];
        let (core, _) = Core::start_with_args(&dirs, None, &args).await;
        let mut c = Client::hello(&dirs.address).await;
        // Seeding runs after `ready`.
        loop {
            let list = c.call("plugin.list", json!({})).await;
            if list["plugins"][0]["id"] == "test.probe" {
                break;
            }
            c.notification("core.pluginsChanged").await;
        }
        let folder = probe_folder(&dirs, &bare);
        let r = c
            .request(
                "plugin.install",
                json!({ "path": path(&folder), "replace": true }),
            )
            .await;
        assert_eq!(r["error"]["data"]["code"], "conflict", "{r}");
        assert!(
            r["error"]["message"].as_str().unwrap().contains("bundled"),
            "{r}"
        );
        let r = c
            .request(
                "plugin.install",
                json!({ "registry": { "id": "test.probe" }, "replace": true }),
            )
            .await;
        assert_eq!(r["error"]["data"]["code"], "invalid_params", "{r}");
        core.stop().await;
    })
    .await;
}

fn probe_with_methods(dirs: &Dirs) -> PathBuf {
    let manifest = PROBE_MANIFEST.replace(
        "[contributes]",
        "[contributes]\nmethods = [{ name = \"cwd-core\" }]",
    );
    let wasm = std::fs::read(kumikit_test_plugins::PROBE_WASM).unwrap();
    kkp(dirs, "probe-methods", &manifest, &[("plugin.wasm", &wasm)])
}

#[tokio::test(flavor = "multi_thread")]
async fn logs_keep_a_plugins_denials_and_the_cli_shows_them() {
    within(async {
        let dirs = Dirs::new();
        let r = cli(&dirs, &["logs", "test.probe"]).await;
        assert!(!r.ok);
        assert!(r.out.contains("no core is running"), "{}", r.out);

        let bin = Path::new(kumikit_test_plugins::FAKE_ACP_AGENT)
            .parent()
            .unwrap()
            .to_owned();
        let (core, _) = Core::start_with_path(&dirs, Some(&bin)).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &probe_with_methods(&dirs)).await;
        let none = c
            .call("plugin.logs", json!({ "plugin": "test.probe" }))
            .await;
        assert_eq!(none, json!({ "lines": [], "truncated": false }));

        // A core method acts for no workspace, so its spawn is refused.
        let r = c.request("test.probe/cwd-core", json!({})).await;
        assert_eq!(r["error"]["data"]["code"], "permission_denied", "{r}");
        let logs = c
            .call("plugin.logs", json!({ "plugin": "test.probe" }))
            .await;
        let lines = logs["lines"].as_array().unwrap();
        let denial = lines
            .iter()
            .find(|l| l["message"].as_str().unwrap().contains("permission denied"))
            .unwrap_or_else(|| panic!("no denial in {logs}"));
        assert_eq!(denial["level"], "warn");
        let one = c
            .call("plugin.logs", json!({ "plugin": "test.probe", "limit": 1 }))
            .await;
        assert_eq!(one["lines"].as_array().unwrap().len(), 1);

        let r = c
            .request("plugin.logs", json!({ "plugin": "test.nobody" }))
            .await;
        assert_eq!(r["error"]["data"]["code"], "not_found", "{r}");

        let r = cli(&dirs, &["logs", "test.probe"]).await;
        assert!(r.ok, "{}", r.out);
        assert!(r.out.contains("WARN"), "{}", r.out);
        assert!(
            r.out.contains("permission denied (process.spawn)"),
            "{}",
            r.out
        );

        // Removing the plugin drops its lines.
        c.call("plugin.uninstall", json!({ "plugin": "test.probe" }))
            .await;
        install(&mut c, &probe_with_methods(&dirs)).await;
        let fresh = c
            .call("plugin.logs", json!({ "plugin": "test.probe" }))
            .await;
        assert_eq!(fresh["lines"], json!([]));
        core.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn check_reports_every_problem_and_passes_a_good_folder() {
    within(async {
        let dirs = Dirs::new();
        let manifest = PROBE_MANIFEST.replace("test.probe", "local.probe");
        let folder = probe_folder(&dirs, &manifest);
        let r = cli(&dirs, &["check", path(&folder)]).await;
        assert!(r.ok, "{}", r.out);
        assert!(r.out.contains("local.probe 0.1.0: core plugin"), "{}", r.out);
        assert!(r.out.contains("registries do not accept them"), "{}", r.out);

        let broken = manifest
            .replace("version = \"0.1.0\"", "version = \"one\"")
            .replace("plugin.wasm", "missing.wasm");
        let folder = probe_folder(&dirs, &broken);
        let r = cli(&dirs, &["check", path(&folder)]).await;
        assert!(!r.ok, "{}", r.out);
        assert!(r.out.contains("problem: version `one`"), "{}", r.out);
        assert!(r.out.contains("missing.wasm"), "{}", r.out);

        let ui = dirs.root().join("ui-src");
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(
            ui.join("plugin.toml"),
            "id = \"local.panel\"\nname = \"Panel\"\nversion = \"0.1.0\"\nkind = [\"ui\"]\napi = \"^0.1\"\n\
             [ui]\nentry = \"index.html\"\nisolation = \"iframe\"\n\
             [contributes]\nsettings = \"settings.json\"\nslots = [{ slot = \"inspector.tab\", id = \"p\", title = \"P\" }]\n",
        )
        .unwrap();
        std::fs::write(ui.join("index.html"), "<!doctype html>").unwrap();
        std::fs::write(ui.join("settings.json"), "{\"type\": \"string\"}").unwrap();
        let r = cli(&dirs, &["check", path(&ui)]).await;
        assert!(!r.ok, "{}", r.out);
        assert!(r.out.contains("must describe an object"), "{}", r.out);
        std::fs::write(ui.join("settings.json"), "{\"type\": \"object\"}").unwrap();
        let r = cli(&dirs, &["check", path(&ui)]).await;
        assert!(r.ok, "{}", r.out);
        assert!(r.out.contains("UI plugin (iframe)"), "{}", r.out);

        let r = cli(&dirs, &["check", path(dirs.root())]).await;
        assert!(!r.ok);
        assert!(r.out.contains("has no plugin.toml"), "{}", r.out);
    })
    .await;
}

fn ui_folder(dirs: &Dirs, id: &str, body: &str) -> PathBuf {
    let dir = dirs.root().join(format!("{id}-src"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        format!(
            "id = \"{id}\"\nname = \"Hello\"\nversion = \"0.1.0\"\nkind = [\"ui\"]\napi = \"^0.1\"\n[ui]\nentry = \"index.js\"\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("index.js"), body).unwrap();
    dir
}

fn installed_ui(dirs: &Dirs, id: &str) -> Value {
    let meta = std::fs::read_to_string(
        dirs.root()
            .join("client/ui-plugins")
            .join(id)
            .join("install.toml"),
    )
    .unwrap();
    let v: toml::Value = toml::from_str(&meta).unwrap();
    serde_json::to_value(v).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn ui_plugins_go_to_the_client_store_and_are_replaced_in_place() {
    within(async {
        let dirs = Dirs::new();
        let folder = ui_folder(&dirs, "local.hello", "export default { activate() {} }");
        let r = cli(&dirs, &["add", path(&folder)]).await;
        assert!(r.ok, "{}", r.out);
        assert!(
            r.out.contains("Installed the UI plugin Hello 0.1.0"),
            "{}",
            r.out
        );
        assert!(r.out.contains("asks you to trust it"), "{}", r.out);
        assert!(r.out.contains("Reload"), "{}", r.out);
        let first = installed_ui(&dirs, "local.hello");
        assert_eq!(first["source"], "file");
        assert!(
            !dirs.data().join("plugins").join("local.hello").exists(),
            "nothing reaches the core"
        );

        let r = cli(&dirs, &["add", path(&folder)]).await;
        assert!(!r.ok);
        assert!(r.out.contains("add --replace"), "{}", r.out);

        std::fs::write(folder.join("index.js"), "export default { v: 2 }").unwrap();
        let r = cli(&dirs, &["add", path(&folder), "--replace"]).await;
        assert!(r.ok, "{}", r.out);
        let second = installed_ui(&dirs, "local.hello");
        assert_ne!(first["sha256"], second["sha256"]);
        let served = dirs
            .root()
            .join("client/ui-plugins/local.hello/0.1.0/index.js");
        assert_eq!(
            std::fs::read_to_string(served).unwrap(),
            "export default { v: 2 }"
        );

        // A plugin bundled with the app is never replaced.
        let bundled = dirs.root().join("bundled-ui/kumikit.base");
        std::fs::create_dir_all(&bundled).unwrap();
        let base = ui_folder(&dirs, "kumikit.base", "export default {}");
        std::fs::copy(base.join("plugin.toml"), bundled.join("plugin.toml")).unwrap();
        let r = cli(&dirs, &["add", path(&base), "--replace"]).await;
        assert!(!r.ok);
        assert!(r.out.contains("bundled with the app"), "{}", r.out);
    })
    .await;
}
