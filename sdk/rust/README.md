# kumikit-plugin

The Rust SDK for [Kumikit](https://github.com/kumikit/kumikit) core plugins. A core plugin
is a WASM component built for `wasm32-wasip2` that the Kumikit core loads in its sandbox.

This crate targets the base world `kumikit:plugin/plugin@0.2.0`: implement `Plugin` and
export the type with `export_plugin!`. It also has the host interfaces a plugin may be
granted (`kv`, `process`, `secrets`, `settings`, `http`, `files`, `topics`, `pty`, …);
each one is checked against the permissions in the plugin's manifest.

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
kumikit-plugin = "0.1"
```

```sh
rustup target add wasm32-wasip2
cargo build --release --target wasm32-wasip2
```

Provider plugins use [`kumikit-provider`](https://crates.io/crates/kumikit-provider) and
tool plugins [`kumikit-tool`](https://crates.io/crates/kumikit-tool), which build on this
crate. Start from a template in
[`templates/`](https://github.com/kumikit/kumikit/tree/main/templates), and read the
[plugin host spec](https://github.com/kumikit/kumikit/blob/main/docs/spec/04-plugin-host.md).

Kumikit's interfaces are `0.x` until 1.0: a new minor version of this crate may break
plugins built against the previous one. License: MIT.
