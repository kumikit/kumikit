# 01 — Architecture

## Processes

```
┌──────────────── Client: Kumikit desktop (Tauri shell + Svelte UI kernel) ──────┐
│  Tabs: [local · ~/proj-a] [devbox · ~/svc] [vm-3 · ~/x]                        │
│  UI kernel: connections, tabs, slots, commands, theme engine, plugin manager   │
│  UI plugins (installed per client): panels, widgets, renderers, themes         │
└───────┬────────────────────────────┬────────────────────────────┬──────────────┘
        │ Unix socket / named pipe   │ WebSocket over TLS         │ stdio over SSH
┌───────▼─────────┐         ┌────────▼────────┐          ┌────────▼────────┐
│ kumikit serve   │         │ kumikit serve   │          │ kumikit serve   │
│ (this machine)  │         │ (devbox)        │          │ (vm-3)          │
│ kernel          │         │                 │          │                 │
│ core plugins    │         │                 │          │                 │
│  └ spawned CLIs │         │                 │          │                 │
└─────────────────┘         └─────────────────┘          └─────────────────┘
```

- **`kumikit` (core binary).** Headless. `kumikit serve` runs the core; other subcommands
  (`kumikit plugin`, `kumikit theme`, `kumikit pair`, `kumikit devices`, `kumikit bridge`,
  `kumikit mcp`, `kumikit update`) are thin clients of a running core, or operate on its
  data directory when none runs. The same binary is used on a laptop and on a server.
- **Kumikit desktop (client).** A Tauri 2 app using the system webview (WKWebView,
  WebView2, WebKitGTK). It finds a local core on its socket or starts one, and connects to
  remote cores the user has paired with. It never opens project files or runs agents
  itself.
- **Browser client.** A core can optionally serve the same UI bundle over HTTPS, so a
  plain browser is a client. Off by default.

The desktop shell and the core are separate processes even on one machine. Closing the
window does not stop running agents; the core keeps working and the next client to
connect catches up from the event log.

## Repository layout

```
crates/
  kumikit-protocol/      # protocol types, method table, local address; generates TypeScript
  kumikit-package/       # .kkp packing and defensive unpacking, shared by core and shell
  kumikit-assets/        # UI files: path checks, MIME types, CSPs, UI manifest structure; shell, core, registry checker
  kumikit-authoring/     # plugin guides, templates, schemas, slots, tokens and WIT, embedded at build time
  kumikit-registry/      # registry index, signed release manifests, fetching, resolution, install-time checks, the client plugin store
  kumikit-registry-tool/ # `kumikit-registry check | build-index | release-manifest`, run by CI
  kumikit-theme/         # theme checks (token types, contrast) for `kumikit theme check`
  kumikit-manifest/      # plugin.toml: parsing and checks, contracts, grants, cron, limits; no runtime
  kumikit-kernel/        # domain model, event log, storage, secrets, processes, permissions
  kumikit-plugin-host/   # wasmtime component host, WIT bindings, sidecar host (later)
  kumikit-core/          # the `kumikit` binary: transports, auth, CLI
  kumikit-shell/         # Tauri desktop shell: window, bridge, updater, SSH install, client plugin store;
                         #   the client Cargo workspace (own Cargo.lock)
wit/                     # WIT packages of plugin API 0.6: kumikit:host, kumikit:plugin
web/
  kernel/                # Svelte 5 UI kernel
  sdk/                   # @kumikit/ui-sdk: types and helpers for UI plugin authors
  e2e/                   # Playwright tests of the browser build against a real core
  e2e-desktop/           # WebDriver tests of the desktop app
  protocol/              # @kumikit/protocol: generated from kumikit-protocol, never edited
sdk/
  rust/                  # kumikit-plugin crate: guest bindings for the base world, helpers
  rust-provider/         # kumikit-provider crate: the provider world, on top of kumikit-plugin
  schema/                # JSON Schema of plugin.toml
docs/plugin-authoring/   # the guides `kumikit plugin docs` prints
plugins/                 # preinstalled first-party plugins, built with the public SDKs only
  provider-acp/
  plugin-dev/
  threads/
  ui-chat/
  ui-settings/
  ui-usage/
themes/                  # bundled theme resource files (*.json)
templates/               # plugin author templates for `kumikit plugin init`: ACP provider, core (Rust), UI (Svelte), both
test-plugins/            # plugins and helper programs used only by tests
docs/
  spec/                  # this specification
  decisions/             # architecture decision records
Cargo.toml, Cargo.lock   # the core Cargo workspace
.cargo/config.toml       # one target/ directory for both Cargo workspaces
```

