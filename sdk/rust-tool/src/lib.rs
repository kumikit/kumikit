//! Legacy guest-side SDK for Kumikit tool plugins (`kumikit:tool/plugin@0.1.0`).
//!
//! Superseded by `kumikit-plugin` 0.2 (plugin API 0.6, ADR 0052), where tools arrive at
//! `Plugin::handle` as `tool/<name>` and `kumikit-plugin` provides `ToolResult`. Kept
//! compiling during the C2 transition; removed in C3.
// C3: remove
#![deny(missing_docs)]

/// Generated bindings for the legacy `kumikit:tool/plugin@0.1.0` world.
#[allow(missing_docs, clippy::all, unsafe_code)]
pub mod bindings {
    wit_bindgen::generate!({
        path: [
            "wit/kumikit-host@0.2.0",
            "wit/kumikit-plugin@0.2.0",
            "wit/kumikit-tool@0.1.0",
        ],
        world: "kumikit:tool/plugin",
        pub_export_macro: true,
        export_macro_name: "__export_tool_world",
        default_bindings_module: "kumikit_tool::bindings",
        generate_all,
    });
}

#[doc(hidden)]
pub use bindings::__export_tool_world;
pub use bindings::exports::kumikit::tool::tool::Guest as Tool;
pub use bindings::exports::kumikit::tool::tool::{ToolCall, ToolResult};
pub use bindings::kumikit::host::process::{self, Child, ExitStatus, SpawnRequest};
pub use bindings::kumikit::host::types::{Error, ErrorCode};
pub use bindings::kumikit::host::{kv, log, secrets, settings};
pub use bindings::kumikit::plugin::types::{CallContext, CommandResult, WorkspaceRef};

impl Error {
    /// An error with a code and a message.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Error {
            code,
            message: message.into(),
        }
    }
}

/// Legacy base plugin trait for `kumikit:tool/plugin@0.1.0`.
pub trait Plugin {
    /// Called once after each instance is created, before any other export.
    fn activate() -> Result<(), Error>;
    /// Called before an instance is dropped.
    fn deactivate();
    /// A plugin method (`<plugin id>/<method>`).
    fn handle(method: String, params: String, ctx: CallContext) -> Result<String, Error> {
        let _ = (params, ctx);
        Err(Error::new(
            ErrorCode::NotFound,
            format!("no method {method}"),
        ))
    }
    /// A command from the manifest.
    fn run_command(id: String, args: String, ctx: CallContext) -> Result<CommandResult, Error> {
        let _ = (args, ctx);
        Err(Error::new(ErrorCode::NotFound, format!("no command {id}")))
    }
    /// A schedule is due.
    fn fire(key: String, due: String) -> Result<(), Error> {
        let _ = due;
        Err(Error::new(
            ErrorCode::NotFound,
            format!("no schedule {key}"),
        ))
    }
}

impl ToolResult {
    /// A successful result with text for the agent.
    pub fn text(text: impl Into<String>) -> Self {
        ToolResult {
            text: text.into(),
            structured: None,
            is_error: false,
        }
    }

    /// A result that says the tool ran but failed.
    pub fn failed(text: impl Into<String>) -> Self {
        ToolResult {
            text: text.into(),
            structured: None,
            is_error: true,
        }
    }
}

/// Exports a type implementing [`Plugin`] and [`Tool`] as the plugin's
/// `kumikit:tool/plugin` world. Expands to nothing when not compiling for `wasm32`.
#[macro_export]
macro_rules! export_tool {
    ($ty:ident) => {
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            struct __KumikitExports;
            impl $crate::bindings::exports::kumikit::plugin::lifecycle::Guest for __KumikitExports {
                fn activate() -> Result<(), $crate::Error> {
                    <$ty as $crate::Plugin>::activate()
                }
                fn deactivate() {
                    <$ty as $crate::Plugin>::deactivate()
                }
            }
            impl $crate::bindings::exports::kumikit::plugin::rpc::Guest for __KumikitExports {
                fn handle(
                    method: String,
                    params: String,
                    ctx: $crate::CallContext,
                ) -> Result<String, $crate::Error> {
                    <$ty as $crate::Plugin>::handle(method, params, ctx)
                }
            }
            impl $crate::bindings::exports::kumikit::plugin::commands::Guest for __KumikitExports {
                fn run(
                    id: String,
                    args: String,
                    ctx: $crate::CallContext,
                ) -> Result<$crate::CommandResult, $crate::Error> {
                    <$ty as $crate::Plugin>::run_command(id, args, ctx)
                }
            }
            impl $crate::bindings::exports::kumikit::plugin::timers::Guest for __KumikitExports {
                fn fire(key: String, due: String) -> Result<(), $crate::Error> {
                    <$ty as $crate::Plugin>::fire(key, due)
                }
            }
            impl $crate::Tool for __KumikitExports {
                fn call(c: $crate::ToolCall) -> Result<$crate::ToolResult, $crate::Error> {
                    <$ty as $crate::Tool>::call(c)
                }
            }
    $crate::__export_tool_world!(__KumikitExports with_types_in $crate::bindings);
        };
        #[cfg(not(target_arch = "wasm32"))]
        const _: () = {
            let _ = <$ty as $crate::Plugin>::activate;
            let _ = <$ty as $crate::Tool>::call;
        };
    };
}
