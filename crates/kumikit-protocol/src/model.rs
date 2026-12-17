//! Domain types shared by the kernel and clients (`docs/spec/03-kernel.md#domain-model`).

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        ///
        /// On the wire a ULID string. This crate does not validate the format; the kernel
        /// generates ids and looks up the ones it receives.
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            /// The id as a string slice.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                $name(value)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                $name(value.to_owned())
            }
        }
    };
}

id_type!(
    /// Identifies a workspace.
    WorkspaceId
);
id_type!(
    /// Identifies a thread.
    ThreadId
);
id_type!(
    /// Identifies a turn within a thread.
    TurnId
);
id_type!(
    /// Identifies an approval request.
    ApprovalId
);
id_type!(
    /// Identifies a message waiting in a thread's queue.
    QueueEntryId
);

/// An RFC 3339 UTC timestamp, for example `2026-11-15T10:00:00.000Z`. Assigned by the
/// kernel.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(transparent)]
pub struct Timestamp(pub String);

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Whether a workspace represents a user project folder (tasks) or the core's
/// folderless chat space (chats).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceKind {
    /// A user-chosen project folder; threads in it are tasks.
    #[default]
    Project,
    /// Core-managed scratch directory for chats that do not require a project folder.
    Chat,
}

impl WorkspaceKind {
    /// The wire/storage string.
    pub fn as_str(self) -> &'static str {
        match self {
            WorkspaceKind::Project => "project",
            WorkspaceKind::Chat => "chat",
        }
    }

    /// Parses the wire/storage string.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "project" => Some(WorkspaceKind::Project),
            "chat" => Some(WorkspaceKind::Chat),
            _ => None,
        }
    }
}

/// A project directory (or core-managed chat workspace) known to a core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    /// Workspace id.
    pub id: WorkspaceId,
    /// Display name; the root directory's last component, or `Chats` for the chat workspace.
    pub name: String,
    /// Canonical absolute path of the root directory.
    pub root: String,
    /// Workspace kind (`project` by default; `chat` for folderless chats). Omitted when `project`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kind: Option<WorkspaceKind>,
}

/// Where a thread is in its lifecycle. Derived from the log, except `archived`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStatus {
    /// No turn is running.
    Idle,
    /// A turn is running.
    Running,
    /// A turn waits for an approval.
    AwaitingApproval,
    /// The last turn failed.
    Failed,
    /// The provider reached a usage or rate limit (since 0.9).
    Limited,
    /// Archived; hidden from `thread.list` by default.
    Archived,
}

impl ThreadStatus {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            ThreadStatus::Idle => "idle",
            ThreadStatus::Running => "running",
            ThreadStatus::AwaitingApproval => "awaiting_approval",
            ThreadStatus::Failed => "failed",
            ThreadStatus::Limited => "limited",
            ThreadStatus::Archived => "archived",
        }
    }

    /// Parses the wire string.
    pub fn parse(value: &str) -> Option<Self> {
        [
            ThreadStatus::Idle,
            ThreadStatus::Running,
            ThreadStatus::AwaitingApproval,
            ThreadStatus::Failed,
            ThreadStatus::Limited,
            ThreadStatus::Archived,
        ]
        .into_iter()
        .find(|s| s.as_str() == value)
    }
}

/// How aggressively an agent provider asks for approval before acting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    /// Ask before edits and commands (default).
    #[default]
    Standard,
    /// Approve file edits automatically; ask before running commands.
    AcceptEdits,
    /// Read-only planning and exploration; do not edit files or run mutating commands.
    Plan,
    /// Allow edits and commands without asking.
    FullAccess,
}

impl PermissionMode {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionMode::Standard => "standard",
            PermissionMode::AcceptEdits => "accept_edits",
            PermissionMode::Plan => "plan",
            PermissionMode::FullAccess => "full_access",
        }
    }

    /// Parses the wire string.
    pub fn parse(value: &str) -> Option<Self> {
        [
            PermissionMode::Standard,
            PermissionMode::AcceptEdits,
            PermissionMode::Plan,
            PermissionMode::FullAccess,
        ]
        .into_iter()
        .find(|m| m.as_str() == value)
    }
}

