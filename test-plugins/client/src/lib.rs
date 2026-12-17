//! Test plugin: each command calls one `core.request` protocol method with the command's
//! JSON args and returns the result as JSON in the message, or the host's error
//! unchanged, so tests see its code. Built only with the public 0.6 SDK.

use std::sync::Mutex;

use kumikit_plugin::timers::{self, Missed, Schedule};
use kumikit_plugin::{
    BusEvent, CallContext, CommandResult, Error, ErrorCode, Plugin, TimerParams, core, kv,
};
use serde_json::{Value, json};

struct Client;

static RECEIVED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, Error> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(ErrorCode::InvalidArgument, format!("missing {key}")))
}

fn opt(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn core_json(method: &str, params: Value) -> Result<Value, Error> {
    let raw = core::request(method, &params.to_string())?;
    serde_json::from_str(&raw).map_err(|e| Error::new(ErrorCode::Internal, e.to_string()))
}

fn thread_json(t: &Value) -> Value {
    json!({
        "id": t["id"],
        "workspace": t["workspace"],
        "status": t["status"],
        "provider": t["provider"],
    })
}

fn run(id: &str, args: &Value) -> Result<Value, Error> {
    Ok(match id {
        "workspaces" => {
            let r = core_json("workspace.list", json!({}))?;
            Value::from_iter(
                r["workspaces"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|w| json!({ "id": w["id"], "name": w["name"] })),
            )
        }
        "providers" => {
            let r = core_json("provider.list", json!({}))?;
            Value::from_iter(
                r["providers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|p| p["id"].clone()),
            )
        }
        "threads" => {
            let r = core_json(
                "thread.list",
                json!({ "workspace": arg(args, "workspace")? }),
            )?;
            Value::from_iter(
                r["threads"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(thread_json),
            )
        }
        "get" => core_json("thread.get", json!({ "thread": arg(args, "thread")? }))?,
        "create" => {
            let r = core_json(
                "thread.create",
                json!({
                    "workspace": arg(args, "workspace")?,
                    "provider": opt(args, "provider"),
                    "model": opt(args, "model"),
                }),
            )?;
            thread_json(&r["thread"])
        }
        "models" => {
            let r = core_json(
                "provider.models",
                json!({ "provider": arg(args, "provider")? }),
            )?;
            r["models"].clone()
        }
        "create-with" => {
            let mut body = serde_json::Map::new();
            body.insert("workspace".into(), json!(arg(args, "workspace")?));
            if let Some(p) = opt(args, "provider") {
                body.insert("provider".into(), json!(p));
            }
            if let Some(m) = opt(args, "model") {
                body.insert("model".into(), json!(m));
            }
            if let Some(t) = opt(args, "title") {
                body.insert("title".into(), json!(t));
            }
            if let Some(pm) = opt(args, "permissionMode") {
                body.insert("permissionMode".into(), json!(pm));
            }
            if let Some(o) = opt(args, "origin") {
                body.insert("origin".into(), json!(o));
            }
            if let Some(opts) = args.get("options").and_then(Value::as_object) {
                body.insert("options".into(), Value::Object(opts.clone()));
            }
            let r = core_json("thread.create", Value::Object(body))?;
            thread_json(&r["thread"])
        }
        "send" => {
            let r = core_json(
                "thread.send",
                json!({
                    "thread": arg(args, "thread")?,
                    "input": { "text": arg(args, "text")? },
                }),
            )?;
            r["turn"].clone()
        }
        "steer" => core_json(
            "thread.steer",
            json!({
                "thread": arg(args, "thread")?,
                "input": { "text": arg(args, "text")? },
            }),
        )?,
        "defer" => {
            let trigger = args.get("trigger").cloned().unwrap_or(Value::Null);
            let r = core_json(
                "thread.defer",
                json!({
                    "thread": arg(args, "thread")?,
                    "input": { "text": arg(args, "text")? },
                    "trigger": trigger,
                }),
            )?;
            r["entry"].clone()
        }
        "list-queue" => {
            let r = core_json("thread.get", json!({ "thread": arg(args, "thread")? }))?;
            r.get("queue").cloned().unwrap_or_else(|| json!([]))
        }
        "remove-queued" => {
            let _ = core_json(
                "thread.queue.remove",
                json!({
                    "thread": arg(args, "thread")?,
                    "entry": arg(args, "entry")?,
                }),
            )?;
            Value::Null
        }
        "read-events" => {
            let after = args.get("after").and_then(Value::as_u64).unwrap_or(0);
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50) as u32;
            let r = core_json(
                "thread.events",
                json!({
                    "thread": arg(args, "thread")?,
                    "after": after,
                    "limit": limit,
                }),
            )?;
            r["events"].clone()
        }
        "suggest-title" => {
            let r = core_json(
                "thread.suggestTitle",
                json!({
                    "thread": arg(args, "thread")?,
                    "title": arg(args, "title")?,
                }),
            )?;
            json!({ "applied": r["updated"].as_bool().unwrap_or(false) })
        }
        "cancel" => {
            let _ = core_json("thread.cancel", json!({ "thread": arg(args, "thread")? }))?;
            Value::Null
        }
        "respond" => {
            let decision = match arg(args, "decision")? {
                "allow" => "allow",
                _ => "deny",
            };
            let _ = core_json(
                "thread.respondApproval",
                json!({
                    "approval": arg(args, "approval")?,
                    "decision": decision,
                }),
            )?;
            Value::Null
        }
        "follow" => {
            let topic = arg(args, "topic")?;
            let after = args.get("after").and_then(Value::as_u64).unwrap_or(0);
            if args.get("drain").and_then(Value::as_bool).unwrap_or(false) {
                let mut g = RECEIVED.lock().unwrap_or_else(|p| p.into_inner());
                let out: Vec<Value> = g.drain(..).map(Value::String).collect();
                return Ok(Value::Array(out));
            }
            RECEIVED.lock().unwrap_or_else(|p| p.into_inner()).clear();
            let _ = core_json(
                "events.subscribe",
                json!({ "topic": topic, "after": after }),
            )?;
            let mut out: Vec<Value> = RECEIVED
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .cloned()
                .map(Value::String)
                .collect();
            if out.is_empty()
                && let Some(tid) = topic.strip_prefix("thread:")
                && let Ok(ev) = core_json(
                    "thread.events",
                    json!({ "thread": tid, "after": after, "limit": 50 }),
                )
            {
                out = ev["events"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e["kind"].as_str().map(|s| Value::String(s.to_owned())))
                    .collect();
            }
            Value::Array(out)
        }
        "timer-set" => {
            let key = arg(args, "key")?;
            let job = args.get("job").cloned().unwrap_or(Value::Null);
            kv::set(&format!("job:{key}"), job.to_string().as_bytes())?;
            json!(timers::set(
                key,
                &Schedule {
                    cron: arg(args, "cron")?.to_owned(),
                    time_zone: opt(args, "zone"),
                    description: format!("test job {key}"),
                    missed: Missed::Skip,
                }
            )?)
        }
        "timer-delete" => {
            timers::delete(arg(args, "key")?)?;
            Value::Null
        }
        "timers" => Value::from_iter(timers::list()?.into_iter().map(|i| json!(i.key))),
        "fired" => {
            let mut out = Vec::new();
            for k in kv::list("fired:")? {
                let due = kv::get(&k)?.unwrap_or_default();
                out.push(json!([
                    k.trim_start_matches("fired:"),
                    String::from_utf8_lossy(&due)
                ]));
            }
            Value::Array(out)
        }
        other => {
            return Err(Error::new(
                ErrorCode::NotFound,
                format!("no command {other}"),
            ));
        }
    })
}

/// A schedule fired: start its job's thread, then remember that it ran.
fn fire(key: &str, due: &str) -> Result<(), Error> {
    if let Some(job) = kv::get(&format!("job:{key}"))? {
        let job: Value = serde_json::from_slice(&job).unwrap_or(Value::Null);
        if let Ok(workspace) = arg(&job, "workspace") {
            let created = core_json(
                "thread.create",
                json!({
                    "workspace": workspace,
                    "provider": opt(&job, "provider"),
                    "model": opt(&job, "model"),
                    "title": format!("Scheduled: {key}"),
                }),
            )?;
            let tid = created["thread"]["id"].as_str().unwrap_or_default();
            let _ = core_json(
                "thread.send",
                json!({
                    "thread": tid,
                    "input": { "text": arg(&job, "text")? },
                }),
            )?;
        }
    }
    kv::set(&format!("fired:{key}"), due.as_bytes())
}

impl Plugin for Client {
    fn activate() -> Result<(), Error> {
        Ok(())
    }

    fn deactivate() {}

    fn handle(method: String, params: String, _ctx: CallContext) -> Result<String, Error> {
        if let Some(key) = method.strip_prefix("timer/") {
            let p: TimerParams = serde_json::from_str(&params)
                .map_err(|e| Error::new(ErrorCode::InvalidArgument, e.to_string()))?;
            fire(key, &p.due)?;
            return Ok("null".into());
        }
        if let Some(cmd) = method.strip_prefix("command/") {
            let args: Value = serde_json::from_str(&params).unwrap_or(Value::Null);
            let out = run(cmd, &args)?;
            return CommandResult::message(out.to_string()).to_json();
        }
        Err(Error::new(
            ErrorCode::NotFound,
            format!("no method {method}"),
        ))
    }

    fn on_event(event: BusEvent) -> Result<(), Error> {
        RECEIVED
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(event.kind);
        Ok(())
    }
}

kumikit_plugin::export_plugin!(Client);