### Cargo workspaces

The core and the client build as two Cargo workspaces, so a change on one side does not
compile the other ([ADR 0053](../decisions/0053-core-and-client-release-independently.md)):

- **Core** (`Cargo.toml` at the root, `Cargo.lock`): every crate under `crates/` except
  `kumikit-shell`, the Rust SDKs (`sdk/rust*`), the Rust plugins under `plugins/` and the
  test plugins and helper programs under `test-plugins/`.
- **Client** (`crates/kumikit-shell/Cargo.toml`, `crates/kumikit-shell/Cargo.lock`):
  `kumikit-shell` and the two test programs built on it, `test-plugins/web-relay` and
  `test-plugins/client-store` (members through `package.workspace`). It uses the crates
  it shares with the core (`kumikit-protocol`, `kumikit-assets`, `kumikit-package`,
  `kumikit-registry`, and `kumikit-test-plugins` for tests) as path dependencies, built
  with the client's lockfile.

Both build into the root `target/` (`.cargo/config.toml`), so outputs have one path
whichever workspace built them, for example `target/debug/kumikit` and
`target/debug/kumikit-desktop`. Each workspace carries its own copy of the shared package
fields, lints and release profile; they are kept the same. CI runs the core jobs when core
sources change and the client jobs when the shell, `web/` or a shared crate changes. Client
jobs on a pull request use the latest nightly's core binary when the core sources are those
of that nightly (`scripts/nightly-core.sh`), and build it otherwise. So do the browser and
desktop end-to-end jobs: besides the core they build only the shell, the relay, the test
plugins and the registry fixture, none of which compile the kernel or wasmtime.

## Dependency rules

```
kumikit-protocol  ←  kumikit-manifest  ←  kumikit-kernel  ←  kumikit-plugin-host  ←  kumikit-core
kumikit-protocol  ←  kumikit-shell
kumikit-package   ←  kumikit-plugin-host, kumikit-registry, kumikit-core, kumikit-shell
kumikit-registry  ←  kumikit-core, kumikit-shell, kumikit-registry-tool
kumikit-manifest  ←  kumikit-registry-tool (to validate core manifests as install does)
kumikit-kernel    ←  kumikit-registry-tool's binary only (feature `cli`: the data schema)
kumikit-registry-tool ← kumikit-core (`kumikit plugin registry-entry`)
kumikit-authoring ←  kumikit-core, plugins/plugin-dev
kumikit-theme     ←  kumikit-core
kumikit-assets    ←  kumikit-core, kumikit-shell, kumikit-registry, kumikit-registry-tool
@kumikit/protocol ←  web/kernel, web/sdk
@kumikit/ui-sdk   ←  web/kernel, plugins/ui-*
wit/              ←  kumikit-plugin-host, sdk/rust*, plugins/*, test-plugins/*
```

- `kumikit-protocol` depends on nothing in the workspace. It has no I/O.
- `kumikit-package` and `kumikit-assets` depend on nothing in the workspace and know no
  kernel types.
- `kumikit-registry` depends only on `kumikit-package`, `kumikit-protocol` and
  `kumikit-assets`; `kumikit-theme` on nothing in the workspace. Neither knows kernel
  types. The client plugin store lives in `kumikit-registry` so that the shell and
  `kumikit plugin add` share it ([ADR 0049](../decisions/0049-plugin-authoring-workflow.md)).
- `kumikit-manifest` depends only on `kumikit-protocol`, and on no plugin runtime
  (wasmtime): reading and checking a package's manifest needs neither the kernel nor the
  plugin host. The kernel re-exports its `grants` and `cron` modules, the plugin host its
  `manifest` and `contracts` modules and its limits. So `kumikit-registry-tool`'s library,
  and the registry test fixture built on it, compile without the kernel or wasmtime; only
  the `kumikit-registry` binary (feature `cli`, on by default) uses the kernel.
