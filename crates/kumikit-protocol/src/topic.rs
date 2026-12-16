//! Event topics: `thread:<id>`, `workspace:<id>`, `usage` and
//! `plugin:<id>/<name>[/<workspace>]` are defined; `core` and `approvals` are reserved
//! (`docs/spec/02-protocol.md#events`).

use std::fmt;

use crate::model::{ThreadId, WorkspaceId};

/// A parsed topic string.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Topic {
    /// `thread:<id>`: a thread's event log.
    Thread(ThreadId),
    /// `workspace:<id>`: live changes to a workspace's threads.
    Workspace(WorkspaceId),
    /// `usage`: live changes to the core's usage data (since 0.12).
    Usage,
    /// `plugin:<id>/<name>` or `plugin:<id>/<name>/<workspace>`: live events published by
    /// a core plugin (since 0.15).
    Plugin {
        /// The plugin id.
        plugin: String,
        /// The topic name declared in the plugin's manifest.
        name: String,
        /// The workspace id, for a `workspace`-scoped topic.
        workspace: Option<WorkspaceId>,
    },
    /// `contract:<contract id>/<name>` or `contract:<contract id>/<name>/<workspace>`:
    /// bus events published under a contract topic (since 0.25, ADR 0052).
    Contract {
        /// The contract id (for example `kumikit.usage@1`).
        contract: String,
        /// The topic name declared in the contract.
        name: String,
        /// The workspace id, for a `workspace`-scoped contract topic.
        workspace: Option<WorkspaceId>,
    },
    /// `kernel:<name>`: kernel lifecycle bus topics for plugins only (since 0.25, ADR 0052).
    Kernel(String),
    /// `pty:<id>`: output and exit events of a kernel-owned PTY session (since 0.16).
    Pty(String),
    /// A topic the spec reserves but does not define yet.
    Reserved(String),
}

impl Topic {
    /// Parses a topic string. Returns `None` for strings that are not a known or reserved
    /// topic.
    pub fn parse(value: &str) -> Option<Topic> {
        if let Some(id) = value.strip_prefix("thread:") {
            return (!id.is_empty()).then(|| Topic::Thread(ThreadId(id.to_owned())));
        }
        if let Some(id) = value.strip_prefix("workspace:") {
            return (!id.is_empty()).then(|| Topic::Workspace(WorkspaceId(id.to_owned())));
        }
        if value == "usage" {
            return Some(Topic::Usage);
        }
        if let Some(rest) = value.strip_prefix("plugin:") {
            let mut parts = rest.split('/');
            let plugin = parts.next()?;
            let name = parts.next()?;
            let workspace = parts.next();
            if parts.next().is_some()
                || plugin.is_empty()
                || name.is_empty()
                || workspace.is_some_and(str::is_empty)
            {
                return None;
            }
            return Some(Topic::Plugin {
                plugin: plugin.to_owned(),
                name: name.to_owned(),
                workspace: workspace.map(|w| WorkspaceId(w.to_owned())),
            });
        }
        if let Some(rest) = value.strip_prefix("contract:") {
            let mut parts = rest.split('/');
            let contract = parts.next()?;
            let name = parts.next()?;
            let workspace = parts.next();
            if parts.next().is_some()
                || contract.is_empty()
                || !contract.contains('@')
                || name.is_empty()
                || workspace.is_some_and(str::is_empty)
            {
                return None;
            }
            return Some(Topic::Contract {
                contract: contract.to_owned(),
                name: name.to_owned(),
                workspace: workspace.map(|w| WorkspaceId(w.to_owned())),
            });
        }
        if let Some(name) = value.strip_prefix("kernel:") {
            return (!name.is_empty()).then(|| Topic::Kernel(name.to_owned()));
        }
        if let Some(id) = value.strip_prefix("pty:") {
            return (!id.is_empty()).then(|| Topic::Pty(id.to_owned()));
        }
        let reserved = value == "core" || value == "approvals";
        reserved.then(|| Topic::Reserved(value.to_owned()))
    }

    /// The topic for a thread.
    pub fn thread(id: &ThreadId) -> Topic {
        Topic::Thread(id.clone())
    }

