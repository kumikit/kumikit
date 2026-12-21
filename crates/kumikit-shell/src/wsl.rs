//! Cores reached directly inside Windows Subsystem for Linux through `wsl.exe`
//! (`docs/spec/02-protocol.md#stdio-over-wsl`,
//! [ADR 0055](../../../docs/decisions/0055-windows-wsl-stdio-profiles.md)).
//!
//! On Windows, the shell runs `wsl.exe -d <distro> --exec sh -c <command>` directly over
//! stdio without needing `sshd`, SSH keys, or open ports. Inside WSL, `kumikit bridge
//! --start` connects to (or starts detached) that distribution's local core.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use crate::ssh::{self, SshStream};

/// The default Linux command run inside a WSL distribution when a profile names none:
/// starts in `$HOME`, locates `kumikit` on `PATH` or in `$HOME/.local/bin/kumikit`, and
/// runs `bridge --start` so the WSL core starts automatically when none is running.
pub const DEFAULT_COMMAND: &str = concat!(
    "cd \"$HOME\" 2>/dev/null || true; ",
    "BIN=$(command -v kumikit 2>/dev/null || true); ",
    "if [ -z \"$BIN\" ] && [ -x \"$HOME/.local/bin/kumikit\" ]; then BIN=\"$HOME/.local/bin/kumikit\"; fi; ",
    "if [ -z \"$BIN\" ]; then echo \"kumikit: command not found\" >&2; exit 127; fi; ",
    "exec \"$BIN\" bridge --start"
);

/// The `wsl` program: `KUMIKIT_WSL`, or `wsl.exe` on Windows (`wsl` elsewhere).
pub fn program(env: impl Fn(&str) -> Option<String>) -> PathBuf {
    env("KUMIKIT_WSL")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "wsl.exe" } else { "wsl" }))
}

/// Why a WSL distribution name or command is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WslError {
    /// The distribution name is empty, starts with `-`, has leading/trailing whitespace,
    /// or contains control characters.
    #[error("a WSL distribution name must be non-empty, without leading - or control characters")]
    BadDistro,
    /// The command holds control characters or is empty.
    #[error("the WSL command must be one line")]
    BadCommand,
}

/// Checks a WSL distribution name.
pub fn check_distro(distro: &str) -> Result<(), WslError> {
    let ok = !distro.is_empty()
        && distro.len() <= 255
        && distro.trim() == distro
        && !distro.starts_with('-')
        && !distro.chars().any(char::is_control);
    if ok { Ok(()) } else { Err(WslError::BadDistro) }
}

/// Checks a WSL command: one non-empty line.
pub fn check_command(command: &str) -> Result<(), WslError> {
    if command.trim().is_empty() || command.chars().any(char::is_control) {
        Err(WslError::BadCommand)
    } else {
        Ok(())
    }
}

/// The exact arguments passed to `wsl.exe` for bridging into `distro`.
/// Uses `--exec` (not `--`) so `wsl.exe` parses arguments via `CommandLineToArgvW` and
/// runs `sh -c <command>` directly without an outer `$SHELL -c` expansion pass.
pub fn args(distro: &str, command: &str) -> Result<Vec<String>, WslError> {
    check_distro(distro)?;
    check_command(command)?;
    Ok(vec![
        "-d".into(),
        distro.into(),
        "--exec".into(),
        "sh".into(),
        "-c".into(),
        command.into(),
    ])
}

/// Decodes stdout/stderr emitted by `wsl.exe`, handling both UTF-16LE (the default
/// encoding of `wsl.exe --list` on Windows, with or without BOM) and UTF-8.
pub fn decode_output(bytes: &[u8]) -> String {
    let text = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        String::from_utf16_lossy(&units)
    } else if bytes.len() >= 2
        && bytes.len().is_multiple_of(2)
        && bytes[1..].iter().step_by(2).any(|&b| b == 0)
    {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes)
            .trim_start_matches('\u{FEFF}')
            .to_owned()
    };
    text.replace('\0', "")
}

