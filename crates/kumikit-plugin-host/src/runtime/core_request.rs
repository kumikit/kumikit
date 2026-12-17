//! `kumikit:host/core@0.6.0`: `core.request(method, params)` (ADR 0052 §6).
//!
//! Calls a protocol method as the plugin and returns its JSON result. Every method needs
//! one operation in `permissions.client`, acts only in workspaces allowed by
//! `permissions.workspaces`, and preserves the attribution and permission-mode rules of
//! the client interface.

use std::collections::BTreeMap;

use kumikit_protocol::Topic;
use kumikit_protocol::methods::{
    Empty, ModelInfo, ProviderListResult, ProviderModelsParams, ProviderModelsResult,
    QueueEntryRef, QueueEntryResult, RespondApprovalParams, SubscribeParams, SubscribeResult,
    ThreadCreateResult, ThreadDeferParams, ThreadListParams, ThreadListResult, ThreadRef,
    ThreadSendParams, UnsubscribeParams, WorkspaceListResult,
};
use kumikit_protocol::model::{PermissionMode, ThreadId, WorkspaceId};
use serde::{Deserialize, Serialize};

use super::bindings::plugin::kumikit::host::types::{Error, ErrorCode};
use super::client::{Access, bounded_mode, resolve_origin};
use super::host::{err, kernel_err};
use crate::lifecycle::PluginHost;

/// Default and maximum number of events returned by `thread.events`.
pub const MAX_THREAD_EVENTS_LIMIT: usize = 200;

/// Params for `thread.events` (ADR 0052 §6).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadEventsParams {
    thread: ThreadId,
    #[serde(default)]
    after: u64,
    #[serde(default)]
    limit: Option<u32>,
}

/// Params for `thread.suggestTitle` (ADR 0052 §6).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadSuggestTitleParams {
    thread: ThreadId,
    title: String,
}

/// Result for `thread.suggestTitle`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ThreadSuggestTitleResult {
    updated: bool,
}

/// Params for `thread.create` via `core.request`, adding `origin` (ADR 0034/0038/0052).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoreThreadCreateParams {
    workspace: WorkspaceId,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    permission_mode: Option<PermissionMode>,
    #[serde(default)]
    worktree_path: Option<String>,
    #[serde(default)]
    options: Option<BTreeMap<String, String>>,
    #[serde(default)]
    origin: Option<ThreadId>,
}

fn parse_params<T: serde::de::DeserializeOwned>(params: &str) -> Result<T, Error> {
    let input = if params.trim().is_empty() {
        "{}"
    } else {
        params
    };
    serde_json::from_str(input)
        .map_err(|e| err(ErrorCode::InvalidArgument, format!("invalid params: {e}")))
}

fn to_json<T: Serialize>(value: &T) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|e| err(ErrorCode::Internal, e.to_string()))
}

