//! The internal provider interface. It mirrors the `kumikit:provider` WIT world
//! (`docs/spec/05-providers.md`) so the M1 WASM adapter can sit behind the same trait.
//!
//! Providers never append to the log directly. They emit through an [`EventSink`], whose
//! [`ProviderEvent`] type cannot express kernel-only kinds (`turn.started`, `turn.ended`,
//! `approval.resolved`), and which stamps the thread and turn itself.

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use kumikit_protocol::ThreadEvent;
use kumikit_protocol::event::{
    ApprovalRequested, CommandsAvailable, FileChanged, InputSteered, LimitReached, PluginEvent,
    ToolFinished, ToolOutput, ToolStarted, TurnText, Usage,
};
pub use kumikit_protocol::methods::{ModelOption, ModelOptionValue};
use kumikit_protocol::model::{
    Approval, ApprovalId, ApprovalStatus, Decision, ModelUsage, ProviderLimits, Question,
    QuestionAnswer, SlashCommand, ThreadId, Timestamp, TurnId, UsageLimits, UserInput,
};
use serde_json::Value;
use tokio::sync::Notify;

use crate::error::{KernelError, KernelResult};
use crate::kernel::Kernel;

/// A boxed, sendable future, so [`Provider`] can be used as a trait object.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A provider failure, reported as `plugin_failed` or as a failed turn.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ProviderError {
    /// What went wrong, for the user.
    pub message: String,
}

impl ProviderError {
    /// An error with a message.
    pub fn new(message: impl Into<String>) -> Self {
        ProviderError {
            message: message.into(),
        }
    }
}

/// Result alias for provider calls.
pub type ProviderResult<T> = Result<T, ProviderError>;

/// A model a provider offers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Model {
    /// Model id, passed back in [`SessionConfig::model`].
    pub id: String,
    /// Display label.
    pub label: String,
    /// Capability strings (`docs/spec/05-providers.md#capabilities`).
    pub capabilities: Vec<String>,
    /// Settings the model offers (ADR 0033); chosen values reach the session as
    /// `option.<id>` in [`SessionConfig::options`].
    pub options: Vec<ModelOption>,
}

/// The prefix of a model setting's key in [`SessionConfig::options`].
pub const MODEL_OPTION_PREFIX: &str = "option.";

/// A stdio MCP server for a provider's agent to start.
#[derive(Clone, PartialEq, Eq)]
pub struct McpServer {
    /// The name the agent shows.
    pub name: String,
    /// Absolute path of the program.
    pub command: String,
    /// Its arguments.
    pub args: Vec<String>,
    /// Environment variables; they hold a session token, so `Debug` leaves them out.
    pub env: Vec<(String, String)>,
}

impl fmt::Debug for McpServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpServer")
            .field("name", &self.name)
            .field("command", &self.command)
            .field("args", &self.args)
            .finish_non_exhaustive()
    }
}

/// What a provider needs to start a session for a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// The thread.
    pub thread: ThreadId,
    /// Absolute root of the thread's workspace.
    pub workspace_root: String,
    /// Model id.
    pub model: String,
    /// The provider's own session id from an earlier run, if any.
    pub resume: Option<String>,
    /// The tool gateway for this session, when the provider may hand its agent tools
    /// (`docs/spec/03-kernel.md#tool-gateway`); always `None` until the gateway exists.
    pub mcp_server: Option<McpServer>,
    /// Provider-specific options.
    pub options: Vec<(String, String)>,
}

