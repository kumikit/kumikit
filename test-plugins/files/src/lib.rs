//! Test plugin: exercises `files`, `search`, `bus`, and `events.ask` (confirm) on plugin
//! API 0.6 so host, core and end-to-end tests cover every operation and error path.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use kumikit_plugin::events::{self, Answer, AskRequest};
use kumikit_plugin::files::{self, Entry, EntryKind, ListOptions, WatchKind, Watcher};
use kumikit_plugin::search::{self, TextOptions};
use kumikit_plugin::{CallContext, CommandResult, Error, ErrorCode, Plugin, bus, poll};
use serde_json::{Value, json};

struct FilesTest;

static WATCHERS: Mutex<Option<HashMap<String, Watcher>>> = Mutex::new(None);
static NEXT_WATCH: AtomicU64 = AtomicU64::new(1);

fn with_watchers<T>(f: impl FnOnce(&mut HashMap<String, Watcher>) -> T) -> T {
    let mut g = WATCHERS.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

fn str_arg<'a>(v: &'a Value, key: &str) -> Result<&'a str, Error> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new(ErrorCode::InvalidArgument, format!("missing {key}")))
}

fn entry_kind(k: EntryKind) -> &'static str {
    match k {
        EntryKind::File => "file",
        EntryKind::Dir => "dir",
        EntryKind::Symlink => "symlink",
        EntryKind::Other => "other",
    }
}

fn watch_kind(k: WatchKind) -> &'static str {
    match k {
        WatchKind::Created => "created",
        WatchKind::Modified => "modified",
        WatchKind::Removed => "removed",
        WatchKind::Renamed => "renamed",
        WatchKind::Other => "other",
    }
}

fn entry_json(e: Entry) -> Value {
    json!({
        "path": e.path,
        "name": e.name,
        "kind": entry_kind(e.kind),
        "size": e.size,
        "modified": e.modified,
        "ignored": e.ignored,
    })
}

fn confirm(summary: &str, detail: Option<&str>) -> Result<bool, Error> {
    match events::ask(&AskRequest {
        kind: "confirm".into(),
        summary: summary.to_owned(),
        detail: detail.map(str::to_owned),
        form: None,
    })? {
        Answer::Allow(_) | Answer::AllowAlways => Ok(true),
        Answer::Deny => Ok(false),
    }
}

fn full_topic(name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("plugin:test.files/{name}")
    }
}

