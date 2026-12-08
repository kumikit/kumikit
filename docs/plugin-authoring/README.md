# Plugin authoring guides

The guides `kumikit plugin docs <topic>` prints, one file per topic, plus the files
`kumikit plugin init` (`project-agents.md`, the generated `AGENTS.md`) and `kumikit plugin
skill` (`skill.md`) render. They are embedded into the `kumikit` binary at build time by
`crates/kumikit-authoring`, next to the templates, the manifest JSON Schemas, the UI SDK's
slots, tokens and API, and the current WIT packages.

Rules for these files:

- They are read on their own, in a terminal or by an agent, without this repository:
  write no relative links. Point to another topic as `kumikit plugin docs <topic>`.
- Versions come from placeholders the build fills in, so they cannot go stale:
  `{{plugin_api_range}}`, `{{plugin_sdk_req}}`, `{{provider_sdk_req}}`,
  `{{tool_sdk_req}}`, `{{ui_sdk_version}}`, `{{ui_api_range}}` and `{{wit.<package>}}`
  (the newest current version of a WIT package). A test fails on an unknown one.
- Keep each topic short: an agent reads it to do one thing. Detail belongs to the
  machine-readable sources the topic appends (schemas, slots, tokens, WIT).
