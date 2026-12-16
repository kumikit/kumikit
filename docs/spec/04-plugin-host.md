# 04 — Plugin host (core plugins)

Core plugins are **WASM components** run by wasmtime
([ADR 0003](../decisions/0003-wasm-first-core-plugins.md)) on WASI 0.2
([ADR 0010](../decisions/0010-wasi-p2-and-session-instances.md)). Sidecar processes are
not part of 1.0 ([ADR 0021](../decisions/0021-no-sidecars-in-1-0.md)). Native libraries are
never loaded into the core.

The plugin host is the `kumikit-plugin-host` crate. It sits above the kernel: it uses the
kernel's services (records, kv, secrets, process supervisor, provider registry) and the
kernel never calls into it by plugin name.

## Package contents

```
kumikit.provider-claude-0.3.0.kkp      # tar.zst
├── plugin.toml                        # manifest
├── plugin.wasm                        # component (core plugins)
├── settings.schema.json               # optional
├── assets/                            # icons, README, licenses
└── SIGNATURE                          # optional: ed25519 over the other files' hashes
```

A package holds only regular files and directories. The host refuses absolute paths,
`..` components, symlinks, hard links and device files, and caps the unpacked size and
entry count. `kumikit plugin pack <dir> [--key <file>]` builds a `.kkp` from a directory,
signed with `--key` ([10](10-distribution.md#publisher-keys)).

### Signatures

`SIGNATURE` (format v1, [ADR 0018](../decisions/0018-package-signing-and-registry.md)) is a
UTF-8 text file with LF line endings:

```
kumikit-signature 1
key ed25519:<public key, 32 bytes, base64url without padding>
file <sha256, 64 lowercase hex digits> <path>
file …
sig <signature, 64 bytes, base64url without padding>
```

- `file` lines list every regular file in the package except `SIGNATURE`, sorted bytewise
  by path, with `/` separators, one line each.
- The signature is ed25519 over every byte of the file before the `sig` line (from
  `kumikit-signature 1` up to and including the newline that ends the last `file` line).
- **Verification**, after the package is unpacked into staging: the file must parse
  exactly (no other lines, no duplicate or unsafe paths); the unpacked files must equal
  the `file` lines (nothing missing or extra, every hash equal); the signature must verify
  with the key. Any failure refuses the package as untrusted.
- The **key id** shown to people is `ed25519:` and the key in base64url, in groups of four.
- **Pinning.** The core records each installed plugin's key (`publisher_key`) and where it
  came from (`source`: a registry URL, `file` or `bundled`). A later version must be signed
  by the pinned key; an unsigned package cannot replace a signed one. A plugin without a
  pinned key (installed unsigned, or bundled) pins the first key it is updated with.
- A registry package must be signed by the publisher key the registry gives
  ([10](10-distribution.md#install)); a local file may be unsigned, and installing it says
  that its publisher cannot be verified.

## Manifest

```toml
id = "kumikit.provider-claude"         # <publisher>.<name>, lowercase, [a-z0-9-]
name = "Claude Code"
version = "0.3.0"                      # semver
description = "Run Claude Code as a Kumikit provider."
license = "MIT"
repository = "https://github.com/kumikit/provider-claude"
kind = ["provider"]                    # provider | tool | bot | integration | ui | theme
api = "^0.2"                           # kernel plugin API it targets

[runtime]
wasm = "plugin.wasm"                   # or: sidecar = { command = "node", args = ["main.js"] }
worlds = ["kumikit:provider/plugin@0.2.0"]

[activation]                           # extra triggers; contributions activate implicitly
on = ["startup"]

[permissions]
spawn = ["claude"]                     # executables it may start
network = []                           # outbound hosts, e.g. ["api.telegram.org"]
files = "workspace"                    # none | read-workspace | workspace
secrets = ["anthropic-api-key"]        # secret names it may read
tools = false                          # may hand tools contributed by other plugins to its agent
client = []                            # client operations, e.g. ["threads.read", "threads.send"]
workspaces = "none"                    # none | linked | all: where client operations may act
schedules = false                      # may run on a schedule

[limits]                               # optional; defaults below, capped by the core
memory-mb = 64
call-timeout-s = 10

[contributes]
providers = [{ id = "claude", name = "Claude Code", icon = "icon.svg" }]
commands = [{ id = "login", title = "Sign in to Claude Code", scope = "core" }]
settings = "settings.schema.json"
methods = [{ name = "status", scope = "workspace" }]   # routed as <plugin id>/status
topics = [{ name = "changes", scope = "workspace" }]   # plugin:<plugin id>/changes/<workspace>
tools = [{ name = "status", title = "Status", description = "…", input = "status.schema.json", effect = "read" }]
```

- `providers`: each entry has `id`, `name`, an optional `icon` (path inside the package to
  an `.svg` or `.png` file of at most 32 KiB, returned by `provider.list` as a `data:` URL;
  [ADR 0033](../decisions/0033-model-settings-and-provider-icons.md)), and at most one
  delegated backend key (`id`, `name` and `icon` are reserved).
- `commands`: `scope` is `core` (default) or `workspace` (the command acts for the
  workspace it is run in); an optional `when` is a UI condition
  ([07](07-ui-plugins.md#level-1-declarative-contributions)).
- `methods`: plugin methods clients call as `<plugin id>/<name>`; `scope` as for
  commands. A `workspace` method gets the workspace in its call context, and the plugin
  acts for it.
- `topics`: plugin-owned event topics (`plugin:<plugin id>/<name>` for `scope = "core"`,
  the default, or `plugin:<plugin id>/<name>/<workspace>` for `scope = "workspace"`;
  [ADR 0040](../decisions/0040-core-capabilities-for-ui-facing-plugins.md)).
- `tools`: tools for the tool gateway ([03](03-kernel.md#tool-gateway)).

The manifest is validated at install against the JSON Schema published with the SDK
(`sdk/schema/plugin-manifest.schema.json`), then checked for what a schema cannot express:
the `api` range is satisfied by the kernel, every world is one the host supports, the
runtime file exists in the package, provider ids are unique within the plugin, provider
icons exist in the package as `.svg` or `.png` files of at most 32 KiB, `spawn`
entries are bare program names (no path separators), limits are within the caps, and
activation triggers are well formed, names (commands, methods, tools) are unique and well
formed, files they name exist, a `schedule:` trigger comes with `schedules = true`, and a
settings field's `x-secret` names a secret in `permissions.secrets`.

`[runtime]` is optional: a plugin without one contributes only delegated providers
(below). The kernel plugin API version is `0.2` ([ADR 0022](../decisions/0022-wit-0-2-and-dropping-0-1.md)).
Plugin API 0.6 adds `contributes.contracts`, `permissions.uses` and
`permissions.subscribe`, and drops `runtime.worlds` ([planned](#planned-plugin-api-06),
[ADR 0052](../decisions/0052-plugin-contracts-bus-and-plugin-calls.md)).

## Interfaces (WIT)

WIT packages live in `wit/`, one directory per published version
(`wit/kumikit-host@0.2.0/`). They are versioned independently. A published version is
never changed in place; changes ship as a new version. From 1.0 the host supports the
previous major version for at least one kernel major release; before 1.0 it links only the
current 0.x versions (0.2.0 since M5; 0.1.0 plugins must be rebuilt,
[ADR 0022](../decisions/0022-wit-0-2-and-dropping-0-1.md)). `wit/PUBLISHED` records a hash of
each published directory, and a test fails if one changes. The packages stay `0.x`
through M5 and freeze at 1.0.0 after it, before the official registry opens to third
parties ([ADR 0020](../decisions/0020-interface-freeze-after-m5.md)).
Every package in the table below is replaced by `kumikit:host@0.6.0` and
`kumikit:plugin@0.6.0` and then deleted ([planned](#planned-plugin-api-06),
[ADR 0052](../decisions/0052-plugin-contracts-bus-and-plugin-calls.md)).

Rust guests use one SDK crate per world: `kumikit-plugin` (`sdk/rust`, the base world)
and `kumikit-provider` (`sdk/rust-provider`, the provider world, sharing the base crate's
types). A component imports only the interfaces its code calls.

### Rust SDK

The SDK crates are published on crates.io: `kumikit-plugin`, `kumikit-provider` and
`kumikit-tool` (`sdk/rust-tool`, the tool world). A plugin depends on one of them by
version (`kumikit-provider = "0.1"`) and builds for `wasm32-wasip2`
([ADR 0048](../decisions/0048-publishing-the-plugin-sdks.md)).

- **Versions.** Each crate has its own version, independent of the application. Until
  1.0, a change that can break a plugin bumps the minor version and an additive change the
  patch version. A change to a crate bumps its version in the same commit.
- **WIT copies.** A crate carries the WIT packages its bindings use in its own `wit/`
  folder (`sdk/rust/wit/kumikit-host@0.2.0/`, …), because a published crate cannot read
  the repository's `wit/`. A test fails when a copy differs from `wit/`, a used package
  is missing or an unused one is left; `KUMIKIT_BLESS=1 cargo test -p kumikit-plugin-host
  --test integration sdk_wit` rewrites them.
- **Publishing.** The release workflow publishes, with stable releases only, each crate
  whose version is not on crates.io yet (`scripts/publish-crates.sh`). CI's
  `sdk-packages` job runs `cargo package` on pull requests that touch them.

| Package | What it is |
|---|---|
| `kumikit:host@0.2.0` | Host imports, each gated by permissions: `types`, `log`, `kv`, `secrets`, `events`, `process` (as in 0.1.0), and `settings` (own settings), `timers` (`permissions.schedules`), `client` (`permissions.client` and `workspaces`). |
| `kumikit:host@0.3.0` | Additive host imports linked for every plugin world ([ADR 0040](../decisions/0040-core-capabilities-for-ui-facing-plugins.md)): `topics` (publish to declared plugin topics), `files` (gated by `permissions.files`: `list` with `.gitignore`, `stat`, ranged `read`, `write`, `rename`, `remove`, `create-dir`, debounced `watch` with `forward`), and `confirm` (`ask` outside a turn). |
| `kumikit:host@0.4.0` | Additive host import linked for every plugin world ([ADR 0041](../decisions/0041-kernel-owned-pty-sessions.md)): `pty` (`open`, gated by `permissions.pty`). |
| `kumikit:host@0.5.0` | Additive host import linked for every plugin world ([ADR 0050](../decisions/0050-checkout-context-and-workspace-search.md)): `search` (`text` content search and `names` fuzzy file search, gated by `permissions.files`). |
| `kumikit:plugin@0.2.0` | Exports every plugin world has: `lifecycle` (`activate`, `deactivate`), `rpc` (`handle`), `commands` (`run`) and `timers` (`fire`). The Rust SDK's `Plugin` trait answers `not-found` for the ones a plugin does not implement. |
| `kumikit:provider@0.2.0` | The provider world ([05](05-providers.md)) |
| `kumikit:models@0.1.0` | Additive provider import (`options.set-options`) for per-model settings during `list-models` ([05](05-providers.md#model-settings), [ADR 0033](../decisions/0033-model-settings-and-provider-icons.md)) |
| `kumikit:usage@0.1.0` | Plan limits and usage by model ([05](05-providers.md#usage-and-limits), [ADR 0035](../decisions/0035-usage-statistics-and-plan-limits.md)): the `report` import (`emit-limits`, `emit-turn-usage`), linked for every provider, and the `probe` export (`read-limits`) of the `reader` world, which a manifest lists next to `kumikit:provider/plugin@0.2.0` or `kumikit:plugin/plugin@0.2.0` |
| `kumikit:ask@0.1.0` | Structured questions on approvals ([05](05-providers.md#questions), [ADR 0047](../decisions/0047-structured-questions-on-approvals.md)): the `questions` import (`ask`), linked for every provider |
| `kumikit:tool@0.1.0` | Tool contribution: `tool.call` ([03](03-kernel.md#tool-gateway)) |
| `kumikit:threads@0.1.0` | Additive client import for threads: `defer`, `list-queue`, `remove-queued`, `read-events`, `suggest-title` ([ADR 0030](../decisions/0030-thread-agent-tools-plugin.md)) |
| `kumikit:threads@0.2.0` | 0.1.0 plus `list-models` and `create-thread` with model settings and a bounded permission mode ([03](03-kernel.md#client-interface), [ADR 0034](../decisions/0034-agents-start-threads.md)); the Rust SDK uses it, and the host links both |
| `kumikit:bot` | The bot world ([09](09-bots.md)), planned for after M5 |

Shape of the host interface (abridged; `wit/` is the source):

```wit
package kumikit:host@0.2.0;

interface types {
  enum error-code { permission-denied, not-found, invalid-argument, conflict, cancelled, limit, io, internal }
  record error { code: error-code, message: string }
}

interface process {
  use types.{error};
  record spawn-request {
    program: string, args: list<string>, cwd: option<string>,
    env: list<tuple<string, string>>,
    secret-env: list<tuple<string, string>>,   // (variable, secret name)
  }
  resource child {
    write-stdin: func(data: list<u8>) -> result<_, error>;
    close-stdin: func();
    read-stdout: func(max: u32) -> result<option<list<u8>>, error>;  // none = EOF
    read-stderr: func(max: u32) -> result<option<list<u8>>, error>;
    wait: func() -> result<exit-status, error>;
    kill: func();
  }
  spawn: func(req: spawn-request) -> result<child, error>;  // checked against permissions.spawn
}

interface kv {
  use types.{error};
  get: func(key: string) -> result<option<list<u8>>, error>;
  set: func(key: string, value: list<u8>) -> result<_, error>;
  delete: func(key: string) -> result<_, error>;
  list: func(prefix: string) -> result<list<string>, error>;
}
```

`log` and `kv` (the plugin's own namespace) are always allowed; every other import checks
the grants of the plugin, or of the contributing plugin for a delegated session.

### WASI

Plugins get WASI 0.2 with no arguments, no environment variables and no stdin; their
stdout and stderr go to the core's log at debug level, tagged with the plugin id. Clocks
and random numbers are available. Sockets are disabled. The only filesystem preopen is the
plugin's own data directory, which the guest sees as `/data`; workspace access will go
through `kumikit:host/files`, which enforces `permissions.files`.

### Outgoing HTTP

Decided in [ADR 0023](../decisions/0023-outgoing-http-for-plugins.md). Plugins send requests
with `wasi:http/outgoing-handler` (WASI 0.2); the host sends them itself, after checking:
- the scheme is `https` (verified with the OS trust store);
- the host, and the port when it is not 443, is in `permissions.network` (`host` or
  `host:port`; no wildcards);
- every address the name resolves to is public, unless the entry is itself a loopback or
  private IP literal;
- redirects are not followed (a guest that follows one sends a new, checked request);
- per plugin: at most 8 requests in flight, request bodies up to 8 MiB, responses up to
  16 MiB, 10 s to connect, and a guest-chosen timeout up to 120 s.

A refused request fails with a wasi:http error and is logged with the plugin id. Logs give
only the scheme and host of a request, never its path, headers or body. In debug builds
and `test-hooks` builds (never enabled in the released `kumikit` binary),
`KUMIKIT_TEST_HTTP_ROUTES=<host>=<http://127.0.0.1:port>,…` sends requests for a granted
host to a loopback test server after the checks; release builds ignore it.

## Execution model

- An activated plugin runs as one or more component instances. Each instance is driven by
  its own task and handles one call at a time. A provider plugin has a control instance
  (calls outside a session) and one instance per provider session
  ([ADR 0010](../decisions/0010-wasi-p2-and-session-instances.md)). Method, command, timer and
  tool calls use the plugin's control instance, one call at a time.
- **Acting workspace.** A call acts for at most one workspace: a session's or a gateway
  call's thread workspace, or the workspace of a `workspace`-scoped method or command.
  When a `workspace`-scoped method or command also carries `thread` (protocol 0.23,
  [ADR 0050](../decisions/0050-checkout-context-and-workspace-search.md)), the kernel
  verifies the thread belongs to that workspace and sets the acting root to
  `thread.worktreePath` when present, otherwise `workspace.root`. `call-context.workspace.root`,
  `files`, `search`, `process.spawn` and `pty.open` all use this acting root.
  `process.spawn` needs an acting workspace (its working directory must be inside the
  acting root).
- Something that must reach a plugin during a call does so through the host import it is
  blocked in: approval answers return from `events.request-approval`; a cancel makes the
  blocked import return `cancelled` once.
- wasmtime runs with async support, the pooling allocator, epoch interruption and a
  `ResourceLimiter`. Defaults: 64 MB linear memory per instance and 10 s per call of
  guest execution without returning to a host import. A manifest can raise both up to
  the core's caps (256 MB, 60 s), and install shows raised limits. The time limit is
  measured as wall time spent in guest code (an epoch tick every 100 ms; the deadline is
  reset whenever the guest enters wasm or a host import returns), not as CPU time.
- The pooling allocator has a fixed number of slots; when all are in use, activating
  another instance fails with `plugin_failed`.
- **Compile at enable.** Enabling a plugin compiles its component into the core's
  compilation cache and checks that its imports can be satisfied and its exports match
  its declared worlds. Activation loads compiled code from the cache. Management
  operations (install, enable, disable, update, removal) run one at a time, but the
  compile happens before an enable takes its turn, so a slow compile does not hold up
  other operations, such as a user's install while the core seeds its bundled plugins.
- WASI 0.2 has no native async; long-running work is host-driven: a plugin blocks inside
  host imports (`read-stdout`, `request-approval`), which are async on the host side.
- A trap or limit breach fails the current call, marks the plugin `failed`, terminates its
  processes, discards all its instances (their sessions resume on the next turn) and logs
  a warning with the plugin id. The kernel restarts it on the next activation trigger,
  with backoff: 1 s after the first failure, doubling up to 5 minutes. A trigger inside
  the backoff window fails at once with `plugin_failed`. A plugin that runs for 10
  minutes without failing starts again from 1 s. `plugin.list` shows the failure.

## Lifecycle

```
installed → enabled → active ⇄ idle → unloaded
                 ↘ disabled            ↘ failed
```

- **installed**: files verified and unpacked, permissions not yet granted.
- **enabled**: the user granted the permissions. The manifest's contributions are visible
  to clients (a provider appears in the model picker) without instantiating anything.
- **active**: instantiated because an activation trigger fired. A contribution activates
  its plugin when it is used (a thread uses one of its providers, a client calls one of its
  methods or commands, an agent calls one of its tools, one of its schedules is due);
  `activation.on` adds `startup` and `schedule:<cron>` ([03](03-kernel.md#schedules));
  `command:<id>`, `rpc` and `workspace` are accepted and add nothing beyond the implicit
  triggers.
  `activate` runs once per instance. `startup` activation runs in the background, so it
  never delays the core accepting connections.
- **idle → unloaded**: an instance with no call in progress, no running turn, no open
  plugin-owned resources (such as file watches;
  [ADR 0040](../decisions/0040-core-capabilities-for-ui-facing-plugins.md)) and no call
  for 10 minutes is dropped, after `deactivate` (given 2 s). Its processes and watches are
  closed and its session, if any, resumes on the next turn. State that must survive goes
  to `kv`.
- Nothing WASM-related exists at startup: the core reads enabled plugins' manifests to
  list contributions and creates the engine on the first activation.
- Disabling or uninstalling a plugin cancels its running turns, unloads its instances and
  removes its contributions.

### Logs

The core keeps each plugin's recent log lines in memory, for `plugin.logs`
([02](02-protocol.md#additions-in-021)) and `kumikit plugin logs <id>`
([10](10-distribution.md#local-packages); [ADR 0049](../decisions/0049-plugin-authoring-workflow.md)):

- What goes in: the plugin's `log` calls (every level), its permission denials (as
  `warn`, with the operation) and its failures (traps, limits, as `error`). The core's own
  log gets the same lines, as before.
- A plugin's buffer is created by its first line, so a plugin that never logs costs
  nothing. It keeps at most 200 lines and 64 KiB of text, dropping the oldest first; a
  longer line is cut to 64 KiB.
- Secret values are replaced by `[secret]` when a line is stored and again when it is
  read, as in the core's log ([03](03-kernel.md#secrets)).
- The buffers live only as long as the core process; nothing is written to disk.
  Removing a plugin drops its buffer.

## Permissions

- Declared in the manifest, shown at install in plain words ("can start the `claude`
  program, which runs with your full user access"), granted or refused as a whole.
- An update that widens permissions stays on the old version until the user grants the
  new set ([10](10-distribution.md#updates)). Installing an id that is already installed
  fails with `conflict`; updates go through `plugin.update`. A plugin installed from a
  file can be replaced in place with `plugin.install { replace: true }`; one whose new
  build asks for more is left disabled without a grant until the user grants the new set.
- Every host import checks the grant; a denied call returns `permission-denied` and is
  logged with the plugin id and the operation, also in the plugin's own [logs](#logs). A turn that fails because the plugin
  returns such an error ends with an error that starts `permission_denied: `. There is no API to ask for more
  permissions at runtime.
- `spawn` is the widest permission: a spawned CLI is outside the WASM sandbox. The UI says
  so at install and in the plugin's detail page.
- `network` is enforced on every outgoing request (above).
- `tools` lets a provider's sessions get the tool gateway; without it they get none.
- `client` lists the operations of `kumikit:host/client` (and `kumikit:turn/client`) the
  plugin may use: `workspaces.list`, `threads.read` (list, get, subscribe),
  `threads.create`, `threads.send`, `threads.steer`, `threads.cancel`,
  `approvals.respond`. `workspaces` limits where:
  `none`, `linked` (the workspaces the user linked to it) or `all`. In plugin API 0.6 the
  same operations gate protocol methods called through `core.request`
  ([planned](#planned-plugin-api-06)).
- `schedules` lets a plugin run on a schedule (manifest triggers and `timers`).
- `files` (`read-workspace` or `workspace`) gates `kumikit:host/files@0.3.0`
  ([ADR 0040](../decisions/0040-core-capabilities-for-ui-facing-plugins.md)) and
  `kumikit:host/search@0.5.0`
  ([ADR 0050](../decisions/0050-checkout-context-and-workspace-search.md)):
  `read-workspace` allows `files.list` (with optional `.gitignore` filtering), `stat`, ranged
  `read` (capped at 4 MiB), debounced `watch`, and `search.text` / `search.names`;
  `workspace` adds `write` (capped at 16 MiB), `rename`, `remove` and `create-dir`. Every
  call acts only in the call's acting checkout root (the thread's worktree when a thread
  context is set, otherwise the workspace root); paths must be relative to that root (`..`,
  absolute paths, drive prefixes and symlinks that resolve outside the root are refused).
  All filesystem I/O runs on `spawn_blocking`.
- `topics` (`kumikit:host/topics@0.3.0`) and `confirm` (`kumikit:host/confirm@0.3.0`) need
  no grant: a plugin can only publish to topics declared under its own id, and `confirm`
  only asks the user on the calling connection.
- `pty` (list of bare program names or `"$SHELL"`) gates `kumikit:host/pty@0.4.0.open`
  ([ADR 0041](../decisions/0041-kernel-owned-pty-sessions.md)). Shown at install as
  `"can run an interactive shell (\`<program>\`), which runs with your full user access,
  outside the sandbox"`. Opening a PTY requires an acting workspace (`cwd` must stay inside
  it) and never injects secrets. Disabling or removing a plugin closes all PTY sessions it
  owns.

### Topics

A plugin publishes live JSON events on topics declared under `[contributes] topics` via
`topics.publish(name, workspace, kind, data)` (payload capped at 1 MiB). A `watcher`
resource from `files.watch` can also call `forward(topic)` so debounced batches publish
directly as kind `"files.changed"` without blocking guest execution. The bus replaces
these topics, with retained values and subscriptions between plugins
([planned](#planned-plugin-api-06)).

### Files

`kumikit:host/files@0.3.0` is the primary way core plugins read and modify workspace files.
A `watcher` resource from `files.watch` stays owned by the plugin's instance until dropped,
keeping the instance loaded across idle sweeps and closing OS watch handles automatically
when dropped, disabled or shut down.

### Search

`kumikit:host/search@0.5.0` provides two operations, both gated by `permissions.files`
(`read-workspace` or `workspace`) and running on `spawn_blocking`:

- `text(path, options)`: searches files under `path` (`""` or `"."` for the acting checkout
  root) using the `ignore` walker (`.gitignore` when `respect-gitignore` is true, skipping
  `.git` and hidden entries unless `include-hidden` is true) and Rust `regex` (literal or
  regex, `case-sensitive`, `whole-word`, optional `include`/`exclude` glob patterns). Binary
  files (NUL byte in the first 8 KiB) and files larger than 4 MiB are skipped; symlinks
  never escape the acting root; `line-match.text` is capped at 500 characters; `max-matches`
  is capped at 2000 (`truncated: true` when stopped early); a 10 s wall-clock deadline sets
  `timed-out: true` and returns matches collected so far.
- `names(query, max)`: fuzzy-matches file paths under the acting root using the same walker
  and ranking scorer as `workspace.files.list` (`max` capped at 500).

## Delegated providers

A plugin can serve providers declared by other plugins
([ADR 0011](../decisions/0011-providers-from-plugins.md)):

```toml
# the backend plugin
[contributes]
provider-backends = [{ key = "acp", schema = "acp.schema.json" }]
```

- A provider entry that carries a backend key (`acp = { … }`) is served by the enabled
  plugin that declares that key. The entry's table is validated against the backend's
  schema when the contributing plugin is enabled and passed to the backend with every call.
- A delegated session runs the backend's code with the contributing plugin's grants.
- An entry without a backend key is served by its own plugin's component.
- If no enabled plugin serves the key, or the entry's table fails the backend's schema
  (logged as a warning), the provider is unavailable and not listed.

## Planned: plugin API 0.6

> **Planned ([ADR 0052](../decisions/0052-plugin-contracts-bus-and-plugin-calls.md), lands
> in C2).** Not implemented yet. Until C3 removes it, the text above describes what runs
> today; where the two disagree, this section is the target.

Plugin API 0.6 replaces every WIT package above with two, `kumikit:host@0.6.0` and
`kumikit:plugin@0.6.0`, and adds generic ways for plugins to share data the kernel does
not understand: **contracts**, a **bus**, **plugin calls**, **`core.request`** and
**forms**. Before 1.0 there is no backward compatibility: old interfaces are deleted in
the release that replaces them, and `wit/PUBLISHED` still forbids editing a published
version in place.

### Contracts

A contract is a named, versioned JSON file of topics and methods, with JSON Schemas for
their payloads. Its id is `<publisher>.<name>@<major>` (`kumikit.usage@1`, at most 64
bytes). `kumikit.*` contracts live in the repository's `contracts/` and ship with the
SDKs; other publishers ship theirs in their package (`contracts/<id>.json`). Any plugin
may provide or use any contract. An optional field, a topic or a method may be added
within a major version; any other change is a new major version and a new id.
`kumikit plugin check` checks manifests against contracts; the core only checks that
payloads are JSON and within the caps.

### Manifest

```toml
api = "^0.6"                           # no runtime.worlds: the host reads the component's exports

[contributes]
contracts = [{ id = "kumikit.usage@1", topics = ["limits"], methods = ["read-limits"] }]

[permissions]
uses = ["kumikit.usage@1"]             # read its topics, call its methods
subscribe = [                          # delivered to subscriber.on-event
  { topic = "contract:kumikit.usage@1/limits" },
  { topic = "kernel:turn.finished", activate = false },
]
workspaces = "linked"
```

- `contributes.contracts`: the topics this plugin publishes and the methods it serves for
  each contract. Install lists them ("provides Plan limits").
- `permissions.uses`: contracts whose topics the plugin reads (`bus.current`) and whose
  methods it calls (`plugins.providers-of`, `plugins.call`).
- `permissions.subscribe`: topics delivered to the plugin. A `contract:` topic needs its
  contract in `uses`; a `kernel:` topic needs `workspaces` other than `none`. Each entry
  activates the plugin for a message unless `activate = false`, which delivers only
  while the plugin has a loaded instance.
- Install shows `uses` and `subscribe` in plain words: "can read and use Plan limits
  (`kumikit.usage@1`) from other plugins", "is told when agent turns finish in your
  linked workspaces, and may start to handle it". An update that adds to either asks for
  the grant again; a change to `contributes.contracts` does not.

### Interfaces

| Package | What it is |
|---|---|
| `kumikit:host@0.6.0` | `types`, `log`, `kv`, `secrets`, `settings`, `process`, `pty`, `files`, `search` and `timers` as before; `bus` (`publish`, `current`); `plugins` (`providers-of`, `call`); `core` (`request`); `events` (`emit` inside a turn, `ask` with an optional form) |
| `kumikit:plugin@0.6.0` | Exports `lifecycle`, `rpc` (`handle`), `subscriber` (`on-event`) and `provider`; the provider-only import `input` (steering); worlds `plugin` and `provider-plugin` |

- **`rpc.handle` carries every call into a plugin:** its own methods (`status`),
  `tool/<name>` (a tool gateway call), `command/<id>`, `timer/<key>` and
  `<contract id>/<method>` (`kumikit.usage@1/read-limits`). Plugin method names have no
  `/` and contract ids always have `@`, so the names cannot collide.
- **Call context.** `call-context` has the `caller` (`kernel`, `client` or
  `plugin(<id>)`, stamped by the host), the acting `workspace`, the `thread` and, for a
  call routed for a provider, the `provider`.
- One Rust crate per world: `kumikit-plugin` (it absorbs `kumikit-tool`) and
  `kumikit-provider`.

### Bus

- **Topics.** `plugin:<plugin id>/<name>` (only that plugin publishes, as declared in
  `contributes.topics`), `contract:<contract id>/<name>` (plugins that provide the topic)
  and `kernel:<name>` (only the kernel). A workspace-scoped topic takes the workspace
  beside the topic: `bus.publish` has a `scope` (none means the acting workspace).
- **Publishing** `{ topic, scope?, kind, key?, data }` never blocks. `data` is JSON of at
  most 1 MiB. The host stamps the publisher and the time.
- **Retained values.** With a `key`, the message also replaces the stored value under
  `(topic, scope, <publisher>/<key>)`; `data` `null` removes it. Values are persisted, at
  most 1 MiB each, 256 values and 4 MiB per publishing plugin (`limit` beyond). Read them
  with `bus.current(topic, scope)`. They go with their plugin's uninstall or their
  workspace's deletion.
- **Delivery** to `subscriber.on-event` is asynchronous and at most once, through a queue
  of 256 messages per subscriber that drops the oldest (and logs it). Order is kept per
  publisher and topic. Workspace-scoped messages reach only plugins whose
  `permissions.workspaces` allows the workspace. The kernel's topics are in
  [03](03-kernel.md#planned-bus-plugin-calls-and-corerequest).
- `files` watchers `forward` to a bus topic the plugin may publish to.

### Plugin calls and `core.request`

- `plugins.call(target, contract, method, params)` calls a method another plugin provides.
  `target` is a plugin id or a qualified provider id (routed to the declaring plugin, or
  to its backend with the declaring plugin's grants). A call into a plugin already in the
  call chain fails with `conflict`; chains are at most 4 deep (`limit`); a call has 60 s
  of wall time, shared with the calls it makes.
- `core.request(method, params)` calls a protocol method as the plugin, gated by
  `permissions.client` and `permissions.workspaces`
  ([03](03-kernel.md#planned-bus-plugin-calls-and-corerequest)).
- `events.ask(kind, summary, detail, form?)` is an approval inside a turn and a dialog on
  the calling connection outside one ([03](03-kernel.md#planned-bus-plugin-calls-and-corerequest)).
- Each grant (`uses`, `subscribe`, each `core.request` method) has a test that its
  denied path returns `permission-denied`.

## Sidecar plugins (not in 1.0)

`runtime.sidecar` is reserved and refused at install
([ADR 0021](../decisions/0021-no-sidecars-in-1-0.md)). A plugin that needs another runtime
starts it with the `spawn` permission from a WASM component, which the user approves
explicitly. Sidecars may be reconsidered after 1.0 if a real plugin cannot be built that
way.