- `kumikit-authoring` depends on nothing in the workspace and does no I/O: its build
  script embeds `docs/plugin-authoring/`, `templates/`, `sdk/schema/`, the newest
  `web/sdk/api/` snapshot, the UI SDK's TypeScript API and the WIT packages the SDK crates
  carry, so `kumikit.plugin-dev` serves the same guides
  ([ADR 0049](../decisions/0049-plugin-authoring-workflow.md)).
- `templates/` are built like third-party projects: outside the cargo and npm workspaces,
  against the public SDKs only.
- `kumikit-shell` and `web/` never depend on `kumikit-kernel`: the client knows the core
  only through the protocol.
- `plugins/*` and `test-plugins/*` depend only on `wit/`, `sdk/`, `web/sdk` and
  `@kumikit/protocol` (test helpers may also use test-only crates). One exception:
  `plugins/plugin-dev` also depends on `kumikit-authoring`, which is data only (embedded
  text, no host access), so the guides it serves are the ones `kumikit plugin docs`
  prints ([ADR 0049](../decisions/0049-plugin-authoring-workflow.md)). `kumikit-authoring`
  must therefore keep building for `wasm32-wasip2`.
- No crate or package outside `plugins/` and `test-plugins/` names a plugin;
  `scripts/check-plugin-names.sh` checks `crates/`, `web/kernel/src` and `web/sdk/src`.

## Technology

| Part | Choice | Why (ADR) |
|---|---|---|
| Core, shell | Rust stable, edition 2024, tokio | Footprint, one language for native code |
| Plugin runtime | wasmtime, WASM component model, WIT, WASI 0.2; guests built for `wasm32-wasip2` with wit-bindgen | [ADR 0003](../decisions/0003-wasm-first-core-plugins.md), [ADR 0010](../decisions/0010-wasi-p2-and-session-instances.md) |
| Protocol | JSON-RPC 2.0, schema in Rust, TS generated | [ADR 0005](../decisions/0005-json-rpc-protocol.md) |
| Remote transport | rustls (ring, TLS 1.3), hyper, tokio-tungstenite, rcgen; the system `ssh` | [ADR 0016](../decisions/0016-remote-transport-and-pairing.md), [ADR 0017](../decisions/0017-shell-remote-profiles-and-ssh.md) |
| Storage | SQLite (WAL) via rusqlite | Single file, no server, proven |
| Desktop | Tauri 2, system webview | [ADR 0002](../decisions/0002-separate-core-and-client.md) |
| UI kernel | Svelte 5 (runes), TypeScript strict, Vite | [ADR 0004](../decisions/0004-svelte-ui-kernel.md) |
| Plugin packages | tar.zst + manifest + ed25519 signature | [10-distribution.md](10-distribution.md) |
| Signing, registry | ed25519 through `ring`; `index.json` over HTTPS (hyper client, OS trust store via `rustls-native-certs`) | [ADR 0018](../decisions/0018-package-signing-and-registry.md) |
| Sandboxed UI panels | iframe sandbox, a CSP per panel, `MessagePort` bridge | [ADR 0019](../decisions/0019-sandboxed-panels.md) |

## Data directories

| Platform | Core data | Client data | Kumikit home (default) |
|---|---|---|---|
| Linux | `$XDG_DATA_HOME/kumikit/core` | `$XDG_DATA_HOME/kumikit/client` | `~/.kumikit` |
| macOS | `~/Library/Application Support/dev.kumikit/core` | `…/dev.kumikit/client` | `~/.kumikit` |
| Windows | `%APPDATA%\kumikit\core` | `%APPDATA%\kumikit\client` | `%USERPROFILE%\.kumikit` |

`kumikit serve --data-dir <path>` overrides the core data directory (created with mode
0700 on Linux and macOS). `KUMIKIT_HOME` overrides the default Kumikit home directory,
and users can customize it per core in Settings (`core.config.set`). Logs go to stderr;
`KUMIKIT_LOG` sets the level (`info`, `kumikit_core=debug`, …, default `warn`), and
message bodies are never logged at `info` or above.

Core data holds the database, installed core plugins, plugin data and the secret store.
Client data holds connection profiles, layout, installed UI plugins and themes, and the
webview's own storage, where the UI kernel keeps client settings. Kumikit home holds
user-visible directories created by Kumikit on the core's machine, such as Git worktrees
under `<home>/worktrees/<repo>/<branch>`. Neither core data nor client data is shared
between the two.
