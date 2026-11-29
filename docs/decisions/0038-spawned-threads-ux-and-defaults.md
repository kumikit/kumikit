# 0038 — Spawned threads tree, default inter-thread tools, and inherited permission mode

- **Status:** Accepted
- **Date:** 2026-11-29
- **Amends:** [0034](0034-agents-start-threads.md) (permission mode inheritance for
  origin-scoped threads), [0036](0036-tool-started-threads-are-side-threads.md) (sidebar
  visibility of spawned/side threads)

## Context

Working with agent-spawned threads in M9 surfaced three friction points:

1. **Visibility in the sidebar.** [ADR 0036](0036-tool-started-threads-are-side-threads.md)
   hid spawned threads from the left sidebar and showed them only inside the parent's
   inspector panel. When an agent fans work out across several sub-threads, users want to
   see each spawned thread's live status semaphore directly in the left sidebar under the
   parent thread, collapse or expand them like a tree, and open any spawned thread in a
   main pane with one click.
2. **Friction enabling inter-thread tools.** `kumikit.threads` is bundled with every core
   distribution, yet waited disabled until the user manually visited the plugin manager,
   approved a grant dialog, and checked individual workspaces one by one (`workspaces =
   "linked"`). Inter-thread coordination does not spawn external programs, open network
   sockets, read files, or access secrets: users expect it to work out of the box across
   their projects, with a single all-or-nothing toggle in **Settings → Agents** to turn it
   off if they want.
3. **Permission mismatch on spawned threads.** [ADR 0034](0034-agents-start-threads.md)
   clamped plugin-created threads to `standard` by default and unconditionally refused
   `full_access`, even when the user explicitly put the originating thread into
   `accept_edits` or `full_access`. An agent running a `full_access` workflow that spawns
   helper sub-threads would immediately stall waiting for manual approvals in every child
   thread.

## Decision

### 1. Collapsible spawned-thread tree in the left sidebar

- `CoreConnection` requests `thread.list` with `includeSide: true` alongside
  `includeArchived: true`, keeping top-level workspace threads in `threads[workspace]` and
  side/spawned threads in `sideThreads[id]` (cleaned up on delete and workspace removal).
- In the left sidebar's tree view, non-archived side/spawned threads appear nested under
  their `parent` thread (recursively to arbitrary depth, in creation order). A parent with
  children gets a disclosure chevron (expanded by default, collapsible per thread, showing
  a child count badge when collapsed, and auto-expanded while a search filter matches a
  descendant).
- Every parent and nested child row keeps its live `.kk-status` semaphore light, context
  menu / `⋯` actions, and click-to-open behavior in the main pane. Opening a side thread in
  `ThreadPane` resolves it from `sideThreads` and offers a one-click header link back to
  its parent thread. The right-side inspector panel for `/btw` continues to work unchanged.

### 2. Bundled internal-only plugins enabled by default + global Agents setting

- `kumikit serve --bundled-plugins` auto-enables a bundled core plugin when all of its
  requested permissions stay inside Kumikit itself. This is an allow-list: no `spawn`,
  `network`, `files`, `secrets`, `tools` or `schedules`, and only client operations that
  act on Kumikit's own threads and workspaces (`workspaces.list`, `threads.read`,
  `threads.create`, `threads.send`, `threads.steer`, `threads.defer`, `threads.queue`,
  `threads.title.suggest`, `threads.cancel`). `approvals.respond`, and any grant or
  operation added later, is not on the list until someone decides it is internal. Bundled
  plugins asking for anything else still wait for an explicit user grant.
- When an already-seeded bundled plugin is upgraded to an eligible version, it is enabled
  automatically unless the user explicitly disabled it (`state == disabled`), in which case
  the disabled state is preserved across restarts and upgrades.
- `kumikit.threads` `0.3.0` sets `permissions.workspaces = "all"` (all-or-nothing across all
  repositories on the core, with no per-workspace linking checklist).
- **Settings → Agents** detects bundled inter-thread tool plugins generically by their
  requested `client` operations (naming no plugin id in `web/kernel/src/`) and displays a
  single global checkbox (**Inter-thread communication**) for the selected core—checked by
  default, disabling or re-enabling the plugin across all repositories in one click. This
  detection is a heuristic standing in for a missing plugin API (a manifest flag that marks
  a plugin as the core's inter-thread tools); replace it if a second such plugin appears.

### 3. Spawned threads inherit the originating thread's permission mode

- In `kumikit:threads@0.2.0` `create-thread`, a given `permission-mode` is never looser
  than `origin` (`plan` < `standard` < `accept_edits` < `full_access`), as before.
- **During a gateway tool call** the origin is always the calling thread, so the agent the
  user put in that mode is the one starting the thread. With no mode given, the new thread
  inherits the calling thread's exact mode, `full_access` included. A `full_access` thread
  may start `full_access` (or stricter) sub-threads; a `standard` thread still cannot
  start `accept_edits` or `full_access` ones.
- **Outside a tool call** (a plugin method, schedule or event handler), ADR 0034's rules
  stay: `full_access` is refused, and with no mode given the thread gets `standard`, or the
  origin's mode if that is stricter. Otherwise any plugin with `threads.create` could get a
  `full_access` thread by naming an existing `full_access` thread as its origin.
- The doc comment on `permission-mode` in the published `kumikit:threads@0.2.0` WIT still
  describes ADR 0034's bound; it is not edited in place. The host's behavior above, which
  only loosens the bound for tool calls, is the reference until the next WIT version.
- `kumikit.threads` `start_thread` accepts `full_access` in its input schema and delegates
  origin enforcement to the host.

## Consequences

- Agents can spawn helper threads out of the box on fresh and upgraded cores, inheriting the
  user's chosen permission level for that workflow, while users see live status lights for
  every spawned thread directly in the left sidebar tree.
- Users who do not want inter-thread agent coordination can disable it globally per core
  from **Settings → Agents** with one checkbox; that choice sticks across restarts and
  bundled upgrades.
- With the tools on across every repository, an agent in a stricter thread can message or
  steer any thread on the core, including a looser one in another repository (`threads.send`
  and `threads.steer` are not bounded by the caller's mode). This was already true inside
  linked repositories; it is now the default everywhere. Users who don't want it turn the
  tools off with the checkbox.
- No protocol or WIT version changes are needed (`thread.list`'s `includeSide` and
  `kumikit:threads@0.2.0` already carry all required fields), and kernel/UI-kernel code
  remains free of plugin names.
