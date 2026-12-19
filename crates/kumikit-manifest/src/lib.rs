//! The plugin manifest, `plugin.toml` (`docs/spec/04-plugin-host.md#manifest`): parsing
//! and validation, the contracts a plugin declares, and the permissions it can be granted.
//!
//! This crate has no plugin runtime: the plugin host and the kernel build on it, and tools
//! that only read packages (the registry tool and its test fixture) use it without
//! compiling the kernel or wasmtime.

pub mod contracts;
pub mod cron;
pub mod grants;
pub mod limits;
pub mod manifest;
pub mod settings;
