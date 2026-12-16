//! Thread events (`docs/spec/03-kernel.md#thread-events`), workspace events
//! (`docs/spec/02-protocol.md#workspace-topic`) and the `events.event` notification that
//! carries them.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::model::{
    Approval, ApprovalId, HandoffMode, ModelUsage, ProviderLimits, ProviderModel, QuestionAnswer,
    QueueEntryId, Resolution, SlashCommand, Thread, ThreadId, Timestamp, TurnId, TurnOutcome,
    TurnPurpose, UserInput,
};

/// `turn.started`: the kernel started a turn for a user message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnStarted {
    /// The new turn.
    pub turn: TurnId,
    /// The user message that started it.
    pub input: UserInput,
    /// Who sent it, when a plugin did (through `kumikit:host/client`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from: Option<MessageFrom>,
    /// The queue entry it came from; starting the turn removes the entry (since 0.7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub entry: Option<QueueEntryId>,
    /// Qualified provider id running this turn (since 0.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider: Option<String>,
    /// Model id running this turn (since 0.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// Special purpose, when started by the kernel (since 0.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub purpose: Option<TurnPurpose>,
}

/// Who sent a message (a plugin, and/or a deferred entry whose trigger fired).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MessageFrom {
    /// The plugin that sent it, if a plugin did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin: Option<String>,
    /// The deferred queue entry whose trigger fired (since 0.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deferred: Option<QueueEntryId>,
}

impl MessageFrom {
    /// A message sent by a plugin.
    pub fn plugin(plugin: impl Into<String>) -> Self {
        MessageFrom {
            plugin: Some(plugin.into()),
            deferred: None,
        }
    }
}

/// `text.delta`, `text.done` and `reasoning.delta`: a piece of text in a turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnText {
    /// The turn.
    pub turn: TurnId,
    /// A delta, or for `text.done` the full message.
    pub text: String,
}

/// `tool.started`: the agent called a tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolStarted {
    /// The turn.
    pub turn: TurnId,
    /// Call id, unique within the turn; chosen by the provider.
    pub call: String,
    /// Tool name.
    pub name: String,
    /// Tool input.
    pub input: Value,
    /// For a call through the tool gateway: the plugin and tool that served it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<ToolSource>,
}

/// Which plugin's tool served a gateway call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolSource {
    /// The plugin.
    pub plugin: String,
    /// The tool's name in its manifest.
    pub tool: String,
}

/// `tool.output`: a chunk of a tool call's output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutput {
    /// The turn.
    pub turn: TurnId,
    /// Call id.
    pub call: String,
    /// Output text.
    pub chunk: String,
}

/// `tool.finished`: a tool call ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct ToolFinished {
    /// The turn.
    pub turn: TurnId,
    /// Call id.
    pub call: String,
    /// Whether the call succeeded.
    pub ok: bool,
    /// The result, if the tool returned one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
}

/// `file.changed`: the agent changed a file in the workspace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct FileChanged {
    /// The turn.
    pub turn: TurnId,
    /// Path relative to the workspace root.
    pub path: String,
    /// Unified diff, if the provider has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
}

/// `approval.requested`: the agent waits for an answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequested {
    /// The approval, with status `pending`.
    pub approval: Approval,
}

/// `approval.resolved`: an approval was answered or cancelled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct ApprovalResolved {
    /// The approval.
    pub approval: ApprovalId,
    /// The answer, or `cancelled`.
    pub decision: Resolution,
    /// Device id of the client that answered; absent for local connections and the kernel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// The plugin that answered, through `kumikit:host/client`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin: Option<String>,
    /// The answers to the approval's questions, when it had any and was allowed (ADR 0047).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub answers: Option<Vec<QuestionAnswer>>,
    /// The values filled into the approval's form, when it had one and was allowed (ADR 0052).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub values: Option<Value>,
}

