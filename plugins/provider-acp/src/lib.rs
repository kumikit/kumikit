//! `kumikit.provider-acp`: runs any agent that speaks the Agent Client Protocol, as a
//! provider backend for the `acp` key (`docs/spec/05-providers.md`). Other plugins
//! declare agents with a manifest entry and no code:
//!
//! ```toml
//! providers = [{ id = "claude", name = "Claude Code", acp = { command = "claude-agent-acp" } }]
//! ```
//!
//! Each session runs in its own instance (ADR 0010), so the session lives in a
//! thread-local. [`acp`] is the protocol logic, free of I/O and tested natively; this
//! file performs its actions with the host imports.

pub mod acp;
pub mod config;

use std::cell::RefCell;

use kumikit_provider::contracts::agent_commands;
use kumikit_provider::{
    Answer, AskRequest, Child, Error, ErrorCode, Event, Model, ModelOption, OptionValue, Plugin,
    Provider, ProviderRef, SessionConfig, SpawnRequest, UserInput, bus, events, models, process,
    steering, take_line,
};

use crate::acp::{Action, Attachment, Options, PermissionMode, Session};
use crate::config::Config;

/// Parses the `[kumikit-attachments:<guest_manifest>]` trailer appended by the plugin host
/// when a user turn includes attachments, returning the clean user text and loaded
/// attachments. Falls back to the raw text if the trailer or manifest cannot be read.
fn split_attachments(raw: &str) -> (String, Vec<Attachment>) {
    const MARKER: &str = "[kumikit-attachments:";
    let Some(idx) = raw.rfind(MARKER) else {
        return (raw.to_owned(), Vec::new());
    };
    let rest = &raw[idx + MARKER.len()..];
    let Some(end) = rest.find(']') else {
        return (raw.to_owned(), Vec::new());
    };
    let manifest_path = &rest[..end];
    let Ok(manifest_text) = std::fs::read_to_string(manifest_path) else {
        return (raw.to_owned(), Vec::new());
    };
    let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&manifest_text) else {
        return (raw.to_owned(), Vec::new());
    };
    let Some(items) = manifest["attachments"].as_array() else {
        return (raw.to_owned(), Vec::new());
    };
    let attachments: Vec<Attachment> = items
        .iter()
        .filter_map(|item| {
            Some(Attachment {
                name: item["name"].as_str()?.to_owned(),
                mime_type: item["mimeType"].as_str()?.to_owned(),
                host_path: item["hostPath"].as_str()?.to_owned(),
                data: item["data"].as_str().map(str::to_owned),
            })
        })
        .collect();
    let clean = raw[..idx].trim_end_matches('\n').to_owned();
    (clean, attachments)
}

struct Acp;

