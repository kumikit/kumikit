//! Cores reached through the system `ssh` (`docs/spec/02-protocol.md#stdio-over-ssh`,
//! [ADR 0017](../../../docs/decisions/0017-shell-remote-profiles-and-ssh.md)).
//!
//! The shell runs `ssh -T -o BatchMode=yes … -- <destination> <command>` with no shell in
//! between; on the far side `kumikit bridge` copies lines to that machine's local core.
//! `BatchMode` means ssh never prompts: a window has no terminal to answer in.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader};
use tokio::process::{Child, Command};

/// The remote command when a profile names none: finds `kumikit` on `PATH` or in
/// `$HOME/.local/bin/kumikit` and runs `bridge --start` so the remote core starts
/// automatically when none is running. Wrapped in `sh -c '...'` with no embedded single
/// quotes or globs so it works under any remote login shell (`bash`, `zsh`, `fish`, etc.).
pub const DEFAULT_COMMAND: &str = concat!(
    "sh -c '",
    "BIN=$(command -v kumikit 2>/dev/null || true); ",
    "if [ -z \"$BIN\" ] && [ -x \"$HOME/.local/bin/kumikit\" ]; then BIN=\"$HOME/.local/bin/kumikit\"; fi; ",
    "if [ -z \"$BIN\" ]; then echo \"kumikit: command not found\" >&2; exit 127; fi; ",
    "exec \"$BIN\" bridge --start",
    "'"
);

/// The `ssh` program: `KUMIKIT_SSH`, or `ssh` found on `PATH` when started.
pub fn program(env: impl Fn(&str) -> Option<String>) -> PathBuf {
    env("KUMIKIT_SSH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "ssh.exe" } else { "ssh" }))
}

/// Why a destination or command is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SshError {
    /// The destination could be read as an option, or holds whitespace or control
    /// characters.
    #[error(
        "an SSH destination is a host name, user@host, or a Host from ~/.ssh/config, without spaces and not starting with -"
    )]
    BadDestination,
    /// The remote command holds control characters or is empty.
    #[error("the remote command must be one line")]
    BadCommand,
}

/// Checks a destination: not empty, no leading `-`, no whitespace or control characters.
pub fn check_destination(destination: &str) -> Result<(), SshError> {
    let ok = !destination.is_empty()
        && destination.len() <= 255
        && !destination.starts_with('-')
        && !destination
            .chars()
            .any(|c| c.is_whitespace() || c.is_control());
    if ok {
        Ok(())
    } else {
        Err(SshError::BadDestination)
    }
}

/// Checks a remote command: one non-empty line.
pub fn check_command(command: &str) -> Result<(), SshError> {
    if command.trim().is_empty() || command.chars().any(char::is_control) {
        Err(SshError::BadCommand)
    } else {
        Ok(())
    }
}

/// The arguments given to `ssh`, exactly.
pub fn args(destination: &str, command: &str) -> Result<Vec<String>, SshError> {
    check_destination(destination)?;
    check_command(command)?;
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

/// The arguments given to `ssh` to forward its stdio to `127.0.0.1:<port>` on the
/// destination (`ssh -W`, for port proxies; ADR 0042).
pub fn forward_args(destination: &str, port: u16) -> Result<Vec<String>, SshError> {
    check_destination(destination)?;
    Ok(vec![
        "-T".into(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-W".into(),
        format!("127.0.0.1:{port}"),
        "--".into(),
        destination.into(),
    ])
}

/// Starts `ssh -W` to `127.0.0.1:<port>` on `destination`; like [`spawn`].
pub fn spawn_forward(program: &Path, destination: &str, port: u16) -> std::io::Result<SshStream> {
    let args = forward_args(destination, port)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    spawn_args(program, args)
}

/// A running `ssh`: its stdio as one stream, and what it wrote on stderr.
#[derive(Debug)]
pub struct SshStream {
    /// ssh's stdout: what the core sends.
    pub stdout: tokio::process::ChildStdout,
    /// ssh's stdin: what the client sends. Dropping it ends the connection.
    pub stdin: tokio::process::ChildStdin,
    /// ssh's stderr, for explaining a failure.
    pub stderr: Stderr,
}

/// What ssh wrote on stderr, and whether it has finished writing.
#[derive(Debug, Clone)]
pub struct Stderr {
    text: Arc<Mutex<String>>,
    done: tokio::sync::watch::Receiver<bool>,
}

impl Stderr {
    /// The reason to show when the connection ended: ssh's own message if it wrote one.
    /// Waits up to 2 s for ssh to finish writing it, since its stdout can close first.
    pub async fn explain(&self, reason: String) -> String {
        match self.written().await {
            Some(s) => format!("ssh: {s}"),
            None => reason,
        }
    }

    /// Like [`Stderr::explain`] for `wsl.exe`: decodes any stray NUL bytes and prefixes
    /// with `wsl: `.
    pub async fn explain_wsl(&self, reason: String) -> String {
        match self.written().await {
            Some(s) => {
                let cleaned = s.replace('\0', "");
                let trimmed = cleaned.trim();
                if trimmed.is_empty() {
                    reason
                } else {
                    format!("wsl: {trimmed}")
                }
            }
            None => reason,
        }
    }

    /// Like [`Stderr::explain`] for the local `kumikit bridge`: its error message (for
    /// example a core that refused to start) without the `Error: ` prefix.
    pub async fn explain_local(&self, reason: String) -> String {
        match self.written().await {
            Some(s) => s.strip_prefix("Error: ").unwrap_or(&s).to_owned(),
            None => reason,
        }
    }

    /// What the program wrote, trimmed; `None` when nothing. Waits up to 2 s for it to
    /// finish writing.
    pub async fn written(&self) -> Option<String> {
        let mut done = self.done.clone();
        let _ =
            tokio::time::timeout(std::time::Duration::from_secs(2), done.wait_for(|d| *d)).await;
        let s = self.text.lock().unwrap_or_else(|p| p.into_inner());
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_owned())
    }
}

/// Suppresses spawning a visible console window for child CLI processes (such as
/// `ssh.exe`) when called from the Windows GUI desktop shell.
pub(crate) fn configure_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Starts `ssh`. The child is killed when its stream is dropped and it is reaped in the
/// background.
pub fn spawn(program: &Path, destination: &str, command: &str) -> std::io::Result<SshStream> {
    let args = args(destination, command)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    spawn_args(program, args)
}

/// Starts `program` with `args` and its stdio as one stream: `ssh`, or the local core's
/// `kumikit bridge --start` ([`crate::local`]). The child ends when its stdin closes and
/// is reaped in the background.
pub fn spawn_args<I, S>(program: &Path, args: I) -> std::io::Result<SshStream>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    spawn_args_env(program, args, std::iter::empty::<(&str, &str)>())
}