/// `usage`: tokens (and optionally cost) used by a turn so far.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct Usage {
    /// The turn.
    pub turn: TurnId,
    /// Input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Cost in US dollars, if the provider knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    /// The part of `inputTokens` read from a cache, if the provider knows it (since 0.12).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    /// The same usage by model, when the provider reports it; the totals above are their
    /// sums (since 0.12).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<ModelUsage>>", optional)]
    pub models: Vec<ModelUsage>,
}

/// `turn.ended`: the kernel ended a turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct TurnEnded {
    /// The turn.
    pub turn: TurnId,
    /// How it ended.
    pub outcome: TurnOutcome,
    /// Why it failed, for `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `plugin.event`: an event kind defined by a plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginEvent {
    /// The plugin id.
    pub plugin: String,
    /// The plugin's own kind.
    pub kind: String,
    /// The plugin's data.
    pub data: Value,
}

/// When a repeating deferred message comes back (since 0.14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct QueueRepeat {
    /// Five-field cron expression (`minute hour day-of-month month day-of-week`) or a macro
    /// such as `@daily`, read in `timeZone`.
    pub cron: String,
    /// IANA time zone name, such as `Europe/London`; the core's zone when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
}

/// Condition a deferred queue entry waits for before joining the ready queue (ADR 0027,
/// since 0.9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QueueTrigger {
    /// Fire at or after `time` (RFC 3339); with `repeat`, the kernel then queues the same
    /// message again at the rule's next time (since 0.14).
    At {
        /// Target time.
        time: Timestamp,
        /// Repeat on a schedule after firing; once when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        repeat: Option<QueueRepeat>,
    },
    /// Fire when `thread`'s running or next turn ends.
    #[serde(rename_all = "camelCase")]
    AfterTurn {
        /// The thread to wait on.
        thread: ThreadId,
        /// Fire only when that turn ends `done`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        only_on_success: bool,
    },
    /// Run `argv` under the process supervisor; fire on exit with exit code and output tail.
    #[serde(rename_all = "camelCase")]
    AfterCommand {
        /// Bare program name (`argv[0]`) and its arguments.
        argv: Vec<String>,
        /// Optional working directory inside the thread's workspace or worktree.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        cwd: Option<String>,
        /// Maximum wall time in seconds before the command is killed.
        timeout_s: u32,
        /// Fire only when the command exits non-zero or times out (for post-turn checks; since 0.9).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        only_on_failure: bool,
    },
    /// Poll `argv` every `everyS` seconds until it exits 0 or `maxTries` attempts finish.
    #[serde(rename_all = "camelCase")]
    PollCommand {
        /// Bare program name (`argv[0]`) and its arguments.
        argv: Vec<String>,
        /// Optional working directory inside the thread's workspace or worktree.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        cwd: Option<String>,
        /// Seconds between runs (minimum 5).
        every_s: u32,
        /// Maximum attempts before firing with the last failure.
        max_tries: u32,
    },
}

/// A message waiting in a thread's queue (`docs/spec/03-kernel.md#the-queue`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QueueEntry {
    /// The entry.
    pub id: QueueEntryId,
    /// The turn it will run as.
    pub turn: TurnId,
    /// The message.
    pub input: UserInput,
    /// Who sent it, when a plugin or deferred trigger did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from: Option<MessageFrom>,
    /// Condition this entry waits on before becoming ready to run (since 0.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trigger: Option<QueueTrigger>,
}

/// Why a thread's queue waits instead of starting its next entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum QueueHold {
    /// The user stopped the running turn.
    Stopped,
    /// The running turn failed.
    Failed,
    /// The core restarted with messages in the queue.
    Restarted,
    /// The provider hit a rate or usage limit (since 0.9).
    Limited,
}

impl QueueHold {
    /// The wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            QueueHold::Stopped => "stopped",
            QueueHold::Failed => "failed",
            QueueHold::Restarted => "restarted",
            QueueHold::Limited => "limited",
        }
    }

    /// Parses the wire string.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "stopped" => Some(QueueHold::Stopped),
            "failed" => Some(QueueHold::Failed),
            "restarted" => Some(QueueHold::Restarted),
            "limited" => Some(QueueHold::Limited),
            _ => None,
        }
    }
}

