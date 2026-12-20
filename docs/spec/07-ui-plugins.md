# 07 — UI plugins

The UI can be extended in three ways, from cheapest and safest to most powerful.

| Level | Who writes it | Runs code in the webview? | Cost |
|---|---|---|---|
| 1. Declarative contributions | Core plugins and UI plugins | No | None |
| 2. Sandboxed panels (iframe) | UI plugins | Yes, isolated | A few MB per open panel |
| 3. Inline modules | Trusted UI plugins | Yes, in the page | Lowest |

**Core plugins can only use level 1.** Connecting to a remote core therefore never runs
that core's code in your webview ([ADR 0007](../decisions/0007-core-plugins-declarative-ui.md)).

## Slots

| Slot | Content |
|---|---|
| `sidebar.section` | A section in the sidebar; props: the active tab's core and workspace |
| `inspector.tab` | A tab in the right-hand inspector; props: the active tab's core and workspace, and its thread if one is open |
| `statusbar.item` | A status bar item |
| `composer.accessory` | A control next to the message composer |
| `thread.header` | Controls in a thread's header |
| `thread.view` | The main view of a thread; the UI kernel mounts the first enabled one |
| `transcript.renderer` | A renderer for an event kind, including `plugin.event` kinds |
| `settings.page` | A page in Settings |
| `view` | A view opened as a tab in any pane, several times, each with its own `args` ([06](06-client.md#view-tabs)) |
| `composer.button` | A sandboxed panel plugin's declarative button in the message composer (since 0.1.9) |
| `statusbar.button` | A sandboxed panel plugin's declarative status bar button (since 0.1.9) |
| `command` | A palette command |

Slots are versioned with the UI SDK. Adding a slot is a minor change.

**Placements.** A contribution to `sidebar.section`, `inspector.tab` or `view` may list
the places it can go: `placements` in `ctx.slots.register` or on a panel's manifest slot
entry (`{ slot = "inspector.tab", id = "files", title = "Files", placements =
["inspector.tab", "view"] }`). Its `slot` is the default and must be in the list. The UI
kernel then offers **Move to the left sidebar**, **Move to the right sidebar** and **Move
to a main tab** in the contribution's menu (a sidebar section's `⋯` button, a right
sidebar tab's or a view tab's right-click menu), and saves the choice per client.
Moving closes the contribution where it was (all its view tabs when it leaves the main
area) and shows it in the new place. A contribution is mounted with the props of the place
it is in, whose `placement` says which (since 0.1.9).

## Versions

The UI SDK is at **0.1.17** (0.1.0 plus sandboxed panels in 0.1.1, `CommandResult`
and `x-secret` secret names in 0.1.2, the thread queue in `ThreadView` in 0.1.3,
steering transcript items plus `ThreadView.notSteered` in 0.1.4, per-turn attribution,
`ThreadView.switches` plus `handoff` transcript items in 0.1.5, `ctx.ui.pickModel`
in 0.1.6, theme preview/import/remove helpers in 0.1.7, `Connection.protocol`,
`Mountable.update` plus `ctx.ui.updateItem` in 0.1.8, view tabs with `ctx.ui.openView`,
workspace context without a thread, `ctx.ui.popover` and `ctx.ui.dialog`, `placements`
with Move to…, declarative `composer.button`/`statusbar.button` for panels, and
`ctx.ui.openExternal` in 0.1.9, `PanelButton.topic` live text updates in 0.1.10,
`ViewHandle.setCaptureKeys` with `Ctrl+Shift+Escape` release in 0.1.11,
`ctx.ui.webview` and `ctx.ui.openPort` with the `[ui] webview` and `ports` grants in
0.1.12, `answers` on approval transcript items with the `Question` types in 0.1.13 (removed
in 0.1.17), and `ctx.composer` (`insert`/`register`), panel bridge `thread`
injection and `composer.insert` for `inspector.tab`/`sidebar.section`/`view` panels, and
`ViewProps.thread` in 0.1.14, and [client tools](#client-tools) (`ctx.tools.handle`,
`[[contributes.tools]]`), page automation on `WebviewHandle` with the `[ui] automate`
grant, and `ctx.ui.listPorts` in 0.1.15, forms, contract calls and contract topics in
0.1.16, and in 0.1.17 the removal of `answers`, the `Question` types,
`questionsToForm` and `formValuesToAnswers`: approvals carry a `form` and are answered
with `values`) and freezes at 1.0 after M5,
before the official registry opens to third parties
([ADR 0014](../decisions/0014-ui-sdk-versioning.md),
[ADR 0020](../decisions/0020-interface-freeze-after-m5.md)). A UI plugin's `api` is a
range over the UI SDK version (`api = "^0.1"`), separate from the kernel plugin API of
core plugins. The slot list and the token set of each published SDK version are files in
`web/sdk/api/<version>/` (`slots.json`, `tokens.json`); `web/sdk/api/PUBLISHED` records
their hashes, and a test fails if a published version changes. A version that changes neither list
(0.1.1 through 0.1.8, 0.1.10 through 0.1.15) adds no directory; its lists are those of the preceding
published snapshot. Version 0.1.9 adds
`composer.button` and `statusbar.button` in `web/sdk/api/0.1.9/`.

### SDK packages

`@kumikit/ui-sdk` and `@kumikit/protocol` are published on npm
([ADR 0048](../decisions/0048-publishing-the-plugin-sdks.md)). A UI plugin depends on
`@kumikit/ui-sdk` by version (`"@kumikit/ui-sdk": "^0.1.15"`) and builds with any
bundler; the templates use Vite.

- **Entry points.** `@kumikit/ui-sdk` (level 3 types and helpers),
  `@kumikit/ui-sdk/panel` (`connectPanel` for level 2), and
  `@kumikit/ui-sdk/api/<version>/slots.json` and `tokens.json`. Each has compiled
  JavaScript and declarations, and works with `bundler` and `nodenext` resolution.
- **Versions.** `@kumikit/ui-sdk` has the version in [Versions](#versions);
  `@kumikit/protocol` has the protocol's (`0.24.0` for protocol 0.24,
  [02](02-protocol.md)). The published `@kumikit/ui-sdk` depends on
  `^<protocol package version>`.
- **Building.** The packages in `web/sdk` and `web/protocol` point at their TypeScript
  sources for the workspace and are marked `private`. `node scripts/npm-packages.mjs
  check` builds the publishable packages into `target/npm/`, packs them and checks the
  tarballs as a consumer would; CI's `sdk-packages` job runs it. The release workflow
  publishes, with stable releases only, each package whose version is not on npm yet.

## Manifest

UI plugins use the same `plugin.toml` rules as core plugins for `id`, `name`,
`version`, `description`, `license` and `repository`, checked against
`sdk/schema/ui-plugin-manifest.schema.json`. Themes are plain `.json` resource files, not
plugins ([08](08-themes.md), [ADR 0037](../decisions/0037-themes-as-resource-files.md)).

| | Core plugin | UI plugin |
|---|---|---|
| `kind` | provider, tool, bot, integration | `["ui"]` |
| `api` | kernel plugin API (`^0.2`) | UI SDK (`^0.1`) |
| Code | `[runtime]` (WASM) | `[ui] entry`, `isolation` |
| Permissions | `[permissions]` | none; `[requires] core`, `[ui] network` for panels, `[ui] webview`, `ports` and `automate`, and trust for third-party inline code |
| Contributes | providers, commands, settings, … | `slots`, `commands`, `settings`, `tools` (inline plugins) |
| Installed by | the core (`plugin.install`) | the shell's client plugin store, or `kumikit plugin add` into the same store |

A package is either a core plugin or a UI plugin (`kind = ["ui"]`); each installer
refuses the other's packages, except `kumikit plugin add`, which sends a UI plugin to this
computer's client plugin store instead of to the core ([10](10-distribution.md#local-packages)).
While a local UI plugin is being written, the app reloads it after each reinstall
([06](06-client.md#ui-kernel-svelte-webkernel), Reload). `isolation = "inline"` is level 3; `"iframe"` is level 2,
whose `entry` is an HTML file. The shell checks the structure and that the files exist; the UI kernel
checks the contents when it loads a plugin (slot names).
`requires.core` lists core plugins as `<plugin id>@<semver range>` (for example
`kumikit.git@^1`). An entry is met on a connection when that core reports the plugin as
enabled (in `core.hello` or the latest `core.pluginsChanged`) at a version in the range. A
UI plugin's module is loaded and activated once; its slot contributions and commands are
offered only while the active tab's core meets every entry, and `thread.view` and
`transcript.renderer` are chosen per tab. A plugin without `requires.core` shows on every
core.

## Level 1: declarative contributions

Data in the manifest (or returned by a core plugin at runtime) that the UI kernel renders
with its own components:

- **Settings**: JSON Schema with UI hints (`x-widget`, `x-secret`, `x-order`).
- **Commands**: id, title, icon, keybinding, `when` clause. A core plugin's commands
  (`command.list`) appear in the palette for tabs on that core; running one
  (`command.run`, in the tab's workspace for `workspace` commands) shows its result: a
  notification for `message`, and a view for `view`, whose `form` submits by running the
  command it names with the form's values.
- **Status items**: text, icon, tooltip, command; updated by the plugin.
- **Views**: a small vocabulary of models: `list`, `tree`, `table`, `markdown`,
  `key-value`, `form`, `progress`. The plugin supplies data and command ids; the UI kernel
  draws them with the active theme.
- **Notifications and quick picks**.

The vocabulary's types (`DeclarativeView`, `SettingsSchema`, `StatusItem`,
`CommandResult`) are part of the UI SDK (`CommandResult` since 0.1.2). Settings pages for
core plugins are drawn from `settings.schema`; a field with `x-secret` shows only "set" or
"not set" and writes with `secret.set`. A UI plugin's `contributes.settings` names a schema file; the UI kernel draws
its page and keeps the values in the plugin's client storage.

This covers most plugin UI and keeps it consistent with the theme for free.

## Level 2: sandboxed panels

```toml
id = "community.ui-git-graph"
kind = ["ui"]
api = "^0.1.1"
[ui]
entry = "dist/index.html"
isolation = "iframe"
network = []                       # https hosts the panel may contact
[requires]
core = ["kumikit.git@^1"]
[contributes]
slots = [{ slot = "inspector.tab", id = "git-graph", title = "Graph" }]
```

Decided in [ADR 0019](../decisions/0019-sandboxed-panels.md).

- **Slots.** A panel contributes through `[contributes] slots` to `sidebar.section`,
  `inspector.tab`, `view` or `settings.page`, and declares `composer.button` and
  `statusbar.button` buttons; other slots are refused for `iframe` plugins. Its document
  is loaded only when its slot is shown.
- **Buttons.** A button entry has `id`, `title` (its accessible name and the title of what
  it opens), an optional `icon` (an `.svg` in the package, drawn in the text color as a
  mask), `text` (next to the icon, up to 40 characters), `tooltip`, an optional `topic`
  (`{ plugin, name, scope? }`, where `plugin` is in `requires.core`; `bus.message` events
  whose `data` carries `{ text?, tooltip? }` update the button's text and tooltip live),
  and `opens`:
  `{ in = "popover" }` (next to the button), `{ in = "dialog", size = "small" }` (or
  `medium`, `large`) or `{ in = "tab", view = "<view id>" }` (opens or focuses one of the
  plugin's views). A popover or dialog holds a new frame of the panel document with its
  own bridge; its `hello.slot` is `popover` or `dialog`, `contribution` the button's id,
  and `ui.close()` closes it. A frame opened from a composer button acts for that
  composer's thread and has `composer.insert(text)`. Pressing the button again closes
  what it opened.

  ```toml
  slots = [
    { slot = "statusbar.button", id = "prs", title = "Pull requests", icon = "pr.svg", text = "PRs", opens = { in = "dialog", size = "large" } },
    { slot = "composer.button", id = "snippets", title = "Snippets", icon = "snip.svg", opens = { in = "popover" } },
  ]
  ```
- **Frame.** `<iframe sandbox="allow-scripts">` loading `[ui] entry` from the plugin's own
  URL (`kumikit-plugin://<id>/`, `http://kumikit-plugin.localhost/<id>/` on WebView2,
  `/ui-plugins/<id>/` in the browser client), with no referrer. Without
  `allow-same-origin` the panel has an opaque origin: it cannot reach the app's DOM,
  storage or cookies. It cannot navigate the top window, open popups, submit forms or
  show modal dialogs. If the frame loads a second document, the UI kernel removes it,
  closes its bridge and says so in the slot.
- **CSP.** Every file of a panel plugin is served with its own CSP: `default-src 'none'`;
  scripts, styles, fonts and images (and `data:` images) only from that plugin's
  directory; `connect-src` only the `https` hosts listed in `[ui] network` (none by
  default); no frames, forms, base changes or objects. The panel's files are sent with
  `Access-Control-Allow-Origin: null` (or the app's origin when requested from it, with
  `Vary: Origin`), so its opaque origin can fetch its module scripts and stylesheets while
  the UI kernel can load its declarative button icons and schemas. In the browser client they may be framed only by the
  core's own page (`frame-ancestors` the core's origin); every other file keeps
  `frame-ancestors 'none'`.
- **Network.** `[ui] network = ["api.example.com"]` lists the hosts the panel may contact.
  They are shown at install and when an update adds one.
- **Bridge.** At the frame's first load the UI kernel transfers a `MessagePort` to it
  (`{ type: "kumikit.panel", version: 1 }`); all later messages use that port, and other
  `window` messages are ignored. Calls are `{ id, method, params }` answered by
  `{ id, result }` or `{ id, error }`, at most 1 MiB each and 64 in flight.
- **SDK.** `@kumikit/ui-sdk/panel` exports `connectPanel(): Promise<PanelContext>`: the
  UI SDK below, asynchronous: `slot` and `props` (the tab's address), `connection.call` and
  `connection.subscribe`, `threads.watch`, `theme` (tokens, appearance, `onChange`; the SDK
  applies the tokens to the panel's document as `--kk-*` properties and the UI kernel
  pushes changes live), `storage` (async `get`, `set`, `delete`), `notify`, and
  `commands.run` for the plugin's own commands, `ui.openView` for its own views,
  `composer.insert(text)` (returning a `Promise<boolean>`) in `inspector.tab`,
  `sidebar.section`, `view` panels and `composer.button` popovers/dialogs (since 0.1.14;
  formerly only composer buttons), and, in a popover or dialog, `ui.close`. In a view tab it also has `view`: the
  instance's `key` and `args`, and `setTitle`, `setStatus`, `setDirty`, `setArgs` and
  `close` (since 0.1.9).
- **What a panel may call.** Only its tab's connection (for a panel in a view tab, the
  core and workspace the view was opened for), and only:
  - read-only kernel methods: `workspace.list`, `thread.list`, `thread.get`,
    `provider.list`, `provider.models`, `plugin.list`, and subscriptions to `thread:` and
    `workspace:` topics, with thread and workspace reads limited to the tab's workspace;
  - `<pluginId>/*` methods of the plugins in its `requires.core`; their `workspace`
    param is always the tab's (the bridge replaces whatever the panel sends), and their
    `thread` param is always the tab's thread (injected when the tab has a thread and
    stripped otherwise, so a panel cannot target another thread's worktree;
    [ADR 0050](../decisions/0050-checkout-context-and-workspace-search.md));
  - `plugin:<pluginId>/<name>` and `plugin:<pluginId>/<name>/<workspace>` topics of the
    plugins in its `requires.core`; for workspace-scoped topics the bridge rewrites the
    workspace to the tab's (and refuses when the tab has no workspace).
  - with `requires.uses`, contract topics and methods
    ([Contracts for UI plugins](#contracts-for-ui-plugins)).

  Everything else fails with `permission_denied`: other connections, writes (`thread.send`,
  approvals, `plugin.*`, `registry.*`, `settings.*`, `secret.*`, `auth.*`,
  `core.shutdown`), and every shell command (profiles, the client plugin store). The
  shell's IPC is not reachable from a panel.
- **Trust.** Panels need no trust prompt; changing a plugin from `iframe` to `inline` in an
  update asks for trust again.

## Level 3: inline modules

```ts
import type { Plugin } from '@kumikit/ui-sdk';

export default {
  activate(ctx) {
    ctx.slots.register('transcript.renderer', {
      kind: 'plugin.event:community.diagram/rendered',
      mount(el, { event }) {
        el.textContent = event.data.title;
        return () => { el.textContent = ''; };   // unmount
      },
    });
  },
} satisfies Plugin;
```

- Runs in the page with access to the DOM it is given. Used for first-party plugins
  (`kumikit.ui-chat`, `kumikit.ui-settings`, `kumikit.ui-usage`) and for plugins the user
  explicitly marks trusted, and for things where an iframe per item is too expensive
  (transcript renderers). `kumikit.ui-usage` contributes a `thread.header` meter for the
  thread's provider and an **Agent usage** dialog (per-provider tabs for enabled
  providers, plan limits, 30-day statistics, activity heatmap and on-demand refresh;
  [ADR 0035](../decisions/0035-usage-statistics-and-plan-limits.md)).
- `mount(el, props) → unmount` keeps the API framework-agnostic: a plugin can use Svelte,
  another framework or none. Svelte plugins compile to plain JS and are the lightest.
- A plugin that throws in `activate` or `mount` is caught and its slot shows an error
  placeholder. After 3 failures in one session the plugin is disabled and the user is told.

## UI SDK

`@kumikit/ui-sdk` exposes the same API at levels 2 and 3:

- `ctx.slots.register(slot, contribution)`
- `ctx.commands.register(id, handler)` / `ctx.commands.run(id, args)`
- `ctx.connection` — the tab's connection: `call(method, params)`, `subscribe(topic, after)`,
  limited by the plugin's declared needs. Subscriptions fan out from the UI kernel's own,
  because a connection has one subscription per topic.
- `ctx.threads.watch(address, fn)` — the UI kernel's folded view of a thread and its
  events; returns a function that stops watching
- `ctx.theme.tokens`, `ctx.theme.appearance` and `ctx.theme.onChange(fn)`; `ctx.theme.variants`,
  `ctx.theme.choice` and `ctx.theme.select(choice)` list and switch the installed themes
- `ctx.storage` — small per-plugin client-side storage
- `ctx.composer.insert(text, { address? })` — inserts text into the active thread's (or
  addressed thread's) message composer and focuses it, returning `true` when a composer
  handled the insertion and `false` otherwise; `ctx.composer.register(address, handler)`
  registers a `thread.view` plugin's composer handler for that thread and returns an
  unregister function (since 0.1.14;
  [ADR 0050](../decisions/0050-checkout-context-and-workspace-search.md))
- `ctx.notify(message)`
- `ctx.ui.markdown(el, text)` — renders markdown with the UI kernel's renderer (raw HTML
  shown as text)
- `ctx.ui.renderItem(el, props)` — mounts the `transcript.renderer` registered for an item
  (by any plugin), or a plain fallback, so a thread view shows other plugins' renderers
- `ctx.ui.renderAccessories(el, props)` — mounts every `composer.accessory` contribution
  into `el` (since 0.1.5)
- `ctx.ui.pickModel(anchor, request)` — opens the UI kernel's model picker next to
  `anchor` (search, recent models, providers with icons, models and per-model settings)
  and resolves with `{ provider, model, options }` or `undefined` if dismissed (since 0.1.6)
- `ctx.ui.openView(id, args?, { pane?, reuse?, preview? })` — opens one of the plugin's own views
  as a tab for the active tab's core and workspace, in the active pane or (`pane:
  'split'`) a new split on its right, and returns the instance's key; `reuse` focuses an
  open instance with the same `args` instead, and `preview` reuses a non-dirty preview tab
  of the same view in that workspace in place (delivering updated `args` via
  `ctx.view.onArgsChange` on sandboxed panels without reloading the frame; opening without
  `preview` pins a matching preview tab). A panel has the same call on its bridge
  (`ui.openView`), acting for the panel's core and workspace. Every view is also offered
  in the palette as "Open <title>" unless it is registered with `palette: false` (in a
  panel's manifest, `palette = false` on the slot entry); a view may also declare
  `singleton: true` (`singleton = true` in a manifest) to keep at most one instance per
  core and workspace, and `scope: 'workspace' | 'global'` (`scope` in a manifest) to
  control whether it may attach as a split only to its own workspace's project tab or to
  any project tab. The kernel command
  `view.open { view: "<plugin>/<id>", args?, pane?, reuse? }` opens any registered view
  (since 0.1.9)
- `ctx.ui.popover(anchor, content, { label, placement? })` and `ctx.ui.dialog(content, {
  title, size? })` — the UI kernel's popover next to `anchor` (above it unless there is
  no room, or `placement: 'below'`) and modal dialog (`small`, `medium` or `large`, with a
  title and a close button). The UI kernel draws the surface with the theme, moves focus
  to the content's first control (or the one marked `data-autofocus`) and back to the
  anchor (or what had focus) when it closes, keeps Tab inside a dialog, and closes on
  Escape (not during IME composition) and on a click outside a popover or on a dialog's
  backdrop. Opening a popover closes the one open before; dialogs may stack. The content
  gets `{ close }`; both return `{ close, closed }`. Their fade uses the motion tokens, so
  it is instant with reduced motion. A plugin's popovers and dialogs close when it is
  disabled; content that throws counts as a failure of the plugin (since 0.1.9)
- `ctx.ui.openExternal(url)` — opens a link outside the app and resolves with whether it
  did. Only `https`, or `http` on `localhost`, `127.0.0.1` or `[::1]`, and never with a
  user name or password in the URL; anything else is refused without asking. The first
  link a plugin opens to a host shows the whole URL and asks; after **Open**, links from
  that plugin to that host open without asking (saved per client, `externalHosts`). In
  the desktop app the link opens in the system browser through the shell (`open_external`,
  [06](06-client.md#shell-rust-kumikit-shell)), which checks the URL again; in the browser
  client it opens in a new tab with no opener. A panel has the same call
  on its bridge (`ui.openExternal`), since its frame cannot open popups (since 0.1.9)
- `ctx.ui.webview(el, { url })` — shows a web page over `el` in a native child webview
  ([06](06-client.md#shell-rust-kumikit-shell),
  [ADR 0042](../decisions/0042-native-browser-webview-and-local-port-proxy.md)). Only for
  plugins whose manifest has `[ui] webview = true` (shown at install as "can show web
  pages"), and only in the desktop app: elsewhere, or without the grant, it returns
  `undefined` and the plugin falls back to `openExternal`. Only `http`/`https` pages with
  a host and `about:blank` load. The handle has `url`, `title`, `loading`, `navigate`,
  `back`, `forward`, `reload`, `onEvent` (`loading`, `loaded`, `title`, `new_window`,
  `blocked`) and `close`. The UI kernel keeps the page over the element as the layout
  changes, hides it while the element is hidden, and hides it while an element with role
  `dialog`, `alertdialog`, `menu` or `listbox` (or `data-kk-occludes`) overlaps it, that
  is a popover, dialog, menu or the palette. While covered, the element gets
  `data-kk-webview="covered"` and shows the page's title on a plain surface in its place.
  A plugin's pages close when it is disabled (since 0.1.12)
- `ctx.ui.openPort(port, { connection? })` — makes a port on the core machine's loopback
  interface reachable from this client and resolves with `{ url, close }`, or `undefined`
  where nothing can listen (the browser client). Only for plugins whose manifest has
  `[ui] ports = true` ("can open web servers running on a core's machine"). It calls
  `proxy.open` ([02](02-protocol.md#additions-in-017)) on the active tab's core (or
  `connection`), and the desktop shell serves it: the port itself for the local core, a
  tunnel for a core over TLS or SSH. A remote core refuses until the user turns on **Allow
  port forwarding over remote access** for it; the rejection is passed on. Proxies close
  with the plugin (since 0.1.12)
- `ctx.ui.listPorts({ connection? })` — the TCP ports listening on the core's machine
  (`proxy.listeners`, [02](02-protocol.md#additions-in-024)): `{ port, address, pid?,
  process? }`, one per port, lowest first. Same grant and the same remote-core rule as
  `openPort`; without the grant it rejects (since 0.1.15)
- Page automation on a `WebviewHandle` ([ADR 0051](../decisions/0051-client-tools-and-webview-automation.md)),
  only for plugins whose manifest has `[ui] automate = true` (which needs `webview = true`,
  inline plugins only; shown at install as "can read and control the pages it shows", and
  asked again when an update adds it); for others the methods reject:
  `inspect()` → `PageInfo { url, title, text, elements }` (visible text at most 32 KiB, at
  most 200 interactive elements, each `{ selector, role, name, tag }` with a selector that
  matches only it); `click(selector)` and `type(selector, text)` (sets the value with the
  native setter, fires `input` and `change`, never submits), both rejecting with
  `not_found` when nothing matches; `pick()` → the `PickedElement` the user clicks
  (`{ url, title, selector, tag, text, markup, bounds }`), or `undefined` on Escape, a new
  page or a newer pick; `snapshot()` → `PageSnapshot { data, mimeType: "image/png", width,
  height }`, scaled down by the UI kernel to at most 2048 px on its long edge and 5 MiB.
  What these return comes from the page: show it as data, never as markup or
  instructions ([11](11-security.md)). The shell runs them ([06](06-client.md#shell-rust-kumikit-shell))
  (since 0.1.15)
- `ctx.ui.renderForm(el, options)` — mounts the UI kernel's form renderer (the JSON
  Schema subset of [03](03-kernel.md#forms)) into `el`, with keyboard, IME and reduced-motion
  support, and returns an unmount function (since 0.1.16)
- `ctx.tools.handle(name, handler)` — serves one of the plugin's [client tools](#client-tools)
  and returns a function that stops serving it (since 0.1.15)
- `sidebar.section` mounts get `WorkspaceProps` (`connection`, and `workspace` when the
  active tab has one, with or without an open thread); `inspector.tab` mounts get
  `InspectorProps`, the same plus `address` when a thread is open. They are mounted again
  when the active core or workspace changes (an inspector tab also when the thread does),
  and not otherwise (since 0.1.9; before, sections got only `connection` and inspector
  tabs `address` and `connection`)
- `view` mounts get `ViewProps`: `args`, `connection`, `workspace` (the core and
  workspace the view was opened for), optional `thread` (the thread id when opened from a
  thread tab, since 0.1.14) and `view`, a `ViewHandle` with `key`, `setTitle`,
  `setStatus('idle' | 'running' | 'attention')`, `setDirty`, `setArgs`, `setCaptureKeys`
  (since 0.1.11) and `close`
  ([06](06-client.md#view-tabs); since 0.1.9). Sandboxed panels may also call `pty.list`,
  `pty.write`, `pty.resize`, `pty.close` and subscribe to `pty:<id>` strictly for sessions
  owned by plugins in their `requires.core` within the tab's workspace.

## Client tools

Decided in [ADR 0051](../decisions/0051-client-tools-and-webview-automation.md). An inline
UI plugin can offer agents tools that run in the client, for example to read the page it
shows in a native webview. The agent of a thread sees them only while a window shows
that thread ([03](03-kernel.md#client-tools)).

```toml
[[contributes.tools]]
name = "read_page"            # [a-z0-9_]{1,32}; the agent sees acme_browser__read_page
title = "Read the page"       # optional
description = "Returns the text and the interactive elements of the page in the Browser view."
input = "tools/read_page.json" # a JSON Schema object in the package
effect = "read"               # read, or write (the default): write calls need approval
```

```js
ctx.tools.handle('read_page', async (input, { thread, signal }) => {
  const page = await handle.inspect();
  return JSON.stringify(page);   // a string is one text item
});
```

- The UI kernel registers the declared tools of its enabled inline plugins on every
  connection (`tool.client.register`), and reports the thread the active tab shows
  (`client.focus`) ([02](02-protocol.md#additions-in-024)). A tool without a handler fails
  with "not available in this window". Iframe plugins cannot declare tools.
- The core has checked the input against the schema, and the user has approved a `write`
  call, before the handler runs. The handler gets the input and `{ thread, workspace,
  signal }`; `signal` aborts when the turn ends or after 60 s.
- It resolves with a string or a list of MCP content: `{ type: "text", text }` or `{ type:
  "image", data, mimeType }` (base64 PNG, JPEG, GIF or WebP, at most 5 MiB). A thrown
  error fails the call with its message.
- The tools are listed at install ("agents can use: …"). An update that adds tools does
  not ask again: a tool runs only code the user already trusted, and each `write` call
  needs approval.

## Contracts for UI plugins

> **Since UI SDK 0.1.16 ([ADR 0052](../decisions/0052-plugin-contracts-bus-and-plugin-calls.md)).**

A UI plugin can use data from whichever core plugins provide a contract, without naming
them:

```toml
[requires]
uses = ["kumikit.usage@1"]
```

- **`requires.uses`** lists contracts (ids from [04](04-plugin-host.md#plugin-api-06)).
  They are shown at install ("can read and use Plan limits (`kumikit.usage@1`)") and
  when an update adds one, as `[ui] network` hosts are.
  Unlike `requires.core`, an unmet `uses` does not hide the plugin: with no provider, its
  topics are simply empty.
- **Panel bridge.** Besides what is listed above, a panel may:
  - subscribe to `contract:<id>/<name>` topics of the contracts in its `uses`, getting
    retained values first and then `bus.message` events
    ([02](02-protocol.md#bus-forms-and-contract-calls)); for workspace-scoped
    topics the bridge sets the workspace to the tab's, as for plugin topics;
  - call `<plugin id>/<contract id>/<method>` for a method of a contract in its `uses`,
    on any plugin that provides it (found in `plugin.list`'s `contracts`), with the tab's
    `workspace` and `thread` injected as for plugin methods.

  Anything else stays `permission_denied`.
- **Buttons.** A `statusbar.button` or `composer.button` `topic` may name a contract
  topic (`{ contract, name, scope? }`, with the contract in `uses`) as well as a plugin
  topic.
- **Forms.** The UI kernel draws one form renderer for confirm dialogs, and the UI SDK
  offers it to UI plugins, framework-free, so `ui-chat` draws question approvals with it
  (`TranscriptItem` gains `form?` and `values?`). Keyboard, IME and **Approve all**
  behave as today.
