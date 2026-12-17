//! The plugin manifest, `plugin.toml` (`docs/spec/04-plugin-host.md#manifest`).
//!
//! Parsing validates the manifest against the JSON Schema published with the SDK
//! (`sdk/schema/plugin-manifest.schema.json`), then reads it into strict types (unknown
//! fields are refused, so a typo is an error, not a silently ignored setting), and
//! [`Manifest::check`] adds the rules a schema cannot express. Every problem found is
//! reported, not only the first.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::OnceLock;

use kumikit_kernel::grants::{FilesGrant, Grants};
use serde::Deserialize;

use crate::engine::{CALL_TIMEOUT_CAP, MEMORY_CAP};

/// The kernel plugin API version; a manifest's `api` range must include it.
pub const PLUGIN_API: semver::Version = semver::Version::new(0, 6, 0);
/// Previous plugin API kept working through adapters during C2.
// C3: remove
pub const LEGACY_PLUGIN_API: semver::Version = semver::Version::new(0, 2, 0);

/// The base world.
pub const WORLD_PLUGIN: &str = "kumikit:plugin/plugin@0.2.0";
/// The provider world.
pub const WORLD_PROVIDER: &str = "kumikit:provider/plugin@0.2.0";
/// The tool world.
pub const WORLD_TOOL: &str = "kumikit:tool/plugin@0.1.0";
/// The provider world with steering (ADR 0028): listed next to [`WORLD_PROVIDER`] by
/// providers that import `kumikit:turn/input`.
pub const WORLD_PROVIDER_STEER: &str = "kumikit:turn/provider@0.1.0";
/// The on-demand plan limits reader (ADR 0035): listed next to [`WORLD_PROVIDER`] or
/// [`WORLD_PLUGIN`] by a plugin whose component also exports `kumikit:usage/probe`.
pub const WORLD_USAGE_READER: &str = "kumikit:usage/reader@0.1.0";
/// Worlds this host can run.
pub const WORLDS: &[&str] = &[
    WORLD_PLUGIN,
    WORLD_PROVIDER,
    WORLD_TOOL,
    WORLD_PROVIDER_STEER,
    WORLD_USAGE_READER,
];

/// Manifest file name inside a package.
pub const MANIFEST_FILE: &str = "plugin.toml";

/// The manifest schema, as published in `sdk/schema/`.
pub const SCHEMA: &str = include_str!("../../../sdk/schema/plugin-manifest.schema.json");

fn schema_validator() -> Result<&'static jsonschema::Validator, ManifestError> {
    static VALIDATOR: OnceLock<Result<jsonschema::Validator, String>> = OnceLock::new();
    VALIDATOR
        .get_or_init(|| {
            let schema: serde_json::Value =
                serde_json::from_str(SCHEMA).map_err(|e| e.to_string())?;
            jsonschema::validator_for(&schema).map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| ManifestError::one(format!("the manifest schema is broken: {e}")))
}

/// Validates `instance` against a JSON Schema; returns one message per problem, each
/// prefixed with where it is (`/permissions/spawn/0: …`).
pub fn schema_problems(
    validator: &jsonschema::Validator,
    instance: &serde_json::Value,
) -> Vec<String> {
    validator
        .iter_errors(instance)
        .map(|e| {
            let at = e.instance_path().to_string();
            if at.is_empty() {
                e.to_string()
            } else {
                format!("{at}: {e}")
            }
        })
        .collect()
}

/// Checks a delegated provider entry's table (`acp = { … }`) against the schema its
/// backend publishes. `schema` is the schema file's JSON text.
pub fn check_backend_entry(schema: &str, entry: &serde_json::Value) -> Result<(), ManifestError> {
    let schema: serde_json::Value = serde_json::from_str(schema)
        .map_err(|e| ManifestError::one(format!("backend schema is not JSON: {e}")))?;
    let validator = jsonschema::validator_for(&schema)
        .map_err(|e| ManifestError::one(format!("backend schema is not a JSON Schema: {e}")))?;
    let problems = schema_problems(&validator, entry);
    if problems.is_empty() {
        Ok(())
    } else {
        Err(ManifestError { problems })
    }
}

/// A manifest that could not be read, with every problem found.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid plugin manifest: {}", .problems.join("; "))]
pub struct ManifestError {
    /// What is wrong, one entry per problem.
    pub problems: Vec<String>,
}

impl ManifestError {
    fn one(problem: impl Into<String>) -> Self {
        ManifestError {
            problems: vec![problem.into()],
        }
    }
}

/// What a plugin is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// Drives an agent.
    Provider,
    /// Contributes tools.
    Tool,
    /// A bot.
    Bot,
    /// An integration.
    Integration,
    /// A UI plugin (installed on clients, not cores).
    Ui,
    /// A theme (installed on clients, not cores).
    Theme,
}