/// Why an entry left the queue without starting a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum QueueRemoval {
    /// A client or plugin removed it.
    Removed,
    /// A deferred trigger's condition was not met (for example `onlyOnSuccess` on a failed turn).
    ConditionNotMet,
}

/// Why a message joined the queue other than by `thread.send` during a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum QueueAddReason {
    /// It was sent with `thread.steer` but the running turn did not take it: the model
    /// cannot be steered, it had attachments, or the turn ended first.
    NotSteered,
}

/// `queue.added`: a message joined the queue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QueueAdded {
    /// The new entry.
    pub entry: QueueEntry,
    /// True if it went to the front of the queue instead of the back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub front: bool,
    /// Why, when it was not an ordinary queued message (since 0.8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<QueueAddReason>,
}

/// `input.steered`: the running turn's provider took a message sent with
/// `thread.steer` and passed it to its agent (ADR 0028).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct InputSteered {
    /// The turn that took it.
    pub turn: TurnId,
    /// The message.
    pub input: UserInput,
}

/// `thread.switched`: the thread switched to another provider (ADR 0029, since 0.9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSwitched {
    /// The outgoing provider and model.
    pub from: ProviderModel,
    /// The incoming provider and model.
    pub to: ProviderModel,
    /// Requested handoff mode.
    pub handoff: HandoffMode,
    /// True when `summary` mode fell back to `transcript` because the summary turn failed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub summary_failed: bool,
}

/// `handoff.delivered`: the bounded earlier conversation was delivered to the new
/// provider on a completed turn (ADR 0029, since 0.9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HandoffDelivered {
    /// The turn that carried the handoff context.
    pub turn: TurnId,
    /// The outgoing provider and model.
    pub from: ProviderModel,
    /// The incoming provider and model.
    pub to: ProviderModel,
    /// Number of earlier user/assistant messages included.
    pub messages: u32,
    /// True when older messages were omitted to stay within the 200-message / 64 KiB cap.
    pub truncated: bool,
    /// The exact context preamble carried forward, for disclosure in the UI.
    pub rendered: String,
}

/// `queue.updated`: a queued message was edited.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QueueUpdated {
    /// The entry after the edit.
    pub entry: QueueEntry,
}

/// `queue.removed`: an entry left the queue without starting a turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QueueRemoved {
    /// The entry.
    pub entry: QueueEntryId,
    /// Why.
    pub reason: QueueRemoval,
}

/// `queue.moved`: the queue's order changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QueueMoved {
    /// Every entry, in the new order.
    pub order: Vec<QueueEntryId>,
}

/// `queue.held`: the queue waits for `thread.queue.resume`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QueueHeld {
    /// Why.
    pub reason: QueueHold,
}

/// `queue.resumed`: a held queue may start its entries again.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct QueueResumed {}

