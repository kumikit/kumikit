# 10 — Distribution

## Preinstalled plugins

Kumikit ships with as little as works out of the box. Each preinstalled plugin can be
disabled; the UI kernel works (with an empty state) without any of them.

| Plugin | Side | Why it is preinstalled |
|---|---|---|
| `kumikit.provider-acp` | core | Runs any ACP agent from a manifest; gives a working agent with no code. Shipped in `core-plugins/` with desktop installers and CLI archives (below). |
| `kumikit.threads` | core | Agent tools for wake-ups, thread coordination, queues, and title suggestions via the MCP tool gateway. Shipped in `core-plugins/` alongside `provider-acp` and enabled by default across all workspaces ([ADR 0038](../decisions/0038-spawned-threads-ux-and-defaults.md)). |
| `kumikit.plugin-dev` | core | One read-only agent tool, `plugin_guide(topic?)`, with the plugin authoring guides matched to the core's version ([Authoring](#authoring)). Shipped in `core-plugins/` and enabled by default: it asks for no permissions. |
| `kumikit.ui-chat` | client | Transcript and composer |
| `kumikit.ui-settings` | client | Settings pages for the kernel and declarative plugin settings |
| `kumikit.ui-usage` | client | Thread header plan-limit meter and Agent usage dialog (statistics, heatmap, refresh) |

Bundled themes live in `themes/*.json` as plain resource files, not plugins ([08](08-themes.md)).

### Bundled core plugins

`kumikit serve --bundled-plugins <dir>` keeps the core plugins shipped with a distribution
in sync. Desktop installers pass their bundled `core-plugins/` directory when starting the
local core; standalone CLI archives (`kumikit-v*-<target>.tar.gz`/`.zip`) and SSH remote
sync also ship `core-plugins/` alongside the `kumikit` binary. When `--bundled-plugins` is
omitted (and `--no-bundled-plugins` is not passed), `kumikit serve` checks
`<exe dir>/core-plugins` and `<exe dir>/../share/kumikit/core-plugins` automatically. At
start the core checks every `.kkp` in the directory:

- If the plugin is not installed, it installs it with `source = bundled` and enables it
  automatically when its requested permissions stay inside Kumikit itself: no `spawn`,
  `network`, `files`, `secrets`, `tools` or `schedules`, and only client operations on
  Kumikit's own threads and workspaces (an allow-list that leaves out `approvals.respond`).
  Any other stays installed until the user grants it ([ADR 0038](../decisions/0038-spawned-threads-ux-and-defaults.md)).
  Bundled core plugins can be disabled (their disabled state persists across restarts and
  upgrades), rather than permanently removed, matching bundled client plugins.
