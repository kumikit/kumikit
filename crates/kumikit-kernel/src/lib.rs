//! Kumikit kernel: domain model, event log, storage and the internal provider trait.
//! See `docs/spec/03-kernel.md`.

pub mod bus;
pub mod client_tools;
pub mod clock;
pub mod defer;
pub mod devices;
pub mod error;
pub mod files;
pub mod fold;
pub mod forms;
pub mod gateway;
mod git;
pub mod grants;
pub mod handoff;
mod kernel;
pub mod plugin_logs;
pub mod plugins;
pub mod ports;
pub mod process;
pub mod provider;
pub mod questions;
pub mod redact;
pub mod repo;
pub mod schedule;
pub mod secrets;
pub mod store;
mod turns;
pub mod usage;

pub use error::{KernelError, KernelResult};
pub use kernel::{
    CORE_RESTARTED, Kernel, KernelConfig, KernelStats, PluginTopicMessage, ThreadSubscription,
};
