# Plan — Spawned threads tree, default inter-thread tools, and inherited permission mode

Feature 7 of [M9 — Agent orchestration](2026-11-28-m9-agent-orchestration.md)
([ADR 0038](../decisions/0038-spawned-threads-ux-and-defaults.md)).

## Goals

1. **Sidebar spawned-thread tree:** Show spawned/side threads in the left sidebar directly
   under their parent thread in a collapsible tree structure (supporting nested depth),
   preserving each thread's status semaphore light, context menu, and click-to-open
   behavior (with a back-link to the parent in `ThreadPane`).
2. **Bundled inter-thread tools enabled by default + global Agents setting:** Auto-enable
   bundled core plugins whose requested permissions stay strictly inside Kumikit (no
   external `spawn`, `network`, `files`, `secrets`, `tools`, `schedules`, or
   `approvals.respond`) so `kumikit.threads` is enabled by default in every core with
   `workspaces = "all"` (all-or-nothing, no per-repo selection). Expose a single global
   checkbox in **Settings → Agents** (checked by default) to enable or disable inter-thread
   communication across all repositories on the selected core, without naming any plugin
   in kernel or UI-kernel code.
3. **Inherit originating thread's permission mode:** When creating a thread with an
   `origin` via `kumikit:threads@0.2.0` `create-thread`, default to `origin`'s exact
   permission mode (including `accept_edits` and `full_access`) instead of clamping to
   `standard`. Still refuse modes looser than `origin`, and still refuse `full_access`
   when no `origin` is present.

## Steps

- [x] **1. Decision and specs.** Write ADR 0038, note amendments on ADRs 0034 and 0036,
  update `03-kernel.md`, `06-client.md`, `10-distribution.md`, and link from the M9 plan.
- [x] **2. Permission inheritance & `kumikit.threads` 0.3.0.** Update `bounded_mode` in
  `crates/kumikit-plugin-host/src/runtime/client.rs` and its unit tests. Bump
  `plugins/threads` to `0.3.0`, set `workspaces = "all"`, allow `full_access` in
  `start_thread` schema & `format.rs`, and update integration tests in
  `client_interface.rs` and `gateway.rs`.
- [x] **3. Bundled internal-only auto-enable.** Update `crates/kumikit-core/src/bundled.rs`
  so bundled plugins whose grants stay inside Kumikit auto-enable on fresh install and on
  upgrade from `installed` (while preserving an explicit user `disabled` state). Add
  integration tests in `client_api.rs`.
- [x] **4. Global inter-thread checkbox in Settings → Agents.** Add `isInterthreadTool` in
  `web/kernel/src/plugins/agents.ts`, render the global checkbox section in
  `web/kernel/src/ui/AgentsSettings.svelte`, and add Vitest + Playwright coverage.
- [x] **5. Collapsible spawned-thread tree in left sidebar.** Fetch `includeSide: true` in
  `CoreConnection.#listThreads`, clean up `sideThreads` on delete/workspace removal,
  render recursive collapsible sub-thread branches with status semaphore lights in
  `Sidebar.svelte`, resolve side threads + parent back-link in `ThreadPane.svelte` and
  `app.svelte.ts`, and add Vitest (`sidebar.svelte.test.ts`, `connection.test.ts`) +
  Playwright e2e coverage.
- [x] **6. Verify.** Docs, plugin names, no keys, `cargo fmt`, host + wasm `clippy`,
  `cargo test --workspace`, `npm run check`, `npm test`, `node scripts/bundle.mjs`,
  `theme check`, `check-templates.sh`, Playwright Chromium, and Linux desktop e2e.
- [x] **7. Review fixes.**
  - Only a tool call's calling thread passes its mode, `full_access` included, to a new
    thread. Outside a tool call ADR 0034's bound stays, so a plugin can't borrow a
    `full_access` thread's mode by naming it as origin.
  - Auto-enabling bundled plugins uses an allow-list of internal client operations, with
    `Grants` destructured exhaustively.
  - Test the upgrade of an ungranted bundled plugin to an internal-only version.
  - Fix stale docs: roadmap, kernel spec, and ADR 0038 (published WIT comment, cross-thread
    send and steer, the inter-thread detection heuristic).
