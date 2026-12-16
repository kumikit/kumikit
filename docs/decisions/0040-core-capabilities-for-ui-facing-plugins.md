# 0040 — Core capabilities for UI-facing plugins: topics, files and confirmations

- **Status:** Accepted; partly superseded by [0052](0052-plugin-contracts-bus-and-plugin-calls.md)
- **Date:** 2026-11-29

## Context

The M10 plugins (a file explorer, a GitHub viewer, and later a terminal and a browser) are
core plugins with a UI plugin on top. The core can't serve them yet:

- **No push from plugins outside a turn.** `kumikit:host/events` only works while a plugin
  runs a turn, and `plugin.event` lands in a thread log. A file watcher, a PR list that
  refreshes, or a terminal has nothing to publish to. A UI can only poll plugin methods.
- **No file access.** `permissions.files` (`read-workspace`, `workspace`) is granted and
  stored, but the `kumikit:host/files` interface it gates was deferred in M1
  ([04](../spec/04-plugin-host.md)). Plugins have no preopened directories.
- **No confirmation outside a turn.** `request-approval` needs a running turn. Merging a PR
  or deleting a file from a UI action has no user confirmation from the core.
- **Panels can only call reads.** A sandboxed panel may call read-only kernel methods and
  `<pluginId>/*` methods of the plugins in its `requires.core`. It can't subscribe to
  anything a plugin publishes.

## Decision

1. **Plugin topics.** A new `kumikit:host/topics` interface lets a plugin publish JSON
   events on its own topics, `plugin:<plugin id>/<name>`, at any time. They need no
   permission, because a plugin can only publish under its own id. Like the workspace
   topic they have no log (`after` is 0), so a client that subscribes late reads current
   state through a plugin method. Clients subscribe with `events.subscribe`; events arrive
   with literal kind `plugin.topic` and `data: { plugin, kind, data }` (matching
   `plugin.event`), so they never widen or collide with typed thread, workspace or usage
   event kinds. A topic declared in the manifest as `scope = "workspace"`
   (`plugin:<id>/<name>/<workspace>`) is only delivered to connections that may see that
   workspace. A panel may subscribe to the topics of the plugins in its `requires.core`;
   for workspace topics the bridge sets the workspace to the panel's tab, as it does for
   method params. Declarative `statusbar.button` and `composer.button` entries can bind
   live text and tooltip updates to such a topic (`topic = { plugin, name, scope? }`).
2. **`kumikit:host/files`.** The deferred interface, gated by `permissions.files` and
   limited to the workspaces the plugin acts for: `list` (one directory, optionally
   honouring `.gitignore`), `stat`, `read` (byte range, capped at 4 MiB), and with
   `workspace` access `write`, `rename`, `remove` and `create-dir`. A `watcher` resource
   (returned by `watch`) reports debounced changes under a path via `subscribe`/`next`,
   and provides `forward(topic)` so a single-threaded WASI 0.2 plugin can forward
   debounced change batches directly to one of its declared topics without blocking an
   RPC call. Paths are relative to the workspace root; `..`, absolute paths and symlinks
   that leave the workspace are refused, as in package unpacking.
3. **Confirmations outside a turn.** A new `confirm(summary, detail)` host call for plugin
   methods and commands asks the user of the connection that made the call, and waits for
   the answer. It shows as a UI kernel dialog; with no client attached it fails with
   `cancelled`. Destructive plugin methods (merge, delete) must call it. No grant is
   needed, because it only ever asks the user.
4. **Plugin-owned lifetimes.** Resources a plugin opens from a method call (watches, and
   PTY sessions in [ADR 0041](0041-kernel-owned-pty-sessions.md)) belong to the plugin's
   instance, not to a turn. While any exist the instance stays loaded and is not unloaded
   when idle. They end when the plugin closes them, is disabled, or the core stops.
5. **Versioning.** These ship as `kumikit:host@0.3.0` (0.2.0 stays as published). The
   protocol gets a minor version for plugin topics and the manifest schema for `topics`.

## Consequences

- A GitHub viewer can publish "PR list changed" after polling with timers, and a file
  explorer can stream changes instead of re-listing.
- Lazy activation still holds: nothing starts until a method is called, but a plugin with
  open watches stays resident. Its memory shows in `core.stats`, and the footprint tests
  gain a case with one idle watch.
- New tests: a denied-path test per `files` operation, path escapes through `..` and
  symlinks, topic delivery limited to allowed workspaces, panel bridge subscriptions, and
  `confirm` with no client attached.
- Spec: `02-protocol.md` (plugin topics), `03-kernel.md` (confirmations), `04-plugin-host.md`
  (WIT table, `files`, `topics`, lifetimes), `07-ui-plugins.md` (panel bridge),
  `11-security.md` (files and confirmations).
