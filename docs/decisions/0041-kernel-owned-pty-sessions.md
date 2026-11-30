# 0041 — Kernel-owned PTY sessions for terminals

- **Status:** Accepted
- **Date:** 2026-11-29

## Context

A terminal plugin needs an interactive shell in the main panel or the right sidebar.
The process supervisor only gives a child stdin, stdout and stderr pipes, with no pseudo
terminal. Programs then disable colours, line editing and full-screen modes. There is no
window resize, and a child is killed when its turn is cancelled or its session ends, so a
terminal can't outlive the call that started it. Nothing streams the output to a client.

Two designs were considered:

- **The plugin drives the bytes.** A WASM plugin owns the PTY, reads its output and
  forwards it to a topic, and takes keystrokes from plugin method calls. Every keystroke
  and every output chunk crosses WASM, and the plugin instance must stay hot for each
  terminal. That costs latency and memory and breaks the lazy-by-default budgets.
- **The kernel owns the session.** The plugin asks the kernel to open a PTY session. The
  kernel's process supervisor runs it, and clients read and write it directly over the
  protocol. The plugin decides policy (which shell, which folder, title) and stays idle
  otherwise.

## Decision

1. **Kernel PTY sessions.** The process supervisor can start a program in a pseudo
   terminal (`portable-pty`, MIT: Unix PTYs and Windows ConPTY). A session has an id, an
   owning plugin, a workspace, a size, a title and a bounded scrollback (default 1 MiB).
   It lives until the program exits, its owner closes it, or the owner is disabled. It does
   not end when a turn ends, and it is not killed when a client disconnects.
2. **Opening.** `kumikit:host@0.4.0` adds `pty.open(req)` (`program`, `args`, `cwd`, `cols`,
   `rows`, `title`, `env`; added as `0.4.0` because `0.3.0` shipped in Phase B). It needs a
   new `pty` permission listing the programs allowed, like `spawn`: for example
   `pty = ["$SHELL", "bash", "zsh", "pwsh"]`, where `$SHELL` means the user's login shell
   (`$SHELL` / `/bin/sh` on Unix, `COMSPEC` / `cmd.exe` on Windows).
   The working folder must be in a workspace the plugin acts for. The environment is the
   supervisor's allow-list plus `TERM` (default `xterm-256color`), `COLORTERM` and the
   variables the plugin sets (still refusing `LD_*` / `DYLD_*`). The core never adds
   secrets to a PTY.
3. **Protocol.** `pty.list`, `pty.write` (UTF-8 `text` or standard base64 `bytes`),
   `pty.resize`, and `pty.close`, with base64-encoded `pty.output` and `pty.exited` events
   on a `pty:<id>` topic (protocol `0.16`). Output events have a log only as long as
   the scrollback, so `after` reattaches where the client stopped while that is still kept.
   Every call checks that the connection may see the session's workspace. A sandboxed panel
   may use only the sessions owned by a plugin in its `requires.core` within the tab's
   workspace, through the bridge. View tabs can claim global shortcuts via
   `ViewHandle.setCaptureKeys(true)` (UI SDK `0.1.11`) with `Ctrl+Shift+Escape` as the
   documented escape chord.
4. **Remote cores.** A PTY is a shell on the core's machine. On a remote core, any paired
   device that can reach the plugin's workspace can type into it. So the `pty` grant is
   shown at install as "can run an interactive shell (`<program>`), which runs with your
   full user access, outside the sandbox", and remote access (TLS or relay) refuses `pty.*`
   and `pty:<id>` subscriptions unless the user turns on **Allow terminals over remote
   access** (`core.config.set { allowRemoteTerminals: true }`) for that core. Connections
   over SSH are allowed, because the user already has a shell there.
5. **Budgets.** An idle core with no sessions pays nothing. Each session's memory is its
   scrollback plus the program. `core.stats` counts sessions with the other processes.

## Consequences

- A terminal plugin is small: it asks for a session and renders it with a terminal
  emulator in its UI. Typing goes from the client straight to the kernel.
- This adds an exception to "every host capability is a plugin import": the
  `pty.write`/`resize` protocol methods act on a session a plugin opened. Access is still
  checked against the owning plugin's grants and the connection's workspaces.
- New dependency (`portable-pty`, MIT). The process-supervisor tests gain a PTY case per OS
  in CI, a resize test, a reattach-after-disconnect test, and a test that a remote
  connection is refused until the setting is on.
- Spec: `02-protocol.md`, `03-kernel.md` (process supervisor), `04-plugin-host.md` (`pty`
  permission), `11-security.md` (remote shells).
