//! Finding and starting the local core with the real `kumikit` binary.

// Integration-test crate: clippy's allow-*-in-tests does not cover helper functions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use kumikit_protocol::PROTOCOL_VERSION;
use kumikit_shell::local::{
    CORE_BIN, LOCAL_IDLE_EXIT_MS, LocalCore, LocalError, Seed, connect_or_start,
};
use kumikit_shell::ssh::{SshStream, Stderr};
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
        seed: None,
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

/// First run (ADR 0053): no core is installed, so the desktop installs its bundled one and
/// starts that installed core, which then answers like any other.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_run_installs_the_bundled_core_and_starts_it() {
    tokio::time::timeout(DEADLINE, async {
        let mut d = dirs();
        let bin = d._root.path().join("home/.local/bin");
        d.core.seed = Some(Seed {
            core_bin: core_bin(),
            core_plugins: None,
        });
        d.core.core_bin = bin.join(CORE_BIN);
        assert!(!d.core.core_bin.exists());
        let conn = hello(connect_or_start(&d.core).await.unwrap()).await;
        assert!(d.core.core_bin.is_file(), "the seed was installed");
        assert_eq!(
            std::fs::metadata(&d.core.core_bin).unwrap().len(),
            std::fs::metadata(core_bin()).unwrap().len()
        );
        shutdown(conn).await;
    })
    .await
    .unwrap();
}

/// Waits until the core at `address` has exited: `core.lock` is free and nothing answers.
async fn wait_until_stopped(address: &str, data_dir: &Path) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let lock = data_dir.join("core.lock");
    loop {
        let free = std::fs::OpenOptions::new()
            .write(true)
            .open(&lock)
            .map(|f| f.try_lock().is_ok())
            .unwrap_or(true);
        if free && kumikit_shell::transport::connect(address).await.is_err() {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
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
        let stream = connect_or_start(&d.core).await.unwrap();
        let first = hello(stream).await;
        drop(first);
        assert!(
            wait_until_stopped(&d.core.address, d.core.data_dir.as_deref().unwrap()).await,
            "core started by the shell should exit once all clients disconnect"
        );
    })
    .await
    .unwrap();
}
