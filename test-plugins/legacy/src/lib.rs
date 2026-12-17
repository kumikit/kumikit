//! Pre-0.6 WASM provider exercising C2 adapters (`usage.emit-limits`, `usage.probe`,
//! `session.emit-commands`, `session.emit-limit`, `ask.questions`).
// C3: remove

#[allow(missing_docs, clippy::all, unsafe_code)]
mod provider_wit {
    wit_bindgen::generate!({
        path: [
            "../../wit/kumikit-host@0.2.0",
            "../../wit/kumikit-plugin@0.2.0",
            "../../wit/kumikit-provider@0.2.0",
        ],
        world: "kumikit:provider/plugin",
        pub_export_macro: true,
        export_macro_name: "export_legacy_provider",
        default_bindings_module: "crate::provider_wit",
        generate_all,
    });
}

#[allow(missing_docs, clippy::all, unsafe_code)]
mod usage_wit {
    wit_bindgen::generate!({
        path: [
            "../../wit/kumikit-host@0.2.0",
            "../../wit/kumikit-plugin@0.2.0",
            "../../wit/kumikit-provider@0.2.0",
            "../../wit/kumikit-usage@0.1.0",
        ],
        world: "kumikit:usage/reporter",
        with: {
            "kumikit:host/types@0.2.0": crate::provider_wit::kumikit::host::types,
        },
        generate_all,
    });
}

#[allow(missing_docs, clippy::all, unsafe_code)]
mod usage_reader_wit {
    wit_bindgen::generate!({
        path: [
            "../../wit/kumikit-host@0.2.0",
            "../../wit/kumikit-plugin@0.2.0",
            "../../wit/kumikit-provider@0.2.0",
            "../../wit/kumikit-usage@0.1.0",
        ],
        world: "kumikit:usage/reader",
        pub_export_macro: true,
        export_macro_name: "export_legacy_reader",
        default_bindings_module: "crate::usage_reader_wit",
        with: {
            "kumikit:host/types@0.2.0": crate::provider_wit::kumikit::host::types,
            "kumikit:provider/types@0.2.0": crate::provider_wit::kumikit::provider::types,
            "kumikit:usage/types@0.1.0": crate::usage_wit::kumikit::usage::types,
        },
        generate_all,
    });
}

#[allow(missing_docs, clippy::all, unsafe_code)]
mod session_wit {
    wit_bindgen::generate!({
        path: [
            "../../wit/kumikit-host@0.2.0",
            "../../wit/kumikit-session@0.1.0",
        ],
        world: "kumikit:session/provider-events",
        with: {
            "kumikit:host/types@0.2.0": crate::provider_wit::kumikit::host::types,
        },
        generate_all,
    });
}

#[allow(missing_docs, clippy::all, unsafe_code)]
mod ask_wit {
    wit_bindgen::generate!({
        path: [
            "../../wit/kumikit-host@0.2.0",
            "../../wit/kumikit-ask@0.1.0",
        ],
        world: "kumikit:ask/provider-questions",
        with: {
            "kumikit:host/types@0.2.0": crate::provider_wit::kumikit::host::types,
        },
        generate_all,
    });
}

use ask_wit::kumikit::ask::questions::{self, Question, QuestionOption, Response};
use provider_wit::kumikit::host::events::{self, Event};
use provider_wit::kumikit::host::kv;
use provider_wit::kumikit::host::types::{Error, ErrorCode};
use provider_wit::kumikit::plugin::types::{CallContext, CommandResult};
use provider_wit::kumikit::provider::types::{Model, ProviderRef, SessionConfig, UserInput};
use session_wit::kumikit::session::events as session_events;
use usage_wit::kumikit::usage::report as usage_report;
use usage_wit::kumikit::usage::types::{LimitWindow, Limits};

struct Legacy;

fn err(code: ErrorCode, message: impl Into<String>) -> Error {
    Error {
        code,
        message: message.into(),
    }
}

fn sample_limits(percent: f32) -> Limits {
    Limits {
        plan: Some("Legacy plan".into()),
        account: None,
        account_url: None,
        windows: vec![LimitWindow {
            id: "five-hour".into(),
            label: "5 hours".into(),
            group: None,
            used_percent: percent,
            resets_at: Some("2026-11-15T15:00:00.000Z".into()),
            model: None,
        }],
    }
}

fn strip_title_hint(text: &str) -> &str {
    if text.starts_with("[Thread title]") {
        text.split_once("\n\n").map_or(text, |(_, rest)| rest)
    } else {
        text
    }
}

