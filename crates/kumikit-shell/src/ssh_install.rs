//! Installing a matching core on an SSH host, for the `ssh_probe` and `ssh_sync` commands
//! (`docs/spec/06-client.md#multiple-cores`,
//! [ADR 0053](../../../docs/decisions/0053-core-and-client-release-independently.md)).
//!
//! The work is done by the local core's `kumikit` CLI (the installed one): `kumikit
//! remote probe|install <destination> --json`, which downloads and verifies the release
//! on this machine and streams it over the system `ssh` ([ADR 0032](../../../docs/decisions/0032-ssh-remote-core-sync.md)).
//! The shell only resolves a saved profile to its destination, so the webview never
//! learns it, and points the profile at the installed binary afterwards.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::connections::CommandError;
use crate::profiles::{Kind, Profiles};
use crate::ssh;
use crate::wsl;

/// The remote command for the binary `kumikit remote install` puts in `$HOME/.local/bin`.
pub const LOCAL_BIN_BRIDGE_COMMAND: &str = "$HOME/.local/bin/kumikit bridge --start";

/// The same without `--start`, saved by older versions.
const LEGACY_LOCAL_BIN_BRIDGE_COMMAND: &str = "$HOME/.local/bin/kumikit bridge";

/// Target of an `ssh_probe` or `ssh_sync` call: either a saved SSH profile name (so the
/// webview never learns its destination) or a new destination being added.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTargetRequest {
    /// Saved SSH profile name.
    #[serde(default)]
    pub profile: Option<String>,
    /// New SSH destination (`user@host` or `~/.ssh/config` host), when not yet saved.
    #[serde(default)]
    pub destination: Option<String>,
    /// Optional custom remote bridge command.
    #[serde(default)]
    pub command: Option<String>,
    /// When true (default), refuse with `busy` while remote agents are working instead of
    /// stopping the running remote core.
    #[serde(default = "default_true")]
    pub if_idle: bool,
}

fn default_true() -> bool {
    true
}

/// Result of `ssh_probe`: `kumikit remote probe --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshProbeResult {
    /// Remote `uname -s` (for example `Linux` or `Darwin`).
    pub os: String,
    /// Remote `uname -m` (for example `x86_64` or `aarch64`).
    pub arch: String,
    /// The release target for that platform, if there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Whether official Kumikit core archives exist for that platform.
    pub supported: bool,
    /// The `kumikit` found on the remote host, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_binary: Option<String>,
    /// Its `kumikit --version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_version: Option<String>,
    /// The local `kumikit`'s version: the one `ssh_sync` installs.
    pub local_version: String,
    /// `match`, `missing`, `mismatch` or `unsupported`.
    pub status: String,
}

/// Result of `ssh_sync`: `kumikit remote install --json`, plus the profile change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshSyncResult {
    /// The version now installed on the remote host.
    pub installed_version: String,
    /// Where (`$HOME/.local/bin/kumikit`, expanded).
    pub remote_binary: String,
    /// Whether the remote core answered after the install.
    pub started_core: bool,
    /// The saved profile's new command, when it was the default (or the older default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_command: Option<String>,
}

/// Target of a `wsl_probe` or `wsl_sync` call: either a saved WSL profile name (so the
/// webview never learns its distro) or a new distribution being added.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WslTargetRequest {
    /// Saved WSL profile name.
    #[serde(default)]
    pub profile: Option<String>,
    /// New WSL distribution name, when not yet saved.
    #[serde(default)]
    pub distro: Option<String>,
    /// Optional custom bridge command.
    #[serde(default)]
    pub command: Option<String>,
    /// When true (default), refuse with `busy` while agents are working instead of
    /// stopping the running WSL core.
    #[serde(default = "default_true")]
    pub if_idle: bool,
}

struct ResolvedTarget {
    profile_name: Option<String>,
    destination: String,
    command: Option<String>,
}

fn resolve_target(
    profiles: &Profiles,
    req: &SshTargetRequest,
) -> Result<ResolvedTarget, CommandError> {
    if let Some(name) = req.profile.as_deref().filter(|s| !s.trim().is_empty()) {
        let profile = profiles.get(name)?;
        match profile.kind {
            Kind::Ssh {
                destination,
                command,
                ..
            } => Ok(ResolvedTarget {
                profile_name: Some(profile.name),
                destination,
                command,
            }),
            Kind::Tls { .. } | Kind::Wsl { .. } => Err(CommandError::new(
                "invalid",
                format!("core `{name}` is not an SSH profile"),
            )),
        }
    } else if let Some(dest) = req.destination.as_deref().filter(|s| !s.trim().is_empty()) {
        ssh::check_destination(dest).map_err(|e| CommandError::new("invalid", e.to_string()))?;
        Ok(ResolvedTarget {
            profile_name: None,
            destination: dest.to_owned(),
            command: req.command.clone().filter(|c| !c.trim().is_empty()),
        })
    } else {
        Err(CommandError::new(
            "invalid",
            "provide either an SSH profile name or an SSH destination",
        ))
    }
}