/// A thread event: `kind` plus `data`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "data")]
pub enum ThreadEvent {
    /// `turn.started`
    #[serde(rename = "turn.started")]
    TurnStarted(TurnStarted),
    /// `text.delta`
    #[serde(rename = "text.delta")]
    TextDelta(TurnText),
    /// `text.done`
    #[serde(rename = "text.done")]
    TextDone(TurnText),
    /// `reasoning.delta`
    #[serde(rename = "reasoning.delta")]
    ReasoningDelta(TurnText),
    /// `tool.started`
    #[serde(rename = "tool.started")]
    ToolStarted(ToolStarted),
    /// `tool.output`
    #[serde(rename = "tool.output")]
    ToolOutput(ToolOutput),
    /// `tool.finished`
    #[serde(rename = "tool.finished")]
    ToolFinished(ToolFinished),
    /// `file.changed`
    #[serde(rename = "file.changed")]
    FileChanged(FileChanged),
    /// `approval.requested`
    #[serde(rename = "approval.requested")]
    ApprovalRequested(ApprovalRequested),
    /// `approval.resolved`
    #[serde(rename = "approval.resolved")]
    ApprovalResolved(ApprovalResolved),
    /// `usage`
    #[serde(rename = "usage")]
    Usage(Usage),
    /// `turn.ended`
    #[serde(rename = "turn.ended")]
    TurnEnded(TurnEnded),
    /// `plugin.event`
    #[serde(rename = "plugin.event")]
    PluginEvent(PluginEvent),
    /// `queue.added`
    #[serde(rename = "queue.added")]
    QueueAdded(QueueAdded),
    /// `queue.updated`
    #[serde(rename = "queue.updated")]
    QueueUpdated(QueueUpdated),
    /// `queue.removed`
    #[serde(rename = "queue.removed")]
    QueueRemoved(QueueRemoved),
    /// `queue.moved`
    #[serde(rename = "queue.moved")]
    QueueMoved(QueueMoved),
    /// `queue.held`
    #[serde(rename = "queue.held")]
    QueueHeld(QueueHeld),
    /// `queue.resumed`
    #[serde(rename = "queue.resumed")]
    QueueResumed(QueueResumed),
    /// `input.steered`
    #[serde(rename = "input.steered")]
    InputSteered(InputSteered),
    /// `thread.switched`
    #[serde(rename = "thread.switched")]
    ThreadSwitched(ThreadSwitched),
    /// `handoff.delivered`
    #[serde(rename = "handoff.delivered")]
    HandoffDelivered(HandoffDelivered),
    /// `commands.available`: slash commands reported by the agent provider (since 0.9).
    #[serde(rename = "commands.available")]
    CommandsAvailable(CommandsAvailable),
    /// `limit.reached`: the provider hit a rate or usage limit (since 0.9).
    #[serde(rename = "limit.reached")]
    LimitReached(LimitReached),
}

/// `commands.available`: the slash commands offered by the thread's provider (since 0.9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CommandsAvailable {
    /// Available slash commands, in display order.
    pub commands: Vec<SlashCommand>,
}

/// `limit.reached`: the provider hit a usage or rate limit (since 0.9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct LimitReached {
    /// When the limit is expected to reset, if the provider reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at: Option<Timestamp>,
    /// Human-readable message from the provider.
    pub message: String,
}

impl ThreadEvent {
    /// Every kind string, in spec table order.
    pub const KINDS: [&'static str; 24] = [
        "turn.started",
        "text.delta",
        "text.done",
        "reasoning.delta",
        "tool.started",
        "tool.output",
        "tool.finished",
        "file.changed",
        "approval.requested",
        "approval.resolved",
        "usage",
        "turn.ended",
        "plugin.event",
        "queue.added",
        "queue.updated",
        "queue.removed",
        "queue.moved",
        "queue.held",
        "queue.resumed",
        "input.steered",
        "thread.switched",
        "handoff.delivered",
        "commands.available",
        "limit.reached",
    ];

