//! `kumikit remote probe|install <ssh destination>`: install a core on another machine over
//! the system `ssh` (`docs/spec/10-distribution.md#remote-installation`,
//! [ADR 0032](../../../docs/decisions/0032-ssh-remote-core-sync.md),
//! [ADR 0053](../../../docs/decisions/0053-core-and-client-release-independently.md)).
//!
//! The release is downloaded and its Ed25519 signature and SHA-256 hash verified **here**,
//! then the archive is streamed over `ssh` stdin into `$HOME/.local/bin/kumikit`; nothing
//! on the remote host downloads anything. A running remote core is stopped behind the idle
//! gate of `core.shutdown { ifIdle }` first. Clients (the desktop shell) run these commands
//! with `--json`.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use kumikit_protocol::{ErrorCode, PROTOCOL_VERSION};

use crate::VERSION;
use kumikit_registry::release::{ReleaseClient, normalize_version, target_for_uname};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::Command;

use super::{Out, Rpc};

/// The remote command that reaches (and starts) a core installed by `install`.
pub const LOCAL_BIN_BRIDGE_COMMAND: &str = "$HOME/.local/bin/kumikit bridge --start";

// All remote helper scripts are wrapped in `sh -c '...'` with no embedded single quotes
// and no file globs so they run identically regardless of the remote user's login shell
// (`bash`, `zsh` with `NOMATCH`, `fish`, `csh`/`tcsh`, or `dash`).
const PROBE_SCRIPT: &str = concat!(
    "sh -c '",
    "printf \"OS=%s\\nARCH=%s\\n\" \"$(uname -s)\" \"$(uname -m)\"; ",
    "BIN=$(command -v kumikit 2>/dev/null || true); ",
    "if [ -z \"$BIN\" ] && [ -x \"$HOME/.local/bin/kumikit\" ]; then BIN=\"$HOME/.local/bin/kumikit\"; fi; ",
    "printf \"BIN=%s\\n\" \"$BIN\"; ",
    "if [ -n \"$BIN\" ]; then VER=$(\"$BIN\" --version 2>/dev/null | head -n 1 || true); else VER=\"\"; fi; ",
    "printf \"VER=%s\\n\" \"$VER\"",
    "'"
);

const INSTALL_STREAM_SCRIPT: &str = concat!(
    "sh -c '",
    "set -eu; ",
    "mkdir -p \"$HOME/.local/bin\"; ",
    "tmp=$(mktemp -d \"$HOME/.local/bin/.kumikit-install.XXXXXX\"); ",
    "cleanup() { rm -rf \"$tmp\"; }; ",
    "trap cleanup EXIT; ",
    "tar -xzf - -C \"$tmp\"; ",
    "chmod 755 \"$tmp/kumikit\"; ",
    "mv -f \"$tmp/kumikit\" \"$HOME/.local/bin/kumikit\"; ",
    "if [ -d \"$tmp/core-plugins\" ]; then ",
    "mkdir -p \"$HOME/.local/share/kumikit\"; ",
    "rm -rf \"$HOME/.local/share/kumikit/core-plugins\"; ",
    "mkdir -p \"$HOME/.local/share/kumikit/core-plugins\"; ",
    "cp -R \"$tmp/core-plugins/.\" \"$HOME/.local/share/kumikit/core-plugins/\"; ",
    "fi; ",
    "printf \"BIN=%s\\n\" \"$HOME/.local/bin/kumikit\"; ",
    "printf \"VER=%s\\n\" \"$(\"$HOME/.local/bin/kumikit\" --version 2>/dev/null | head -n 1 || true)\"",
    "'"
);

/// Why `kumikit remote` failed: a stable code for clients and a message in plain words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoteError {
    /// `invalid`, `unreachable`, `unsupported`, `unavailable`, `untrusted`, `busy` or
    /// `internal`.
    pub code: &'static str,
    /// What happened.
    pub message: String,
}

