//! Host trait implementations for plugin API 0.6 (`kumikit:host@0.6.0` and
//! `kumikit:plugin@0.6.0`, ADR 0052).
//!
//! Typed OS primitives delegate to the existing `HostState` implementations so every
//! permission check, limit and supervisor invariant is shared in one place.

use kumikit_kernel::provider::ProviderEvent;
use kumikit_protocol::model::{Decision, ModelUsage, Timestamp};
use wasmtime::component::Resource;
use wasmtime_wasi::p2::DynPollable;

use super::bindings::base::kumikit::host::types::{Error as LegacyError, ErrorCode as LegacyCode};
use super::bindings::v06::kumikit::host::{
    bus, core, events, files, kv, log, plugins, process, pty, search, secrets, settings, timers,
    types,
};
use super::bindings::v06::kumikit::plugin::types as plugin_types;
use super::bindings::v06_provider::kumikit::plugin::input as v06_input;
use super::files::WatchRes;
use super::host::{ChildRes, ConfirmPrompt, HostState, cancelled, err, json, kernel_err};

pub(crate) fn to_v06_err(e: LegacyError) -> types::Error {
    types::Error {
        code: match e.code {
            LegacyCode::PermissionDenied => types::ErrorCode::PermissionDenied,
            LegacyCode::NotFound => types::ErrorCode::NotFound,
            LegacyCode::InvalidArgument => types::ErrorCode::InvalidArgument,
            LegacyCode::Conflict => types::ErrorCode::Conflict,
            LegacyCode::Cancelled => types::ErrorCode::Cancelled,
            LegacyCode::Limit => types::ErrorCode::Limit,
            LegacyCode::Io => types::ErrorCode::Io,
            LegacyCode::Internal => types::ErrorCode::Internal,
        },
        message: e.message,
    }
}

pub(crate) fn from_v06_err(e: types::Error) -> LegacyError {
    LegacyError {
        code: match e.code {
            types::ErrorCode::PermissionDenied => LegacyCode::PermissionDenied,
            types::ErrorCode::NotFound => LegacyCode::NotFound,
            types::ErrorCode::InvalidArgument => LegacyCode::InvalidArgument,
            types::ErrorCode::Conflict => LegacyCode::Conflict,
            types::ErrorCode::Cancelled => LegacyCode::Cancelled,
            types::ErrorCode::Limit => LegacyCode::Limit,
            types::ErrorCode::Io => LegacyCode::Io,
            types::ErrorCode::Internal => LegacyCode::Internal,
        },
        message: e.message,
    }
}

impl types::Host for HostState {}
impl plugin_types::Host for HostState {}

impl log::Host for HostState {
    async fn log(&mut self, level: log::Level, message: String) {
        use super::bindings::base::kumikit::host::log as legacy;
        let l = match level {
            log::Level::Trace => legacy::Level::Trace,
            log::Level::Debug => legacy::Level::Debug,
            log::Level::Info => legacy::Level::Info,
            log::Level::Warn => legacy::Level::Warn,
            log::Level::Error => legacy::Level::Error,
        };
        <HostState as legacy::Host>::log(self, l, message).await;
    }
}

impl kv::Host for HostState {
    async fn get(&mut self, key: String) -> Result<Option<Vec<u8>>, types::Error> {
        use super::bindings::base::kumikit::host::kv as legacy;
        <HostState as legacy::Host>::get(self, key)
            .await
            .map_err(to_v06_err)
    }

    async fn set(&mut self, key: String, value: Vec<u8>) -> Result<(), types::Error> {
        use super::bindings::base::kumikit::host::kv as legacy;
        <HostState as legacy::Host>::set(self, key, value)
            .await
            .map_err(to_v06_err)
    }

    async fn delete(&mut self, key: String) -> Result<(), types::Error> {
        use super::bindings::base::kumikit::host::kv as legacy;
        <HostState as legacy::Host>::delete(self, key)
            .await
            .map_err(to_v06_err)
    }

    async fn list(&mut self, prefix: String) -> Result<Vec<String>, types::Error> {
        use super::bindings::base::kumikit::host::kv as legacy;
        <HostState as legacy::Host>::list(self, prefix)
            .await
            .map_err(to_v06_err)
    }
}