struct State {
    thread: String,
    session: Session,
    child: Child,
    buf: Vec<u8>,
    steer: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn err(code: ErrorCode, message: impl Into<String>) -> Error {
    Error::new(code, message)
}

fn is_cancelled(e: &Error) -> bool {
    e.code == ErrorCode::Cancelled
}

fn wit_event(e: acp::Event) -> Event {
    use acp::Event as A;
    let json = |v: &serde_json::Value| v.to_string();
    match e {
        A::TextDelta { text } => Event::TextDelta(text),
        A::TextDone { text } => Event::TextDone(text),
        A::ReasoningDelta { text } => Event::ReasoningDelta(text),
        A::ToolStarted { call, name, input } => Event::ToolStarted(events::ToolStarted {
            call,
            name,
            input: json(&input),
        }),
        A::ToolOutput { call, chunk } => Event::ToolOutput(events::ToolOutput { call, chunk }),
        A::ToolFinished { call, ok, result } => Event::ToolFinished(events::ToolFinished {
            call,
            ok,
            result: result.as_ref().map(json),
        }),
        A::FileChanged { path, diff } => Event::FileChanged(events::FileChanged { path, diff }),
        A::Usage {
            input_tokens,
            output_tokens,
            cost,
        } => Event::Usage(events::Usage {
            input_tokens,
            output_tokens,
            cached_input_tokens: 0,
            cost,
            models: Vec::new(),
        }),
        A::LimitReached { reset_at, message } => {
            Event::LimitReached(events::LimitReached { reset_at, message })
        }
        A::Plugin { kind, data } => Event::Plugin(events::PluginEvent {
            kind,
            data: json(&data),
        }),
        A::CommandsAvailable { .. } => Event::Plugin(events::PluginEvent {
            kind: "acp.session".into(),
            data: "null".into(),
        }),
    }
}

/// What ended a run of actions.
enum Stop {
    Ready(String),
    TurnDone,
}

/// What `read_next` returned from the agent or the steering inbox.
enum Input {
    Line(String),
    Steer(UserInput),
    Eof,
}

impl State {
    fn read_next(&mut self) -> Result<Input, Error> {
        loop {
            if let Some(line) = take_line(&mut self.buf, false) {
                return Ok(Input::Line(String::from_utf8_lossy(&line).into_owned()));
            }
            if self.steer && self.session.is_prompting() {
                match steering::read_stdout(&self.child, 64 * 1024)? {
                    steering::Read::Stdout(chunk) => self.buf.extend_from_slice(&chunk),
                    steering::Read::Input(input) => return Ok(Input::Steer(input)),
                    steering::Read::Eof => {
                        return Ok(match take_line(&mut self.buf, true) {
                            Some(l) => Input::Line(String::from_utf8_lossy(&l).into_owned()),
                            None => Input::Eof,
                        });
                    }
                }
            } else {
                match self.child.read_stdout(64 * 1024)? {
                    Some(chunk) => self.buf.extend_from_slice(&chunk),
                    None => {
                        return Ok(match take_line(&mut self.buf, true) {
                            Some(l) => Input::Line(String::from_utf8_lossy(&l).into_owned()),
                            None => Input::Eof,
                        });
                    }
                }
            }
        }
    }