impl RemoteError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        RemoteError {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RemoteError {}

/// What `kumikit remote probe` found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    /// Remote `uname -s` (for example `Linux` or `Darwin`).
    pub os: String,
    /// Remote `uname -m` (for example `x86_64` or `aarch64`).
    pub arch: String,
    /// The release target for that platform, if there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Whether official Kumikit core archives exist for that platform.
    pub supported: bool,
    /// The `kumikit` found on the remote host (on `PATH` or `$HOME/.local/bin`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_binary: Option<String>,
    /// Its `kumikit --version`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_version: Option<String>,
    /// This `kumikit`'s version.
    pub local_version: String,
    /// `match`, `missing`, `mismatch` or `unsupported`.
    pub status: &'static str,
}

/// What `kumikit remote install` did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    /// The version now installed on the remote host.
    pub installed_version: String,
    /// Where (`$HOME/.local/bin/kumikit`, expanded).
    pub remote_binary: String,
    /// Whether a core answered `core.hello` afterwards (started if none ran).
    pub started_core: bool,
}

/// Options of `kumikit remote install`.
#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    /// The release to install. Default: this `kumikit`'s version.
    pub version: Option<String>,
    /// The remote command that bridges to a running core, to stop it before replacing it.
    /// Default: `<found kumikit> bridge`.
    pub bridge_command: Option<String>,
    /// Stop a running remote core even if agents are working.
    pub force: bool,
    /// Wait until remote agents are idle instead of refusing.
    pub wait_idle: bool,
    /// Keep verified archives here, to install on several hosts without downloading again.
    pub cache_dir: Option<PathBuf>,
}

