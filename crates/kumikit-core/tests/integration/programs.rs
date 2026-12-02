//! Program paths (ADR 0043): `plugin.programs` reports where a plugin's granted programs
//! are found, and `plugin.programs.set` points one at a file the user chooses.

use crate::support;

use serde_json::{Value, json};
use support::{Client, Core, DEADLINE, Dirs, install, kkp};

fn err_code(r: &Value) -> &str {
    r["error"]["data"]["code"].as_str().unwrap_or("")
}

const MANIFEST: &str = "id = \"test.programs\"\nname = \"Programs\"\nversion = \"0.1.0\"\nkind = [\"provider\"]\napi = \"^0.2\"\n\
    [permissions]\nspawn = [\"kk-missing-agent\"]\n\
    [contributes]\nproviders = [{ id = \"agent\", name = \"Agent\", acp = { command = \"kk-missing-agent\" } }]\n";

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_program_is_reported_and_can_be_pointed_at_a_file() {
    tokio::time::timeout(DEADLINE, async {
        let dirs = Dirs::new();
        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;
        install(&mut c, &kkp(&dirs, "programs", MANIFEST, &[])).await;

        let listed = c.call("plugin.programs", json!({ "plugin": "test.programs" })).await;
        let p = &listed["programs"][0];
        assert_eq!(p["name"], "kk-missing-agent");
        assert!(p.get("resolved").is_none(), "{listed}");
        assert!(p["error"].as_str().unwrap().contains("not found"), "{listed}");
        assert!(listed["searchPath"].is_string());

        // A file named after the program is accepted and used.
        let bin = dirs.root().join("tools");
        std::fs::create_dir_all(&bin).unwrap();
        let name = if cfg!(windows) { "kk-missing-agent.exe" } else { "kk-missing-agent" };
        let file = bin.join(name);
        std::fs::write(&file, "").unwrap();
        let set = c
            .call(
                "plugin.programs.set",
                json!({ "plugin": "test.programs", "program": "kk-missing-agent", "path": file.to_string_lossy() }),
            )
            .await;
        let p = &set["programs"][0];
        assert_eq!(p["path"], json!(file.to_string_lossy()));
        assert_eq!(p["resolved"], json!(file.to_string_lossy()));
        assert!(p.get("error").is_none(), "{set}");

        // Another program's file, a program the plugin may not start, an unknown plugin.
        let other = bin.join(if cfg!(windows) { "sh.exe" } else { "sh" });
        std::fs::write(&other, "").unwrap();
        let r = c
            .request(
                "plugin.programs.set",
                json!({ "plugin": "test.programs", "program": "kk-missing-agent", "path": other.to_string_lossy() }),
            )
            .await;
        assert_eq!(err_code(&r), "invalid_params", "{r}");
        let r = c
            .request(
                "plugin.programs.set",
                json!({ "plugin": "test.programs", "program": "sh", "path": other.to_string_lossy() }),
            )
            .await;
        assert_eq!(err_code(&r), "invalid_params", "{r}");
        let r = c.request("plugin.programs", json!({ "plugin": "test.nobody" })).await;
        assert_eq!(err_code(&r), "not_found", "{r}");

        // The path survives a restart; clearing it goes back to the PATH search.
        drop(c);
        core.stop().await;
        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;
        let listed = c.call("plugin.programs", json!({ "plugin": "test.programs" })).await;
        assert_eq!(listed["programs"][0]["resolved"], json!(file.to_string_lossy()));
        let cleared = c
            .call(
                "plugin.programs.set",
                json!({ "plugin": "test.programs", "program": "kk-missing-agent" }),
            )
            .await;
        assert!(cleared["programs"][0].get("path").is_none(), "{cleared}");
        assert!(cleared["programs"][0].get("error").is_some(), "{cleared}");

        // The login shell setting is reported and can be turned off.
        let cfg = c.call("core.config.get", json!({})).await;
        assert_eq!(cfg["loginShellPath"], json!(true));
        let off = c.call("core.config.set", json!({ "loginShellPath": false })).await;
        assert_eq!(off["loginShellPath"], json!(false));
        assert_eq!(off["homeDir"], cfg["homeDir"], "homeDir is left alone");
        core.stop().await;
    })
    .await
    .expect("test exceeded its deadline");
}
