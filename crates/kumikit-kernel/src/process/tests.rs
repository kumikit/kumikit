//! Supervisor tests. They start `fake-acp-agent` (built by `kumikit-test-plugins`), found
//! through a `PATH` that contains only its directory.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;

const AGENT: &str = "fake-acp-agent";

struct Fixture {
    supervisor: Supervisor,
    workspace: tempfile::TempDir,
    grants: Grants,
    owner: OwnerId,
}

fn agent_dir() -> PathBuf {
    Path::new(kumikit_test_plugins::FAKE_ACP_AGENT)
        .parent()
        .unwrap()
        .to_path_buf()
}

fn fixture(extra_env: &[(&str, &str)]) -> Fixture {
    let mut env: Vec<(OsString, OsString)> = vec![
        ("PATH".into(), agent_dir().into_os_string()),
        ("HOME".into(), "/home/test".into()),
        ("LC_ALL".into(), "C".into()),
        ("SECRET_FROM_CORE".into(), "do-not-pass".into()),
    ];
    for (k, v) in extra_env {
        env.push(((*k).into(), (*v).into()));
    }
    if cfg!(windows) {
        // Programs on Windows need these to start at all.
        for k in ["SystemRoot", "windir", "PATHEXT"] {
            if let Some(v) = std::env::var_os(k) {
                env.push((k.into(), v));
            }
        }
    }
    let mut grants = Grants::default();
    grants.spawn.insert(AGENT.into());
    grants.secrets.insert("token".into());
    Fixture {
        supervisor: Supervisor::new(SupervisorConfig {
            env,
            kill_grace: Duration::from_secs(2),
            login_shell: false,
            login_shell_timeout: Duration::from_secs(10),
        }),
        workspace: tempfile::tempdir().unwrap(),
        grants,
        owner: OwnerId("test-owner".into()),
    }
}

fn secret(name: &str) -> Option<String> {
    (name == "token").then(|| "s3cret".to_owned())
}

impl Fixture {
    async fn spawn(&self, req: SpawnRequest) -> Result<Child, ProcessError> {
        let roots = [self.workspace.path().to_path_buf()];
        let ctx = SpawnContext {
            plugin: "test.plugin",
            grants_from: "test.plugin",
            owner: &self.owner,
            grants: &self.grants,
            workspaces: &roots,
            secret: &secret,
        };
        self.supervisor.spawn(&ctx, req).await
    }
}

fn req(args: &[&str]) -> SpawnRequest {
    SpawnRequest {
        program: AGENT.into(),
        args: args.iter().map(|s| (*s).to_owned()).collect(),
        ..SpawnRequest::default()
    }
}

async fn read_all(child: &Child) -> String {
    let mut out = Vec::new();
    while let Some(chunk) = child.read_stdout(4096).await {
        out.extend(chunk);
    }
    String::from_utf8(out).unwrap()
}

fn denied(r: Result<Child, ProcessError>) -> String {
    match r {
        Err(ProcessError::PermissionDenied(m)) => m,
        other => panic!("expected permission_denied, got {other:?}"),
    }
}

#[tokio::test]
async fn unlisted_program_is_denied() {
    let f = fixture(&[]);
    let mut r = req(&["env"]);
    r.program = "sh".into();
    assert!(denied(f.spawn(r).await).contains("not in permissions.spawn"));
}

#[tokio::test]
async fn path_qualified_program_is_denied_even_if_its_name_is_listed() {
    let f = fixture(&[]);
    let mut r = req(&["env"]);
    r.program = kumikit_test_plugins::FAKE_ACP_AGENT.into();
    assert!(denied(f.spawn(r).await).contains("bare program name"));
    for name in ["./fake-acp-agent", "..", "", "a\\b", "c:x"] {
        let mut r = req(&["env"]);
        r.program = name.into();
        denied(f.spawn(r).await);
    }
}

#[tokio::test]
async fn cwd_outside_the_workspace_is_denied() {
    let f = fixture(&[]);
    let outside = tempfile::tempdir().unwrap();
    let mut r = req(&["cwd"]);
    r.cwd = Some(outside.path().to_string_lossy().into_owned());
    assert!(denied(f.spawn(r).await).contains("outside the workspace"));
    let mut r = req(&["cwd"]);
    r.cwd = Some("..".into());
    denied(f.spawn(r).await);
}

#[cfg(unix)]
#[tokio::test]
async fn cwd_through_a_symlink_out_of_the_workspace_is_denied() {
    let f = fixture(&[]);
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), f.workspace.path().join("link")).unwrap();
    let mut r = req(&["cwd"]);
    r.cwd = Some("link".into());
    denied(f.spawn(r).await);
}

