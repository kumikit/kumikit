# kumikit-plugin

The Rust SDK for [Kumikit](https://github.com/kumikit/kumikit) core plugins. A core plugin
is a WASM component built for `wasm32-wasip2` that the Kumikit core loads in its sandbox.

This crate targets `kumikit:plugin/plugin@0.6.0` (plugin API 0.6): implement `Plugin` and
export the type with `export_plugin!`. Tools (`tool/<name>`), commands (`command/<id>`),
timers (`timer/<key>`), plugin methods (`<name>`) and contract methods
(`<contract>/<method>`) all arrive at `Plugin::handle`, with typed helpers (`ToolResult`,
`CommandResult`, `TimerParams`) and built-in contract types (`contracts::usage`,
`contracts::agent_commands`). Host interfaces (`kv`, `process`, `secrets`, `settings`,
`http`, `files`, `search`, `pty`, `timers`, `bus`, `plugins`, `core`, `events`) are
checked against the permissions in the plugin's manifest.

This crate supersedes `kumikit-tool`, the SDK for the retired tool world: a plugin with
tools depends on `kumikit-plugin` only and answers `tool/<name>` in `Plugin::handle`.

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
kumikit-plugin = "0.2"
```

```sh
rustup target add wasm32-wasip2
cargo build --release --target wasm32-wasip2
```

Provider plugins use [`kumikit-provider`](https://crates.io/crates/kumikit-provider),
which builds on this crate. Start from a template in
[`templates/`](https://github.com/kumikit/kumikit/tree/main/templates), and read the
[plugin host spec](https://github.com/kumikit/kumikit/blob/main/docs/spec/04-plugin-host.md).

Kumikit's interfaces are `0.x` until 1.0: a new minor version of this crate may break
plugins built against the previous one. License: MIT.