    /// This event's kind string.
    pub fn kind(&self) -> &'static str {
        match self {
            ThreadEvent::TurnStarted(_) => "turn.started",
            ThreadEvent::TextDelta(_) => "text.delta",
            ThreadEvent::TextDone(_) => "text.done",
            ThreadEvent::ReasoningDelta(_) => "reasoning.delta",
            ThreadEvent::ToolStarted(_) => "tool.started",
            ThreadEvent::ToolOutput(_) => "tool.output",
            ThreadEvent::ToolFinished(_) => "tool.finished",
            ThreadEvent::FileChanged(_) => "file.changed",
            ThreadEvent::ApprovalRequested(_) => "approval.requested",
            ThreadEvent::ApprovalResolved(_) => "approval.resolved",
            ThreadEvent::Usage(_) => "usage",
            ThreadEvent::TurnEnded(_) => "turn.ended",
            ThreadEvent::PluginEvent(_) => "plugin.event",
            ThreadEvent::QueueAdded(_) => "queue.added",
            ThreadEvent::QueueUpdated(_) => "queue.updated",
            ThreadEvent::QueueRemoved(_) => "queue.removed",
            ThreadEvent::QueueMoved(_) => "queue.moved",
            ThreadEvent::QueueHeld(_) => "queue.held",
            ThreadEvent::QueueResumed(_) => "queue.resumed",
            ThreadEvent::InputSteered(_) => "input.steered",
            ThreadEvent::ThreadSwitched(_) => "thread.switched",
            ThreadEvent::HandoffDelivered(_) => "handoff.delivered",
            ThreadEvent::CommandsAvailable(_) => "commands.available",
            ThreadEvent::LimitReached(_) => "limit.reached",
        }
    }

    /// The turn this event belongs to, if it names one directly.
    pub fn turn(&self) -> Option<&TurnId> {
        match self {
            ThreadEvent::TurnStarted(e) => Some(&e.turn),
            ThreadEvent::TextDelta(e)
            | ThreadEvent::TextDone(e)
            | ThreadEvent::ReasoningDelta(e) => Some(&e.turn),
            ThreadEvent::ToolStarted(e) => Some(&e.turn),
            ThreadEvent::ToolOutput(e) => Some(&e.turn),
            ThreadEvent::ToolFinished(e) => Some(&e.turn),
            ThreadEvent::FileChanged(e) => Some(&e.turn),
            ThreadEvent::ApprovalRequested(e) => Some(&e.approval.turn),
            ThreadEvent::Usage(e) => Some(&e.turn),
            ThreadEvent::TurnEnded(e) => Some(&e.turn),
            ThreadEvent::InputSteered(e) => Some(&e.turn),
            ThreadEvent::HandoffDelivered(e) => Some(&e.turn),
            ThreadEvent::ApprovalResolved(_)
            | ThreadEvent::PluginEvent(_)
            | ThreadEvent::QueueAdded(_)
            | ThreadEvent::QueueUpdated(_)
            | ThreadEvent::QueueRemoved(_)
            | ThreadEvent::QueueMoved(_)
            | ThreadEvent::QueueHeld(_)
            | ThreadEvent::QueueResumed(_)
            | ThreadEvent::ThreadSwitched(_)
            | ThreadEvent::CommandsAvailable(_)
            | ThreadEvent::LimitReached(_) => None,
        }
    }
}

/// Data of a workspace event: the thread as it is now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadChange {
    /// The thread after the change.
    pub thread: Thread,
}

/// An event on a `workspace:<id>` topic: `kind` plus `data`. Not logged; only live
/// changes are delivered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "data")]
pub enum WorkspaceEvent {
    /// `thread.created`
    #[serde(rename = "thread.created")]
    ThreadCreated(ThreadChange),
    /// `thread.updated`: the thread's status or title changed.
    #[serde(rename = "thread.updated")]
    ThreadUpdated(ThreadChange),
    /// `thread.archived`
    #[serde(rename = "thread.archived")]
    ThreadArchived(ThreadChange),
    /// `thread.deleted`: the thread was permanently removed.
    #[serde(rename = "thread.deleted")]
    ThreadDeleted(ThreadChange),
}

impl WorkspaceEvent {
    /// Every kind string, in spec table order.
    pub const KINDS: [&'static str; 4] = [
        "thread.created",
        "thread.updated",
        "thread.archived",
        "thread.deleted",
    ];

    /// This event's kind string.
    pub fn kind(&self) -> &'static str {
        match self {
            WorkspaceEvent::ThreadCreated(_) => "thread.created",
            WorkspaceEvent::ThreadUpdated(_) => "thread.updated",
            WorkspaceEvent::ThreadArchived(_) => "thread.archived",
            WorkspaceEvent::ThreadDeleted(_) => "thread.deleted",
        }
    }

    /// The thread it is about.
    pub fn thread(&self) -> &Thread {
        match self {
            WorkspaceEvent::ThreadCreated(c)
            | WorkspaceEvent::ThreadUpdated(c)
            | WorkspaceEvent::ThreadArchived(c)
            | WorkspaceEvent::ThreadDeleted(c) => &c.thread,
        }
    }
}

