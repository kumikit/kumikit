# A Kumikit UI plugin in Svelte

A sandboxed panel: it runs in its own frame, reads the tab's core through the UI SDK and
follows the user's theme. Panels need no trust prompt, because they cannot reach the app,
other cores or the network. Copy this folder to start your own.

## What you need

- Node.js 24 or newer, then `npm install` here. It installs the UI SDK,
  [`@kumikit/ui-sdk`](https://www.npmjs.com/package/@kumikit/ui-sdk), with Svelte and Vite.
- The `kumikit` command, to pack and sign.

## Make it yours

1. In `package/plugin.toml`, set `id`, name, description and repository, and choose the
   slot (`inspector.tab`, `sidebar.section`, `view`, `settings.page`, `composer.button` or
   `statusbar.button`). A panel in `inspector.tab`, `sidebar.section` or `view` can list
   `placements` so the user can move it with **Move to…**.
2. Write the panel in `src/Panel.svelte`. `ctx.connection.call` reads the core
   (`plugin.list`, `thread.list`, `thread.get`, …); `ctx.threads.watch` follows a thread;
   `ctx.storage` keeps small values on this client; `ctx.ui.openView` opens one of the
   plugin's views in a tab, and `ctx.ui.openExternal` opens an `https` link in the browser.
3. If it must contact a web service, list the host in `[ui] network`; users see it.

## Build and sign

```sh
KUMIKIT_KEY=~/.config/kumikit/keys/yourname.key ./build.sh
```

Install the `.kkp` in the app from Manage plugins → On this client → Install from file.
