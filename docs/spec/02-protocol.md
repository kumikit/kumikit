# 02 — Protocol

The protocol is the only contract between a client and a core. It is defined in Rust in
`kumikit-protocol`; TypeScript types in `@kumikit/protocol` are generated from it and never
edited by hand. The npm package's version follows the protocol version (protocol 0.27 is
`@kumikit/protocol` 0.27.0), and it is published with the UI SDK
([07](07-ui-plugins.md#sdk-packages)).

A language-neutral JSON Schema is generated from the same types (see [Schema](#schema)),
for clients in other languages.

## Transports

| Transport | Used for | Authentication |
|---|---|---|
| Unix domain socket (`$XDG_RUNTIME_DIR/kumikit/core.sock`, mode 0600) | Local client on Linux/macOS | File permissions plus a peer-credential check (same user) |
| Named pipe (`\\.\pipe\kumikit-<user>`) | Local client on Windows | Pipe ACL restricted to the user |
| WebSocket over TLS (`wss://host:port/rpc`) | Remote clients, browsers | Device token from pairing (below) |
| Stdio over SSH (`ssh <host> kumikit bridge`) | Remote clients without an open port | SSH; the core sees a local connection of the same user ([ADR 0017](../decisions/0017-shell-remote-profiles-and-ssh.md)) |
| Stdio over WSL (`wsl.exe -d <distro> --exec sh -c ...`) | Windows desktop connecting to a core in WSL | Local Windows/WSL user boundary; the core sees a local connection ([ADR 0055](../decisions/0055-windows-wsl-stdio-profiles.md)) |

Every transport carries the same framing: one JSON-RPC 2.0 message per WebSocket text
frame, or newline-delimited JSON on sockets, pipes, SSH stdio and WSL stdio. A message is at most 8 MiB; a
longer line gets an `invalid_request` error and the connection is closed. JSON-RPC batches (arrays) are not supported and get a
single `-32600` error. A core listens only on the local socket unless it is started with
`--listen` (below).

### Local transport details

- **Socket path.** `$XDG_RUNTIME_DIR/kumikit/core.sock` when `XDG_RUNTIME_DIR` is set.
  Otherwise `$TMPDIR/kumikit-<uid>/core.sock` on macOS and `/tmp/kumikit-<uid>/core.sock`
  on Linux. The directory is created with mode 0700; the core refuses to start if it
  exists with another owner or wider permissions. `kumikit serve --socket <path>`
  overrides the path.
- **Stale sockets.** If the socket file exists and accepts a connection, another core is
  running and `serve` exits with an error. If it refuses connections, it is removed.
- **Peer check.** Each accepted connection's peer user id must equal the core's user id;
  other connections are closed before any message is read.
- **Named pipe.** The core creates `\\.\pipe\kumikit-<user>` as the first instance (if
  another process already owns the name, `serve` fails), rejects remote clients, and sets
  a DACL that grants access only to the core's user SID.
- **Readiness.** Once it accepts connections, `kumikit serve` prints `ready <address>` on
  stdout as its last startup line, so scripts can wait for it without polling. With remote
  access on, a line `remote <url> <fingerprint>` comes before it. When startup fails,
  it prints `error <message>` (one line) instead and exits with an error, so whoever started
  it can show why, for example data written by a newer core.

### Remote transport

Decided in [ADR 0016](../decisions/0016-remote-transport-and-pairing.md).

- **Off by default.** `kumikit serve --listen <host[:port]>` turns it on for that run
  (default port 7463; there is no default address, so `--listen 0.0.0.0` is how to listen
  on every interface). Nothing about it is stored, and no method turns it on. Without the
  flag no TCP port is bound and no certificate is read or made. A busy port fails `serve`
  before `ready`.
- **TLS.** TLS 1.3 only. The core uses `--tls-cert <pem> --tls-key <pem>` if given;
  otherwise `<core data>/tls/cert.pem` and `key.pem` (0600), generated on the first start
  with `--listen` (self-signed, ECDSA P-256). Deleting them makes a new certificate, which
  every paired client then refuses. The **fingerprint** is the SHA-256 of the certificate
  (DER), written `SHA256:` and 64 hex digits in groups of four.
- **WebSocket.** `GET /rpc` over HTTP/1.1 is upgraded. One JSON-RPC message per text
  frame, at most 8 MiB; a binary frame gets `invalid_request` and the connection closes.
  When a device is revoked the core closes its connections with close code 4001. The core
  pings each connection and closes one that sends nothing (not even a pong) for 60 s.
- **Port proxy tunnels** (since 0.17). `GET /proxy` is upgraded the same way, for native
  clients only (a request with `Origin` is not upgraded there). The first message must be
  `proxy.attach { token, id, ticket }`: the device token, and a proxy that device opened
  with `proxy.open` with its ticket; `allowRemotePorts` must be on. Anything else gets an
  error and the socket closes, as does nothing listening on the port (`unavailable`). After
  the `{}` answer, binary frames in both directions are the bytes of one TCP connection to
  the port. The same 10 s and 32-connection limits apply before `proxy.attach`.
- **Native clients** send no `Origin` header. Their first message must be a request for
  `auth.token` or `auth.pair`; anything else gets `unauthenticated` and the connection
  closes, as does a failed `auth.*`. The TLS handshake, the upgrade and that first
  message must finish within 10 s, and at most 32 connections may be unauthenticated at
  once.
- **Browsers** send an `Origin` header. It must be the core's own origin (`https://` and the
  request's `Host`) and the core must serve the web UI (`--web`, [06](06-client.md#browser-client));
  otherwise the upgrade is refused. The upgrade is authenticated by the `kk_device` cookie
  set at pairing (401 without a valid one), so the page's first message is `core.hello`.
- **Web routes** (only with `--web`): the UI bundle and its UI plugins (listed at
  `GET /ui-plugins/index.json`, read from their manifests), `GET /auth/status` →
  `{ paired, core: { name } }`, `POST /auth/pair { code, deviceName }` → `{ device }` and the
  cookie `kk_device=<token>; HttpOnly; Secure; SameSite=Strict; Path=/`, and
  `POST /auth/logout`, which revokes the cookie's device. Both `POST`s need
  `Content-Type: application/json` and the core's own `Origin`.

### Stdio over SSH and WSL

`kumikit bridge` connects to the local socket (or pipe) of the machine it runs on and
copies newline-delimited messages between it and its stdin and stdout, with the 8 MiB
limit. The bridge ends when either side does: the client closed stdin, or the core closed
the connection (the client then sees stdout end). Clients run it through the system `ssh`
for SSH cores, through `wsl.exe` on Windows for WSL cores ([ADR 0055](../decisions/0055-windows-wsl-stdio-profiles.md)),
and directly for the core on their own machine; either way the core sees an ordinary local
connection.

#### Stdio over WSL

On Windows, the desktop shell starts `wsl.exe -d <distro> --exec sh -c <command>` without a
console window (`WSL_UTF8=1`) and bridges newline-delimited JSON-RPC over its stdio to
`kumikit bridge --start` inside the chosen Linux distribution. No `sshd`, SSH keys or
open port is needed.

#### Starting a core

With `--start`, if no core answers on that socket, the bridge starts `kumikit serve`
detached in its own session (`setsid` on Unix, detached process flags on Windows; no stdio
shared with the bridge's caller, so SSH never hangs), waits for its readiness line, then
bridges. This is how every client starts a core, local or remote
([ADR 0053](../decisions/0053-core-and-client-release-independently.md)). These options
pass through to the started `serve`:

| `bridge` option | `serve` option |
|---|---|
| `--socket <address>` | `--socket <address>` |
| `--data-dir <dir>` | `--data-dir <dir>` (default: per platform) |
| `--bundled-plugins <dir>` | `--bundled-plugins <dir>` (default: next to the binary) |
| `--exit-when-idle-ms <ms>` | `--exit-when-idle-ms <ms>` |

When the core prints `error <message>` instead of `ready`, the bridge exits with that
message on stderr, so the client can show why (for example data written by a newer core).
If another bridge started a core at the same moment, ours fails on the data-directory
lock and connects to that one.

### Pairing

1. On the core: `kumikit pair` shows a one-time code, the core's certificate fingerprint
   and its URL. It asks the running core with `auth.pairing.create`, which works only on
   local connections and only while remote access is on.
2. The client connects, shows the fingerprint for the user to compare, and sends
   `auth.pair { code, deviceName }` over that connection, pinned to that certificate.
3. The core returns a long-lived device token; the connection is now authenticated as the
   new device. The client stores the token in its secret store.
4. Later connections send `auth.token { token }` as the first message. Devices are listed
   and revoked with `auth.devices.*` or `kumikit devices`.

- A code is 8 characters of Crockford base32, shown as `ABCD-EFGH` (case, `-` and spaces
  are ignored). It is valid for 5 minutes and works once; 5 wrong attempts burn it; a new
  code replaces the previous one. Wrong, expired, used and burnt codes give the same
  `unauthenticated` error.
- A token is 32 random bytes, base64url, prefixed `kkd_`. The core stores only its SHA-256
  ([03](03-kernel.md#storage)) and cannot show it again.
- Pairing codes, tokens and `auth.*` params are never logged.
- Clients pin the certificate's fingerprint; a changed certificate is refused until the
  user re-adds the core.

## Handshake

The first call after authentication is `core.hello`:

```jsonc
// → client
{ "jsonrpc": "2.0", "id": 1, "method": "core.hello",
  "params": { "protocol": "0.8", "client": { "name": "kumikit-desktop", "version": "0.1.0" } } }

// ← core
{ "jsonrpc": "2.0", "id": 1, "result": {
    "protocol": "0.8",
    "core": { "version": "0.1.0", "name": "devbox", "os": "linux", "dataSchema": 20 },
    "plugins": [
      { "id": "kumikit.provider-acp", "version": "0.1.0",
        "contributes": { "providers": [], "commands": [], "settings": false } },
      { "id": "community.provider-gemini", "version": "0.1.0",
        "contributes": { "providers": ["community.provider-gemini/gemini"], "commands": [], "settings": false } }
    ],
    "capabilities": ["threads", "approvals", "plugins", "providers", "workspace_events"] } }
```

- `protocol` is `MAJOR.MINOR`. A client refuses a core with a different major version and
  treats unknown minor features as absent. Before 1.0 (while the protocol is `0.x`) a
  minor bump may break, so both sides require the same `0.MINOR`.
- Only `protocol` and `capabilities` decide compatibility. `client.version` and
  `core.version` are each product's own version, shown to the user and logged; neither side
  compares them, because the core and the desktop release separately
  ([ADR 0053](../decisions/0053-core-and-client-release-independently.md)).
- On a local transport `core.hello` is the first call; on a remote one it is the first call
  after authentication. Any other method before it fails with `handshake_required`. A version the core cannot serve fails `core.hello` with
  `protocol_mismatch`.
- `capabilities` lists what this core serves: `threads`, `approvals`, `plugins`,
  `providers`, `workspace_events`, `registry`, `updates` (it updates itself, [below](#core-updates)),
  and `devices` while remote access is on.
- The client builds its UI from `plugins` and `capabilities`. A tab on a core without a
  feature shows no UI for it; it does not show a disabled stub.
- `plugins` lists the enabled plugins. Their `contributes` lists only what is available:
  a delegated provider whose backend is not enabled is left out. Provider ids are
  qualified (`<plugin id>/<local id>`, [05](05-providers.md#provider-ids)).
- When the enabled plugins or their available contributions change while connected, the
  core sends `core.pluginsChanged { plugins }` with the new list to every connection that
  has completed `core.hello`. Plugins becoming active or idle is not a change.

## Methods

Methods are namespaced. Kernel namespaces are fixed; plugins get their own.

| Namespace | Examples | Notes |
|---|---|---|
| `auth.*` | `pair`, `token`, `devices.list`, `devices.revoke`, `pairing.create` | `pair` and `token` authenticate a remote connection (its first message); the others come after `core.hello` |
| `core.*` | `hello`, `status`, `shutdown` | |
| `workspace.*` | `list`, `open`, `close`, `files.list`, `files.read` | Reads are scoped to the workspace root |
| `thread.*` | `list`, `create`, `get`, `send`, `cancel`, `respondApproval`, `archive` | |
| `provider.*` | `list`, `models` | Aggregated across provider plugins |
| `usage.*` | `summary`, `limits`, `refresh` | Token usage of this core's turns and providers' plan limits ([ADR 0035](../decisions/0035-usage-statistics-and-plan-limits.md)) |
| `settings.*` | `get`, `set`, `schema` | Per plugin, validated against its schema |
| `secret.*` | `set`, `delete`, `list` | **Write-only**: a client can set a secret, never read one |
| `plugin.*` | `list`, `install`, `enable`, `disable`, `uninstall`, `updates`, `update`, `lock` | |
| `registry.*` | `list`, `add`, `remove`, `search` | The core's plugin registries ([10](10-distribution.md#registry)) |
| `command.*` | `list`, `run` | Commands contributed by core plugins |
| `events.*` | `subscribe`, `unsubscribe` | See below |
| `<pluginId>/*` | `kumikit.git/status` | Plugin-contributed methods, routed to that plugin |

JSON field names are camelCase (`deviceName`, `inputTokens`); enum values are snake_case
strings (`awaiting_approval`, `allow_always`). Optional fields are omitted when absent,
and both sides ignore fields they do not know.

### Kernel methods

| Method | Params | Result |
|---|---|---|
| `auth.pair` | `code`, `deviceName` (1–64 characters, no control characters) | `token`, `device`. Remote connections only, as the first message; `unsupported` on local ones. |
| `auth.token` | `token` | `device`. Remote connections only, as the first message; `unsupported` on local ones. |
| `auth.pairing.create` | — | `code`, `expires`, `fingerprint`, `url`. Local connections only (`permission_denied` on remote ones); `unsupported` when remote access is off. |
| `auth.devices.list` | — | `devices`: `{ id, name, created, lastSeen?, current? }` (`current` marks the caller's own device) |
| `auth.devices.revoke` | `device` | `{}`. Deletes the device and closes its connections, including the caller's if it revokes itself. |
| `core.hello` | `protocol`, `client { name, version }` | `protocol`, `core { version, name, os }`, `plugins`, `capabilities` |
| `core.config.get` | — | `homeDir`, `defaultHomeDir`. Returns the active and platform-default Kumikit home folder (`~/.kumikit` on Linux/macOS, `%USERPROFILE%\.kumikit` on Windows). |
| `core.config.set` | `homeDir?` | `homeDir`, `defaultHomeDir`. Updates the Kumikit home folder (expanding leading `~`); omitting or passing an empty string resets to the platform default. |
| `core.fs.list` | `path?`, `showHidden?` | `path`, `parent?`, `home?`, `entries` (`{ name, path, isGit? }`), `truncated`. Lists subdirectories of `path` on the core's machine (since 0.22; defaults to the core user's home directory, expands leading `~`, capped at 500 entries). |
| `core.worktrees.list` | — | `root`, `worktrees` (`{ path, repo, name, branch?, sizeBytes, threadCount, inUse }`), `totalBytes`. Lists every managed Git worktree under `<homeDir>/worktrees/` with its disk usage, largest first. |
| `core.worktrees.delete` | `path` | `{}`. Removes a managed Git worktree under `<homeDir>/worktrees/` via the process supervisor (`git worktree remove --force` + prune) and clears `worktreePath` on linked threads. Fails with `invalid_params` outside `<homeDir>/worktrees/` and `conflict` while a linked thread has a running turn. |
| `workspace.list` | — | `workspaces` (open ones only) |
| `workspace.open` | `path` | `workspace`. The path is canonicalized (expanding leading `~`); opening the same root again returns the same workspace, and reopens it if it was closed. |
| `workspace.chat` | — | `workspace` (`kind: "chat"`). Lazily creates `<homeDir>/chats` and returns the core-managed chat workspace so clients can start standalone chats without selecting a project folder. |
| `workspace.close` | `workspace` | `{}`. Hides the workspace from `list`; its threads and events are kept. |
| `workspace.delete` | `workspace` | `{}`. Permanently removes the workspace and all its threads, turns, approvals, events, and plugin links, cleaning up any managed worktrees under `<homeDir>/worktrees/` exclusively referenced by those threads. Fails with `conflict` if any thread has a running or waiting turn. Does not delete the user's project directory on disk. |
| `workspace.git.status` | `workspace`, `path?` | `isRepo`, `branch?`, `detached`, `isWorktree`, `repoRoot?`, `defaultBranch?`, `branches` (`{ name, current, worktreePath? }`). Inspects the workspace root or a linked worktree `path` belonging to the same repository; returns `isRepo: false` for non-Git directories. |
| `workspace.git.checkout` | `workspace`, `branch`, `path?` | `WorkspaceGitInfo`. Switches the workspace (or linked worktree `path`) to an existing local branch through the kernel's process supervisor. |
| `workspace.git.worktreeCreate` | `workspace`, `branch`, `baseBranch?` | `path`, `git`. Creates a linked Git worktree under `<homeDir>/worktrees/<repo>/<branch-slug>` without creating a separate workspace; threads pinned to `path` stay under `workspace`. |
| `workspace.git.worktreeStatus` | `workspace`, `path` | `exists`, `branch?`, `defaultBranch?`, `dirtyFiles`, `ahead`, `behind`, `upstream?`, `mergedInto?`, `linkedThreads`. Inspects a linked worktree's health, uncommitted count, ahead/behind counts, merge status and linked thread count (since 0.23). |
| `workspace.git.merge` | `workspace`, `source`, `target?` | `commit`, `target`. Merges `source` into `target` (default: repository's default branch) in the workspace's main checkout with `--no-ff`. On conflict, aborts the merge and returns `conflict` with `data.conflicts` listing the conflicting files (since 0.23). |
| `workspace.git.worktreeRemove` | `workspace`, `path`, `deleteBranch?` | `removed`, `branchDeleted`, `branchKeptReason?`. Removes a linked worktree without `--force` (refusing if dirty or a linked thread is active), optionally deletes the branch with `git branch -d` only when merged, and clears `worktreePath` on linked threads (since 0.23). |
| `workspace.git.worktreeRecreate` | `workspace`, `path` | `path`, `git`. Recreates a missing managed worktree folder on its recorded branch after pruning stale git metadata (since 0.23). |
| `thread.list` | `workspace`, `includeArchived?` | `threads`, most recently updated first |
| `thread.create` | `workspace`, `provider?` (qualified id), `model?`, `title?`, `permissionMode?` (`standard`, `accept_edits`, `plan`, `full_access`), `options?`, `worktreePath?` | `thread`. `provider` defaults to the only provider when exactly one exists (`unsupported` if there is none, `invalid_params` if there are several); `model` defaults to the provider's first model; `permissionMode` defaults to `standard`; `options` (since 0.11) maps model setting ids to values and must use settings and values the model offers (`invalid_params` otherwise); optional `worktreePath` runs the thread's agent session and tool gateway inside a linked Git worktree while keeping the thread under `workspace`. A closed workspace gives `conflict`. |
| `thread.update` | `thread`, `provider?` (qualified id), `model?`, `permissionMode?`, `options?`, `title?`, `handoff?` (`transcript` or `summary`), `detachWorktree?` | `thread`. Fails with `conflict` while a turn runs or on an archived thread. Changing `model`, `permissionMode`, `options` or `detachWorktree: true` ends any idle provider session so the next turn resumes with the new configuration. `detachWorktree: true` (since 0.23) clears `worktreePath` so the thread runs in the main workspace checkout while keeping its history. `options` (since 0.11) replaces every model setting (an empty object clears them) and is checked against the (new) model; when only `model` or `provider` changes, settings the new model does not offer are dropped. Changing `provider` (since 0.9) ends the session, clears the stored resume id, optionally runs a `handoff_summary` turn in `summary` mode (falling back to `transcript` on failure), appends `thread.switched` and arms a bounded handoff for the next turn ([ADR 0029](../decisions/0029-provider-switch-and-handoff.md)). Emits `thread.updated`. |
| `thread.get` | `thread` | `thread`, `turns`, `pendingApprovals`, `queue?` (queued messages in order: `{ id, turn, input, from? }`), `queueHold?` (`stopped`, `failed`, `restarted`), `seq`: a snapshot folded from the log up to `seq` |
| `thread.send` | `thread`, `input { text, attachments? }` (`attachments`: `{ name, mimeType, data (base64), width?, height? }`, at most 16 files / 4 MiB total decoded) | `turn`, `queued`, `entry?`. One turn runs per thread; a message sent during a turn joins the thread's queue (`entry` names it) and starts after the turns before it. Sending resumes a held queue. See [the queue](03-kernel.md#the-queue). |
| `thread.cancel` | `thread` | `{}`. Cancels the running turn; queued messages stay and the queue is held (`stopped`). Does nothing if no turn runs. |
| `thread.respondApproval` | `approval`, `decision`, `values?` | `{}`. The first answer wins; later answers fail with `conflict`. For an approval with a `form` (since 0.25), `allow` requires `values` that satisfy the form, `allow_always` is refused, and `deny` takes no `values` (`invalid_params` leaves the approval pending); `values` on a plain approval is refused. |
| `thread.archive` | `thread` | `{}`. Sets `status` to `archived`; no thread event is appended (archiving is not thread content). Fails with `conflict` while a turn runs or waits; an archived thread refuses `thread.send`. |
| `thread.unarchive` | `thread` | `thread`. Restores an archived thread back to active status and emits `thread.updated`. |
| `thread.delete` | `thread` | `{}`. Permanently removes a thread and its turns, approvals, and events, ending any idle session, deleting its managed Git worktree directory under `<homeDir>/worktrees/` if no other thread still references it, and emitting `thread.deleted`. Fails with `conflict` while a turn runs or waits. |
| `events.subscribe` | `topic`, `after` | `head` (the topic's last `seq` at subscribe time) |
| `events.unsubscribe` | `topic` | `{}` |
| `plugin.list` | — | `plugins`: every installed plugin (`id`, `name`, `version`, `description?`, `repository?`, `state`, `requested`, `granted?`, `contributes`, `providers?`, `signed`, `publisher?`, `source?`, `failure?`, `error?`). `contributes.providers` lists the providers available now; `providers` (since 0.13) lists what the manifest declares, enabled or not, as `{ id (qualified), name, icon? }`, so a client can show a disabled plugin as an agent ([06](06-client.md#agents)). |
| `core.activity` | — | `activeTurns`, `readyQueued`, `idle` (`activeTurns === 0 && readyQueued === 0`). Summarises live agent work across all workspaces (including side threads and scheduled turns) so updaters and tools can wait for idle before stopping the core (since 0.10). |
| `core.stats` | — | `memoryBytes?` (the core process's resident memory; absent where the OS cannot say), `databaseBytes` (the database with its write-ahead log), `activeTurns` (as in `core.activity`), `processes` (programs the core runs now, such as agent CLIs), `uptimeSeconds`. For the client's About page (since 0.14). |
| `core.shutdown` | `ifIdle?` | `{}`, sent before the core stops. When `ifIdle` is true and any turn is active or an unpaused queued message is ready to start, fails with `conflict` and leaves the core running (since 0.10). Otherwise running turns end as on any stop: the next start ends them as `core_restarted`. |
| `provider.list` | — | `providers`: `{ id (qualified), name, plugin, icon? }` for every available provider, read from manifests without activating anything. `icon` (since 0.11) is the manifest icon as a `data:` URL of an SVG or PNG. |
| `provider.models` | `provider` (qualified id) | `models`: `{ id, label, capabilities, options? }`. Activates the provider's plugin; an unknown provider gives `not_found`. `options` (since 0.11) lists the model's settings: `{ id, label, kind?, values: [{ value, label, description? }], default? }` ([05](05-providers.md#model-settings)). |
| `plugin.install` | Exactly one of `path` on the core's machine (a `.kkp` file, or a directory holding a `plugin.toml`, packed as `kumikit plugin pack` would, and the packed archive's SHA-256 recorded), `package`, the bytes of a `.kkp` in base64 (so a client can install on a core on another machine; limited by the 8 MiB message), and `registry { id, version?, sha256?, registry? }` (`registry`: one index URL to use instead of the core's list), fetched by the core from its registries ([10](10-distribution.md#install)); `replace?` with `path` or `package` (since 0.21, see below) | `plugin`, in state `installed`. Invalid packages and manifests fail with `invalid_params`, listing the problems; an id that is already installed fails with `conflict`; a hash, signature, pinned-key or index mismatch fails with `untrusted`; a registry that cannot be reached with `unavailable`; an id no registry lists with `not_found`. |
| `plugin.updates` | `refresh?` (revalidate the indexes now) | `updates`: `{ plugin, from, to, registry, requested, widens }` for each installed registry plugin whose registry offers a higher version. Applies nothing. |
| `plugin.update` | `plugin`, `version`, `grant?` | `plugin`. Downloads and checks the version like an install, then replaces the old one. When `requested` widens the current grant, `grant` must equal the new `requested`, otherwise `conflict` and nothing changes; `conflict` also while one of the plugin's turns runs. |
| `plugin.lock` | — | `lock`: the text of the core's `plugins.lock` ([10](10-distribution.md#lockfiles)) |
| `registry.list` | — | `registries`: `{ url, name? }` in resolution order (`name` once the index was read) |
| `registry.add` | `url` | `{}`. Appends it; `invalid_params` for a URL that is not `https`, loopback `http` or `file`. |
| `registry.remove` | `url` | `{}` |
| `registry.search` | `query?`, `refresh?` | `results`: `{ id, name, description?, kind, publisher, key, registry, repository?, version, requested? }` (core plugins only, the latest version this core can run), and `fetched` (when the indexes were read) |
| `plugin.enable` | `plugin`, `grant` | `plugin`. `grant` must equal the plugin's requested permissions (they are granted as a whole), otherwise `conflict`. Compiles the component. |
| `plugin.disable` | `plugin` | `plugin`. Cancels the plugin's running turns and unloads it. |
| `plugin.uninstall` | `plugin`, `deleteData?` | `{}`. Disables it first; deletes its kv and data directory only if `deleteData` is true. |
| `usage.summary` | `provider?` (qualified id), `days` (1–400, today included), `tzOffsetMinutes?` (the client's offset from UTC, east positive, −1080 to 1080; default 0) | `totals` (`{ inputTokens, outputTokens, cachedInputTokens, cost?, turns }`), `threads` (threads with a counted turn), `models` (`{ provider, model, …totals }`, most tokens first), `daily` (`{ date, tokens, cost? }`, the client's days, oldest first, days without usage left out). Counts the turns this core ran that reported usage, by the day they started ([03](03-kernel.md#usage)). `inputTokens` includes cached input; `cost` adds up the turns that reported one and is absent when none did. Out-of-range `days` or offset gives `invalid_params`. |

### Additions in 0.27

The core updates itself through the protocol, with capability `updates` (below,
[ADR 0053](../decisions/0053-core-and-client-release-independently.md)):
`core.update.check`, `core.update.apply` and the `core.update.progress` notification.

#### Core updates

Any client can show "update available" for any core it is connected to; only a client on
the core's computer can install it.

| Method | Params | Result |
|---|---|---|
| `core.update.check` | `channel?` (`stable` or `nightly`; default: the channel of the core's version) | `currentVersion`, `latestVersion`, `updateAvailable`, `channel`, `tag`, `publishedAt`, `notesUrl`, `notes?`, `canApply`, `reason?`, `downgrade?` (`{ allowed, reason? }`, when a nightly core checked an older stable release). Fetches and verifies the channel's signed release manifest ([10](10-distribution.md#core-updates)); `unavailable` when it cannot be fetched, `untrusted` when it does not verify. `canApply` says whether this connection may install it, and `reason` why not. |
| `core.update.apply` | `version`, `channel?`, `ifIdle?` (default true), `allowDowngrade?` | `{ version }`, sent before the core restarts. |

`core.update.apply`:

1. Is served only on local transports: the socket, the pipe, and `kumikit bridge` (so
   SSH too). A paired device over TLS gets `permission_denied` and nothing is fetched:
   replacing the core's binary over the network stays out of scope
   ([ADR 0032](../decisions/0032-ssh-remote-core-sync.md)). A core that does not replace
   its own binary gets `unsupported`: one started with `--no-self-update` (something else,
   such as a package manager, updates it), one inside an AppImage, or one whose directory
   it cannot write.
2. Refuses with `conflict` while agents are working, as `core.shutdown { ifIdle }` does,
   unless `ifIdle` is false; it checks again after downloading. One apply runs at a time.
3. Checks the channel again and refuses with `conflict` if its latest release is not
   `version`. An older `version` needs `allowDowngrade` and is refused (`conflict`) unless
   the release reads this core's data; a version that is not newer otherwise gets
   `invalid_params`.
4. Downloads and verifies the archive, replaces the core's binary and bundled plugins
   (as `kumikit update` does), replies, then stops like `core.shutdown` and starts the new
   binary detached with the same arguments. Every connection closes; clients reconnect
   to the new core as after any restart, and their next `core.hello` shows the new
   version. When a step fails the core keeps running the old version and sends
   `core.update.progress { phase: "failed" }`.

### Changes in 0.26

Plugin API 0.6 only ([ADR 0052](../decisions/0052-plugin-contracts-bus-and-plugin-calls.md)).
Removed, with what replaces them:

- `usage.limits`, `usage.refresh`, the `usage.limits` kind of the `usage` topic and
  `ProviderInfo.readsLimits`: plan limits are the `kumikit.usage@1` contract's
  (`contract:kumikit.usage@1/limits` and the `refresh` contract call).
- `Approval.questions`, `answers` on `thread.respondApproval` and `approval.resolved`, and
  the `Question` types: approvals carry a `form` and are answered with `values`. Questions
  stored by an earlier core are turned into forms when the core upgrades its database.
- The `plugin.topic` kind: plugin topics deliver `bus.message`.

### Additions in 0.25

Contracts, the event bus, JSON Schema forms and contract calls
([ADR 0052](../decisions/0052-plugin-contracts-bus-and-plugin-calls.md)): see
[Bus, forms and contract calls](#bus-forms-and-contract-calls) below.

### Additions in 0.24

Client tools and port listing ([ADR 0051](../decisions/0051-client-tools-and-webview-automation.md),
[03](03-kernel.md#client-tools)): agent tools that a client's UI plugins serve, and the
ports listening on the core's machine.

- `tool.client.register { tools }` → `{}`: replaces the tools this connection serves.
  Each `ClientTool` is `{ plugin, name, title?, description, inputSchema, effect }`:
  `plugin` a plugin id, `name` `[a-z0-9_]{1,32}`, the MCP name
  (`<plugin with _ for . and ->__<name>`) at most 64 characters, `description` 1 to 4096
  bytes, `inputSchema` a JSON Schema object of at most 64 KiB that compiles, `effect`
  `read` or `write`. At most 256 tools; a duplicate or any bad entry refuses the whole
  list with `invalid_params`. A connection starts with none and loses them when it closes.
- `client.focus { thread? }`: a client → core notification (no `id`, no answer) that the
  connection now shows `thread` in its active tab. A call to a client tool goes to the
  connection that registered it and focused the calling thread most recently. Without
  `thread` (another kind of tab) nothing changes.
- `tool.client.call { id, plugin, tool, thread, workspace, input }`: a core → client
  notification asking the connection to run one of its tools. `input` has been checked
  against the schema and, for `write` tools, approved by the user.
- `tool.client.result { id, content?, error? }` → `{}`: the answer. `content` is MCP
  content: `{ type: "text", text }` or `{ type: "image", data, mimeType }` (base64 PNG,
  JPEG, GIF or WebP, at most 5 MiB each). `error` wins over `content`. `not_found` when no
  call by that id waits for this connection (it was cancelled or timed out).
- `tool.client.cancel { id }`: a core → client notification that the call is void (its turn
  ended, or it timed out after 60 s). The client stops and does not answer.
- `proxy.listeners {}` → `{ listeners }`: the TCP ports listening on the core's machine on
  a loopback or wildcard address (`127.0.0.1`, `::1`, `0.0.0.0`, `::`), one per port,
  lowest first, at most 512. Each is `{ port, address, pid?, process? }`; the process is
  given when the core can see it. Same gate as `proxy.open`: a paired remote connection
  gets `permission_denied` while `allowRemotePorts` is false. `unsupported` where the
  platform has no way to list them.

### Additions in 0.23

Checkout context for workspace-scoped plugin calls ([ADR 0050](../decisions/0050-checkout-context-and-workspace-search.md))
and the worktree lifecycle ([03](03-kernel.md#git-worktrees)):

- Workspace-scoped `<pluginId>/<method>` calls and `command.run` accept an optional `thread`
  id alongside `workspace`. The core verifies that `thread` belongs to `workspace`
  (`not_found` if missing, `invalid_params` if in another workspace) and runs the plugin
  against `thread.worktreePath` when set, otherwise `workspace.root`.
- `workspace.git.worktreeStatus { workspace, path }` → `{ exists, branch?, defaultBranch?,
  dirtyFiles, ahead, behind, upstream?, mergedInto?, linkedThreads }`: inspects a linked
  worktree of `workspace` (returning `exists: false` with `linkedThreads` when the folder
  was removed outside Kumikit).
- `workspace.git.merge { workspace, source, target? }` → `{ commit, target }`: merges
  `source` into `target` (defaulting to the repository's default branch) in the workspace's
  main checkout with `git merge --no-ff`. Refuses when the main checkout has uncommitted
  changes (`conflict`). On merge conflict, runs `git merge --abort` so the main checkout
  stays clean and returns `conflict` with `data.conflicts` listing the conflicting paths.
- `workspace.git.worktreeRemove { workspace, path, deleteBranch? }` → `{ removed,
  branchDeleted, branchKeptReason? }`: removes a linked worktree without `--force`, refusing
  with `conflict` if it has uncommitted changes or any linked thread has a running/waiting
  turn. Clears `worktreePath` on linked threads and, when `deleteBranch` is true, deletes
  the branch with `git branch -d` (never `-D`), reporting `branchKeptReason` when the branch
  is unmerged or cannot be deleted safely.
- `workspace.git.worktreeRecreate { workspace, path }` → `{ path, git }`: recreates a
  missing managed worktree folder under `<homeDir>/worktrees/` on its recorded branch after
  running `git worktree prune`. Refuses with `conflict` if the folder already exists or
  `invalid_params` if the path is outside `<homeDir>/worktrees/` or its branch cannot be
  determined.
- `thread.update` gains optional `detachWorktree?: boolean`: when `true`, clears
  `worktreePath` on an idle thread, ends any idle provider session, and emits
  `thread.updated`.
- `ErrorData` gains optional `conflicts?: string[]`, populated on merge conflicts.

### Additions in 0.22

Remote directory browsing for opening project folders:

- `core.fs.list { path?, showHidden? }` → `{ path, parent?, home?, entries, truncated }`:
  lists subdirectories of `path` on the core's machine (defaulting to the core user's home
  directory when `path` is omitted or empty, expanding leading `~`). Entries are sorted
  case-insensitively by name (`{ name, path, isGit? }`, where `isGit` marks folders that
  contain `.git`), skip hidden directories unless `showHidden` is true, and are capped at
  500 entries (`truncated: true` when more exist). Read-only metadata only; returns
  `invalid_params` for relative paths or non-directories, `not_found` for missing paths,
  and `permission_denied` when the directory cannot be read.
- `workspace.open` expands a leading `~` to the core user's home directory before
  canonicalizing.

### Additions in 0.21

The plugin authoring loop ([ADR 0049](../decisions/0049-plugin-authoring-workflow.md)):

- `plugin.install` gains `replace?`. With `path` or `package` and `replace: true`, a
  plugin of the same id that was installed from a file (`source: "file"`) is replaced in
  place, also by the same version, as an update would replace it: refused while one of
  its turns runs, its kv and data directory kept, a pinned signing key checked. It keeps
  its grant and state when the new permissions are no wider; wider ones leave it
  disabled without a grant, waiting for `plugin.enable`. A plugin installed from a
  registry or bundled is refused with `conflict`; `replace` with `registry` is
  `invalid_params`. Without an installed plugin of that id, `replace` installs as usual.
- `plugin.logs { plugin, limit? }` → `{ lines, truncated }`: the plugin's recent log
  lines, oldest first, each `{ time, level, message }` (`level`: `trace`, `debug`,
  `info`, `warn`, `error`), with secret values replaced by `[secret]`. `limit` keeps the
  newest that many; `truncated` says older lines are missing. The lines are what the
  plugin logged, its permission denials and its failures in this core run
  ([04](04-plugin-host.md#logs)). `not_found` for a plugin that is not installed.

### Additions in 0.20

Structured questions on approvals ([ADR 0047](../decisions/0047-structured-questions-on-approvals.md)):
`Approval.questions` and `answers`. Removed in 0.26, replaced by forms.

### Additions in 0.19

- `CoreInfo` in `core.hello` gains `dataSchema?`: the schema version of the core's data
  ([03](03-kernel.md#storage)). A client compares it with a release's `dataSchema` before
  moving back to that release ([10](10-distribution.md#application-updates),
  [ADR 0046](../decisions/0046-moving-back-from-nightly-to-stable.md)). Absent from older
  cores.

### Additions in 0.18

Where programs are found ([ADR 0043](../decisions/0043-login-shell-path-and-program-paths.md)):

- `plugin.programs { plugin }` → `{ programs, searchPath }`: the plugin's
  `permissions.spawn` programs (granted, else requested), each `ProgramInfo { name, path?,
  resolved?, error? }` with the user's path for it, where it would start from now, or why
  it cannot be found; `searchPath` is the `PATH` searched. `not_found` for a plugin that
  is not installed. The first call may wait for the login shell (up to 10 s).
- `plugin.programs.set { plugin, program, path? }` → the same result after setting the
  program's path; no or an empty `path` clears it. `invalid_params` for a program not in
  the plugin's `permissions.spawn`, a relative path, a missing file, or a file not named
  after the program.
- `CoreConfigResult` gains `loginShellPath?` (true unless turned off; absent from older
  cores) and `core.config.set` accepts `loginShellPath?`, with the same rule for
  `homeDir` as the other flags.

### Additions in 0.17

Port proxies ([ADR 0042](../decisions/0042-native-browser-webview-and-local-port-proxy.md)):
a client reaches a TCP port on the core machine's loopback interface, for example a dev
server an agent started.

- `proxy.open { port }` → `{ id, port, ticket? }`. `port` is `1..=65535`; the core only
  ever dials `127.0.0.1` (then `::1`) on it. A local connection (socket, pipe, or SSH) gets
  no ticket: the port is on the machine it reaches already. A paired remote connection
  (TLS or relay) gets a `ticket` (64 hex digits) for `/proxy` tunnels, and is refused with
  `permission_denied` while `allowRemotePorts` is false. A proxy lives until
  `proxy.close` or until the connection that opened it closes; its tunnels end with it.
- `proxy.close { id }` → `{}`; `not_found` for an id this connection did not open.
- `proxy.attach { token, id, ticket }` → `{}`: only the first message of a `/proxy`
  WebSocket ([remote transport](#remote-transport)); on any other connection it gets
  `invalid_request`. Its params are never logged.
- `CoreConfigResult` gains `allowRemotePorts?` (default false) and `core.config.set`
  accepts `allowRemotePorts?`, with the same rule for `homeDir` as `allowRemoteTerminals`.

### Additions in 0.16

Kernel-owned PTY sessions for terminals
([ADR 0041](../decisions/0041-kernel-owned-pty-sessions.md)), with capability `pty`:

- `pty.list { workspace?, plugin? }` → `{ sessions }` (`PtyInfo`: `{ id, plugin, workspace,
  program, title, cols, rows, running, exitCode?, lastSeq }`), filtered to open workspaces.
- `pty.write { id, text?, bytes? }` → `{}`: writes UTF-8 `text` or standard base64 `bytes`
  (exactly one, capped at 256 KiB).
- `pty.resize { id, cols, rows }` → `{}` (`1..=1000` each).
- `pty.close { id }` → `{}`: terminates and removes the session.
- `pty:<id>` topic: `events.subscribe { topic: "pty:<id>", after }` replays retained chunks
  from the session's scrollback buffer (default 1 MiB) with `seq > after` and then streams
  live `pty.output` (`{ data }` base64 bytes) and `pty.exited` (`{ code? }`) events.
- `Permissions` gains optional `pty?: string[]`.
- `CoreConfigResult` gains `allowRemoteTerminals?` (default false) and `core.config.set`
  accepts `allowRemoteTerminals?` (leaving `homeDir` unchanged when only boolean flags are
  sent). Paired remote connections (TLS/relay) are refused all `pty.*` calls and `pty:<id>`
  subscriptions with `permission_denied` while `allowRemoteTerminals` is false; local and
  SSH connections are always allowed.

### Additions in 0.15

Plugin topics and confirmations outside a turn
([ADR 0040](../decisions/0040-core-capabilities-for-ui-facing-plugins.md)):

- Plugin topics `plugin:<id>/<name>` (core-scoped) and `plugin:<id>/<name>/<workspace>`
  (workspace-scoped) ([below](#plugin-topics)), with capability `plugin_topics`.
- `confirm.requested` notification (`{ id, plugin, summary, detail? }`) and
  `confirm.respond` request (`{ id, confirmed }` → `{}`), with capability `confirm`: a
  plugin method or `command.run` running on a connection asks that connection's user to
  confirm an action and waits for their answer ([03](03-kernel.md#confirmations)).

### Additions in 0.14

- `core.stats` (above): the core's memory, database size, active turns, processes and
  uptime.
- The `at` trigger of `thread.defer` gains `repeat?` (`QueueRepeat`: `{ cron, timeZone? }`,
  a five-field cron expression or `@daily`-style macro, read in the IANA `timeZone` or the
  core's zone). After the message fires, the core queues it again, unchanged, at the
  rule's next time after both the time it was due and now; removing the queued entry ends
  the series ([03](03-kernel.md#the-queue)). A rule that does not parse, an unknown zone or
  a rule that never matches is `invalid_params`; so is `repeat` from a plugin, which uses
  schedules instead.

### Additions in 0.13

- `InstalledPlugin` gains `providers?` (`DeclaredProvider`: `{ id, name, icon? }`), the
  providers its manifest declares whether or not the plugin is enabled. Clients use it to
  list agents in Settings → Agents ([06](06-client.md#agents)).

### Additions in 0.12

Usage statistics and plan limits ([ADR 0035](../decisions/0035-usage-statistics-and-plan-limits.md)):

- `usage.summary` (above), and the `usage` topic ([below](#usage-topic)).
- `usage.limits`, `usage.refresh` and `ProviderInfo.readsLimits` (removed in 0.26).
- The `usage` event gains `cachedInputTokens?` and `models?` (`{ model, inputTokens,
  outputTokens, cachedInputTokens?, cost? }`, the turn's usage by model; the event's
  totals are their sums).

### Additions in 0.11

Model settings and provider icons ([05](05-providers.md#model-settings),
[ADR 0033](../decisions/0033-model-settings-and-provider-icons.md)):

- `ProviderInfo` gains `icon?`; `ModelInfo` gains `options?` (`ModelOption`,
  `ModelOptionValue`).
- `thread.create` and `thread.update` accept `options?`; `Thread` gains `options?`, the
  chosen settings by id.

### Additions in 0.9

Provider switching and bounded conversation handoff ([03](03-kernel.md#thread-events),
[ADR 0029](../decisions/0029-provider-switch-and-handoff.md)):

- `thread.update` accepts `provider?` (switching the thread's provider while idle, defaulting
  `model` to the new provider's first model when omitted) and `handoff?` (`transcript`,
  default, or `summary`).
- `thread.defer { thread, input, trigger }` → `{ entry }` queues a deferred message waiting
  on `at`, `after_turn`, `after_command`, or `poll_command` ([ADR 0027](../decisions/0027-durable-queue-and-deferred-messages.md)).
- `thread.fork { thread, atTurn?, beforeTurn?, title? }` → `{ thread }` copies events up to
  `atTurn` (inclusive), strictly before `beforeTurn`, or up to the latest completed turn
  into a new thread with `forkedFrom` set, an empty queue, and a pending handoff so its
  first turn receives bounded history.
- `thread.create` accepts `parent?` and `side?` (hidden from default `thread.list` unless
  `includeSide: true`); each turn on a side thread receives unseen parent-thread context
  (capped at 24 KiB) without touching the parent's queue or running turn.
- `QueueEntry` gains `trigger?`; `MessageFrom` gains `deferred?`; `QueueRemoval` gains
  `condition_not_met`; `Thread` gains `titleSource?` (`auto`, `agent`, `user`),
  `forkedFrom?`, `parent?`, and `side?`.
- `turn.started` and `Turn` carry `provider?`, `model?` and `purpose?` (`handoff_summary`).
- `workspace.files.list { workspace, path?, query?, limit? }` → `{ files, truncated }`
  lists workspace-relative paths (worktree-aware) for `@` file mentions.
- `ThreadStatus` and `QueueHold` gain `limited`; `QueueTrigger::AfterCommand` gains
  `onlyOnFailure?`.
- New thread events: `thread.switched`, `handoff.delivered`, `commands.available`, and
  `limit.reached`.

### Methods added in 0.8

Steering a running turn ([05](05-providers.md#steering), [ADR 0028](../decisions/0028-steering-a-running-turn.md)).

| Method | Params | Result |
|---|---|---|
| `thread.steer` | `thread`, `input` (as in `thread.send`) | `status` (`accepted` or `queued`), `turn`, `entry?` (for `queued`). Sends text to the running turn's inbox when the model has `steer` and `input` has no attachments; otherwise queues it at the front (`reason: "not_steered"`). Fails with `conflict` when no turn runs or the thread is archived. |

Also in 0.8: `input.steered` (emitted when the provider takes a steered message) and `queue.added.reason` (`"not_steered"` when a steer fell back to the queue or remained unread when the turn ended) ([03](03-kernel.md#thread-events)).

### Methods added in 0.7

The thread queue ([03](03-kernel.md#the-queue), [ADR 0027](../decisions/0027-durable-queue-and-deferred-messages.md)).
Entries are queued messages: `{ id, turn, input, from? }`. Every method takes `thread`; an
entry that is not in that thread's queue gives `not_found`. Each change appends a
`queue.*` event to the thread's log.

| Method | Params | Result |
|---|---|---|
| `thread.queue.update` | `thread`, `entry`, `input` (as in `thread.send`) | `entry`: the entry after the change |
| `thread.queue.remove` | `thread`, `entry` | `{}` |
| `thread.queue.move` | `thread`, `entry`, `before?` | `{}`. Moves the entry before `before`, or to the end without it. |
| `thread.queue.sendNow` | `thread`, `entry` | `turn`, `queued`, `entry?`. An idle thread starts the entry at once (`queued: false`); while a turn runs, that turn is cancelled and the entry runs next (`queued: true`), and the rest of the queue is held. A held queue stays held. |
| `thread.queue.resume` | `thread` | `{}`. Clears the hold; an idle thread starts the first entry. |

Also in 0.7: `thread.send` returns `entry`, `thread.get` returns `queue` and `queueHold`,
`thread.cancel` holds the queue instead of dropping it, `turn.started` carries `entry`,
and the `queue.*` thread events ([03](03-kernel.md#thread-events)).

### Methods added in 0.6

| Method | Params | Result |
|---|---|---|
| `secret.set` | `name`, `value` | `{}`. Stores a secret on the core. Values are never returned, logged or included in any result. |
| `secret.delete` | `name` | `{}` |
| `secret.list` | — | `secrets`: `{ name, set, plugins }` for every name an installed plugin declares in `permissions.secrets` and every name that is set (`plugins`: the installed plugins that may read it) |
| `settings.schema` | `plugin` | `schema`: the plugin's settings JSON Schema, or `not_found` if it has none |
| `settings.get` | `plugin` | `values`: the stored values (defaults from the schema filled in). Fields marked `x-secret` are never in it. |
| `settings.set` | `plugin`, `values` | `{}`. `invalid_params` listing the problems when `values` fails the schema. |
| `command.list` | — | `commands`: `{ plugin, id, title, scope, when? }` from enabled plugins' manifests |
| `command.run` | `plugin`, `command`, `args?`, `workspace?` (required when the command's scope is `workspace`), `thread?` (optional, since 0.23; when set, acts in the thread's worktree if it has one) | `CommandResult { message?, view? }`: a line to show and/or a declarative view ([07](07-ui-plugins.md#level-1-declarative-contributions)) |
| `<pluginId>/<method>` | the method's own params; `workspace` when its scope is `workspace`; optional `thread` (since 0.23; acts in the thread's worktree when present) | the plugin's result. Only methods declared in the manifest are routed (`method_not_found` otherwise); a plugin that is not enabled gives `not_found`. |
| `plugin.workspaces` | `plugin` | `workspaces`: the workspace ids linked to the plugin (for `permissions.workspaces = "linked"`) |
| `plugin.setWorkspaces` | `plugin`, `workspaces` | `{}`. Replaces the linked set. |
| `schedule.list` | — | `schedules`: `{ plugin, key, description, cron, timeZone, enabled, missed, nextRun?, lastRun?, lastOutcome?, source }` (`source`: `manifest` or `plugin`; `lastOutcome`: `ran`, `failed`, `missed`, `skipped`) |
| `schedule.setEnabled` | `plugin`, `key`, `enabled` | `{}` |
| `schedule.delete` | `plugin`, `key` | `{}`. Manifest schedules cannot be deleted (`conflict`); pause them instead. |
| `schedule.run` | `plugin`, `key` | `{}`, once the run has started. `conflict` while its last run is still going or the plugin is not enabled with `schedules`. |
| `gateway.attach` | `token` | `{}`, then the connection carries MCP for that token's provider session ([03](03-kernel.md#tool-gateway)). Local connections only, as their first message (it needs no `core.hello`); remote ones get `permission_denied`, an unknown or void token `unauthenticated`. |

New capabilities: `secrets`, `settings`, `commands`, `schedules`, `gateway`.

`state` is `installed`, `enabled` or `disabled`. `requested` and `granted` are
`Permissions { spawn, network, files, secrets, tools, client, workspaces, schedules, limits? }`
(`client`: the client operations of [04](04-plugin-host.md#permissions); `workspaces`:
`none`, `linked` or `all`; `schedules`: a boolean), with `files` one of
`none`, `read_workspace`, `workspace` and `limits { memoryMb, callTimeoutS }` present only
when raised above the defaults. `failure { message, retryInSeconds? }` describes the last
trap or limit breach; `retryInSeconds` is present while the plugin is in backoff. `signed`
is true when the package's signature was verified. `publisher { key, registry? }` gives
the signing key's id and, for registry installs, the registry; `source` is `registry`,
`file` or `bundled`. `error` says why an installed package cannot be loaded (for example,
its files were removed).

### Notifications

| Notification | Params |
|---|---|
| `events.event` | One event on a subscribed topic (below) |
| `core.pluginsChanged` | `plugins`, as in `core.hello` |
| `core.update.progress` | `{ phase, version, message? }` — a `core.update.apply` is `downloading`, `installing` or `restarting`, or `failed` (with `message`); sent to every connection after `core.hello` (since 0.27) |
| `confirm.requested` | `{ id, plugin, summary, detail? }` — a running plugin method or command asks the user to confirm an action (since 0.15) |
| `tool.client.call` | `{ id, plugin, tool, thread, workspace, input }` — run one of this connection's client tools and answer with `tool.client.result` (since 0.24) |
| `tool.client.cancel` | `{ id }` — that call is void; do not answer it (since 0.24) |

One notification goes the other way, from client to core: `client.focus { thread? }`, the
thread the client's active tab shows (since 0.24). A client sends it only after
`core.hello`.

### Errors

Errors are JSON-RPC error objects with a stable `data.code` string, so clients can react
without parsing messages:

| JSON-RPC code | `data.code` | Meaning |
|---|---|---|
| -32700 | `parse_error` | The line is not JSON |
| -32600 | `invalid_request` | Not a JSON-RPC 2.0 request (including batches) |
| -32601 | `method_not_found` | No such method |
| -32602 | `invalid_params` | Params do not match the method |
| -32000 | `not_found` | A referenced workspace, thread, turn or approval does not exist |
| -32000 | `permission_denied` | The caller or plugin lacks a permission |
| -32000 | `unsupported` | Known but not available on this core (for example a reserved topic) |
| -32000 | `conflict` | The request contradicts current state (approval already resolved, archived thread) |
| -32000 | `handshake_required` | A method was called before `core.hello` |
| -32000 | `unauthenticated` | A remote connection did not authenticate, or its code or token was refused |
| -32000 | `protocol_mismatch` | The client's protocol version cannot be served |
| -32000 | `plugin_failed` | A plugin or provider failed while handling the request |
| -32000 | `untrusted` | A package failed verification: hash, signature, pinned key, or its manifest differs from the registry's entry |
| -32000 | `unavailable` | A registry could not be reached or answered badly |
| -32000 | `internal` | A bug or an I/O failure in the core |

New codes are a minor change; clients treat an unknown `data.code` like `internal`.

## Events

Threads are event-sourced: the core appends every change to a thread as an event with a
per-thread sequence number. Clients read state by subscribing.

```jsonc
// → subscribe from a cursor (0 = from the start)
{ "id": 7, "method": "events.subscribe",
  "params": { "topic": "thread:01J…", "after": 1042 } }

// ← notifications
{ "method": "events.event",
  "params": { "topic": "thread:01J…", "seq": 1043, "time": "2026-11-15T10:00:00Z",
              "kind": "text.delta", "data": { "turn": "t3", "text": "Looking at…" } } }
```

Topics: `thread:<id>`, `workspace:<id>`, `usage` and `plugin:<id>/<name>[/<workspace>]`
are defined. `core` (plugins, status) and `approvals` (all pending approvals on this core)
are reserved: subscribing to them fails with `unsupported` until their delivery rules are
specified.

### Workspace topic

`workspace:<id>` tells a client about changes to a workspace's threads, so a sidebar can
show every thread's status without subscribing to each thread:

| Kind | Data |
|---|---|
| `thread.created` | `thread` |
| `thread.updated` | `thread` (its status or title changed; text and tool events do not count) |
| `thread.archived` | `thread` |
| `thread.deleted` | `thread` |

- The topic has no log: `after` must be 0 (otherwise `invalid_params`), `head` is 0, and
  only changes after the subscription follow. They arrive as `events.event` notifications
  whose `seq` counts from 1 within the subscription; it is not a cursor and is not kept.
- A client subscribes first, then calls `thread.list`, and keeps whichever copy of a
  thread has the later `updated`, so nothing is missed between the two calls.
- An unknown workspace gives `not_found`.

### Usage topic

`usage` (since 0.12) tells a client that the core's usage data changed, so a usage meter
can follow it without polling:

| Kind | Data |
|---|---|
| `usage.recorded` | `{ provider, thread }`: a turn added token usage; refetch `usage.summary` if it is shown |

- Like the workspace topic it has no log: `after` must be 0, `head` is 0, and `seq`
  counts from 1 within the subscription.
- Plan limits are on the `contract:kumikit.usage@1/limits` bus topic
  ([Bus, forms and contract calls](#bus-forms-and-contract-calls)).

### Plugin topics

`plugin:<id>/<name>` (core-scoped) and `plugin:<id>/<name>/<workspace>` (workspace-scoped)
carry live JSON events published by an enabled core plugin (since 0.15;
[ADR 0040](../decisions/0040-core-capabilities-for-ui-facing-plugins.md)). They are bus
topics: every event is a `bus.message` ([Bus, forms and contract calls](#bus-forms-and-contract-calls)).

- Every topic must be declared under `[contributes] topics` in the plugin's manifest;
  subscribing to an undeclared topic or disabled plugin fails with `not_found`, and a
  scope mismatch (a workspace on a `core` topic, or none on a `workspace` topic) fails
  with `invalid_params`.
- Like workspace and usage topics, plugin topics have no log: `after` must be 0
  (otherwise `invalid_params`), `head` is 0, and `seq` counts from 1 within the
  subscription. Retained values are replayed first.
- Workspace-scoped topics deliver only events published for that workspace; an unknown
  workspace gives `not_found`.

The rules below are for thread topics.

Delivery rules:
- The `events.subscribe` result is sent before any `events.event` for that topic.
- A connection has at most one subscription per topic; subscribing again replaces it.
  `events.unsubscribe { topic }` ends it, and closing the connection ends all of them.
- `seq` starts at 1 for each thread; `after: 0` replays from the start.
- Events after the cursor are replayed, then live events follow, with no gap or duplicate.
- A reconnecting client resubscribes with the last `seq` it saw.
- `text.delta` events may be coalesced for a slow client; other kinds never are.
- The log is the record: there is no separate "current state" API that can disagree with it.
  `thread.get` returns a snapshot computed from the log plus the `seq` it reflects.

Event kinds are listed in [03-kernel.md](03-kernel.md#thread-events).

## Bus, forms and contract calls

> **Since protocol 0.25 ([ADR 0052](../decisions/0052-plugin-contracts-bus-and-plugin-calls.md)).**

**Bus topics.** Clients subscribe with `events.subscribe { topic, after: 0 }` to:

- `plugin:<plugin id>/<name>[/<workspace>]` ([plugin topics](#plugin-topics));
- `contract:<contract id>/<name>[/<workspace>]`, for example
  `contract:kumikit.usage@1/limits`.

Every message arrives as one kind:

| Kind | Data |
|---|---|
| `bus.message` | `{ publisher, kind, key?, data, retained? }`: `publisher` is the plugin id the core stamped, `kind` the plugin's event kind, `key` the retained key (with the publisher's prefix), `data` the JSON payload |

- Retained values come first, with `retained: true`, then live messages. Like other
  topics without a log, `after` must be 0 and `seq` counts within the subscription.
- `kernel:` topics are for plugins only; subscribing to one gives `permission_denied`.
- Subscribing to a topic no enabled plugin declares gives `not_found`; a scope mismatch
  gives `invalid_params`.

**Forms on approvals and confirmations.** A form is a JSON Schema subset
([03](03-kernel.md#forms)); values are an object keyed by field.

- `Approval` gains optional `form`. `thread.respondApproval` gains optional `values`,
  required with `allow` on an approval with a form, refused otherwise and with
  `allow_always`. `approval.resolved` gains optional `values`.
- `confirm.requested` gains optional `form`; `confirm.respond` gains optional
  `values`, required with `confirmed: true` when there is a form.

**Contract calls.** A client calls a contract method as a plugin method named
`<plugin id>/<contract id>/<method>`, for example
`kumikit.usage/kumikit.usage@1/refresh { provider }`. `plugin.list` gains `contracts`:
`{ provides: [{ id, topics, methods }], uses }` for each plugin.

**New methods and fields.**

| Method | Params | Result |
|---|---|---|
| `thread.events` | `thread`, `after`, `limit?` (default and maximum 200) | `events`: the thread's events with `seq > after`, oldest first |
| `thread.suggestTitle` | `thread`, `title` | `updated`: false when the user has renamed the thread. Sets `titleSource: "agent"`. |

- `ProviderInfo` gains `backend?`: the plugin that serves a delegated provider.

## Schema

`web/protocol/protocol.schema.json` describes every message as JSON Schema 2020-12
([ADR 0054](../decisions/0054-json-schema-for-the-protocol.md)). It is generated from
`kumikit-protocol` with the TypeScript, never edited by hand, and each release attaches it
as `kumikit-protocol-<tag>.schema.json` ([10](10-distribution.md#release-assets)).

- `$defs` holds every type, with the same names as the Rust and TypeScript types and
  their doc comments as descriptions.
- The root schema accepts any message on the wire: `RequestMessage` (one shape per method,
  `params` typed by `method`), `NotificationMessage` (one per notification),
  `SuccessResponse` and `ErrorResponse`.
- `x-methods` maps each method name to its `params`, `result` and `description`;
  `x-notifications` maps each notification to its `params`. A response does not name its
  method, so a client finds the result type through the request it sent.
- `x-protocolVersion` is the `MAJOR.MINOR` the schema describes.
- Fields are described as a reader accepts them: fields with a default are optional, and
  unknown fields are allowed, since both sides ignore fields they do not know.

Every recorded fixture is validated against the schema, so the schema, the Rust types and
real traffic agree. Clients can test against a real core with the conformance kit
([06](06-client.md#alternative-clients)).

## Versioning

- The method table and event kinds are versioned together as the protocol version.
- Adding a method, an optional field or an event kind is a minor change.
- Removing or changing anything is a major change and needs an ADR.
- Before 1.0 the major version stays 0: a removal or change, with its ADR, bumps the
  minor version, and there is no deprecation period (as in 0.26).
- Contract tests in `kumikit-protocol` replay recorded message fixtures; a change that
  breaks a fixture is a breaking change.
