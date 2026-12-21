# 06 — Client

The client is the Kumikit desktop app: a Tauri 2 **shell** around a Svelte 5 **UI kernel**
running in the system webview. It holds no project state; everything it shows comes from
cores over the protocol.

## Shell (Rust, `kumikit-shell`)

The shell's jobs, and its only commands ([ADR 0013](../decisions/0013-desktop-shell.md)):

- **Window and UI.** Creates the window and serves the UI kernel's files from the custom
  protocol `kumikit-app://localhost/`, and installed UI plugins from
  `kumikit-plugin://<id>/`. Where the webview exposes custom schemes as
  `http://<scheme>.localhost/` (WebView2 on Windows), that form is used. Every response
  carries the CSP: `default-src 'none'`, with scripts, styles, fonts and images only from
  the app and plugin schemes (images also from `data:`), no inline scripts or styles, no
  `eval`, frames only from the plugin scheme (sandboxed panels, [07](07-ui-plugins.md#level-2-sandboxed-panels)),
  and no network: `fetch` reaches only the app and plugin schemes and the shell's IPC.
  Files of a panel plugin carry that panel's own CSP instead. A path outside the plugin's
  directory is refused.
- **Window chrome.** On Linux and Windows the main window runs without OS decorations
  (`decorations(false)`); on macOS it uses native overlay traffic lights
  (`TitleBarStyle::Overlay` with `hidden_title(true)` inset into the left of the top bar).
  The shell exposes `window_chrome` (`{ borderless, nativeOverlay, tiling, customResize }`),
  detecting Linux tiling window managers (Hyprland, Sway, i3, niri, river, bspwm, awesome,
  dwm, xmonad, qtile, etc.) from session environment variables. In `auto` mode (the default),
  the top bar shows custom minimize/maximize(restore)/close buttons only on borderless
  stacking desktops (and hides them on tiling window managers and browsers); a
  **Window buttons** setting (`auto` / `show` / `hide`) in Settings → General lets users
  override detection. On undecorated Linux stacking desktops, thin edge strips call
  `startResizeDragging` while not maximized.
- **Local core.** The shell reaches the local core the way it reaches an SSH core: it runs
  the user's installed core ([The local core](#the-local-core)), never one from `PATH`, as
  `kumikit bridge --start --socket <address> --exit-when-idle-ms 2000`, without a window,
  and the connection is the bridge's stdio ([02](02-protocol.md#starting-a-core)). The
  bridge starts the core detached when none answers, so running agent turns keep going
  when the window closes. When the core refuses to start, the connection closes with the
  bridge's message as the reason. The shell does not compare versions: a running core on
  another protocol shows as `mismatch` ([State per connection](#state-per-connection)), and nothing else
  replaces a running core ([ADR 0053](../decisions/0053-core-and-client-release-independently.md)).
  Once all clients disconnect (after the grace window, so page reloads and quick
  reconnects reuse the core) and no agent turns or ready queued messages remain, the
  desktop-started core exits cleanly; standalone `kumikit serve`, `--listen`, and
  SSH-started cores stay up without an idle exit. On app exit the shell closes its bridge
  connections cleanly. If two windows start a core at once, both reach the same core.
- **Connection bridge:** `bridge_connect(profile, channel)` returns a connection id,
  `bridge_send(connection, line)` sends one JSON-RPC message, and `bridge_close(connection)`
  closes it. Incoming messages arrive in order on the channel, followed by a `closed`
  notice with a reason. The shell does not parse messages; it enforces the 8 MiB limit.
  Profiles are names, not addresses: the webview cannot open arbitrary sockets. Remote TLS,
  certificate pinning, token authentication and SSH live here, not in JavaScript. For a TLS
  profile the shell sends `auth.token` itself and attaches the connection only after it
  succeeds, so the webview's first message is always `core.hello`. `bridge_connect` and the
  profile commands fail with `{ code, message }`; the UI acts on the code: `unauthorized`
  (the token was refused: the device was revoked or the core forgot it),
  `certificate_changed`, `unreachable`, `unknown_profile`, `bad_address`, `invalid` (bad
  input such as a taken name), `protocol` or `internal`. The shell pings TLS
  connections every 20 s and closes one that is silent for 45 s.
- **Profiles** ([ADR 0017](../decisions/0017-shell-remote-profiles-and-ssh.md)), kept by the
  shell in `<client data>/profiles.json` (0600). `local` is built in. A profile's name
  (`[a-z0-9-]{1,32}`) is its connection id in addresses. Kinds:
  - `tls`: address, pinned fingerprint, device id; the token is in the client secrets.
  - `ssh`: a destination as `ssh` understands it (a `~/.ssh/config` host, `user@host`)
    and the remote command (default: a POSIX `sh -c` wrapper that locates `kumikit` on
    `PATH` or `$HOME/.local/bin/kumikit` and runs `kumikit bridge --start`, starting the
    remote core detached when none is running). The shell runs the system `ssh`
    (`KUMIKIT_SSH` overrides it) as `ssh -T -o BatchMode=yes -o ServerAliveInterval=15
    -o ServerAliveCountMax=3 -- <destination> <command>`, with no shell between. A
    destination that starts with `-` or holds whitespace or control characters is refused.
    `BatchMode` means ssh never prompts: an unknown host key or a locked key fails with
    ssh's message, shown to the user.
  - `wsl` (Windows only, [ADR 0055](../decisions/0055-windows-wsl-stdio-profiles.md)): a
    WSL distribution name and optional Linux command (default: changes into `$HOME`,
    locates `kumikit` on `PATH` or `$HOME/.local/bin/kumikit`, and runs `kumikit bridge
    --start`). The shell runs `wsl.exe` (`KUMIKIT_WSL` overrides it) as `wsl.exe -d
    <distro> --exec sh -c <command>` with `WSL_UTF8=1` and no console window; a distribution
    name starting with `-` or holding leading/trailing whitespace or control characters is
    refused.

  Commands: `profiles_list` (names, labels, kinds and SSH/WSL `autoSync` only), `profile_probe(address)` (a TLS
  handshake that returns the certificate's fingerprint and sends nothing),
  `profile_pair({ name, label, address, fingerprint, code, deviceName? })` (pinned to
  `fingerprint`; sends `auth.pair`, keeps the token, saves the profile; the device name
  defaults to this computer's host name), `profile_add_ssh({ name, label, destination,
  command?, autoSync? })` (checks it with a `core.hello` over its own connection),
  `profile_update_ssh({ name, autoSync })` (updates an SSH profile's auto-sync preference),
  `profile_remove(name)` (revokes its own device on the core if it can reach it within 2 s,
  then forgets the token and profile), the SSH install commands
  `ssh_probe({ profile? | destination? })` and `ssh_sync({ profile? | destination?, ifIdle? })`,
  and (on Windows only; non-Windows builds return `unsupported`) the WSL commands
  `wsl_distros` (lists distributions via `wsl.exe --list --quiet`),
  `profile_add_wsl({ name, label, distro, command?, autoSync? })`,
  `profile_update_wsl({ name, autoSync })`,
  `wsl_probe({ profile? | distro? })` and `wsl_sync({ profile? | distro?, ifIdle? })`.
  The probe and sync commands resolve a saved profile to its destination or distro and run
  the bundled `kumikit remote probe|install [--wsl] <target> --json`
  ([10](10-distribution.md#remote-installation)), with `KUMIKIT_SSH`/`KUMIKIT_WSL` set to
  the shell's program and `--cache-dir <client data>/remote-cache`; `ifIdle: false` adds
  `--force`. The CLI does the work; after an install, a saved profile on the default
  command is pointed at `$HOME/.local/bin/kumikit bridge --start`.
  After a profile is added the webview never sees its address again.
- **Application updates** ([ADR 0031](../decisions/0031-signed-release-manifest-and-updates.md)):
  `app_update_info` (current stamped version, target triple, install kind, whether in-place
  auto-install is supported, and the build's release channel), `app_update_check({ channel? })`
  (fetches and verifies the signed `release.json` manifest of the `stable` or `nightly` channel,
  [ADR 0044](../decisions/0044-release-channels.md); default: the last channel checked, else the
  build's; never called automatically unless the user opts into automatic updates),
  `app_update_download` (downloads and SHA-256-verifies the platform installer into
  `<client data>/updates/`), and `app_update_apply({ version, ifIdle?, allowDowngrade? })` (blocks local
  reconnects from restarting the core, stops the local core with `core.shutdown { ifIdle }`,
  closes open local bridge connections, waits until the core releases its transport,
  `core.lock` and Windows executable handle, then replaces/launches the updated app on
  AppImage, macOS `.app` or Windows NSIS — launching the installer detached with
  `/S /UPDATE /R` immediately before the shell exits so it restarts the app once installed
  — or stages the verified `.deb`/`.rpm` package for manual install on system-packaged
  Linux installs). With `allowDowngrade`, a nightly installs the older stable release last
  checked, only when that release reads the data the local core reports; the check result's
  `downgrade { allowed, reason? }` says so beforehand
  ([ADR 0046](../decisions/0046-moving-back-from-nightly-to-stable.md)). Overridable via
  `KUMIKIT_UPDATE_URL` and `KUMIKIT_UPDATE_KEY` for tests and mirrors.
- **Client plugin store:** `client_plugins_list`, `client_plugins_install(path,
  replace?)` and `client_plugins_remove(id)`.
  Installs UI plugin and theme packages into `<client data>/ui-plugins/<id>/<version>/`,
  checks the structure of their manifest ([07](07-ui-plugins.md#manifest)) and their
  signature ([04](04-plugin-host.md#signatures)), pins the publisher key, refuses core
  plugin packages, and lists the plugins bundled with the app (read-only) next to the
  installed ones. Packages are checked as the core checks them ([10](10-distribution.md#install)).
  `path` is a `.kkp` file or a folder holding a `plugin.toml`, which is packed first.
  With `replace`, a plugin installed earlier from a file or folder is replaced in place,
  also by the same version; one from a registry, or bundled, is refused. Each listed
  entry says whether it is `local` (installed from a file or folder) and carries its
  package's `sha256`. The store's code is shared with `kumikit plugin add`, which
  installs UI plugins into the same directory ([ADR 0049](../decisions/0049-plugin-authoring-workflow.md)).
- **Client registry** ([ADR 0018](../decisions/0018-package-signing-and-registry.md)): the
  shell fetches UI plugins and themes from the client's registries, only when the user
  asks. `client_registry_search(query, refresh)` searches them (UI plugins and themes),
  `client_plugins_install_registry({ id, version?, sha256?, registry? })` installs one,
  `client_registries_get` and `client_registries_set(urls)` read and replace the ordered
  list (`<client data>/registries.toml`), `client_plugins_updates(refresh)` lists updates
  (with `widens` when the new version needs new network hosts or inline code, which the UI
  confirms first), `client_plugins_update(id, version)` applies one, and `client_lock`
  returns the client lockfile ([10](10-distribution.md#lockfiles)), built from the
  `install.toml` the store keeps beside each installed plugin (version, hash, source and
  the pinned key). Failures are `{ code, message }` with `unavailable`, `untrusted`,
  `invalid`, `not_found`, `conflict` or `internal`.
- **Client secrets:** device tokens for paired cores. On macOS the Keychain and on Windows
  the Credential Manager (service `dev.kumikit.client`, account the profile name); on
  Linux, and wherever `KUMIKIT_CLIENT_SECRETS=file` is set, `<client data>/secrets.json`
  with mode 0600. No command returns a token; the shell attaches it when connecting.
- **File picker:** the native open dialog, used to pick packages and workspace folders.
- **External links:** `open_external(url)` opens a plugin's link in the system browser
  (`ctx.ui.openExternal`, [07](07-ui-plugins.md#ui-sdk)) via `tauri-plugin-opener` without
  exposing its JavaScript API. The shell checks the URL again (`https`, or `http` on
  `localhost`, `127.0.0.1` or `[::1]`, never with credentials, at most 8192 bytes) before
  handing it to the OS handler.
- **Plugin web pages** ([ADR 0042](../decisions/0042-native-browser-webview-and-local-port-proxy.md)):
  `webview_create(plugin, url, bounds, visible, events)` opens a page for a UI plugin
  granted `webview` in a native child webview over `bounds` (the app page's CSS pixels)
  and returns its label; `webview_set_bounds`, `webview_navigate` and `webview_action`
  (`back`, `forward`, `reload`, `show`, `hide`, `close`) act on a label the shell created,
  never on the app's own webview. Only `http`/`https` pages with a host and `about:blank`
  load, never the hosts WebView2 serves the app on (`kumikit-app.localhost`,
  `kumikit-plugin.localhost`, `ipc.localhost`, `tauri.localhost`, `asset.localhost`), also
  when the page navigates by itself (other schemes are stopped and reported as
  `blocked`). Each plugin's pages share a data store apart from the app's and other
  plugins' (`<client data>/webviews/<plugin>`; a store id derived from the plugin id on
  macOS). Downloads are refused; a page's request for a new window is reported to the
  plugin and not opened. Page loads, titles, new-window requests and blocked navigations
  come back on the `events` channel. At most 16 pages are open; a reloaded app page closes
  them. The app's capability names the main *webview*, so a plugin page gets none of the
  app's commands. On Linux the shell places plugin pages in a GTK overlay over the app's
  webview, as Tauri cannot place child webviews there.
- **Page automation** ([ADR 0051](../decisions/0051-client-tools-and-webview-automation.md)):
  for plugins granted `automate` (the UI kernel checks the grant), a fixed set of
  operations on a plugin page: `webview_inspect(label)` → `{ url, title, text, elements }`
  (visible text at most 32 KiB, at most 200 interactive elements, each `{ selector, role,
  name, tag }`), `webview_click(label, selector)`, `webview_type(label, selector, text)`
  (never submits), `webview_pick(label)` with `webview_pick_cancel(label)`, and
  `webview_snapshot(label)` → `{ data, width, height }` (a base64 PNG of the visible page
  at the webview's pixel size). The script is compiled into the shell; a plugin passes only
  data (a selector of at most 1024 bytes, text of at most 64 KiB), embedded as JSON. It
  runs in an isolated script world named `kumikit` on WebKitGTK and WKWebView, and in the
  page's world on WebView2, which has no isolated world for it. What the page answers is
  parsed into fixed shapes and cut to the limits in Rust. No element for a selector is
  `not_found`. A pick highlights the element under the pointer; a click picks it, Escape
  or a new page ends it. While a pick is on, and only then, the shell asks the page every
  100 ms how it goes; the result comes on the webview's `events` channel as `picked {
  element }` (`{ url, title, selector, tag, text, markup, bounds }`, text at most 2 KiB,
  markup without scripts, event handlers or form values at most 4 KiB) or `pick_ended`.
  Snapshots use the platform's own capture (`webkit_web_view_get_snapshot`,
  `takeSnapshotWithConfiguration:`, `CapturePreview`).
- **Port proxies** (ADR 0042): after the UI kernel called `proxy.open` on a connection,
  `proxy_listen(connection, id, port, ticket?)` returns the URL to load here. For the local
  core and for a Windows WSL core (via WSL localhost forwarding) it is
  `http://localhost:<port>/`. For a core over TLS the shell listens on a free
  `127.0.0.1` port and tunnels each TCP connection through its own `/proxy` WebSocket
  ([02](02-protocol.md#remote-transport)), attached with the device token, which stays in
  the shell, and the ticket. For a core over SSH each TCP connection runs `ssh -T -o
  BatchMode=yes -W 127.0.0.1:<port> -- <destination>`. `proxy_close(connection, id)` stops
  it; closing the bridge connection stops its proxies.
- No other native commands. Features belong in the core or in plugins.

The shell holds the client data directory ([01](01-architecture.md#data-directories)) and
puts the webview's storage inside it. For tests and development, environment variables
override the defaults: `KUMIKIT_SOCKET` (the local address), `KUMIKIT_CORE_DATA_DIR`,
`KUMIKIT_CLIENT_DATA_DIR`, `KUMIKIT_CORE_BIN` (the core binary to start, with no
seeding), `KUMIKIT_CORE_INSTALL_DIR` (where the seed core is installed and run from),
`KUMIKIT_LOCAL_IDLE_EXIT_MS` (idle-exit grace in milliseconds for the desktop-started
local core, or `0`/`off` to disable), `KUMIKIT_SSH`
(the `ssh` program), `KUMIKIT_WSL` (the `wsl` program), `KUMIKIT_CLIENT_SECRETS=file`, `KUMIKIT_DEFAULT_REGISTRY` (the
default registry URL, also read by the core), and the app's
resource directories `KUMIKIT_UI_DIR`, `KUMIKIT_BUNDLED_UI_PLUGINS` and
`KUMIKIT_BUNDLED_CORE_PLUGINS`.

Builds with the `test-hooks` cargo feature (never released) add what end-to-end tests
need: the open dialog answers from a queue file (`KUMIKIT_TEST_PICKS`, one path per line),
and the shell prints `ui-connected` once the UI kernel's first connection is up.
When a WebDriver starts the app on Windows (msedgedriver sets `WEBVIEW2_USER_DATA_FOLDER`
or `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`), the shell leaves the webview's folder and
arguments to the driver, so the driver can attach.

### The local core

The desktop app and the core are separate programs with their own versions and updates
([ADR 0053](../decisions/0053-core-and-client-release-independently.md)). The installers
bundle a **seed core** ([10](10-distribution.md#seed-core)) only to install one the first
time; the desktop never runs the bundled copy and never updates the core.

- **Where it lives.** `~/.local/bin/kumikit` with its core plugins in
  `~/.local/share/kumikit/core-plugins/` on Linux and macOS;
  `%LOCALAPPDATA%\Programs\kumikit\kumikit.exe` with `core-plugins\` next to it on
  Windows. `KUMIKIT_CORE_INSTALL_DIR` puts the binary elsewhere (its plugins go to
  `<dir>/../share/kumikit/core-plugins/` when the directory is named `bin`, else to
  `core-plugins/` inside it). These are
  the places `kumikit remote install` and the CLI archives use, so the core the desktop
  runs is the one on the user's `PATH`, and it finds its own plugins: the shell passes no
  `--bundled-plugins`.
- **Seeding.** Before it connects to the local core (and before the **Cores** view runs
  `kumikit remote`), the shell runs `<installed> --version`. When nothing is installed, or
  the installed core is older than the seed, it copies the seed's plugins, then the seed
  binary, each through a temporary file and a rename (on Windows a running `kumikit.exe`
  is first renamed aside). A newer installed core, or one whose version cannot be read, is
  left alone. So the seed is a floor: a desktop update that brings a newer protocol also
  brings a core that speaks it, which the **Restart the core** action of a `mismatch`
  connection then starts. A seed that cannot be installed closes the connection with the
  reason.
- **Updates.** The installed core updates itself (`core.update.*`,
  [10](10-distribution.md#application-updates)), offered in the **Cores** view; the
  desktop's own updater replaces only the app and leaves the core running.
- **Developer override.** `KUMIKIT_CORE_BIN` names a core binary to run as it is: nothing
  is seeded, and `KUMIKIT_BUNDLED_CORE_PLUGINS`, when set, is passed as
  `--bundled-plugins`. Without it, a build that bundles no seed (`cargo run`) runs the
  installed core, and reports a missing core when there is none.

## UI kernel (Svelte, `web/kernel`)

Svelte 5 with runes, TypeScript strict, Vite
([ADR 0004](../decisions/0004-svelte-ui-kernel.md)). Responsibilities:

| Part | Does |
|---|---|
| Connection manager | One connection per profile (local, paired remotes, SSH), each connecting on its own; reconnect with backoff (0.5 s doubling to 30 s) and a "Reconnect now" action; per-connection status (`connecting`, `ready`, `reconnecting`, `mismatch`, and `unauthorized` and `certificate_changed`, which stop retrying); after a reconnect it repeats `core.hello` and resubscribes every topic with its last `seq` |
| Layout and splits | Resizable, collapsible left sidebar and right inspector dock, thin top toolbar (sidebar toggles, open folder, new thread, split controls) and bottom status bar (plugins, settings, cores, command palette on the left; plugin status items, update notices, pane count, and non-ready core connection warnings on the right—no `"Connected"` label when connected, since the sidebar core icon shows connected state), and a recursive horizontal/vertical split tree of panes holding workspace tabs and [view tabs](#view-tabs) (tab bars replace horizontal scrolling with a right-side overflow dropdown that promotes the picked tab into the visible strip; tabs can be dragged with the mouse to reorder, move between panes, hover another tab to open it, or drop onto directional pane zones to split—attaching compatible view tabs as nested splits inside a project/thread tab while enforcing workspace scoping for workspace-bound views, and dragging placeable views to/from the right sidebar; right-clicking a pane offers Split horizontally and Split vertically; right-clicking a tab offers Close tab, Close other tabs, and Move to a new split on the right or below; a middle click closes a tab); splitting opens a fresh draft thread in the same workspace (from a view tab, its workspace's draft, or an empty pane when it has none), where a unified model picker button (opening the UI kernel's searchable picker with Recent picks, providers with manifest icons or letter badges, their models, and per-model setting rows such as Effort and Speed, shared with `ui-chat` via `ctx.ui.pickModel`) and permission-mode controls (initialized from Settings → General's default permission mode, defaulting to `standard`, with a padlock menu to pick `standard`, `accept_edits`, `plan`, or `full_access`) live on the left under the composer and an active Git branch/worktree picker (distinct worktree icon when opened in a linked worktree vs branch icon in the root project folder; Switch to default branch, Other branch…, New thread in a worktree… with an editable slugged branch name suggested from the thread title or draft keeping the thread under the parent workspace, Merge into `<default>`… with a confirmation dialog showing branch/ahead count and offering Remove worktree on success or listing conflicting files on conflict, Remove worktree… blocking on uncommitted changes and warning on unmerged/unpushed commits with safe branch deletion, Worktree missing recovery offering Recreate worktree or Detach thread, Copy project path) lives on the right under both the draft and active chat composers (with a paperclip file picker defaulting to the project or worktree folder on desktop, drag-and-drop, and clipboard image/file paste; where the paste event carries no image, as in WebKitGTK, the composer reads it through the async Clipboard API during the paste) |
| Thread queue | `ui-chat` shows the thread's queue above the composer: each queued message with Send now, Edit (Enter saves, Escape cancels) and Remove, reordering by drag or Alt+Up/Down, and, while the queue is held, why and a Resume button. The list follows the log (`ThreadView.queue`, UI SDK 0.1.3); every change goes through the `thread.queue.*` commands to the core. |
| Scheduled messages | The composer's clock button opens a popover (the UI kernel's, through `ctx.ui.popover`) anchored above it to defer a message (`thread.defer`): the current draft (or "Continue where you left off." when empty), quick time presets (in 15 min, in 1 h, tonight 21:00, tomorrow 09:00), a local date and time, **Repeat** (once, every hour, every day, weekdays, every week), and **More options…** for command triggers (`after_command`, `poll_command`). Escape (returning focus to the clock button) or clicking outside closes it. Repeating entries show their rule (for example "every weekday at 09:00") in the queue panel. |
| Turn cards | While a turn runs, `ui-chat` shows its items as they stream, folding five or more consecutive tool calls into a group. The turn's reasoning is not listed among its items: it is one **Thinking...** box placed beneath the tool calls, collapsed by default, which expands to a limited-height scrolling text (the newest text stays in view while it streams). A finished turn becomes a summary card: one collapsed header ("Used 3 tools", "2 steps" without tools, plus any failures) that expands to every tool call and intermediate message, then the collapsed **Thinking...** box as its own block below it (alone when the turn only reasoned); approvals and steers stay visible (approvals with a `form` render it (single-/multi-select with optional "Other" input, text, boolean) instead of raw JSON, and show the submitted values once resolved; the pending-approvals bar skips them in Approve all and jumps to the form); the final reply alone shows below, without thinking, clamped with **Read more** / **Show less** when long. A footer button ("2 changed files +89 −48" with a five-cell change bar) opens a modal dialog listing only that turn's `file.changed` items, with each file's diff in a Unified or Split view and an optional Wrap toggle; Escape, the close button or a click on the backdrop closes it. |
| Composer send and stop | While a turn is active (`running` or `awaiting_approval`), a **Stop** button (`thread.cancel`) takes the place of **Send**; Send comes back when the turn ends. Enter still queues the draft while a turn runs, and Escape twice also stops it. |
| Thread store | Owns every wire subscription (one per topic per connection), folds thread events into view state, and shares it with plugins (`ctx.threads`) |
| Slot registry | Places where UI plugins contribute ([07](07-ui-plugins.md)), including `sidebar.section` in the left sidebar and `inspector.tab` in the right inspector dock |
| Command registry | Commands from the UI kernel, UI plugins and core plugins; one palette |
| Declarative renderer | Renders core plugins' declarative UI: settings forms, status items, views |
| Theme engine | Applies the active theme's tokens as CSS custom properties ([08](08-themes.md)) |
| Plugin manager | Overlay sheet covering most of the window (closes via its close button, Escape, or clicking outside) to discover, install, update and configure plugins on the client and on each core; agents are managed in Settings → Agents instead ([below](#agents)) |
| Sidebar | One group per connection (label and status), with its workspaces and their threads (tree or active-threads view, each thread showing its agent provider icon and indicating live status via its title text color, worktree threads marked under their parent workspace, and spawned/side threads nested in a collapsible tree under their parent thread), quick per-workspace thread creation, thread menu by right-click or the row's `⋯` button (Rename, Archive, Delete), a collapsible filterable **Archived** section at the bottom (collapsed by default, preserving parent/sub-thread grouping in a collapsible tree, right-click or `⋯` Unarchive or Delete; when it scrolls, its scrollbar never covers the row buttons), kept current by the `workspace:<id>` topic, plus docked `sidebar.section` plugin panels |
| Inspector dock | Resizable right-hand sidebar hosting `inspector.tab` plugin contributions for the active tab's core and workspace, with closable open tabs and a `+` icon menu that opens a plugin as a new tab or focuses its existing tab |
| Cores view | Overlay sheet covering most of the window (closes via its close button, Escape, or clicking outside) that lists connections, adds a core by address and pairing code (showing the fingerprint before the code is sent), by SSH destination, or (on Windows only) directly in a WSL distribution, and removes one |
| Notifications | Stacked toast notifications (at most five at once) with a close button and automatic dismissal after 5 seconds |

The plugin manager is part of the UI kernel, not a plugin, so the user can always remove
a plugin that broke the UI. **Safe mode** (`kumikit-desktop --safe`) loads no UI plugins; themes
still load.

- **Browse:** a search over the registries, core plugins from the chosen core's
  `registry.search` (agents left out) and UI plugins from the shell's. A result shows its name,
  publisher, key id, registry, repository, description and permissions; installing it asks
  where (a core, or this app for UI plugins and themes).
- **Core plugins:** installed on a chosen core (the active tab's by default): from a
  registry with `plugin.install { registry }`, which the core fetches itself; on the local
  core, from a `.kkp` or a folder with a `plugin.toml`, picked with the file picker and
  passed to `plugin.install { path }`; on a core on another machine (and in the browser
  client), from a `.kkp` chosen with a standard file input, which the webview reads and
  sends as `plugin.install { package }`. The requested permissions are shown in plain
  words (the same wording as `kumikit plugin add`), with who signed the package (or the
  warning that it is unsigned), and granted as a whole.
- **Client plugins:** installed through the shell's client plugin store, from a registry
  or a file. A third-party UI plugin with inline code asks for trust first: it runs with
  full access to the app and to every connected core. Sandboxed panels and themes need no
  trust; panels show the methods and network hosts they may use. A disabled UI plugin's
  contributions disappear at once; its module stays loaded until the app restarts.
- **Reload:** a local UI plugin (installed from a file or folder, for example with
  `kumikit plugin add <folder> --replace`) has a **Reload** button, and the palette has
  **Reload local UI plugins**, which also picks up local plugins installed since the app
  started. Reloading disposes the plugin's contributions and registers them again with
  its files fetched afresh (`?h=<sha256>` in the URL): open sandboxed panels remount, and
  an inline module is imported again. Inline code that now asks for more (new network
  hosts, web pages, core ports, or inline code where there was a panel) loses its trust
  and waits to be trusted again. The old module stays in memory until the app restarts.
- **Updates:** "Check for updates" (per core, and for this app) lists what the registries
  offer, apart from agents' updates, which it points to on the Agents page; nothing is
  applied until the user chooses an update. An update that widens
  permissions shows the new ones and is applied only after they are granted.
- **Lockfiles:** "Export lock file" shows the core's or the app's lockfile with Copy;
  "Import lock file" reads one through a file input, shows what would be installed and
  every permission, and asks once ([10](10-distribution.md#lockfiles)).
- **Registries** (in the plugin manager, with the lockfiles): the ordered list for the
  chosen core and for this app; add by URL, remove.
- **Starter pack:** on first run, the empty home view shows a welcome card (not a dialog:
  nothing is blocked) with "Browse the starter pack" and "Not now"; the palette offers it
  later ([10](10-distribution.md#starter-pack)). It lists agents too, since setting one up
  is the point of first run. Showing the card reads only the registry
  list, to name the hosts browsing would contact.
- **Bundled plugins.** The app's resources hold the bundled UI plugins and a data file,
  `bundled.json`, which lists them and names the fallback theme. The UI kernel names no
  plugin in code. If the fallback theme is missing, the base styles fall back to system
  colors.

### Placements

A UI plugin's contribution that lists several placements can be moved by the user between
the left sidebar, the right sidebar and a main tab ([07](07-ui-plugins.md#slots)). The
choice is a client setting (`placements`, keyed `<plugin>/<id>`); moving back to the
default removes it.

### View tabs

A plugin's `view` contribution opens as a tab, like a workspace ([ADR 0039](../decisions/0039-plugin-placements-and-view-tabs.md)).
A pane holds workspace tabs (one per workspace, showing its thread or draft) and view tabs
side by side. A view can be open several times, in one pane or in several; each instance
has a key (`view-1`, `view-2`, …), the core and workspace it was opened for, and its own
`args`.

- **Restore.** Open view tabs are saved with the layout (key, plugin, view, core,
  workspace, `args` and the last title) and restored at start. Until the plugin registers
  the view, the tab shows "Loading…"; if it is still missing once the UI plugins have
  loaded (disabled, uninstalled, or its `requires.core` not met on that core), it says so
  with **Close the tab**, and is kept until the user closes it.
- **Mounting.** A view tab mounts the first time it is shown, not at restore, and stays
  mounted while another tab of its pane is in front. Closing the tab, moving it to another
  pane, or a layout change that rebuilds its pane mounts it again, so a view keeps what
  must survive in its `args` or on the core.
- **Handle.** A mounted view gets a handle to set its tab's title (saved), a status light
  (`idle`, `running`, `attention`, drawn like thread status lights), a dirty flag, its
  saved `args`, and keyboard capture (`setCaptureKeys`); and to close its tab. None of
  these remounts it. Closing a dirty view asks first; **Close other tabs** leaves dirty
  views open.
- **Keyboard capture.** A view tab (such as a terminal) can call `view.setCaptureKeys(true)`
  so that while focus is inside the view, global Kumikit shortcuts (command palette,
  sidebars, tab switching) are bypassed and keys go straight to the view. Pressing
  **`Ctrl+Shift+Escape`** (outside IME composition, including inside a sandboxed panel
  iframe) always releases capture and opens the command palette.
- **Scope, singletons, and preview tabs.** A view acts for the core and workspace it was opened for (and, when opened
  from a thread tab, carries that `thread` id in its `ViewProps` and panel bridge so
  workspace-scoped plugin calls act in that thread's worktree), not the active tab.
  The top bar shows the workspace's name and the view's title. A view tab without a
  workspace does not enable workspace commands (`workspace.open` in `when` clauses);
  `tab.open` is true for any tab. Views may declare `singleton: true` (at most one tab per
  core and workspace) and `scope: 'workspace' | 'global'` (default `'workspace'` when
  `requires.core` is non-empty, restricting drag-to-split attachment onto matching project
  tabs). Opening a view with `preview: true` reuses an existing non-dirty preview tab of
  the same view in that workspace in place (pushing updated `args` to mounted panels over
  the bridge without reloading the iframe); opening without `preview`, double-clicking the
  italic preview tab, attaching it as a split, or marking it dirty pins it. Sandboxed panel
  hosts paint the theme's `--kk-surface-panel` background with a subtle delayed loader and
  reveal the iframe once the panel applies theme tokens, preventing white load flashes.

### Agents

An **agent** is a core plugin whose manifest declares a provider
(`InstalledPlugin.providers`, enabled or not), or a registry result of kind `provider`. A
plugin that only serves a provider backend (such as the bundled ACP backend) is not an
agent. Agents are managed in **Settings → Agents**, the first page of the Settings group of
the active tab's core; the plugin manager's core list, registry search and update list
leave them out and link to it. Like the plugin manager, the page is part of the UI kernel
and works in safe mode. It needs the `plugins` capability. For a chosen core (the active
tab's by default, with a core selector when several are connected), it shows:

- **Inter-thread communication:** when the core has a bundled inter-thread tool plugin
  (detected by its requested thread-coordination `client` operations, without naming any
  plugin), a single global checkbox enables or disables it across all repositories on the
  chosen core (enabled by default; all or nothing, with no per-repository selection,
  [ADR 0038](../decisions/0038-spawned-threads-ux-and-defaults.md)).
- **Installed:** a card per agent with its provider icons and names, version, state,
  failures, an update when the last check found one, the permissions (collapsed), and
  **Enable…** (the same grant dialog as the plugin manager), **Disable**, **Update** and
  **Remove…** (not for bundled agents). An enabled agent with settings shows its settings
  form in the card, in a collapsed **Settings** section; they are core plugin settings
  (`settings.get` / `settings.set`), stored on the core, and the agent gets no separate
  page in the Settings group. An agent that may start programs shows them in a
  **Programs** section (`plugin.programs`): where the core finds each one, or that it does
  not, with a path field to set one (`plugin.programs.set`) and **Use PATH** to clear it,
  and the `PATH` searched. When a program is not found, the card says so and the section
  opens. **Check for updates**, **Install from file…** and, on the
  local core, **Install from folder…** sit above the list.
- **Available:** the agents the core's registries offer that are not installed, with
  name, publisher, key, description, permissions and **Install…**, which installs from the
  registry and opens the grant dialog. The registries are asked only when the user
  browses or searches.

The palette's "Agents" command opens the page, and so does the new-thread composer when
the core has no agent.

### About

**Settings → About** (the last page of the Client group, also opened by the page id
`updates`, where the status bar's update notice points) shows:

- the app's version and how it was installed, the signed update check and install, the
  update channel (stable or nightly, [ADR 0044](../decisions/0044-release-channels.md)), and
  the automatic update and SSH sync options ([ADR 0031](../decisions/0031-signed-release-manifest-and-updates.md));
  a nightly following stable can **Install stable now** when stable is older and reads the
  data, after a confirmation, or sees why not
  ([ADR 0046](../decisions/0046-moving-back-from-nightly-to-stable.md));
- **Resource usage** for each connected core, from `core.stats`: the core's memory, its
  active agents (turns running or awaiting approval), the programs it runs, its database
  size and uptime. It is read when the page is shown and on **Refresh**; nothing polls. A
  core that cannot answer shows why.

### Client settings

The theme and appearance, default permission mode for new threads (default `standard`),
recent model picks per connection (`recentModels`), open tabs (workspace and view tabs) and split layout, where contributions were moved (`placements`), sidebar widths and open/collapsed state, which UI plugins are
enabled and trusted, each plugin's `ctx.storage`, opt-in automatic updates (`autoUpdate`,
default `false`), opt-in SSH remote core auto-sync (`autoSyncSsh`, default `false`), and
borderless window button visibility (`windowButtons`: `auto` | `show` | `hide`, default
`auto`) live in the webview's storage, inside the client data directory. Nothing secret is
stored there. Core-level settings such as the Kumikit home folder (`~/.kumikit` by default
on Linux/macOS, `%USERPROFILE%\.kumikit` on Windows), **Allow terminals over remote
access** and **Allow port forwarding over remote access** (both default off), and **Find
programs through the login shell** (default on; shown for cores that report
`loginShellPath`) live on each core and are edited under
Settings → General. Managed Git worktrees under `<homeDir>/worktrees/` can be inspected
(with disk usage and linked thread counts) and deleted under Settings → Worktrees.

### State per connection

Each connection has its own store: handshake result, workspaces, threads, subscriptions
and last-seen `seq` per thread. A failure on one connection affects only its tabs and its
sidebar group, which show its state (reconnecting, needs pairing, certificate changed);
other tabs keep working. A protocol mismatch is shown per connection too; "Restart the
core" is offered only for the local core.

### Addressing

Everything the UI shows is addressed as `<connection>/<workspace>/<thread>`. The sidebar
can therefore list threads from every connection, grouped by core, and a link copied in
one tab opens in the right place.

## Multiple cores

- The user adds a core with its address and a pairing code (or an SSH destination). The
  profile stores the address, certificate fingerprint and a display name; the token goes to
  the shell's client secrets.
- UI plugins that need a core-side plugin declare it (`requires.core`,
  [07](07-ui-plugins.md#manifest)); their contributions show only in tabs whose core has it.
- Installing a core plugin is always done on a chosen core: the plugin manager asks which
  one.
- A tab or link naming a removed profile shows that the core was removed and opens
  nothing.
- **Core updates.** In the Cores view, each connected core whose `core.hello` lists
  `updates` has **Check for core update** (`core.update.check`). When a newer release is
  available and the check says `canApply`, **Update core to <version>** installs it
  (`core.update.apply`, [02](02-protocol.md#core-updates)); the row shows the
  `core.update.progress` phases, then the new version once the connection is back.
  Otherwise it shows the core's `reason` (for the desktop's own core: it is updated with
  the app). A busy core keeps the update available and says why.

## Browser client

The same `web/kernel` bundle, built with `--mode browser`, runs in a plain browser when a
core serves it: `kumikit serve --listen <addr> --web <dir>`, where `<dir>` is the browser
bundle (`target/bundle/ui-browser` from `scripts/bundle.mjs`: the kernel, `bundled.json`
and the bundled UI plugins). The core serves it on its remote port with the same CSP as
the shell (plus `frame-ancestors 'none'`), and UI plugins from `/ui-plugins/<id>/`.

- **Pairing.** When `/auth/status` says the browser is not paired, or the WebSocket upgrade
  gets 401, the page shows a pairing screen (code and device name, default "Browser"). It
  posts to `/auth/pair`; the core sets the token as an HttpOnly cookie that page scripts
  cannot read ([02](02-protocol.md#remote-transport)). "Sign out" posts to `/auth/logout`,
  which revokes the device.
- **One connection**, to the serving core (connection id `core`). There are no profiles to
  add or remove.
- **Plugins.** UI plugins are the ones served with the bundle, read-only; installing UI
  plugins needs the desktop app. Core plugins install by upload (`plugin.install
  { package }`). Workspace folders are browsed on the core's machine with `core.fs.list`
  (or typed as paths, including `~`).
- **Certificates.** With the core's self-signed certificate the browser warns once; the
  fingerprint in the browser's certificate viewer should match `kumikit pair`'s.
- **Dev mode** (development only, never in a build): `npm run dev:browser -- --core
  https://<host:port> --fingerprint <SHA256:…>` runs Vite's dev server with hot reload on
  `localhost` and proxies `/rpc`, `/auth`, `/ui-plugins` and `/bundled.json` to that
  core. It checks the core's certificate against the fingerprint, then trusts only that
  certificate for every proxied connection, and rewrites `Origin` to the core's own.

The UI kernel reaches the shell or the browser through a platform adapter (connect,
profiles, the file pickers, plugin URLs). Tests use a test-only adapter that speaks the
bridge's line protocol over a WebSocket to a relay in front of real cores; it is never part
of the desktop or browser bundle.

## Alternative clients

The desktop app and the browser client are not the only possible clients: anything that
speaks the protocol is one ([ADR 0053](../decisions/0053-core-and-client-release-independently.md)).
There are two levels, depending on how much of this client to reuse.

**(a) A new shell around the UI kernel.** The UI kernel never calls Tauri or the browser
directly: everything outside the page goes through the `Platform` interface in
`web/kernel/src/platform/index.ts` (connections, profiles, file pickers, plugin URLs, and
optional parts such as `window`, `updates`, `registry` and `webviews`). The existing
adapters are the examples:

| Adapter | Shell | How it connects |
|---|---|---|
| `tauri.ts` | the desktop app | shell commands that bridge raw lines to local, paired and SSH cores |
| `browser.ts` | a browser served by a core | a WebSocket to the serving core, paired with a cookie |
| `relay.ts` | tests only | the bridge's line protocol over a WebSocket to a test relay |

A new shell, such as a mobile app's webview or another desktop toolkit, adds an adapter
that implements `Platform`, a value for `kind`, and a Vite mode that selects it
(`__KK_PLATFORM__`). It then gets every view, UI plugin and theme as they are, and serves
the kernel and UI plugins with the CSP and scheme rules of the [shell](#shell-rust-kumikit-shell).
Optional parts it does not provide are hidden. `connect` must deliver whole lines of
JSON-RPC to and from a core: through `kumikit bridge` where it can run programs, or a
paired TLS WebSocket ([02](02-protocol.md#remote-transport)) where it cannot.

**(b) A native client.** A client with its own UI (SwiftUI, Jetpack Compose, a terminal)
speaks the protocol itself and reuses no web code:

- Types come from the JSON Schema ([02](02-protocol.md#schema)); the connection is
  `kumikit bridge` on stdio, the local socket or pipe, or a paired TLS WebSocket.
- It shows threads, approvals and events from the protocol, and core plugins' UI from
  their declarative contributions: settings from `settings.schema`, commands from
  `command.list`, and views (`list`, `tree`, `table`, `markdown`, `key-value`, `form`,
  `progress`) from `command.run` results ([07](07-ui-plugins.md#level-1-declarative-contributions)).
- UI plugins (levels 2 and 3, [07](07-ui-plugins.md)) are web code and need a webview, so
  a native client runs them only if it embeds one; otherwise it lists them as
  unsupported. Themes are JSON token files ([08](08-themes.md)) a native client can map
  to its own styles.

Both levels test against a real core with the **conformance kit**, attached to every
release ([10](10-distribution.md#release-assets)): a test build of `kumikit`, an agent that
replays recorded transcripts, the schema, the recorded protocol fixtures and a small
example client. Its guide is [docs/conformance-kit.md](../conformance-kit.md). Until
protocol 1.0 a client must speak the same `0.MINOR` as the core it connects to.

## UI rules

- Input is never gated on motion, plugins or the network. Every animated surface has an
  instant path; `prefers-reduced-motion` removes motion.
- No literal colors, radii or font sizes in UI-kernel components: only theme tokens.
- Keyboard first: every action reachable from the command palette; focus is always visible.
- Accessibility: semantic HTML first, ARIA where needed, contrast checked by theme
  validation, forced-colors respected.
- Enter and Escape handlers in text inputs ignore IME composition.
- **Top bar:** thin utility chrome with the left-sidebar toggle on the left, active
  workspace/view breadcrumb in the center, and split controls plus right-inspector toggle
  on the right. **Tasks** live under opened project folders and **Chats** live in a
  dedicated **Chats** group without requiring a project folder or Git branch picker; both
  **New chat** (starting a folderless chat via `workspace.chat`) and **Open folder…** live
  in each core's header in the sidebar. On the local desktop core, **Open folder…** uses
  the native folder picker; on remote cores (TLS or SSH) and in the browser client, it
  opens an in-app folder browser (`core.fs.list`) with clickable breadcrumbs, Home/Up
  navigation, folder filtering, a hidden-folder toggle, Git repository badges, and a
  direct path input with **Go** (falling back to the typed path alone on older cores).
- Right-clicking a project or thread in the left sidebar opens a context menu (**Delete**
  for projects; **Rename**, **Archive** / **Unarchive** and **Delete** for threads). Each
  thread row also has a `⋯` icon button on its right, shown on hover, focus or while the
  thread is open, that opens the same menu under the button. **Rename** opens a dialog
  with the current title; Enter saves, Escape cancels, and empty titles are refused. A
  renamed thread keeps the new title. Rename is unavailable while a turn runs, as the
  core refuses it then, and archived threads cannot be renamed. Destructive deletions
  always ask for confirmation in an in-app dialog first. Outside editable text
  inputs and custom context menus, the default webview context menu is suppressed.
- Links in agent output and plugin markdown are not opened by the app; it offers to copy
  them. Raw HTML in markdown is shown as text.