fn resolve_wsl_target(
    profiles: &Profiles,
    req: &WslTargetRequest,
) -> Result<ResolvedTarget, CommandError> {
    if let Some(name) = req.profile.as_deref().filter(|s| !s.trim().is_empty()) {
        let profile = profiles.get(name)?;
        match profile.kind {
            Kind::Wsl {
                distro, command, ..
            } => Ok(ResolvedTarget {
                profile_name: Some(profile.name),
                destination: distro,
                command,
            }),
            Kind::Tls { .. } | Kind::Ssh { .. } => Err(CommandError::new(
                "invalid",
                format!("core `{name}` is not a WSL profile"),
            )),
        }
    } else if let Some(distro) = req.distro.as_deref().filter(|s| !s.trim().is_empty()) {
        wsl::check_distro(distro).map_err(|e| CommandError::new("invalid", e.to_string()))?;
        Ok(ResolvedTarget {
            profile_name: None,
            destination: distro.to_owned(),
            command: req.command.clone().filter(|c| !c.trim().is_empty()),
        })
    } else {
        Err(CommandError::new(
            "invalid",
            "provide either a WSL profile name or a WSL distribution name",
        ))
    }
}

/// The arguments of `kumikit remote probe`.
fn probe_args(destination: &str, wsl: bool) -> Vec<String> {
    let mut args: Vec<String> = ["remote", "probe", "--json"].map(str::to_owned).to_vec();
    if wsl {
        args.push("--wsl".into());
    }
    args.push("--".into());
    args.push(destination.to_owned());
    args
}

/// The arguments of `kumikit remote install`.
fn install_args(
    destination: &str,
    bridge_command: Option<&str>,
    if_idle: bool,
    cache_dir: &Path,
    wsl: bool,
) -> Vec<String> {
    let mut args: Vec<String> = ["remote", "install", "--json", "--cache-dir"]
        .map(str::to_owned)
        .to_vec();
    args.push(cache_dir.to_string_lossy().into_owned());
    if wsl {
        args.push("--wsl".into());
    }
    if let Some(command) = bridge_command {
        args.push("--bridge-command".into());
        args.push(command.to_owned());
    }
    if !if_idle {
        args.push("--force".into());
    }
    args.push("--".into());
    args.push(destination.to_owned());
    args
}

/// Inspects a remote SSH host's OS, architecture and installed `kumikit` version.
pub async fn probe(
    core_bin: &Path,
    ssh_program: &Path,
    profiles: &Profiles,
    req: &SshTargetRequest,
) -> Result<SshProbeResult, CommandError> {
    let target = resolve_target(profiles, req)?;
    run_cli(
        core_bin,
        "KUMIKIT_SSH",
        ssh_program,
        &probe_args(&target.destination, false),
    )
    .await
}

/// Inspects a WSL distribution's OS, architecture and installed `kumikit` version.
pub async fn probe_wsl(
    core_bin: &Path,
    wsl_program: &Path,
    profiles: &Profiles,
    req: &WslTargetRequest,
) -> Result<SshProbeResult, CommandError> {
    let target = resolve_wsl_target(profiles, req)?;
    run_cli(
        core_bin,
        "KUMIKIT_WSL",
        wsl_program,
        &probe_args(&target.destination, true),
    )
    .await
}

/// Installs the local `kumikit`'s version on the host and starts its core, then points a
/// saved profile that used the default command at the installed binary (non-interactive
/// SSH shells often leave `$HOME/.local/bin` off `PATH`).
pub async fn sync(
    core_bin: &Path,
    ssh_program: &Path,
    profiles: &Profiles,
    client_dir: &Path,
    req: &SshTargetRequest,
) -> Result<SshSyncResult, CommandError> {
    let target = resolve_target(profiles, req)?;
    let args = install_args(
        &target.destination,
        target.command.as_deref(),
        req.if_idle,
        &client_dir.join("remote-cache"),
        false,
    );
    let mut result: SshSyncResult = run_cli(core_bin, "KUMIKIT_SSH", ssh_program, &args).await?;
    if let Some(name) = target.profile_name.as_deref()
        && matches!(
            target.command.as_deref(),
            None | Some(LEGACY_LOCAL_BIN_BRIDGE_COMMAND)
        )
    {
        let command = LOCAL_BIN_BRIDGE_COMMAND.to_owned();
        profiles.update_ssh(name, Some(Some(command.clone())), None)?;
        result.updated_command = Some(command);
    }
    Ok(result)
}