/// A parsed `plugin.toml`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Manifest {
    /// `<publisher>.<name>`.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Semver version.
    pub version: String,
    /// One-line description.
    #[serde(default)]
    pub description: Option<String>,
    /// SPDX licence expression.
    #[serde(default)]
    pub license: Option<String>,
    /// Source repository URL.
    #[serde(default)]
    pub repository: Option<String>,
    /// What the plugin is.
    pub kind: Vec<Kind>,
    /// The kernel plugin API range it targets.
    pub api: String,
    /// The component, if the plugin has code.
    #[serde(default)]
    pub runtime: Option<Runtime>,
    /// Extra activation triggers.
    #[serde(default)]
    pub activation: Activation,
    /// Requested permissions.
    #[serde(default)]
    pub permissions: Permissions,
    /// Requested limits.
    #[serde(default)]
    pub limits: Limits,
    /// Contributions.
    #[serde(default)]
    pub contributes: Contributes,
}

/// `[runtime]`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Runtime {
    /// Component file, relative to the package root.
    #[serde(default)]
    pub wasm: Option<String>,
    /// A sidecar command (not supported yet; refused by [`Manifest::check`]).
    #[serde(default)]
    pub sidecar: Option<toml::Value>,
    /// Worlds the component implements.
    #[serde(default)]
    pub worlds: Vec<String>,
}

/// `[activation]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Activation {
    /// Triggers: `startup`, `workspace`, `rpc`, `provider:<id>`, `command:<id>`,
    /// `schedule:<cron>`.
    #[serde(default)]
    pub on: Vec<String>,
}

/// Workspace file access requested.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Files {
    /// None.
    #[default]
    None,
    /// Read.
    ReadWorkspace,
    /// Read and write.
    Workspace,
}

/// A bus topic subscription requested in `[permissions] subscribe` (ADR 0052).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscribeEntry {
    /// Full topic string (`contract:<id>/<name>`, `plugin:<id>/<name>`, or `kernel:<name>`).
    pub topic: String,
    /// When true (the default), a message activates the plugin if it is not loaded.
    #[serde(default = "default_true")]
    pub activate: bool,
}

fn default_true() -> bool {
    true
}

/// `[permissions]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Permissions {
    /// Programs it may start (bare names).
    #[serde(default)]
    pub spawn: Vec<String>,
    /// Programs it may open in an interactive PTY (bare names or `"$SHELL"`).
    #[serde(default)]
    pub pty: Vec<String>,
    /// Hosts it may connect to.
    #[serde(default)]
    pub network: Vec<String>,
    /// Workspace file access.
    #[serde(default)]
    pub files: Files,
    /// Secret names it may read.
    #[serde(default)]
    pub secrets: Vec<String>,
    /// Whether it may hand other plugins' tools to its agent.
    #[serde(default)]
    pub tools: bool,
    /// Client operations (`kumikit:host/client` / `core.request`).
    #[serde(default)]
    pub client: Vec<String>,
    /// Where client operations and `kernel:` subscriptions may act.
    #[serde(default)]
    pub workspaces: WorkspacesAccess,
    /// Whether it may run on a schedule.
    #[serde(default)]
    pub schedules: bool,
    /// Contracts whose topics it reads (`bus.current`) and whose methods it calls (`plugins.*`).
    #[serde(default)]
    pub uses: Vec<String>,
    /// Bus topics delivered to `subscriber.on-event`.
    #[serde(default)]
    pub subscribe: Vec<SubscribeEntry>,
}

/// `permissions.workspaces`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspacesAccess {
    /// Nowhere.
    #[default]
    None,
    /// The workspaces the user links to the plugin.
    Linked,
    /// Every workspace.
    All,
}

/// The client operations a plugin can ask for.
pub const CLIENT_OPS: &[&str] = &[
    "workspaces.list",
    "threads.read",
    "threads.create",
    "threads.send",
    "threads.steer",
    "threads.defer",
    "threads.queue",
    "threads.title.suggest",
    "threads.cancel",
    "approvals.respond",
];

impl Permissions {
    /// The grants these permissions ask for.
    pub fn to_grants(&self) -> Grants {
        Grants {
            spawn: self.spawn.iter().cloned().collect(),
            pty: self.pty.iter().cloned().collect(),
            network: self.network.iter().cloned().collect(),
            files: match self.files {
                Files::None => FilesGrant::None,
                Files::ReadWorkspace => FilesGrant::ReadWorkspace,
                Files::Workspace => FilesGrant::Workspace,
            },
            secrets: self.secrets.iter().cloned().collect(),
            tools: self.tools,
            client: self.client.iter().cloned().collect(),
            workspaces: match self.workspaces {
                WorkspacesAccess::None => kumikit_kernel::grants::WorkspacesGrant::None,
                WorkspacesAccess::Linked => kumikit_kernel::grants::WorkspacesGrant::Linked,
                WorkspacesAccess::All => kumikit_kernel::grants::WorkspacesGrant::All,
            },
            schedules: self.schedules,
            uses: self.uses.iter().cloned().collect(),
            subscribe: self
                .subscribe
                .iter()
                .map(|s| kumikit_kernel::grants::SubscribeGrant {
                    topic: s.topic.clone(),
                    activate: s.activate,
                })
                .collect(),
        }
    }
}

