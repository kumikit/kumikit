//! Guest-side SDK for Kumikit core plugins (plugin API 0.6, ADR 0052).
//!
//! A core plugin is a WASM component built for `wasm32-wasip2`. This crate generates the
//! bindings for Kumikit's 0.6 WIT packages (`kumikit:host@0.6.0` and
//! `kumikit:plugin@0.6.0`; copies of the repository's `wit/` packages ship in the crate's
//! own `wit/` folder) and adds typed helpers on top. See
//! [the plugin host spec](https://github.com/kumikit/kumikit/blob/main/docs/spec/04-plugin-host.md)
//! and [the providers spec](https://github.com/kumikit/kumikit/blob/main/docs/spec/05-providers.md).
//!
//! Implement [`Plugin`] and export the type with [`export_plugin!`]. Tools
//! (`tool/<name>`), commands (`command/<id>`), timers (`timer/<key>`), plugin methods
//! (`<name>`) and contract methods (`<contract>/<method>`) all dispatch to
//! [`Plugin::handle`]; bus messages and `core.request("events.subscribe", …)` events
//! arrive at [`Plugin::on_event`]. Provider plugins use the `kumikit-provider` crate
//! (`sdk/rust-provider`), which builds on this one.
//!
//! Plugin crates also build natively: the export macros expand to nothing off `wasm32`,
//! and calling a host import natively panics. Keep logic that tests should cover free of
//! host calls (see `plugins/provider-acp` for the pattern).
#![deny(missing_docs)]

pub mod contracts;
pub mod http;

use serde::{Deserialize, Serialize};

/// Generated bindings for `kumikit:plugin/plugin@0.6.0`.
#[allow(missing_docs, clippy::all, unsafe_code)]
pub mod bindings {
    wit_bindgen::generate!({
        path: ["wit/kumikit-host@0.6.0", "wit/kumikit-plugin@0.6.0"],
        world: "kumikit:plugin/plugin",
        pub_export_macro: true,
        export_macro_name: "__export_base_world",
        default_bindings_module: "kumikit_plugin::bindings",
        with: {
            "wasi:io/poll@0.2.12": wasip2::io::poll,
        },
        generate_all,
    });
}

#[doc(hidden)]
pub use bindings::__export_base_world;
pub use bindings::kumikit::host::process::{self, Child, ExitStatus, SpawnRequest};
pub use bindings::kumikit::host::types::{Error, ErrorCode};
pub use bindings::kumikit::host::{
    bus, core, events, files, kv, log, plugins, pty, search, secrets, settings, timers,
};
pub use bindings::kumikit::plugin::types::{
    BusEvent, CallContext, Caller, ProviderRef, WorkspaceRef,
};
/// `wasi:io/poll`, shared with [`http`] and [`files::Watcher`]: wait on several pollables
/// with [`poll::poll`].
pub use wasip2::io::poll;

impl Error {
    /// An error with a code and a message.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Error {
            code,
            message: message.into(),
        }
    }
}

/// JSON result returned from a `command/<id>` call in [`Plugin::handle`] (ADR 0052).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResult {
    /// Optional status message shown to the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Optional declarative view JSON string (rendered by the client).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
}

impl CommandResult {
    /// A command result with only a message.
    pub fn message(text: impl Into<String>) -> Self {
        CommandResult {
            message: Some(text.into()),
            view: None,
        }
    }

    /// A command result with a declarative view JSON string.
    pub fn view(view_json: impl Into<String>) -> Self {
        CommandResult {
            message: None,
            view: Some(view_json.into()),
        }
    }

    /// Serializes this result as the JSON string expected by `rpc.handle`.
    pub fn to_json(&self) -> Result<String, Error> {
        serde_json::to_string(self).map_err(|e| Error::new(ErrorCode::Internal, e.to_string()))
    }
}

/// JSON result returned from a `tool/<name>` call in [`Plugin::handle`] (ADR 0052).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResult {
    /// Text returned to the agent.
    pub text: String,
    /// Optional structured JSON string attached to the tool result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured: Option<String>,
    /// Whether the tool ran and reported an error to the agent.
    #[serde(default)]
    pub is_error: bool,
}

