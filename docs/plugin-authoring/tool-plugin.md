# Tools for agents

A tool plugin contributes tools that agents call over MCP through Kumikit's tool gateway.
Agents get them only when their provider is granted `tools`; a `write` tool asks the user
for approval in the running turn.

```toml
id = "local.tickets"
name = "Tickets"
version = "0.1.0"
kind = ["tool"]
api = "{{plugin_api_range}}"
[runtime]
wasm = "plugin.wasm"
[permissions]
network = ["tickets.example.com"]
[contributes]
tool-instructions = "Use local_tickets__get whenever the user mentions a ticket number."
tools = [
  { name = "get", title = "Get ticket", description = "Reads a ticket by number.", input = "tools/get.json", effect = "read" },
]
```

`input` is a JSON Schema file in the package (an object schema); the kernel validates
input against it before the call. `effect` is `read` or `write` (the default). Optional
`tool-instructions` (at most 2048 bytes) is included in the MCP gateway's `initialize`
response so agents know when to load and call your tools even when their client defers
MCP tool schemas behind tool search. An agent sees the tool as `<plugin id with "." and
"-" as "_">__<name>`, at most 64 characters.

```rust
// Cargo.toml: kumikit-plugin = "{{plugin_sdk_req}}", serde_json = "1"
use kumikit_plugin::{CallContext, Error, ErrorCode, Plugin, ToolResult};

struct Tickets;

impl Plugin for Tickets {
    fn activate() -> Result<(), Error> { Ok(()) }
    fn deactivate() {}

    fn handle(method: String, params: String, ctx: CallContext) -> Result<String, Error> {
        // Tool calls arrive as `tool/<name>`; `params` is JSON, and `ctx.thread` /
        // `ctx.workspace` say who asks.
        let _ = (params, ctx);
        match method.as_str() {
            "tool/get" => ToolResult::text("ticket 1: open").to_json(),
            other => Err(Error::new(ErrorCode::NotFound, format!("no method {other}"))),
        }
    }
}

kumikit_plugin::export_plugin!(Tickets);
```

`ToolResult { text, structured, is_error }`: `structured` is optional JSON (`structuredContent`
in MCP), and `is_error` reports a tool that ran but failed. Note that MCP clients that
prefer `structuredContent` over `content` may show only `structured` to the model when
present — either make `structured` self-contained (including any main text output) or
leave it `None`. Input and result are at most 1 MiB, and a call at most 5 minutes. Build
and pack as in `core-rust`.