    /// Performs actions, reading the agent's output when none are left, until the
    /// session is ready or the turn is done. A cancel (from any host call) becomes ACP
    /// `session/cancel`; the turn then ends when the agent says so.
    fn run(&mut self, mut queue: Vec<Action>) -> Result<Stop, Error> {
        queue.reverse();
        let mut cancelled = false;
        loop {
            let Some(action) = queue.pop() else {
                match self.read_next() {
                    Ok(Input::Line(l)) => {
                        queue.extend(self.session.on_line(&l).into_iter().rev());
                    }
                    Ok(Input::Steer(input)) => {
                        queue.extend(self.session.steer(&input.text).into_iter().rev());
                    }
                    Ok(Input::Eof) => return Err(err(ErrorCode::Io, "the agent exited")),
                    Err(e) if is_cancelled(&e) => {
                        cancelled = true;
                        queue.extend(self.session.cancel().into_iter().rev());
                    }
                    Err(e) => return Err(e),
                }
                continue;
            };
            match action {
                Action::Write(mut line) => {
                    line.push('\n');
                    self.child.write_stdin(line.as_bytes())?;
                }
                Action::Emit(acp::Event::CommandsAvailable { commands }) => {
                    if !self.thread.is_empty() {
                        let msg = agent_commands::CommandsMessage {
                            thread: self.thread.clone(),
                            commands: commands
                                .into_iter()
                                .map(|c| agent_commands::CommandInfo {
                                    name: c.name,
                                    description: c.description,
                                    hint: c.hint,
                                })
                                .collect(),
                        };
                        if let Ok(data) = serde_json::to_string(&msg) {
                            match bus::publish(&bus::Message {
                                topic: agent_commands::COMMANDS_TOPIC.into(),
                                scope: None,
                                kind: "commands".into(),
                                key: Some(self.thread.clone()),
                                data,
                            }) {
                                Ok(()) => {}
                                Err(_) if cancelled => {}
                                Err(e) if is_cancelled(&e) => {
                                    cancelled = true;
                                    queue.extend(self.session.cancel().into_iter().rev());
                                }
                                Err(e) => return Err(e),
                            }
                        }
                    }
                }
                Action::Emit(e) => match events::emit(&wit_event(e)) {
                    Ok(()) => {}
                    // After a cancel the turn is over for the kernel; finish quietly.
                    Err(_) if cancelled => {}
                    Err(e) if is_cancelled(&e) => {
                        cancelled = true;
                        queue.extend(self.session.cancel().into_iter().rev());
                    }
                    Err(e) => return Err(e),
                },
                Action::Approve {
                    request,
                    kind,
                    summary,
                    detail,
                } => {
                    let options = detail["options"].clone();
                    let decision = if cancelled {
                        acp::Decision::Cancelled
                    } else {
                        match events::ask(&AskRequest {
                            kind,
                            summary,
                            detail: Some(detail.to_string()),
                            form: None,
                        }) {
                            Ok(Answer::Allow(_)) => acp::Decision::Allow,
                            Ok(Answer::AllowAlways) => acp::Decision::AllowAlways,
                            Ok(Answer::Deny) => acp::Decision::Deny,
                            Err(e) if is_cancelled(&e) => {
                                cancelled = true;
                                queue.extend(self.session.cancel().into_iter().rev());
                                acp::Decision::Cancelled
                            }
                            Err(e) => return Err(e),
                        }
                    };
                    queue.extend(
                        self.session
                            .decide(&request, &options, decision)
                            .into_iter()
                            .rev(),
                    );
                }
                Action::Ready { session } => return Ok(Stop::Ready(session)),
                Action::TurnDone => return Ok(Stop::TurnDone),
                Action::Failed(m) => return Err(err(ErrorCode::Internal, m)),
            }
        }
    }
}

fn config(provider: &ProviderRef) -> Result<Config, Error> {
    let text = provider.config.as_deref().ok_or_else(|| {
        err(
            ErrorCode::InvalidArgument,
            "the provider entry has no `acp` table",
        )
    })?;
    Config::parse(text).map_err(|e| err(ErrorCode::InvalidArgument, e))
}

impl Plugin for Acp {
    fn activate() -> Result<(), Error> {
        Ok(())
    }

    fn deactivate() {
        STATE.with(|s| {
            if let Some(state) = s.borrow_mut().take() {
                state.child.kill();
            }
        });
    }
}

/// Probes an ACP agent with `initialize` (+ optional `authenticate`) + `session/new` to
/// discover the models it reports. Returns `None` on any spawn, protocol, or empty-list
/// failure so `list_models` can fall back cleanly to the static manifest default.
fn probe_models(config: &Config) -> Option<Vec<Model>> {
    let child = process::spawn(&SpawnRequest {
        program: config.command.clone(),
        args: config.args.clone(),
        cwd: None,
        env: config.env.clone().into_iter().collect(),
        secret_env: config.secret_env.clone().into_iter().collect(),
    })
    .ok()?;
    let cwd = std::env::var("KUMIKIT_PROBE_DIR").unwrap_or_else(|_| "/".to_owned());
    let mut state = State {
        thread: String::new(),
        session: Session::new(Options {
            cwd,
            auth_method: config.auth_method.clone(),
            probe_only: true,
            ..Options::default()
        }),
        child,
        buf: Vec::new(),
        steer: false,
    };
    let start = state.session.start();
    let res = state.run(start);
    state.child.close_stdin();
    state.child.kill();
    let Ok(Stop::Ready(_)) = res else {
        return None;
    };
    let discovered = state.session.discovered_models();
    if discovered.is_empty() {
        return None;
    }
    let options: Vec<ModelOption> = state
        .session
        .discovered_options()
        .iter()
        .map(model_option)
        .collect();
    Some(
        discovered
            .iter()
            .map(|m| Model {
                id: m.id.clone(),
                label: m.label.clone(),
                capabilities: Vec::new(),
                options: options.clone(),
            })
            .collect(),
    )
}

/// A discovered ACP setting as a model setting (ADR 0033).
fn model_option(o: &acp::DiscoveredOption) -> ModelOption {
    ModelOption {
        id: o.id.clone(),
        label: o.label.clone(),
        kind: o.kind.clone(),
        values: o
            .values
            .iter()
            .map(|(value, label, description)| OptionValue {
                value: value.clone(),
                label: label.clone(),
                description: description.clone(),
            })
            .collect(),
        default: o.current.clone(),
    }
}

fn with_steer_cap(mut models: Vec<Model>, steer: bool) -> Vec<Model> {
    if steer {
        for m in &mut models {
            if !m.capabilities.iter().any(|c| c == "steer") {
                m.capabilities.push("steer".into());
            }
        }
    }
    models
}

impl Provider for Acp {
    fn list_models(provider: ProviderRef) -> Result<Vec<Model>, Error> {
        let cfg = config(&provider)?;
        let models = if !cfg.models.is_empty() {
            cfg.models()
                .into_iter()
                .map(|m| Model {
                    id: m.id,
                    label: m.label,
                    capabilities: m.capabilities,
                    options: Vec::new(),
                })
                .collect()
        } else if let Some(found) = probe_models(&cfg) {
            found
        } else {
            cfg.models()
                .into_iter()
                .map(|m| Model {
                    id: m.id,
                    label: m.label,
                    capabilities: m.capabilities,
                    options: Vec::new(),
                })
                .collect()
        };
        Ok(with_steer_cap(models, cfg.steer))
    }

