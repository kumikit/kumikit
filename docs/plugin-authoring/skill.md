---
name: kumikit-plugins
description: Create, build, install, debug and publish Kumikit plugins (core plugins in Rust/WASM, ACP agent providers, tools for agents, and UI panels). Use when asked to make or change a Kumikit plugin, a plugin.toml, or a Kumikit provider, tool or panel.
---

# Kumikit plugins

The `kumikit` command carries guides that match the installed version. Read them instead of
guessing: `kumikit plugin docs <topic>`.

## Start

```sh
kumikit plugin init <kind> <name> [--id <publisher>.<name>]
```

Kinds:

{{templates}}

The project has an `AGENTS.md` with its build, install and debug commands.

## Loop

```sh
./build.sh
kumikit plugin check <package folder>
kumikit plugin add <package folder> --replace
kumikit plugin logs <id>
```

UI plugins need **Reload** in the app after `add`.

## Topics

{{topics}}
