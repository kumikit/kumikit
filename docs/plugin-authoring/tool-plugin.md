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
worlds = ["kumikit:tool/plugin@{{wit.kumikit-tool}}"]
[permissions]
network = ["tickets.example.com"]
[contributes]
tools = [
  { name = "get", title = "Get ticket", description = "Reads a ticket by number.", input = "tools/get.json", effect = "read" },
]
```

`input` is a JSON Schema file in the package (an object schema); the kernel validates
input against it before the call. `effect` is `read` or `write` (the default). An agent
sees the tool as `<plugin id with "." and "-" as "_">__<name>`, at most 64 characters.

```rust
// Cargo.toml: kumikit-tool = "{{tool_sdk_req}}", serde_json = "1"
use kumikit_tool::{Error, ErrorCode, Plugin, Tool, ToolCall, ToolResult};

struct Tickets;

impl Plugin for Tickets {
    fn activate() -> Result<(), Error> { Ok(()) }
    fn deactivate() {}
}

impl Tool for Tickets {
    fn call(call: ToolCall) -> Result<ToolResult, Error> {
        // call.input is JSON; call.thread and call.workspace_root say who asks.
        match call.name.as_str() {
            "get" => Ok(ToolResult::text("ticket 1: open")),
            other => Err(Error::new(ErrorCode::NotFound, format!("no tool {other}"))),
        }
    }
}

kumikit_tool::export_tool!(Tickets);
```

`ToolResult { text, structured, is_error }`: `structured` is optional JSON, and `is_error`
reports a tool that ran but failed. Input and result are at most 1 MiB, and a call at most
5 minutes. Build and pack as in `core-rust` (for example, start from
`kumikit plugin init core-rust` and change the crate, world and manifest).
