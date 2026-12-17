//! Paths to the test plugins, built for `wasm32-wasip2` by this crate's build script.
//! A dev-dependency only; nothing shipped depends on it.

/// The smallest plugin (`test-plugins/hello`): implements `kumikit:plugin/plugin` and
/// logs on activation.
pub const HELLO_WASM: &str = env!("KUMIKIT_TEST_WASM_KUMIKIT_TEST_HELLO");

/// A deterministic provider (`test-plugins/probe`): implements
/// `kumikit:provider/plugin`; the model selects a scenario.
pub const PROBE_WASM: &str = env!("KUMIKIT_TEST_WASM_KUMIKIT_TEST_PROBE");

/// A declarative provider's plan limits reader (`test-plugins/limits`): a base-world
/// component that also exports `kumikit:usage/probe` (ADR 0035).
pub const LIMITS_WASM: &str = env!("KUMIKIT_TEST_WASM_KUMIKIT_TEST_LIMITS");

/// The limits test plugin's manifest.
pub const LIMITS_MANIFEST: &str = include_str!("../../limits/plugin.toml");

/// A plugin that drives `kumikit:host/client` from its commands (`test-plugins/client`).
pub const CLIENT_WASM: &str = env!("KUMIKIT_TEST_WASM_KUMIKIT_TEST_CLIENT");

/// The client test plugin's manifest.
pub const CLIENT_MANIFEST: &str = include_str!("../../client/plugin.toml");

/// A plugin that exercises `kumikit:host@0.3.0` (`files`, `topics`, `confirm`; ADR 0040).
pub const FILES_WASM: &str = env!("KUMIKIT_TEST_WASM_KUMIKIT_TEST_FILES");

/// The files test plugin's manifest.
pub const FILES_MANIFEST: &str = include_str!("../../files/plugin.toml");

/// A plugin that exercises `kumikit:host@0.4.0` (`pty.open`; ADR 0041).
pub const PTY_WASM: &str = env!("KUMIKIT_TEST_WASM_KUMIKIT_TEST_PTY");

/// The PTY test plugin's manifest.
pub const PTY_MANIFEST: &str = include_str!("../../pty/plugin.toml");

/// Tools for the gateway (`test-plugins/tool`): `echo`, `cwd` (read) and `touch` (write).
pub const TOOL_WASM: &str = env!("KUMIKIT_TEST_WASM_KUMIKIT_TEST_TOOL");

/// The tool test plugin's directory (manifest and schemas).
pub const TOOL_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../tool");

/// A pre-0.6 provider component (`test-plugins/legacy`) exercising the C2 adapters
/// (`usage`, `session`, `ask`).
// C3: remove
pub const LEGACY_WASM: &str = env!("KUMIKIT_TEST_WASM_KUMIKIT_TEST_LEGACY");

/// The pre-0.6 legacy test plugin's manifest.
// C3: remove
pub const LEGACY_MANIFEST: &str = include_str!("../../legacy/plugin.toml");

/// The fake agent program (`test-plugins/fake-acp-agent`), built for the host.
pub const FAKE_ACP_AGENT: &str = env!("KUMIKIT_TEST_BIN_FAKE_ACP_AGENT");

/// A stand-in for `ssh` (`test-plugins/fake-ssh`), built for the host.
pub const FAKE_SSH: &str = env!("KUMIKIT_TEST_BIN_FAKE_SSH");

/// The cuttable network proxy (`test-plugins/net-cut`), built for the host.
pub const NET_CUT: &str = env!("KUMIKIT_TEST_BIN_NET_CUT");

/// The `kumikit.provider-acp` plugin's component (`plugins/provider-acp`).
pub const PROVIDER_ACP_WASM: &str = env!("KUMIKIT_TEST_WASM_KUMIKIT_PROVIDER_ACP");

/// The `kumikit.provider-acp` plugin's directory (manifest and schema).
pub const PROVIDER_ACP_DIR: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/provider-acp");

/// The `kumikit.threads` plugin's component (`plugins/threads`).
pub const THREADS_WASM: &str = env!("KUMIKIT_TEST_WASM_KUMIKIT_THREADS");

/// The `kumikit.threads` plugin's directory (manifest and tool schemas).
pub const THREADS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/threads");

/// The `kumikit.plugin-dev` plugin's component (`plugins/plugin-dev`).
pub const PLUGIN_DEV_WASM: &str = env!("KUMIKIT_TEST_WASM_KUMIKIT_PLUGIN_DEV");

/// The `kumikit.plugin-dev` plugin's directory (manifest and tool schema).
pub const PLUGIN_DEV_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/plugin-dev");

/// The `kumikit.usage` plugin's component (`plugins/usage`).
pub const USAGE_WASM: &str = env!("KUMIKIT_TEST_WASM_KUMIKIT_USAGE");

/// The `kumikit.usage` plugin's directory (manifest).
pub const USAGE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/usage");