/// Who set a thread's title (ADR 0030, since 0.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TitleSource {
    /// Derived automatically from the first prompt.
    Auto,
    /// Suggested by an agent through `threads.title.suggest`.
    Agent,
    /// Explicitly renamed by the user.
    User,
}

impl TitleSource {
    /// The wire/storage string.
    pub fn as_str(self) -> &'static str {
        match self {
            TitleSource::Auto => "auto",
            TitleSource::Agent => "agent",
            TitleSource::User => "user",
        }
    }

    /// Parses the wire/storage string.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(TitleSource::Auto),
            "agent" => Some(TitleSource::Agent),
            "user" => Some(TitleSource::User),
            _ => None,
        }
    }
}

/// A slash command reported by an agent provider (since 0.9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct SlashCommand {
    /// Command name without a leading `/`.
    pub name: String,
    /// Short human-readable description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional argument hint shown in the composer menu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// Where a forked thread branched from (since 0.9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct ThreadForkInfo {
    /// Source thread id.
    pub thread: ThreadId,
    /// Turn at or before which the fork was cut, if specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnId>,
}

/// A conversation with an agent inside a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct Thread {
    /// Thread id.
    pub id: ThreadId,
    /// The workspace it belongs to.
    pub workspace: WorkspaceId,
    /// Optional title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Who set the title (`auto`, `agent`, or `user`; since 0.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_source: Option<TitleSource>,
    /// Provider id.
    pub provider: String,
    /// Model id, as reported by the provider.
    pub model: String,
    /// Permission mode for the agent session; absent means `standard`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
    /// Chosen model settings, by option id (ADR 0033, since 0.11).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[ts(as = "Option<BTreeMap<String, String>>", optional)]
    pub options: BTreeMap<String, String>,
    /// Linked Git worktree directory this thread runs in; absent means the workspace root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    /// Source thread/turn when created via `thread.fork` (since 0.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<ThreadForkInfo>,
    /// Parent thread id for a linked side thread (since 0.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<ThreadId>,
    /// True when this is a side thread hidden from the main sidebar list (since 0.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<bool>,
    /// Current status.
    pub status: ThreadStatus,
    /// When it was created.
    pub created: Timestamp,
    /// When its log or status last changed.
    pub updated: Timestamp,
}

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    /// The provider finished the turn.
    Done,
    /// The turn was cancelled.
    Cancelled,
    /// The provider or the core failed.
    Failed,
}

impl TurnOutcome {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            TurnOutcome::Done => "done",
            TurnOutcome::Cancelled => "cancelled",
            TurnOutcome::Failed => "failed",
        }
    }

    /// Parses the wire string.
    pub fn parse(value: &str) -> Option<Self> {
        [
            TurnOutcome::Done,
            TurnOutcome::Cancelled,
            TurnOutcome::Failed,
        ]
        .into_iter()
        .find(|s| s.as_str() == value)
    }
}

/// Why a special-purpose turn was started by the kernel (since 0.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TurnPurpose {
    /// A summary turn run on the outgoing provider before switching providers (ADR 0029).
    HandoffSummary,
}

impl TurnPurpose {
    /// The wire/storage string.
    pub fn as_str(self) -> &'static str {
        match self {
            TurnPurpose::HandoffSummary => "handoff_summary",
        }
    }

    /// Parses the wire/storage string.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "handoff_summary" => Some(TurnPurpose::HandoffSummary),
            _ => None,
        }
    }
}

/// How conversation history is carried forward when switching providers (ADR 0029, since 0.9).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum HandoffMode {
    /// Pass the bounded text transcript of earlier turns (default).
    #[default]
    Transcript,
    /// Ask the outgoing provider for a handoff summary note, plus the bounded transcript.
    Summary,
}

