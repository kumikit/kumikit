# An agent provider for an ACP agent

A provider for an agent that speaks the [Agent Client Protocol](https://agentclientprotocol.com):
a `plugin.toml` with no code. Kumikit's ACP backend starts the program, talks ACP to it,
and shows its turns, tool calls and approvals in the app.

## Make it yours

1. In `package/plugin.toml`, set `command` (and `args`) in the provider's `acp` table to
   the agent's program, and list the same program in `[permissions] spawn`. The program
   must be on the `PATH` of the core.
2. Set the provider's `name`, and the plugin's name and description.
3. If the agent needs an API key, add `secret-env = { API_KEY = "my-agent-api-key" }` to
   the `acp` table and `secrets = ["my-agent-api-key"]` to `[permissions]`; users set it
   in Settings. `kumikit plugin docs provider-acp` lists every field.

## Try it

```sh
kumikit plugin check package
kumikit plugin add package --replace
```

Start a thread with the provider in the app. `kumikit plugin docs publish` explains
signing and publishing.