/// Installs the local `kumikit`'s version inside a WSL distribution and starts its core,
/// then points a saved WSL profile that used the default command at the installed binary.
pub async fn sync_wsl(
    core_bin: &Path,
    wsl_program: &Path,
    profiles: &Profiles,
    client_dir: &Path,
    req: &WslTargetRequest,
) -> Result<SshSyncResult, CommandError> {
    let target = resolve_wsl_target(profiles, req)?;
    let args = install_args(
        &target.destination,
        target.command.as_deref(),
        req.if_idle,
        &client_dir.join("remote-cache"),
        true,
    );
    let mut result: SshSyncResult = run_cli(core_bin, "KUMIKIT_WSL", wsl_program, &args).await?;
    if let Some(name) = target.profile_name.as_deref()
        && matches!(
            target.command.as_deref(),
            None | Some(LEGACY_LOCAL_BIN_BRIDGE_COMMAND)
        )
    {
        let command = LOCAL_BIN_BRIDGE_COMMAND.to_owned();
        profiles.update_wsl(name, Some(Some(command.clone())), None)?;
        result.updated_command = Some(command);
    }
    Ok(result)
}

/// Runs the local `kumikit` with `args` and `program_env` (`KUMIKIT_SSH` or
/// `KUMIKIT_WSL`), and reads its one JSON line.
async fn run_cli<T: DeserializeOwned>(
    core_bin: &Path,
    program_env: &str,
    program: &Path,
    args: &[String],
) -> Result<T, CommandError> {
    if !core_bin.is_file() {
        return Err(CommandError::new(
            "internal",
            format!("the local kumikit is missing: {}", core_bin.display()),
        ));
    }
    let mut cmd = Command::new(core_bin);
    cmd.args(args)
        .env(program_env, program)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    ssh::configure_no_window(&mut cmd);
    let output = tokio::time::timeout(Duration::from_secs(600), cmd.output())
        .await
        .map_err(|_| CommandError::new("unreachable", "installing remote core timed out"))?
        .map_err(|e| CommandError::new("internal", format!("cannot run kumikit: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_cli_output(&stdout).unwrap_or_else(|| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim().trim_start_matches("Error: ");
        Err(CommandError::new(
            "internal",
            if detail.is_empty() {
                format!("kumikit exited with {}", output.status)
            } else {
                detail.to_owned()
            },
        ))
    })
}

/// Reads the last JSON line of `kumikit remote … --json`: a result, or
/// `{"error":{"code","message"}}`. `None` when there is no JSON line.
fn parse_cli_output<T: DeserializeOwned>(stdout: &str) -> Option<Result<T, CommandError>> {
    #[derive(Deserialize)]
    struct Failure {
        error: Failed,
    }
    #[derive(Deserialize)]
    struct Failed {
        code: String,
        message: String,
    }
    let line = stdout.lines().rev().find(|l| !l.trim().is_empty())?;
    if let Ok(Failure { error }) = serde_json::from_str::<Failure>(line) {
        return Some(Err(CommandError::new(
            error_code(&error.code),
            error.message,
        )));
    }
    Some(
        serde_json::from_str::<T>(line).map_err(|e| {
            CommandError::new("internal", format!("unexpected answer from kumikit: {e}"))
        }),
    )
}

/// The command error code for a `kumikit remote` error code.
fn error_code(code: &str) -> &'static str {
    match code {
        "invalid" => "invalid",
        "unreachable" => "unreachable",
        "unsupported" => "unsupported",
        "unavailable" => "unavailable",
        "untrusted" => "untrusted",
        "busy" => "busy",
        _ => "internal",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cli_arguments_are_exact() {
        assert_eq!(
            probe_args("devbox", false),
            ["remote", "probe", "--json", "--", "devbox"]
        );
        assert_eq!(
            probe_args("Ubuntu-24.04", true),
            ["remote", "probe", "--json", "--wsl", "--", "Ubuntu-24.04"]
        );
        assert_eq!(
            install_args(
                "me@devbox",
                Some("kumikit bridge --start"),
                false,
                Path::new("/c/remote-cache"),
                false,
            ),
            [
                "remote",
                "install",
                "--json",
                "--cache-dir",
                "/c/remote-cache",
                "--bridge-command",
                "kumikit bridge --start",
                "--force",
                "--",
                "me@devbox"
            ]
        );
        assert_eq!(
            install_args("devbox", None, true, Path::new("/c"), false),
            [
                "remote",
                "install",
                "--json",
                "--cache-dir",
                "/c",
                "--",
                "devbox"
            ]
        );
        assert_eq!(
            install_args("Ubuntu-24.04", None, true, Path::new("/c"), true),
            [
                "remote",
                "install",
                "--json",
                "--cache-dir",
                "/c",
                "--wsl",
                "--",
                "Ubuntu-24.04"
            ]
        );
    }

    #[test]
    fn results_and_errors_are_read_from_the_last_json_line() {
        let probe: SshProbeResult = parse_cli_output(
            "{\"os\":\"Linux\",\"arch\":\"x86_64\",\"target\":\"x86_64-unknown-linux-gnu\",\
             \"supported\":true,\"localVersion\":\"0.2.0\",\"status\":\"missing\"}\n",
        )
        .unwrap()
        .unwrap();
        assert_eq!(probe.status, "missing");
        assert_eq!(probe.remote_binary, None);

        let busy = parse_cli_output::<SshSyncResult>(
            "{\"error\":{\"code\":\"busy\",\"message\":\"refusing to interrupt 1 active turn(s)\"}}\n",
        )
        .unwrap()
        .unwrap_err();
        assert_eq!(busy.code, "busy");
        assert_eq!(busy.message, "refusing to interrupt 1 active turn(s)");

        let odd =
            parse_cli_output::<SshSyncResult>("{\"error\":{\"code\":\"new\",\"message\":\"m\"}}")
                .unwrap()
                .unwrap_err();
        assert_eq!(odd.code, "internal");
        assert!(parse_cli_output::<SshSyncResult>("\n").is_none());
    }

    /// The whole path through a fake bundled `kumikit`: the destination of a saved profile
    /// reaches the CLI with `KUMIKIT_SSH`, and a profile on the default command is pointed
    /// at the installed binary.
    #[cfg(unix)]
    #[tokio::test]
    async fn sync_runs_the_bundled_cli_and_updates_a_default_profile() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("args");
        let bin = dir.path().join("kumikit");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\necho \"$KUMIKIT_SSH $*\" > \"{}\"\n\
                 echo progress >&2\n\
                 echo '{{\"installedVersion\":\"0.2.0\",\"remoteBinary\":\"/home/me/.local/bin/kumikit\",\"startedCore\":true}}'\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        let profiles = Profiles::new(dir.path());
        profiles
            .add(crate::profiles::Profile {
                name: "devbox".into(),
                label: "Devbox".into(),
                kind: Kind::Ssh {
                    destination: "me@devbox".into(),
                    command: None,
                    auto_sync: false,
                },
            })
            .unwrap();
        let request = SshTargetRequest {
            profile: Some("devbox".into()),
            destination: None,
            command: None,
            if_idle: true,
        };
        let result = sync(&bin, Path::new("/x/ssh"), &profiles, dir.path(), &request)
            .await
            .unwrap();
        assert_eq!(result.installed_version, "0.2.0");
        assert_eq!(
            result.updated_command.as_deref(),
            Some(LOCAL_BIN_BRIDGE_COMMAND)
        );
        let args = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            args.trim(),
            format!(
                "/x/ssh remote install --json --cache-dir {}/remote-cache -- me@devbox",
                dir.path().display()
            )
        );
        match profiles.get("devbox").unwrap().kind {
            Kind::Ssh { command, .. } => {
                assert_eq!(command.as_deref(), Some(LOCAL_BIN_BRIDGE_COMMAND))
            }
            Kind::Tls { .. } | Kind::Wsl { .. } => panic!("not an SSH profile"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn sync_wsl_runs_the_bundled_cli_and_updates_a_default_profile() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("args");
        let bin = dir.path().join("kumikit");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\necho \"$KUMIKIT_WSL $*\" > \"{}\"\n\
                 echo progress >&2\n\
                 echo '{{\"installedVersion\":\"0.2.0\",\"remoteBinary\":\"/home/me/.local/bin/kumikit\",\"startedCore\":true}}'\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        let profiles = Profiles::new(dir.path());
        profiles
            .add(crate::profiles::Profile {
                name: "ubuntu".into(),
                label: "Ubuntu".into(),
                kind: Kind::Wsl {
                    distro: "Ubuntu-24.04".into(),
                    command: None,
                    auto_sync: false,
                },
            })
            .unwrap();
        let request = WslTargetRequest {
            profile: Some("ubuntu".into()),
            distro: None,
            command: None,
            if_idle: true,
        };
        let result = sync_wsl(&bin, Path::new("/x/wsl"), &profiles, dir.path(), &request)
            .await
            .unwrap();
        assert_eq!(result.installed_version, "0.2.0");
        assert_eq!(
            result.updated_command.as_deref(),
            Some(LOCAL_BIN_BRIDGE_COMMAND)
        );
        let args = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            args.trim(),
            format!(
                "/x/wsl remote install --json --cache-dir {}/remote-cache --wsl -- Ubuntu-24.04",
                dir.path().display()
            )
        );
        match profiles.get("ubuntu").unwrap().kind {
            Kind::Wsl { command, .. } => {
                assert_eq!(command.as_deref(), Some(LOCAL_BIN_BRIDGE_COMMAND))
            }
            Kind::Tls { .. } | Kind::Ssh { .. } => panic!("not a WSL profile"),
        }
    }
}
