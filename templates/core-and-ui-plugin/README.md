# Core + UI plugin template (Rust + Svelte)

A pair of plugins that work together. Start a project from it with `kumikit plugin init
core-and-ui <name>`.

- `core/`: a Rust WASM component (`yourname.files`) that lists workspace files
  (`.gitignore`-aware), watches the workspace and forwards debounced changes to a
  workspace-scoped topic (`plugin:yourname.files/changes/<workspace>`), updates a live
  count topic (`plugin:yourname.files/count/<workspace>`), and asks for user confirmation
  before removing a file.
- `ui/`: a sandboxed Svelte panel (`yourname.files-ui`) that requires `yourname.files`,
  displays the live-updating file list in a sidebar/inspector/view slot, and shows the
  live file count in a status bar button.

## What you need

- Rust with the `wasm32-wasip2` target: `rustup target add wasm32-wasip2`.
- Node.js 24 or newer, then `npm install` in `ui/`.
- The `kumikit` command.

## Build and try it

```sh
./build.sh
kumikit plugin check core/package
kumikit plugin check ui/package
kumikit plugin add core/package --replace
kumikit plugin add ui/package --replace
```

The core plugin goes into the core, the UI plugin into this computer's app (press
**Reload** on it in the plugin manager). Build signed with `KUMIKIT_KEY=<key file>
./build.sh`; `kumikit plugin docs publish` has the steps.