/// Parses the output of `wsl.exe --list --quiet` into unique distribution names.
pub fn parse_distro_list(bytes: &[u8]) -> Vec<String> {
    let decoded = decode_output(bytes);
    let mut distros = Vec::new();
    for line in decoded.lines() {
        let name = line.trim();
        if !name.is_empty() && !distros.iter().any(|existing| existing == name) {
            distros.push(name.to_owned());
        }
    }
    distros
}

/// Lists installed WSL distributions via `wsl.exe --list --quiet`.
pub async fn list_distros(program: &Path) -> Result<Vec<String>, String> {
    let mut cmd = Command::new(program);
    cmd.args(["--list", "--quiet"])
        .env("WSL_UTF8", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    ssh::configure_no_window(&mut cmd);
    let output = tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .map_err(|_| "listing WSL distributions timed out".to_owned())?
        .map_err(|e| format!("cannot start {}: {e}", program.display()))?;
    if !output.status.success() {
        let err = decode_output(&output.stderr);
        let msg = err.trim();
        if msg.is_empty() {
            return Err(format!("wsl exited with status {}", output.status));
        }
        return Err(format!("wsl: {msg}"));
    }
    Ok(parse_distro_list(&output.stdout))
}

/// Starts `wsl.exe -d <distro> --exec sh -c <command>` with piped stdio. The child ends when
/// its stdin closes and is reaped in the background.
pub fn spawn(program: &Path, distro: &str, command: &str) -> std::io::Result<SshStream> {
    let args = args(distro, command)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    ssh::spawn_args_env(program, args, [("WSL_UTF8", "1")])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distro_and_command_validation() {
        for ok in ["Ubuntu", "Ubuntu-24.04", "Debian", "Arch Linux"] {
            assert_eq!(check_distro(ok), Ok(()), "{ok}");
        }
        for bad in [
            "", " ", " Ubuntu", "Ubuntu ", "-d", "--exec", "a\nb", "a\0b",
        ] {
            assert_eq!(check_distro(bad), Err(WslError::BadDistro), "{bad:?}");
        }
        assert!(check_command(DEFAULT_COMMAND).is_ok());
        assert_eq!(check_command(""), Err(WslError::BadCommand));
        assert_eq!(check_command("a\nb"), Err(WslError::BadCommand));
    }

    #[test]
    fn builds_exact_wsl_args() {
        assert_eq!(
            args("Ubuntu-24.04", "$HOME/.local/bin/kumikit bridge --start").unwrap(),
            [
                "-d",
                "Ubuntu-24.04",
                "--exec",
                "sh",
                "-c",
                "$HOME/.local/bin/kumikit bridge --start"
            ]
        );
    }

    #[test]
    fn parses_utf8_and_utf16le_distro_lists() {
        // Plain UTF-8 with CRLF and duplicates.
        assert_eq!(
            parse_distro_list(b"Ubuntu-24.04\r\n\r\nDebian\r\nUbuntu-24.04\r\n"),
            vec!["Ubuntu-24.04", "Debian"]
        );

        // UTF-16LE with BOM (typical wsl.exe --list --quiet output).
        let mut utf16_bom = vec![0xFF, 0xFE];
        for u in "Ubuntu-24.04\r\nDebian\r\n".encode_utf16() {
            utf16_bom.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(
            parse_distro_list(&utf16_bom),
            vec!["Ubuntu-24.04", "Debian"]
        );

        // UTF-16LE without BOM.
        let mut utf16_nobom = Vec::new();
        for u in "Ubuntu\r\nAlpine\r\n".encode_utf16() {
            utf16_nobom.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(parse_distro_list(&utf16_nobom), vec!["Ubuntu", "Alpine"]);

        // Empty output.
        assert!(parse_distro_list(b"").is_empty());
    }
}