/// An agent provider. Methods take owned arguments so the futures borrow only `self`.
pub trait Provider: Send + Sync + fmt::Debug {
    /// Provider id, unique on this core.
    fn id(&self) -> &str;
    /// The plugin named in this provider's `plugin.event`s. Defaults to [`Provider::id`];
    /// plugin-backed providers return the id of the plugin whose code emits them.
    fn plugin_id(&self) -> &str {
        self.id()
    }
    /// Display name. Defaults to [`Provider::id`].
    fn name(&self) -> &str {
        self.id()
    }
    /// The plugin whose manifest declares this provider. Defaults to
    /// [`Provider::plugin_id`]; delegated providers return the contributing plugin.
    fn contributor(&self) -> &str {
        self.plugin_id()
    }
    /// The provider's icon as a `data:` URL, if its manifest has one (ADR 0033).
    fn icon(&self) -> Option<&str> {
        None
    }
    /// Models this provider offers; the first is the default.
    fn list_models(&self) -> BoxFuture<'_, ProviderResult<Vec<Model>>>;
    /// Starts (or resumes) a session; returns the provider's session id.
    fn start_session(&self, config: SessionConfig) -> BoxFuture<'_, ProviderResult<String>>;
    /// Runs one turn. Returns when the turn is over; events go to `sink` meanwhile.
    fn send(
        &self,
        session: String,
        input: UserInput,
        sink: EventSink,
    ) -> BoxFuture<'_, ProviderResult<()>>;
    /// Delivers the answer to an approval the provider requested through its sink.
    ///
    /// Clients see `approval.requested` as soon as it commits, so this can arrive before
    /// [`EventSink::request_approval`] has returned to the provider; providers must keep
    /// an early answer until they wait for it.
    fn respond_approval(
        &self,
        session: String,
        approval: ApprovalId,
        decision: Decision,
    ) -> BoxFuture<'_, ProviderResult<()>>;
    /// Delivers the answers to an approval the provider asked with
    /// [`EventSink::request_questions`] (ADR 0047), already checked against its questions.
    /// Like [`Provider::respond_approval`], this can arrive early. Defaults to delivering
    /// a plain `allow`, for providers that never ask questions.
    fn respond_answers(
        &self,
        session: String,
        approval: ApprovalId,
        answers: Vec<QuestionAnswer>,
    ) -> BoxFuture<'_, ProviderResult<()>> {
        let _ = answers;
        self.respond_approval(session, approval, Decision::Allow)
    }
    /// Delivers the validated form values to an approval asked with
    /// [`EventSink::request_form`] (ADR 0052 §7). Defaults to delivering a plain `allow`.
    fn respond_form(
        &self,
        session: String,
        approval: ApprovalId,
        values: Value,
    ) -> BoxFuture<'_, ProviderResult<()>> {
        let _ = values;
        self.respond_approval(session, approval, Decision::Allow)
    }
    /// Asks the provider to stop the running turn. The kernel also drops the `send`
    /// future afterwards, so a provider that ignores this cannot keep a turn open.
    fn cancel(&self, session: String) -> BoxFuture<'_, ()>;
    /// Ends a session.
    fn end_session(&self, session: String) -> BoxFuture<'_, ()>;
    /// Whether [`Provider::read_limits`] can read the account's plan limits on demand
    /// (ADR 0035). Defaults to false.
    fn reads_limits(&self) -> bool {
        false
    }
    /// Reads the account's plan limits now; `None` when the provider has none to show.
    /// Called only when the user asks (`usage.refresh`).
    fn read_limits(&self) -> BoxFuture<'_, ProviderResult<Option<UsageLimits>>> {
        Box::pin(async {
            Err(ProviderError::new(
                "this provider cannot read its plan limits",
            ))
        })
    }
}

