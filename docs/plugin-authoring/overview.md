# Writing Kumikit plugins

Kumikit has two kinds of plugins, and a package is one or the other:

- **Core plugins** run in the core (the headless process that runs agents) as WebAssembly
  components, sandboxed and allowed only what the user granted. They contribute agent
  providers, tools for agents, plugin methods and topics for UI plugins, commands,
  settings and schedules. An agent provider for an agent that speaks ACP needs no code at
  all: it is a manifest that names the program.
- **UI plugins** (`kind = ["ui"]`) run in the client (the desktop app or the browser
  client). Most are *sandboxed panels*: an HTML page in an iframe that talks to the core
  through a narrow bridge and needs no trust prompt. *Inline modules* run in the app's page
  and must be trusted by the user.

A feature that needs both (data from the workspace, shown in a panel) is a core plugin plus
a UI plugin that lists it in `[requires] core`.

## Which one to write

| You want | Write | Topic |
|---|---|---|
| A new agent that speaks ACP (`claude-agent-acp`, `gemini --experimental-acp`, …) | a manifest-only provider | `provider-acp` |
| Any other agent, or a provider with custom logic | a Rust provider | `core-rust` |
| Tools agents can call (read a ticket, query a service) | a Rust tool plugin | `tool-plugin` |
| A panel in the sidebar, inspector, a tab, settings, or a popover | a sandboxed UI panel | `ui-panel` |
| A panel backed by workspace files, a service, or long-running work | a core plugin plus a UI panel | `core-rust`, `ui-panel` |
| A transcript renderer or something an iframe cannot do | an inline UI module | `ui-inline` |

## Do I need a core change?

Almost never. Ask these in order:

1. **Does it need a new OS primitive?** Something the sandbox cannot do with the host
   calls it has (processes, files, search, PTYs, timers, outgoing HTTP), such as a new
   kind of device or system access. → A core change, with an ADR in the Kumikit
   repository.
2. **Does it change the shape of a thread or a turn?** A new field on the thread record,
   a new kind of turn input, something the kernel must record in the thread's log. →
   A core change, with an ADR.
3. **Anything else** is a plugin:
   - data other plugins or UIs read → publish it on the **bus**, under a **contract**
     (`kumikit.usage@1`) when more than one plugin may provide it;
   - asking another plugin to do something → **plugin calls** to a contract method;
   - acting on threads like a client (read, start, send) → `core.request`, gated by
     `permissions.client`;
   - asking the user a question or for confirmation → `events.ask` with a **form**;
   - showing it → **declarative UI** (commands, views, settings), or a UI plugin.

Contracts, the bus, plugin calls, `core.request` and forms come with plugin API 0.6.
Until your SDK has them, use plugin methods (`contributes.methods`), plugin topics
(`contributes.topics`) and the confirm and client host calls for the same jobs.
Examples: with 0.6, plan limits and agent slash commands are contracts, not core
features; steering, which the kernel records in the thread's log, is a core feature.

## The loop

```sh
kumikit plugin init core-rust my-plugin      # a working project, id local.my-plugin
cd my-plugin && cat AGENTS.md                # how to build, install and debug it
./build.sh                                   # build and pack
kumikit plugin check package                 # every problem at once
kumikit plugin add package --replace         # install or reinstall into the local core
kumikit plugin logs local.my-plugin          # what the plugin logged
```

Ids are `<publisher>.<name>`. While a plugin is only for your own computer, use the
`local` publisher (`local.my-plugin`): it needs no signing key, and no registry accepts it.
Publishing needs your own publisher name and a signing key (`publish`).
