//! `kumikit.threads`: first-party agent tools for scheduling wake-ups, inspecting and
//! messaging threads, managing queues, suggesting thread titles (ADR 0030), and starting
//! threads with a chosen model and settings (ADR 0034).
//!
//! Built solely on the public `kumikit-plugin` SDK (plugin API 0.6, ADR 0052).

pub mod format;

use std::time::{SystemTime, UNIX_EPOCH};

use kumikit_plugin::{CallContext, Error, ErrorCode, Plugin, ToolResult, core};
use serde_json::{Value, json};

struct Threads;

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn req_str<'a>(input: &'a Value, key: &str) -> Result<&'a str, String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{key} is required"))
}

fn opt_str<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn core_json(method: &str, params: Value) -> Result<Value, Error> {
    let raw = core::request(method, &params.to_string())?;
    serde_json::from_str(&raw).map_err(|e| {
        Error::new(
            ErrorCode::Internal,
            format!("invalid {method} response: {e}"),
        )
    })
}

fn calling_workspace(calling_thread: &str, ctx: &CallContext) -> Result<String, Error> {
    if let Some(ws) = &ctx.workspace {
        return Ok(ws.id.clone());
    }
    let snap = core_json("thread.get", json!({ "thread": calling_thread }))?;
    snap.pointer("/thread/workspace")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Error::new(ErrorCode::Internal, "thread snapshot missing workspace"))
}