- If the plugin is already installed from the bundle (`source = bundled`) and its version
  or package hash differs from the bundled `.kkp`, or its installed copy failed to load,
  the bundled package replaces it at start like an update ([Updates](#updates)): if it is
  eligible for automatic enabling and the user did not disable it, it keeps or receives
  its grant and is enabled; otherwise it keeps its grant and state if it asks for no more,
  or installs without a grant and waits, disabled, until the user grants the new
  permissions.
- A copy the user installed from elsewhere (`file` or a registry) is left alone.

The core names no plugin: the directory decides. Pass `--no-bundled-plugins` to disable
auto-discovery.

### Starter pack

On a client's first run, a welcome screen offers the registry's **starter pack**: common
plugins (agent providers, git, a bot) listed in the registry's `starter` list.

- Nothing is fetched until the user chooses "Browse the starter pack"; the screen says that
  this contacts the registry and names its host. "Not now" is remembered, and the screen is
  reachable later from the palette.
- Each entry shows its publisher, description and permissions and has its own Install
  button, which goes through the normal permission dialog. Nothing is preselected and there
  is no "install all": nothing is installed without the user choosing it.
- The list is registry data; the UI kernel names no plugin. The browser client shows only
  core plugins (it cannot install UI plugins).

## Desktop installers

| Platform | Installers |
|---|---|
| Linux | `.deb`, `.rpm`, and an AppImage that runs on glibc 2.35 or newer (built on Ubuntu 22.04) |
| macOS | `.dmg` |
| Windows | NSIS `.exe`, with the WebView2 bootstrapper |

The AppImage carries WebKitGTK and GTK, so it is larger than the other installers and
outside the installer budget ([00](00-overview.md#footprint-budgets)). It uses the host's
Wayland and EGL libraries rather than bundled ones, which do not work with current Mesa. It
starts on X11 (or Xwayland) by default; `GDK_BACKEND=wayland` selects GTK's Wayland backend.
Running the AppImage with no arguments (or `--safe`) opens the desktop app; passing any
other arguments (such as `--help`, `serve`, `plugin`, or `update`) forwards directly to the
bundled `kumikit` CLI without loading GTK or WebKit libraries, and `update` replaces the
AppImage file itself.

Every package carries the release's version, so package managers order them like
[Kumikit versions](#application-updates): the release workflow gives the Tauri build the
tag's version (`scripts/package-version.mjs`). A pre-release follows `~` in Linux packages,
which `dpkg` and `rpm` sort before the release: `0.2.0~nightly.20261205` is older than
`0.2.0` (a `-` would start a Debian revision and sort after it). The Windows installer's
numeric version fields hold `X.Y.Z` only.

## Package format

`<id>-<version>.kkp`: a tar.zst archive with `plugin.toml`, the component or UI bundle,
assets (such as provider icons referenced by `contributes.providers[].icon`: `.svg` or
`.png`, at most 32 KiB) and, when signed, a `SIGNATURE` file ([04](04-plugin-host.md#signatures)): ed25519
over the list of the other files' SHA-256 hashes, made with the publisher's key
([ADR 0018](../decisions/0018-package-signing-and-registry.md)).

### Publisher keys

- `kumikit plugin keygen [--out <file>] [--force]` makes a key pair. The private key is a
  PKCS#8 file (PEM, `-----BEGIN PRIVATE KEY-----`) with mode 0600, by default in
  `<user config dir>/kumikit/keys/` (Linux `$XDG_CONFIG_HOME/kumikit/keys`, macOS
  `~/Library/Application Support/dev.kumikit/keys`, Windows `%APPDATA%\kumikit\keys`). It
  prints only the public key id (`ed25519:` and the key in base64url). `--out` inside a git
  work tree is refused unless `--force` is given.
- Signing reads the private key from `--key <file>` or from the `KUMIKIT_SIGNING_KEY`
  environment variable (the PEM text, for a CI secret). On Unix a key file readable by
  group or others is refused. Key material is never printed or logged.
- `kumikit plugin pack <dir> [-o <file.kkp>] [--key <file>]` packs, and signs with
  `--key`. `kumikit plugin sign <file.kkp> --key <file>` adds or replaces the signature of
  an existing package. `kumikit plugin verify <file.kkp> [--key <id>]` prints who signed it
  or that it is not signed, and fails on a bad signature or another key than `--key`.

## Registry

A registry is a git repository of plugin descriptions, and the `index.json` its CI builds
from them. The official one is `github.com/kumikit/registry`, whose index is served at
`https://kumikit.github.io/registry/index.json`.

```
publishers/<publisher>.toml       # the publisher's key and who may change its files
plugins/<publisher>/<name>.toml   # one plugin: metadata and versions
starter.toml                      # ids offered on the first-run screen
allow-confusable.toml             # reviewed exceptions to the confusable-id check
```

```toml
# publishers/acme.toml
name = "Acme"
key = "ed25519:Hx3k…"
github = ["acme-bot", "jane"]     # GitHub logins that may change this publisher's files
early = true                      # accepted before 1.0 (ADR 0020)
```

```toml
# plugins/acme/probe.toml
id = "acme.probe"
name = "Probe"
description = "…"
repository = "https://github.com/acme/kumikit-probe"
license = "MIT"
kind = ["provider"]

[[versions]]
version = "0.1.0"
url = "https://github.com/acme/kumikit-probe/releases/download/v0.1.0/acme.probe-0.1.0.kkp"
sha256 = "…"
api = "^0.1"                                   # copied from the manifest
permissions = { spawn = ["fake-acp-agent"] }   # copied from the manifest (core plugins)
yanked = false
```

- UI plugins and themes copy `[ui] network`, `isolation` and `requires.core` instead of
  `permissions`, and `webview`, `ports` and `automate` when true, and the names of their
  `[[contributes.tools]]` as `tools` (sorted), so a client can show them before download.
- **Index.** On its default branch the registry's CI builds `index.json` (`format`, `name`,
  `generated`, `starter`, `publishers` with their keys, `plugins` with their versions) and
  publishes it. Clients read only the index; they never clone the repository.
- **Publishing** is a pull request. CI (`kumikit-registry check`) downloads each new
  version and checks its SHA-256, that it is signed by the publisher's key, its manifest
  (the same validation as install), that the copied fields equal the manifest, that the id
  starts with the publisher's name, that the publisher key did not change, that no
  published version was changed or removed (a version can only be marked `yanked`), that
  the author of the pull request is in the publisher's `github` list, and that a new id is
  not confusingly close to an existing one. Reserved publishers: `kumikit`, `test`, `local`.
- **Confusable ids.** Ids are ASCII, so the check compares skeletons: lowercase, `-`
  removed, `0→o 1→l i→l 5→s rn→m vv→w`. A new id is refused if its skeleton equals an
  existing one's, if it is one edit away from an existing id of 5 or more characters, or
  if its publisher is confusable with a reserved one. Exceptions are listed in
  `allow-confusable.toml`, so a maintainer reviews them.
- **Before 1.0** the official registry accepts only publishers marked `early`
  ([ADR 0020](../decisions/0020-interface-freeze-after-m5.md)). Anyone can run their own.

### Fetching

- A registry is a URL to an index: `https://…` (verified with the operating system's
  trusted certificates), `http://` only for a loopback host (`127.0.0.1`, `::1`,
  `localhost`), or `file:` for a mirror on the same machine. Redirects are followed up to
  5 times and only to `https` (or loopback `http` from loopback). Limits: index 16 MiB,
  package 64 MiB, 10 s to connect, 30 s per request.
- **When.** Only when the user browses or searches the registry, installs or updates from
  it, imports a lockfile from it, or checks for updates. Nothing at startup, first run,
  connect or in the background; there are no periodic checks. A search reuses a cached
  index younger than 10 minutes; installing and checking for updates revalidate it
  (`If-None-Match`).
- **Who.** Each side fetches what it installs: a core fetches core plugins (a remote core
  downloads on its own machine), the desktop app's shell fetches UI plugins.
- **Cache:** `<core data>/registry-cache/` and `<client data>/registry-cache/` (the index
  and its ETag, named by the SHA-256 of the URL).
- **Several registries.** Each core and each client keeps an ordered list
  (`<core data>/registries.toml`, `<client data>/registries.toml`), by default the
  official one. `KUMIKIT_DEFAULT_REGISTRY` replaces the default (tests, development). An id
  resolves to the first registry that lists it, and search shows which registry each
  result comes from. A plugin is updated only from the registry it was installed from.
- Installing from a local `.kkp` file works offline.

## Install

```sh
kumikit plugin add acme.probe[@0.1.0] [--registry <url>] [--yes]   # from a registry
kumikit plugin add ./my-plugin-0.1.0.kkp [--replace] [--yes]       # a local file
kumikit plugin add ./my-plugin/ [--replace] [--yes]                # a plugin folder
kumikit plugin check ./my-plugin/
kumikit plugin logs <id> [-n <lines>]
kumikit plugin search <words>
kumikit plugin update [<id>] [--yes] [--allow-wider]
kumikit plugin registry list | add <url> | remove <url>
kumikit plugin lock export [-o <file>] | import <file> [--yes]
kumikit plugin list | remove <id> [--yes] [--keep-data]
```

The argument of `add` is a package or folder when it names an existing path or ends in
`.kkp`, and an id otherwise. The desktop plugin manager, and Settings → Agents for agents
([06](06-client.md#agents)), do the same through the protocol
(`plugin.install` with `registry`, `path` or `package`) for core plugins, and through the
shell's client plugin store for UI plugins ([06](06-client.md#shell-rust-kumikit-shell)).

Install steps:

1. Resolve the id in the registry: the latest version that is not yanked and whose `api`
   this Kumikit satisfies, or the version asked for.
2. Download, and check the SHA-256 against the index (and against the lockfile, when
   importing one).
3. Unpack into a staging directory, defensively ([04](04-plugin-host.md#package-contents)).
4. Check the signature against the registry's publisher key, and against the key pinned
   for this id if one is installed. A registry package must be signed.
5. Validate the manifest, and check that its id, version, `api` and permissions equal the
   index's copy.
6. Show the name, publisher, key id, registry, repository and permissions in plain words.
7. Install (move into place, record the hash, key and source); enable only after the user
   grants the permissions.

A failure in steps 2–5 installs nothing and is reported as untrusted
([02](02-protocol.md#errors)).

### Local packages

- `kumikit plugin add <file.kkp|folder> [--replace] [--yes]`, `kumikit plugin list`,
  `kumikit plugin remove <id> [--yes] [--keep-data]`, `kumikit plugin pack`, `kumikit
  plugin check` and `kumikit plugin logs`. All take `--socket` and `--data-dir`.
- The commands talk to the running core through `plugin.*`. When no core runs, they open
  the data directory themselves (holding its lock) and do the same work.
- `add` unpacks and validates the package, then prints the plugin's name, publisher,
  repository and permissions in plain words. A signed file shows "signed by key ed25519:…,
  not checked against a registry", and that key is pinned. An unsigned one shows that the
  package is not signed, so its publisher cannot be verified. It asks before granting the
  permissions and enabling the plugin; `--yes` grants without asking. Without a terminal
  and without `--yes`, the plugin stays installed but not enabled.
- `remove` asks before deleting the plugin's data; `--keep-data` keeps it.
- The CLI talks to the core on its own machine. To install on another machine, run it
  there (for example `ssh devbox kumikit plugin add <id>`), or use the desktop app, which
  installs on any core it is connected to (by registry id, or by uploading the package with
  `plugin.install { package }`).
- The SHA-256 of the package is recorded for the lockfile. Adding an id that is already
  installed fails; use `update`. Adding the same version of a plugin that is installed but
  not enabled asks again for the grant.

The authoring loop ([ADR 0049](../decisions/0049-plugin-authoring-workflow.md)):

- `add` takes a plugin folder (with a `plugin.toml`) as well as a `.kkp`; a folder is
  packed first, unsigned, exactly as `pack` would.
- `add --replace` replaces a plugin installed earlier from a file or folder, also by the
  same version (`plugin.install { replace }`, [02](02-protocol.md#additions-in-021)). Its
  kv store and data directory are kept, and a pinned signing key is checked as for an
  update. If the new build asks for no more permissions, the plugin keeps its grant and
  stays enabled; if it asks for more, they are shown and granted as on a first install
  (`--yes`, or a yes on a terminal), and until then the plugin stays disabled. A plugin
  from a registry (use `update`) or bundled with Kumikit is never replaced this way.
- A UI plugin (`kind = ["ui"]`) given to `add` goes to this computer's client plugin
  store, `<client data>/ui-plugins/` (`KUMIKIT_CLIENT_DATA_DIR` overrides it), not to the
  core: the same store and checks the desktop app uses ([06](06-client.md#shell-rust-kumikit-shell)).
  `--replace` works as for core plugins; a UI plugin bundled with the app
  (`KUMIKIT_BUNDLED_UI_PLUGINS`, or the app's `ui-plugins/` found next to the `kumikit`
  binary) or one from a registry is never replaced. `add` never trusts inline code: the
  app asks for trust before it runs. The app then picks up the new files with **Reload**.
- `check <folder>` reports every problem `pack` and install would find, all at once: the
  manifest (core or UI) against its JSON Schema and rules, the plugin API it targets, the files it names
  (component, icons, entry, settings schema, which must describe an object) and the
  package layout. It exits non-zero when there is any. It reads only the folder.
- `logs <id> [-n <lines>]` prints the plugin's recent log lines from the running core
  (`plugin.logs`; [04](04-plugin-host.md#logs)). They are kept in memory, so it needs a
  running core.
- **Local-only ids.** A plugin meant only for this computer uses the `local` publisher,
  `local.<name>`, and needs no signing key. No registry accepts `local.` ids (a reserved
  publisher, [below](#registry)), so one can never collide with a published plugin;
  `add` and `check` say so.

### Authoring

```sh
kumikit plugin init <kind> <name> [--id <publisher>.<name>] [--dir <dir>]
kumikit plugin docs [<topic>]
kumikit plugin skill [--out <dir>] [--force]
kumikit plugin registry-entry <file.kkp> --url <url> [--out <registry>] [--github <login>]… [--publisher-name <name>] [--early]
```

These commands help a person or a coding agent write a plugin
([ADR 0049](../decisions/0049-plugin-authoring-workflow.md)). They read only what the
`kumikit` binary carries and local files; none talks to a core or the network. What they
carry is embedded at build time by `kumikit-authoring`: the guides in
`docs/plugin-authoring/`, the templates in `templates/`, the manifest JSON Schemas
(`sdk/schema/`), the newest UI SDK API snapshot (`web/sdk/api/`: slots and tokens), the UI
SDK's TypeScript API, and the WIT packages the Rust SDK crates carry. So the guidance always
matches the installed Kumikit's SDKs and interfaces; guides name versions through
placeholders filled in at build time.

- `init` makes a project from a template: `provider-acp` (a manifest-only provider for
  an ACP agent), `core-rust` (a Rust provider), `ui-panel` (a sandboxed Svelte panel) or
  `core-and-ui` (a Rust core plugin with methods, topics and workspace files, plus a panel
  that requires it). `<name>` (lowercase letters, digits and dashes, starting with a
  letter) names the folder (default `./<name>`), the crate and the npm package; the id
  defaults to `local.<name>`. Each template's `kumikit-template.toml` lists the literal
  strings `init` replaces in every text file, in one pass, longest first, and the
  project's packages. The folder must not exist or must be empty. The project depends on
  the published `0.x` SDKs only and gets an `AGENTS.md` with its build, `check`, `add
  --replace`, Reload, `logs` and publishing steps.
- `docs` prints a topic: `overview`, `core-rust`, `provider-acp`, `tool-plugin`,
  `ui-panel`, `ui-inline`, `manifest-core`, `manifest-ui`, `wit`, `ui-sdk`, `tokens`,
  `local-dev`, `publish`. A topic is its guide followed by the sources it covers
  (`manifest-core` and `manifest-ui` their JSON Schemas, `ui-sdk` the slots, `tokens` the
  tokens, `wit` the list of current packages, `overview` the templates). Also
  `wit/<package>[@<version>]`, `ui-sdk/panel`, `ui-sdk/index` and `schema/<name>` print
  one source. Without a topic it lists them; an unknown topic fails.
- `skill` prints the same guidance as a standard agent skill (`SKILL.md`, name
  `kumikit-plugins`) that points at `kumikit plugin docs`, for agents used outside
  Kumikit. With `--out <dir>` it writes `<dir>/kumikit-plugins/SKILL.md`, refusing to
  replace one without `--force`. Nothing writes a skill unless asked.
- `registry-entry` writes the files a [registry](#registry) pull request needs for a
  signed package: `publishers/<publisher>.toml` (the package's key, `--github` logins,
  `--publisher-name`, `--early`) and `plugins/<publisher>/<name>.toml` (the manifest's
  name, description, repository, license and kind, and a `[[versions]]` entry with the
  URL, the package's SHA-256 and the fields the registry copies from the manifest). In an
  existing checkout (`--out`, default the current directory) it adds the version to the
  plugin file and logins to the publisher file. It refuses an unsigned package, a `local`
  or `test` id, a URL that is not `https` (or `http` on a loopback host), a version the
  plugin file already has, and a key other than the publisher file's. The files are read
  back as the registry's checker reads them before anything is written.
- **For agents inside Kumikit**, the bundled core plugin `kumikit.plugin-dev` serves the
  same text through the [tool gateway](03-kernel.md#tool-gateway) as one tool,
  `plugin_guide` (MCP name `kumikit_plugin_dev__plugin_guide`), with an optional `topic`
  argument and a one-line description, so it costs little in every session's
  `tools/list`. It is a `read` tool, so it runs without an approval in a running turn.
  Without a topic it answers the `overview` (the templates, the topics and the `kumikit
  plugin` commands); with one, what `kumikit plugin docs <topic>` prints; an unknown
  topic is an error that lists the topics. It asks for no permissions and calls no host
  import, so bundled seeding enables it; the user can turn it off in Settings → Plugins,
  and agents see it only when their provider is granted `tools`. It embeds the guides of
  the Kumikit it was built with, so a remote core answers for its own version. `check`
  stays in the CLI, so the plugin needs no file access.
- CI keeps this true: unit tests check that every topic resolves with no placeholder
  left, that embedded versions equal the SDK crates' and `@kumikit/ui-sdk`'s, that the
  templates depend on those versions and name the current plugin API and real tokens;
  `scripts/check-docs.sh` checks that every topic has a guide; and
  `scripts/check-templates.sh` runs `init`, `check`, the project's `build.sh` (build and
  pack, signed) and install for every template kind.

### Remote access commands

- `kumikit serve --listen <host[:port]> [--tls-cert <pem> --tls-key <pem>] [--web <dir>]`
  turns on the remote transport for that run, and with `--web` serves the browser client
  ([02](02-protocol.md#remote-transport), [06](06-client.md#browser-client)).
- `kumikit pair [--json]` prints a pairing code, its expiry, the certificate fingerprint and
  the URL (`--json`: the `auth.pairing.create` result). It needs a running core with
  remote access on.
- `kumikit devices list` and `kumikit devices revoke <id>` manage paired devices, through
  the running core or, when none runs, on the data directory.
- `kumikit bridge [--start [--bundled-plugins <dir>] [--exit-when-idle-ms <ms>]
  [--no-self-update]]` copies JSON-RPC lines between stdin/stdout and the local core;
  clients run it locally and over SSH. `--start` starts `kumikit serve` detached first
  when no core is running, passing those options on
  ([02](02-protocol.md#starting-a-core)).

All take `--socket` (and `devices` and `bridge` take `--data-dir`).

### Remote installation

`kumikit remote` installs a core on another machine over the system `ssh`
([ADR 0032](../decisions/0032-ssh-remote-core-sync.md),
[ADR 0053](../decisions/0053-core-and-client-release-independently.md)). The desktop app's
**Cores** view runs the same commands through its bundled `kumikit`.

- `kumikit remote probe <destination> [--json]` runs one `uname -s`, `uname -m` and
  `kumikit --version` over `ssh` and reports the host's OS, architecture, release target,
  the `kumikit` it found (on `PATH` or in `$HOME/.local/bin`) and its version, and a
  status: `match`, `missing`, `mismatch` (another version than this `kumikit`) or
  `unsupported` (no release for that platform).
- `kumikit remote install <destination> [--version <v>] [--bridge-command <cmd>] [--force]
  [--wait-idle] [--cache-dir <dir>] [--json]` installs this `kumikit`'s version (or
  `--version`). It downloads the release for the host's target **on this machine** and
  checks its signature and hash, as `kumikit update` does, so the host needs no internet
  access. If a `kumikit` is already there, it stops the running core through
  `--bridge-command` (default `<found kumikit> bridge`; `--start` is dropped so stopping
  never starts one) behind the idle gate of `core.shutdown { ifIdle }`: it refuses while
  agents work, waits with `--wait-idle`, stops anyway with `--force`. Then it streams the
  archive over `ssh` stdin into `$HOME/.local/bin/kumikit` (bundled plugins into
  `$HOME/.local/share/kumikit/core-plugins/`) and starts the core with
  `$HOME/.local/bin/kumikit bridge --start`. `--cache-dir` keeps verified archives, to
  install on several hosts with one download.

`ssh` runs with `-T -o BatchMode=yes` (it never prompts), and `KUMIKIT_SSH` picks another
`ssh` program. A destination that is empty, holds spaces or starts with `-` is refused.
The remote scripts run under `sh -c` with no single quotes or globs inside, so they work
with any login shell.

With `--json`, stdout holds exactly one JSON line, the result or
`{"error":{"code":"…","message":"…"}}`, and progress goes to stderr. Error codes:
`invalid`, `unreachable`, `unsupported`, `unavailable` (no release), `untrusted` (failed
verification), `busy` (agents are working) and `internal`. The command fails on an error.

## Updates

- Updates are proposed, never applied silently. `kumikit plugin update` and the plugin
  manager's "Check for updates" list installed registry plugins whose registry has a
  higher version that is not yanked and that this Kumikit can run; never a lower one.
- An update is downloaded and checked like an install, then replaces the old version.
  If its permissions are no wider, the plugin keeps its state (and gets the new, possibly
  narrower, set). Wider permissions (a new program, host or secret, more file access,
  tools, raised limits) are shown and must be granted first; until then the plugin stays
  on the old version. An update fails while one of the plugin's turns is running.
- `--yes` applies updates that do not widen permissions; widening needs an interactive yes
  or `--allow-wider`.
- For UI plugins, wider means new network hosts, a new `webview`, `ports` or `automate`
  grant, or a change from a sandboxed panel to an inline module (which needs trust
  again). New client tools are not wider: they run code the user already trusted, and
  each `write` call needs approval ([ADR 0051](../decisions/0051-client-tools-and-webview-automation.md)).

## Lockfiles

- Each core keeps `plugins.lock` in its data directory, rewritten after every install,
  update, enable, disable and uninstall; the client keeps its own in the client data
  directory for installed UI plugins.

  ```toml
  # Written by Kumikit. Export it to reproduce these plugins on another core.
  format = 1
  [[plugin]]
  id = "acme.probe"
  version = "0.1.0"
  sha256 = "…"
  source = "registry+https://kumikit.github.io/registry/index.json"   # or "file", "bundled"
  key = "ed25519:…"                                                    # when signed
  state = "enabled"

  [plugin.granted]                       # the protocol's permission words
  spawn = ["fake-acp-agent"]
  network = []
  files = "none"                         # none, read_workspace or workspace
  secrets = []
  tools = false
  ```

  The client's lock has no `granted`; when the UI kernel exports it, it adds `enabled` and
  `trusted` (trust is the UI plugin's grant) from the client settings.
- **Export:** `kumikit plugin lock export`, or "Export lock file" in the plugin manager.
- **Import:** `kumikit plugin lock import <file>`, or "Import lock file". Entries already
  installed at that version are skipped; registry entries are installed at the locked
  version and must have the locked SHA-256; the registry must already be configured
  (import does not add registries); `file` and `bundled` entries are reported. All the
  permissions (and trust, on the client) are shown together and confirmed once, then the
  entries that were enabled are enabled.

## Release assets

Every release (stable and nightly) attaches, for each target (Linux `x86_64` and
`aarch64`, macOS `aarch64`, Windows `x86_64`; `.tar.gz`, `.zip` on Windows):

- `kumikit-<tag>-<target>`: the production `kumikit` with the bundled `core-plugins/`.
  The signed manifest lists these as `core` assets ([Application updates](#application-updates)).
- `kumikit-registry-<tag>-<target>`: the registry checker and index builder.
- `kumikit-test-kit-<tag>-<target>`: a `KUMIKIT_DIR` bundle for plugin end-to-end tests
  (`kumikit` built with `test-hooks`, `fake-acp-agent`, `provider-acp` and `probe`
  components, `web/sdk`).
- `kumikit-conformance-kit-<tag>-<target>`: for client authors: the same test-hooks
  `kumikit` and `fake-acp-agent`, the bundled core plugins, the protocol schema, the
  recorded protocol fixtures, recorded agent transcripts, an example client and its guide
  ([docs/conformance-kit.md](../conformance-kit.md), [06](06-client.md#alternative-clients)).
  Before it is packed, the example client runs a turn against the kit's core (Linux and
  macOS).

And once per release:

- `kumikit-protocol-<tag>.schema.json`: the protocol as JSON Schema
  ([02](02-protocol.md#schema)).
- The desktop installers ([Desktop installers](#desktop-installers)).
- `release.json` and `release.json.sig`, and `SHA256SUMS.txt` with every asset's hash. All
  assets carry GitHub build provenance attestations.

## Release channels

Kumikit ships on two channels ([ADR 0044](../decisions/0044-release-channels.md)):

| Channel | Version | Tag | Built from | Manifest on the `release-manifest` branch |
|---|---|---|---|---|
| `stable` | `X.Y.Z` | `vX.Y.Z` | a `release/X.Y` branch, a few times a year, plus patch releases | `release.json` (root) |
| `nightly` | `X.Y.0-nightly.YYYYMMDD` | the same with a `v` | `main`, daily when it changed and CI passed | `nightly/release.json` |

- The version tells the channel: a `nightly.` pre-release is nightly, anything else
  (including the older `0.1.0-mN` milestone pre-releases) is stable.
- A nightly's `X.Y` is the minor after the latest stable release: after `0.2.0`, nightlies
  are `0.3.0-nightly.*`. So nightlies of a series sort by date, the stable release is newer
  than all its nightlies, and the next series is newer than the last stable release.
- A stable release is cut by branching `release/X.Y` from `main` and tagging `vX.Y.0`.
  Patch releases `vX.Y.Z` are tagged on the release branch after fixes from `main` are
  cherry-picked into it. There are no release candidates.
- Nightlies are GitHub pre-releases and never "latest"; the 30 newest are kept. Stable
  releases are marked latest.
- New protocol, WIT, UI SDK and manifest versions may still change while they are only in
  nightlies; a stable release that ships them publishes them.

## Application updates

Kumikit publishes a signed `release.json` manifest (with a sibling `release.json.sig` in the
`kumikit-signature 1` Ed25519 format) alongside every release
([ADR 0031](../decisions/0031-signed-release-manifest-and-updates.md)).

- **Verification.** Clients and the `kumikit update` CLI verify `release.json.sig` against the
  pinned Kumikit release public key (overridable via `KUMIKIT_UPDATE_KEY`) before reading any
  asset URL or SHA-256 hash, and verify every downloaded installer or archive against its hash in
  the signed manifest.
- **Channel.** The manifest's `channel` field (`stable` or `nightly`; absent means
  `stable`) is signed with it. An update check follows one channel, by default the running
  build's, and refuses a manifest for the other channel. Fetching one exact version (SSH
  remote sync) accepts either channel. `KUMIKIT_UPDATE_URL` replaces the channel's manifest URL.
- **Version order.** Versions compare as semver, except that numbers inside a
  pre-release identifier compare as numbers: `0.1.0-m10.1` is newer than `0.1.0-m9.3` and
  `0.1.0-m8.1`, and `0.1.0` is newer than any `0.1.0-m…`. Updates only install a strictly
  newer version, so changing channel never downgrades by itself: a nightly user who moves to
  stable gets the next stable release newer than their nightly. A downloaded update that is
  not newer than the running app (one left from before an update) is deleted instead of
  offered.
- **Moving back to stable.** A nightly build that follows stable can install the older
  stable release at once, on request only, when that release can read the data
  ([ADR 0046](../decisions/0046-moving-back-from-nightly-to-stable.md)). The signed manifest's
  optional `dataSchema` is the data schema the release's core reads ([03](03-kernel.md#storage));
  the move is refused when it is absent (releases before it) or older than the data's, which
  the running core reports in `core.hello` (the CLI reads the data directory's database). No
  other downgrade is installed: not stable to an older stable, not to a nightly, and never by
  automatic updates.
- **Desktop app (Settings → About).** Displays the build-stamped current version, checks for
  updates on demand, and downloads/installs verified updates (in-place on Linux AppImage, macOS
  `.app`, and Windows NSIS; downloads the verified package for system-managed `.deb`/`.rpm`
  installs). An opt-in **Automatic updates** setting (off by default) periodically checks and
  downloads updates in the background, waiting until `core.activity` reports `idle: true`
  (zero active turns and zero unpaused ready queued messages) before shutting down the local core
  and installing. **Update channel** chooses stable or nightly; the choice is kept in the client
  settings only when it differs from the build's channel. Changing it checks the new channel at
  once and forgets an update downloaded from the old one. On a nightly following stable, when
  stable is older, it shows **Install stable now** (after a warning that features only the
  nightly has go away) or why the data does not allow it.
- **Core CLI (`kumikit update`).** `kumikit update [--check] [--yes] [--wait-idle] [--force]
  [--channel stable|nightly] [--allow-downgrade] [--data-dir DIR]` (default channel: the
  running build's) checks for and installs a newer signed `kumikit` binary (and any bundled
  `core-plugins/*.kkp` in the archive) on headless and TLS-paired machines, refusing to
  interrupt active agents unless `--force` is passed (or waiting until idle with
  `--wait-idle`). With `--channel stable --allow-downgrade`, a nightly installs the older stable
  release when it reads the data in the data directory; without the flag it says the flag
  exists. When invoked through
  AppImage CLI forwarding (`APPIMAGE` set and the running binary lives under `APPDIR`),
  `kumikit update` verifies and atomically replaces the AppImage file itself.
- **Core updates.** A serving core updates itself through the protocol
  (`core.update.check`, `core.update.apply`, [02](02-protocol.md#core-updates)), with the
  same code as `kumikit update`: the same signed channel and verification, the same
  downgrade rule (it knows its own data schema), the same idle gate as
  `core.shutdown { ifIdle }`, and the same atomic replacement of the binary and bundled
  plugins. Then it restarts into the new binary with the same arguments, and clients
  reconnect. Any client shows the check for any core it is connected to (the desktop's
  **Cores** view, per connection); only local and SSH connections install. A core started
  with `kumikit serve --no-self-update` refuses to install: the desktop starts its bundled
  core that way, because the desktop app updates it (until the desktop only seeds a core,
  [ADR 0053](../decisions/0053-core-and-client-release-independently.md)). So does a core
  in an AppImage or in a directory it cannot write (a system package).
- **SSH remote install.** When connecting over SSH to a machine where `kumikit` is missing or
  on a different version, the desktop app offers to install its bundled core's version
  there with `kumikit remote install` ([remote installation](#remote-installation)).
  Prompted by default, with optional per-profile or global auto-sync. An installed core
  then updates itself like any other (`core.update.apply` over the SSH bridge).

## Versioning

Plugins use semver. `api` in the manifest is a range over the kernel plugin API version.
The kernel refuses to enable a plugin whose `api` range it does not satisfy and says which
version the plugin needs.