impl secrets::Host for HostState {
    async fn get(&mut self, name: String) -> Result<Option<String>, types::Error> {
        use super::bindings::base::kumikit::host::secrets as legacy;
        <HostState as legacy::Host>::get(self, name)
            .await
            .map_err(to_v06_err)
    }
}

impl settings::Host for HostState {
    async fn get(&mut self) -> Result<String, types::Error> {
        use super::bindings::base::kumikit::host::settings as legacy;
        <HostState as legacy::Host>::get(self)
            .await
            .map_err(to_v06_err)
    }
}

impl process::Host for HostState {
    async fn spawn(
        &mut self,
        req: process::SpawnRequest,
    ) -> Result<Resource<ChildRes>, types::Error> {
        use super::bindings::base::kumikit::host::process as legacy;
        <HostState as legacy::Host>::spawn(
            self,
            legacy::SpawnRequest {
                program: req.program,
                args: req.args,
                cwd: req.cwd,
                env: req.env,
                secret_env: req.secret_env,
            },
        )
        .await
        .map_err(to_v06_err)
    }
}

impl process::HostChild for HostState {
    async fn write_stdin(
        &mut self,
        r: Resource<ChildRes>,
        data: Vec<u8>,
    ) -> Result<(), types::Error> {
        use super::bindings::base::kumikit::host::process as legacy;
        <HostState as legacy::HostChild>::write_stdin(self, r, data)
            .await
            .map_err(to_v06_err)
    }

    async fn close_stdin(&mut self, r: Resource<ChildRes>) {
        use super::bindings::base::kumikit::host::process as legacy;
        <HostState as legacy::HostChild>::close_stdin(self, r).await;
    }

    async fn read_stdout(
        &mut self,
        r: Resource<ChildRes>,
        max: u32,
    ) -> Result<Option<Vec<u8>>, types::Error> {
        use super::bindings::base::kumikit::host::process as legacy;
        <HostState as legacy::HostChild>::read_stdout(self, r, max)
            .await
            .map_err(to_v06_err)
    }

    async fn read_stderr(
        &mut self,
        r: Resource<ChildRes>,
        max: u32,
    ) -> Result<Option<Vec<u8>>, types::Error> {
        use super::bindings::base::kumikit::host::process as legacy;
        <HostState as legacy::HostChild>::read_stderr(self, r, max)
            .await
            .map_err(to_v06_err)
    }

    async fn wait(&mut self, r: Resource<ChildRes>) -> Result<process::ExitStatus, types::Error> {
        use super::bindings::base::kumikit::host::process as legacy;
        let status = <HostState as legacy::HostChild>::wait(self, r)
            .await
            .map_err(to_v06_err)?;
        Ok(process::ExitStatus { code: status.code })
    }

    async fn kill(&mut self, r: Resource<ChildRes>) {
        use super::bindings::base::kumikit::host::process as legacy;
        <HostState as legacy::HostChild>::kill(self, r).await;
    }

    async fn drop(&mut self, r: Resource<ChildRes>) -> wasmtime::Result<()> {
        use super::bindings::base::kumikit::host::process as legacy;
        <HostState as legacy::HostChild>::drop(self, r).await
    }
}

impl pty::Host for HostState {
    async fn open(&mut self, req: pty::OpenRequest) -> Result<pty::SessionInfo, types::Error> {
        use super::bindings::host_v4::kumikit::host0_4_0::pty as legacy;
        let info = <HostState as legacy::Host>::open(
            self,
            legacy::OpenRequest {
                program: req.program,
                args: req.args,
                cwd: req.cwd,
                cols: req.cols,
                rows: req.rows,
                title: req.title,
                env: req.env,
            },
        )
        .await
        .map_err(to_v06_err)?;
        Ok(pty::SessionInfo {
            id: info.id,
            workspace: info.workspace,
            program: info.program,
            title: info.title,
            cols: info.cols,
            rows: info.rows,
        })
    }
}

fn map_entry(e: super::bindings::host_v3::kumikit::host0_3_0::files::Entry) -> files::Entry {
    use super::bindings::host_v3::kumikit::host0_3_0::files::EntryKind as LK;
    files::Entry {
        path: e.path,
        name: e.name,
        kind: match e.kind {
            LK::File => files::EntryKind::File,
            LK::Dir => files::EntryKind::Dir,
            LK::Symlink => files::EntryKind::Symlink,
            LK::Other => files::EntryKind::Other,
        },
        size: e.size,
        modified: e.modified,
        ignored: e.ignored,
    }
}