/// A provider and model pair (used in handoff events, since 0.9).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModel {
    /// Qualified provider id.
    pub provider: String,
    /// Model id.
    pub model: String,
}

/// One user message and the agent's work on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct Turn {
    /// Turn id.
    pub id: TurnId,
    /// The thread it belongs to.
    pub thread: ThreadId,
    /// Provider that ran this turn (since 0.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Model that ran this turn (since 0.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Special purpose, when started by the kernel (since 0.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<TurnPurpose>,
    /// When it started.
    pub started: Timestamp,
    /// When it ended; absent while running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Timestamp>,
    /// How it ended; absent while running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<TurnOutcome>,
}

/// Where an approval is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    /// Waiting for an answer.
    Pending,
    /// Answered with `allow` or `allow_always`.
    Allowed,
    /// Answered with `deny`.
    Denied,
    /// The turn ended before anyone answered.
    Cancelled,
}

/// An answer to an approval request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Allow this once.
    Allow,
    /// Allow this and similar requests from now on (the provider decides the scope).
    AllowAlways,
    /// Deny.
    Deny,
}

/// How an approval was resolved: a [`Decision`], or cancelled by the kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    /// Allowed once.
    Allow,
    /// Allowed from now on.
    AllowAlways,
    /// Denied.
    Deny,
    /// The turn ended before anyone answered.
    Cancelled,
}

impl From<Decision> for Resolution {
    fn from(d: Decision) -> Self {
        match d {
            Decision::Allow => Resolution::Allow,
            Decision::AllowAlways => Resolution::AllowAlways,
            Decision::Deny => Resolution::Deny,
        }
    }
}

impl Resolution {
    /// The approval status this resolution leads to.
    pub fn status(self) -> ApprovalStatus {
        match self {
            Resolution::Allow | Resolution::AllowAlways => ApprovalStatus::Allowed,
            Resolution::Deny => ApprovalStatus::Denied,
            Resolution::Cancelled => ApprovalStatus::Cancelled,
        }
    }
}

/// A request from the agent that a person (or bot) must answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct Approval {
    /// Approval id, assigned by the kernel.
    pub id: ApprovalId,
    /// The thread it belongs to.
    pub thread: ThreadId,
    /// The turn that asked.
    pub turn: TurnId,
    /// What is being approved, for example `tool`. Free-form, chosen by the provider.
    pub kind: String,
    /// One-line description for the person answering.
    pub summary: String,
    /// Structured detail, for example the tool input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
    /// Questions the agent asks (ADR 0047). When present the approval is a form: it is
    /// answered with `allow` and an answer to every question, or declined with `deny`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<Question>>", optional)]
    pub questions: Vec<Question>,
    /// JSON Schema form the agent asks the person to fill in (ADR 0052). When present the
    /// approval is answered with `allow` and `values`, or declined with `deny`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<Value>,
    /// Current status.
    pub status: ApprovalStatus,
}

/// A question an agent asks the person answering an approval (ADR 0047).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct Question {
    /// Id the answers refer to, unique within the approval.
    pub id: String,
    /// A very short label for the question, for example `Auth method`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    /// The question itself.
    pub question: String,
    /// The choices offered; may be empty when only a written answer is wanted.
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    /// Whether several options may be chosen.
    #[serde(default)]
    pub multi_select: bool,
    /// Whether the person may write their own answer instead of (or, with
    /// `multiSelect`, besides) the options.
    #[serde(default)]
    pub allow_other: bool,
}

/// One choice of a [`Question`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct QuestionOption {
    /// The text shown and sent back as the answer.
    pub label: String,
    /// What choosing it means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// The answer to one [`Question`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnswer {
    /// The question's id.
    pub question: String,
    /// The chosen option labels and any written answer, in order. One value for a
    /// single-select question.
    pub values: Vec<String>,
}

