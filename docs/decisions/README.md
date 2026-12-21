# Architecture decision records

One file per decision that shapes the architecture or is expensive to reverse. Agents and
humans read these to learn *why* the code is the way it is before changing it.

## When to write one

- Choosing or replacing a technology, runtime, format or protocol.
- Changing a published interface (protocol major version, a WIT package major version,
  the manifest format, the token set).
- Adding an exception to a rule in [AGENTS.md](../../AGENTS.md) or the spec's principles.

Small, local choices do not need one; a clear commit message is enough.

## How

1. Copy [template.md](template.md) to `NNNN-short-title.md` with the next number.
2. Status starts as `Proposed`; it becomes `Accepted` when merged.
3. Never rewrite an accepted record. To change course, write a new record and set the old
   one's status to `Superseded by NNNN`.
4. Update the spec in the same change so the two agree.

## Index

| # | Decision | Status |
|---|---|---|
| [0001](0001-record-architecture-decisions.md) | Record architecture decisions | Accepted |
| [0002](0002-separate-core-and-client.md) | Separate headless core and thin client | Accepted |
| [0003](0003-wasm-first-core-plugins.md) | Core plugins are WASM components first | Accepted |
| [0004](0004-svelte-ui-kernel.md) | Svelte 5 for the UI kernel | Accepted |
| [0005](0005-json-rpc-protocol.md) | JSON-RPC 2.0 protocol, schema in Rust | Accepted |
| [0006](0006-kernel-owns-domain-model.md) | The kernel owns the domain model | Accepted |
| [0007](0007-core-plugins-declarative-ui.md) | Core plugins contribute declarative UI only | Accepted |
| [0008](0008-typescript-generation-with-ts-rs.md) | Generate TypeScript protocol types with ts-rs | Accepted |
| [0009](0009-temporary-scripted-provider.md) | A temporary scripted provider compiled into the core (M0 only) | Superseded by 0011 |
| [0010](0010-wasi-p2-and-session-instances.md) | WASI 0.2, one instance per session, blocking host imports | Accepted |
| [0011](0011-providers-from-plugins.md) | Providers come from plugins: qualified ids and provider backends | Accepted |
| [0012](0012-activation-memory-budget.md) | Budgets for plugin activation memory and the core binary | Accepted |
| [0013](0013-desktop-shell.md) | The desktop shell: own asset protocol, raw-line bridge, client plugin store | Accepted |
| [0014](0014-ui-sdk-versioning.md) | UI SDK 0.1: versioning, published lists, thread views | Accepted |
| [0015](0015-shell-memory-budget.md) | Shell memory budget: anonymous memory, gated on Linux | Accepted |
| [0016](0016-remote-transport-and-pairing.md) | Remote transport: WebSocket over TLS, pinned certificates, device tokens | Accepted |
| [0017](0017-shell-remote-profiles-and-ssh.md) | The shell's remote profiles, SSH through the system `ssh`, client secrets | Accepted |
| [0018](0018-package-signing-and-registry.md) | Package signing and the plugin registry | Accepted |
| [0019](0019-sandboxed-panels.md) | Sandboxed panels: iframes, a CSP per panel, a narrow bridge | Accepted |
| [0020](0020-interface-freeze-after-m5.md) | Freeze WIT and the UI SDK after M5; early publishers until then | Accepted |
| [0021](0021-no-sidecars-in-1-0.md) | No sidecar plugins in 1.0 | Accepted |
| [0022](0022-wit-0-2-and-dropping-0-1.md) | WIT 0.2.0, and the host drops 0.1.0 | Accepted |
| [0023](0023-outgoing-http-for-plugins.md) | Outgoing HTTP for plugins: wasi:http with the host's policy | Accepted |
| [0024](0024-schedules.md) | Schedules: kernel-owned timers that wake plugins | Accepted |
| [0025](0025-tool-gateway.md) | The tool gateway: MCP over stdio through the core's socket | Accepted |
| [0026](0026-first-party-plugins-in-their-own-repositories.md) | First-party plugins live in their own repositories | Accepted |
| [0027](0027-durable-queue-and-deferred-messages.md) | A durable thread queue, held after stops, and deferred messages | Accepted |
| [0028](0028-steering-a-running-turn.md) | Steering a running turn through a host input inbox | Accepted; partly superseded by 0052 |
| [0029](0029-provider-switch-and-handoff.md) | Switching provider in a thread, with a bounded handoff | Accepted |
| [0030](0030-thread-agent-tools-plugin.md) | Agent tools for threads in a first-party plugin | Accepted |
| [0031](0031-signed-release-manifest-and-updates.md) | Signed release manifest and idle-gated application updates | Accepted; partly superseded by 0053 |
| [0032](0032-ssh-remote-core-sync.md) | Matching remote core installation over SSH | Accepted; partly superseded by 0053 |
| [0033](0033-model-settings-and-provider-icons.md) | Model settings and provider icons | Accepted; partly superseded by 0052 |
| [0034](0034-agents-start-threads.md) | Agents start threads with a chosen model and settings | Accepted |
| [0035](0035-usage-statistics-and-plan-limits.md) | Usage statistics and plan limits | Accepted; partly superseded by 0052 |
| [0036](0036-tool-started-threads-are-side-threads.md) | Tool-started threads are side threads | Accepted |
| [0037](0037-themes-as-resource-files.md) | Themes as plain JSON resource files | Accepted |
| [0038](0038-spawned-threads-ux-and-defaults.md) | Spawned threads tree, default inter-thread tools, and inherited permission mode | Accepted |
| [0039](0039-plugin-placements-and-view-tabs.md) | Plugin placements, view tabs, popovers and dialogs | Accepted |
| [0040](0040-core-capabilities-for-ui-facing-plugins.md) | Core capabilities for UI-facing plugins: topics, files and confirmations | Accepted; partly superseded by 0052 |
| [0041](0041-kernel-owned-pty-sessions.md) | Kernel-owned PTY sessions for terminals | Accepted |
| [0042](0042-native-browser-webview-and-local-port-proxy.md) | Native browser webviews in the shell and a local port proxy in the core | Accepted |
| [0043](0043-login-shell-path-and-program-paths.md) | Programs found through the login shell, and per-program paths | Accepted |
| [0044](0044-release-channels.md) | Stable and nightly release channels | Accepted; partly superseded by 0053 |
| [0045](0045-github-issues-and-milestones.md) | Track work in GitHub issues, milestones and a project board | Accepted |
| [0046](0046-moving-back-from-nightly-to-stable.md) | Moving back from nightly to stable when the data allows | Accepted |
| [0047](0047-structured-questions-on-approvals.md) | Structured questions on approvals | Accepted; partly superseded by 0052 |
| [0048](0048-publishing-the-plugin-sdks.md) | Publishing the plugin SDKs as 0.x packages | Accepted |
| [0049](0049-plugin-authoring-workflow.md) | The plugin authoring workflow and built-in LLM guidance | Accepted |
| [0050](0050-checkout-context-and-workspace-search.md) | Checkout context and workspace search for core plugins | Accepted |
| [0051](0051-client-tools-and-webview-automation.md) | Client tools and webview automation | Accepted |
| [0052](0052-plugin-contracts-bus-and-plugin-calls.md) | Plugin contracts, bus and plugin calls | Accepted |
| [0053](0053-core-and-client-release-independently.md) | The core and the client release independently | Accepted |
| [0054](0054-json-schema-for-the-protocol.md) | A JSON Schema of the protocol, generated with schemars | Accepted |
| [0055](0055-windows-wsl-stdio-profiles.md) | Direct Windows WSL profiles over `wsl.exe` stdio | Accepted |