impl files::HostWatcher for HostState {
    async fn subscribe(
        &mut self,
        r: Resource<WatchRes>,
    ) -> wasmtime::Result<Resource<DynPollable>> {
        use super::bindings::host_v3::kumikit::host0_3_0::files as legacy;
        <HostState as legacy::HostWatcher>::subscribe(self, r).await
    }

    async fn next(
        &mut self,
        r: Resource<WatchRes>,
        max: u32,
    ) -> Result<Vec<files::WatchEvent>, types::Error> {
        use super::bindings::host_v3::kumikit::host0_3_0::files as legacy;
        let evs = <HostState as legacy::HostWatcher>::next(self, r, max)
            .await
            .map_err(to_v06_err)?;
        Ok(evs
            .into_iter()
            .map(|e| files::WatchEvent {
                path: e.path,
                kind: match e.kind {
                    legacy::WatchKind::Created => files::WatchKind::Created,
                    legacy::WatchKind::Modified => files::WatchKind::Modified,
                    legacy::WatchKind::Removed => files::WatchKind::Removed,
                    legacy::WatchKind::Renamed => files::WatchKind::Renamed,
                    legacy::WatchKind::Other => files::WatchKind::Other,
                },
            })
            .collect())
    }

    async fn forward(&mut self, r: Resource<WatchRes>, topic: String) -> Result<(), types::Error> {
        let (legacy_topic, scope) = self.check_publish_topic(&topic).map_err(to_v06_err)?;
        self.forward_watcher_to_bus(r, topic, legacy_topic, scope)
            .map_err(to_v06_err)
    }

    async fn drop(&mut self, r: Resource<WatchRes>) -> wasmtime::Result<()> {
        use super::bindings::host_v3::kumikit::host0_3_0::files as legacy;
        <HostState as legacy::HostWatcher>::drop(self, r).await
    }
}

impl files::Host for HostState {
    async fn list(
        &mut self,
        path: String,
        options: files::ListOptions,
    ) -> Result<Vec<files::Entry>, types::Error> {
        use super::bindings::host_v3::kumikit::host0_3_0::files as legacy;
        let entries = <HostState as legacy::Host>::list(
            self,
            path,
            legacy::ListOptions {
                respect_gitignore: options.respect_gitignore,
                include_hidden: options.include_hidden,
            },
        )
        .await
        .map_err(to_v06_err)?;
        Ok(entries.into_iter().map(map_entry).collect())
    }

    async fn stat(&mut self, path: String) -> Result<files::Entry, types::Error> {
        use super::bindings::host_v3::kumikit::host0_3_0::files as legacy;
        <HostState as legacy::Host>::stat(self, path)
            .await
            .map(map_entry)
            .map_err(to_v06_err)
    }

    async fn read(
        &mut self,
        path: String,
        offset: u64,
        max: u32,
    ) -> Result<files::ReadResult, types::Error> {
        use super::bindings::host_v3::kumikit::host0_3_0::files as legacy;
        let r = <HostState as legacy::Host>::read(self, path, offset, max)
            .await
            .map_err(to_v06_err)?;
        Ok(files::ReadResult {
            bytes: r.bytes,
            total_size: r.total_size,
            eof: r.eof,
        })
    }

    async fn write(&mut self, path: String, bytes: Vec<u8>) -> Result<(), types::Error> {
        use super::bindings::host_v3::kumikit::host0_3_0::files as legacy;
        <HostState as legacy::Host>::write(self, path, bytes)
            .await
            .map_err(to_v06_err)
    }

    async fn rename(&mut self, source: String, dest: String) -> Result<(), types::Error> {
        use super::bindings::host_v3::kumikit::host0_3_0::files as legacy;
        <HostState as legacy::Host>::rename(self, source, dest)
            .await
            .map_err(to_v06_err)
    }

    async fn remove(&mut self, path: String, recursive: bool) -> Result<(), types::Error> {
        use super::bindings::host_v3::kumikit::host0_3_0::files as legacy;
        <HostState as legacy::Host>::remove(self, path, recursive)
            .await
            .map_err(to_v06_err)
    }

