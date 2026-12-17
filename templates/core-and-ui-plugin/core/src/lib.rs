//! Core plugin template: lists and watches workspace files (plugin API 0.6),
//! publishes live changes on the bus and confirms before deleting a file.

use std::collections::HashMap;
use std::sync::Mutex;

use kumikit_plugin::events::{self, Answer, AskRequest};
use kumikit_plugin::files::{self, EntryKind, ListOptions, Watcher};
use kumikit_plugin::{CallContext, Error, ErrorCode, Plugin, bus};
use serde_json::{Value, json};

struct MyFiles;

static WATCHERS: Mutex<Option<HashMap<String, Watcher>>> = Mutex::new(None);

fn with_watchers<T>(f: impl FnOnce(&mut HashMap<String, Watcher>) -> T) -> T {
    let mut g = WATCHERS.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

fn kind_name(k: EntryKind) -> &'static str {
    match k {
        EntryKind::File => "file",
        EntryKind::Dir => "dir",
        EntryKind::Symlink => "symlink",
        EntryKind::Other => "other",
    }
}

impl Plugin for MyFiles {
    fn activate() -> Result<(), Error> {
        Ok(())
    }

    fn deactivate() {
        with_watchers(HashMap::clear);
    }

    fn handle(method: String, params: String, ctx: CallContext) -> Result<String, Error> {
        let params: Value = serde_json::from_str(&params).unwrap_or(Value::Null);
        let out = match method.as_str() {
            "list" => {
                let path = params.get("path").and_then(Value::as_str).unwrap_or("");
                let entries = files::list(
                    path,
                    ListOptions {
                        respect_gitignore: true,
                        include_hidden: false,
                    },
                )?;
                if let Some(ws) = &ctx.workspace {
                    let badge = json!({
                        "text": format!("{} files", entries.len()),
                        "tooltip": format!("{} files in workspace", entries.len()),
                    });
                    let _ = bus::publish(&bus::Message {
                        topic: "plugin:yourname.files/count".into(),
                        scope: Some(ws.id.clone()),
                        kind: "count".into(),
                        key: None,
                        data: badge.to_string(),
                    });
                }
                let list: Vec<Value> = entries
                    .into_iter()
                    .map(|e| {
                        json!({
                            "path": e.path,
                            "name": e.name,
                            "kind": kind_name(e.kind),
                            "size": e.size,
                        })
                    })
                    .collect();
                json!({ "entries": list })
            }
            "watch" => {
                let ws = ctx
                    .workspace
                    .as_ref()
                    .ok_or_else(|| Error::new(ErrorCode::InvalidArgument, "workspace required"))?;
                let watcher = files::watch("", true)?;
                watcher.forward("plugin:yourname.files/changes")?;
                with_watchers(|m| {
                    m.insert(ws.id.clone(), watcher);
                });
                json!({ "watching": true })
            }
            "remove" => {
                let path = params
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::new(ErrorCode::InvalidArgument, "missing path"))?;
                let confirmed = matches!(
                    events::ask(&AskRequest {
                        kind: "confirm".into(),
                        summary: format!("Delete {path}?"),
                        detail: None,
                        form: None,
                    })?,
                    Answer::Allow(_) | Answer::AllowAlways
                );
                if !confirmed {
                    return Ok(json!({ "removed": false }).to_string());
                }
                files::remove(path, false)?;
                json!({ "removed": true })
            }
            other => {
                return Err(Error::new(
                    ErrorCode::NotFound,
                    format!("no method {other}"),
                ));
            }
        };
        Ok(out.to_string())
    }
}

kumikit_plugin::export_plugin!(MyFiles);