impl ToolResult {
    /// A successful tool result with text for the agent.
    pub fn text(text: impl Into<String>) -> Self {
        ToolResult {
            text: text.into(),
            structured: None,
            is_error: false,
        }
    }

    /// A tool result indicating the tool ran and failed.
    pub fn failed(text: impl Into<String>) -> Self {
        ToolResult {
            text: text.into(),
            structured: None,
            is_error: true,
        }
    }

    /// Attaches a structured JSON string to this tool result.
    pub fn with_structured(mut self, structured: impl Into<String>) -> Self {
        self.structured = Some(structured.into());
        self
    }

    /// Serializes this result as the JSON string expected by `rpc.handle`.
    pub fn to_json(&self) -> Result<String, Error> {
        serde_json::to_string(self).map_err(|e| Error::new(ErrorCode::Internal, e.to_string()))
    }
}

/// JSON params passed to a `timer/<key>` call in [`Plugin::handle`] (ADR 0052).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimerParams {
    /// RFC 3339 UTC timestamp when the schedule became due.
    pub due: String,
}

/// What every core plugin implements. Only `activate` and `deactivate` are required;
/// `handle` defaults to `not-found` and `on_event` defaults to `Ok(())`.
pub trait Plugin {
    /// Called once after each instance is created, before any other export.
    fn activate() -> Result<(), Error>;
    /// Called before an instance is dropped; keep it short.
    fn deactivate();
    /// Handles plugin methods (`<name>`), tools (`tool/<name>`), commands (`command/<id>`),
    /// timers (`timer/<key>`) and contract methods (`<contract>/<method>`).
    fn handle(method: String, params: String, ctx: CallContext) -> Result<String, Error> {
        let _ = (params, ctx);
        Err(Error::new(
            ErrorCode::NotFound,
            format!("no method {method}"),
        ))
    }
    /// Handles a bus message (from `permissions.subscribe`) or `thread:` / `workspace:`
    /// event (from `core.request("events.subscribe", …)`).
    fn on_event(event: BusEvent) -> Result<(), Error> {
        let _ = event;
        Ok(())
    }
}

/// Implements the 0.6 world's base export interfaces (`lifecycle`, `rpc`, `subscriber`)
/// for `$exports` by forwarding to `$ty`'s [`Plugin`] impl. `$b` is the bindings module.
#[doc(hidden)]
#[macro_export]
macro_rules! __forward_plugin_exports {
    ($exports:ident, $ty:ty, $b:path) => {
        use $b as __kk_b;
        impl __kk_b::exports::kumikit::plugin::lifecycle::Guest for $exports {
            fn activate() -> Result<(), $crate::Error> {
                <$ty as $crate::Plugin>::activate()
            }
            fn deactivate() {
                <$ty as $crate::Plugin>::deactivate()
            }
        }
        impl __kk_b::exports::kumikit::plugin::rpc::Guest for $exports {
            fn handle(
                method: String,
                params: String,
                ctx: $crate::CallContext,
            ) -> Result<String, $crate::Error> {
                <$ty as $crate::Plugin>::handle(method, params, ctx)
            }
        }
        impl __kk_b::exports::kumikit::plugin::subscriber::Guest for $exports {
            fn on_event(event: $crate::BusEvent) -> Result<(), $crate::Error> {
                <$ty as $crate::Plugin>::on_event(event)
            }
        }
    };
}

/// Exports a type implementing [`Plugin`] as the plugin's `kumikit:plugin/plugin@0.6.0`
/// world. Expands to nothing when not compiling for `wasm32`.
#[macro_export]
macro_rules! export_plugin {
    ($ty:ident) => {
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            struct __KumikitExports;
            $crate::__forward_plugin_exports!(__KumikitExports, $ty, $crate::bindings);
    $crate::__export_base_world!(__KumikitExports with_types_in $crate::bindings);
        };
        // Natively, still check the trait bound and mark the type as used.
        #[cfg(not(target_arch = "wasm32"))]
        const _: () = {
            let _ = <$ty as $crate::Plugin>::activate;
        };
    };
}