/// `[limits]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Limits {
    /// Linear memory per instance, in MiB.
    #[serde(default)]
    pub memory_mb: Option<u32>,
    /// Guest time per call, in seconds.
    #[serde(default)]
    pub call_timeout_s: Option<u32>,
}

/// `[contributes]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Contributes {
    /// Providers.
    #[serde(default)]
    pub providers: Vec<ProviderEntry>,
    /// Commands.
    #[serde(default)]
    pub commands: Vec<CommandEntry>,
    /// Settings schema file.
    #[serde(default)]
    pub settings: Option<String>,
    /// Backend keys this plugin serves for other plugins' provider entries.
    #[serde(default)]
    pub provider_backends: Vec<BackendEntry>,
    /// Plugin methods, called as `<plugin id>/<name>`.
    #[serde(default)]
    pub methods: Vec<MethodEntry>,
    /// Plugin-owned event topics (`plugin:<plugin id>/<name>[/<workspace>]`; ADR 0040).
    #[serde(default)]
    pub topics: Vec<TopicEntry>,
    /// Tools for the tool gateway.
    #[serde(default)]
    pub tools: Vec<ToolEntry>,
    /// Contracts this plugin provides (topics it publishes and methods it serves; ADR 0052).
    #[serde(default)]
    pub contracts: Vec<ContractEntry>,
}

/// A contract this plugin provides in `[contributes] contracts` (ADR 0052).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractEntry {
    /// Contract id (`<publisher>.<name>@<major>`).
    pub id: String,
    /// Topic names from this contract that the plugin publishes.
    #[serde(default)]
    pub topics: Vec<String>,
    /// Method names from this contract that the plugin serves.
    #[serde(default)]
    pub methods: Vec<String>,
}

/// Whether a tool only reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Effect {
    /// It only reads; runs without asking.
    Read,
    /// It may change things; needs an approval.
    #[default]
    Write,
}

/// A tool for the tool gateway.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolEntry {
    /// `[a-z0-9_]{1,32}`.
    pub name: String,
    /// Shown to people.
    pub title: String,
    /// Shown to the agent.
    pub description: String,
    /// JSON Schema file of its arguments.
    pub input: String,
    /// `read` or `write` (the default).
    #[serde(default)]
    pub effect: Effect,
}

/// A tool name: `[a-z0-9_]`, 1 to 32 characters. UI plugins' tools follow the same rule.
pub fn is_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A tool's MCP name: the plugin id with `.` and `-` as `_`, `__`, the tool's name.
pub fn mcp_tool_name(plugin: &str, tool: &str) -> String {
    format!("{}__{tool}", plugin.replace(['.', '-'], "_"))
}

/// What a method or command acts for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scope {
    /// The core: no workspace.
    #[default]
    Core,
    /// The workspace it is called in; the plugin acts for it.
    Workspace,
}

/// A plugin method.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodEntry {
    /// The name after `<plugin id>/`.
    pub name: String,
    /// What it acts for.
    #[serde(default)]
    pub scope: Scope,
}

/// A plugin-owned event topic (`plugin:<plugin id>/<name>[/<workspace>]`; ADR 0040).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicEntry {
    /// The name after `<plugin id>/`.
    pub name: String,
    /// Whether events are scoped to the core or to a workspace.
    #[serde(default)]
    pub scope: Scope,
}

/// A provider entry. Keys other than `id` and `name` name a provider backend.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ProviderEntry {
    /// Local id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Icon: an SVG or PNG file inside the package, at most [`ICON_MAX_BYTES`] (ADR 0033).
    #[serde(default)]
    pub icon: Option<String>,
    /// At most one backend key and its table.
    #[serde(flatten)]
    pub backend: BTreeMap<String, serde_json::Value>,
}

impl ProviderEntry {
    /// The backend key and its table, if the entry is delegated.
    pub fn backend(&self) -> Option<(&str, &serde_json::Value)> {
        self.backend.iter().next().map(|(k, v)| (k.as_str(), v))
    }
}

/// A command entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandEntry {
    /// Command id.
    pub id: String,
    /// Title shown to users.
    pub title: String,
    /// What it acts for.
    #[serde(default)]
    pub scope: Scope,
    /// A UI condition for showing it (`docs/spec/07-ui-plugins.md`).
    #[serde(default)]
    pub when: Option<String>,
}

/// A provider backend this plugin serves.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendEntry {
    /// The key provider entries use.
    pub key: String,
    /// JSON Schema file for the entries' tables.
    #[serde(default)]
    pub schema: Option<String>,
}

/// A method, command or tool name: `[a-z][a-z0-9_.-]*`, at most 64 characters.
pub fn is_name(s: &str) -> bool {
    s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
}

