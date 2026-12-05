# M10 — Plugin surfaces and capabilities

- **Goal:** Give plugins built outside this repository the surfaces and core
  capabilities they need for a browser, a terminal, a file explorer and a GitHub issue and
  PR viewer, without building those plugins here
  ([roadmap M10](../spec/12-roadmap.md#m10--plugin-surfaces-and-capabilities),
  [ADR 0039](../decisions/0039-plugin-placements-and-view-tabs.md),
  [ADR 0040](../decisions/0040-core-capabilities-for-ui-facing-plugins.md),
  [ADR 0041](../decisions/0041-kernel-owned-pty-sessions.md),
  [ADR 0042](../decisions/0042-native-browser-webview-and-local-port-proxy.md)).
- **Status:** done (closed; all four phases and follow-up polish merged and released as `v0.1.0`)

## What each future plugin needs

| Plugin (external) | Placement | Core and client capabilities |
|---|---|---|
| File tree explorer | Right sidebar or left sidebar section; files open in a view tab | `kumikit:host/files` with `watch`, plugin topics, workspace context without a thread, attach to composer |
| GitHub issues and PRs | View tab, right sidebar, status bar button with a dialog | Plugin topics, `confirm` for merge, `openExternal`; the rest lives in `kumikit-plugin-github` (methods, UI plugin) |
| Terminal | View tab (and splits) or right sidebar | Kernel PTY sessions, `pty.*` protocol and topic, keyboard capture in a view |
| Browser | Right sidebar or view tab | Native child webviews in the shell, local port proxy, `openExternal` fallback in the browser client |

## Steps

Each phase ends with its verify step passing. Phases A and B can be released on their own
(`v0.1.0-m10.1`, `v0.1.0-m10.2`, …).

### Phase A — UI surfaces (ADR 0039, UI kernel and UI SDK only)

- [x] **A.1 — View tabs.** `web/kernel/src/app.svelte.ts` layout model: tabs become thread
  or view tabs; any pane, splits, several instances with their own `args`, restore at
  start, title, status light and dirty flag through a view handle. `TopBar`, `App` and
  the tab menu follow. Tests: Vitest for the layout model and restore, Playwright for two
  view tabs in a split.
- [x] **A.2 — `ctx.ui.openView`.** Open a view in the active pane or a new split, from
  plugin code and from commands.
- [x] **A.3 — Workspace context.** `inspector.tab`, `sidebar.section` and `view` props carry
  `{ connection, workspace? }` without an open thread.
- [x] **A.4 — Popover and dialog.** `ctx.ui.popover(anchor, mountable)` and
  `ctx.ui.dialog(mountable, options)`, hosted by the UI kernel (focus in and back, Escape,
  outside click, reduced motion). Move the `ui-chat` Schedule popover onto it. Light and
  dark axe checks.
- [x] **A.5 — Placements and Move to….** `placements` in the manifest schema and in
  `ctx.slots.register`; **Move to…** in the contribution menu, saved per client.
- [x] **A.6 — Panel buttons.** Declarative `composer.button` and `statusbar.button` for
  iframe plugins, opening one of their panels in a popover, dialog or tab. Panel frames
  inside popovers and dialogs get their own bridge.
- [x] **A.7 — `ctx.ui.openExternal`.** System browser in the desktop app through
  `tauri-plugin-opener` (`open_external` in the shell), a new tab in the browser client;
  first use per plugin and host shows the URL.
- [x] **A.8 — UI SDK release.** New `web/sdk/api/<version>/` snapshot (slots, tokens),
  `PUBLISHED`, `UI_SDK_VERSION`, templates and `07-ui-plugins.md`/`06-client.md`.
- [x] **A.9 — Verify.** `npm run check`, `npm test`, bundle budget, Playwright Chromium,
  Linux desktop e2e, `check-templates.sh`, docs checks.

### Phase B — Core capabilities for UI-facing plugins (ADR 0040)

- [x] **B.1 — `kumikit:host@0.3.0` WIT.** `topics`, `files` and `confirm` interfaces;
  0.2.0 stays as published. Rust SDK modules and docs.
- [x] **B.2 — Plugin topics.** Host publish path, `plugin:<id>/<name>[/<workspace>]`
  topics in the protocol (minor version), workspace filtering, manifest `topics`. Fixture
  and generated TypeScript.
- [x] **B.3 — Files.** `list` (with `.gitignore`), `stat`, ranged `read`, `write`, `rename`,
  `remove`, `create-dir`, `watch` on `spawn_blocking`. Denied-path test per operation;
  `..` and symlink escape tests.
- [x] **B.4 — Confirm outside a turn.** Host call routed to the calling connection, UI kernel
  dialog, `cancelled` with no client.
- [x] **B.5 — Plugin-owned lifetimes.** Watches keep the instance loaded; closed on
  disable and stop. Footprint case with one idle watch.
- [x] **B.6 — Panel bridge.** Subscriptions to the topics of `requires.core` plugins, with
  the workspace set to the tab's. Live text for panel buttons from such a topic (A.6
  shipped static text).
