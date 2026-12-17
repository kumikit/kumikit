//! Test plugin: a deterministic provider for host and kernel tests (plugin API 0.6).
//! Built only with the public SDK.

use kumikit_provider::contracts::usage::{
    LIMITS_TOPIC, LimitWindow, Limits, Snapshot, sanitize_limits,
};
use kumikit_provider::{
    Answer, AskRequest, CallContext, CommandResult, Error, ErrorCode, Event, Model, ModelOption,
    ModelUsage, OptionValue, Plugin, Provider, ProviderRef, SessionConfig, SpawnRequest, UserInput,
    bus, events, kv, log, process, secrets, settings,
};
use serde_json::{Value, json};

struct Probe;

/// The session id encodes `<model>:<thread>:<provider>`, so `send` knows both the
/// scenario and the qualified provider id (which varies when `probe` is installed under
/// another plugin id such as `acme.probe`).
fn model_of(session: &str) -> &str {
    session.split_once(':').map_or("probe", |(m, _)| m)
}

fn provider_of(session: &str) -> &str {
    session
        .split_once(':')
        .and_then(|(_, rest)| rest.split_once(':'))
        .map_or("test.probe/probe", |(_, p)| p)
}

fn fail(code: ErrorCode, message: impl Into<String>) -> Error {
    Error::new(code, message)
}

fn emit(e: Event) -> Result<(), Error> {
    events::emit(&e)
}

impl Plugin for Probe {
    fn activate() -> Result<(), Error> {
        Ok(())
    }

    fn deactivate() {}

