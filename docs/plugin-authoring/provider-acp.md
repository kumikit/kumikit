# Agent providers for ACP agents

Many agent CLIs speak the [Agent Client Protocol](https://agentclientprotocol.com). Kumikit
ships a provider backend for them (`kumikit.provider-acp`), so a provider for such an agent
is a manifest with no code: no Rust, no build step. Start with
`kumikit plugin init provider-acp <name>`.

```toml
id = "local.my-agent"
name = "My agent"
version = "0.1.0"
kind = ["provider"]
api = "{{plugin_api_range}}"

[permissions]
spawn = ["my-agent"]                  # the program; the user grants it before it runs
tools = true                          # optional: hand Kumikit's MCP tool gateway to the agent

[contributes]
providers = [{ id = "my-agent", name = "My agent", acp = { command = "my-agent", args = ["--acp"] } }]
```

No `[runtime]`: the `acp = { … }` table hands the provider to the backend. Its fields:

- `command` (a bare program name, also listed in `[permissions] spawn`) and `args`.
- `env`: plain environment variables. `secret-env`: variable name → secret name; the
  secret names go in `[permissions] secrets`, and the user sets them in Settings.
- `models`: a fixed list of `{ id, label, capabilities }`. Without it, the backend asks the
  agent (ACP `session/new`) and falls back to `default`.
- `model-arg`: a flag that passes the chosen model on the command line (`--model`).
- `mode`: a session mode to set after opening, for agents whose default never asks for
  approval. `auth-method`: an ACP authentication method to call after `initialize`.
- `steer`: `true` for agents that accept a second prompt during a turn.
- `icon` on the provider entry: an `.svg` or `.png` in the package, at most 32 KiB.

The program runs with the user's full access, in the thread's workspace; users see that in
plain words before they grant `spawn`. To check it: `kumikit plugin check package`, then
`kumikit plugin add package --replace` and start a thread with the provider in the app.
Problems starting the agent show in `kumikit plugin logs kumikit.provider-acp` and in the
thread.