fn handle_wake_me(calling_thread: &str, input: &Value) -> Result<ToolResult, Error> {
    let text = match req_str(input, "text") {
        Ok(t) => t,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    let trigger = match format::resolve_wake_trigger(input, now_unix_secs()) {
        Ok(t) => t,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    match core_json(
        "thread.defer",
        json!({
            "thread": calling_thread,
            "input": { "text": text },
            "trigger": trigger,
        }),
    ) {
        Ok(res) => {
            let entry = res.get("entry").cloned().unwrap_or(Value::Null);
            let id = entry.get("id").and_then(Value::as_str).unwrap_or("?");
            let kind = trigger
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("trigger");
            Ok(ToolResult {
                text: format!("Scheduled wake-up {id} ({kind}) on thread {calling_thread}."),
                structured: Some(entry.to_string()),
                is_error: false,
            })
        }
        Err(e) => Ok(ToolResult::failed(e.message)),
    }
}

fn handle_list_threads(
    calling_thread: &str,
    ctx: &CallContext,
    input: &Value,
) -> Result<ToolResult, Error> {
    let ws = match opt_str(input, "workspace") {
        Some(w) => w.to_owned(),
        None => match calling_workspace(calling_thread, ctx) {
            Ok(w) => w,
            Err(e) => return Ok(ToolResult::failed(e.message)),
        },
    };
    match core_json(
        "thread.list",
        json!({ "workspace": ws, "includeSide": true }),
    ) {
        Ok(res) => {
            let list = res
                .get("threads")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut text = String::new();
            let mut items = Vec::with_capacity(list.len());
            for t in &list {
                let id = t.get("id").and_then(Value::as_str).unwrap_or_default();
                let status = t.get("status").and_then(Value::as_str).unwrap_or_default();
                let title = t.get("title").and_then(Value::as_str);
                let parent = t.get("parent").and_then(Value::as_str);
                let side = t.get("side").and_then(Value::as_bool).unwrap_or(false);
                let marker = if id == calling_thread {
                    " (this thread)".to_owned()
                } else if side {
                    match parent {
                        Some(p) if p == calling_thread => " (side of this thread)".to_owned(),
                        Some(p) => format!(" (side of {p})"),
                        None => " (side)".to_owned(),
                    }
                } else {
                    String::new()
                };
                text.push_str(&format!(
                    "- {} [{}] {}{}\n",
                    id,
                    status,
                    title.unwrap_or("(untitled)"),
                    marker
                ));
                let mut item = json!({
                    "id": id,
                    "workspace": t.get("workspace"),
                    "title": t.get("title"),
                    "provider": t.get("provider"),
                    "model": t.get("model"),
                    "status": status,
                });
                if let Some(p) = parent {
                    item["parent"] = json!(p);
                }
                if side {
                    item["side"] = json!(true);
                }
                items.push(item);
            }
            if text.is_empty() {
                text.push_str("No threads in workspace.");
            }
            Ok(ToolResult {
                text,
                structured: Some(json!({ "workspace": ws, "threads": items }).to_string()),
                is_error: false,
            })
        }
        Err(e) => Ok(ToolResult::failed(e.message)),
    }
}

fn handle_read_thread(input: &Value) -> Result<ToolResult, Error> {
    const RAW_BATCH: usize = 200;
    const MAX_BATCHES: usize = 25;

    let thread = match req_str(input, "thread") {
        Ok(t) => t,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    let after = input.get("after").and_then(Value::as_u64).unwrap_or(0);
    let limit = input
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .clamp(1, 200) as usize;

    let mut acc = format::EventAccumulator::new(limit);
    let mut cursor = after;
    let mut reached_end = false;
    let mut batches = 0usize;

    while batches < MAX_BATCHES {
        batches += 1;
        let res = match core_json(
            "thread.events",
            json!({ "thread": thread, "after": cursor, "limit": RAW_BATCH }),
        ) {
            Ok(r) => r,
            Err(e) => return Ok(ToolResult::failed(e.message)),
        };
        let events = res
            .get("events")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if events.is_empty() {
            reached_end = true;
            break;
        }
        let batch_last = events
            .last()
            .and_then(|e| e.get("seq"))
            .and_then(Value::as_u64);
        let stopped = acc.push_batch(&events);
        if stopped {
            if !acc.has_unprocessed() && events.len() < RAW_BATCH {
                reached_end = true;
            }
            break;
        }
        if events.len() < RAW_BATCH {
            reached_end = true;
            break;
        }
        match batch_last {
            Some(seq) if seq > cursor => cursor = seq,
            _ => {
                reached_end = true;
                break;
            }
        }
    }

    let readable_count = acc.readable_count();
    let raw_count = acc.raw_count();
    let has_more = !reached_end || acc.has_unprocessed();
    let (text, last_seq, truncated) = acc.finish();
    let next_after = last_seq.unwrap_or(after);
    Ok(ToolResult {
        structured: Some(
            json!({
                "thread": thread,
                "transcript": text,
                "count": readable_count,
                "rawCount": raw_count,
                "nextAfter": next_after,
                "hasMore": has_more,
                "truncated": truncated,
            })
            .to_string(),
        ),
        text,
        is_error: false,
    })
}

fn handle_list_queue(calling_thread: &str, input: &Value) -> Result<ToolResult, Error> {
    let thread = opt_str(input, "thread").unwrap_or(calling_thread);
    match core_json("thread.get", json!({ "thread": thread })) {
        Ok(snap) => {
            let entries = snap
                .get("queue")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            Ok(ToolResult {
                text: format::format_queue(&entries),
                structured: Some(json!({ "thread": thread, "entries": entries }).to_string()),
                is_error: false,
            })
        }
        Err(e) => Ok(ToolResult::failed(e.message)),
    }
}

fn handle_suggest_title(calling_thread: &str, input: &Value) -> Result<ToolResult, Error> {
    let thread = opt_str(input, "thread").unwrap_or(calling_thread);
    let title = match req_str(input, "title") {
        Ok(t) => t,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    match core_json(
        "thread.suggestTitle",
        json!({ "thread": thread, "title": title }),
    ) {
        Ok(res) => {
            let applied = res.get("updated").and_then(Value::as_bool).unwrap_or(false);
            let text = if applied {
                format!("Updated title of {thread} to \"{title}\".")
            } else {
                format!("Kept existing user-set title on {thread}.")
            };
            Ok(ToolResult {
                text,
                structured: Some(json!({ "thread": thread, "applied": applied }).to_string()),
                is_error: false,
            })
        }
        Err(e) => Ok(ToolResult::failed(e.message)),
    }
}

fn handle_message_thread(calling_thread: &str, input: &Value) -> Result<ToolResult, Error> {
    let thread = match req_str(input, "thread") {
        Ok(t) => t,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    let text = match req_str(input, "text") {
        Ok(t) => t,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    if thread == calling_thread {
        return Ok(ToolResult::failed(
            "message_thread targets another thread; use wake_me for the calling thread",
        ));
    }
    match core_json(
        "thread.send",
        json!({ "thread": thread, "input": { "text": text } }),
    ) {
        Ok(res) => {
            let turn_id = res.get("turn").and_then(Value::as_str).unwrap_or_default();
            Ok(ToolResult {
                text: format!("Sent message to {thread} (turn {turn_id})."),
                structured: Some(json!({ "thread": thread, "turn": turn_id }).to_string()),
                is_error: false,
            })
        }
        Err(e) => Ok(ToolResult::failed(e.message)),
    }
}

fn handle_queue_message(input: &Value) -> Result<ToolResult, Error> {
    let thread = match req_str(input, "thread") {
        Ok(t) => t,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    let text = match req_str(input, "text") {
        Ok(t) => t,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    if let Some(trigger) = input.get("trigger") {
        if !trigger.is_object() {
            return Ok(ToolResult::failed("trigger must be an object"));
        }
        return match core_json(
            "thread.defer",
            json!({
                "thread": thread,
                "input": { "text": text },
                "trigger": trigger,
            }),
        ) {
            Ok(res) => {
                let entry = res.get("entry").cloned().unwrap_or(Value::Null);
                Ok(ToolResult {
                    text: format!("Deferred message on {thread}."),
                    structured: Some(entry.to_string()),
                    is_error: false,
                })
            }
            Err(e) => Ok(ToolResult::failed(e.message)),
        };
    }
    match core_json(
        "thread.send",
        json!({ "thread": thread, "input": { "text": text } }),
    ) {
        Ok(res) => {
            let id = res.get("turn").and_then(Value::as_str).unwrap_or_default();
            Ok(ToolResult {
                text: format!("Queued message on {thread} ({id})."),
                structured: Some(json!({ "thread": thread, "id": id }).to_string()),
                is_error: false,
            })
        }
        Err(e) => Ok(ToolResult::failed(e.message)),
    }
}

fn handle_steer_thread(input: &Value) -> Result<ToolResult, Error> {
    let thread = match req_str(input, "thread") {
        Ok(t) => t,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    let text = match req_str(input, "text") {
        Ok(t) => t,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    match core_json(
        "thread.steer",
        json!({ "thread": thread, "input": { "text": text } }),
    ) {
        Ok(res) => {
            let status = res
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("queued");
            Ok(ToolResult {
                text: format!("Steer on {thread}: {status}."),
                structured: Some(
                    json!({
                        "thread": thread,
                        "status": status,
                        "turn": res.get("turn"),
                        "entry": res.get("entry"),
                    })
                    .to_string(),
                ),
                is_error: false,
            })
        }
        Err(e) => Ok(ToolResult::failed(e.message)),
    }
}

fn handle_cancel_deferred(calling_thread: &str, input: &Value) -> Result<ToolResult, Error> {
    let thread = opt_str(input, "thread").unwrap_or(calling_thread);
    let entry = match req_str(input, "entry") {
        Ok(e) => e,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    match core_json(
        "thread.queue.remove",
        json!({ "thread": thread, "entry": entry }),
    ) {
        Ok(_) => Ok(ToolResult {
            text: format!("Removed entry {entry} from {thread}."),
            structured: Some(json!({ "thread": thread, "entry": entry }).to_string()),
            is_error: false,
        }),
        Err(e) => Ok(ToolResult::failed(e.message)),
    }
}

fn handle_list_models(input: &Value) -> Result<ToolResult, Error> {
    let res = match core_json("provider.list", json!({})) {
        Ok(p) => p,
        Err(e) => return Ok(ToolResult::failed(e.message)),
    };
    let providers = res
        .get("providers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let wanted = opt_str(input, "provider");
    if let Some(w) = wanted
        && !providers
            .iter()
            .any(|p| p.get("id").and_then(Value::as_str) == Some(w))
    {
        return Ok(ToolResult::failed(format!("no provider {w}")));
    }
    let mut text = String::new();
    let mut items = Vec::new();
    for p in providers
        .iter()
        .filter(|p| wanted.is_none_or(|w| p.get("id").and_then(Value::as_str) == Some(w)))
    {
        let pid = p.get("id").and_then(Value::as_str).unwrap_or_default();
        let pname = p.get("name").and_then(Value::as_str).unwrap_or(pid);
        match core_json("provider.models", json!({ "provider": pid })) {
            Ok(mres) => {
                let models = mres
                    .get("models")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                text.push_str(&format::format_models(pid, pname, &models));
                items.push(json!({ "id": pid, "name": pname, "models": models }));
            }
            Err(e) => {
                text.push_str(&format!("{pname} (provider {pid}): {}\n", e.message));
                items.push(json!({ "id": pid, "name": pname, "error": e.message }));
            }
        }
    }
    if text.is_empty() {
        text.push_str("No providers.");
    }
    Ok(ToolResult {
        text,
        structured: Some(json!({ "providers": items }).to_string()),
        is_error: false,
    })
}

fn handle_start_thread(
    calling_thread: &str,
    ctx: &CallContext,
    input: &Value,
) -> Result<ToolResult, Error> {
    let options = match format::parse_model_options(input) {
        Ok(o) => o,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    let permission_mode = match format::parse_permission_mode(input) {
        Ok(m) => m,
        Err(msg) => return Ok(ToolResult::failed(msg)),
    };
    let workspace = match calling_workspace(calling_thread, ctx) {
        Ok(w) => w,
        Err(e) => return Ok(ToolResult::failed(e.message)),
    };
    let options_map: serde_json::Map<String, Value> = options
        .into_iter()
        .map(|(k, v)| (k, Value::String(v)))
        .collect();
    let mut create_params = serde_json::Map::new();
    create_params.insert("workspace".into(), json!(workspace));
    if let Some(p) = opt_str(input, "provider") {
        create_params.insert("provider".into(), json!(p));
    }
    if let Some(m) = opt_str(input, "model") {
        create_params.insert("model".into(), json!(m));
    }
    if let Some(t) = opt_str(input, "title") {
        create_params.insert("title".into(), json!(t));
    }
    if let Some(pm) = permission_mode {
        create_params.insert("permissionMode".into(), json!(pm));
    }
    if !options_map.is_empty() {
        create_params.insert("options".into(), Value::Object(options_map));
    }
    create_params.insert("origin".into(), json!(calling_thread));
    let created = core_json("thread.create", Value::Object(create_params));
    let res = match created {
        Ok(r) => r,
        Err(e) => return Ok(ToolResult::failed(e.message)),
    };
    let t = res.get("thread").unwrap_or(&Value::Null);
    let tid = t.get("id").and_then(Value::as_str).unwrap_or_default();
    let provider = t
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let model = t.get("model").and_then(Value::as_str).unwrap_or_default();
    let mut text = format!("Started thread {tid} ({provider} / {model}).");
    let mut turn_id = None;
    if let Some(first) = opt_str(input, "text") {
        match core_json(
            "thread.send",
            json!({ "thread": tid, "input": { "text": first } }),
        ) {
            Ok(s) => {
                let id = s
                    .get("turn")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                text.push_str(&format!(" Sent the first message (turn {id})."));
                turn_id = Some(id);
            }
            Err(e) => {
                text.push_str(&format!(" The first message failed: {}", e.message));
                return Ok(ToolResult {
                    text,
                    structured: Some(json!({ "thread": tid }).to_string()),
                    is_error: true,
                });
            }
        }
    }
    text.push_str(" Use wake_me with afterThread to be woken when it finishes, and read_thread to read its answer.");
    Ok(ToolResult {
        text,
        structured: Some(
            json!({
                "thread": tid,
                "provider": provider,
                "model": model,
                "turn": turn_id,
            })
            .to_string(),
        ),
        is_error: false,
    })
}

impl Plugin for Threads {
    fn activate() -> Result<(), Error> {
        Ok(())
    }

    fn deactivate() {}

    fn handle(method: String, params: String, ctx: CallContext) -> Result<String, Error> {
        let Some(tool_name) = method.strip_prefix("tool/") else {
            return Err(Error::new(
                ErrorCode::NotFound,
                format!("unknown method: {method}"),
            ));
        };
        let calling_thread = ctx.thread.clone().unwrap_or_default();
        let input: Value = serde_json::from_str(&params).unwrap_or_else(|_| json!({}));
        let result = match tool_name {
            "wake_me" => handle_wake_me(&calling_thread, &input),
            "list_threads" => handle_list_threads(&calling_thread, &ctx, &input),
            "read_thread" => handle_read_thread(&input),
            "list_queue" => handle_list_queue(&calling_thread, &input),
            "suggest_title" => handle_suggest_title(&calling_thread, &input),
            "message_thread" => handle_message_thread(&calling_thread, &input),
            "queue_message" => handle_queue_message(&input),
            "steer_thread" => handle_steer_thread(&input),
            "cancel_deferred" => handle_cancel_deferred(&calling_thread, &input),
            "list_models" => handle_list_models(&input),
            "start_thread" => handle_start_thread(&calling_thread, &ctx, &input),
            other => Err(Error::new(
                ErrorCode::NotFound,
                format!("unknown tool: {other}"),
            )),
        }?;
        result.to_json()
    }
}

kumikit_plugin::export_plugin!(Threads);
