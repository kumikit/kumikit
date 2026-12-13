# 0050 — Checkout context and workspace search for core plugins

- **Status:** Accepted
- **Date:** 2026-12-13

## Context

Workspaces in Kumikit can hold threads pinned to linked Git worktrees (`Thread.worktreePath`),
keeping every worktree thread under its parent workspace. Provider sessions and tool gateway
calls already acted in the thread's worktree, but workspace-scoped plugin method calls
(`<plugin>/<method>`) and commands (`command.run`) always received the parent workspace's
main checkout root. A git inspector, file browser, search panel, or terminal opened alongside
a worktree thread therefore saw the wrong checkout — or would have to accept raw filesystem
paths from clients, which violates the panel sandbox boundary.

Separately, plugins that inspect a workspace need fast content search (literal or regex) and
fuzzy file-name search. Doing content search inside a WASM guest over `kumikit:host/files`
requires thousands of host calls and reads large or binary files in guest memory, while
spawning `rg` requires the `spawn` permission (full user access outside the sandbox) and
breaks when `rg` is not installed.

Finally, inspector, sidebar, and view plugins (such as file explorers, diffs, and search
results) want to insert paths, snippets, or references into the active thread's composer
without knowing which UI plugin renders the composer.

## Decision

1. **Checkout context on workspace-scoped plugin calls and commands.**
   - Workspace-scoped `<plugin>/<method>` calls and `command.run` accept an optional `thread`
     parameter alongside `workspace` (protocol 0.23).
   - The kernel resolves the effective checkout root: if `thread` is given, it must exist
     (`not_found`) and belong to `workspace` (`invalid_params` otherwise). When that thread
     has a `worktreePath`, the call's acting workspace root is that worktree; otherwise it is
     `workspace.root`.
   - Every host capability bound to the acting workspace sees that effective root:
     `call-context.workspace.root`, `kumikit:host/files`, `kumikit:host/search`,
     `kumikit:host/process.spawn` (`cwd` default and containment), and
     `kumikit:host/pty.open` (`cwd` default and containment).
   - Plugins do not need to change to become worktree-aware; existing code that uses its
     acting workspace automatically operates on the active thread's worktree.
   - The sandboxed panel bridge injects the tab's `thread` on `<plugin>/*` calls (and strips
     any `thread` the panel supplied when the tab has none), just as it enforces `workspace`.
     A panel cannot probe another thread's worktree. View tabs opened from a thread tab
     carry that `thread` id in their `ViewProps`.

2. **Host-side workspace search (`kumikit:host@0.5.0/search`).**
   - Add a new WIT package `kumikit:host@0.5.0` with a `search` interface exposing `text`
     (content search, literal or regex) and `names` (ranked file-name search), linked into
     every plugin world alongside `kumikit:host@0.2.0`, `@0.3.0` and `@0.4.0`.
   - Gate both operations with the existing `permissions.files` grant (`read-workspace` or
     `workspace`); no new permission or `spawn` grant is required.
   - Run all filesystem walking and reading on `spawn_blocking` with `ignore` (respecting
     `.gitignore`, `.ignore`, and `.git/info/exclude`, skipping `.git` and hidden files by
     default) and Rust `regex`, bounded by strict limits: binary files (NUL byte in the first
     8 KiB) and files larger than 4 MiB are skipped, symlinks are never followed outside the
     effective checkout root, `max-matches` is capped at 2000, matched line text is capped at
     500 characters, `names` is capped at 500 results, and text searches time out after 10 s
     (`timed-out: true`, returning matches collected so far).
   - `search.names` shares the exact fuzzy path ranking implementation used by
     `workspace.files.list` so file pickers and plugins agree on ordering.

3. **General composer insertion registry (`UI SDK 0.1.14`).**
   - Add `ctx.composer.register(address, handler)` and `ctx.composer.insert(text, { address? })`
     to `@kumikit/ui-sdk`. Any `thread.view` plugin (such as `ui-chat`) registers a handler
     for its active thread so the UI kernel never names `ui-chat`.
   - Expose `composer.insert(text)` on the sandboxed panel bridge for `inspector.tab`,
     `sidebar.section`, and `view` panels (in addition to `composer.button` overlays),
     routing to the panel's thread or the active workspace tab's composer and returning a
     boolean indicating whether a composer accepted the text.

## Consequences

- File, git, search, and terminal plugins automatically track the active thread's worktree
  without taking raw paths from the client or widening panel permissions.
- Core plugins can perform fast `.gitignore`-aware text and file-name search with only
  `permissions.files = "read-workspace"`, keeping `spawn` reserved for external tools.
- `kumikit-plugin` and `kumikit-tool` bump to `0.1.1` to re-export `kumikit:host@0.5.0/search`
  and carry `wit/kumikit-host@0.5.0/` in their published WIT copies.
- Protocol bumps to `0.23` (additive) and `@kumikit/ui-sdk` bumps to `0.1.14` (additive;
  no slot or token list change).
- Specs [02-protocol](../spec/02-protocol.md), [03-kernel](../spec/03-kernel.md),
  [04-plugin-host](../spec/04-plugin-host.md), [06-client](../spec/06-client.md), and
  [07-ui-plugins](../spec/07-ui-plugins.md) are updated alongside this record.