    fn start_session(provider: ProviderRef, cfg: SessionConfig) -> Result<String, Error> {
        let config = config(&provider)?;
        let child = process::spawn(&SpawnRequest {
            program: config.command.clone(),
            args: config.args_for(&cfg.model),
            cwd: None,
            env: config.env.clone().into_iter().collect(),
            secret_env: config.secret_env.clone().into_iter().collect(),
        })?;
        let acp_model = if config.model_arg.is_some() {
            None
        } else {
            Some(cfg.model.clone())
        };
        let permission_mode = cfg
            .options
            .iter()
            .find(|(k, _)| k == "permission-mode")
            .map(|(_, v)| PermissionMode::parse(v))
            .unwrap_or_default();
        let mut state = State {
            thread: cfg.thread,
            session: Session::new(Options {
                cwd: cfg.workspace_root,
                resume: cfg.resume,
                model: acp_model,
                mode: config.mode.clone(),
                permission_mode,
                auth_method: config.auth_method.clone(),
                mcp: cfg.mcp_server.map(|m| acp::McpStdio {
                    name: m.name,
                    command: m.command,
                    args: m.args,
                    env: m.env,
                }),
                probe_only: false,
                settings: cfg
                    .options
                    .iter()
                    .filter_map(|(k, v)| {
                        k.strip_prefix(models::OPTION_PREFIX)
                            .map(|id| (id.to_owned(), v.clone()))
                    })
                    .collect(),
            }),
            child,
            buf: Vec::new(),
            steer: config.steer,
        };
        let start = state.session.start();
        let id = match state.run(start)? {
            Stop::Ready(id) => id,
            Stop::TurnDone => return Err(err(ErrorCode::Internal, "unexpected turn end")),
        };
        STATE.with(|s| *s.borrow_mut() = Some(state));
        Ok(id)
    }

    fn send(_session: String, input: UserInput) -> Result<(), Error> {
        STATE.with(|s| {
            let mut guard = s.borrow_mut();
            let state = guard
                .as_mut()
                .ok_or_else(|| err(ErrorCode::Conflict, "no session is open"))?;
            let (text, attachments) = split_attachments(&input.text);
            let prompt = state.session.prompt_with_attachments(&text, &attachments);
            state.run(prompt).map(|_| ())
        })
    }

    fn end_session(_session: String) {
        STATE.with(|s| {
            if let Some(state) = s.borrow_mut().take() {
                state.child.close_stdin();
                state.child.kill();
            }
        });
    }
}

kumikit_provider::export_provider!(Acp);
