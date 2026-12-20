# Sandboxed UI panels

A panel is an HTML page in a sandboxed iframe with no access to the app: it cannot reach
the app's DOM, other cores, the shell or the network (unless it lists hosts). It needs no
trust prompt. Start with `kumikit plugin init ui-panel <name>` (Svelte and Vite), or
`kumikit plugin init core-and-ui <name>` for a panel backed by a core plugin.

```toml
id = "local.my-panel"
name = "My panel"
version = "0.1.0"
kind = ["ui"]
api = "{{ui_api_range}}"
[ui]
entry = "index.html"        # in the package; loads dist/main.js and dist/style.css
isolation = "iframe"
network = []                # https hosts it may fetch from; shown to the user
[requires]
core = ["local.my-plugin@^0.1"]   # core plugins whose methods and topics it uses
[contributes]
slots = [
  { slot = "inspector.tab", id = "main", title = "My panel", placements = ["inspector.tab", "sidebar.section", "view"] },
]
```

- **Slots** for panels: `sidebar.section`, `inspector.tab`, `view` (a tab) and
  `settings.page`, plus buttons in `statusbar.button` and `composer.button` that open the
  panel in `{ in = "popover" }`, `{ in = "dialog", size = "small" | "medium" | "large" }`
  or `{ in = "tab", view = "<view id>" }`. A `view` slot may also set `singleton = true`
  (at most one instance per workspace) and `scope = "workspace" | "global"` (controls
  which thread/project tabs a view can be dragged onto as a split). A button may follow a
  core plugin's topic (`topic = { plugin, name, scope }` or `{ contract, name, scope }`)
  whose events carry `{ text?, tooltip? }`.
- **CSP.** Scripts, styles, fonts and images only from the package; nothing inline (avoid
  runtime `<style>` tags — use external stylesheets or `document.adoptedStyleSheets`,
  which `connectPanel()` preserves when applying theme tokens). Build to one ES module
  and one stylesheet (the templates' Vite config does).
- **Bridge.** `@kumikit/ui-sdk/panel`:

  ```ts
  import { connectPanel } from '@kumikit/ui-sdk/panel';
  const ctx = await connectPanel();
  const { plugins } = (await ctx.connection.call('plugin.list', {})) as { plugins: unknown[] };
  ```

  `ctx` has `slot`, `contribution`, `address` (the tab's connection, workspace, thread),
  `connection.call` and `connection.subscribe`, `threads.watch`, `theme` (tokens are
  applied as `--kk-*` CSS properties and follow the user's theme live), `storage`,
  `notify`, `commands.run`, `ui.openView` (supports `{ reuse, preview }` for VS Code-style
  preview tabs), `ui.openExternal`, `ui.close` (in a popover or dialog), `composer.insert`
  (in `inspector.tab`, `sidebar.section`, `view` and `composer.button` overlays) and
  `view` (in a tab, including `onArgsChange` for reused/preview tabs). The whole type is
  `kumikit plugin docs ui-sdk/panel`.
- **What it may call.** Only its tab's core, and only: `workspace.list`, `thread.list`,
  `thread.get`, `provider.list`, `provider.models`, `plugin.list`; subscriptions to
  `thread:` and `workspace:` topics of the tab's workspace; the `<plugin id>/<method>`
  methods and `plugin:<plugin id>/<topic>` topics of plugins in `[requires] core`; and
  the `<plugin>/<contract>/<method>` methods and `contract:<contract>/<topic>` topics of
  contracts in `[requires] uses`. The bridge sets their `workspace` to the tab's.
  Everything else fails with `permission_denied`: a panel cannot write threads, change
  settings or manage plugins. To do more, add a method to your core plugin.
- **Styling.** Use the theme tokens with a fallback: `color: var(--kk-text-primary,
  CanvasText)`. See `kumikit plugin docs tokens`.

Install with `kumikit plugin add package --replace`: it goes to this computer's app, and
the app's **Reload** (plugin manager, or **Reload local UI plugins** in the palette) loads
the new files. `console.log` output is in the app's developer tools.
