//! What `core.request` checks a plugin against (`docs/spec/03-kernel.md#corerequest`):
//! the operation against `permissions.client`, the workspace against
//! `permissions.workspaces`, and the permission mode of threads a plugin creates.

use kumikit_kernel::Kernel;
use kumikit_protocol::model::{PermissionMode, ThreadId, WorkspaceId};

use super::bindings::plugin::kumikit::host::types::{Error, ErrorCode};
use super::host::{HostState, err, kernel_err};

/// What a client call is checked against, cloned out of the store so no borrow of it
/// is held across an await.
#[derive(Clone)]
pub(crate) struct Access {
    pub(crate) kernel: Kernel,
    /// The plugin whose code runs (for logs).
    pub(crate) plugin: String,
    /// The plugin whose grants apply, recorded as the one acting.
    pub(crate) actor: String,
    pub(crate) grants: kumikit_kernel::grants::Grants,
    /// Workspace of the current call, if any.
    pub(crate) call_workspace: Option<WorkspaceId>,
    /// The calling thread during a gateway `tool.call`, if any.
    pub(crate) call_thread: Option<ThreadId>,
}

impl Access {
    pub(crate) fn deny(&self, op: &str, reason: String) -> Error {
        tracing::warn!(plugin = %self.plugin, grants = %self.actor, op, %reason, "permission denied");
        self.kernel.plugin_log(
            &self.plugin,
            kumikit_kernel::plugin_logs::LogLevel::Warn,
            &format!("permission denied ({op}): {reason}"),
        );
        err(ErrorCode::PermissionDenied, reason)
    }

    pub(crate) fn need(&self, op: &str) -> Result<(), Error> {
        if self.grants.may_client(op) {
            Ok(())
        } else {
            Err(self.deny(
                &format!("client.{op}"),
                format!("`{op}` is not in permissions.client"),
            ))
        }
    }

    pub(crate) async fn may_act_in(&self, ws: &WorkspaceId) -> Result<bool, Error> {
        // Tool calls with `workspaces = "linked"` may act in their calling thread's
        // workspace automatically (ADR 0030) while staying isolated from other workspaces
        // unless linked or granted `all`.
        if self.grants.workspaces == kumikit_kernel::grants::WorkspacesGrant::Linked
            && self.call_workspace.as_ref() == Some(ws)
        {
            return Ok(true);
        }
        self.kernel
            .plugin_may_act_in(&self.actor, &self.grants, ws)
            .await
            .map_err(kernel_err)
    }

    pub(crate) async fn need_workspace(&self, op: &str, ws: &WorkspaceId) -> Result<(), Error> {
        if self.may_act_in(ws).await? {
            Ok(())
        } else {
            Err(self.deny(
                &format!("client.{op}"),
                format!("workspace {ws} is not one this plugin may act in"),
            ))
        }
    }

    pub(crate) async fn need_thread(
        &self,
        op: &str,
        thread: &ThreadId,
    ) -> Result<WorkspaceId, Error> {
        let ws = self
            .kernel
            .thread_workspace(thread)
            .await
            .map_err(kernel_err)?;
        self.need_workspace(op, &ws).await?;
        Ok(ws)
    }
}

impl HostState {
    pub(crate) fn access(&self) -> Access {
        Access {
            kernel: self.kernel.clone(),
            plugin: self.id.plugin.clone(),
            actor: self.id.grants_from.clone(),
            grants: self.id.grants.clone(),
            call_workspace: self.call_workspace.clone(),
            call_thread: self.call_thread.clone(),
        }
    }
}

/// How strict a permission mode is, lower being stricter (ADR 0034).
fn strictness(mode: PermissionMode) -> u8 {
    match mode {
        PermissionMode::Plan => 0,
        PermissionMode::Standard => 1,
        PermissionMode::AcceptEdits => 2,
        PermissionMode::FullAccess => 3,
    }
}

/// The origin of a thread a plugin creates (ADR 0036). During a tool call the origin is
/// always the calling thread, so a plugin can't pick another thread's mode to be bounded
/// by, or leave the bound out by naming no origin (ADR 0034). Outside a tool call the
/// origin is what the request names.
pub(crate) fn resolve_origin(
    call_thread: Option<&ThreadId>,
    requested: Option<ThreadId>,
) -> Result<Option<ThreadId>, String> {
    match (call_thread, requested) {
        (Some(calling), None) => Ok(Some(calling.clone())),
        (Some(calling), Some(named)) if &named != calling => Err(format!(
            "origin {named} is not the thread that is calling ({calling})"
        )),
        (_, requested) => Ok(requested),
    }
}