/// Like [`spawn_args`], also setting extra environment variables on the spawned process
/// (for example `WSL_UTF8=1` for `wsl.exe`).
pub fn spawn_args_env<I, S, E, K, V>(program: &Path, args: I, envs: E) -> std::io::Result<SshStream>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
    E: IntoIterator<Item = (K, V)>,
    K: AsRef<std::ffi::OsStr>,
    V: AsRef<std::ffi::OsStr>,
{
    let mut cmd = Command::new(program);
    cmd.args(args)
        .envs(envs)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_no_window(&mut cmd);
    let mut child: Child = cmd.spawn().map_err(|e| {
        std::io::Error::new(e.kind(), format!("cannot start {}: {e}", program.display()))
    })?;
    let missing = || std::io::Error::other("child pipes are missing");
    let stdin = child.stdin.take().ok_or_else(missing)?;
    let stdout = child.stdout.take().ok_or_else(missing)?;
    let errors = child.stderr.take().ok_or_else(missing)?;
    let text = Arc::new(Mutex::new(String::new()));
    let collected = Arc::clone(&text);
    let (done_tx, done) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        let mut lines = BufReader::new(errors).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let mut s = collected.lock().unwrap_or_else(|p| p.into_inner());
            if s.len() < 4096 {
                if !s.is_empty() {
                    s.push('\n');
                }
                s.push_str(line.trim());
            }
        }
        // stderr closed: ssh is exiting. Reap it.
        let _ = done_tx.send(true);
        let _ = child.wait().await;
    });
    Ok(SshStream {
        stdout,
        stdin,
        stderr: Stderr { text, done },
    })
}

/// Checks that an SSH destination reaches a core: sends `core.hello` and waits for any
/// answer (a version mismatch still proves a core is there).
pub async fn check<R, W>(read: R, mut write: W, stderr: &Stderr) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    use tokio::io::AsyncWriteExt;
    let hello = serde_json::json!({"jsonrpc": "2.0", "id": 0, "method": "core.hello",
        "params": {"protocol": kumikit_protocol::PROTOCOL_VERSION.to_string(),
                   "client": {"name": "kumikit-desktop", "version": crate::VERSION}}});
    let attempt = async {
        write
            .write_all(format!("{hello}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        write.flush().await.map_err(|e| e.to_string())?;
        let mut lines = BufReader::new(read).lines();
        match lines.next_line().await {
            Ok(Some(line)) if line.contains("\"id\":0") => Ok(()),
            Ok(Some(_)) => Err("the far side did not answer like a Kumikit core".to_owned()),
            _ => Err("the connection closed".to_owned()),
        }
    };
    match tokio::time::timeout(crate::remote::CONNECT_TIMEOUT, attempt).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(reason)) => Err(stderr.explain(reason).await),
        Err(_) => Err(stderr.explain("no answer in time".into()).await),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destinations() {
        for ok in ["devbox", "me@10.0.0.5", "me@[::1]", "host.example:22"] {
            assert_eq!(check_destination(ok), Ok(()), "{ok}");
        }
        for bad in ["", "-oProxyCommand=evil", "a b", "a\nb", "a\tb"] {
            assert_eq!(
                check_destination(bad),
                Err(SshError::BadDestination),
                "{bad:?}"
            );
        }
        assert_eq!(check_command("kumikit bridge"), Ok(()));
        assert_eq!(check_command("  "), Err(SshError::BadCommand));
        assert_eq!(check_command("a\nb"), Err(SshError::BadCommand));
    }

    #[test]
    fn the_arguments_are_exact() {
        assert_eq!(
            args("devbox", DEFAULT_COMMAND).unwrap(),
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
                DEFAULT_COMMAND
            ]
        );
        assert!(args("-x", DEFAULT_COMMAND).is_err());
    }

    #[test]
    fn port_forwarding_arguments_are_exact() {
        assert_eq!(
            forward_args("devbox", 5173).unwrap(),
            [
                "-T",
                "-o",
                "BatchMode=yes",
                "-W",
                "127.0.0.1:5173",
                "--",
                "devbox"
            ]
        );
        assert!(forward_args("-oProxyCommand=x", 80).is_err());
    }

    #[test]
    fn the_program_can_be_overridden() {
        assert_eq!(
            program(|_| Some("/x/fake-ssh".into())),
            PathBuf::from("/x/fake-ssh")
        );
        assert!(program(|_| None).to_string_lossy().starts_with("ssh"));
    }
}
