//! `core.update.*` against the real binary (`docs/spec/02-protocol.md#core-updates`):
//! the core checks a signed release, installs it over its own binary and restarts into
//! it with the same arguments. Unix only: the "new release" is a shell script that
//! records how it was started (a real core binary is far too large for a test archive).

// Integration-test crate: clippy's allow-*-in-tests does not cover helper functions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use kumikit_package::signature::SigningKey;
use kumikit_registry::release::{
    Product, Release, ReleaseAsset, ReleaseManifest, current_target, sha256_bytes_hex,
    sign_manifest,
};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::support::{Client, DEADLINE, Dirs};

/// The "new core": records its arguments, then exits.
const NEW_CORE: &str = "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$KK_RESTART_LOG.tmp\"\nmv \"$KK_RESTART_LOG.tmp\" \"$KK_RESTART_LOG\"\n";

fn file_url(path: &Path) -> String {
    format!("file://{}", path.display())
}

/// A signed release 99.0.0 whose core archive holds [`NEW_CORE`] and one bundled plugin.
fn release(dir: &Path, key: &SigningKey) -> PathBuf {
    let archive = dir.join("kumikit-v99.0.0.tar.gz");
    {
        let f = std::fs::File::create(&archive).unwrap();
        let enc = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
        let mut tar = tar::Builder::new(enc);
        for (name, bytes, mode) in [
            ("kumikit", NEW_CORE.as_bytes(), 0o755),
            ("core-plugins/marker-0.1.0.kkp", b"marker".as_slice(), 0o644),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(mode);
            header.set_cksum();
            tar.append_data(&mut header, name, bytes).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }
    let bytes = std::fs::read(&archive).unwrap();
    let mut core = BTreeMap::new();
    core.insert(
        current_target().to_owned(),
        ReleaseAsset {
            url: file_url(&archive),
            sha256: sha256_bytes_hex(&bytes),
            size: bytes.len() as u64,
            format: "tar.gz".into(),
        },
    );
    let manifest = ReleaseManifest::single(
        Product::Core,
        Release {
            version: "99.0.0".into(),
            tag: "v99.0.0".into(),
            published_at: "2026-12-01T00:00:00Z".into(),
            notes_url: "https://github.com/kumikit/kumikit/releases/tag/v99.0.0".into(),
            notes: None,
            protocol: kumikit_protocol::PROTOCOL_VERSION.to_string(),
            data_schema: Some(kumikit_kernel::store::DATA_SCHEMA),
            seed_core: None,
            assets: core,
        },
    );
    let (json, sig) = sign_manifest(&manifest, key).unwrap();
    let path = dir.join("release.json");
    std::fs::write(&path, json).unwrap();
    std::fs::write(dir.join("release.json.sig"), sig).unwrap();
    path
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_client_updates_the_core_which_restarts_into_the_new_binary() {
    tokio::time::timeout(DEADLINE, async {
        let dirs = Dirs::new();
        let (key, _) = SigningKey::generate().unwrap();
        let manifest = release(dirs.root(), &key);
        // The core replaces the binary it runs. Run a hard link to the test binary (in the
        // target directory, on its file system), so the replacement leaves the original.
        let bin = tempfile::Builder::new()
            .prefix("update")
            .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
            .unwrap();
        let exe = bin.path().join("kumikit");
        std::fs::hard_link(env!("CARGO_BIN_EXE_kumikit"), &exe).unwrap();
        let restart_log = dirs.root().join("restarted");

        let mut core = tokio::process::Command::new(&exe)
            .env("KUMIKIT_UPDATE_URL", file_url(&manifest))
            .env("KUMIKIT_UPDATE_KEY", key.public().to_string())
            .env("KK_RESTART_LOG", &restart_log)
            .args(["serve", "--socket", &dirs.address, "--data-dir"])
            .arg(dirs.data())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let ready = BufReader::new(core.stdout.take().unwrap())
            .lines()
            .next_line()
            .await
            .unwrap();
        assert_eq!(ready, Some(format!("ready {}", dirs.address)));

        let mut c = Client::connect(&dirs.address).await;
        let hello = c
            .call(
                "core.hello",
                json!({"protocol": kumikit_protocol::PROTOCOL_VERSION.to_string(),
                       "client": {"name": "kumikit-test", "version": "0.0.0"}}),
            )
            .await;
        assert!(
            hello["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!("updates")),
            "{hello}"
        );

        let check = c.call("core.update.check", json!({})).await;
        assert_eq!(check["latestVersion"], "99.0.0", "{check}");
        assert_eq!(check["updateAvailable"], true);
        assert_eq!(check["canApply"], true, "{check}");

        // A version the channel does not offer: refused before anything is downloaded.
        let stale = c
            .request("core.update.apply", json!({"version": "98.0.0"}))
            .await;
        assert_eq!(stale["error"]["data"]["code"], "conflict", "{stale}");

        let applied = c
            .call("core.update.apply", json!({"version": "99.0.0"}))
            .await;
        assert_eq!(applied, json!({"version": "99.0.0"}));
        let mut phases = Vec::new();
        loop {
            let p = c.notification("core.update.progress").await;
            phases.push(p["phase"].as_str().unwrap().to_owned());
            if p["phase"] == "restarting" {
                break;
            }
        }
        assert_eq!(phases, ["downloading", "installing", "restarting"]);

        // The old core stops cleanly, and the new binary starts with the same arguments.
        assert!(core.wait().await.unwrap().success());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), NEW_CORE);
        assert_eq!(
            std::fs::read(bin.path().join("core-plugins/marker-0.1.0.kkp")).unwrap(),
            b"marker"
        );
        while !restart_log.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let args = std::fs::read_to_string(&restart_log).unwrap();
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "serve",
                "--socket",
                &dirs.address,
                "--data-dir",
                dirs.data().to_str().unwrap()
            ]
        );
    })
    .await
    .expect("test exceeded its deadline");
}

/// A core started with `--no-self-update` (updated by whatever installed it, such as a
/// package manager) offers updates but never installs them.
#[tokio::test(flavor = "multi_thread")]
async fn a_core_started_without_self_update_does_not_replace_itself() {
    tokio::time::timeout(DEADLINE, async {
        let dirs = Dirs::new();
        let (key, _) = SigningKey::generate().unwrap();
        let manifest = release(dirs.root(), &key);
        let url = file_url(&manifest);
        let public = key.public().to_string();
        let (core, _) = crate::support::Core::start_with_env(
            &dirs,
            None,
            &["--no-self-update".as_ref()],
            &[
                ("KUMIKIT_UPDATE_URL", &url),
                ("KUMIKIT_UPDATE_KEY", &public),
            ],
        )
        .await;
        let mut c = Client::hello(&dirs.address).await;
        let check = c.call("core.update.check", json!({})).await;
        assert_eq!(check["updateAvailable"], true, "{check}");
        assert_eq!(check["canApply"], false);
        assert!(
            check["reason"]
                .as_str()
                .unwrap()
                .contains("updated by whatever installed it"),
            "{check}"
        );
        let r = c
            .request("core.update.apply", json!({"version": "99.0.0"}))
            .await;
        assert_eq!(r["error"]["data"]["code"], "unsupported", "{r}");
        core.stop().await;
    })
    .await
    .expect("test exceeded its deadline");
}
