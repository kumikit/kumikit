# The UI SDK

`@kumikit/ui-sdk` (npm, version {{ui_sdk_version}}; manifests target `api = "{{ui_api_range}}"`) is
framework-agnostic: types and small helpers, no Svelte or React types.

- `@kumikit/ui-sdk/panel`: `connectPanel()` for sandboxed panels; the asynchronous API over
  the bridge. Full source: `kumikit plugin docs ui-sdk/panel`.
- `@kumikit/ui-sdk`: the `Plugin` and `PluginContext` types for inline modules, the slot
  props, `SLOTS`, `TOKENS`, `tokenVar(name)` and `isComposing(event)` (ignore Enter and
  Escape while an IME is composing). Full source: `kumikit plugin docs ui-sdk/index`.
- `@kumikit/protocol`: the protocol types (`connection.call` methods, events).

The slots below are the public list for this SDK version: `iframe` plugins may use
`sidebar.section`, `inspector.tab`, `view`, `settings.page`, `statusbar.button` and
`composer.button`; inline plugins may use all of them.