fn is_word(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

/// `<publisher>.<name>`, each `[a-z0-9-]+`.
pub fn is_plugin_id(id: &str) -> bool {
    match id.split_once('.') {
        Some((publisher, name)) => is_word(publisher) && is_word(name),
        None => false,
    }
}

/// Whether `s` is a valid secret name (`[A-Za-z0-9._-]`, not empty).
pub fn is_secret_name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// A bare program name: no path separators or drive prefix.
fn is_program_name(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', ':', '\0'])
}

/// A path inside the package: relative, no `..`.
fn is_package_path(s: &str) -> bool {
    let p = Path::new(s);
    !s.is_empty()
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

impl Manifest {
    /// Parses `plugin.toml` text: TOML syntax, then the JSON Schema, then the types.
    pub fn parse(text: &str) -> Result<Manifest, ManifestError> {
        let value: toml::Value =
            toml::from_str(text).map_err(|e| ManifestError::one(e.message().to_owned()))?;
        let json = serde_json::to_value(&value).map_err(|e| ManifestError::one(e.to_string()))?;
        let problems = schema_problems(schema_validator()?, &json);
        if !problems.is_empty() {
            return Err(ManifestError { problems });
        }
        serde_json::from_value(json).map_err(|e| ManifestError::one(e.to_string()))
    }

    /// Reads an installed plugin's manifest: strict types and the semantic rules, but not
    /// the JSON Schema, which [`Manifest::load`] already applied at install. Starting the
    /// schema validator costs about 3 MB, which a core that only lists its plugins should
    /// not pay.
    pub fn load_installed(package: &Path) -> Result<Manifest, ManifestError> {
        let text = std::fs::read_to_string(package.join(MANIFEST_FILE))
            .map_err(|e| ManifestError::one(format!("cannot read {MANIFEST_FILE}: {e}")))?;
        let manifest: Manifest =
            toml::from_str(&text).map_err(|e| ManifestError::one(e.message().to_owned()))?;
        manifest.check(Some(package))?;
        Ok(manifest)
    }

    /// Parses and checks a manifest inside an unpacked package at `package`.
    pub fn load(package: &Path) -> Result<Manifest, ManifestError> {
        let text = std::fs::read_to_string(package.join(MANIFEST_FILE))
            .map_err(|e| ManifestError::one(format!("cannot read {MANIFEST_FILE}: {e}")))?;
        let manifest = Manifest::parse(&text)?;
        manifest.check(Some(package))?;
        Ok(manifest)
    }

    /// The parsed version.
    pub fn semver(&self) -> Option<semver::Version> {
        semver::Version::parse(&self.version).ok()
    }

    /// Whether this manifest targets plugin API 0.6 (`api` accepts [`PLUGIN_API`]).
    pub fn is_api_0_6(&self) -> bool {
        semver::VersionReq::parse(&self.api).is_ok_and(|req| req.matches(&PLUGIN_API))
    }

    /// The world to link the component as: the provider world if it is declared,
    /// otherwise the base world. `None` for a plugin without a component or for a 0.6
    /// component whose world is read from its exports instead of `runtime.worlds`.
    pub fn world(&self) -> Option<&'static str> {
        let rt = self.runtime.as_ref()?;
        rt.wasm.as_ref()?;
        if rt.worlds.is_empty() && self.is_api_0_6() {
            return None;
        }
        Some(if rt.worlds.iter().any(|w| w == WORLD_PROVIDER) {
            WORLD_PROVIDER
        } else if rt.worlds.iter().any(|w| w == WORLD_TOOL) {
            WORLD_TOOL
        } else {
            WORLD_PLUGIN
        })
    }

    /// Whether its component exports the plan limits reader (ADR 0035).
    pub fn reads_limits(&self) -> bool {
        self.wasm().is_some()
            && self
                .runtime
                .as_ref()
                .is_some_and(|r| r.worlds.iter().any(|w| w == WORLD_USAGE_READER))
    }

    /// What it asks for, in protocol form: permissions plus limits raised above the
    /// defaults (what install shows and the registry copies).
    pub fn requested(&self) -> kumikit_protocol::methods::Permissions {
        use kumikit_protocol::methods::{FilesAccess, Limits as PLimits, Permissions as P};
        let sorted = |v: &[String]| {
            let mut v = v.to_vec();
            v.sort();
            v.dedup();
            v
        };
        let l = self.limits;
        P {
            spawn: sorted(&self.permissions.spawn),
            pty: sorted(&self.permissions.pty),
            network: sorted(&self.permissions.network),
            files: match self.permissions.files {
                Files::None => FilesAccess::None,
                Files::ReadWorkspace => FilesAccess::ReadWorkspace,
                Files::Workspace => FilesAccess::Workspace,
            },
            secrets: sorted(&self.permissions.secrets),
            tools: self.permissions.tools,
            client: sorted(&self.permissions.client),
            workspaces: match self.permissions.workspaces {
                WorkspacesAccess::None => kumikit_protocol::methods::WorkspacesAccess::None,
                WorkspacesAccess::Linked => kumikit_protocol::methods::WorkspacesAccess::Linked,
                WorkspacesAccess::All => kumikit_protocol::methods::WorkspacesAccess::All,
            },
            schedules: self.permissions.schedules,
            uses: sorted(&self.permissions.uses),
            subscribe: {
                let mut v: Vec<_> = self
                    .permissions
                    .subscribe
                    .iter()
                    .map(|s| kumikit_protocol::methods::SubscribePermission {
                        topic: s.topic.clone(),
                        activate: s.activate,
                    })
                    .collect();
                v.sort();
                v.dedup();
                v
            },
            limits: (l.memory_mb.is_some() || l.call_timeout_s.is_some()).then_some(PLimits {
                memory_mb: l.memory_mb,
                call_timeout_s: l.call_timeout_s,
            }),
        }
    }

    /// Whether the plugin has a component.
    pub fn wasm(&self) -> Option<&str> {
        self.runtime.as_ref().and_then(|r| r.wasm.as_deref())
    }

    /// Requested linear memory per instance, in bytes.
    pub fn memory_limit(&self) -> usize {
        self.limits
            .memory_mb
            .map_or(crate::engine::DEFAULT_MEMORY, |mb| (mb as usize) << 20)
    }

    /// Requested guest time per call.
    pub fn call_timeout(&self) -> std::time::Duration {
        self.limits
            .call_timeout_s
            .map_or(crate::engine::DEFAULT_CALL_TIMEOUT, |s| {
                std::time::Duration::from_secs(u64::from(s))
            })
    }

    /// Checks every rule beyond the field types. With `package`, also checks that the
    /// files the manifest names exist in it.
    pub fn check(&self, package: Option<&Path>) -> Result<(), ManifestError> {
        let mut p = Vec::new();

        if !is_plugin_id(&self.id) {
            p.push(format!(
                "id `{}` must be `<publisher>.<name>`, lowercase letters, digits and '-'",
                self.id
            ));
        }
        if self.name.trim().is_empty() {
            p.push("name is empty".into());
        }
        if self.semver().is_none() {
            p.push(format!(
                "version `{}` is not a semver version",
                self.version
            ));
        }
        let api_0_6 = match semver::VersionReq::parse(&self.api) {
            Ok(req) if req.matches(&PLUGIN_API) => true,
            // C3: remove
            Ok(req) if req.matches(&LEGACY_PLUGIN_API) => false,
            Ok(_) => {
                p.push(format!(
                    "api `{}` does not include this core's plugin API {PLUGIN_API}",
                    self.api
                ));
                false
            }
            Err(_) => {
                p.push(format!("api `{}` is not a version range", self.api));
                false
            }
        };
        if self.kind.is_empty() {
            p.push("kind is empty".into());
        }
        if self
            .kind
            .iter()
            .any(|k| matches!(k, Kind::Ui | Kind::Theme))
        {
            p.push("UI plugins and themes are installed on a client, not on a core".into());
        }

        let mut worlds = BTreeSet::new();
        match &self.runtime {
            None => {}
            Some(rt) => {
                if rt.sidecar.is_some() {
                    p.push("sidecar plugins are not supported yet".into());
                }
                match &rt.wasm {
                    None if rt.sidecar.is_none() => p.push("runtime.wasm is missing".into()),
                    None => {}
                    Some(w) if !is_package_path(w) => p.push(format!(
                        "runtime.wasm `{w}` must be a path inside the package"
                    )),
                    Some(w) => {
                        if let Some(dir) = package
                            && !dir.join(w).is_file()
                        {
                            p.push(format!("runtime.wasm `{w}` is not in the package"));
                        }
                    }
                }
                if rt.worlds.is_empty() && !api_0_6 {
                    p.push("runtime.worlds is empty".into());
                }
                for w in &rt.worlds {
                    if w == WORLD_PROVIDER_STEER && !rt.worlds.iter().any(|x| x == WORLD_PROVIDER) {
                        p.push(format!(
                            "world `{WORLD_PROVIDER_STEER}` adds steering to {WORLD_PROVIDER}: list that world too"
                        ));
                    }
                    if w == WORLD_USAGE_READER
                        && !rt
                            .worlds
                            .iter()
                            .any(|x| x == WORLD_PROVIDER || x == WORLD_PLUGIN)
                    {
                        p.push(format!(
                            "world `{WORLD_USAGE_READER}` adds a limits reader to a component: list {WORLD_PROVIDER} or {WORLD_PLUGIN} too"
                        ));
                    }
                    if WORLDS.contains(&w.as_str()) {
                        worlds.insert(w.as_str());
                    } else if w.starts_with("kumikit:") && w.ends_with("@0.1.0") {
                        p.push(format!(
                            "world `{w}` is WIT 0.1.0, which this core no longer runs: rebuild the plugin with the 0.2.0 SDK"
                        ));
                    } else {
                        p.push(format!(
                            "world `{w}` is not supported (supported: {})",
                            WORLDS.join(", ")
                        ));
                    }
                }
            }
        }

        let implicit_0_6_worlds = api_0_6
            && self
                .runtime
                .as_ref()
                .is_some_and(|rt| rt.wasm.is_some() && rt.worlds.is_empty());

        let mut provider_ids = BTreeSet::new();
        for entry in &self.contributes.providers {
            if !is_word(&entry.id) {
                p.push(format!(
                    "provider id `{}` must be lowercase letters, digits and '-'",
                    entry.id
                ));
            }
            if !provider_ids.insert(entry.id.as_str()) {
                p.push(format!("provider id `{}` appears twice", entry.id));
            }
            if let Some(icon) = &entry.icon {
                check_icon(&mut p, package, &entry.id, icon);
            }
            match entry.backend.len() {
                0 => {
                    if !implicit_0_6_worlds && !worlds.contains(WORLD_PROVIDER) {
                        p.push(format!(
                            "provider `{}` has no backend key, so the plugin must implement {WORLD_PROVIDER}",
                            entry.id
                        ));
                    }
                }
                1 => {
                    let (key, table) = entry.backend().unwrap_or(("", &serde_json::Value::Null));
                    if !is_word(key) {
                        p.push(format!(
                            "backend key `{key}` in provider `{}` is not valid",
                            entry.id
                        ));
                    }
                    if !table.is_object() {
                        p.push(format!(
                            "`{key}` in provider `{}` must be a table",
                            entry.id
                        ));
                    }
                }
                _ => p.push(format!(
                    "provider `{}` has several backend keys ({}); it may have one",
                    entry.id,
                    entry.backend.keys().cloned().collect::<Vec<_>>().join(", ")
                )),
            }
        }
        let mut keys = BTreeSet::new();
        for b in &self.contributes.provider_backends {
            if !is_word(&b.key) || b.key == "id" || b.key == "name" || b.key == "icon" {
                p.push(format!("provider backend key `{}` is not valid", b.key));
            }
            if !keys.insert(b.key.as_str()) {
                p.push(format!("provider backend key `{}` appears twice", b.key));
            }
            if !implicit_0_6_worlds && !worlds.contains(WORLD_PROVIDER) {
                p.push(format!(
                    "a plugin that serves provider backends must implement {WORLD_PROVIDER}"
                ));
            }
            if let Some(schema) = &b.schema {
                check_file(&mut p, package, "provider backend schema", schema);
            }
        }
        if let Some(settings) = &self.contributes.settings {
            check_file(&mut p, package, "settings schema", settings);
            if let Some(dir) = package
                && is_package_path(settings)
                && let Ok(text) = std::fs::read_to_string(dir.join(settings))
            {
                p.extend(crate::settings::schema_file_problems(
                    &text,
                    &self.permissions.secrets,
                ));
            }
        }
        if self.runtime.is_none() && !self.contributes.provider_backends.is_empty() {
            p.push("provider backends need a runtime".into());
        }

        let mut seen = BTreeSet::new();
        for c in &self.contributes.commands {
            if !is_name(&c.id) {
                p.push(format!(
                    "command id `{}` is not valid ([a-z][a-z0-9_.-]*)",
                    c.id
                ));
            }
            if !seen.insert(c.id.as_str()) {
                p.push(format!("command `{}` appears twice", c.id));
            }
        }
        let mut seen = BTreeSet::new();
        for m in &self.contributes.methods {
            if !is_name(&m.name) {
                p.push(format!(
                    "method name `{}` is not valid ([a-z][a-z0-9_.-]*)",
                    m.name
                ));
            }
            if !seen.insert(m.name.as_str()) {
                p.push(format!("method `{}` appears twice", m.name));
            }
        }
        let mut seen = BTreeSet::new();
        for t in &self.contributes.topics {
            if !is_name(&t.name) {
                p.push(format!(
                    "topic name `{}` is not valid ([a-z][a-z0-9_.-]*)",
                    t.name
                ));
            }
            if !seen.insert(t.name.as_str()) {
                p.push(format!("topic `{}` appears twice", t.name));
            }
        }
        let mut seen = BTreeSet::new();
        for t in &self.contributes.tools {
            if !is_tool_name(&t.name) {
                p.push(format!(
                    "tool name `{}` is not valid ([a-z0-9_], at most 32)",
                    t.name
                ));
            }
            if mcp_tool_name(&self.id, &t.name).len() > 64 {
                p.push(format!(
                    "tool `{}`: its MCP name is longer than 64 characters",
                    t.name
                ));
            }
            if !seen.insert(t.name.as_str()) {
                p.push(format!("tool `{}` appears twice", t.name));
            }
            check_file(&mut p, package, "tool input schema", &t.input);
            if let Some(dir) = package
                && is_package_path(&t.input)
                && let Ok(text) = std::fs::read_to_string(dir.join(&t.input))
            {
                match serde_json::from_str::<serde_json::Value>(&text) {
                    Ok(v) if v.get("type").and_then(|t| t.as_str()) == Some("object") => {
                        if let Err(e) = jsonschema::validator_for(&v) {
                            p.push(format!(
                                "tool `{}`: input is not a JSON Schema: {e}",
                                t.name
                            ));
                        }
                    }
                    Ok(_) => p.push(format!("tool `{}`: input must describe an object", t.name)),
                    Err(e) => p.push(format!("tool `{}`: input is not JSON: {e}", t.name)),
                }
            }
        }
        if !self.contributes.tools.is_empty()
            && !implicit_0_6_worlds
            && !self
                .runtime
                .as_ref()
                .is_some_and(|r| r.worlds.iter().any(|w| w == WORLD_TOOL))
        {
            p.push(format!("a plugin with tools must implement {WORLD_TOOL}"));
        }
        if self.runtime.is_none()
            && !(self.contributes.methods.is_empty()
                && self.contributes.commands.is_empty()
                && self.contributes.contracts.is_empty())
        {
            p.push("methods, commands and contracts need a runtime".into());
        }

        let pkg_contracts = package
            .map(|dir| crate::contracts::load_package_contracts(&self.id, dir, &mut p))
            .unwrap_or_default();
        let find_contract = |id: &str| {
            pkg_contracts
                .get(id)
                .or_else(|| crate::contracts::builtin_contracts().get(id))
        };

        let mut seen_contracts = BTreeSet::new();
        for c in &self.contributes.contracts {
            if !crate::contracts::is_contract_id(&c.id) {
                p.push(format!(
                    "contributes.contracts id `{}` must be `<publisher>.<name>@<major>`",
                    c.id
                ));
                continue;
            }
            if !seen_contracts.insert(c.id.as_str()) {
                p.push(format!("contributes.contracts `{}` appears twice", c.id));
            }
            if c.topics.is_empty() && c.methods.is_empty() {
                p.push(format!(
                    "contributes.contracts `{}` must list at least one topic or method",
                    c.id
                ));
            }
            let schema = find_contract(&c.id);
            let mut seen_t = BTreeSet::new();
            for t in &c.topics {
                if !crate::contracts::is_member_name(t) {
                    p.push(format!(
                        "contract `{}` topic `{t}` must match `[a-z][a-z0-9-]*`",
                        c.id
                    ));
                }
                if !seen_t.insert(t.as_str()) {
                    p.push(format!("contract `{}` topic `{t}` appears twice", c.id));
                }
                if let Some(s) = schema
                    && !s.topics.contains_key(t)
                {
                    p.push(format!("contract `{}` has no topic `{t}`", c.id));
                }
            }
            let mut seen_m = BTreeSet::new();
            for m in &c.methods {
                if !crate::contracts::is_member_name(m) {
                    p.push(format!(
                        "contract `{}` method `{m}` must match `[a-z][a-z0-9-]*`",
                        c.id
                    ));
                }
                if !seen_m.insert(m.as_str()) {
                    p.push(format!("contract `{}` method `{m}` appears twice", c.id));
                }
                if let Some(s) = schema
                    && !s.methods.contains_key(m)
                {
                    p.push(format!("contract `{}` has no method `{m}`", c.id));
                }
            }
        }

        for trigger in &self.activation.on {
            let ok = match trigger.split_once(':') {
                None => matches!(trigger.as_str(), "startup" | "workspace" | "rpc"),
                Some(("provider", id)) => provider_ids.contains(id),
                Some(("command", id)) => !id.is_empty(),
                Some(("schedule", cron)) => match kumikit_kernel::schedule::cron::Cron::parse(cron)
                {
                    Ok(_) => true,
                    Err(e) => {
                        p.push(format!("activation trigger `{trigger}`: {e}"));
                        true
                    }
                },
                Some(_) => false,
            };
            if !ok {
                p.push(format!("activation trigger `{trigger}` is not valid"));
            }
        }
        if self
            .activation
            .on
            .iter()
            .any(|t| t.starts_with("schedule:"))
            && !self.permissions.schedules
        {
            p.push("`schedule:` triggers need permissions.schedules = true".into());
        }
        if self.runtime.is_none() && !self.activation.on.is_empty() {
            p.push("activation triggers need a runtime".into());
        }

        for prog in &self.permissions.spawn {
            if !is_program_name(prog) {
                p.push(format!(
                    "permissions.spawn entry `{prog}` must be a bare program name, not a path"
                ));
            }
        }
        for prog in &self.permissions.pty {
            if prog != "$SHELL" && !is_program_name(prog) {
                p.push(format!(
                    "permissions.pty entry `{prog}` must be `$SHELL` or a bare program name, not a path"
                ));
            }
        }
        for op in &self.permissions.client {
            if !CLIENT_OPS.contains(&op.as_str()) {
                p.push(format!(
                    "permissions.client entry `{op}` is not one of {}",
                    CLIENT_OPS.join(", ")
                ));
            }
        }
        let acts_in_workspaces = self
            .permissions
            .client
            .iter()
            .any(|op| op != "workspaces.list");
        if acts_in_workspaces && self.permissions.workspaces == WorkspacesAccess::None {
            p.push("client operations other than workspaces.list need permissions.workspaces = \"linked\" or \"all\"".into());
        }
        for s in &self.permissions.secrets {
            if !is_secret_name(s) {
                p.push(format!("secret name `{s}` is not valid"));
            }
        }
        let mut uses_set = BTreeSet::new();
        for c in &self.permissions.uses {
            if !crate::contracts::is_contract_id(c) {
                p.push(format!(
                    "permissions.uses entry `{c}` must be `<publisher>.<name>@<major>`"
                ));
            } else {
                uses_set.insert(c.as_str());
            }
        }
        if !self.permissions.subscribe.is_empty() && self.runtime.is_none() {
            p.push("permissions.subscribe needs a runtime".into());
        }
        let mut seen_sub = BTreeSet::new();
        for sub in &self.permissions.subscribe {
            if !seen_sub.insert(sub.topic.as_str()) {
                p.push(format!(
                    "permissions.subscribe topic `{}` appears twice",
                    sub.topic
                ));
            }
            if let Some(rest) = sub.topic.strip_prefix("contract:") {
                match rest.split_once('/') {
                    Some((cid, name))
                        if crate::contracts::is_contract_id(cid)
                            && crate::contracts::is_member_name(name) =>
                    {
                        if !uses_set.contains(cid) {
                            p.push(format!(
                                "permissions.subscribe topic `{}` needs `{cid}` in permissions.uses",
                                sub.topic
                            ));
                        }
                        if let Some(s) = find_contract(cid)
                            && !s.topics.contains_key(name)
                        {
                            p.push(format!(
                                "permissions.subscribe topic `{}`: contract `{cid}` has no topic `{name}`",
                                sub.topic
                            ));
                        }
                    }
                    _ => p.push(format!(
                        "permissions.subscribe topic `{}` must be `contract:<contract id>/<name>`",
                        sub.topic
                    )),
                }
            } else if let Some(rest) = sub.topic.strip_prefix("plugin:") {
                match rest.split_once('/') {
                    Some((pid, name)) if is_plugin_id(pid) && is_name(name) => {}
                    _ => p.push(format!(
                        "permissions.subscribe topic `{}` must be `plugin:<plugin id>/<name>`",
                        sub.topic
                    )),
                }
            } else if let Some(name) = sub.topic.strip_prefix("kernel:") {
                if !crate::contracts::KERNEL_TOPICS.contains(&name) {
                    p.push(format!(
                        "permissions.subscribe topic `{}` is not a known kernel topic (known: {})",
                        sub.topic,
                        crate::contracts::KERNEL_TOPICS.join(", ")
                    ));
                }
                if self.permissions.workspaces == WorkspacesAccess::None {
                    p.push(format!(
                        "permissions.subscribe topic `{}` needs permissions.workspaces = \"linked\" or \"all\"",
                        sub.topic
                    ));
                }
            } else {
                p.push(format!(
                    "permissions.subscribe topic `{}` must start with `contract:`, `plugin:` or `kernel:`",
                    sub.topic
                ));
            }
        }
        if let Some(mb) = self.limits.memory_mb {
            let cap = MEMORY_CAP >> 20;
            if mb == 0 || mb as usize > cap {
                p.push(format!("limits.memory-mb must be between 1 and {cap}"));
            }
        }
        if let Some(s) = self.limits.call_timeout_s {
            let cap = CALL_TIMEOUT_CAP.as_secs();
            if s == 0 || u64::from(s) > cap {
                p.push(format!("limits.call-timeout-s must be between 1 and {cap}"));
            }
        }

        if p.is_empty() {
            Ok(())
        } else {
            Err(ManifestError { problems: p })
        }
    }
}

/// The largest provider icon file, in bytes (ADR 0033).
pub const ICON_MAX_BYTES: u64 = 32 * 1024;

/// The media type of a provider icon path, from its extension.
pub fn icon_media_type(path: &str) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".svg") {
        Some("image/svg+xml")
    } else if lower.ends_with(".png") {
        Some("image/png")
    } else {
        None
    }
}

fn check_icon(p: &mut Vec<String>, package: Option<&Path>, provider: &str, path: &str) {
    let what = format!("icon of provider `{provider}`");
    if icon_media_type(path).is_none() {
        p.push(format!("{what} `{path}` must be an .svg or .png file"));
        return;
    }
    check_file(p, package, &what, path);
    if let Some(dir) = package
        && is_package_path(path)
        && let Ok(meta) = std::fs::metadata(dir.join(path))
        && meta.len() > ICON_MAX_BYTES
    {
        p.push(format!(
            "{what} `{path}` is {} bytes; the limit is {ICON_MAX_BYTES}",
            meta.len()
        ));
    }
}

fn check_file(p: &mut Vec<String>, package: Option<&Path>, what: &str, path: &str) {
    if !is_package_path(path) {
        p.push(format!("{what} `{path}` must be a path inside the package"));
    } else if let Some(dir) = package
        && !dir.join(path).is_file()
    {
        p.push(format!("{what} `{path}` is not in the package"));
    }
}

#[cfg(test)]
mod tests;