/// The `ssh` program: `KUMIKIT_SSH`, or `ssh` on `PATH`.
pub fn ssh_program(env: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    env("KUMIKIT_SSH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "ssh.exe" } else { "ssh" }))
}

/// Checks a destination: not empty, no leading `-` (it would be read as an option), no
/// whitespace or control characters.
pub fn check_destination(destination: &str) -> Result<(), RemoteError> {
    let ok = !destination.is_empty()
        && destination.len() <= 255
        && !destination.starts_with('-')
        && !destination
            .chars()
            .any(|c| c.is_whitespace() || c.is_control());
    if ok {
        Ok(())
    } else {
        Err(RemoteError::new(
            "invalid",
            "an SSH destination is a host name, user@host, or a Host from ~/.ssh/config, without spaces and not starting with -",
        ))
    }
}

/// The arguments given to `ssh`, exactly: no prompts (`BatchMode`), no shell between.
fn ssh_args(destination: &str, command: &str) -> Result<Vec<String>, RemoteError> {
    check_destination(destination)?;
    if command.trim().is_empty() || command.chars().any(char::is_control) {
        return Err(RemoteError::new(
            "invalid",
            "the remote command must be one line",
        ));
    }
    Ok([
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
        "--",
        destination,
        command,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect())
}

fn ssh_command(ssh: &Path, destination: &str, command: &str) -> Result<Command, RemoteError> {
    let mut cmd = Command::new(ssh);
    cmd.args(ssh_args(destination, command)?).kill_on_drop(true);
    #[cfg(windows)]
    {
        // No console window for ssh.exe when a GUI client runs this command.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(cmd)
}

/// Runs a remote command, optionally feeding `stdin`, and returns its stdout.
async fn run(
    ssh: &Path,
    destination: &str,
    command: &str,
    stdin: Option<&[u8]>,
) -> Result<String, RemoteError> {
    let mut cmd = ssh_command(ssh, destination, command)?;
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| {
        RemoteError::new(
            "unreachable",
            format!("cannot start {}: {e}", ssh.display()),
        )
    })?;
    if let Some(bytes) = stdin
        && let Some(mut pipe) = child.stdin.take()
    {
        pipe.write_all(bytes)
            .await
            .map_err(|e| RemoteError::new("unreachable", format!("ssh write failed: {e}")))?;
        pipe.shutdown()
            .await
            .map_err(|e| RemoteError::new("unreachable", format!("ssh write failed: {e}")))?;
    }
    let output = tokio::time::timeout(Duration::from_secs(120), child.wait_with_output())
        .await
        .map_err(|_| RemoteError::new("unreachable", "ssh command timed out"))?
        .map_err(|e| RemoteError::new("unreachable", e.to_string()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = if stderr.trim().is_empty() {
            format!("ssh exited with status {}", output.status)
        } else {
            format!("ssh: {}", stderr.trim())
        };
        return Err(RemoteError::new("unreachable", detail));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `kumikit remote probe`: the remote host's OS, architecture and installed `kumikit`.
pub async fn probe(ssh: &Path, destination: &str) -> Result<Probe, RemoteError> {
    let stdout = run(ssh, destination, PROBE_SCRIPT, None).await?;
    Ok(parse_probe_output(&stdout, VERSION))
}

/// Parses the `OS=`, `ARCH=`, `BIN=`, `VER=` lines of [`PROBE_SCRIPT`].
pub fn parse_probe_output(stdout: &str, local_version: &str) -> Probe {
    let mut os = String::new();
    let mut arch = String::new();
    let mut remote_binary = None;
    let mut remote_version = None;
    for line in stdout.lines() {
        if let Some(v) = line.strip_prefix("OS=") {
            os = v.trim().to_owned();
        } else if let Some(v) = line.strip_prefix("ARCH=") {
            arch = v.trim().to_owned();
        } else if let Some(v) = line.strip_prefix("BIN=") {
            let v = v.trim();
            if !v.is_empty() {
                remote_binary = Some(v.to_owned());
            }
        } else if let Some(v) = line.strip_prefix("VER=") {
            remote_version = parse_cli_version(v);
        }
    }
    let target = target_for_uname(&os, &arch).map(str::to_owned);
    let supported = target.is_some();
    let local = normalize_version(local_version).to_owned();
    let status = if !supported {
        "unsupported"
    } else if remote_binary.is_none() {
        "missing"
    } else if remote_version.as_deref() == Some(local.as_str()) {
        "match"
    } else {
        "mismatch"
    };
    Probe {
        os,
        arch,
        target,
        supported,
        remote_binary,
        remote_version,
        local_version: local,
        status,
    }
}

/// The version in `kumikit --version` output (`"kumikit 0.1.0"` -> `"0.1.0"`).
pub fn parse_cli_version(raw: &str) -> Option<String> {
    let token = raw.split_whitespace().last()?;
    let norm = normalize_version(token);
    (!norm.is_empty()).then(|| norm.to_owned())
}

/// Removes standalone `--start` tokens so stopping a core never starts one.
fn strip_bridge_start(command: &str) -> String {
    command
        .split_whitespace()
        .filter(|tok| *tok != "--start")
        .collect::<Vec<_>>()
        .join(" ")
}

/// `kumikit remote install`: downloads and verifies the release here, stops a running
/// remote core behind the idle gate, streams the archive over `ssh` into
/// `$HOME/.local/bin/kumikit`, and starts the remote core.
pub async fn install(
    ssh: &Path,
    release: &ReleaseClient,
    destination: &str,
    options: &InstallOptions,
    out: &mut dyn Out,
) -> Result<Installed, RemoteError> {
    let probed = probe(ssh, destination).await?;
    let Some(target) = probed.target.as_deref() else {
        return Err(RemoteError::new(
            "unsupported",
            format!(
                "no Kumikit release binary is available for {} {}",
                probed.os, probed.arch
            ),
        ));
    };
    let version = normalize_version(options.version.as_deref().unwrap_or(VERSION)).to_owned();
    let core = release
        .fetch_core_version(&version)
        .await
        .map_err(|e| RemoteError::new("unavailable", e.to_string()))?;
    let Some(asset) = core.assets.get(target) else {
        return Err(RemoteError::new(
            "unsupported",
            format!("release {version} has no core archive for {target}"),
        ));
    };
    if asset.format != "tar.gz" {
        return Err(RemoteError::new(
            "unsupported",
            format!(
                "installing over SSH needs a tar.gz core archive, not {}",
                asset.format
            ),
        ));
    }

    // Download and verify here; a cache serves several hosts.
    let stage = tempfile::tempdir().map_err(|e| RemoteError::new("internal", e.to_string()))?;
    let archive = options
        .cache_dir
        .as_deref()
        .unwrap_or(stage.path())
        .join(format!("kumikit-v{version}-{target}.tar.gz"));
    out.line(&format!(
        "Downloading and verifying Kumikit {version} for {target}..."
    ));
    release
        .download_verified(asset, &archive)
        .await
        .map_err(|e| RemoteError::new("untrusted", e.to_string()))?;
    let bytes = tokio::fs::read(&archive)
        .await
        .map_err(|e| RemoteError::new("internal", e.to_string()))?;

    // Stop a running core first, never starting one (no `--start`) and never interrupting
    // agents unless forced.
    if let Some(existing) = probed.remote_binary.as_deref() {
        let bridge = options
            .bridge_command
            .as_deref()
            .map(strip_bridge_start)
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| format!("{existing} bridge"));
        stop_remote_core(ssh, destination, &bridge, options, out).await?;
    }

    out.line(&format!("Installing on {destination}..."));
    let stdout = run(ssh, destination, INSTALL_STREAM_SCRIPT, Some(&bytes)).await?;
    let mut remote_binary = "$HOME/.local/bin/kumikit".to_owned();
    let mut installed_version = version.clone();
    for line in stdout.lines() {
        if let Some(b) = line.strip_prefix("BIN=")
            && !b.trim().is_empty()
        {
            remote_binary = b.trim().to_owned();
        }
        if let Some(v) = line.strip_prefix("VER=").and_then(parse_cli_version) {
            installed_version = v;
        }
    }

    // One SSH round trip starts the core and proves it answers (avoids tripping
    // `ufw limit 22/tcp`).
    let mut rpc = bridge(ssh, destination, LOCAL_BIN_BRIDGE_COMMAND).map_err(|e| {
        RemoteError::new(
            "unreachable",
            format!("installed kumikit, but starting the core failed: {e}"),
        )
    })?;
    hello_any(&mut rpc).await.map_err(|why| {
        RemoteError::new(
            "unreachable",
            format!("installed kumikit, but starting the core failed: {why}"),
        )
    })?;
    Ok(Installed {
        installed_version,
        remote_binary,
        started_core: true,
    })
}

/// A JSON-RPC client over `ssh <destination> <bridge command>`.
fn bridge(ssh: &Path, destination: &str, command: &str) -> Result<Rpc, RemoteError> {
    let mut cmd = ssh_command(ssh, destination, command)?;
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|e| RemoteError::new("unreachable", format!("cannot start ssh: {e}")))?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(RemoteError::new("internal", "ssh's pipes are missing"));
    };
    // The child is killed when the pipes close; reap it whenever it exits.
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok(Rpc {
        reader: Box::new(BufReader::new(stdout)),
        writer: Box::new(stdin),
        next: 0,
    })
}

/// `core.hello` with this protocol, or again with the one an older core says it speaks,
/// so even a core on another protocol can be stopped cleanly.
async fn hello_any(rpc: &mut Rpc) -> Result<(), String> {
    let mut protocol = PROTOCOL_VERSION.to_string();
    for _ in 0..2 {
        let params = json!({"protocol": protocol,
                            "client": {"name": "kumikit-cli", "version": VERSION}});
        let answer =
            tokio::time::timeout(Duration::from_secs(15), rpc.request("core.hello", params))
                .await
                .map_err(|_| "no answer in time".to_owned())?;
        match answer {
            Ok(_) => return Ok(()),
            Err(e) => match e.message.strip_prefix("core speaks protocol ") {
                Some(theirs) if e.data.code == ErrorCode::ProtocolMismatch => {
                    protocol = theirs.trim().to_owned();
                }
                _ => return Err(e.message),
            },
        }
    }
    Err("the core refused every protocol version".into())
}

/// Stops a running remote core over `bridge` (no core answering: nothing to stop).
async fn stop_remote_core(
    ssh: &Path,
    destination: &str,
    bridge_command: &str,
    options: &InstallOptions,
    out: &mut dyn Out,
) -> Result<(), RemoteError> {
    let Ok(mut rpc) = bridge(ssh, destination, bridge_command) else {
        return Ok(());
    };
    if hello_any(&mut rpc).await.is_err() {
        return Ok(());
    }
    super::update::stop_core(&mut rpc, options.force, options.wait_idle, out)
        .await
        .map_err(|e| {
            let code = if e.code == ErrorCode::Conflict {
                "busy"
            } else {
                "internal"
            };
            RemoteError::new(code, e.message)
        })?;
    // Wait until the remote core has closed its side, so it releases its socket before
    // the new binary starts.
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        rpc.request("core.hello", Value::Null),
    )
    .await;
    Ok(())
}

/// What `kumikit remote` does.
#[derive(Debug, Clone)]
pub enum Action {
    /// `kumikit remote probe`.
    Probe,
    /// `kumikit remote install`.
    Install(InstallOptions),
}

/// Standard error, for progress while stdout carries JSON.
struct Stderr;

impl Out for Stderr {
    #[allow(clippy::print_stderr)]
    fn line(&mut self, text: &str) {
        eprintln!("{text}");
    }
}

/// Runs `kumikit remote <action> <destination>`. With `json`, stdout carries exactly one
/// JSON line: the result, or `{"error":{"code","message"}}` (and the command fails);
/// progress goes to stderr.
pub async fn command(destination: &str, action: Action, json: bool) -> anyhow::Result<()> {
    let ssh = ssh_program(&crate::paths::process_env);
    let mut stdout = super::Stdout;
    let mut stderr = Stderr;
    let out: &mut dyn Out = if json { &mut stderr } else { &mut stdout };
    let result = match action {
        Action::Probe => probe(&ssh, destination).await.map(|p| {
            let human = match p.status {
                "match" => format!("{destination}: kumikit {} matches", p.local_version),
                "missing" => format!("{destination}: no kumikit installed ({} {})", p.os, p.arch),
                "mismatch" => format!(
                    "{destination}: kumikit {} installed, this is {}",
                    p.remote_version.as_deref().unwrap_or("of unknown version"),
                    p.local_version
                ),
                _ => format!("{destination}: no Kumikit release for {} {}", p.os, p.arch),
            };
            (serde_json::to_value(&p), human)
        }),
        Action::Install(options) => {
            let channel = kumikit_registry::release::ReleaseChannel::of_version(
                options.version.as_deref().unwrap_or(VERSION),
            );
            match ReleaseClient::from_env(&crate::paths::process_env, channel) {
                Err(e) => Err(RemoteError::new("unavailable", e.to_string())),
                Ok(release) => install(&ssh, &release, destination, &options, out)
                    .await
                    .map(|i| {
                        let human = format!(
                            "Installed kumikit {} at {} on {destination}; its core is running.",
                            i.installed_version, i.remote_binary
                        );
                        (serde_json::to_value(&i), human)
                    }),
            }
        }
    };
    match result {
        Ok((value, human)) => {
            if json {
                let value = value.map_err(|e| anyhow::anyhow!(e))?;
                stdout.line(&value.to_string());
            } else {
                stdout.line(&human);
            }
            Ok(())
        }
        Err(e) => {
            if json {
                stdout.line(&json!({ "error": e }).to_string());
            }
            Err(e.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_probe_outputs() {
        let missing = parse_probe_output("OS=Linux\nARCH=x86_64\nBIN=\nVER=\n", "0.1.0-m8");
        assert_eq!(missing.status, "missing");
        assert_eq!(missing.target.as_deref(), Some("x86_64-unknown-linux-gnu"));
        assert!(missing.supported);

        let matched = parse_probe_output(
            "OS=Linux\nARCH=aarch64\nBIN=/home/u/.local/bin/kumikit\nVER=kumikit 0.1.0-m8\n",
            "0.1.0-m8",
        );
        assert_eq!(matched.status, "match");
        assert_eq!(matched.remote_version.as_deref(), Some("0.1.0-m8"));

        let mismatch = parse_probe_output(
            "OS=Darwin\nARCH=arm64\nBIN=/usr/local/bin/kumikit\nVER=kumikit 0.1.0-m7.4\n",
            "0.1.0-m8",
        );
        assert_eq!(mismatch.status, "mismatch");
        assert_eq!(mismatch.target.as_deref(), Some("aarch64-apple-darwin"));

        let unsupported = parse_probe_output("OS=OpenBSD\nARCH=amd64\nBIN=\nVER=\n", "0.1.0-m8");
        assert_eq!(unsupported.status, "unsupported");
        assert!(!unsupported.supported);
    }

    #[test]
    fn remote_scripts_are_shell_portable_and_glob_free() {
        for script in [PROBE_SCRIPT, INSTALL_STREAM_SCRIPT] {
            assert!(
                script.starts_with("sh -c '") && script.ends_with('\''),
                "remote script must run via POSIX `sh -c '...'`: {script}"
            );
            let inner = &script["sh -c '".len()..script.len() - 1];
            assert!(
                !inner.contains('\''),
                "single quotes inside `sh -c '...'` break non-POSIX login shells: {script}"
            );
            assert!(
                !inner.contains('*'),
                "remote script must not use shell globs (which fail under zsh NOMATCH): {script}"
            );
            assert!(ssh_args("devbox", script).is_ok(), "{script}");
        }
        assert_eq!(
            strip_bridge_start("$HOME/.local/bin/kumikit bridge --start"),
            "$HOME/.local/bin/kumikit bridge"
        );
    }

    #[test]
    fn destinations_that_read_as_options_are_refused() {
        for ok in ["devbox", "me@10.0.0.5", "me@[::1]", "host.example:22"] {
            assert_eq!(check_destination(ok), Ok(()), "{ok}");
        }
        for bad in ["", "-oProxyCommand=evil", "a b", "a\nb"] {
            assert_eq!(
                check_destination(bad).unwrap_err().code,
                "invalid",
                "{bad:?}"
            );
        }
        assert_eq!(
            ssh_args("devbox", "kumikit bridge").unwrap(),
            [
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "--",
                "devbox",
                "kumikit bridge"
            ]
        );
    }

    #[cfg(unix)]
    struct Capture(Vec<String>);
    #[cfg(unix)]
    impl Out for Capture {
        fn line(&mut self, text: &str) {
            self.0.push(text.to_owned());
        }
    }

    /// The whole install against a fake `ssh` that runs the remote command here in an
    /// isolated `HOME`: verified archive streamed in, plugins placed, core started, and
    /// at most three SSH connections for a fresh host.
    #[cfg(unix)]
    #[tokio::test]
    async fn install_streams_the_verified_archive_to_the_remote_home() {
        use std::collections::BTreeMap;
        use std::os::unix::fs::PermissionsExt;

        use kumikit_package::signature::SigningKey;
        use kumikit_registry::fetch::Fetcher;
        use kumikit_registry::release::{
            Product, Release, ReleaseAsset, ReleaseManifest, current_target, sha256_bytes_hex,
            sign_manifest,
        };

        let dir = tempfile::tempdir().unwrap();
        let remote_home = dir.path().join("remote-home");
        std::fs::create_dir_all(&remote_home).unwrap();
        let (key, _) = SigningKey::generate().unwrap();

        // A tiny fake `kumikit` in a tar.gz: answers --version, and `bridge` answers one
        // core.hello once it was started with `bridge --start`.
        let archive = dir.path().join("kumikit-v0.1.0-m8.tar.gz");
        {
            let f = std::fs::File::create(&archive).unwrap();
            let enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
            let mut tar = tar::Builder::new(enc);
            let script = r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "kumikit 0.1.0-m8"
  exit 0
fi
if [ "$1" = "bridge" ]; then
  if [ "$2" = "--start" ]; then
    touch "$HOME/.kumikit-served"
  fi
  if [ -f "$HOME/.kumikit-served" ]; then
    read -r _line
    echo '{"jsonrpc":"2.0","id":1,"result":{"protocol":"@PROTOCOL@","core":{"version":"0.1.0-m8","name":"remote","os":"linux"},"plugins":[],"capabilities":[]}}'
    exit 0
  fi
  exit 1
fi
"#
            .replace("@PROTOCOL@", &PROTOCOL_VERSION.to_string());
            for (name, bytes, mode) in [
                ("kumikit", script.as_bytes(), 0o755),
                (
                    "core-plugins/example-0.1.0.kkp",
                    b"fake-kkp-payload".as_slice(),
                    0o644,
                ),
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_size(bytes.len() as u64);
                header.set_mode(mode);
                header.set_cksum();
                tar.append_data(&mut header, name, bytes).unwrap();
            }
            tar.into_inner().unwrap().finish().unwrap();
        }
        let archive_bytes = std::fs::read(&archive).unwrap();
        let mut core = BTreeMap::new();
        core.insert(
            current_target().to_owned(),
            ReleaseAsset {
                url: format!("file://{}", archive.display()),
                sha256: sha256_bytes_hex(&archive_bytes),
                size: archive_bytes.len() as u64,
                format: "tar.gz".into(),
            },
        );
        let manifest = ReleaseManifest::single(
            Product::Core,
            Release {
                version: "0.1.0-m8".into(),
                tag: "v0.1.0-m8".into(),
                published_at: "2026-11-25T00:00:00Z".into(),
                notes_url: "https://github.com/kumikit/kumikit/releases/tag/v0.1.0-m8".into(),
                notes: None,
                protocol: kumikit_protocol::PROTOCOL_VERSION.to_string(),
                data_schema: None,
                seed_core: None,
                assets: core,
            },
        );
        let (json, sig) = sign_manifest(&manifest, &key).unwrap();
        let manifest_path = dir.path().join("release.json");
        std::fs::write(&manifest_path, &json).unwrap();
        std::fs::write(dir.path().join("release.json.sig"), &sig).unwrap();

        // Fake `ssh`: skips flags up to `--`, ignores the destination, runs the remote
        // command in an isolated HOME with a clean PATH, and counts connections.
        let fake_ssh = dir.path().join("fake-ssh");
        let ssh_count = dir.path().join("ssh-count");
        let ssh_script = format!(
            "#!/bin/sh\n\
             echo 1 >> \"{}\"\n\
             while [ \"$#\" -gt 0 ]; do\n\
               if [ \"$1\" = \"--\" ]; then shift; break; fi\n\
               shift\n\
             done\n\
             shift\n\
             HOME=\"{}\" PATH=\"/usr/bin:/bin\" exec sh -c \"$1\"\n",
            ssh_count.display(),
            remote_home.display()
        );
        std::fs::write(&fake_ssh, ssh_script).unwrap();
        std::fs::set_permissions(&fake_ssh, std::fs::Permissions::from_mode(0o755)).unwrap();

        let release = ReleaseClient::with_config(
            Fetcher::default(),
            format!("file://{}", manifest_path.display()),
            key.public(),
        );

        let before = probe(&fake_ssh, "devbox").await.unwrap();
        assert_eq!(before.status, "missing");
        let _ = std::fs::remove_file(&ssh_count);

        let cache = dir.path().join("cache");
        let options = InstallOptions {
            version: Some("0.1.0-m8".into()),
            cache_dir: Some(cache.clone()),
            ..InstallOptions::default()
        };
        let installed = install(
            &fake_ssh,
            &release,
            "devbox",
            &options,
            &mut Capture(Vec::new()),
        )
        .await
        .unwrap();
        assert_eq!(installed.installed_version, "0.1.0-m8");
        assert!(installed.started_core);
        let calls = std::fs::read_to_string(&ssh_count).unwrap().lines().count();
        assert!(
            calls <= 3,
            "a fresh install uses at most 3 SSH connections (probe, install, bridge --start), used {calls}"
        );
        assert!(remote_home.join(".local/bin/kumikit").is_file());
        assert_eq!(
            std::fs::read(remote_home.join(".local/share/kumikit/core-plugins/example-0.1.0.kkp"))
                .unwrap(),
            b"fake-kkp-payload"
        );
        // The verified archive stays in the cache for the next host.
        assert!(
            cache
                .join(format!("kumikit-v0.1.0-m8-{}.tar.gz", current_target()))
                .is_file()
        );

        let mut after = probe(&fake_ssh, "devbox").await.unwrap();
        after = parse_probe_output(
            &format!(
                "OS={}\nARCH={}\nBIN={}\nVER=kumikit {}\n",
                after.os,
                after.arch,
                after.remote_binary.unwrap(),
                after.remote_version.unwrap()
            ),
            "0.1.0-m8",
        );
        assert_eq!(after.status, "match");
    }
}