#[tokio::test]
async fn no_workspace_means_no_spawn() {
    let f = fixture(&[]);
    let ctx = SpawnContext {
        plugin: "test.plugin",
        grants_from: "test.plugin",
        owner: &f.owner,
        grants: &f.grants,
        workspaces: &[],
        secret: &secret,
    };
    denied(f.supervisor.spawn(&ctx, req(&["cwd"])).await);
}

#[tokio::test]
async fn cwd_defaults_to_the_workspace_root_and_may_be_a_subdirectory() {
    let f = fixture(&[]);
    let root = std::fs::canonicalize(f.workspace.path()).unwrap();
    let child = f.spawn(req(&["cwd"])).await.unwrap();
    let cwd = read_all(&child).await;
    assert!(
        !cwd.starts_with(r"\\?\"),
        "the child gets a plain path: {cwd}"
    );
    assert_eq!(std::fs::canonicalize(cwd.trim()).unwrap(), root);

    std::fs::create_dir(root.join("sub")).unwrap();
    let mut r = req(&["cwd"]);
    r.cwd = Some("sub".into());
    let child = f.spawn(r).await.unwrap();
    let cwd = read_all(&child).await;
    assert_eq!(std::fs::canonicalize(cwd.trim()).unwrap(), root.join("sub"));
}

#[tokio::test]
async fn environment_is_the_allowlist_plus_what_the_plugin_sets() {
    let f = fixture(&[
        ("DISPLAY", ":0"),
        ("WAYLAND_DISPLAY", "wayland-1"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
    ]);
    let mut r = req(&["env"]);
    r.env = vec![("FOO".into(), "bar".into())];
    r.secret_env = vec![("API_TOKEN".into(), "token".into())];
    let out = read_all(&f.spawn(r).await.unwrap()).await;
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines.contains(&"HOME=/home/test"), "{out}");
    assert!(lines.contains(&"LC_ALL=C"), "{out}");
    assert!(lines.contains(&"DISPLAY=:0"), "{out}");
    assert!(lines.contains(&"WAYLAND_DISPLAY=wayland-1"), "{out}");
    assert!(
        lines.contains(&"DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus"),
        "{out}"
    );
    assert!(lines.contains(&"FOO=bar"), "{out}");
    assert!(lines.contains(&"API_TOKEN=s3cret"), "{out}");
    assert!(!out.contains("SECRET_FROM_CORE"), "{out}");
}

#[tokio::test]
async fn loader_variables_are_refused() {
    let f = fixture(&[]);
    for name in ["LD_PRELOAD", "DYLD_INSERT_LIBRARIES", "ld_library_path"] {
        let mut r = req(&["env"]);
        r.env = vec![(name.into(), "/tmp/x.so".into())];
        denied(f.spawn(r).await);
    }
}

#[tokio::test]
async fn undeclared_secret_env_is_denied_and_unset_one_is_not_found() {
    let mut f = fixture(&[]);
    let mut r = req(&["env"]);
    r.secret_env = vec![("X".into(), "other".into())];
    assert!(denied(f.spawn(r).await).contains("permissions.secrets"));

    f.grants.secrets.insert("unset".into());
    let mut r = req(&["env"]);
    r.secret_env = vec![("X".into(), "unset".into())];
    assert!(matches!(f.spawn(r).await, Err(ProcessError::NotFound(_))));
}

#[tokio::test]
async fn missing_program_is_not_found() {
    let mut f = fixture(&[]);
    f.grants.spawn.insert("no-such-program".into());
    let mut r = req(&[]);
    r.program = "no-such-program".into();
    assert!(matches!(f.spawn(r).await, Err(ProcessError::NotFound(_))));
}

#[tokio::test]
async fn resolved_path_is_recorded() {
    let f = fixture(&[]);
    let child = f.spawn(req(&["hang"])).await.unwrap();
    let procs = f.supervisor.processes();
    assert_eq!(procs.len(), 1);
    assert_eq!(procs[0].program, AGENT);
    assert_eq!(
        std::fs::canonicalize(&procs[0].resolved).unwrap(),
        std::fs::canonicalize(kumikit_test_plugins::FAKE_ACP_AGENT).unwrap()
    );
    assert_eq!(procs[0].plugin, "test.plugin");
    child.kill().await;
}

#[tokio::test]
async fn stdin_and_stdout_round_trip() {
    let f = fixture(&[]);
    let child = f.spawn(req(&["cat"])).await.unwrap();
    child.write_stdin(b"hello\n").await.unwrap();
    child.close_stdin().await;
    assert_eq!(read_all(&child).await, "hello\n");
    assert_eq!(child.wait().await.code, Some(0));
}

#[tokio::test]
async fn unread_stderr_does_not_stall_the_child() {
    let f = fixture(&[]);
    // Far more than a pipe buffer; the child finishes only if stderr keeps draining.
    let child = f.spawn(req(&["stderr-flood", "4000000"])).await.unwrap();
    assert_eq!(read_all(&child).await, "done\n");
    let mut kept = 0;
    while let Some(chunk) = child.read_stderr(1 << 20).await {
        kept += chunk.len();
    }
    assert_eq!(kept, STDERR_KEEP);
}

/// Stdout reaches EOF only when every process holding it is gone, so this proves the
/// whole tree died without timing.
#[tokio::test]
async fn killing_an_owner_kills_the_whole_tree() {
    let f = fixture(&[]);
    let child = f.spawn(req(&["tree"])).await.unwrap();
    assert_eq!(child.read_stdout(6).await.unwrap(), b"ready\n");
    f.supervisor.kill_owner(&f.owner).await;
    assert_eq!(read_all(&child).await, "");
    assert!(f.supervisor.processes().is_empty());
}

#[tokio::test]
async fn shutdown_kills_every_tree() {
    let f = fixture(&[]);
    let a = f.spawn(req(&["tree"])).await.unwrap();
    let b = f.spawn(req(&["tree"])).await.unwrap();
    assert_eq!(a.read_stdout(6).await.unwrap(), b"ready\n");
    assert_eq!(b.read_stdout(6).await.unwrap(), b"ready\n");
    f.supervisor.shutdown().await;
    assert_eq!(read_all(&a).await, "");
    assert_eq!(read_all(&b).await, "");
}

#[tokio::test]
async fn dropping_the_last_handle_kills_the_tree() {
    let f = fixture(&[]);
    let child = f.spawn(req(&["tree"])).await.unwrap();
    assert_eq!(child.read_stdout(6).await.unwrap(), b"ready\n");
    // Keep the stdout channel to watch for EOF after every handle is gone.
    let mut rx = {
        let mut out = child.inner.stdout.lock().await;
        std::mem::replace(&mut out.rx, mpsc::channel(1).1)
    };
    drop(child);
    while rx.recv().await.is_some() {}
}

#[cfg(windows)]
#[test]
fn verbatim_paths_become_plain() {
    assert_eq!(
        plain_path(Path::new(r"\\?\C:\x\y")),
        PathBuf::from(r"C:\x\y")
    );
    assert_eq!(
        plain_path(Path::new(r"\\?\UNC\srv\share\x")),
        PathBuf::from(r"\\srv\share\x")
    );
    assert_eq!(plain_path(Path::new(r"C:\x")), PathBuf::from(r"C:\x"));
}

#[test]
fn env_patterns() {
    assert!(env_allowed("PATH"));
    assert!(env_allowed("LC_ALL"));
    assert!(env_allowed("XDG_CONFIG_HOME"));
    assert!(!env_allowed("LD_PRELOAD"));
    assert!(!env_allowed("AWS_SECRET_ACCESS_KEY"));
    assert!(!env_allowed("LC"));
    assert!(is_bare_name("claude"));
    assert!(!is_bare_name("bin/claude"));
}

/// A fixture whose own `PATH` lacks the agent, with `shell` as `$SHELL` (ADR 0043).
fn fixture_without_agent(shell: Option<&Path>, timeout: Duration) -> Fixture {
    let mut f = fixture(&[]);
    // The empty workspace directory serves as a PATH without the agent.
    let empty = f.workspace.path().as_os_str().to_owned();
    let mut env: Vec<(OsString, OsString)> = f
        .supervisor
        .inner
        .config
        .env
        .iter()
        .filter(|(k, _)| k != "PATH")
        .cloned()
        .collect();
    env.push(("PATH".into(), empty));
    if let Some(s) = shell {
        env.push(("SHELL".into(), s.as_os_str().to_owned()));
    }
    f.supervisor = Supervisor::new(SupervisorConfig {
        env,
        kill_grace: Duration::from_secs(2),
        login_shell: shell.is_some(),
        login_shell_timeout: timeout,
    });
    f
}

#[cfg(unix)]
fn fake_shell(dir: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("fake-login-shell");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(unix)]
#[tokio::test]
async fn the_login_shell_path_finds_programs_the_core_path_lacks() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(
        dir.path(),
        &format!(
            "echo 'Welcome to a noisy shell'\necho __KUMIKIT_ENV_BEGIN__\necho PATH={}\necho __KUMIKIT_ENV_END__",
            agent_dir().display()
        ),
    );
    let f = fixture_without_agent(Some(&shell), Duration::from_secs(10));
    let out = read_all(&f.spawn(req(&["env"])).await.unwrap()).await;
    let path_line = out.lines().find(|l| l.starts_with("PATH=")).unwrap_or("");
    // The core's own PATH stays first; the login shell only adds directories.
    let dirs: Vec<PathBuf> = std::env::split_paths(path_line.trim_start_matches("PATH=")).collect();
    assert_eq!(dirs.len(), 2, "{path_line}");
    assert_eq!(dirs[1], agent_dir(), "{path_line}");

    // Off: only the core's PATH, where the agent is not.
    f.supervisor.set_login_shell(false);
    assert!(matches!(
        f.spawn(req(&["env"])).await,
        Err(ProcessError::NotFound(_))
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn a_login_shell_that_hangs_falls_back_to_the_core_path() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(dir.path(), "while :; do :; done");
    let f = fixture_without_agent(Some(&shell), Duration::from_millis(300));
    assert!(matches!(
        f.spawn(req(&["env"])).await,
        Err(ProcessError::NotFound(_))
    ));
}

#[tokio::test]
async fn a_program_path_the_user_set_is_used_instead_of_path() {
    let f = fixture_without_agent(None, Duration::from_secs(1));
    assert!(matches!(
        f.spawn(req(&["env"])).await,
        Err(ProcessError::NotFound(_))
    ));

    let agent = PathBuf::from(kumikit_test_plugins::FAKE_ACP_AGENT);
    f.supervisor.set_program_paths(HashMap::from([(
        ("test.plugin".to_owned(), AGENT.to_owned()),
        agent.clone(),
    )]));
    let child = f.spawn(req(&["hang"])).await.unwrap();
    assert_eq!(f.supervisor.processes()[0].resolved, agent);
    child.kill().await;
    assert_eq!(
        f.supervisor.locate("test.plugin", AGENT).await.unwrap(),
        agent
    );
    assert!(
        f.supervisor.locate("other.plugin", AGENT).await.is_err(),
        "paths are per plugin"
    );

    // A path whose file is another program is not used.
    let other = agent.with_file_name(if cfg!(windows) { "other.exe" } else { "other" });
    f.supervisor.set_program_paths(HashMap::from([(
        ("test.plugin".to_owned(), AGENT.to_owned()),
        other,
    )]));
    match f.spawn(req(&["hang"])).await {
        Err(ProcessError::NotFound(why)) => assert!(why.contains("cannot be used"), "{why}"),
        other => panic!("expected NotFound, got {:?}", other.map(|_| ())),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_program_on_the_core_path_does_not_wait_for_the_login_shell() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(dir.path(), "while :; do :; done");
    let mut f = fixture(&[("SHELL", shell.to_str().unwrap())]);
    f.supervisor = Supervisor::new(SupervisorConfig {
        env: f.supervisor.inner.config.env.clone(),
        kill_grace: Duration::from_secs(2),
        login_shell: true,
        // Far longer than the guard below: the start must not wait for the shell at all.
        login_shell_timeout: Duration::from_secs(60),
    });
    let started = tokio::time::timeout(Duration::from_secs(20), f.spawn(req(&["env"])))
        .await
        .expect("the start waited for the login shell");
    let out = read_all(&started.unwrap()).await;
    assert!(
        out.contains(&format!("PATH={}", agent_dir().display())),
        "{out}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_login_shell_starts_its_own_session_without_a_controlling_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready.fifo");
    let done = dir.path().join("done.fifo");
    for fifo in [&ready, &done] {
        let status = std::process::Command::new("mkfifo")
            .arg(fifo)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let shell = fake_shell(
        dir.path(),
        &format!(
            "echo $$ > '{}'\nread _ < '{}'\necho __KUMIKIT_ENV_BEGIN__\necho PATH={}\necho __KUMIKIT_ENV_END__",
            ready.display(),
            done.display(),
            agent_dir().display()
        ),
    );
    let f = fixture_without_agent(Some(&shell), Duration::from_secs(10));
    let ready_r = ready.clone();
    let done_w = done.clone();
    let check = tokio::task::spawn_blocking(move || {
        let pid_str = std::fs::read_to_string(&ready_r).unwrap();
        let raw: i32 = pid_str.trim().parse().unwrap();
        let pid = rustix::process::Pid::from_raw(raw).unwrap();
        let sid = rustix::process::getsid(Some(pid)).unwrap();
        // Release the shell before asserting so it exits cleanly even on failure.
        let _ = std::fs::write(&done_w, "\n");
        (pid, sid)
    });
    let search = f.supervisor.search_path().await;
    let (pid, sid) = check.await.unwrap();
    assert_eq!(
        sid, pid,
        "login shell must lead its own session (setsid) so an interactive shell never stops on SIGTTIN/SIGTTOU"
    );
    assert!(
        std::env::split_paths(&search).any(|p| p == agent_dir()),
        "{search:?}"
    );
}