    async fn create_dir(&mut self, path: String, parents: bool) -> Result<(), types::Error> {
        use super::bindings::host_v3::kumikit::host0_3_0::files as legacy;
        <HostState as legacy::Host>::create_dir(self, path, parents)
            .await
            .map_err(to_v06_err)
    }

    async fn watch(
        &mut self,
        path: String,
        recursive: bool,
    ) -> Result<Resource<WatchRes>, types::Error> {
        use super::bindings::host_v3::kumikit::host0_3_0::files as legacy;
        <HostState as legacy::Host>::watch(self, path, recursive)
            .await
            .map_err(to_v06_err)
    }
}

impl search::Host for HostState {
    async fn text(
        &mut self,
        path: String,
        options: search::TextOptions,
    ) -> Result<search::TextResult, types::Error> {
        use super::bindings::host_v5::kumikit::host0_5_0::search as legacy;
        let r = <HostState as legacy::Host>::text(
            self,
            path,
            legacy::TextOptions {
                query: options.query,
                regex: options.regex,
                case_sensitive: options.case_sensitive,
                whole_word: options.whole_word,
                include: options.include,
                exclude: options.exclude,
                respect_gitignore: options.respect_gitignore,
                include_hidden: options.include_hidden,
                max_matches: options.max_matches,
            },
        )
        .await
        .map_err(to_v06_err)?;
        Ok(search::TextResult {
            matches: r
                .matches
                .into_iter()
                .map(|m| search::LineMatch {
                    path: m.path,
                    line: m.line,
                    column: m.column,
                    text: m.text,
                })
                .collect(),
            files_searched: r.files_searched,
            truncated: r.truncated,
            timed_out: r.timed_out,
        })
    }

    async fn names(&mut self, query: String, max: u32) -> Result<Vec<String>, types::Error> {
        use super::bindings::host_v5::kumikit::host0_5_0::search as legacy;
        <HostState as legacy::Host>::names(self, query, max)
            .await
            .map_err(to_v06_err)
    }
}

impl timers::Host for HostState {
    async fn set(
        &mut self,
        key: String,
        schedule: timers::Schedule,
    ) -> Result<Option<String>, types::Error> {
        use super::bindings::base::kumikit::host::timers as legacy;
        <HostState as legacy::Host>::set(
            self,
            key,
            legacy::Schedule {
                cron: schedule.cron,
                time_zone: schedule.time_zone,
                description: schedule.description,
                missed: match schedule.missed {
                    timers::Missed::Skip => legacy::Missed::Skip,
                    timers::Missed::Once => legacy::Missed::Once,
                },
            },
        )
        .await
        .map_err(to_v06_err)
    }

    async fn delete(&mut self, key: String) -> Result<(), types::Error> {
        use super::bindings::base::kumikit::host::timers as legacy;
        <HostState as legacy::Host>::delete(self, key)
            .await
            .map_err(to_v06_err)
    }

    async fn list(&mut self) -> Result<Vec<timers::Info>, types::Error> {
        use super::bindings::base::kumikit::host::timers as legacy;
        let rows = <HostState as legacy::Host>::list(self)
            .await
            .map_err(to_v06_err)?;
        Ok(rows
            .into_iter()
            .map(|r| timers::Info {
                key: r.key,
                schedule: timers::Schedule {
                    cron: r.schedule.cron,
                    time_zone: r.schedule.time_zone,
                    description: r.schedule.description,
                    missed: match r.schedule.missed {
                        legacy::Missed::Skip => timers::Missed::Skip,
                        legacy::Missed::Once => timers::Missed::Once,
                    },
                },
                enabled: r.enabled,
                next_run: r.next_run,
            })
            .collect())
    }
}