fn dispatch(method: &str, params: &Value, ctx: &CallContext) -> Result<Value, Error> {
    Ok(match method {
        "list" | "list-no-ws" => {
            let path = params.get("path").and_then(Value::as_str).unwrap_or("");
            let respect_gitignore = params
                .get("respectGitignore")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let include_hidden = params
                .get("includeHidden")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let entries = files::list(
                path,
                ListOptions {
                    respect_gitignore,
                    include_hidden,
                },
            )?;
            if params
                .get("publishCount")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                && let Some(ws) = &ctx.workspace
            {
                let payload = json!({
                    "text": format!("{} files", entries.len()),
                    "tooltip": format!("{} entries in {}", entries.len(), if path.is_empty() { "." } else { path }),
                });
                let _ = bus::publish(&bus::Message {
                    topic: "plugin:test.files/count".into(),
                    scope: Some(ws.id.clone()),
                    kind: "count".into(),
                    key: None,
                    data: payload.to_string(),
                });
            }
            json!({ "entries": entries.into_iter().map(entry_json).collect::<Vec<_>>() })
        }
        "stat" => entry_json(files::stat(str_arg(params, "path")?)?),
        "read" => {
            let path = str_arg(params, "path")?;
            let offset = params.get("offset").and_then(Value::as_u64).unwrap_or(0);
            let max = params.get("max").and_then(Value::as_u64).unwrap_or(65_536) as u32;
            let r = files::read(path, offset, max)?;
            json!({
                "text": String::from_utf8_lossy(&r.bytes),
                "len": r.bytes.len(),
                "totalSize": r.total_size,
                "eof": r.eof,
            })
        }
        "write" => {
            let path = str_arg(params, "path")?;
            let content = str_arg(params, "content")?;
            files::write(path, content.as_bytes())?;
            json!({ "ok": true })
        }
        "rename" => {
            files::rename(str_arg(params, "source")?, str_arg(params, "dest")?)?;
            json!({ "ok": true })
        }
        "remove" => {
            let path = str_arg(params, "path")?;
            let recursive = params
                .get("recursive")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let ask = params
                .get("confirm")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if ask {
                let confirmed = confirm(
                    &format!("Delete {path}?"),
                    Some("This permanently removes the path from the workspace."),
                )?;
                if !confirmed {
                    return Ok(json!({ "removed": false }));
                }
            }
            files::remove(path, recursive)?;
            json!({ "removed": true })
        }
        "create-dir" => {
            let path = str_arg(params, "path")?;
            let parents = params
                .get("parents")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            files::create_dir(path, parents)?;
            json!({ "ok": true })
        }
        "watch" => {
            let path = params.get("path").and_then(Value::as_str).unwrap_or("");
            let recursive = params
                .get("recursive")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let watcher = files::watch(path, recursive)?;
            if let Some(topic) = params.get("forward").and_then(Value::as_str) {
                watcher.forward(&full_topic(topic))?;
            }
            let id = format!("w{}", NEXT_WATCH.fetch_add(1, Ordering::Relaxed));
            with_watchers(|m| {
                m.insert(id.clone(), watcher);
            });
            json!({ "id": id })
        }
        "unwatch" => {
            let id = str_arg(params, "id")?;
            let existed = with_watchers(|m| m.remove(id).is_some());
            json!({ "removed": existed })
        }
        "watch-next" => {
            let id = str_arg(params, "id")?;
            let max = params.get("max").and_then(Value::as_u64).unwrap_or(64) as u32;
            let events = with_watchers(|m| {
                let w = m
                    .get(id)
                    .ok_or_else(|| Error::new(ErrorCode::NotFound, format!("no watch {id}")))?;
                let ready = w.subscribe();
                poll::poll(&[&ready]);
                w.next(max)
            })?;
            let out: Vec<Value> = events
                .into_iter()
                .map(|e| json!({ "path": e.path, "kind": watch_kind(e.kind) }))
                .collect();
            json!({ "events": out })
        }
        "publish" => {
            let name = str_arg(params, "name")?;
            let ws = params
                .get("workspace")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let kind = str_arg(params, "kind")?;
            let key = params.get("key").and_then(Value::as_str).map(str::to_owned);
            let data = params.get("data").cloned().unwrap_or(Value::Null);
            bus::publish(&bus::Message {
                topic: full_topic(name),
                scope: ws,
                kind: kind.to_owned(),
                key,
                data: data.to_string(),
            })?;
            json!({ "ok": true })
        }
        "confirm" => {
            let summary = str_arg(params, "summary")?;
            let detail = params.get("detail").and_then(Value::as_str);
            let form = params.get("form").map(ToString::to_string);
            match events::ask(&AskRequest {
                kind: "confirm".into(),
                summary: summary.to_owned(),
                detail: detail.map(str::to_owned),
                form,
            })? {
                Answer::Allow(Some(values)) => {
                    let parsed: Value = serde_json::from_str(&values).unwrap_or(Value::Null);
                    json!({ "confirmed": true, "values": parsed })
                }
                Answer::Allow(None) | Answer::AllowAlways => json!({ "confirmed": true }),
                Answer::Deny => json!({ "confirmed": false }),
            }
        }
        "root" => {
            let ws = ctx.workspace.as_ref().ok_or_else(|| {
                Error::new(ErrorCode::InvalidArgument, "no acting workspace in context")
            })?;
            json!({ "id": ws.id, "root": ws.root })
        }
        "search-text" => {
            let path = params.get("path").and_then(Value::as_str).unwrap_or("");
            let query = str_arg(params, "query")?.to_owned();
            let list_strings = |key: &str| -> Vec<String> {
                params
                    .get(key)
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let options = TextOptions {
                query,
                regex: params
                    .get("regex")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                case_sensitive: params
                    .get("caseSensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                whole_word: params
                    .get("wholeWord")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                include: list_strings("include"),
                exclude: list_strings("exclude"),
                respect_gitignore: params
                    .get("respectGitignore")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                include_hidden: params
                    .get("includeHidden")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                max_matches: params
                    .get("maxMatches")
                    .and_then(Value::as_u64)
                    .unwrap_or(100) as u32,
            };
            let res = search::text(path, &options)?;
            let matches: Vec<Value> = res
                .matches
                .into_iter()
                .map(|m| {
                    json!({
                        "path": m.path,
                        "line": m.line,
                        "column": m.column,
                        "text": m.text,
                    })
                })
                .collect();
            json!({
                "matches": matches,
                "filesSearched": res.files_searched,
                "truncated": res.truncated,
                "timedOut": res.timed_out,
            })
        }
        "search-names" => {
            let query = params.get("query").and_then(Value::as_str).unwrap_or("");
            let max = params.get("max").and_then(Value::as_u64).unwrap_or(50) as u32;
            let paths = search::names(query, max)?;
            json!({ "paths": paths })
        }
        other => {
            return Err(Error::new(
                ErrorCode::NotFound,
                format!("no method {other}"),
            ));
        }
    })
}

impl Plugin for FilesTest {
    fn activate() -> Result<(), Error> {
        Ok(())
    }

    fn deactivate() {
        with_watchers(HashMap::clear);
    }

    fn handle(method: String, params: String, ctx: CallContext) -> Result<String, Error> {
        if let Some(cmd) = method.strip_prefix("command/") {
            return match cmd {
                "root-cmd" => {
                    let ws = ctx.workspace.ok_or_else(|| {
                        Error::new(ErrorCode::InvalidArgument, "no acting workspace in context")
                    })?;
                    CommandResult::message(ws.root).to_json()
                }
                other => Err(Error::new(
                    ErrorCode::NotFound,
                    format!("no command {other}"),
                )),
            };
        }
        let params: Value = serde_json::from_str(&params).unwrap_or(Value::Null);
        Ok(dispatch(&method, &params, &ctx)?.to_string())
    }
}

kumikit_plugin::export_plugin!(FilesTest);
