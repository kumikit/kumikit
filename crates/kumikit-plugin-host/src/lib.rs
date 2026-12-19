//! Kumikit plugin host: runs core plugins as WASM components. See
//! `docs/spec/04-plugin-host.md`.

pub mod bus_router;
pub mod engine;
pub mod lifecycle;
pub mod manager;
/// `.kkp` packages, from the shared `kumikit-package` crate.
pub use kumikit_manifest::{contracts, manifest};
pub use kumikit_package as package;
pub mod runtime;
pub mod settings;