impl HostState {
    /// Checks whether this plugin is allowed to publish to `topic`. Returns
    /// `(legacy_plugin_topic_name, known_scope)`.
    pub(crate) fn check_publish_topic(
        &self,
        topic: &str,
    ) -> Result<(Option<String>, Option<crate::manifest::Scope>), LegacyError> {
        if topic.starts_with("kernel:") {
            return Err(self.deny(
                "bus.publish",
                format!("only the kernel may publish to `{topic}`"),
            ));
        }
        if let Some(rest) = topic.strip_prefix("plugin:") {
            let Some((pid, name)) = rest.split_once('/') else {
                return Err(err(
                    LegacyCode::InvalidArgument,
                    format!("topic `{topic}` must be `plugin:<plugin id>/<name>`"),
                ));
            };
            if pid != self.id.plugin {
                return Err(self.deny(
                    "bus.publish",
                    format!(
                        "plugin `{}` cannot publish to another plugin's topic `{topic}`",
                        self.id.plugin
                    ),
                ));
            }
            let Some(&scope) = self.id.topics.get(name) else {
                return Err(err(
                    LegacyCode::InvalidArgument,
                    format!("topic `{name}` is not declared in this plugin's manifest"),
                ));
            };
            return Ok((Some(name.to_owned()), Some(scope)));
        }
        if let Some(rest) = topic.strip_prefix("contract:") {
            let Some((cid, name)) = rest.split_once('/') else {
                return Err(err(
                    LegacyCode::InvalidArgument,
                    format!("topic `{topic}` must be `contract:<contract id>/<name>`"),
                ));
            };
            let key = (cid.to_owned(), name.to_owned());
            let Some(&scope) = self.id.contract_topics.get(&key) else {
                return Err(self.deny(
                    "bus.publish",
                    format!(
                        "plugin `{}` does not provide `{topic}` in contributes.contracts",
                        self.id.plugin
                    ),
                ));
            };
            return Ok((None, scope));
        }
        Err(err(
            LegacyCode::InvalidArgument,
            format!("topic `{topic}` must start with `plugin:` or `contract:`"),
        ))
    }

    async fn check_workspace_readable(
        &mut self,
        op: &str,
        ws: &kumikit_protocol::model::WorkspaceId,
    ) -> Result<(), LegacyError> {
        if self.call_workspace.as_ref() == Some(ws) {
            return Ok(());
        }
        match self.id.grants.workspaces {
            kumikit_kernel::grants::WorkspacesGrant::All => Ok(()),
            kumikit_kernel::grants::WorkspacesGrant::Linked => {
                if self
                    .kernel
                    .plugin_workspaces(&self.id.grants_from)
                    .await
                    .map_err(kernel_err)?
                    .iter()
                    .any(|w| w == ws)
                {
                    Ok(())
                } else {
                    Err(self.deny(
                        op,
                        format!("workspace `{}` is not linked to this plugin", ws.0),
                    ))
                }
            }
            kumikit_kernel::grants::WorkspacesGrant::None => {
                Err(self.deny(op, format!("plugin has no access to workspace `{}`", ws.0)))
            }
        }
    }
}