/// A file or image attached to a user message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct Attachment {
    /// Display filename, for example `Pasted image.png`.
    pub name: String,
    /// MIME type, for example `image/png` or `text/plain`.
    pub mime_type: String,
    /// Base64-encoded bytes (standard alphabet).
    pub data: String,
    /// Image width in pixels, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Image height in pixels, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

/// A user message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UserInput {
    /// The message text.
    pub text: String,
    /// Optional files or images attached to the message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<Attachment>>", optional)]
    pub attachments: Vec<Attachment>,
}

impl UserInput {
    /// A plain text user message with no attachments.
    pub fn text(text: impl Into<String>) -> Self {
        UserInput {
            text: text.into(),
            attachments: Vec::new(),
        }
    }
}

/// Tokens one model used in a turn (since 0.12, ADR 0035).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct ModelUsage {
    /// Model id.
    pub model: String,
    /// Input tokens, including cached input.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// The part of `inputTokens` read from a cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    /// Cost in US dollars, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
}

/// One limit window of an account's plan, such as "5 hours" or "Weekly" (since 0.12).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct LimitWindow {
    /// Stable id within the provider.
    pub id: String,
    /// Display label, from the provider.
    pub label: String,
    /// The group the window is shown under, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Share of the window used, 0–100.
    pub used_percent: f64,
    /// When the window resets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Timestamp>,
    /// Set when the window covers only some models: a model id, or a family name that
    /// the provider's model ids contain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// A snapshot of an account's plan limits, as a provider reported it (since 0.12).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct UsageLimits {
    /// The plan's name, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// The account, such as an email, if the agent reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// A web page where the user can see the account (`https`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_url: Option<String>,
    /// The windows, in display order.
    pub windows: Vec<LimitWindow>,
}

/// A provider's latest plan limits on this core (since 0.12).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct ProviderLimits {
    /// Qualified provider id.
    pub provider: String,
    /// The snapshot; absent when none was ever reported, or the provider said it has no
    /// plan limits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<UsageLimits>,
    /// When the snapshot was taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed: Option<Timestamp>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn thread_shape() {
        let t = Thread {
            id: "th".into(),
            workspace: "ws".into(),
            title: None,
            title_source: None,
            provider: "p".into(),
            model: "m".into(),
            permission_mode: None,
            options: BTreeMap::new(),
            worktree_path: None,
            forked_from: None,
            parent: None,
            side: None,
            status: ThreadStatus::AwaitingApproval,
            created: Timestamp("t0".into()),
            updated: Timestamp("t1".into()),
        };
        assert_eq!(
            serde_json::to_value(&t).unwrap(),
            json!({"id":"th","workspace":"ws","provider":"p","model":"m",
                   "status":"awaiting_approval","created":"t0","updated":"t1"})
        );
    }

    #[test]
    fn permission_mode_round_trip() {
        for s in ["standard", "accept_edits", "plan", "full_access"] {
            let parsed = PermissionMode::parse(s).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), s);
        }
    }

    #[test]
    fn enum_values_are_snake_case() {
        assert_eq!(
            serde_json::to_value(Decision::AllowAlways).unwrap(),
            "allow_always"
        );
        assert_eq!(
            serde_json::to_value(Resolution::Cancelled).unwrap(),
            "cancelled"
        );
        assert_eq!(serde_json::to_value(TurnOutcome::Done).unwrap(), "done");
    }

    #[test]
    fn status_strings_match_serde() {
        for s in ["idle", "running", "awaiting_approval", "failed", "archived"] {
            let parsed = ThreadStatus::parse(s).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), s);
        }
        for s in ["done", "cancelled", "failed"] {
            let parsed = TurnOutcome::parse(s).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), s);
        }
    }

    #[test]
    fn resolution_status() {
        assert_eq!(
            Resolution::from(Decision::AllowAlways).status(),
            ApprovalStatus::Allowed
        );
        assert_eq!(Resolution::Deny.status(), ApprovalStatus::Denied);
    }
}