    /// The topic for a plugin's declared topic.
    pub fn plugin(
        plugin: impl Into<String>,
        name: impl Into<String>,
        workspace: Option<WorkspaceId>,
    ) -> Topic {
        Topic::Plugin {
            plugin: plugin.into(),
            name: name.into(),
            workspace,
        }
    }

    /// The topic for a PTY session.
    pub fn pty(id: impl Into<String>) -> Topic {
        Topic::Pty(id.into())
    }
}

impl fmt::Display for Topic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Topic::Thread(id) => write!(f, "thread:{id}"),
            Topic::Workspace(id) => write!(f, "workspace:{id}"),
            Topic::Usage => f.write_str("usage"),
            Topic::Plugin {
                plugin,
                name,
                workspace: None,
            } => write!(f, "plugin:{plugin}/{name}"),
            Topic::Plugin {
                plugin,
                name,
                workspace: Some(ws),
            } => write!(f, "plugin:{plugin}/{name}/{ws}"),
            Topic::Contract {
                contract,
                name,
                workspace: None,
            } => write!(f, "contract:{contract}/{name}"),
            Topic::Contract {
                contract,
                name,
                workspace: Some(ws),
            } => write!(f, "contract:{contract}/{name}/{ws}"),
            Topic::Kernel(name) => write!(f, "kernel:{name}"),
            Topic::Pty(id) => write!(f, "pty:{id}"),
            Topic::Reserved(s) => f.write_str(s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_topics() {
        assert_eq!(
            Topic::parse("thread:01J"),
            Some(Topic::Thread(ThreadId("01J".into())))
        );
        assert_eq!(Topic::parse("core"), Some(Topic::Reserved("core".into())));
        assert_eq!(
            Topic::parse("workspace:w"),
            Some(Topic::Workspace(WorkspaceId("w".into())))
        );
        assert_eq!(Topic::parse("usage"), Some(Topic::Usage));
        assert_eq!(
            Topic::parse("plugin:example.files/status"),
            Some(Topic::Plugin {
                plugin: "example.files".into(),
                name: "status".into(),
                workspace: None,
            })
        );
        assert_eq!(
            Topic::parse("plugin:example.files/changes/ws_01"),
            Some(Topic::Plugin {
                plugin: "example.files".into(),
                name: "changes".into(),
                workspace: Some(WorkspaceId("ws_01".into())),
            })
        );
        assert_eq!(Topic::parse("plugin:"), None);
        assert_eq!(Topic::parse("plugin:a"), None);
        assert_eq!(Topic::parse("plugin:a/"), None);
        assert_eq!(Topic::parse("plugin:/b"), None);
        assert_eq!(Topic::parse("plugin:a/b/"), None);
        assert_eq!(Topic::parse("plugin:a/b/c/d"), None);
        assert_eq!(Topic::parse("thread:"), None);
        assert_eq!(
            Topic::parse("contract:example.usage@1/limits"),
            Some(Topic::Contract {
                contract: "example.usage@1".into(),
                name: "limits".into(),
                workspace: None,
            })
        );
        assert_eq!(
            Topic::parse("contract:example.cmds@1/commands/ws_01"),
            Some(Topic::Contract {
                contract: "example.cmds@1".into(),
                name: "commands".into(),
                workspace: Some(WorkspaceId("ws_01".into())),
            })
        );
        assert_eq!(
            Topic::parse("kernel:turn.finished"),
            Some(Topic::Kernel("turn.finished".into()))
        );
        assert_eq!(Topic::parse("contract:no-version/limits"), None);
        assert_eq!(Topic::parse("kernel:"), None);
        assert_eq!(Topic::parse("nope"), None);
    }

    #[test]
    fn displays_round_trip() {
        for t in [
            Topic::thread(&ThreadId("abc".into())),
            Topic::plugin("example.files", "status", None),
            Topic::plugin(
                "example.files",
                "changes",
                Some(WorkspaceId("ws_01".into())),
            ),
        ] {
            assert_eq!(Topic::parse(&t.to_string()), Some(t));
        }
    }
}
