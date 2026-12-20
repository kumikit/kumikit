# Kumikit — working notes for agents

Kumikit is a pluggable framework for working with coding agents: a headless Rust **core**
(kernel + WASM plugins) and a thin **client** (Tauri 2 shell + Svelte 5 UI kernel in the
system webview) that can connect to several cores, local or remote. Agent providers,
themes, bots and most UI are plugins.

These are the rules to follow before writing code. They are short on purpose. Detail
lives in [docs/spec/](docs/spec/README.md) (what) and [docs/decisions/](docs/decisions/README.md)
(why). Keep this file under 32 KB (`scripts/check-docs.sh` enforces it); add detail to the
spec, not here.

## Status

Milestones M0–M10 shipped as `v0.1.0` (protocol 0.18, UI SDK 0.1.12); `main` is now ahead
on protocol 0.27 and UI SDK 0.1.17 (history in the [roadmap](docs/spec/12-roadmap.md)). Built so far: `kumikit serve`, the
kernel, WASM plugins (plugin API 0.6: `kumikit:host@0.6.0` and `kumikit:plugin@0.6.0`,
with contracts, the bus, plugin calls, `core.request` and forms) with permissions,
secrets, settings, plugin methods, core commands, outgoing HTTP, client interface,
schedules and MCP tool gateway, files, PTY sessions and the port proxy, bundled
`provider-acp` and `threads` core plugins, `kumikit plugin`, the desktop app (Tauri shell,
Svelte UI kernel, ui-chat, ui-settings, ui-usage, bundled JSON themes, view tabs,
placements, popovers and dialogs, browser webviews), remote cores over TLS with pairing or
through SSH (with matching core sync), the browser client served by a core, signed
packages, plugin registries, lockfiles, sandboxed UI panels, signed application updates on
stable and nightly channels, plugin templates, and the external first-party plugin
repositories (`kumikit-plugin-agents`, `kumikit-plugin-git`, `kumikit-plugin-github`,
`kumikit-plugin-schedules`).