impl bus::Host for HostState {
    async fn publish(&mut self, message: bus::Message) -> Result<(), types::Error> {
        use crate::manifest::Scope;
        let (legacy_name, known_scope) = self
            .check_publish_topic(&message.topic)
            .map_err(to_v06_err)?;
        let ws = match known_scope {
            Some(Scope::Core) => {
                if message.scope.is_some() {
                    return Err(to_v06_err(err(
                        LegacyCode::InvalidArgument,
                        format!(
                            "topic `{}` is core-scoped and must not name a workspace",
                            message.topic
                        ),
                    )));
                }
                None
            }
            Some(Scope::Workspace) => {
                let ws_id = match message.scope {
                    Some(w) => kumikit_protocol::model::WorkspaceId(w),
                    None => self.call_workspace.clone().ok_or_else(|| {
                        to_v06_err(err(
                            LegacyCode::InvalidArgument,
                            format!(
                                "topic `{}` is workspace-scoped and needs a workspace id",
                                message.topic
                            ),
                        ))
                    })?,
                };
                self.kernel
                    .workspace_require(&ws_id)
                    .await
                    .map_err(|e| to_v06_err(kernel_err(e)))?;
                Some(ws_id)
            }
            None => match message.scope {
                Some(w) => {
                    let ws_id = kumikit_protocol::model::WorkspaceId(w);
                    self.kernel
                        .workspace_require(&ws_id)
                        .await
                        .map_err(|e| to_v06_err(kernel_err(e)))?;
                    Some(ws_id)
                }
                None => None,
            },
        };
        let msg = self
            .kernel
            .bus_publish(
                message.topic,
                ws.clone(),
                self.id.plugin.clone(),
                message.kind.clone(),
                message.key,
                message.data.clone(),
            )
            .await
            .map_err(|e| to_v06_err(kernel_err(e)))?;
        // Keep legacy `plugin_topics` clients receiving until Commit 8 unifies them onto the bus.
        if let Some(name) = legacy_name
            && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&msg.data)
        {
            self.kernel.publish_plugin_topic(
                self.id.plugin.clone(),
                name,
                ws,
                kumikit_protocol::PluginTopicEvent::Event(kumikit_protocol::event::PluginEvent {
                    plugin: self.id.plugin.clone(),
                    kind: msg.kind,
                    data: parsed,
                }),
            );
        }
        Ok(())
    }

    async fn current(
        &mut self,
        topic: String,
        scope: Option<String>,
    ) -> Result<Vec<bus::Retained>, types::Error> {
        use crate::manifest::Scope;
        let known_scope = if topic.starts_with("kernel:") {
            return Err(to_v06_err(self.deny(
                "bus.current",
                format!("`{topic}` is a kernel topic and has no retained values"),
            )));
        } else if let Some(rest) = topic.strip_prefix("contract:") {
            let Some((cid, name)) = rest.split_once('/') else {
                return Err(to_v06_err(err(
                    LegacyCode::InvalidArgument,
                    format!("topic `{topic}` must be `contract:<contract id>/<name>`"),
                )));
            };
            if !self.id.grants.may_use(cid) {
                return Err(to_v06_err(self.deny(
                    "bus.current",
                    format!("contract `{cid}` is not in permissions.uses"),
                )));
            }
            crate::contracts::builtin_contracts()
                .get(cid)
                .and_then(|s| s.topics.get(name))
                .map(|t| t.scope)
        } else if let Some(rest) = topic.strip_prefix("plugin:") {
            let Some((pid, name)) = rest.split_once('/') else {
                return Err(to_v06_err(err(
                    LegacyCode::InvalidArgument,
                    format!("topic `{topic}` must be `plugin:<plugin id>/<name>`"),
                )));
            };
            if pid != self.id.plugin && self.id.grants.subscription(&topic).is_none() {
                return Err(to_v06_err(self.deny(
                    "bus.current",
                    format!("topic `{topic}` is not in permissions.subscribe"),
                )));
            }
            if pid == self.id.plugin {
                self.id.topics.get(name).copied()
            } else {
                None
            }
        } else {
            return Err(to_v06_err(err(
                LegacyCode::InvalidArgument,
                format!("topic `{topic}` must start with `plugin:` or `contract:`"),
            )));
        };

        let ws = match known_scope {
            Some(Scope::Core) => {
                if scope.is_some() {
                    return Err(to_v06_err(err(
                        LegacyCode::InvalidArgument,
                        format!("topic `{topic}` is core-scoped and must not name a workspace"),
                    )));
                }
                None
            }
            Some(Scope::Workspace) => {
                let ws_id = match scope {
                    Some(w) => kumikit_protocol::model::WorkspaceId(w),
                    None => self.call_workspace.clone().ok_or_else(|| {
                        to_v06_err(err(
                            LegacyCode::InvalidArgument,
                            format!("topic `{topic}` is workspace-scoped and needs a workspace id"),
                        ))
                    })?,
                };
                self.check_workspace_readable("bus.current", &ws_id)
                    .await
                    .map_err(to_v06_err)?;
                Some(ws_id)
            }
            None => match scope {
                Some(w) => {
                    let ws_id = kumikit_protocol::model::WorkspaceId(w);
                    self.check_workspace_readable("bus.current", &ws_id)
                        .await
                        .map_err(to_v06_err)?;
                    Some(ws_id)
                }
                None => None,
            },
        };

        let rows = self
            .kernel
            .bus_current(&topic, ws.as_ref())
            .await
            .map_err(|e| to_v06_err(kernel_err(e)))?;
        Ok(rows
            .into_iter()
            .map(|r| bus::Retained {
                publisher: r.publisher,
                key: r.key,
                kind: r.kind,
                data: r.data,
                time: r.time.0,
            })
            .collect())
    }
}

