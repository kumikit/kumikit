# 0043 — Programs found through the login shell, and per-program paths

- **Status:** Proposed
- **Date:** 2026-12-02

## Context

The core starts agents and other plugin programs by bare name, searched on the core's own
`PATH` ([03](../spec/03-kernel.md)). That `PATH` is whatever the process that started the
core had. A core started over SSH (`nohup kumikit serve` from the desktop's SSH sync), by
a service manager or by the desktop app gets a minimal `PATH`: no `~/.local/bin` (added by
`~/.profile`, read only by login shells) and nothing from version managers such as mise or
nvm (added by `~/.bashrc` or `~/.zshrc`, read only by interactive shells). Agents
installed that way are "not found on PATH" although they work in the user's terminal.

## Decision

1. **Login shell `PATH`.** On Linux and macOS the process supervisor reads `PATH` from the
   user's login shell (`$SHELL`, else `/bin/sh`) run as `-l -i -c` with a command that
   prints the environment between two markers. It has a 10 s limit, no controlling
   terminal and its own session (`setsid`). The value is cached until the setting changes, used to find programs
   and passed to them as their `PATH`. Its directories come after the core's own, so it
   only adds places to look. A core that has an enabled plugin able to start programs
   asks the shell in the background once it is ready. A program found on the core's own
   `PATH` never waits for the answer (it gets the core's `PATH` until the answer is in);
   only one that is not found there waits for it. So the first agent start does not pay
   for the user's shell start-up, which the activation budget would otherwise absorb. If the
   shell fails, times out or prints no `PATH`, the core's own `PATH` is used and a warning
   is logged. Only `PATH` is taken: the other variables a child gets still come from the
   core and the allowlist. A per-core setting (**Find programs through the login shell**,
   default on) turns it off. Windows cores keep their own `PATH`, which Windows already
   builds from the user's settings.
2. **Per-program paths.** The user (never a plugin) can set an absolute path for a program
   a plugin was granted in `permissions.spawn`. Its file name must be the program's name
   (plus `.exe`, `.cmd` or `.bat` on Windows), so the grant still names what may run. The
   supervisor uses that file instead of searching `PATH`. Paths are kept per core, keyed by
   the plugin whose grants apply.
3. **Protocol 0.18** adds `loginShellPath` to `core.config` and `plugin.programs` /
   `plugin.programs.set`, which report where each granted program is found, so the client
   can show it.

## Consequences

- The core runs the user's shell start-up files once per setting change. They can be slow
  or print text; the limit and the markers bound both. Their side effects are the user's
  own, as when they open a terminal.
- Users see in Settings → Agents why an agent is not found, and can fix it in place.
- A program path widens nothing: the program name in the grant is unchanged, and only the
  user can set the path.
