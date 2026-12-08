# Plugin templates

Starting points for plugin authors. `kumikit plugin init <kind> <name> [--id
<publisher>.<name>]` makes a project from one, with the names replaced and an `AGENTS.md`
describing its build, install and debug loop; each folder's `kumikit-template.toml` says
what `init` replaces. `scripts/check-templates.sh` (CI's `templates` job) keeps them
working: it generates, checks, builds, packs, signs and installs each one.

They use the published SDKs: [`kumikit-plugin`](https://crates.io/crates/kumikit-plugin)
and [`kumikit-provider`](https://crates.io/crates/kumikit-provider) from crates.io, and
[`@kumikit/ui-sdk`](https://www.npmjs.com/package/@kumikit/ui-sdk) from npm, so a project
builds on its own, without a Kumikit checkout:

- `provider-acp` ([provider-acp](provider-acp/README.md)): an agent provider for an agent
  that speaks ACP, as a manifest with no code.
- `core-rust` ([core-plugin-rust](core-plugin-rust/README.md)): a provider, as a WASM
  component.
- `ui-panel` ([ui-plugin-svelte](ui-plugin-svelte/README.md)): a sandboxed panel in Svelte.
- `core-and-ui` ([core-and-ui-plugin](core-and-ui-plugin/README.md)): a core plugin plus a
  sandboxed Svelte panel showing a live-updating workspace file list (`files`, `watch`,
  `topics` and `confirm`).

`kumikit plugin docs` has the guides that go with them. Themes are plain `.json` files
rather than plugins; see `themes/` and [docs/spec/08-themes.md](../docs/spec/08-themes.md).
