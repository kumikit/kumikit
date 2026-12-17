# kumikit-provider

The Rust SDK for [Kumikit](https://github.com/kumikit/kumikit) provider plugins: plugins
that connect an agent (Claude Code, Codex, your own) to Kumikit's threads. A provider is a
WASM component built for `wasm32-wasip2`.

This crate targets `kumikit:plugin/provider-plugin@0.6.0` (plugin API 0.6) and builds on
[`kumikit-plugin`](https://crates.io/crates/kumikit-plugin), whose types it re-exports:
implement `Plugin` and `Provider`, and export the type with `export_provider!`.

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
kumikit-provider = "0.2"
```

Start from the
[`core-plugin-rust` template](https://github.com/kumikit/kumikit/tree/main/templates/core-plugin-rust)
and read the
[providers spec](https://github.com/kumikit/kumikit/blob/main/docs/spec/05-providers.md).

Kumikit's interfaces are `0.x` until 1.0: a new minor version of this crate may break
plugins built against the previous one. License: MIT.
