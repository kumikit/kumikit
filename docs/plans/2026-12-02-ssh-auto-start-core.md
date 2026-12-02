# Auto-start remote core on SSH connect and reduce SSH sync connections

- **Goal:** Adding or reconnecting an SSH core automatically starts `kumikit serve` on the
  remote host when none is running (and finds `$HOME/.local/bin/kumikit` even when not on
  non-interactive `PATH`), and SSH sync uses fewer connections so it stays under standard
  `ufw limit 22/tcp` thresholds ([02-protocol](../spec/02-protocol.md#stdio-over-ssh),
  [ADR 0032](../decisions/0032-ssh-remote-core-sync.md)).
- **Status:** done

## Steps
- [x] **1. `kumikit bridge --start` (`kumikit-core`).** Add `--start` and `--data-dir` to
  `kumikit bridge`. When `--start` is passed and no core answers on the target socket, spawn
  `current_exe() serve --socket <addr> --data-dir <dir>` detached (`setsid` on Unix,
  detached process flags on Windows, `/dev/null` stdio so SSH never hangs), wait for the
  socket (tolerating concurrent starts), and bridge. Integration test proving auto-start,
  persistence after bridge EOF, and `--start`-off failure.
- [x] **2. Shell SSH defaults and sync (`kumikit-shell`, `web/kernel`).**
  - Update `ssh::DEFAULT_COMMAND` to a POSIX `sh -c '...'` command that finds `kumikit` on
    `PATH` or `$HOME/.local/bin/kumikit` and runs `exec "$BIN" bridge --start`.
  - Update `LOCAL_BIN_BRIDGE_COMMAND` (and `CoresView.svelte`) to
    `$HOME/.local/bin/kumikit bridge --start`.
  - In `ssh_sync::sync()`, replace the post-install bridge-check + `nohup serve` + 20-poll
    SSH loop with a single `check_remote_bridge` using `LOCAL_BIN_BRIDGE_COMMAND`, strip
    `--start` when shutting down an older core, and upgrade saved legacy
    `$HOME/.local/bin/kumikit bridge` commands on sync.
  - Unit and integration tests in `ssh.rs`, `ssh_sync.rs`, and `remote.rs`.
- [x] **3. Docs and verify.** Update `docs/spec/02-protocol.md`, `docs/spec/06-client.md`,
  `docs/spec/10-distribution.md`, `docs/remote.md`, and `ADR 0032`. Run docs, format,
  clippy, Rust workspace tests, and npm checks/tests.

## Notes
- Keeping `kumikit bridge` without `--start` failing when no core is running preserves the
  existing CLI contract and ensures `shutdown_remote_core_if_running` never starts an old
  core just to shut it down.
- Fresh SSH sync now uses at most 3 SSH connections (`probe`, `install`, `bridge --start`),
  avoiding the 6-connections/30s `ufw limit 22/tcp` rate limit seen on Omarchy.
