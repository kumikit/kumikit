# Windows updater reliability and idle local core exit

- **Goal:**
  1. Ensure Windows in-app updates cleanly shut down `kumikit.exe`, never restart it mid-update, wait until both the core and its binary file handle are released, and exit `kumikit-desktop.exe` cleanly so NSIS `/S /UPDATE /R` replaces files and relaunches the updated app reliably.
  2. Shut down the desktop-started local `kumikit` core automatically when its last client disconnects and no agent turns or ready queued messages are pending (while keeping standalone `kumikit serve`, `--listen`, and SSH-started cores running indefinitely, and keeping multi-window and active-turn sessions alive).

## Root causes

1. **Windows update fails to replace `kumikit.exe` / never reopens:**
   - `AppUpdater::apply` calls `shutdown_local_core`, which stops `kumikit.exe` and drops the WebView's active `local` bridge stream. `CoreConnection` immediately schedules a 500 ms reconnect -> `bridge_connect("local")` -> `local::connect_or_start`, restarting `kumikit.exe` while NSIS is about to overwrite `$INSTDIR\kumikit.exe`.
   - `shutdown_local_core` polls only `transport::connect(address).await.is_err()`, returning before `kumikit-core` finishes `kernel.close().await`, releases `core.lock`, and unmaps `kumikit.exe` on Windows; meanwhile `serve.rs` does not close other active client connections when shutting down.
   - `spawn_windows_nsis` launches `setup.exe /S /UPDATE /R` and then sleeps 400 ms before `std::process::exit(0)`, so NSIS starts `CheckIfAppIsRunning` while `kumikit-desktop.exe` and its WebView2 child processes are still alive.
2. **Local core stays running after closing the desktop app:**
   - `kumikit-shell` starts `kumikit serve` detached without an idle-exit policy, so even when all clients disconnect and the core is idle, `kumikit.exe` stays running forever.

## Steps

- [x] **1. Core client tracking, clean shutdown, and `--exit-when-idle-ms`** (`crates/kumikit-core`):
  - Track live client connections (`active_clients` + `clients_changed`) and a shutdown broadcast (`stop_clients: watch::Receiver<bool>`) on `ServerInfo`.
  - Close all active RPC connections promptly when `serve()` stops, drop `listener` before `kernel.close().await`, wait briefly for connection handles to drop, and release `core.lock` last.
  - Add `ServeOptions::exit_when_idle: Option<Duration>` and `kumikit serve --exit-when-idle-ms <MS>` (conflicts with `--listen`): once at least one client has connected (or after an initial connect grace), when `active_clients == 0` for the grace window and `kernel.activity().idle` is true, trigger clean shutdown; if an agent turn or ready queued message is active, stay alive until it finishes (or a client reconnects).
- [x] **2. Shell local connect gate, full-exit shutdown wait, and NSIS launch ordering** (`crates/kumikit-shell`):
  - Add `LocalConnectGate` in `local.rs` to serialize `connect_or_start` with update shutdown and block local reconnects while an update is being applied (reset automatically on error / `busy`, kept blocked when `relaunching` is true).
  - Add `Bridge::close_all` and `Bridge::close_ids`; close `local` bridge connections as soon as `core.shutdown` is accepted during update, and close all bridge connections on `RunEvent::Exit`.
  - Pass `--exit-when-idle-ms 2000` (overridable via `KUMIKIT_LOCAL_IDLE_EXIT_MS` for tests) when `kumikit-shell` starts its bundled local core.
  - Update `shutdown_local_core` (and `maybe_restart_older_idle_core`) to wait until the transport no longer accepts connections (bounded per-probe timeout), `core.lock` can be exclusively locked, and (on Windows) `kumikit.exe` is not held with `ERROR_SHARING_VIOLATION` (32).
  - Update `spawn_windows_nsis` to spawn `setup.exe /S /UPDATE /R` detached right before `std::process::exit(0)` (after a short 150 ms sleep for the IPC reply), matching AppImage/macOS relaunch timing.
- [x] **3. Frontend stop-on-relaunch** (`web/kernel/src/updates/updates.svelte.ts`):
  - Stop `#homeConnection` when `updates.apply` returns `relaunching: true`.
- [x] **4. Docs and specs**:
  - Update `docs/spec/06-client.md`, `docs/decisions/0013-desktop-shell.md`, and `docs/decisions/0031-signed-release-manifest-and-updates.md` to match the idle-exit and Windows update shutdown behavior.
- [x] **5. Tests and verification**:
  - Core integration tests for `--exit-when-idle-ms` (idle exit, multi-client stay-alive, busy-turn stay-alive, reconnect cancels exit, default without flag stays alive, `core.shutdown` closes other clients).
  - Shell unit/integration tests for `LocalConnectGate`, `shutdown_local_core` waiting for `core.lock` release, `Bridge::close_all`, and desktop-started core idle exit.
  - Frontend Vitest for `UpdateManager` stopping home connection on relaunch.
  - Run `check-docs.sh`, `check-no-keys.sh`, `check-plugin-names.sh`, `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace -j 2`, `npm run check`, `npm test`, and Linux desktop e2e.
