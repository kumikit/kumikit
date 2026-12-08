# A Kumikit UI plugin in Svelte

A sandboxed panel: it runs in its own frame, reads the tab's core through the UI SDK and
follows the user's theme. Panels need no trust prompt, because they cannot reach the app,
other cores or the network. Start a project from it with `kumikit plugin init ui-panel
<name>`.

## What you need

- Node.js 24 or newer, then `npm install` here. It installs the UI SDK,
  [`@kumikit/ui-sdk`](https://www.npmjs.com/package/@kumikit/ui-sdk), with Svelte and Vite.
- The `kumikit` command, to check, pack and install.

## Make it yours

1. In `package/plugin.toml`, set the name, description and repository, and choose the
   slot (`inspector.tab`, `sidebar.section`, `view`, `settings.page`, `composer.button` or
   `statusbar.button`). A panel in `inspector.tab`, `sidebar.section` or `view` can list
   `placements` so the user can move it with **Move to…**.
2. Write the panel in `src/Panel.svelte`. `ctx.connection.call` reads the core
   (`plugin.list`, `thread.list`, `thread.get`, …); `ctx.threads.watch` follows a thread;
   `ctx.storage` keeps small values on this client; `ctx.ui.openView` opens one of the
   plugin's views in a tab, and `ctx.ui.openExternal` opens an `https` link in the browser.
   `kumikit plugin docs ui-panel` has the rest.
3. If it must contact a web service, list the host in `[ui] network`; users see it.

## Build and try it

```sh
./build.sh
kumikit plugin check package
kumikit plugin add package --replace
```

`add` installs it into this computer's app; press **Reload** on it in the app's plugin
manager (or run **Reload local UI plugins**) to load the new files. Build signed with
`KUMIKIT_KEY=<key file> ./build.sh`; `kumikit plugin docs publish` has the steps.
