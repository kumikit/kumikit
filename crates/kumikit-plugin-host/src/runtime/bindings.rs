//! Host bindings for the two worlds of plugin API 0.6 (ADR 0052). The provider world
//! reuses the plugin world's interfaces, so one `HostState` implementation serves both.

/// `kumikit:plugin/plugin@0.6.0`.
#[allow(missing_docs, clippy::all)]
pub mod plugin {
    wasmtime::component::bindgen!({
        path: [
            "../../wit/kumikit-host@0.6.0",
            "../../wit/kumikit-plugin@0.6.0",
        ],
        world: "kumikit:plugin/plugin@0.6.0",
        imports: {
            "kumikit:host/files@0.6.0.[method]watcher.subscribe": async | trappable,
            default: async,
        },
        exports: { default: async },
        with: {
            "kumikit:host/process@0.6.0.child": crate::runtime::host::ChildRes,
            "kumikit:host/files@0.6.0.watcher": crate::runtime::files::WatchRes,
            "wasi:io/poll": wasmtime_wasi::p2::bindings::io::poll,
        },
    });
}

/// `kumikit:plugin/provider-plugin@0.6.0`.
#[allow(missing_docs, clippy::all)]
pub mod provider {
    wasmtime::component::bindgen!({
        path: [
            "../../wit/kumikit-host@0.6.0",
            "../../wit/kumikit-plugin@0.6.0",
        ],
        world: "kumikit:plugin/provider-plugin@0.6.0",
        imports: { default: async },
        exports: { default: async },
        with: {
            "kumikit:host/types@0.6.0": super::plugin::kumikit::host::types,
            "kumikit:host/log@0.6.0": super::plugin::kumikit::host::log,
            "kumikit:host/kv@0.6.0": super::plugin::kumikit::host::kv,
            "kumikit:host/secrets@0.6.0": super::plugin::kumikit::host::secrets,
            "kumikit:host/settings@0.6.0": super::plugin::kumikit::host::settings,
            "kumikit:host/process@0.6.0": super::plugin::kumikit::host::process,
            "kumikit:host/pty@0.6.0": super::plugin::kumikit::host::pty,
            "kumikit:host/files@0.6.0": super::plugin::kumikit::host::files,
            "kumikit:host/search@0.6.0": super::plugin::kumikit::host::search,
            "kumikit:host/timers@0.6.0": super::plugin::kumikit::host::timers,
            "kumikit:host/bus@0.6.0": super::plugin::kumikit::host::bus,
            "kumikit:host/plugins@0.6.0": super::plugin::kumikit::host::plugins,
            "kumikit:host/core@0.6.0": super::plugin::kumikit::host::core,
            "kumikit:host/events@0.6.0": super::plugin::kumikit::host::events,
            "kumikit:plugin/types@0.6.0": super::plugin::kumikit::plugin::types,
        },
    });
}
