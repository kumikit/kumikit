# Plan — Streaming performance and repeating-schedule fixes

Follow-up to `v0.1.0-m9.3` addressing two measured streaming performance bottlenecks and
seven review findings on repeating deferred messages.

## Bottlenecks & findings

1. **Core SQLite `fsync` stalls (`synchronous=FULL` in WAL mode):** live profiling showed
   `kumikit-store-writer` spending 32.8 s kernel CPU and writing 1.71 GB of disk blocks
   for 25 MB of streaming events because every `text.delta` ran a `FULL`-synced commit.
   Switch WAL mode to `synchronous=NORMAL` (crash-safe against database corruption; syncs
   on WAL checkpoints rather than every delta).
2. **UI streaming churn in `ui-chat`:** every `text.delta` / `tool.output` frame tore down
   and remounted the Svelte item renderer (re-parsing full markdown and re-rendering large
   collapsed tool bodies), reset the 1 s elapsed timer `$effect`, and re-derived finished
   turns. Add optional `Mountable.update` + `ctx.ui.updateItem` in UI SDK `0.1.8`, update
   `ui-chat` renderers in place, throttle streaming markdown re-parses (~80 ms while
   `!done`), render collapsed `Tool` `<pre>` bodies lazily on open, isolate the elapsed
   timer on `hasOpenTurn`, and memoize finished-turn derivations.
3. **Archived threads still fire schedules:** exclude `t.archived = 0` in
   `repo::defer_earliest_at`, `repo::defer_due`, and `repo::defer_waiting_on_turn`; check
   `row.archived` in `fire_deferred` before mutating the log with `QueueUpdated`; and
   cancel/end repeating deferred entries in `thread_archive`.
4. **"Run now" on a repeating entry ends the series:** in `Kernel::queue_send_now`, keep
   the original input and repeat rule before clearing the trigger and queue the next
   occurrence via `queue_next_repeat`.
5. **Repeating series can end silently and abort other due entries:** in `fire_deferred`,
   treat a `start_run` failure as non-fatal after the entry has been fired into the queue
   (log a warning and still return `Ok(true)`), and handle errors per due entry in
   `defer_tick` so one failing thread never skips subsequent due entries or drops its
   repeat.
6. **Repeats pile up while busy or held:** when a repeating `at` entry becomes due while
   an earlier fired copy from the same series is still waiting in the thread's queue,
   advance the repeating entry's `trigger.time` to `next_repeat` in place instead of
   adding another waiting copy.
7. **Repeat sent to a `< 0.14` core silently becomes a one-off:** expose optional
   `Connection.protocol` in UI SDK `0.1.8` (`c.hello?.protocol`), and hide/disable Repeat
   in `SchedulePopover` when the core speaks a protocol older than `0.14`.
8. **Attachment-only drafts lose attachments when scheduled:** pass `hasAttachments` to
   `SchedulePopover`, allow empty text when attachments are present, and clear/attach the
   composer's pending attachments in `Chat.svelte`.
9. **"Weekdays" can run first on a weekend:** add `firstRunForRepeat` in `schedule.ts` to
   advance Saturday/Sunday picks to Monday at the same local time, and snap `At` in
   `SchedulePopover` when selecting Weekdays or picking a weekend time with Weekdays
   active.

## Steps

- [x] **1. Kernel WAL sync & scheduling fixes.** Switch `store/mod.rs` to
  `synchronous=NORMAL` (update `03-kernel.md`, `agent-reference.md`, `pragmas_are_set`).
  Fix archived-thread filtering & `thread_archive`, `queue_send_now` repeat preservation,
  `fire_deferred` / `defer_tick` error isolation, and repeat pile-up deduplication. Add
  kernel tests for every bug.
- [x] **2. UI SDK `0.1.8` & kernel context.** Add optional `Connection.protocol`,
  `Mountable.update`, and `ctx.ui.updateItem`; bump `@kumikit/ui-sdk` to `0.1.8` across
  workspace packages, lockfile, `kumikit-assets`, `kumikit-shell`, and `07-ui-plugins.md`.
- [x] **3. `ui-chat` streaming perf & SchedulePopover fixes.** In-place Svelte renderer
  updates, throttled streaming markdown in `Message.svelte`, lazy `<details>` body in
  `Tool.svelte`, fixed elapsed timer `$effect` and memoized finished turns in
  `Chat.svelte`; `< 0.14` Repeat gating, attachment-only draft scheduling, and weekend
  snapping for Weekdays. Add Vitest tests for every fix.
- [x] **4. Verify.** Docs, plugin names, keys, npm licenses, `cargo fmt`, host + wasm
  `clippy`, `cargo test --workspace`, `npm run check`, `npm test`, `npm ci` lockfile
  consistency, bundle, Playwright Chromium, and desktop e2e.
