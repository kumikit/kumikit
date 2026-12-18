# WIT interfaces

Core plugins talk to the host through versioned WIT packages. The Rust SDK crates
(`kumikit-plugin`, `kumikit-provider`) wrap them, so most plugins never read WIT; it is
the exact reference for what a call takes and returns, and for plugins in other languages.

- Plugin API 0.6 consolidates every host capability into `kumikit:host@{{wit.kumikit-host}}`
  and exports into `kumikit:plugin@{{wit.kumikit-plugin}}` (`world plugin` for regular
  and tool plugins, `world provider-plugin` for agent providers).
- The host tells the world from the component's exports: a component that exports
  `kumikit:plugin/provider@{{wit.kumikit-plugin}}` is a provider. A component imports only
  what its code calls. A core runs plugin API 0.6 only: it refuses a component that
  imports or exports an earlier `kumikit:` package, and says to rebuild it.
- Published versions never change; a change is a new version. Interfaces are 0.x until
  1.0, so a new minor SDK version may need changes in your plugin.

Print a package with `kumikit plugin docs wit/<package>`, for example
`kumikit plugin docs wit/kumikit-host` or `kumikit plugin docs wit/kumikit-plugin`.
