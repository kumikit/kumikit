# 0053 — The core and the client release independently

- **Status:** Accepted
- **Date:** 2026-12-18

## Context

[ADR 0002](0002-separate-core-and-client.md) split Kumikit into a headless core and a thin
client, and the code respects that split: the shell never depends on the kernel, the
protocol is the only contract, and the UI kernel already runs without the shell (the
browser client and the relay, through `web/kernel/src/platform/`). We want others to be
able to build alternative clients (desktop, web, mobile), and we want core and client work
to build, test and ship without waiting on each other.

What still couples them is versioning, distribution and the build, not code:

- **One version.** Core and desktop share `APP_VERSION`. The shell restarts a running local
  core whose *app* version is older than its own (`crates/kumikit-shell/src/local.rs`), and
  SSH sync installs the core of exactly the desktop's tag
  ([ADR 0032](0032-ssh-remote-core-sync.md)).
- **Exact protocol match.** Before 1.0 a client and a core must speak the same `0.MINOR`
  ([02-protocol](../spec/02-protocol.md)). A third-party client has to ship a new build for
  every core release.
- **Core lifecycle lives in the shell.** The shell bundles the core binary and core
  plugins, starts and replaces the local core, and downloads, verifies and installs cores on
  SSH hosts (`updater.rs`, `local.rs`, `ssh_sync.rs`: about 2,900 lines). A browser or
  mobile client can do none of this, and the core already has most of it in
  `kumikit update` ([ADR 0031](0031-signed-release-manifest-and-updates.md)).
- **One build.** One Cargo workspace holds the core and the Tauri shell, so a kernel change
  runs the three-OS Rust matrix that compiles WebKitGTK, WKWebView and WebView2 bindings.
  The release builds desktop installers for every core change.

Splitting into two repositories now would not remove any of this; it would make every
protocol change two pull requests and a publish step while the protocol still changes
often. We considered it and rejected it for now.

## Decision

We make the core self-managing and give core and client separate versions, in the
monorepo, in this order. A repository split stays possible later and needs no code change
once these are done.

1. **The core manages its own lifecycle.**
   - Starting: `kumikit bridge --start` (already used over SSH) is how every client starts a
     core, local or remote. The shell stops starting `kumikit serve` itself.
   - Updates through the protocol: a `core.update` namespace (`check`, `apply`, and an
     event for progress) behind a new `updates` capability. Any client can show "update
     available" for any core it is connected to. `apply` is served only on local
     transports, which includes the SSH bridge, never to TLS-paired devices: binary
     replacement over the network stays out of scope, as in ADR 0032. It uses the same idle
     gate as `kumikit update` and shares its code.
   - Remote installation: `kumikit remote install <ssh destination>` in the core CLI keeps
     ADR 0032's design (download and verify on the client, stream over `ssh`). The shell
     calls the CLI instead of carrying its own copy.
2. **The desktop bundles a core only to seed it.** On first run, if no `kumikit` is
   installed for the user, the desktop installs its bundled core. After that the core
   updates itself and the desktop updater updates only the desktop. The seed is also a
   floor: a desktop update that bundles a newer core replaces an installed core older
   than it, so a protocol change in the desktop never leaves the user with a core that
   cannot reach it; a newer installed core is never replaced.
3. **Three versions.** The core version, the client (desktop) version and the protocol
   version are separate. Compatibility is decided by the protocol version and capabilities
   only, never by comparing app versions. The release manifest lists core and desktop
   assets with their own versions, so a core release does not need desktop installers.
4. **Protocol 1.0 instead of a compatibility window.** We aim to reach protocol 1.0
   sooner, after which minor versions are additive only and an older client keeps working
   with a newer core. Until then client and core still need the same `0.MINOR`. A window
   in which a pre-1.0 core also serves the previous minor was considered and postponed: it
   would be an exception to the no-backward-compatibility rule in AGENTS.md and slow down
   the protocol changes 1.0 needs.
5. **A contract other clients can use.** The protocol is published as a language-neutral
   schema generated from `kumikit-protocol`, next to the TypeScript types, together with a
   client conformance kit: the recorded fixtures and the test-hooks core from the plugin
   test kit.
6. **Separate builds.** The core and the client build as separate Cargo workspaces in the
   repository. CI runs a side's jobs when that side changes; client jobs test against the
   latest nightly core artifact instead of building the core. The cross-cutting end-to-end
   suites run when the protocol changes and nightly.

## Consequences

- A core fix ships without desktop installers; a UI fix ships against an existing core.
- Most pull requests skip the other side's heaviest build.
- A browser or mobile client can update remote cores through the protocol, with the same
  safety rules as the CLI.
- Until protocol 1.0, a client and a core must still be on the same `0.MINOR`, so
  outside clients remain impractical before then; reaching 1.0 becomes a goal in itself.
- The shell shrinks: `ssh_sync.rs` goes, and `local.rs` and `updater.rs` lose their core
  handling.
- Users can end up with a newer core than the desktop. Before 1.0 the client shows the
  existing protocol mismatch state with "update the app"; from 1.0 capability checks
  cover it.
- When accepted, each step updates [02-protocol](../spec/02-protocol.md),
  [06-client](../spec/06-client.md), [10-distribution](../spec/10-distribution.md) and the
  CI workflows in the change that implements it. This record amends
  [ADR 0013](0013-desktop-shell.md), [ADR 0031](0031-signed-release-manifest-and-updates.md),
  [ADR 0032](0032-ssh-remote-core-sync.md) and [ADR 0044](0044-release-channels.md); they
  are marked "partly superseded by 0053" when the matching step lands.
- Moving the client to its own repository is a separate decision, taken once the client
  builds only against published packages and a pinned core artifact.