/// `usage.recorded`: a turn added token usage (since 0.12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageRecorded {
    /// Qualified id of the provider that ran the turn.
    pub provider: String,
    /// The thread.
    pub thread: ThreadId,
}

/// An event on the `usage` topic (`docs/spec/02-protocol.md#usage-topic`, since 0.12).
/// The topic keeps no log: only changes after the subscription are delivered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "data")]
pub enum UsageEvent {
    /// `usage.limits`: a provider's plan limits changed.
    #[serde(rename = "usage.limits")]
    Limits(ProviderLimits),
    /// `usage.recorded`: a turn added token usage.
    #[serde(rename = "usage.recorded")]
    Recorded(UsageRecorded),
}

impl UsageEvent {
    /// Every kind string, in spec table order.
    pub const KINDS: [&'static str; 2] = ["usage.limits", "usage.recorded"];

    /// This event's kind string.
    pub fn kind(&self) -> &'static str {
        match self {
            UsageEvent::Limits(_) => "usage.limits",
            UsageEvent::Recorded(_) => "usage.recorded",
        }
    }
}

/// Payload of `bus.message` on `plugin:` and `contract:` topics (since 0.25, ADR 0052).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(optional_fields)]
pub struct BusMessageEvent {
    /// Plugin id stamped by the core.
    pub publisher: String,
    /// Short event kind chosen by the publisher.
    pub kind: String,
    /// Retained key (`<publisher>/<key>`), when the message was retained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// JSON payload (`null` deletes a retained value).
    pub data: Value,
    /// Present and `true` for retained values replayed at the start of a subscription.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained: Option<bool>,
}

/// An event delivered on a `plugin:` or `contract:` bus topic (since 0.25, ADR 0052).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "data")]
pub enum BusEvent {
    /// `bus.message`: one retained or live message on the bus.
    #[serde(rename = "bus.message")]
    Message(BusMessageEvent),
}

impl BusEvent {
    /// Every kind string, in spec table order.
    pub const KINDS: [&'static str; 1] = ["bus.message"];

    /// This event's kind string.
    pub fn kind(&self) -> &'static str {
        match self {
            BusEvent::Message(_) => "bus.message",
        }
    }
}

/// An event published by a plugin on a `plugin:<id>/<name>[/<workspace>]` topic
/// (`docs/spec/02-protocol.md#plugin-topics`, since 0.15). Uses the literal kind
/// `"plugin.topic"` so it never collides with thread, workspace or usage event kinds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "data")]
pub enum PluginTopicEvent {
    /// `plugin.topic`: a plugin-defined event (`{ plugin, kind, data }`).
    #[serde(rename = "plugin.topic")]
    Event(PluginEvent),
}

impl PluginTopicEvent {
    /// Every kind string, in spec table order.
    pub const KINDS: [&'static str; 1] = ["plugin.topic"];

    /// This event's kind string.
    pub fn kind(&self) -> &'static str {
        match self {
            PluginTopicEvent::Event(_) => "plugin.topic",
        }
    }
}

/// Events delivered on a `pty:<id>` topic (`docs/spec/02-protocol.md#pty-topic`,
/// since 0.16, ADR 0041).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "data")]
pub enum PtyEvent {
    /// `pty.output`: raw output bytes from the PTY, base64-encoded so arbitrary terminal
    /// bytes and partial UTF-8 sequences survive JSON.
    #[serde(rename = "pty.output")]
    Output {
        /// Standard base64-encoded output bytes.
        data: String,
    },
    /// `pty.exited`: the child process running inside the PTY exited.
    #[serde(rename = "pty.exited")]
    Exited {
        /// Exit code reported by the OS, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        code: Option<i32>,
    },
}

impl PtyEvent {
    /// Every kind string, in spec table order.
    pub const KINDS: [&'static str; 2] = ["pty.output", "pty.exited"];

    /// This event's kind string.
    pub fn kind(&self) -> &'static str {
        match self {
            PtyEvent::Output { .. } => "pty.output",
            PtyEvent::Exited { .. } => "pty.exited",
        }
    }
}