impl plugins::Host for HostState {
    async fn providers_of(
        &mut self,
        contract: String,
    ) -> Result<Vec<plugins::Provided>, types::Error> {
        if !self.id.grants.may_use(&contract) {
            return Err(to_v06_err(self.deny(
                "plugins.providers-of",
                format!("contract `{contract}` is not in permissions.uses"),
            )));
        }
        let Some(host) = self
            .host
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .map(crate::lifecycle::PluginHost::from_inner)
        else {
            return Ok(Vec::new());
        };
        Ok(host
            .providers_of(&contract)
            .into_iter()
            .map(|(plugin, topics, methods)| plugins::Provided {
                plugin,
                topics,
                methods,
            })
            .collect())
    }

    async fn call(
        &mut self,
        target: String,
        contract: String,
        method: String,
        params: String,
    ) -> Result<String, types::Error> {
        if !self.id.grants.may_use(&contract) {
            return Err(to_v06_err(self.deny(
                "plugins.call",
                format!("contract `{contract}` is not in permissions.uses"),
            )));
        }
        if serde_json::from_str::<serde_json::Value>(&params).is_err() {
            return Err(to_v06_err(err(
                LegacyCode::InvalidArgument,
                "plugins.call params must be valid JSON",
            )));
        }
        let Some(host) = self
            .host
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .map(crate::lifecycle::PluginHost::from_inner)
        else {
            return Err(to_v06_err(err(
                LegacyCode::Internal,
                "plugins.call requires a plugin host",
            )));
        };
        let req = crate::lifecycle::PluginCallRequest {
            caller: self.id.plugin.clone(),
            target,
            contract,
            method,
            params,
            workspace: self.call_workspace_ref.clone(),
            thread: self.call_thread.as_ref().map(|t| t.0.clone()),
            confirmer: self.confirmer.clone(),
            call_chain: if self.call_chain.is_empty() {
                vec![self.id.plugin.clone()]
            } else {
                self.call_chain.clone()
            },
            call_depth: self.call_depth,
            call_deadline: self.call_deadline,
        };
        let session = std::sync::Arc::clone(&self.session);
        session
            .cancellable(host.call_plugin_contract(req))
            .await
            .map_err(to_v06_err)?
            .map_err(to_v06_err)
    }
}

impl core::Host for HostState {
    async fn request(&mut self, method: String, params: String) -> Result<String, types::Error> {
        let access = self.access();
        let host = self
            .host
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .map(crate::lifecycle::PluginHost::from_inner);
        let session = std::sync::Arc::clone(&self.session);
        session
            .cancellable(super::core_request::handle(access, host, &method, &params))
            .await
            .map_err(to_v06_err)?
            .map_err(to_v06_err)
    }
}

impl events::Host for HostState {
    async fn emit(&mut self, event: events::Event) -> Result<(), types::Error> {
        let sink = self.turn_sink().map_err(to_v06_err)?;
        if self.session.take_cancel() {
            return Err(to_v06_err(cancelled()));
        }
        let pe = match event {
            events::Event::TextDelta(text) => ProviderEvent::TextDelta { text },
            events::Event::TextDone(text) => ProviderEvent::TextDone { text },
            events::Event::ReasoningDelta(text) => ProviderEvent::ReasoningDelta { text },
            events::Event::ToolStarted(t) => ProviderEvent::ToolStarted {
                call: t.call,
                name: t.name,
                input: json("tool input", &t.input).map_err(to_v06_err)?,
            },
            events::Event::ToolOutput(t) => ProviderEvent::ToolOutput {
                call: t.call,
                chunk: t.chunk,
            },
            events::Event::ToolFinished(t) => ProviderEvent::ToolFinished {
                call: t.call,
                ok: t.ok,
                result: t
                    .result
                    .as_deref()
                    .map(|r| json("tool result", r))
                    .transpose()
                    .map_err(to_v06_err)?,
            },
            events::Event::FileChanged(f) => ProviderEvent::FileChanged {
                path: f.path,
                diff: f.diff,
            },
            events::Event::Usage(u) => {
                if !u.models.is_empty() {
                    ProviderEvent::UsageByModel {
                        models: u
                            .models
                            .into_iter()
                            .map(|m| ModelUsage {
                                model: m.model,
                                input_tokens: m.input_tokens,
                                output_tokens: m.output_tokens,
                                cached_input_tokens: Some(m.cached_input_tokens),
                                cost: m.cost,
                            })
                            .collect(),
                    }
                } else {
                    ProviderEvent::Usage {
                        input_tokens: u.input_tokens,
                        output_tokens: u.output_tokens,
                        cost: u.cost,
                    }
                }
            }
            events::Event::LimitReached(l) => ProviderEvent::LimitReached {
                reset_at: l.reset_at.map(Timestamp),
                message: l.message,
            },
            events::Event::Plugin(p) => ProviderEvent::Plugin {
                kind: p.kind,
                data: json("plugin event data", &p.data).map_err(to_v06_err)?,
            },
        };
        sink.emit(pe)
            .await
            .map(|_| ())
            .map_err(|e| to_v06_err(kernel_err(e)))
    }

