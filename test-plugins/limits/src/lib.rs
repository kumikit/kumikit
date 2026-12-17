//! Test plugin: the plan limits reader of a declarative provider (ADR 0052). Its
//! component implements `kumikit:plugin/plugin@0.6.0` and handles
//! `kumikit.usage@1/read-limits`; the provider's sessions run on its backend. Built only
//! with the public SDK.
//!
//! `read-limits` answers from the provider's backend table: `env.LIMITS = "broken"` fails
//! with `io`, `env.LIMITS = "none"` says there are no plan limits, `env.LIMITS = "trap"`
//! panics, `env.LIMITS = "hang"` blocks, `env.LIMITS = "invalid"` returns an invalid
//! reset timestamp, anything else returns one grouped window at 33 %.

use kumikit_plugin::contracts::usage::{LimitWindow, Limits};
use kumikit_plugin::{CallContext, Error, ErrorCode, Plugin, SpawnRequest, process};

struct Reader;

impl Plugin for Reader {
    fn activate() -> Result<(), Error> {
        Ok(())
    }

    fn deactivate() {}

    fn handle(method: String, _params: String, ctx: CallContext) -> Result<String, Error> {
        if method != "kumikit.usage@1/read-limits" {
            return Err(Error::new(
                ErrorCode::NotFound,
                format!("no method {method}"),
            ));
        }
        let provider = ctx.provider.ok_or_else(|| {
            Error::new(ErrorCode::InvalidArgument, "read-limits requires provider")
        })?;
        let config = provider.config.unwrap_or_default();
        if config.contains(r#""LIMITS":"broken""#) {
            return Err(Error::new(ErrorCode::Io, "the usage report failed"));
        }
        if config.contains(r#""LIMITS":"none""#) {
            return Ok("null".into());
        }
        if config.contains(r#""LIMITS":"trap""#) {
            panic!("limits reader trap");
        }
        if config.contains(r#""LIMITS":"hang""#) {
            let child = process::spawn(&SpawnRequest {
                program: "fake-acp-agent".into(),
                args: vec!["hang".into()],
                cwd: None,
                env: Vec::new(),
                secret_env: Vec::new(),
            })?;
            let _ = child.read_stdout(1)?;
            return Ok("null".into());
        }
        if config.contains(r#""LIMITS":"invalid""#) {
            let bad = Limits {
                plan: None,
                account: None,
                account_url: None,
                windows: vec![LimitWindow {
                    id: "bad".into(),
                    label: "Bad".into(),
                    group: None,
                    used_percent: 10.0,
                    resets_at: Some("not-a-timestamp".into()),
                    model: None,
                }],
            };
            return serde_json::to_string(&Some(bad))
                .map_err(|e| Error::new(ErrorCode::Internal, e.to_string()));
        }
        let ok = Limits {
            plan: None,
            account: None,
            account_url: Some("https://example.com/plans".into()),
            windows: vec![LimitWindow {
                id: format!("{}-weekly", provider.id),
                label: "Weekly".into(),
                group: Some("Gemini models".into()),
                used_percent: 33.0,
                resets_at: None,
                model: Some("gemini".into()),
            }],
        };
        serde_json::to_string(&Some(ok)).map_err(|e| Error::new(ErrorCode::Internal, e.to_string()))
    }
}

kumikit_plugin::export_plugin!(Reader);