    /// Methods: `echo` (core), `cwd`/`cwd-core`, `fail`, `kumikit.usage@1/read-limits`,
    /// and commands `command/greet`, `command/greet-submit`.
    fn handle(method: String, params: String, ctx: CallContext) -> Result<String, Error> {
        match method.as_str() {
            "echo" => Ok(params),
            "cwd" | "cwd-core" => {
                let child = process::spawn(&request("fake-acp-agent", &["cwd"]))?;
                child.close_stdin();
                let mut out = Vec::new();
                while let Some(chunk) = child.read_stdout(64 * 1024)? {
                    out.extend(chunk);
                }
                child.wait()?;
                let cwd = String::from_utf8_lossy(&out).trim().to_owned();
                let ws = ctx.workspace.map(|w| w.id).unwrap_or_default();
                Ok(format!(r#"{{"cwd":{cwd:?},"workspace":{ws:?}}}"#))
            }
            "fail" => Err(fail(
                if params.contains("not_found") {
                    ErrorCode::NotFound
                } else {
                    ErrorCode::Internal
                },
                "scripted",
            )),
            "kumikit.usage@1/read-limits" => {
                let reads = kv::get("limit-reads")?
                    .and_then(|v| String::from_utf8(v).ok())
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(0)
                    + 1;
                kv::set("limit-reads", reads.to_string().as_bytes())?;
                serde_json::to_string(&Some(limits(f64::from(reads) * 10.0)))
                    .map_err(|e| fail(ErrorCode::Internal, e.to_string()))
            }
            "command/greet" => CommandResult {
                message: Some("hello from the probe".into()),
                view: Some(
                    r#"{"model":"form","schema":{"type":"object","properties":{"name":{"type":"string","title":"Name"}}},"values":{},"submit":"greet-submit"}"#.into(),
                ),
            }
            .to_json(),
            "command/greet-submit" => CommandResult::message(format!("submitted {params}")).to_json(),
            _ => Err(fail(ErrorCode::NotFound, format!("no method {method}"))),
        }
    }
}

impl Provider for Probe {
    fn list_models(_provider: ProviderRef) -> Result<Vec<Model>, Error> {
        let effort = ModelOption {
            id: "effort".into(),
            label: "Effort".into(),
            kind: Some("effort".into()),
            values: ["low", "high"]
                .map(|v| OptionValue {
                    value: v.into(),
                    label: v.into(),
                    description: None,
                })
                .to_vec(),
            default: Some("low".into()),
        };
        Ok(["probe", "echo", "tool-approval", "fail"]
            .map(|id| Model {
                id: id.into(),
                label: id.into(),
                capabilities: if id == "probe" {
                    vec!["steer".into()]
                } else {
                    Vec::new()
                },
                options: if id == "probe" {
                    vec![effort.clone()]
                } else {
                    Vec::new()
                },
            })
            .to_vec())
    }

    fn start_session(provider: ProviderRef, config: SessionConfig) -> Result<String, Error> {
        let mcp = match &config.mcp_server {
            Some(m) => {
                let env: Vec<String> = m.env.iter().map(|(k, v)| format!("{k:?}:{v:?}")).collect();
                let args: Vec<String> = m.args.iter().map(|a| format!("{a:?}")).collect();
                format!(
                    r#"{{"name":{:?},"command":{:?},"args":[{}],"env":{{{}}}}}"#,
                    m.name,
                    m.command,
                    args.join(","),
                    env.join(",")
                )
            }
            None => "null".into(),
        };
        kv::set(&format!("mcp:{}", config.thread), mcp.as_bytes())?;
        let options: Vec<String> = config
            .options
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        kv::set(
            &format!("options:{}", config.thread),
            options.join(",").as_bytes(),
        )?;
        Ok(format!(
            "{}:{}:{}/{}",
            config.model, config.thread, provider.plugin, provider.id
        ))
    }

    fn send(session: String, input: UserInput) -> Result<(), Error> {
        let provider_id = provider_of(&session);
        match model_of(&session) {
            "echo" => echo(strip_title_hint(&input.text)),
            "tool-approval" => tool_approval(),
            "fail" => {
                emit(Event::TextDelta("about to fail".into()))?;
                Err(fail(ErrorCode::Internal, "scripted failure"))
            }
            _ => probe(
                provider_id,
                strip_side_context(strip_title_hint(&input.text)),
            ),
        }
    }

    fn end_session(_session: String) {}
}

fn echo(text: &str) -> Result<(), Error> {
    for word in text.split_inclusive(' ') {
        emit(Event::TextDelta(word.to_owned()))?;
    }
    emit(Event::TextDone(text.to_owned()))?;
    let words = text.split_whitespace().count() as u64;
    emit(Event::Usage(events::Usage {
        input_tokens: words,
        output_tokens: words,
        cached_input_tokens: 0,
        cost: None,
        models: Vec::new(),
    }))
}

/// The M0 scripted provider's `tool-approval` scenario, event for event.
fn tool_approval() -> Result<(), Error> {
    let input = r#"{"command":"ls"}"#;
    emit(Event::TextDelta("I'll list the files.".into()))?;
    emit(Event::ToolStarted(events::ToolStarted {
        call: "call-1".into(),
        name: "shell".into(),
        input: input.into(),
    }))?;
    let answer = events::ask(&AskRequest {
        kind: "tool".into(),
        summary: "Run `ls` in the workspace".into(),
        detail: Some(input.into()),
        form: None,
    })?;
    let text = match answer {
        Answer::Allow(_) | Answer::AllowAlways => {
            emit(Event::ToolOutput(events::ToolOutput {
                call: "call-1".into(),
                chunk: "README.md\nsrc\n".into(),
            }))?;
            emit(Event::ToolFinished(events::ToolFinished {
                call: "call-1".into(),
                ok: true,
                result: Some(r#"{"exitCode":0}"#.into()),
            }))?;
            "The workspace has README.md and src."
        }
        Answer::Deny => {
            emit(Event::ToolFinished(events::ToolFinished {
                call: "call-1".into(),
                ok: false,
                result: Some(r#"{"denied":true}"#.into()),
            }))?;
            "The tool call was denied."
        }
    };
    emit(Event::TextDelta(format!(" {text}")))?;
    emit(Event::TextDone(format!("I'll list the files. {text}")))?;
    emit(Event::Usage(events::Usage {
        input_tokens: 12,
        output_tokens: 9,
        cached_input_tokens: 0,
        cost: None,
        models: Vec::new(),
    }))
}

fn spawn(req: SpawnRequest, report: bool) -> Result<(), Error> {
    let child = process::spawn(&req)?;
    child.close_stdin();
    let mut out = Vec::new();
    while let Some(chunk) = child.read_stdout(64 * 1024)? {
        out.extend(chunk);
    }
    child.wait()?;
    if report {
        emit(Event::TextDone(String::from_utf8_lossy(&out).into_owned()))?;
    }
    Ok(())
}

fn request(program: &str, args: &[&str]) -> SpawnRequest {
    SpawnRequest {
        program: program.into(),
        args: args.iter().map(|s| (*s).to_owned()).collect(),
        cwd: None,
        env: Vec::new(),
        secret_env: Vec::new(),
    }
}

fn strip_title_hint(text: &str) -> &str {
    if text.starts_with("[Thread title]") {
        text.split_once("\n\n").map_or(text, |(_, rest)| rest)
    } else {
        text
    }
}

fn strip_side_context(text: &str) -> &str {
    const END: &str = "[End of main thread context — answer the side question below]\n\n";
    if text.starts_with("[Main thread context]") {
        text.split_once(END).map_or(text, |(_, rest)| rest)
    } else {
        text
    }
}

fn limits(percent: f64) -> Limits {
    Limits {
        plan: Some("Probe plan".into()),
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

fn probe(provider_id: &str, command: &str) -> Result<(), Error> {
    let words: Vec<&str> = command.split_whitespace().collect();
    match words.as_slice() {
        ["limits", percent] => {
            let percent: f64 = percent
                .parse()
                .map_err(|_| fail(ErrorCode::InvalidArgument, "not a number"))?;
            let clean = sanitize_limits(limits(percent))
                .map_err(|e| fail(ErrorCode::InvalidArgument, e))?;
            let snapshot = Snapshot {
                provider: provider_id.into(),
                limits: Some(clean),
                observed: None,
            };
            let data = serde_json::to_string(&snapshot)
                .map_err(|e| fail(ErrorCode::Internal, e.to_string()))?;
            bus::publish(&bus::Message {
                topic: LIMITS_TOPIC.into(),
                scope: None,
                kind: "limits".into(),
                key: Some(provider_id.into()),
                data,
            })?;
            emit(Event::TextDone("reported".into()))
        }
        ["limits-invalid", kind] => {
            let bad = match *kind {
                "nan" => limits(f64::NAN),
                "reset" => {
                    let mut l = limits(10.0);
                    l.windows[0].resets_at = Some("not-a-timestamp".into());
                    l
                }
                "too-many" => {
                    let mut l = limits(10.0);
                    l.windows = (0..33)
                        .map(|i| LimitWindow {
                            id: format!("w-{i}"),
                            label: format!("Window {i}"),
                            group: None,
                            used_percent: 10.0,
                            resets_at: None,
                            model: None,
                        })
                        .collect();
                    l
                }
                other => return Err(fail(ErrorCode::InvalidArgument, format!("unknown {other}"))),
            };
            let _ = sanitize_limits(bad).map_err(|e| fail(ErrorCode::InvalidArgument, e))?;
            emit(Event::TextDone("reported".into()))
        }
        ["usage-models"] => {
            let m = |model: &str, input, cached| ModelUsage {
                model: model.into(),
                input_tokens: input,
                output_tokens: 3,
                cached_input_tokens: cached,
                cost: Some(0.5),
            };
            emit(Event::Usage(events::Usage {
                input_tokens: 110,
                output_tokens: 6,
                cached_input_tokens: 60,
                cost: Some(1.0),
                models: vec![m("probe", 100, 60), m("probe-small", 10, 0)],
            }))?;
            emit(Event::TextDone("reported".into()))
        }
        ["spawn", program, rest @ ..] => {
            let mut req = request(program, &["cwd"]);
            req.cwd = rest.first().map(|c| (*c).to_owned());
            spawn(req, false)
        }
        ["run", args @ ..] => spawn(request("fake-acp-agent", args), false),
        ["report", program] => spawn(request(program, &["cwd"]), true),
        ["spawn-secret", var, secret] => {
            let mut req = request("fake-acp-agent", &["env"]);
            req.secret_env = vec![((*var).to_owned(), (*secret).to_owned())];
            spawn(req, false)
        }
        ["secret", name] => secrets::get(name).map(|_| ()),
        ["http", url] => {
            match kumikit_provider::http::send(&kumikit_provider::http::Request::get(*url)) {
                Ok(r) => emit(Event::TextDone(format!(
                    "{} {}",
                    r.status,
                    String::from_utf8_lossy(&r.body)
                ))),
                Err(e) if e.denied => Err(fail(ErrorCode::PermissionDenied, format!("http: {e}"))),
                Err(e) => Err(fail(ErrorCode::Io, format!("http: {e}"))),
            }
        }
        ["mcp-info", thread] => {
            let v = kv::get(&format!("mcp:{thread}"))?.unwrap_or_else(|| b"null".to_vec());
            emit(Event::TextDone(String::from_utf8_lossy(&v).into_owned()))
        }
        ["settings"] => emit(Event::TextDone(settings::get()?)),
        ["log-secret", name] => {
            let value = secrets::get(name)?.unwrap_or_default();
            log::log(log::Level::Warn, &format!("probe read {value}"));
            Ok(())
        }
        ["session-options", thread] => {
            let v = kv::get(&format!("options:{thread}"))?.unwrap_or_default();
            emit(Event::TextDone(String::from_utf8_lossy(&v).into_owned()))
        }
        ["kv"] => {
            kv::set("a/1", b"one")?;
            kv::set("a/2", b"two")?;
            kv::set("b", b"three")?;
            let got = kv::get("a/1")?;
            let keys = kv::list("a/")?;
            kv::delete("a/1")?;
            let gone = kv::get("a/1")?;
            if got.as_deref() == Some(&b"one"[..]) && keys == ["a/1", "a/2"] && gone.is_none() {
                Ok(())
            } else {
                Err(fail(
                    ErrorCode::Internal,
                    format!("kv mismatch: {got:?} {keys:?} {gone:?}"),
                ))
            }
        }
        ["fs-own"] => std::fs::write("/data/probe.txt", b"hello")
            .and_then(|()| std::fs::read("/data/probe.txt"))
            .map_err(|e| fail(ErrorCode::Io, format!("fs: {e}")))
            .and_then(|b| {
                if b == b"hello" {
                    Ok(())
                } else {
                    Err(fail(ErrorCode::Internal, "fs: wrong contents"))
                }
            }),
        ["fs-escape", path] => match std::fs::read(path) {
            Ok(_) => Err(fail(
                ErrorCode::Internal,
                format!("read {path} outside the sandbox"),
            )),
            Err(e) => Err(fail(ErrorCode::PermissionDenied, format!("fs: {e}"))),
        },
        ["socket"] => match std::net::TcpStream::connect("127.0.0.1:9") {
            Ok(_) => Err(fail(ErrorCode::Internal, "opened a socket")),
            Err(e) => Err(fail(ErrorCode::PermissionDenied, format!("socket: {e}"))),
        },
        ["trap"] => panic!("probe trap"),
        ["spin"] => {
            let mut n: u64 = 0;
            loop {
                n = std::hint::black_box(n.wrapping_add(1));
            }
        }
        ["oom", mib] => {
            let mib: usize = mib.parse().unwrap_or(1024);
            let mut blocks: Vec<Vec<u8>> = Vec::new();
            for _ in 0..mib {
                blocks.push(vec![1u8; 1 << 20]);
            }
            Err(fail(
                ErrorCode::Internal,
                format!("allocated {} MiB", blocks.len()),
            ))
        }
        ["hang"] => {
            let child = process::spawn(&request("fake-acp-agent", &["hang"]))?;
            child.read_stdout(1).map(|_| ())
        }
        ["steer"] => {
            let child = process::spawn(&request("fake-acp-agent", &["hang"]))?;
            loop {
                match kumikit_provider::steering::read_stdout(&child, 1)? {
                    kumikit_provider::steering::Read::Input(input) => {
                        emit(Event::TextDone(format!("steered: {}", input.text)))?;
                        return Ok(());
                    }
                    kumikit_provider::steering::Read::Eof => return Ok(()),
                    kumikit_provider::steering::Read::Stdout(_) => {}
                }
            }
        }
        ["ask"] => {
            let schema = json!({
                "type": "object",
                "properties": {
                    "auth": {
                        "type": "string",
                        "title": "Auth",
                        "description": "Which auth?",
                        "oneOf": [
                            { "const": "OAuth", "description": "Token based" },
                            { "const": "API key" }
                        ],
                        "x-other": true
                    },
                    "scopes": {
                        "type": "array",
                        "title": "Scopes",
                        "description": "Which scopes?",
                        "uniqueItems": true,
                        "items": {
                            "oneOf": [
                                { "const": "read" },
                                { "const": "write" }
                            ]
                        },
                        "x-other": true
                    }
                },
                "required": ["auth", "scopes"]
            });
            let reply = match events::ask(&AskRequest {
                kind: "question".into(),
                summary: "Which auth?".into(),
                detail: None,
                form: Some(schema.to_string()),
            })? {
                Answer::Allow(Some(raw)) => {
                    let v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
                    let auth = v["auth"].as_str().unwrap_or_default();
                    let scopes: Vec<&str> = v["scopes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    format!("answered: auth={auth};scopes={}", scopes.join(","))
                }
                Answer::Allow(None) | Answer::AllowAlways => "answered: empty".into(),
                Answer::Deny => "declined".into(),
            };
            emit(Event::TextDone(reply))
        }
        ["ask-empty"] => {
            events::ask(&AskRequest {
                kind: "question".into(),
                summary: "Empty?".into(),
                detail: None,
                form: Some(r#"{"type":"object","properties":{}}"#.into()),
            })?;
            Ok(())
        }
        ["ignore-cancel"] => {
            let child = process::spawn(&request("fake-acp-agent", &["hang"]))?;
            loop {
                match child.read_stdout(1) {
                    Ok(None) => return Ok(()),
                    Ok(Some(_)) => {}
                    Err(e) if e.code == ErrorCode::Cancelled => {}
                    Err(e) => return Err(e),
                }
            }
        }
        _ => Err(fail(
            ErrorCode::InvalidArgument,
            format!("unknown probe command `{command}`"),
        )),
    }
}

kumikit_provider::export_provider!(Probe);