/// The permission mode a plugin-created thread gets (ADR 0034, amended by ADR 0038).
/// It is never looser than `origin`'s mode.
/// - `from_call`: the origin is the thread calling a tool, so the agent the user put in
///   that mode is the one starting the thread. With no mode asked for, it inherits the
///   origin's exact mode, `full_access` included.
/// - Otherwise (no tool call, or no origin): never `full_access`; with no mode asked for,
///   `standard`, or the origin's mode if that is stricter. A plugin acting on its own can't
///   borrow a `full_access` thread's mode by naming it as origin.
///
/// `Err` carries the reason for `permission-denied`.
pub(crate) fn bounded_mode(
    requested: Option<PermissionMode>,
    origin: Option<PermissionMode>,
    from_call: bool,
) -> Result<PermissionMode, String> {
    if let (Some(r), Some(o)) = (requested, origin)
        && strictness(r) > strictness(o)
    {
        return Err(format!(
            "permission mode {} is looser than the origin thread's {}",
            r.as_str(),
            o.as_str()
        ));
    }
    if from_call && let Some(o) = origin {
        return Ok(requested.unwrap_or(o));
    }
    match requested {
        Some(PermissionMode::FullAccess) => Err(
            "a plugin creates a full_access thread only from a full_access thread's tool call"
                .into(),
        ),
        Some(r) => Ok(r),
        None => Ok(match origin {
            Some(o) if strictness(o) < strictness(PermissionMode::Standard) => o,
            _ => PermissionMode::Standard,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PermissionMode::{AcceptEdits, FullAccess, Plan, Standard};

    #[test]
    fn full_access_needs_a_full_access_calling_thread() {
        assert!(bounded_mode(Some(FullAccess), None, false).is_err());
        assert!(bounded_mode(Some(FullAccess), Some(AcceptEdits), true).is_err());
        assert_eq!(
            bounded_mode(Some(FullAccess), Some(FullAccess), true),
            Ok(FullAccess)
        );
        // Outside a tool call, naming a full_access thread as origin is not enough.
        assert!(bounded_mode(Some(FullAccess), Some(FullAccess), false).is_err());
        assert_eq!(bounded_mode(None, Some(FullAccess), false), Ok(Standard));
    }

    #[test]
    fn during_a_tool_call_the_origin_is_the_calling_thread() {
        let calling = ThreadId("calling".into());
        let other = ThreadId("other".into());
        // No origin named: the calling thread bounds the new one (ADR 0034). Without this a
        // tool could leave the bound out and get a looser mode.
        assert_eq!(
            resolve_origin(Some(&calling), None),
            Ok(Some(calling.clone()))
        );
        assert_eq!(
            resolve_origin(Some(&calling), Some(calling.clone())),
            Ok(Some(calling.clone()))
        );
        // Another thread named as origin is refused, so the bound can't come from a
        // thread the tool picks.
        assert!(resolve_origin(Some(&calling), Some(other)).is_err());
    }

    #[test]
    fn outside_a_tool_call_the_origin_is_what_the_request_names() {
        let named = ThreadId("named".into());
        assert_eq!(resolve_origin(None, None), Ok(None));
        assert_eq!(resolve_origin(None, Some(named.clone())), Ok(Some(named)));
    }

    #[test]
    fn a_mode_looser_than_the_origin_is_refused() {
        for from_call in [false, true] {
            assert!(bounded_mode(Some(Standard), Some(Plan), from_call).is_err());
            assert!(bounded_mode(Some(AcceptEdits), Some(Standard), from_call).is_err());
            assert_eq!(
                bounded_mode(Some(Plan), Some(Standard), from_call),
                Ok(Plan)
            );
            assert_eq!(
                bounded_mode(Some(AcceptEdits), Some(FullAccess), from_call),
                Ok(AcceptEdits)
            );
        }
    }

    #[test]
    fn a_thread_started_by_a_tool_call_inherits_the_calling_threads_mode() {
        assert_eq!(bounded_mode(None, Some(Plan), true), Ok(Plan));
        assert_eq!(bounded_mode(None, Some(Standard), true), Ok(Standard));
        assert_eq!(bounded_mode(None, Some(AcceptEdits), true), Ok(AcceptEdits));
        assert_eq!(bounded_mode(None, Some(FullAccess), true), Ok(FullAccess));
    }

    #[test]
    fn otherwise_the_default_is_standard_or_a_stricter_origin() {
        assert_eq!(bounded_mode(None, None, false), Ok(Standard));
        assert_eq!(bounded_mode(None, Some(Plan), false), Ok(Plan));
        assert_eq!(bounded_mode(None, Some(AcceptEdits), false), Ok(Standard));
        assert_eq!(bounded_mode(None, Some(FullAccess), false), Ok(Standard));
        assert_eq!(
            bounded_mode(Some(AcceptEdits), None, false),
            Ok(AcceptEdits)
        );
    }
}
