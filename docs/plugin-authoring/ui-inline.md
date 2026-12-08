# Inline UI modules

An inline module (`isolation = "inline"`) is an ES module that runs in the app's own page,
with the DOM elements it is given. It can register in every slot, including
`transcript.renderer`, `thread.view`, `thread.header`, `composer.accessory`,
`statusbar.item` and `command`, where an iframe per item would be too heavy. Because it is
not sandboxed, the user must trust a third-party inline plugin before it runs, and again
when an update changes what it needs. Prefer a sandboxed panel (`ui-panel`) unless you
need this.

```toml
id = "local.diagram"
name = "Diagram renderer"
version = "0.1.0"
kind = ["ui"]
api = "{{ui_api_range}}"
[ui]
entry = "dist/main.js"
isolation = "inline"
```

```ts
import type { Plugin } from '@kumikit/ui-sdk';

export default {
  activate(ctx) {
    ctx.slots.register('transcript.renderer', {
      kind: 'plugin.event:local.diagram/rendered',
      mount(el, { event }) {
        el.textContent = String((event.data as { title?: string }).title ?? '');
        return () => { el.textContent = ''; };   // unmount
      },
    });
  },
} satisfies Plugin;
```

- Every contribution is `mount(el, props) → unmount`, so any framework (or none) works;
  Svelte compiles to plain JS and stays small.
- `ctx` has `slots.register`, `commands.register` and `commands.run`, `connection` (the
  tab's core: `call`, `subscribe`), `threads.watch`, `theme`, `storage`, `ui` (views,
  popovers, dialogs, notifications) and more: `kumikit plugin docs ui-sdk/index`
  (`PluginContext`).
- Use theme tokens (`kumikit plugin docs tokens`) instead of literal colors and sizes, and
  respect `prefers-reduced-motion`.
- A plugin that throws in `activate` or `mount` shows an error placeholder; after three
  failures in a session it is turned off.

Install with `kumikit plugin add package --replace`, then trust it in the app. **Reload**
registers its contributions again with the new files; the old module stays in memory until
the app restarts.
