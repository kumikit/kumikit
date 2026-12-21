//! The Kumikit desktop shell ([06-client](../../../docs/spec/06-client.md)): serving the
//! UI, finding or starting the local core, the connection bridge, remote profiles and
//! the client plugin store. The logic lives here so it is tested without a window; `main.rs` wires it into
//! Tauri.

/// This desktop app's version, stamped at build time (`KUMIKIT_RELEASE_VERSION` without a
/// leading `v`, falling back to the crate version). The core has its own (ADR 0053).
pub const VERSION: &str = env!("KUMIKIT_DESKTOP_VERSION");

/// Serving UI files; shared with the core (`kumikit-assets`).
pub use kumikit_assets as assets;
pub mod automate;
pub mod bridge;
pub mod chrome;
pub mod client_registry;
pub mod connections;
pub mod external;
pub mod local;
pub mod profiles;
pub mod proxy;
pub mod remote;
pub mod secrets;
pub mod ssh;
pub mod ssh_install;
pub mod store;
#[cfg(feature = "test-hooks")]
pub mod test_hooks;
pub mod transport;
pub mod updater;
pub mod webview;
pub mod wsl;
