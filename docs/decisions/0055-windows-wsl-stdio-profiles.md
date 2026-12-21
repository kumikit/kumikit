# 0055 — Direct Windows WSL profiles over `wsl.exe` stdio

- **Status:** Accepted
- **Date:** 2026-12-21

## Context

On Windows, developers frequently run coding agents, toolchains and repositories inside
Windows Subsystem for Linux (WSL). Connecting the Windows desktop app to a Linux core
inside WSL previously required running `sshd` inside WSL (or exposing `--listen` over
loopback TLS with pairing). Both add unnecessary setup when Windows already ships
`wsl.exe`, which can execute processes directly inside any installed distribution with
piped stdio (as Zed and VS Code do).

## Decision

- **Windows-only `wsl` profile kind.** `kumikit-shell` adds a `wsl` profile kind holding
  `distro`, optional `command`, and `autoSync`, alongside `tls` and `ssh`
  ([ADR 0017](0017-shell-remote-profiles-and-ssh.md)). The UI option (**Through WSL…** in
  **Cores**) and its Tauri shell commands (`wsl_distros`, `profile_add_wsl`,
  `profile_update_wsl`, `wsl_probe`, `wsl_sync`) are enabled only on Windows; non-Windows
  builds return `unsupported` from those commands and omit the UI option.
- **Direct stdio bridge via `wsl.exe`.** The shell starts `wsl.exe` (`KUMIKIT_WSL`
  overrides it for tests) as `wsl.exe -d <distro> --exec sh -c <command>` with
  `CREATE_NO_WINDOW` and `WSL_UTF8=1`. The default command changes into `$HOME`, locates
  `kumikit` on `PATH` or `$HOME/.local/bin/kumikit`, and runs `exec "$BIN" bridge
  --start`. Because `kumikit bridge` connects to the WSL distribution's local Unix
  socket, no `sshd`, SSH keys, pairing code or device token is needed.
- **Distribution discovery.** `wsl_distros` runs `wsl.exe --list --quiet` and decodes
  both UTF-16LE (with or without BOM) and UTF-8 output.
- **Remote installation.** `kumikit remote probe --wsl <distro>` and `kumikit remote
  install --wsl <distro>` reuse the SSH remote-install flow to download and verify the
  matching Linux core archive on Windows and stream it over `wsl.exe` stdio into
  `$HOME/.local/bin/kumikit`.
- **Port proxies.** WSL 2 shares Windows `localhost` forwarding by default, so port
  proxies opened on a `wsl` profile resolve directly to `http://localhost:<port>/`
  without spawning a tunnel subprocess per TCP connection.
- This extends ADR 0017's process exception on Windows: the shell may also run the system
  `wsl.exe` to reach WSL distributions.

## Consequences

- Windows users can connect to a WSL core in two clicks (pick distro, optionally
  one-click install matching Linux `kumikit`) with zero `sshd` configuration.
- Linux and macOS UIs remain unchanged and show no WSL option.
- The `wsl` module and `Connections` methods compile cross-platform so unit and
  integration tests run in Linux CI with a stand-in binary.
