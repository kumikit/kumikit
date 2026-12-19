//! The `kumikit` core: transports, the JSON-RPC server and the CLI around the kernel.
//! The binary in `main.rs` is a thin wrapper over this library so tests can drive it.

/// This core's version, stamped at build time (`KUMIKIT_RELEASE_VERSION` without a leading
/// `v`, falling back to the crate version). It is the core's own: clients have theirs.
pub const VERSION: &str = env!("KUMIKIT_CORE_VERSION");

pub mod bundled;
pub mod cli;
pub mod detach;
pub mod gateway;
pub mod lock;
pub mod logwriter;
pub mod messages;
pub mod paths;
pub mod plugins;
pub mod proxy;
pub mod registry;
pub mod remote;
pub mod rpc;
pub mod serve;
pub mod signing;
pub mod stats;
pub mod theme;
pub mod transport;
pub mod update;