/// An event a provider may emit. Kernel-only kinds are not representable.
#[derive(Debug, Clone, PartialEq)]
pub enum ProviderEvent {
    /// `text.delta`
    TextDelta {
        /// Text to append.
        text: String,
    },
    /// `text.done`
    TextDone {
        /// The full message.
        text: String,
    },
    /// `reasoning.delta`
    ReasoningDelta {
        /// Text to append.
        text: String,
    },
    /// `tool.started`
    ToolStarted {
        /// Call id, unique within the turn.
        call: String,
        /// Tool name.
        name: String,
        /// Tool input.
        input: Value,
    },
    /// `tool.output`
    ToolOutput {
        /// Call id.
        call: String,
        /// Output text.
        chunk: String,
    },
    /// `tool.finished`
    ToolFinished {
        /// Call id.
        call: String,
        /// Whether it succeeded.
        ok: bool,
        /// Result, if any.
        result: Option<Value>,
    },
    /// `file.changed`
    FileChanged {
        /// Path relative to the workspace root.
        path: String,
        /// Unified diff, if known.
        diff: Option<String>,
    },
    /// `usage`
    Usage {
        /// Input tokens.
        input_tokens: u64,
        /// Output tokens.
        output_tokens: u64,
        /// Cost in US dollars, if known.
        cost: Option<f64>,
    },
    /// `usage` with a breakdown by model (ADR 0035); the kernel adds up the totals.
    UsageByModel {
        /// Usage per model; the turn's total so far.
        models: Vec<ModelUsage>,
    },
    /// `plugin.event`; the kernel fills in the plugin id.
    Plugin {
        /// The provider's own kind.
        kind: String,
        /// Its data.
        data: Value,
    },
    /// `commands.available`: slash commands offered by the provider's agent.
    CommandsAvailable {
        /// Available commands.
        commands: Vec<SlashCommand>,
    },
    /// `limit.reached`: the provider hit a rate or usage limit.
    LimitReached {
        /// Optional RFC 3339 timestamp when the limit resets.
        reset_at: Option<Timestamp>,
        /// Human-readable message from the provider.
        message: String,
    },
}

/// Messages sent with `thread.steer` for one turn, waiting for its provider to take them
/// (ADR 0028). Closed with the turn; what is left then goes back to the queue.
#[derive(Debug, Default)]
pub(crate) struct Inbox {
    /// The waiting inputs, and whether the turn still takes more.
    state: Mutex<(VecDeque<UserInput>, bool)>,
    ready: Notify,
}

