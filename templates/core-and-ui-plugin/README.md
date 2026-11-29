# Core + UI plugin template (Rust + Svelte)

A pair of plugins that work together:

- `core/`: a Rust WASM component (`yourname.files`) that lists workspace files
  (`.gitignore`-aware), watches the workspace and forwards debounced changes to a
  workspace-scoped topic (`plugin:yourname.files/changes/<workspace>`), updates a live
  count topic (`plugin:yourname.files/count/<workspace>`), and asks for user confirmation
  before removing a file.
- `ui/`: a sandboxed Svelte panel (`yourname.files-ui`) that requires `yourname.files`,
  displays the live-updating file list in a sidebar/inspector/view slot, and shows the
  live file count in a status bar button.

## Build and pack

```sh
# 1. Core plugin
cd core
cargo build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/my_files.wasm package/plugin.wasm
kumikit plugin pack package -o my-files.kkp --key path/to/your.key

# 2. UI plugin
cd ../ui
npm install
KUMIKIT_UI_SDK=/path/to/kumikit/web/sdk npm run build
kumikit plugin pack package -o my-files-ui.kkp --key path/to/your.key
```
