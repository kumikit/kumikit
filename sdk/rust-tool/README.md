# kumikit-tool

The Rust SDK for [Kumikit](https://github.com/kumikit/kumikit) tool plugins: plugins that
give every agent in Kumikit extra tools through the core's MCP tool gateway. A tool plugin
is a WASM component built for `wasm32-wasip2`.

This crate targets the world `kumikit:tool/plugin@0.1.0` and builds on
[`kumikit-plugin`](https://crates.io/crates/kumikit-plugin), whose types it re-exports:
list the tools in the manifest (`[[contributes.tools]]`), implement `Plugin` and `Tool`,
and export the type with `export_tool!`.

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
kumikit-tool = "0.1"
```

Read the
[tool gateway spec](https://github.com/kumikit/kumikit/blob/main/docs/spec/03-kernel.md#tool-gateway).

Kumikit's interfaces are `0.x` until 1.0: a new minor version of this crate may break
plugins built against the previous one. License: MIT.
