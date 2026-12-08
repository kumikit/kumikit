# 0049 — The plugin authoring workflow and built-in LLM guidance

- **Status:** Accepted
- **Date:** 2026-12-07

## Context

Kumikit should let a third-party user, often helped by a coding agent running inside
Kumikit or outside it, create a core or UI plugin locally, install it into their own
Kumikit, iterate on it, and optionally sign and publish it to a registry (#50). Before
this, the loop was slow and partly closed to agents:

- The SDKs were only in the Kumikit repository. [ADR 0048](0048-publishing-the-plugin-sdks.md)
  now publishes them as `0.x` packages.
- A rebuilt core plugin could not be installed over itself: `kumikit plugin add` refused
  an id that was installed, so every change meant `remove`, `add` and a new grant. The
  CLI did not take a folder, although `plugin.install { path }` did.
- UI plugins were installed only through the desktop app's file picker, and a change
  needed an app restart to load.
- A plugin's own log lines went only to the core's log, mixed with everything else, and
  were not reachable through the protocol.
- Problems with a manifest showed up one install at a time.
- Agents had no compact, current source of truth about manifests, worlds, slots, tokens
  and the local loop, short of reading the Kumikit repository.

None of this may weaken permissions, signing or trust: a reinstalled plugin must not gain
permissions without a grant, inline UI code must not be trusted without the user, and
registry or bundled plugins must keep their provenance.

## Decision

1. **Publish `0.x` SDKs early** ([ADR 0048](0048-publishing-the-plugin-sdks.md)), keeping
   the 1.0 freeze rules ([ADR 0020](0020-interface-freeze-after-m5.md)).
2. **A bundled MCP tool for guidance.** A zero-permission bundled core plugin,
   `kumikit.plugin-dev`, is auto-enabled like the other internal-only bundled plugins
   ([ADR 0038](0038-spawned-threads-ux-and-defaults.md)) and can be turned off in
   Settings → Plugins. It exposes one compact, read-only tool, `plugin_guide(topic?)`
   (about 40 tokens in `tools/list`, no approval prompt), with progressive disclosure over
   topics: `overview`, `core-rust`, `provider-acp`, `tool-plugin`, `ui-panel`,
   `ui-inline`, `manifest-core`, `manifest-ui`, `wit`, `ui-sdk`, `tokens`, `local-dev`,
   `publish`. `kumikit plugin check` stays in the CLI, so the plugin needs no file
   permissions. It reads the guides from `kumikit-authoring`, a data-only crate; that is
   the one dependency of a first-party plugin outside the public SDKs, allowed because it
   gives no host access ([01](../spec/01-architecture.md#dependency-rules)). (#54)
3. **One source of truth, checked in CI.** The machine-readable sources (`sdk/schema/`,
   the current `wit/` packages, `web/sdk/api/`, `templates/`) are embedded at build time
   next to curated prose (`docs/plugin-authoring/`), shared by `kumikit plugin docs`,
   `kumikit plugin init` and `kumikit.plugin-dev`. CI checks that every topic resolves,
   that versions match, and that `init → check → build → pack` passes for every template.
   (#53, #54)
4. **A local loop for core plugins** (#52, [10](../spec/10-distribution.md#local-packages)):
   - `kumikit plugin check <dir>` reports every problem pack and install would find, at
     once: manifest (core or UI), JSON Schemas, worlds, the files the manifest names, and
     the package layout.
   - `kumikit plugin add <dir|.kkp> [--replace] [--yes]` takes folders as well as files.
     `--replace` (`plugin.install { replace }`) replaces a plugin installed from a file,
     also by the same version, as an update does: data kept, pinned key checked, refused
     while a turn runs. It keeps its grant and state when the new permissions are no
     wider (the same `widens` rule as registry updates); wider ones are asked for again.
     Registry and bundled plugins are never replaced this way.
   - Each plugin's recent log lines (its `log` calls, permission denials and failures)
     are kept in a lazily allocated, bounded, redacted in-memory buffer (200 lines,
     64 KiB) and read with `plugin.logs { plugin, limit? }` and `kumikit plugin logs`.
     The buffer lives in the kernel, which every host import already reaches.
5. **A local loop for UI plugins** (#52):
   - The client plugin store moves from `kumikit-shell` into `kumikit-registry`
     (`client_store`), which both the shell and the core already depend on; neither may
     depend on the other. `kumikit plugin add` sends `kind = ["ui"]` packages to
     `<client data>/ui-plugins/`, never trusting inline code and never replacing a
     registry or bundled plugin. `client_plugins_install` takes folders and `replace`.
   - The desktop app's plugin manager has **Reload** for local UI plugins, and the palette
     **Reload local UI plugins**: contributions are disposed and registered again with
     the files fetched afresh (`?h=<sha256>`), so panels remount and inline modules are
     imported again. Inline code whose needs widen loses its trust.
6. **Local ids and registries.** A plugin meant only for one computer uses the reserved
   `local` publisher (`local.<name>`) and needs no key; no registry accepts it. The
   official registry keeps `early = true` until 1.0; `kumikit plugin registry-entry
   <file.kkp> --url <release-url>` writes an entry for a private registry or an official
   registry pull request, and an opt-in `kumikit plugin skill` exports the guidance as a
   `SKILL.md` for agents used outside Kumikit. (#53)

## Consequences

- Iterating is one command per change (`kumikit plugin add . --replace`, then Reload for a
  UI plugin), without new grants unless the plugin asks for more.
- Protocol 0.21 adds `plugin.install { replace }` and `plugin.logs`; `@kumikit/protocol`
  becomes 0.21.0.
- `kumikit-registry` now holds the client plugin store and depends on `kumikit-assets`.
  The CLI finds the client data directory with `kumikit_protocol::local::client_data_dir`,
  moved there from the shell.
- An old inline module stays in memory after a reload until the app restarts; only its
  contributions are replaced. Reload is a development aid, not hot module replacement.
- Plugin logs are not persisted: a crash loop's lines survive only while the core runs.
- A general skills manager for arbitrary user `SKILL.md` files is out of scope and needs
  its own design.