- [x] **B.7 — Test plugin and template.** `test-plugins/` plugin using files, topics and
  confirm; a core-plus-UI plugin template that shows a file list.
- [x] **B.8 — Verify.** fmt, clippy (host and wasm), `cargo test --workspace`, protocol
  fixtures and `tsc`, `npm` checks, Playwright, footprint, docs checks.

### Phase C — Terminals (ADR 0041)

- [x] **C.1 — Supervisor PTYs.** `portable-pty` (license check, `cargo deny`), sessions with
  scrollback, resize, exit, ownership; Unix and Windows.
- [x] **C.2 — Host and permission.** `pty.open` in `kumikit:host@0.4.0` (0.3.0 shipped in
  Phase B), the `pty` manifest permission with `$SHELL`, the denied-path test.
- [x] **C.3 — Protocol.** `pty.list`, `pty.write`, `pty.resize`, `pty.close`, `pty:<id>`
  topic with scrollback reattach; workspace checks; panel bridge access for the owning
  plugin.
- [x] **C.4 — Remote access.** **Allow terminals over remote access** per core, refused by
  default over TLS and relay, allowed over SSH.
- [x] **C.5 — Keyboard capture.** A view can claim keys (Tab, Ctrl+…) the palette and app
  shortcuts would otherwise take, with one documented escape chord (`Ctrl+Shift+Escape`).
- [x] **C.6 — Test plugin.** Minimal terminal test plugin driving `sh`/`cmd` in e2e:
  type, see output, resize, reload the page and reattach.
- [x] **C.7 — Verify.** As B.8, plus PTY tests on all three OSes in CI.

### Phase D — Browser (ADR 0042)

- [x] **D.1 — Shell webviews.** `webview.*` commands in `kumikit-shell` (child webviews
  per plugin, bounds following the slot, no IPC, own data store), AGENTS.md shell rule
  exception.
- [x] **D.2 — UI SDK.** `webview = true` manifest grant, `ctx.ui.webview(el, options)`,
  hidden under popovers, dialogs, menus and the palette.
- [x] **D.3 — Local port proxy.** `proxy.open`/`proxy.close` in the protocol, HTTP and
  WebSocket tunnel over the connection, loopback only, `ports` grant off for remote cores
  by default. README privacy section.
- [x] **D.4 — Tests.** Desktop e2e webview suite (navigation, no IPC from the page, bounds
  while resizing a split), proxy tests through a remote test core.
- [x] **D.5 — Verify.** As B.8, plus the desktop e2e on Linux and Windows.

## Notes

- The plugins themselves (browser, terminal, file explorer, GitHub viewer) live in their
  own repositories or come from third parties. This repository ships only the surfaces,
  capabilities, test plugins and templates.
- `kumikit-plugin-github` needs its own work for the viewer: plugin methods for listing,
  reading, merging and check runs, a UI plugin, and `confirm` before merging.
- **A.1/A.2 findings** (recorded in ADR 0039 and 06-client, View tabs):
  - The view handle also has `setArgs` (a terminal saves its session id to reattach after
    a restart) and `close`. `openView` takes `reuse` so a file viewer can focus the tab
    already showing a file.
  - Splitting a pane whose active tab is a view does not copy the view (a second
    instance would attach to the same terminal session): the new pane gets the view's
    workspace draft, or nothing.
  - A view tab mounts when first shown and stays mounted while hidden. Moving it to
    another pane, or a split that rebuilds its pane, mounts it again: an iframe reloads
    whenever it moves in the DOM, so views keep what must survive in `args` or on the core.
  - `when` clauses gain `workspace.open`; workspace-scoped core commands and **New thread**
    use it, so a view tab without a workspace does not offer them. `tab.open` stays true
    for any tab.
  - The palette offers "Open <title>" for each view (opt out with `palette: false`).
  - WebKit Playwright runs need host libraries this dev machine lacks (`libflite1`); CI
    runs them.
- **A.4 findings:** `ctx.ui.popover` takes `{ label }` for its accessible name, and both
  calls return `{ close, closed }` (ADR 0039). Panel frames in popovers and dialogs come
  with A.6. Hosting them exposed a `SlotHost` bug: a throwing mount counted as three
  failures and disabled its plugin at once (fixed in its own commit).
- **A.5 findings:** the registered `slot` is the default placement and must be in
  `placements` (ADR 0039 said "the first placement"; `register(slot, …)` and the manifest's
  `slot` already name it). Placements are `sidebar.section`, `inspector.tab` and `view`.
  "Move to…" is three flat items rather than a submenu, since the context menu has no
  submenus.