/// An event on any topic. Kinds never overlap, so the `kind` string says which.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(untagged)]
pub enum TopicEvent {
    /// An event of a thread's log.
    Thread(ThreadEvent),
    /// A change in a workspace's threads.
    Workspace(WorkspaceEvent),
    /// A change in the core's usage data (since 0.12).
    Usage(UsageEvent),
    /// An event published by a plugin on one of its topics (since 0.15).
    Plugin(PluginTopicEvent),
    /// A message delivered on a `plugin:` or `contract:` bus topic (since 0.25, ADR 0052).
    Bus(BusEvent),
    /// Output or exit of a kernel-owned PTY session (since 0.16).
    Pty(PtyEvent),
}

impl From<BusEvent> for TopicEvent {
    fn from(e: BusEvent) -> Self {
        TopicEvent::Bus(e)
    }
}

impl From<PtyEvent> for TopicEvent {
    fn from(e: PtyEvent) -> Self {
        TopicEvent::Pty(e)
    }
}

impl From<PluginTopicEvent> for TopicEvent {
    fn from(e: PluginTopicEvent) -> Self {
        TopicEvent::Plugin(e)
    }
}

impl From<UsageEvent> for TopicEvent {
    fn from(e: UsageEvent) -> Self {
        TopicEvent::Usage(e)
    }
}

impl From<ThreadEvent> for TopicEvent {
    fn from(e: ThreadEvent) -> Self {
        TopicEvent::Thread(e)
    }
}

impl From<WorkspaceEvent> for TopicEvent {
    fn from(e: WorkspaceEvent) -> Self {
        TopicEvent::Workspace(e)
    }
}

/// Params of the `events.event` notification: one event on a topic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EventNotification {
    /// The topic, for example `thread:01J…`.
    pub topic: String,
    /// Sequence number, starting at 1: within the thread for thread topics (a cursor),
    /// within the subscription for workspace and usage topics (not a cursor).
    pub seq: u64,
    /// When the kernel appended it, or when the change happened.
    pub time: Timestamp,
    /// Kind and data.
    #[serde(flatten)]
    pub event: TopicEvent,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn event_is_kind_and_data() {
        let e = ThreadEvent::TextDelta(TurnText {
            turn: "t1".into(),
            text: "hi".into(),
        });
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            json!({"kind":"text.delta","data":{"turn":"t1","text":"hi"}})
        );
    }

    #[test]
    fn notification_flattens_the_event() {
        let n = EventNotification {
            topic: "thread:x".into(),
            seq: 3,
            time: Timestamp("2026-11-15T10:00:00.000Z".into()),
            event: ThreadEvent::Usage(Usage {
                turn: "t1".into(),
                input_tokens: 10,
                output_tokens: 2,
                cost: None,
                cached_input_tokens: None,
                models: Vec::new(),
            })
            .into(),
        };
        let v = serde_json::to_value(&n).unwrap();
        assert_eq!(
            v,
            json!({"topic":"thread:x","seq":3,"time":"2026-11-15T10:00:00.000Z",
                   "kind":"usage","data":{"turn":"t1","inputTokens":10,"outputTokens":2}})
        );
        assert_eq!(serde_json::from_value::<EventNotification>(v).unwrap(), n);
    }

    #[test]
    fn kind_strings_match_serde() {
        let e = ThreadEvent::TurnEnded(TurnEnded {
            turn: "t".into(),
            outcome: TurnOutcome::Failed,
            error: Some("x".into()),
        });
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["kind"], e.kind());
        assert!(ThreadEvent::KINDS.contains(&e.kind()));
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let e: ThreadEvent = serde_json::from_value(
            json!({"kind":"text.delta","data":{"turn":"t1","text":"hi","future":1}}),
        )
        .unwrap();
        assert_eq!(e.kind(), "text.delta");
    }
}