impl provider_wit::exports::kumikit::plugin::lifecycle::Guest for Legacy {
    fn activate() -> Result<(), Error> {
        Ok(())
    }

    fn deactivate() {}
}

impl provider_wit::exports::kumikit::plugin::rpc::Guest for Legacy {
    fn handle(method: String, _params: String, _ctx: CallContext) -> Result<String, Error> {
        Err(err(ErrorCode::NotFound, format!("no method {method}")))
    }
}

impl provider_wit::exports::kumikit::plugin::commands::Guest for Legacy {
    fn run(id: String, _args: String, _ctx: CallContext) -> Result<CommandResult, Error> {
        Err(err(ErrorCode::NotFound, format!("no command {id}")))
    }
}

impl provider_wit::exports::kumikit::plugin::timers::Guest for Legacy {
    fn fire(key: String, _due: String) -> Result<(), Error> {
        Err(err(ErrorCode::NotFound, format!("no timer {key}")))
    }
}

impl provider_wit::exports::kumikit::provider::provider::Guest for Legacy {
    fn list_models(_provider: ProviderRef) -> Result<Vec<Model>, Error> {
        Ok(vec![Model {
            id: "legacy".into(),
            label: "Legacy".into(),
            capabilities: Vec::new(),
        }])
    }

    fn start_session(_provider: ProviderRef, config: SessionConfig) -> Result<String, Error> {
        Ok(format!("legacy:{}", config.thread))
    }

    fn send(_session: String, input: UserInput) -> Result<(), Error> {
        let cmd = strip_title_hint(&input.text).trim();
        let words: Vec<&str> = cmd.split_whitespace().collect();
        match words.as_slice() {
            ["limits", pct] => {
                let pct: f32 = pct
                    .parse()
                    .map_err(|_| err(ErrorCode::InvalidArgument, "bad percent"))?;
                usage_report::emit_limits(&sample_limits(pct))?;
                events::emit(&Event::TextDone("reported".into()))
            }
            ["commands"] => {
                session_events::emit_commands(&[session_events::CommandInfo {
                    name: "plan".into(),
                    description: Some("Draft a plan".into()),
                    hint: Some("<goal>".into()),
                }])?;
                events::emit(&Event::TextDone("commands emitted".into()))
            }
            ["limit-reached"] => {
                session_events::emit_limit(Some("2026-11-15T16:00:00.000Z"), "rate limit reached")?;
                events::emit(&Event::TextDone("limited".into()))
            }
            ["ask"] => {
                let qs = vec![
                    Question {
                        id: "auth".into(),
                        header: Some("Auth".into()),
                        question: "Which auth?".into(),
                        options: vec![
                            QuestionOption {
                                label: "OAuth".into(),
                                description: Some("Token based".into()),
                            },
                            QuestionOption {
                                label: "API key".into(),
                                description: None,
                            },
                        ],
                        multi_select: false,
                        allow_other: true,
                    },
                    Question {
                        id: "scopes".into(),
                        header: Some("Scopes".into()),
                        question: "Which scopes?".into(),
                        options: vec![
                            QuestionOption {
                                label: "read".into(),
                                description: None,
                            },
                            QuestionOption {
                                label: "write".into(),
                                description: None,
                            },
                        ],
                        multi_select: true,
                        allow_other: true,
                    },
                ];
                let reply = match questions::ask("question", "Which auth?", None, &qs)? {
                    Response::Answered(answers) => {
                        let parts: Vec<String> = answers
                            .into_iter()
                            .map(|a| format!("{}={}", a.question, a.values.join(",")))
                            .collect();
                        format!("answered: {}", parts.join(";"))
                    }
                    Response::Declined => "declined".into(),
                };
                events::emit(&Event::TextDone(reply))
            }
            ["ask-empty"] => {
                questions::ask("question", "Empty?", None, &[])?;
                Ok(())
            }
            _ => events::emit(&Event::TextDone(format!("echo: {cmd}"))),
        }
    }

    fn end_session(_session: String) {}
}

impl usage_reader_wit::exports::kumikit::usage::probe::Guest for Legacy {
    fn read_limits(_provider: ProviderRef) -> Result<Option<Limits>, Error> {
        let reads = kv::get("limit-reads")?
            .and_then(|v| String::from_utf8(v).ok())
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0)
            + 1;
        kv::set("limit-reads", reads.to_string().as_bytes())?;
        Ok(Some(sample_limits(reads as f32 * 15.0)))
    }
}

#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
const _: () = {
    provider_wit::export_legacy_provider!(Legacy with_types_in provider_wit);
    usage_reader_wit::export_legacy_reader!(Legacy with_types_in usage_reader_wit);
};
