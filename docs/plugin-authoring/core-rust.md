# Core plugins in Rust

A core plugin is a WebAssembly component (`wasm32-wasip2`) plus a `plugin.toml`. It is
built with one of the published SDK crates (plugin API 0.6):

| Crate | World | For |
|---|---|---|
| `kumikit-plugin = "{{plugin_sdk_req}}"` | `kumikit:plugin/plugin@{{wit.kumikit-plugin}}` | methods, tools, commands, timers, bus subscribers, files, schedules, contracts |
| `kumikit-provider = "{{provider_sdk_req}}"` | `kumikit:plugin/provider-plugin@{{wit.kumikit-plugin}}` | agent providers |

Start from a template: `kumikit plugin init core-rust <name>` (a provider) or
`kumikit plugin init core-and-ui <name>` (methods, bus topics and files, with a panel).

## Project shape

```toml
# Cargo.toml
[package]
name = "my-plugin"
edition = "2024"
[workspace]                 # its own project, not part of another workspace
[lib]
crate-type = ["cdylib"]
[dependencies]
kumikit-plugin = "{{plugin_sdk_req}}"
```

```toml
# package/plugin.toml
id = "local.my-plugin"
name = "My plugin"
version = "0.1.0"
kind = ["integration"]      # provider | tool | integration
api = "{{plugin_api_range}}"
[runtime]
wasm = "plugin.wasm"        # worlds is optional for plugin API 0.6
[permissions]
files = "workspace"
[contributes]
methods = [{ name = "list", scope = "workspace" }]
```

Build with `cargo build --release --target wasm32-wasip2` (`rustup target add
wasm32-wasip2` once), copy `target/wasm32-wasip2/release/<crate_name>.wasm` to
`package/plugin.wasm`, and pack `package/`. The templates' `build.sh` does this.

## The code

```rust
use kumikit_plugin::{BusEvent, CallContext, Error, ErrorCode, Plugin, log};

struct My;

impl Plugin for My {
    fn activate() -> Result<(), Error> { Ok(()) }
    fn deactivate() {}
    // Methods (`<name>`), tools (`tool/<name>`), commands (`command/<id>`),
    // timers (`timer/<key>`) and contract methods (`<contract>/<method>`).
    fn handle(method: String, params: String, ctx: CallContext) -> Result<String, Error> {
        log::log(log::Level::Info, &format!("{method} in {:?}", ctx.workspace));
        match method.as_str() {
            "list" => Ok("{\"items\":[]}".into()),
            m => Err(Error::new(ErrorCode::NotFound, format!("no method {m}"))),
        }
    }
    fn on_event(_event: BusEvent) -> Result<(), Error> { Ok(()) }
}

kumikit_plugin::export_plugin!(My);
```

`kumikit-plugin` provides typed helpers for `ToolResult`, `CommandResult`, `TimerParams`,
and built-in contract types (`contracts::usage`, `contracts::agent_commands`). A provider
implements `kumikit_provider::Provider` (`list_models`, `start_session`, `send`,
`end_session`) and streams with `events::emit(&Event::TextDelta(..))`; see the
`core-rust` template.

## Host calls and permissions

Every host call is checked against what the user granted; a refused one returns an error
with code `permission-denied`, and the denial shows in `kumikit plugin logs`.

| Module | Needs |
|---|---|
| `log`, `kv` (own key-value store), `settings` (own settings) | nothing |
| `process::spawn` | the program in `[permissions] spawn` |
| `pty::open` | the program in `[permissions] pty` |
| `files`, `search` (list, read, write, watch, search the workspace) | `files = "read-workspace"` or `"workspace"` |
| `secrets` | the names in `[permissions] secrets` |
| `http` (outgoing `https`) | the hosts in `[permissions] network` |
| `bus::publish` | the topic in `[contributes] topics` or `[contributes] contracts` |
| `bus::current` | own topic, `[permissions] subscribe`, or contract in `[permissions] uses` |
| `plugins::providers_of`, `plugins::call` | the contract in `[permissions] uses` |
| `events::ask` (approval inside a turn; dialog/form on caller outside one) | nothing |
| `timers`, schedules | `schedules = true` |
| `core::request` (threads, workspaces, subscriptions) | `client` and `workspaces` |

WASI gives clocks, random numbers and the plugin's own data directory as `/data`; there
are no sockets, environment variables or other files. Calls have a time limit (10 s by
default, `[limits] call-timeout-s`) and memory a cap (`memory-mb`).

The exact interfaces are `kumikit plugin docs wit`; the manifest is `manifest-core`.