/// Dispatches `core.request(method, params)` under `access` (and `host`, for
/// `events.subscribe` / `events.unsubscribe`).
pub(crate) async fn handle(
    access: Access,
    host: Option<PluginHost>,
    method: &str,
    params: &str,
) -> Result<String, Error> {
    match method {
        "workspace.list" => {
            access.need("workspaces.list")?;
            let _: Empty = parse_params(params)?;
            let mut workspaces = Vec::new();
            for w in access.kernel.workspace_list().await.map_err(kernel_err)? {
                if access.may_act_in(&w.id).await? {
                    workspaces.push(w);
                }
            }
            to_json(&WorkspaceListResult { workspaces })
        }

        "thread.list" => {
            access.need("threads.read")?;
            let p: ThreadListParams = parse_params(params)?;
            access.need_workspace("threads.read", &p.workspace).await?;
            let threads = access
                .kernel
                .thread_list_opts(
                    &p.workspace,
                    p.include_archived.unwrap_or(false),
                    p.include_side.unwrap_or(false),
                )
                .await
                .map_err(kernel_err)?;
            to_json(&ThreadListResult { threads })
        }

        "thread.get" => {
            access.need("threads.read")?;
            let p: ThreadRef = parse_params(params)?;
            access.need_thread("threads.read", &p.thread).await?;
            let snap = access
                .kernel
                .thread_get(&p.thread)
                .await
                .map_err(kernel_err)?;
            to_json(&snap)
        }

        "thread.events" => {
            access.need("threads.read")?;
            let p: ThreadEventsParams = parse_params(params)?;
            access.need_thread("threads.read", &p.thread).await?;
            let limit = p
                .limit
                .map(|n| (n as usize).min(MAX_THREAD_EVENTS_LIMIT))
                .unwrap_or(MAX_THREAD_EVENTS_LIMIT);
            let stored = access
                .kernel
                .thread_read_events(&p.thread, p.after, limit)
                .await
                .map_err(kernel_err)?;
            let events: Vec<serde_json::Value> = stored
                .into_iter()
                .map(|e| {
                    let mut v = serde_json::to_value(&e.event).unwrap_or_default();
                    let kind = v
                        .get("kind")
                        .and_then(|k| k.as_str())
                        .unwrap_or_default()
                        .to_owned();
                    let data = v
                        .get_mut("data")
                        .map(serde_json::Value::take)
                        .unwrap_or(serde_json::Value::Null);
                    serde_json::json!({
                        "seq": e.seq,
                        "time": e.time.0,
                        "kind": kind,
                        "data": data,
                    })
                })
                .collect();
            to_json(&serde_json::json!({ "events": events }))
        }

        "events.subscribe" => {
            access.need("threads.read")?;
            let p: SubscribeParams = parse_params(params)?;
            let parsed = Topic::parse(&p.topic).ok_or_else(|| {
                err(
                    ErrorCode::InvalidArgument,
                    format!("unknown topic {}", p.topic),
                )
            })?;
            match &parsed {
                Topic::Thread(t) => {
                    access.need_thread("threads.read", t).await?;
                }
                Topic::Workspace(w) => {
                    if p.after != 0 {
                        return Err(err(
                            ErrorCode::InvalidArgument,
                            "workspace topics have no log; subscribe with after: 0",
                        ));
                    }
                    access.need_workspace("threads.read", w).await?;
                    access
                        .kernel
                        .workspace_require(w)
                        .await
                        .map_err(kernel_err)?;
                }
                _ => {
                    return Err(access.deny(
                        "core.events.subscribe",
                        format!("topic `{}` is not available through core.request", p.topic),
                    ));
                }
            }
            let Some(host) = host else {
                return Err(err(
                    ErrorCode::Internal,
                    "events.subscribe requires a plugin host",
                ));
            };
            let head = host.core_subscribe(&access.plugin, parsed, p.after).await?;
            to_json(&SubscribeResult { head })
        }

        "events.unsubscribe" => {
            access.need("threads.read")?;
            let p: UnsubscribeParams = parse_params(params)?;
            let Some(host) = host else {
                return Err(err(
                    ErrorCode::Internal,
                    "events.unsubscribe requires a plugin host",
                ));
            };
            host.core_unsubscribe(&access.plugin, &p.topic);
            to_json(&Empty {})
        }

        "provider.list" => {
            access.need("threads.create")?;
            let _: Empty = parse_params(params)?;
            let providers = access.kernel.provider_list();
            to_json(&ProviderListResult { providers })
        }

        "provider.models" => {
            access.need("threads.create")?;
            let p: ProviderModelsParams = parse_params(params)?;
            let models: Vec<ModelInfo> = access
                .kernel
                .provider_models(&p.provider)
                .await
                .map_err(kernel_err)?
                .into_iter()
                .map(|m| ModelInfo {
                    id: m.id,
                    label: m.label,
                    capabilities: m.capabilities,
                    options: m.options,
                })
                .collect();
            to_json(&ProviderModelsResult { models })
        }

        "thread.create" => {
            access.need("threads.create")?;
            let p: CoreThreadCreateParams = parse_params(params)?;
            access
                .need_workspace("threads.create", &p.workspace)
                .await?;
            let origin_id = resolve_origin(access.call_thread.as_ref(), p.origin)
                .map_err(|reason| access.deny("client.threads.create", reason))?;
            let origin = match &origin_id {
                Some(id) => {
                    let origin_ws = access.need_thread("threads.create", id).await?;
                    if origin_ws != p.workspace {
                        return Err(access.deny(
                            "client.threads.create",
                            format!("origin thread {id} is not in workspace {}", p.workspace),
                        ));
                    }
                    let snap = access.kernel.thread_get(id).await.map_err(kernel_err)?;
                    Some(snap.thread.permission_mode.unwrap_or_default())
                }
                None => None,
            };
            let from_call = access.call_thread.is_some() && origin.is_some();
            let mode = bounded_mode(p.permission_mode, origin, from_call)
                .map_err(|reason| access.deny("client.threads.create", reason))?;
            let (parent, side) = match &origin_id {
                Some(id) => (Some(id.clone()), true),
                None => (None, false),
            };
            let permission_mode =
                (origin_id.is_some() || mode != PermissionMode::Standard).then_some(mode);
            let thread = access
                .kernel
                .thread_create_opts(
                    &p.workspace,
                    p.provider,
                    p.model,
                    p.title,
                    permission_mode,
                    p.options,
                    p.worktree_path,
                    parent,
                    side,
                )
                .await
                .map_err(kernel_err)?;
            tracing::info!(
                plugin = %access.actor,
                thread = %thread.id,
                origin = ?origin_id,
                mode = mode.as_str(),
                "plugin created a thread via core.request"
            );
            to_json(&ThreadCreateResult { thread })
        }

        "thread.send" => {
            access.need("threads.send")?;
            let p: ThreadSendParams = parse_params(params)?;
            access.need_thread("threads.send", &p.thread).await?;
            let sent = access
                .kernel
                .thread_send_from(&p.thread, p.input, Some(access.actor.clone()))
                .await
                .map_err(kernel_err)?;
            to_json(&sent)
        }

        "thread.steer" => {
            access.need("threads.steer")?;
            let p: ThreadSendParams = parse_params(params)?;
            access.need_thread("threads.steer", &p.thread).await?;
            let r = access
                .kernel
                .thread_steer_from(&p.thread, p.input, Some(access.actor.clone()))
                .await
                .map_err(kernel_err)?;
            to_json(&r)
        }

        "thread.cancel" => {
            access.need("threads.cancel")?;
            let p: ThreadRef = parse_params(params)?;
            access.need_thread("threads.cancel", &p.thread).await?;
            access
                .kernel
                .thread_cancel(&p.thread)
                .await
                .map_err(kernel_err)?;
            to_json(&Empty {})
        }

        "thread.defer" => {
            access.need("threads.defer")?;
            let p: ThreadDeferParams = parse_params(params)?;
            access.need_thread("threads.defer", &p.thread).await?;
            let entry = access
                .kernel
                .thread_defer_from(&p.thread, p.input, p.trigger, access.actor, access.grants)
                .await
                .map_err(kernel_err)?;
            to_json(&QueueEntryResult { entry })
        }

        "thread.queue.remove" => {
            access.need("threads.queue")?;
            let p: QueueEntryRef = parse_params(params)?;
            access.need_thread("threads.queue", &p.thread).await?;
            access
                .kernel
                .queue_remove(&p.thread, &p.entry)
                .await
                .map_err(kernel_err)?;
            to_json(&Empty {})
        }

        "thread.suggestTitle" => {
            access.need("threads.title.suggest")?;
            let p: ThreadSuggestTitleParams = parse_params(params)?;
            access
                .need_thread("threads.title.suggest", &p.thread)
                .await?;
            let updated = access
                .kernel
                .thread_suggest_title(&p.thread, &p.title)
                .await
                .map_err(kernel_err)?;
            to_json(&ThreadSuggestTitleResult { updated })
        }

        "thread.respondApproval" => {
            access.need("approvals.respond")?;
            let p: RespondApprovalParams = parse_params(params)?;
            let thread = access
                .kernel
                .approval_thread(&p.approval)
                .await
                .map_err(kernel_err)?;
            access.need_thread("approvals.respond", &thread).await?;
            if p.answers.is_some() {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    "answers are no longer accepted: answer the approval's form with `values`",
                ));
            }
            access
                .kernel
                .respond_approval_by_plugin_with_values(
                    &p.approval,
                    p.decision,
                    p.values,
                    &access.actor,
                )
                .await
                .map_err(kernel_err)?;
            to_json(&Empty {})
        }

        other => Err(access.deny(
            "core.request",
            format!("method `{other}` is not allowed through core.request"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumikit_kernel::grants::{Grants, WorkspacesGrant};
    use kumikit_kernel::provider::{
        BoxFuture, EventSink, Model, Provider, ProviderEvent, ProviderResult, SessionConfig,
    };
    use kumikit_kernel::{Kernel, KernelConfig};
    use kumikit_protocol::model::{Decision, UserInput};
    use std::sync::Arc;
    use tempfile::TempDir;

    #[derive(Debug)]
    struct StubProvider;

    impl Provider for StubProvider {
        fn id(&self) -> &str {
            "acme.stub/main"
        }
        fn name(&self) -> &str {
            "Stub"
        }
        fn list_models(&self) -> BoxFuture<'_, ProviderResult<Vec<Model>>> {
            Box::pin(async {
                Ok(vec![Model {
                    id: "m1".into(),
                    label: "M1".into(),
                    capabilities: vec![],
                    options: vec![],
                }])
            })
        }
        fn start_session(&self, _c: SessionConfig) -> BoxFuture<'_, ProviderResult<String>> {
            Box::pin(async { Ok("s1".into()) })
        }
        fn send(
            &self,
            _s: String,
            _i: UserInput,
            sink: EventSink,
        ) -> BoxFuture<'_, ProviderResult<()>> {
            Box::pin(async move {
                let _ = sink
                    .emit(ProviderEvent::TextDone { text: "ok".into() })
                    .await;
                Ok(())
            })
        }
        fn cancel(&self, _s: String) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }
        fn respond_approval(
            &self,
            _s: String,
            _a: kumikit_protocol::model::ApprovalId,
            _d: Decision,
        ) -> BoxFuture<'_, ProviderResult<()>> {
            Box::pin(async { Ok(()) })
        }
        fn end_session(&self, _s: String) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }
    }

    fn access(kernel: Kernel, client: &[&str], workspaces: WorkspacesGrant) -> Access {
        Access {
            kernel,
            plugin: "acme.caller".into(),
            actor: "acme.caller".into(),
            grants: Grants {
                workspaces,
                client: client.iter().map(|s| (*s).to_owned()).collect(),
                ..Grants::default()
            },
            call_workspace: None,
            call_thread: None,
        }
    }

    #[tokio::test]
    async fn every_method_group_is_denied_without_its_grant() {
        let dir = TempDir::new().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let kernel = Kernel::open(KernelConfig::new(dir.path().join("core.db")))
            .await
            .unwrap();
        kernel.register_provider(Arc::new(StubProvider)).unwrap();
        let ws = kernel
            .workspace_open(ws_dir.to_str().unwrap())
            .await
            .unwrap();
        let thread = kernel
            .thread_create(
                &ws.id,
                Some("acme.stub/main".into()),
                Some("m1".into()),
                None,
                None,
            )
            .await
            .unwrap();

        let no_grants = access(kernel.clone(), &[], WorkspacesGrant::All);
        let cases: &[(&str, serde_json::Value)] = &[
            ("workspace.list", serde_json::json!({})),
            ("thread.list", serde_json::json!({ "workspace": ws.id })),
            ("thread.get", serde_json::json!({ "thread": thread.id })),
            (
                "thread.events",
                serde_json::json!({ "thread": thread.id, "after": 0 }),
            ),
            (
                "events.subscribe",
                serde_json::json!({ "topic": format!("thread:{}", thread.id), "after": 0 }),
            ),
            (
                "events.unsubscribe",
                serde_json::json!({ "topic": format!("thread:{}", thread.id) }),
            ),
            ("provider.list", serde_json::json!({})),
            (
                "provider.models",
                serde_json::json!({ "provider": "acme.stub/main" }),
            ),
            ("thread.create", serde_json::json!({ "workspace": ws.id })),
            (
                "thread.send",
                serde_json::json!({ "thread": thread.id, "input": { "text": "hi" } }),
            ),
            (
                "thread.steer",
                serde_json::json!({ "thread": thread.id, "input": { "text": "hi" } }),
            ),
            ("thread.cancel", serde_json::json!({ "thread": thread.id })),
            (
                "thread.defer",
                serde_json::json!({ "thread": thread.id, "input": { "text": "hi" }, "trigger": { "kind": "after_turn" } }),
            ),
            (
                "thread.queue.remove",
                serde_json::json!({ "thread": thread.id, "entry": "q1" }),
            ),
            (
                "thread.suggestTitle",
                serde_json::json!({ "thread": thread.id, "title": "New" }),
            ),
            (
                "thread.respondApproval",
                serde_json::json!({ "approval": "a1", "decision": "allow" }),
            ),
            // Methods never allowed through core.request:
            ("thread.delete", serde_json::json!({ "thread": thread.id })),
            (
                "secret.set",
                serde_json::json!({ "name": "k", "value": "v" }),
            ),
            (
                "thread.queue.move",
                serde_json::json!({ "thread": thread.id, "entry": "q1" }),
            ),
        ];

        for (method, params) in cases {
            let err = handle(no_grants.clone(), None, method, &params.to_string())
                .await
                .expect_err(&format!("{method} must be denied without grant"));
            assert_eq!(
                err.code,
                ErrorCode::PermissionDenied,
                "{method} returned {:?}: {}",
                err.code,
                err.message
            );
        }

        // Even with all client grants, disallowed methods and non-thread/workspace topics are denied.
        let all_client = access(
            kernel.clone(),
            &[
                "workspaces.list",
                "threads.read",
                "threads.create",
                "threads.send",
                "threads.steer",
                "threads.cancel",
                "threads.defer",
                "threads.queue",
                "threads.title.suggest",
                "approvals.respond",
            ],
            WorkspacesGrant::All,
        );
        for forbidden in ["thread.delete", "plugin.install", "secret.set"] {
            let err = handle(all_client.clone(), None, forbidden, "{}")
                .await
                .unwrap_err();
            assert_eq!(err.code, ErrorCode::PermissionDenied);
        }
        let err = handle(
            all_client.clone(),
            None,
            "events.subscribe",
            r#"{"topic":"usage","after":0}"#,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::PermissionDenied);

        // Workspace scoping: with WorkspacesGrant::None, workspace methods are denied.
        let no_ws = access(
            kernel.clone(),
            &["threads.read", "threads.title.suggest"],
            WorkspacesGrant::None,
        );
        let err = handle(
            no_ws,
            None,
            "thread.events",
            &serde_json::json!({ "thread": thread.id, "after": 0 }).to_string(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::PermissionDenied);
    }

    #[tokio::test]
    async fn thread_events_suggest_title_and_bounded_create_work() {
        let dir = TempDir::new().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let kernel = Kernel::open(KernelConfig::new(dir.path().join("core.db")))
            .await
            .unwrap();
        kernel.register_provider(Arc::new(StubProvider)).unwrap();
        let ws = kernel
            .workspace_open(ws_dir.to_str().unwrap())
            .await
            .unwrap();

        let all = access(
            kernel.clone(),
            &[
                "workspaces.list",
                "threads.read",
                "threads.create",
                "threads.send",
                "threads.title.suggest",
            ],
            WorkspacesGrant::All,
        );

        // workspace.list
        let ws_json = handle(all.clone(), None, "workspace.list", "{}")
            .await
            .unwrap();
        let ws_res: WorkspaceListResult = serde_json::from_str(&ws_json).unwrap();
        assert_eq!(ws_res.workspaces.len(), 1);

        // thread.create refuses full_access outside a tool call
        let err = handle(
            all.clone(),
            None,
            "thread.create",
            &serde_json::json!({ "workspace": ws.id, "permissionMode": "full_access" }).to_string(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::PermissionDenied);

        // thread.create succeeds with default mode
        let created_json = handle(
            all.clone(),
            None,
            "thread.create",
            &serde_json::json!({ "workspace": ws.id, "provider": "acme.stub/main", "model": "m1" })
                .to_string(),
        )
        .await
        .unwrap();
        let created: ThreadCreateResult = serde_json::from_str(&created_json).unwrap();
        let tid = created.thread.id;

        // thread.send records from.plugin
        let mut sub = kernel.subscribe(&tid, 0).await.unwrap();
        let _ = handle(
            all.clone(),
            None,
            "thread.send",
            &serde_json::json!({ "thread": tid, "input": { "text": "hello" } }).to_string(),
        )
        .await
        .unwrap();
        while let Ok(Some(batch)) = sub.next_batch().await {
            if batch
                .iter()
                .any(|e| matches!(e.event, kumikit_protocol::ThreadEvent::TurnEnded(_)))
            {
                break;
            }
        }

        // thread.events returns the recorded events after cursor 0
        let ev_json = handle(
            all.clone(),
            None,
            "thread.events",
            &serde_json::json!({ "thread": tid, "after": 0, "limit": 500 }).to_string(),
        )
        .await
        .unwrap();
        let ev_val: serde_json::Value = serde_json::from_str(&ev_json).unwrap();
        let events = ev_val["events"].as_array().unwrap();
        assert!(!events.is_empty());
        assert_eq!(events[0]["kind"], "turn.started");
        assert_eq!(events[0]["data"]["from"]["plugin"], "acme.caller");

        // thread.suggestTitle sets titleSource: agent unless user renamed
        let res_json = handle(
            all.clone(),
            None,
            "thread.suggestTitle",
            &serde_json::json!({ "thread": tid, "title": "Agent Title" }).to_string(),
        )
        .await
        .unwrap();
        let res: serde_json::Value = serde_json::from_str(&res_json).unwrap();
        assert_eq!(res["updated"], true);
        let snap = kernel.thread_get(&tid).await.unwrap();
        assert_eq!(snap.thread.title.as_deref(), Some("Agent Title"));

        // User renames -> subsequent suggestTitle returns updated: false
        kernel
            .thread_update(
                &tid,
                None,
                None,
                None,
                Some("User Title".into()),
                None,
                None,
            )
            .await
            .unwrap();
        let res_json = handle(
            all.clone(),
            None,
            "thread.suggestTitle",
            &serde_json::json!({ "thread": tid, "title": "Ignored" }).to_string(),
        )
        .await
        .unwrap();
        let res: serde_json::Value = serde_json::from_str(&res_json).unwrap();
        assert_eq!(res["updated"], false);
        let snap = kernel.thread_get(&tid).await.unwrap();
        assert_eq!(snap.thread.title.as_deref(), Some("User Title"));
    }

    #[tokio::test]
    async fn core_subscribe_enforces_64_cap_and_unsubscribe_frees_slots() {
        let dir = TempDir::new().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let kernel = Kernel::open(KernelConfig::new(dir.path().join("core.db")))
            .await
            .unwrap();
        kernel.register_provider(Arc::new(StubProvider)).unwrap();
        let ws = kernel
            .workspace_open(ws_dir.to_str().unwrap())
            .await
            .unwrap();
        let dirs = crate::manager::Dirs::new(dir.path());
        let runtime = Arc::new(crate::runtime::Runtime::new(
            crate::engine::EngineConfig::default(),
            dirs.cache.clone(),
        ));
        let mgr = crate::manager::Manager::open(kernel.clone(), dirs, runtime)
            .await
            .unwrap();
        let host = PluginHost::open(mgr, crate::lifecycle::HostConfig::default()).await;
        let a = access(kernel.clone(), &["threads.read"], WorkspacesGrant::All);

        let mut tids = Vec::new();
        for _ in 0..65 {
            let t = kernel
                .thread_create(
                    &ws.id,
                    Some("acme.stub/main".into()),
                    Some("m1".into()),
                    None,
                    None,
                )
                .await
                .unwrap();
            tids.push(t.id);
        }
        for tid in &tids[..64] {
            let res = handle(
                a.clone(),
                Some(host.clone()),
                "events.subscribe",
                &serde_json::json!({ "topic": format!("thread:{tid}"), "after": 0 }).to_string(),
            )
            .await;
            assert!(res.is_ok(), "sub failed: {res:?}");
        }
        assert_eq!(host.core_subscription_count("acme.caller"), 64);

        // Re-subscribing to an existing topic succeeds (replaces, doesn't add).
        handle(
            a.clone(),
            Some(host.clone()),
            "events.subscribe",
            &serde_json::json!({ "topic": format!("thread:{}", tids[0]), "after": 0 }).to_string(),
        )
        .await
        .unwrap();

        // 65th distinct topic fails with Limit.
        let err = handle(
            a.clone(),
            Some(host.clone()),
            "events.subscribe",
            &serde_json::json!({ "topic": format!("thread:{}", tids[64]), "after": 0 }).to_string(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Limit);

        // Unsubscribing frees a slot.
        handle(
            a.clone(),
            Some(host.clone()),
            "events.unsubscribe",
            &serde_json::json!({ "topic": format!("thread:{}", tids[0]) }).to_string(),
        )
        .await
        .unwrap();
        assert_eq!(host.core_subscription_count("acme.caller"), 63);
        handle(
            a.clone(),
            Some(host.clone()),
            "events.subscribe",
            &serde_json::json!({ "topic": format!("thread:{}", tids[64]), "after": 0 }).to_string(),
        )
        .await
        .unwrap();
        assert_eq!(host.core_subscription_count("acme.caller"), 64);
    }
}
