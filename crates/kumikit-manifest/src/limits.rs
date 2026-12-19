//! Per-instance limits a manifest can raise, up to the core's caps
//! (`[limits]` in the manifest, `docs/spec/04-plugin-host.md#manifest`). The plugin host's engine enforces them.

use std::time::Duration;

/// Default linear memory per instance.
pub const DEFAULT_MEMORY: usize = 64 << 20;
/// The core's cap on linear memory per instance; manifests cannot ask for more.
pub const MEMORY_CAP: usize = 256 << 20;
/// Default guest time per call.
pub const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// The core's cap on guest time per call.
pub const CALL_TIMEOUT_CAP: Duration = Duration::from_secs(60);