What comes next is tracked in GitHub: [milestones](https://github.com/kumikit/kumikit/milestones)
and [issues](https://github.com/kumikit/kumikit/issues)
([ADR 0045](docs/decisions/0045-github-issues-and-milestones.md)). Work on the current
milestone; do not start a later milestone's code before the earlier one's exit criteria pass.

## How to work

1. **Read before you change.** Find the area in the index below, read its spec section and
   the ADRs it links. The spec is the source of truth.
2. **Start from an issue; plan in it.** Read the issue first (`gh issue view N --comments`)
   and move linked issues to the **In progress** column on the GitHub project board when
   work on them starts. For anything that spans several files or steps, put the plan in
   the issue body as a checklist (`gh issue edit N --body-file …`) before you start, tick
   it off as you go, and add findings as comments: it is the handoff to the next session
   or person. Lasting findings go into the spec or an ADR, not only the issue.
3. **Keep the spec true.** A change in behavior updates the spec in the same commit. If
   the code and spec disagree, fix the wrong one; never leave both.
4. **Record decisions.** Choosing a technology, changing a published interface or making
   an exception to a rule here needs an ADR ([how](docs/decisions/README.md)).
5. **Verify before claiming done.** Run the checks below that apply and report failures
   as they are. Do not skip or weaken a test to get green.
6. **Small, focused changes.** One concern per commit; no drive-by refactors.

## Verify

Keep the computer usable. These commands can take every core and lock up the desktop:
- Run every build, clippy, test suite, e2e, container and footprint command through
  `sh scripts/limited.sh <command>`: it uses half of the cores. `nice` or `cargo -j` alone
  is not enough ([why](docs/agent-reference.md#workspace-and-tooling)).
- Run one heavy command at a time, and never start one in parallel with other tool calls.
  After an interrupted run, check that nothing is left (`pgrep -af 'cargo|rustc'`).
- While working, check only the crate you changed (`cargo check -p …`, `cargo test -p …`).
  Run the whole workspace once, at the end.
- There are two Cargo workspaces ([ADR 0053](docs/decisions/0053-core-and-client-release-independently.md)):
  the **core** at the root, and the **client** (`kumikit-shell`, `kumikit-web-relay`,
  `kumikit-test-client-store`) in `crates/kumikit-shell` with its own `Cargo.lock`. Cargo
  commands below run in the core workspace; for the client, add `--manifest-path
  crates/kumikit-shell/Cargo.toml` or run them in that directory. Both build into `target/`.

Now:
- `sh scripts/check-docs.sh`: AGENTS.md size, and every relative Markdown link resolves.
- `sh scripts/check-no-keys.sh`: no PEM private key in a tracked file.
- Core: `cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings`
- Core: `cargo test --workspace` (builds the test plugins for `wasm32-wasip2`; the target
  comes with `rust-toolchain.toml` under rustup, or a distribution's Rust WASM package)
- Client, in `crates/kumikit-shell`: `cargo fmt --all --check && cargo clippy --workspace
  --all-targets -- -D warnings`, then `cargo test --workspace`. Its integration tests start
  `target/debug/kumikit`: build the core first (`cargo build -p kumikit-core`).
- `cargo clippy --target wasm32-wasip2 -p kumikit-plugin -p kumikit-provider -p kumikit-test-hello -p kumikit-test-probe -p kumikit-test-limits -p kumikit-test-client -p kumikit-test-files -p kumikit-test-pty -p kumikit-test-tool -p kumikit-provider-acp -p kumikit-threads -p kumikit-plugin-dev -p kumikit-usage -- -D warnings`
- `sh scripts/check-plugin-names.sh`: no plugin id, provider id or backend key in
  `crates/*/src`
- `cargo run -p kumikit-core -- theme check --strict themes`: the
  bundled themes pass the theme checks
- `sh scripts/check-templates.sh`: the plugin templates build, pack, sign, install and
  run (needs the `wasm32-wasip2` target and `npm ci`)
- `cargo deny check licenses bans sources`, and again with `--manifest-path
  crates/kumikit-shell/Cargo.toml` (CI runs both; locally when dependencies change)
- `cargo test -p kumikit-core --test exit_m1 -- --ignored`: live smoke test of provider-acp
  with real Claude Code (needs `claude-agent-acp` and a Claude login; manual)
- `cargo test -p kumikit-protocol` also fails when the generated TypeScript or JSON Schema
  is stale; `KUMIKIT_BLESS=1 cargo test -p kumikit-protocol` regenerates `web/protocol/`.
- `npx -p typescript@7.0.2 tsc --noEmit -p web/protocol` when protocol types change.
- `cargo package --locked -p kumikit-plugin -p kumikit-provider` and
  `node scripts/npm-packages.mjs check` when the SDKs change: they package as published
  ([ADR 0048](docs/decisions/0048-publishing-the-plugin-sdks.md)).
- `sh scripts/footprint.sh`: core cold start and idle memory against the budgets, with
  remote access off and on (release build; CI runs it on Linux).
- `cargo test --manifest-path crates/kumikit-shell/Cargo.toml --test remote -- --ignored`: live SSH profile through the
  real `ssh` (needs `ssh` access to `KK_SSH_DEST`, default `localhost`, where `kumikit`
  is on the `PATH` and a core runs; manual)

From M2 (npm commands run at the repository root, an npm workspace):
- `npm ci`, then `npm run check` (svelte-check + tsc) and `npm test` (Vitest)
- `node scripts/check-npm-licenses.mjs` when npm dependencies change
- Browser end-to-end: `node scripts/bundle.mjs && cargo build -p kumikit-core -p
  kumikit-test-registry-fixture -p kumikit-test-plugins && cargo build --manifest-path
  crates/kumikit-shell/Cargo.toml -p kumikit-web-relay`, then
  `npx playwright test` in `web/e2e` (the relay suites, two cores behind a cuttable
  network, the browser client served by a core, a fixture registry, sandboxed panels,
  the tool gateway)
- Desktop exit tests, M2–M5 (Linux, in the container): `sh scripts/desktop/run.sh sh
  scripts/desktop/e2e.sh` after `node scripts/bundle.mjs`; Windows runs in CI
- Desktop shell memory: `sh scripts/desktop/run.sh sh scripts/desktop/footprint.sh`

## Architecture rules (do not break these)

- **The kernel knows no plugin by name.** No provider, bot, theme or tool id or name in
  `crates/` or `web/kernel/`. A special case for one plugin means the plugin API is
  missing something: add the general API instead. ([ADR 0006](docs/decisions/0006-kernel-owns-domain-model.md))
- **First-party plugins use only public SDKs** (`wit/`, `sdk/rust`, `@kumikit/ui-sdk`,
  `@kumikit/protocol`). No private hooks for them.
- **The protocol is the only client–core contract.** `kumikit-shell` and `web/` never
  depend on `kumikit-kernel`. Respect the dependency rules in
  [01-architecture](docs/spec/01-architecture.md#dependency-rules).
- **The shell has no feature commands.** Features go in the core or in plugins. Its
  commands are the connection bridge and the client plugin store ([ADR 0013](docs/decisions/0013-desktop-shell.md)),
  plus plugins' child webviews and port proxy ends ([ADR 0042](docs/decisions/0042-native-browser-webview-and-local-port-proxy.md))
  and their fixed page automation ([ADR 0051](docs/decisions/0051-client-tools-and-webview-automation.md)).
- **Core plugins contribute declarative UI only**; UI code comes from client-installed UI
  plugins. ([ADR 0007](docs/decisions/0007-core-plugins-declarative-ui.md))
- **Default deny.** Every host import checks the plugin's granted permissions. Never add
  a host capability without a permission that gates it.
- **WASM only in the core.** No native plugin loading. Sidecars are not part of 1.0
  ([ADR 0003](docs/decisions/0003-wasm-first-core-plugins.md),
  [ADR 0021](docs/decisions/0021-no-sidecars-in-1-0.md)).
- **Lazy by default.** Nothing instantiates at startup unless its activation says so.
  Keep within the [footprint budgets](docs/spec/00-overview.md#footprint-budgets).

## Interfaces and versioning

- Protocol types live only in `crates/kumikit-protocol`. `web/protocol/` is generated;
  never edit it by hand. JSON field names are camelCase, enum values snake_case.
- Adding a method, optional field or event kind is a protocol minor change; removing or
  changing anything is major and needs an ADR. Update the recorded fixtures with the change.
- WIT packages in `wit/` are versioned. Never change a published version in place: add a
  new version.
- **No backward compatibility before 1.0.** An interface (WIT, protocol, manifest, UI SDK)
  is replaced and the old one deleted in the same release, with no deprecation period;
  adapters may bridge a replacement only until it is complete. A removal still needs an
  ADR, but one ADR can cover a whole replacement
  ([ADR 0052](docs/decisions/0052-plugin-contracts-bus-and-plugin-calls.md)).
- The manifest format, the token set and the slot list are public APIs under the same
  rules: published UI SDK versions live in `web/sdk/api/<version>/`, recorded in
  `web/sdk/api/PUBLISHED` ([ADR 0014](docs/decisions/0014-ui-sdk-versioning.md)).

## Rust

- Stable toolchain, edition 2024, tokio. `clippy -D warnings` clean, `rustfmt` default.
- No `unwrap`/`expect` outside tests and provably infallible spots (comment why). Errors:
  `thiserror` in libraries, `anyhow` only in binaries.
- No blocking calls on async tasks; use `spawn_blocking` for SQLite and file I/O.
- External programs run only through the kernel's process supervisor. Exceptions: the
  desktop shell installs and starts the user's core binary ([the local core](docs/spec/06-client.md#the-local-core))
  and opens user-confirmed links in the system browser ([ADR 0013](docs/decisions/0013-desktop-shell.md)).
- Every public item in `kumikit-protocol` and `sdk/rust` has a doc comment.

## TypeScript and Svelte

- TypeScript strict, no `any` in exported types. Svelte 5 runes, no legacy stores in new code.
- The public UI SDK is framework-agnostic: no Svelte types in `@kumikit/ui-sdk`.
- No literal colors, radii, font sizes or shadows in UI-kernel components: use theme
  tokens (`--kk-*`, [08-themes](docs/spec/08-themes.md)).
- Input is never gated on animation, plugins or the network; every motion has an instant
  path and respects `prefers-reduced-motion`.
- Enter/Escape handlers in text inputs ignore IME composition (`event.isComposing` or
  keyCode 229).

## Security and privacy

- Kumikit is MIT-licensed ([LICENSE](LICENSE)); every crate and package declares
  `license = "MIT"`. Add a dependency only if its license is compatible (MIT, MIT-0, Apache-2.0,
  BSD, 0BSD, ISC, BlueOak-1.0.0, Zlib, MPL-2.0); ask before adding anything else.

- No telemetry, no accounts, no network traffic the user did not start or opt into. Any
  new automatic request goes into the README privacy section in the same change.
- Secrets never reach the webview or a log; the protocol can set secrets, never read them.
- Never commit secrets, tokens, personal paths or real user data (fixtures are scrubbed).
- Remote access is off by default. See [11-security](docs/spec/11-security.md).

## Tests

- Every change ships with tests for what it changes. Bug fixes start with a failing test.
- Protocol: recorded fixtures replayed in `kumikit-protocol`.
- Providers: recorded real agent output replayed through the adapter; one `#[ignore]`d
  live smoke test per provider.
- Plugin host: a test per permission proving the denied path returns `permission_denied`.
- Tests are deterministic: no real network, no sleeps for timing, temp dirs for data.

## Docs and writing

- Write for a reader who has not seen the conversation: plain words, short sentences,
  concrete examples.
- Spec sections describe behavior, not implementation history.
- Link with relative paths; `scripts/check-docs.sh` checks them.

## Git

- Branch from `main`; commit only when asked. Conventional commit prefixes: `feat:`,
  `fix:`, `docs:`, `refactor:`, `test:`, `chore:`.
- Commit messages say why, not only what.
- Pull requests say `Closes #N` and have a conventional-commit title (CI checks it): they
  are squash-merged, so the title becomes the commit on `main`.
- `main` is released as a nightly every day, so it must stay releasable: land unfinished
  features switched off. Stable releases come from `release/X.Y` branches; fixes land on
  `main` first and are cherry-picked (`backport: stable` label). See
  [CONTRIBUTING.md](CONTRIBUTING.md#releases) and [ADR 0044](docs/decisions/0044-release-channels.md).
- Do not rewrite published history.

## Area index

Area → where the code will live → spec section (read it before touching the area).

| Area | Code | Spec |
|---|---|---|
| Goals, principles, budgets, glossary | — | [00-overview](docs/spec/00-overview.md) |
| Processes, crates, layout | workspace root | [01-architecture](docs/spec/01-architecture.md) |
| Protocol, transports, pairing, events | `crates/kumikit-protocol`, `crates/kumikit-core` | [02-protocol](docs/spec/02-protocol.md) |
| Domain model, storage, secrets, processes, tool gateway | `crates/kumikit-kernel` | [03-kernel](docs/spec/03-kernel.md) |
| WASM host, manifest, permissions, lifecycle | `crates/kumikit-plugin-host`, `wit/`, `sdk/rust` | [04-plugin-host](docs/spec/04-plugin-host.md) |
| Agent providers | `plugins/provider-*` | [05-providers](docs/spec/05-providers.md) |
| Desktop shell, UI kernel, connections, tabs | `crates/kumikit-shell`, `web/kernel` | [06-client](docs/spec/06-client.md) |
| UI plugins, slots, declarative UI | `web/sdk`, `plugins/ui-*` | [07-ui-plugins](docs/spec/07-ui-plugins.md) |
| Themes, tokens | `themes/`, `web/kernel` theme engine | [08-themes](docs/spec/08-themes.md) |
| Bots | `plugins/bot-*`, `wit/` bot world | [09-bots](docs/spec/09-bots.md) |
| Packages, registry, lockfiles | `crates/kumikit-core` (CLI), registry repo | [10-distribution](docs/spec/10-distribution.md) |
| Threat model | everywhere | [11-security](docs/spec/11-security.md) |
| Milestones, open questions | — | [12-roadmap](docs/spec/12-roadmap.md) |

Code gotchas, invariants and why some tests exist: [agent reference](docs/agent-reference.md).
When an area gains more of them, add them there (or to the area's spec section).