impl Inbox {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Inbox {
            state: Mutex::new((VecDeque::new(), true)),
            ready: Notify::new(),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, (VecDeque<UserInput>, bool)> {
        // A plain queue and flag stay consistent if a holder panicked.
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Adds an input; false (and nothing added) once the turn takes no more.
    pub(crate) fn push(&self, input: UserInput) -> bool {
        let mut state = self.state();
        if !state.1 {
            return false;
        }
        state.0.push_back(input);
        drop(state);
        self.ready.notify_waiters();
        true
    }

    fn pop(&self) -> Option<UserInput> {
        self.state().0.pop_front()
    }

    fn unpop(&self, input: UserInput) {
        self.state().0.push_front(input);
    }

    /// Takes no more input and returns what was not taken, oldest first.
    pub(crate) fn close(&self) -> Vec<UserInput> {
        let mut state = self.state();
        state.1 = false;
        state.0.drain(..).collect()
    }

    async fn ready(&self) {
        loop {
            let notified = self.ready.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.state().0.is_empty() {
                return;
            }
            notified.await;
        }
    }
}

/// Where a provider sends the events of one turn. Closed by the kernel when the turn
/// ends; later emits fail with `conflict`.
#[derive(Clone)]
pub struct EventSink {
    kernel: Kernel,
    thread: ThreadId,
    turn: TurnId,
    /// Stamped on `plugin.event`.
    plugin: String,
    open: Arc<AtomicBool>,
    /// Steering input for this turn.
    inbox: Arc<Inbox>,
}

impl fmt::Debug for EventSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventSink")
            .field("thread", &self.thread)
            .field("turn", &self.turn)
            .field("open", &self.open.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl EventSink {
    pub(crate) fn new(
        kernel: Kernel,
        thread: ThreadId,
        turn: TurnId,
        plugin: String,
        inbox: Arc<Inbox>,
    ) -> Self {
        EventSink {
            kernel,
            thread,
            turn,
            plugin,
            open: Arc::new(AtomicBool::new(true)),
            inbox,
        }
    }

    /// Takes the oldest message sent with `thread.steer`, if one waits, and records it as
    /// `input.steered`: from here on the provider owns it and passes it to its agent.
    pub async fn take_input(&self) -> KernelResult<Option<UserInput>> {
        self.check_open()?;
        let Some(input) = self.inbox.pop() else {
            return Ok(None);
        };
        let steered = ThreadEvent::InputSteered(InputSteered {
            turn: self.turn.clone(),
            input: input.clone(),
        });
        match self.kernel.append(&self.thread, steered).await {
            Ok(_) => Ok(Some(input)),
            Err(e) => {
                // Not recorded, so not taken: the turn's end returns it to the queue.
                self.inbox.unpop(input);
                Err(e)
            }
        }
    }

    /// Waits until a steering message waits to be taken (it does not take it). Never
    /// returns for a turn that gets none; providers race it against their agent's output.
    pub async fn input_ready(&self) {
        self.inbox.ready().await;
    }

    /// The thread this sink belongs to.
    pub fn thread(&self) -> &ThreadId {
        &self.thread
    }

    /// The turn this sink belongs to.
    pub fn turn(&self) -> &TurnId {
        &self.turn
    }

    pub(crate) fn close(&self) {
        self.open.store(false, Ordering::Release);
    }

    fn check_open(&self) -> KernelResult<()> {
        if self.open.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(KernelError::Conflict(format!(
                "turn {} has ended",
                self.turn
            )))
        }
    }

    /// Appends an event to the turn; returns its `seq`.
    pub async fn emit(&self, event: ProviderEvent) -> KernelResult<u64> {
        self.check_open()?;
        let turn = self.turn.clone();
        let event = match event {
            ProviderEvent::TextDelta { text } => ThreadEvent::TextDelta(TurnText { turn, text }),
            ProviderEvent::TextDone { text } => ThreadEvent::TextDone(TurnText { turn, text }),
            ProviderEvent::ReasoningDelta { text } => {
                ThreadEvent::ReasoningDelta(TurnText { turn, text })
            }
            ProviderEvent::ToolStarted { call, name, input } => {
                ThreadEvent::ToolStarted(ToolStarted {
                    turn,
                    call,
                    name,
                    input,
                    source: None,
                })
            }
            ProviderEvent::ToolOutput { call, chunk } => {
                ThreadEvent::ToolOutput(ToolOutput { turn, call, chunk })
            }
            ProviderEvent::ToolFinished { call, ok, result } => {
                ThreadEvent::ToolFinished(ToolFinished {
                    turn,
                    call,
                    ok,
                    result,
                })
            }
            ProviderEvent::FileChanged { path, diff } => {
                ThreadEvent::FileChanged(FileChanged { turn, path, diff })
            }
            ProviderEvent::Usage {
                input_tokens,
                output_tokens,
                cost,
            } => ThreadEvent::Usage(Usage {
                turn,
                input_tokens,
                output_tokens,
                cost,
                cached_input_tokens: None,
                models: Vec::new(),
            }),
            ProviderEvent::UsageByModel { models } => usage_by_model(turn, models)?,
            ProviderEvent::Plugin { kind, data } => ThreadEvent::PluginEvent(PluginEvent {
                plugin: self.plugin.clone(),
                kind,
                data,
            }),
            ProviderEvent::CommandsAvailable { commands } => {
                ThreadEvent::CommandsAvailable(CommandsAvailable { commands })
            }
            ProviderEvent::LimitReached { reset_at, message } => {
                if let Some(ref ts) = reset_at {
                    self.kernel.schedule_limit_resume(&self.thread, ts);
                }
                ThreadEvent::LimitReached(LimitReached { reset_at, message })
            }
        };
        self.kernel.append(&self.thread, event).await
    }

    /// Reports the account's plan limits, seen during this turn (ADR 0035). They are
    /// stored for the provider that runs the turn, replacing its earlier snapshot.
    // C3: remove
    pub async fn report_limits(&self, limits: UsageLimits) -> KernelResult<ProviderLimits> {
        self.check_open()?;
        let turn = self.turn.clone();
        let thread = self.thread.clone();
        let provider = self
            .kernel
            .inner
            .store
            .read(move |c| {
                Ok::<_, KernelError>(c.query_row(
                    "SELECT coalesce(t.provider, th.provider) FROM turns t
                     JOIN threads th ON th.id = t.thread WHERE t.id = ?1 AND t.thread = ?2",
                    [turn.as_str(), thread.as_str()],
                    |r| r.get::<_, String>(0),
                )?)
            })
            .await?;
        self.kernel.report_limits(&provider, Some(limits)).await
    }

    /// Asks for an approval. The kernel assigns its id and appends
    /// `approval.requested`; the answer arrives through [`Provider::respond_approval`].
    pub async fn request_approval(
        &self,
        kind: impl Into<String>,
        summary: impl Into<String>,
        detail: Option<Value>,
    ) -> KernelResult<ApprovalId> {
        self.request(kind.into(), summary.into(), detail, Vec::new(), None)
            .await
    }

    /// Asks the person questions, as an approval with a form (ADR 0047). The questions
    /// must pass [`crate::questions::check_questions`] (`invalid_params` otherwise) and
    /// there must be at least one. Answers arrive through [`Provider::respond_answers`]; a
    /// decline arrives through [`Provider::respond_approval`] as `deny`.
    // C3: remove
    pub async fn request_questions(
        &self,
        kind: impl Into<String>,
        summary: impl Into<String>,
        detail: Option<Value>,
        questions: Vec<Question>,
    ) -> KernelResult<ApprovalId> {
        if questions.is_empty() {
            return Err(KernelError::InvalidParams(
                "ask at least one question".into(),
            ));
        }
        crate::questions::check_questions(&questions)?;
        let form = crate::forms::questions_to_form(&questions);
        self.request(kind.into(), summary.into(), detail, questions, form)
            .await
    }

    /// Asks the person to fill in a JSON Schema form as an approval (ADR 0052 §7).
    /// The form must pass [`crate::forms::check_form`] (`invalid_params` otherwise).
    /// Validated values arrive through [`Provider::respond_form`]; a decline arrives
    /// through [`Provider::respond_approval`] as `deny`.
    pub async fn request_form(
        &self,
        kind: impl Into<String>,
        summary: impl Into<String>,
        detail: Option<Value>,
        form: Value,
    ) -> KernelResult<ApprovalId> {
        crate::forms::check_form(&form)?;
        self.request(kind.into(), summary.into(), detail, Vec::new(), Some(form))
            .await
    }

    async fn request(
        &self,
        kind: String,
        summary: String,
        detail: Option<Value>,
        questions: Vec<Question>,
        form: Option<Value>,
    ) -> KernelResult<ApprovalId> {
        self.check_open()?;
        let id = ApprovalId(self.kernel.new_id());
        let approval = Approval {
            id: id.clone(),
            thread: self.thread.clone(),
            turn: self.turn.clone(),
            kind,
            summary,
            detail,
            questions,
            form,
            status: ApprovalStatus::Pending,
        };
        self.kernel
            .append(
                &self.thread,
                ThreadEvent::ApprovalRequested(ApprovalRequested { approval }),
            )
            .await?;
        Ok(id)
    }
}

/// A `usage` event from a breakdown by model: the totals are the sums, the cost is present
/// when any model had one.
fn usage_by_model(turn: TurnId, models: Vec<ModelUsage>) -> KernelResult<ThreadEvent> {
    if models.len() > crate::usage::MAX_MODELS {
        return Err(KernelError::InvalidParams(format!(
            "at most {} models in one usage report",
            crate::usage::MAX_MODELS
        )));
    }
    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut cached = 0u64;
    let mut cost: Option<f64> = None;
    for m in &models {
        if m.cost.is_some_and(|c| !c.is_finite()) {
            return Err(KernelError::InvalidParams(format!(
                "model {} has an invalid cost",
                m.model
            )));
        }
        input_tokens = input_tokens.saturating_add(m.input_tokens);
        output_tokens = output_tokens.saturating_add(m.output_tokens);
        cached = cached.saturating_add(m.cached_input_tokens.unwrap_or(0));
        if let Some(c) = m.cost {
            cost = Some(cost.unwrap_or(0.0) + c);
        }
    }
    Ok(ThreadEvent::Usage(Usage {
        turn,
        input_tokens,
        output_tokens,
        cost,
        cached_input_tokens: Some(cached),
        models,
    }))
}
