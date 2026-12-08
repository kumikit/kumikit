# WIT interfaces

Core plugins talk to the host through versioned WIT packages. The Rust SDK crates
(`kumikit-plugin`, `kumikit-provider`, `kumikit-tool`) wrap them, so most plugins never
read WIT; it is the exact reference for what a call takes and returns, and for plugins in
other languages.

- A plugin names its worlds in `[runtime] worlds`: `kumikit:plugin/plugin@{{wit.kumikit-plugin}}` (the
  base world), `kumikit:provider/plugin@{{wit.kumikit-provider}}` (providers),
  `kumikit:tool/plugin@{{wit.kumikit-tool}}` (tools). A provider may add the usage reader world
  `kumikit:usage/reader@{{wit.kumikit-usage}}`.
- Host packages (`kumikit:host@0.2.0`, `@0.3.0`, `@0.4.0`, …) are additive: each later
  version adds interfaces (files, topics, confirm, pty, …) and every one is linked for
  every world. A component imports only what its code calls.
- Published versions never change; a change is a new version. Interfaces are 0.x until
  1.0, so a new minor SDK version may need changes in your plugin.

Print a package with `kumikit plugin docs wit/<package>`, for example
`kumikit plugin docs wit/kumikit-host` (every current version) or
`kumikit plugin docs wit/kumikit-host@0.3.0`.
