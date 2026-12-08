# kumikit.plugin-dev

One read-only agent tool, `plugin_guide(topic?)`, served through Kumikit's MCP tool gateway:
Kumikit's plugin authoring guides, manifest schemas, WIT, UI SDK reference and CLI loop,
matched to the core that serves them. It is the same text `kumikit plugin docs` prints
([ADR 0049](../../docs/decisions/0049-plugin-authoring-workflow.md)), embedded at build
time by `crates/kumikit-authoring` from `docs/plugin-authoring/`.

- Without a topic it answers the overview: which kind of plugin to write, the templates,
  the topics and the `kumikit plugin` commands.
- With a topic (`core-rust`, `ui-panel`, `manifest-core`, `wit/kumikit-host`, …) it answers
  that guide and its machine-readable sources. An unknown topic is an error listing them.

It asks for no permissions, so it is preinstalled and enabled in `core-plugins/`; it can be
turned off in Settings → Plugins. Agents see it only when their provider is granted
`tools`.
