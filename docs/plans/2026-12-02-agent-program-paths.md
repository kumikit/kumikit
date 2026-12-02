# Agent programs found through the login shell and per-program paths

- **Goal:** agents installed with mise, nvm or into `~/.local/bin` are found even when the
  core was not started from the user's shell (an SSH-started core on WSL, a service), and
  the user can point any granted program at a path
  ([ADR 0043](../decisions/0043-login-shell-path-and-program-paths.md)).
- **Status:** active

## Steps
- [x] **1. Login shell PATH (kernel).** `process/search_path.rs`: on Linux and macOS the
  supervisor reads `PATH` from `$SHELL -l -i -c 'echo …; env; echo …'` the first time it
  starts a program or PTY, with a timeout, and falls back to the core's own `PATH`. The
  result is cached; children get it as their `PATH`. A core setting turns it off. Tests
  with a fake shell (found, timeout, off).
- [x] **2. Program paths (kernel).** User-set absolute paths per (granting plugin,
  program), stored in core settings; the supervisor uses one instead of a `PATH` search
  when its file name is the program's. `SpawnContext` gains `grants_from`. Tests for
  override, mismatched name, missing file.
- [x] **3. Protocol 0.18.** `core.config` gains `loginShellPath`; `plugin.programs` and
  `plugin.programs.set` list a plugin's granted programs with where each is found (or
  why not) and set or clear a path. Fixtures, regenerated `web/protocol`.
- [x] **4. Client.** Settings → General: **Find programs through the login shell**.
  Settings → Agents: each agent's programs, where they were found, and a path field.
  Vitest.
- [ ] **5. Docs and verify.** Spec 02, 03, 04, 06, 11; README privacy unaffected (no
  network). All checks in AGENTS.md Verify that apply.

## Notes
