//! Test plugin exercising `kumikit:host@0.4.0` (`pty.open`; ADR 0041).

use kumikit_plugin::{CallContext, Error, ErrorCode, Plugin, export_plugin, pty};
use serde_json::{Value, json};

struct PtyTest;

fn invalid(msg: impl Into<String>) -> Error {
    Error {
        code: ErrorCode::InvalidArgument,
        message: msg.into(),
    }
}

fn parse(params: &str) -> Result<Value, Error> {
    if params.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(params).map_err(|e| invalid(format!("invalid JSON: {e}")))
}

impl Plugin for PtyTest {
    fn activate() -> Result<(), Error> {
        Ok(())
    }

    fn deactivate() {}

    fn handle(method: String, params: String, _ctx: CallContext) -> Result<String, Error> {
        let p = parse(&params)?;
        match method.as_str() {
            "open" | "open-no-ws" => {
                let program = p
                    .get("program")
                    .and_then(Value::as_str)
                    .unwrap_or("$SHELL")
                    .to_owned();
                let args = p
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let cwd = p.get("cwd").and_then(Value::as_str).map(str::to_owned);
                let cols = p
                    .get("cols")
                    .and_then(Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok())
                    .unwrap_or(80);
                let rows = p
                    .get("rows")
                    .and_then(Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok())
                    .unwrap_or(24);
                let title = p.get("title").and_then(Value::as_str).map(str::to_owned);
                let env = p
                    .get("env")
                    .and_then(Value::as_object)
                    .map(|o| {
                        o.iter()
                            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                            .collect()
                    })
                    .unwrap_or_default();
                let info = pty::open(&pty::OpenRequest {
                    program,
                    args,
                    cwd,
                    cols,
                    rows,
                    title,
                    env,
                })?;
                Ok(json!({
                    "id": info.id,
                    "workspace": info.workspace,
                    "program": info.program,
                    "title": info.title,
                    "cols": info.cols,
                    "rows": info.rows,
                })
                .to_string())
            }
            other => Err(invalid(format!("unknown method {other}"))),
        }
    }
}

export_plugin!(PtyTest);