- **A.6 findings:** no declarative status exists for UI plugins (`StatusItem` is an unused
  type), so button text is static until plugin topics (B.6). Buttons are manifest-only
  (an inline plugin has no panel document to open) and the shell's store now accepts the
  two slots for panels and checks that an `icon` is an `.svg` in the package. The new
  slots made the `web/sdk/api/0.1.9/` snapshot necessary here rather than in A.8.
- **A.7 findings:** the shell had no URL opener (links were only copied), so the plan's
  "existing opener" did not exist. Desktop uses `tauri-plugin-opener`'s Rust `open_url`
  behind `open_external` (plugin not registered, no JS API exposed, URL re-checked in
  Rust; exceptions recorded in ADR 0013 and AGENTS.md).
- **Phase B findings** (recorded in ADR 0040 and specs `02`, `03`, `04`, `07`, `11`):
  - Plugin topic events use the literal kind `"plugin.topic"` with `data: { plugin, kind,
    data }` (matching `ThreadEvent::PluginEvent`) so `TopicEvent` stays a narrow
    discriminated union in TypeScript and plugin kinds can never collide with core event
    kinds.
  - Because WASI 0.2 guests are single-threaded without background threads, `files.watch`
    returns a `watcher` resource that supports both `subscribe`/`next` and `forward(topic)`,
    so the host's debounced watcher publishes directly to the plugin's declared topic
    without blocking `rpc.handle`.
  - To respect the MIT/Apache/BSD/ISC/MPL-2.0 license allowlist (avoiding `notify`'s
    CC0-1.0), the host uses `ignore` (Unlicense/MIT) for `.gitignore` and native per-OS
    watchers (`inotify` ISC on Linux, `kqueue` MIT on macOS, `ReadDirectoryChangesW` via
    `windows-sys` on Windows).
  - `command.run` and `<plugin>/<method>` calls dispatch concurrently on per-connection
    tasks in `kumikit-core/src/rpc.rs` so `confirm.respond` is processed without
    deadlocking the connection read loop; disconnecting cancels pending confirmations.
- **Phase C findings** (recorded in ADR 0041 and specs `02`, `03`, `04`, `06`, `07`, `11`):
  - `pty.open` ships in `kumikit:host@0.4.0` (since `0.3.0` was published in Phase B).
  - PTY sessions are owned by plugin id (not WASM instance), so idle instance unloading
    leaves live terminals running; disabling/uninstalling the plugin kills its PTYs even
    if its WASM instance is already unloaded.
  - `pty.output` carries base64-encoded bytes so arbitrary terminal bytes and split UTF-8
    sequences survive JSON; `pty.write` accepts either UTF-8 `text` or base64 `bytes`.
  - `core.config.set` preserves `homeDir` when called with only `allowRemoteTerminals`,
    while `{}` keeps resetting `homeDir` to default for backwards compatibility.
  - `ViewHandle.setCaptureKeys(true)` (UI SDK `0.1.11`) bypasses global Kumikit shortcuts
    while focus is inside the view tab; `Ctrl+Shift+Escape` (including inside a sandboxed
    panel iframe via `view.escape`) releases capture and opens the command palette.
- **Phase D findings** (recorded in ADR 0042 and specs `02`, `06`, `07`, `11` and the
  README privacy section):
  - Child webviews need Tauri's `unstable` feature. The main capability now names the
    main *webview*, not the window: Tauri grants a window's capability to every webview
    in it, so plugin pages would otherwise get every app command.
  - On Linux, Tauri packs child webviews into the window's `gtk::Box`, where `set_bounds`
    has no effect. The shell moves them into a `gtk::Overlay` around the app's webview
    (`gtk`, `webkit2gtk`, already in the tree via Tauri).
  - Covered pages show their title in place of a screenshot, since no cross-platform
    webview screenshot API exists.
  - The port tunnel is one `/proxy` WebSocket per TCP connection (`proxy.attach` with the
    device token and a 256-bit ticket, then raw binary frames), `ssh -W` for SSH cores,
    and the port itself for the local core. Protocol `0.17`.
  - UI grants `[ui] webview` and `[ui] ports` (UI SDK `0.1.12`), copied into the registry
    index; an update adding either asks again. Per-core **Allow port forwarding over
    remote access** (`allowRemotePorts`).
  - A split rebuilds the pane tree and remounts its views (phase A behavior), so the
    desktop suite checks webview bounds by toggling the sidebar instead.
  - `ctx.ui.webview` is for inline plugins only in this version: it needs an element of
    the plugin's DOM. Sandboxed panels keep `openExternal`.