    async fn ask(&mut self, request: events::AskRequest) -> Result<events::Answer, types::Error> {
        let form = match request.form.as_deref() {
            Some(raw) => {
                let parsed = json("ask form", raw).map_err(to_v06_err)?;
                kumikit_kernel::forms::check_form(&parsed)
                    .map_err(|e| to_v06_err(kernel_err(e)))?;
                Some(parsed)
            }
            None => None,
        };
        // Inside a turn: an approval (plain or with a form, ADR 0052 §7).
        if let Ok(sink) = self.turn_sink() {
            let detail = request
                .detail
                .as_deref()
                .map(|d| json("approval detail", d))
                .transpose()
                .map_err(to_v06_err)?;
            if let Some(form) = form {
                let id = sink
                    .request_form(request.kind, request.summary, detail, form)
                    .await
                    .map_err(|e| to_v06_err(kernel_err(e)))?;
                return Ok(
                    match self.session.form_response(&id).await.map_err(to_v06_err)? {
                        Some(values) => events::Answer::Allow(Some(values.to_string())),
                        None => events::Answer::Deny,
                    },
                );
            }
            let id = sink
                .request_approval(request.kind, request.summary, detail)
                .await
                .map_err(|e| to_v06_err(kernel_err(e)))?;
            return Ok(
                match self.session.decision(&id).await.map_err(to_v06_err)? {
                    Decision::Allow => events::Answer::Allow(None),
                    Decision::AllowAlways => events::Answer::AllowAlways,
                    Decision::Deny => events::Answer::Deny,
                },
            );
        }
        // Outside a turn: dialog on the calling client connection (cancellable on deadline).
        let Some(confirmer) = self.confirmer.clone() else {
            return Err(to_v06_err(err(
                LegacyCode::Cancelled,
                "no client is attached to answer this prompt",
            )));
        };
        let prompt = ConfirmPrompt {
            plugin: self.id.plugin.clone(),
            summary: request.summary,
            detail: request.detail,
            form,
        };
        let session = std::sync::Arc::clone(&self.session);
        match session
            .cancellable(confirmer.confirm(prompt))
            .await
            .map_err(to_v06_err)?
        {
            Some(resp) if resp.confirmed => {
                Ok(events::Answer::Allow(resp.values.map(|v| v.to_string())))
            }
            Some(_) => Ok(events::Answer::Deny),
            None => Err(to_v06_err(err(
                LegacyCode::Cancelled,
                "the client disconnected before answering",
            ))),
        }
    }
}

impl v06_input::Host for HostState {
    async fn take(&mut self) -> Result<Option<plugin_types::UserInput>, types::Error> {
        use super::bindings::turn::kumikit::turn::input as legacy;
        let taken = <HostState as legacy::Host>::take(self)
            .await
            .map_err(to_v06_err)?;
        Ok(taken.map(|u| plugin_types::UserInput { text: u.text }))
    }

    async fn read_stdout(
        &mut self,
        child: Resource<ChildRes>,
        max: u32,
    ) -> Result<v06_input::Read, types::Error> {
        use super::bindings::turn::kumikit::turn::input as legacy;
        let r = <HostState as legacy::Host>::read_stdout(self, child, max)
            .await
            .map_err(to_v06_err)?;
        Ok(match r {
            legacy::Read::Stdout(b) => v06_input::Read::Stdout(b),
            legacy::Read::Eof => v06_input::Read::Eof,
            legacy::Read::Input(u) => {
                v06_input::Read::Input(plugin_types::UserInput { text: u.text })
            }
        })
    }
}
