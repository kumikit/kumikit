//! End-to-end tests for plugin API 0.6 contracts, `kumikit.usage`, migration of old
//! `provider_limits` rows into the retained store, 60 s refresh coalescing, delegated
//! provider routing, and pre-0.6 adapter refreshes.

use std::future::Future;

use kumikit_kernel::store::MIGRATIONS;
use rusqlite::Connection;
use serde_json::{Value, json};

use crate::support::{
    Client, Core, DEADLINE, Dirs, PROBE, install, kkp, legacy_kkp, probe_kkp, provider_acp_kkp,
    usage_kkp,
};

async fn within<F: Future<Output = ()>>(f: F) {
    tokio::time::timeout(DEADLINE, f)
        .await
        .expect("test exceeded its deadline");
}

async fn next_on(c: &mut Client, topic: &str) -> Value {
    loop {
        let e = c.event().await;
        if e["topic"] == topic {
            return e;
        }
    }
}

/// Builds a pre-migration v20 database in `dirs.data()` containing one `provider_limits`
/// row, then starts the real `kumikit` core so migration 21 runs on startup.
fn seed_v20_provider_limits(dirs: &Dirs, provider: &str, percent: f64) {
    std::fs::create_dir_all(dirs.data()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dirs.data(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let db = dirs.data().join("core.sqlite");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    for (i, sql) in MIGRATIONS.iter().take(20).enumerate() {
        conn.execute_batch(sql).unwrap();
        let v = (i + 1) as u32;
        conn.pragma_update(None, "user_version", v).unwrap();
    }
    let limits_json = json!({
        "plan": "Migrated Pro",
        "windows": [{
            "id": "five-hour",
            "label": "5 hours",
            "usedPercent": percent,
        }],
    })
    .to_string();
    conn.execute(
        "INSERT INTO provider_limits (provider, limits, observed) VALUES (?1, ?2, ?3)",
        rusqlite::params![provider, limits_json, "2026-11-15T10:00:00.000Z"],
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn migrated_provider_limits_are_readable_through_kumikit_usage_and_refreshes_coalesce() {
    within(async {
        let dirs = Dirs::new();
        seed_v20_provider_limits(&dirs, "acme.migrated/agent", 42.0);

        let core = Core::start(&dirs).await;
        let mut c = Client::hello(&dirs.address).await;

        // Install bundled `kumikit.usage`, 0.6 `test.probe`, pre-0.6 `test.legacy`, and
        // delegated `test.limits` (backed by `kumikit.provider-acp`).
        install(&mut c, &usage_kkp(&dirs)).await;
        install(&mut c, &probe_kkp(&dirs)).await;
        install(&mut c, &legacy_kkp(&dirs)).await;
        install(&mut c, &provider_acp_kkp(&dirs)).await;
        let limits_wasm = std::fs::read(kumikit_test_plugins::LIMITS_WASM).unwrap();
        let limits_pkg = kkp(
            &dirs,
            "limits",
            kumikit_test_plugins::LIMITS_MANIFEST,
            &[("plugin.wasm", &limits_wasm)],
        );
        install(&mut c, &limits_pkg).await;

        // 1. Subscribing to `contract:kumikit.usage@1/limits` delivers the migrated v20
        //    `provider_limits` row first as a retained `bus.message` from `kumikit.usage`.
        c.call(
            "events.subscribe",
            json!({ "topic": "contract:kumikit.usage@1/limits", "after": 0 }),
        )
        .await;
        let migrated = next_on(&mut c, "contract:kumikit.usage@1/limits").await;
        assert_eq!(migrated["kind"], "bus.message");
        assert_eq!(migrated["data"]["retained"], true);
        assert_eq!(migrated["data"]["publisher"], "kumikit.usage");
        assert_eq!(migrated["data"]["data"]["provider"], "acme.migrated/agent");
        assert_eq!(migrated["data"]["data"]["limits"]["plan"], "Migrated Pro");
        assert_eq!(
            migrated["data"]["data"]["limits"]["windows"][0]["usedPercent"],
            42.0
        );

        // 2. `kumikit.usage/kumikit.usage@1/refresh` on a 0.6 provider (`test.probe/probe`)
        //    calls `read-limits`, publishes retained, and coalesces a repeat call within 60 s.
        let r1 = c
            .call(
                "kumikit.usage/kumikit.usage@1/refresh",
                json!({ "provider": PROBE }),
            )
            .await;
        assert_eq!(r1["provider"], PROBE);
        assert_eq!(r1["limits"]["windows"][0]["usedPercent"], 10.0);
        let live = next_on(&mut c, "contract:kumikit.usage@1/limits").await;
        assert_eq!(live["data"]["publisher"], "kumikit.usage");
        assert_eq!(live["data"]["data"]["provider"], PROBE);
        assert_eq!(
            live["data"]["data"]["limits"]["windows"][0]["usedPercent"],
            10.0
        );

        // Second refresh within 60 s coalesces (does NOT increment probe's counter to 20.0).
        let r2 = c
            .call(
                "kumikit.usage/kumikit.usage@1/refresh",
                json!({ "provider": PROBE }),
            )
            .await;
        assert_eq!(r2["limits"]["windows"][0]["usedPercent"], 10.0);

        // 3. `kumikit.usage/kumikit.usage@1/refresh` on a pre-0.6 provider (`test.legacy/legacy`)
        //    routes transparently through the `usage.probe` adapter.
        let legacy = c
            .call(
                "kumikit.usage/kumikit.usage@1/refresh",
                json!({ "provider": "test.legacy/legacy" }),
            )
            .await;
        assert_eq!(legacy["provider"], "test.legacy/legacy");
        assert_eq!(legacy["limits"]["plan"], "Legacy plan");
        assert_eq!(legacy["limits"]["windows"][0]["usedPercent"], 15.0);

        // 4. `kumikit.usage/kumikit.usage@1/refresh` on a delegated provider (`test.limits/agent`)
        //    routes to its declaring plugin's `read-limits` with its grants.
        let delegated = c
            .call(
                "kumikit.usage/kumikit.usage@1/refresh",
                json!({ "provider": "test.limits/agent" }),
            )
            .await;
        assert_eq!(delegated["provider"], "test.limits/agent");
        assert_eq!(delegated["limits"]["windows"][0]["usedPercent"], 33.0);

        // `provider.list` exposes `backend` for delegated providers (`test.limits/agent`).
        let providers = c.call("provider.list", json!({})).await;
        let del = providers["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "test.limits/agent")
            .expect("delegated provider listed");
        assert_eq!(del["plugin"], "test.limits");
        assert_eq!(del["backend"], "kumikit.provider-acp");

        core.stop().await;
    })
    .await;
}
