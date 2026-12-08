# Core plugins in Rust

A core plugin is a WebAssembly component (`wasm32-wasip2`) plus a `plugin.toml`. It is
built with one of the published SDK crates, each for one *world* (the interface between
plugin and host):

| Crate | World in `[runtime] worlds` | For |
|---|---|---|
| `kumikit-plugin = "{{plugin_sdk_req}}"` | `kumikit:plugin/plugin@{{wit.kumikit-plugin}}` | methods, commands, topics, files, schedules |
| `kumikit-provider = "{{provider_sdk_req}}"` | `kumikit:provider/plugin@{{wit.kumikit-provider}}` | agent providers |
| `kumikit-tool = "{{tool_sdk_req}}"` | `kumikit:tool/plugin@{{wit.kumikit-tool}}` | tools for agents (`tool-plugin`) |

Start from a template: `kumikit plugin init core-rust <name>` (a provider) or
`kumikit plugin init core-and-ui <name>` (methods, topics and files, with a panel).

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
wasm = "plugin.wasm"
worlds = ["kumikit:plugin/plugin@{{wit.kumikit-plugin}}"]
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
use kumikit_plugin::{CallContext, Error, ErrorCode, Plugin, log};

struct My;

impl Plugin for My {
    fn activate() -> Result<(), Error> { Ok(()) }
    fn deactivate() {}
    // `<plugin id>/<method>` from a client or UI plugin; params and result are JSON.
    fn handle(method: String, params: String, ctx: CallContext) -> Result<String, Error> {
        log::log(log::Level::Info, &format!("{method} in {:?}", ctx.workspace));
        match method.as_str() {
            "list" => Ok("{\"items\":[]}".into()),
            m => Err(Error::new(ErrorCode::NotFound, format!("no method {m}"))),
        }
    }
}

kumikit_plugin::export_plugin!(My);
```

`Plugin` also has `run_command` (for `[contributes] commands`) and `fire` (for timers and
schedules); unimplemented ones answer `not-found`. A provider implements
`kumikit_provider::Provider` (`list_models`, `start_session`, `send`, `end_session`) and
streams with `events::emit(&Event::TextDelta(..))`; see the `core-rust` template.

## Host calls and permissions

Every host call is checked against what the user granted; a refused one returns an error
with code `permission-denied`, and the denial shows in `kumikit plugin logs`.

| Module | Needs |
|---|---|
| `log`, `kv` (own key-value store), `settings` (own settings) | nothing |
| `process::spawn` | the program in `[permissions] spawn` |
| `files` (list, read, write, watch the workspace) | `files = "read-workspace"` or `"workspace"` |
| `secrets` | the names in `[permissions] secrets` |
| `http` (outgoing `https`) | the hosts in `[permissions] network` |
| `topics::publish` | the topic in `[contributes] topics` |
| `confirm::ask` (ask the user before something destructive) | nothing |
| `timers`, schedules | `schedules = true` |
| `client` (threads, workspaces) | `client` and `workspaces` |

WASI gives clocks, random numbers and the plugin's own data directory as `/data`; there
are no sockets, environment variables or other files. Calls have a time limit (10 s by
default, `[limits] call-timeout-s`) and memory a cap (`memory-mb`).

The exact interfaces are `kumikit plugin docs wit`; the manifest is `manifest-core`.
