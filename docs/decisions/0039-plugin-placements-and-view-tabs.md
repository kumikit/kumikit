# 0039 — Plugin placements, view tabs, popovers and dialogs

- **Status:** Proposed
- **Date:** 2026-11-29

## Context

M10 is for plugins built outside this repository: a browser, a terminal, a file
explorer and a GitHub issue and PR viewer. Each needs to show up in more than one place,
and the UI SDK can't do that today:

- **Main-panel tabs.** The `view` slot replaces the whole main area (`mainView`). Tabs and
  split panes hold only threads, so two terminals side by side, or a terminal split next to
  a thread, are impossible. Nothing opens a view from plugin code, and a view can't set
  its tab's title or status.
- **Right sidebar without a thread.** `inspector.tab` gets `Partial<ThreadProps>`. A file
  tree needs the active workspace even when no thread is open.
- **Composer icon with a popup, and status bar widget with a modal.** `composer.accessory`
  and `statusbar.item` mount a control, but each plugin builds its own popover; the
  composer's Schedule popover is one such hand-built copy. Sandboxed panels cannot show a
  modal at all, because they run in an `iframe` that can't open dialogs or popups.
- **Iframe panels are limited to four slots.** They may contribute only `sidebar.section`,
  `inspector.tab`, `view` and `settings.page` ([ADR 0019](0019-sandboxed-panels.md)). Most
  third-party plugins will be panels, and they can't reach the composer or status bar.
- **Fixed placement.** A contribution is registered in one slot. A terminal is useful as a
  main tab or in the right sidebar, depending on the user.
- **Links.** No API opens a URL in the system browser, and panels can't open popups, so a
  GitHub sign-in or "open on github.com" has no way out.

## Decision

1. **Placements.** A contribution may declare several places it can go:
   `placements = ["inspector.tab", "view"]` in the manifest and in `ctx.slots.register`.
   The slot it is registered in is the default and must be in the list (as implemented:
   with `ctx.slots.register(slot, …)` and a manifest's `slot` key already naming one place,
   "the first placement" would have been a second way to say the same thing). Placements
   are limited to `sidebar.section`, `inspector.tab` and `view`. The UI kernel shows
   **Move to…** items in the contribution's menu and saves the user's choice per client.
   A contribution with one placement behaves as it does today.
2. **View tabs.** A `view` is a tab like a thread: it lives in any pane, can be split, can be
   opened several times (each instance has its own `args`), and is restored at start from its
   saved `args`. The UI SDK adds `ctx.ui.openView(id, args?, { pane?: 'active' | 'split' })`
   and gives a mounted view a handle to set its title, a status (`idle`, `running`,
   `attention`, matching thread status lights) and a dirty flag that asks before closing.
   The handle can also replace the view's saved `args` (`setArgs`, so a terminal can save
   its session id and reattach after a restart) and close its own tab. None of these
   remounts the view. A view tab mounts when first shown and stays mounted while another
   tab of its pane is in front. Splitting a pane whose active tab is a view does not copy
   the view (a second instance of a terminal would attach to the same session); the new
   pane gets the view's workspace draft, or nothing.
3. **Workspace context.** `inspector.tab`, `sidebar.section` and `view` props carry the
   active workspace address (`{ connection, workspace? }`) even when no thread is open.
4. **Popovers and dialogs from the UI kernel.** `ctx.ui.popover(anchor, mountable)` and
   `ctx.ui.dialog(mountable, { title, size })` are hosted by the UI kernel: focus moves in
   and returns to the anchor, Escape and an outside click close them, they follow the
   theme, and their motion respects `prefers-reduced-motion`. A popover also takes an
   accessible `label` (it is a `dialog` without a heading), and both return a handle to
   close them and a promise that settles when they close. For a sandboxed panel the
   UI kernel hosts a new frame of the same panel document in the popover or dialog, with
   its own bridge.
5. **Declarative buttons for panels.** An iframe plugin may contribute a declarative
   `composer.button` or `statusbar.button` (icon, label, tooltip, optional live text
   through its declarative status) that opens one of its own panels in a popover, a
   dialog or a tab. It still cannot mount code into the composer or status bar. As
   implemented in phase A the text is static: no declarative status for UI plugins exists
   yet, so live text waits for plugin topics
   ([ADR 0040](0040-core-capabilities-for-ui-facing-plugins.md)), which can push it from
   a `requires.core` plugin. These buttons are declared in the manifest only; inline
   plugins use `composer.accessory` and `statusbar.item`.
6. **External links.** `ctx.ui.openExternal(url)` opens `https` URLs (and `http` on
   `localhost`) in the system browser after the UI kernel shows the full URL the first
   time for each plugin and host. In the browser client it opens a new browser tab.
7. **Versioning.** All of this goes into a new UI SDK version with a new
   `web/sdk/api/<version>/` snapshot. New slots and methods are minor additions; the
   manifest's `placements` key and the new button slots go into the manifest schema.

## Consequences

- Plugin authors write one mountable and let the user choose where it goes. The Schedule
  popover in `ui-chat` moves onto `ctx.ui.popover`, so the UI kernel owns one popover.
- The layout model's tabs become a union of thread and view tabs. Persistence, tab
  restore, the tab context menu and the e2e layout tests change with it.
- Spec: `06-client.md` (tabs, panes, Move to…), `07-ui-plugins.md` (slots, placements,
  popover, dialog, openExternal, panel buttons). Each new surface gets light and dark axe
  checks.
- Follow-up: [ADR 0040](0040-core-capabilities-for-ui-facing-plugins.md) adds the core
  features these surfaces need.
