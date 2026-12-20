# plugin.toml for core plugins

```toml
id = "local.my-plugin"          # <publisher>.<name>: lowercase letters, digits, dashes
name = "My plugin"
version = "0.1.0"               # semver
description = "One line."
license = "MIT"
repository = "https://github.com/you/my-plugin"
kind = ["integration"]          # provider | tool | integration
api = "{{plugin_api_range}}"                    # the kernel plugin API it targets

[runtime]                       # omit for a manifest-only ACP provider
wasm = "plugin.wasm"            # the component; its exports say whether it is a provider

[activation]                    # extra triggers; contributions activate it on use
on = ["startup"]                # or "schedule:<cron>" with schedules = true

[permissions]                   # what the user grants; shown in plain words
spawn = []                      # bare program names
pty = []                        # bare program names or "$SHELL"
network = []                    # https hosts (host or host:port)
files = "none"                  # none | read-workspace | workspace
secrets = []                    # secret names
tools = false                   # its agents may use other plugins' tools
client = []                     # client operations for `core.request`, e.g. "threads.read"
workspaces = "none"             # none | linked | all
schedules = false
uses = []                       # contracts this plugin reads or calls (e.g. "kumikit.usage@1")
subscribe = []                  # bus topics to receive at `subscriber.on-event`

[limits]
memory-mb = 64
call-timeout-s = 10

[contributes]
providers = [{ id = "agent", name = "Agent", icon = "icon.svg" }]
commands = [{ id = "refresh", title = "Refresh", scope = "workspace" }]
settings = "settings.schema.json"
methods = [{ name = "list", scope = "workspace" }]   # called as <id>/list
topics = [{ name = "changes", scope = "workspace" }] # plugin:<id>/changes/<workspace>
tools = [{ name = "get", title = "Get", description = "…", input = "tools/get.json", effect = "read" }]
tool-instructions = "Use local_my_plugin__get when asked for an item." # optional, ≤2048 B, needs tools
contracts = [{ id = "kumikit.usage@1", topics = ["limits"], methods = ["read-limits"] }]
```

Beyond the schema below, `kumikit plugin check` checks: the id and version formats, that
`api` includes this core's plugin API ({{plugin_api}}), that contract ids, topics and
subscriptions are valid, that the files the manifest names exist (component, icons up to
32 KiB, schemas, `contracts/*.json`), unique names, bare `spawn`/`pty` programs,
non-empty `tool-instructions` (at most 2048 bytes, only with `tools`), limits
within the caps, activation triggers, and that a settings field's `x-secret` names a
secret in `permissions.secrets`.

A settings schema is a JSON Schema for an object; `x-widget`, `x-order` and `x-secret`
(write-only, stored as a secret) are UI hints. A plugin reads its settings with the
`settings` host module.
