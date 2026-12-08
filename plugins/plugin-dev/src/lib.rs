//! `kumikit.plugin-dev`: one read-only agent tool, `plugin_guide(topic?)`, that answers
//! with Kumikit's plugin authoring guides (ADR 0049). The text comes from
//! `kumikit-authoring`, the same embedded guides, schemas, UI SDK reference, WIT and
//! templates `kumikit plugin docs` prints, so it matches the core that serves it.
//!
//! Built on the public `kumikit-tool` SDK (`kumikit:tool/plugin@0.1.0`); it asks for no
//! permissions and calls no host import.

use kumikit_tool::{Error, ErrorCode, Plugin, Tool, ToolCall, ToolResult};
use serde_json::Value;

struct PluginDev;

/// How to ask for more, appended to the index.
const HOW: &str = "Call plugin_guide again with { \"topic\": \"<name>\" } for one of the topics \
above. The `kumikit` CLI does the work: `kumikit plugin init <kind> <name>` starts a \
project, `kumikit plugin check <dir>` finds problems, `kumikit plugin add <dir> --replace` \
installs it, `kumikit plugin logs <id>` shows its logs, and `kumikit plugin registry-entry` \
prepares publishing.";

/// The answer for a call's JSON input: the text and whether it is an error.
pub fn answer(input: &str) -> (String, bool) {
    let input: Value = serde_json::from_str(input).unwrap_or(Value::Null);
    let topic = input
        .get("topic")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty());
    match topic {
        None => match kumikit_authoring::topic("overview") {
            Some(overview) => (format!("{}\n\n{HOW}", overview.trim_end()), false),
            None => (kumikit_authoring::index(), false),
        },
        Some(t) => match kumikit_authoring::topic(t) {
            Some(text) => (text, false),
            None => (
                format!(
                    "No topic `{t}`. Topics:\n\n{}\n{HOW}",
                    kumikit_authoring::index()
                ),
                true,
            ),
        },
    }
}

impl Plugin for PluginDev {
    fn activate() -> Result<(), Error> {
        Ok(())
    }

    fn deactivate() {}
}

impl Tool for PluginDev {
    fn call(call: ToolCall) -> Result<ToolResult, Error> {
        match call.name.as_str() {
            "plugin_guide" => {
                let (text, is_error) = answer(&call.input);
                Ok(ToolResult {
                    text,
                    structured: None,
                    is_error,
                })
            }
            other => Err(Error::new(ErrorCode::NotFound, format!("no tool {other}"))),
        }
    }
}

kumikit_tool::export_tool!(PluginDev);

#[cfg(test)]
mod tests {
    use super::answer;

    #[test]
    fn no_topic_is_the_overview_with_the_index_and_the_cli_loop() {
        for input in ["{}", "{\"topic\":\"  \"}", "not json"] {
            let (text, err) = answer(input);
            assert!(!err);
            assert!(text.starts_with("# Writing Kumikit plugins"), "{text}");
            for t in kumikit_authoring::TOPICS {
                assert!(text.contains(&format!("`{}`", t.name)), "{}", t.name);
            }
            for cmd in [
                "init",
                "check",
                "add <dir> --replace",
                "logs",
                "registry-entry",
            ] {
                assert!(text.contains(&format!("kumikit plugin {cmd}")), "{cmd}");
            }
        }
    }

    #[test]
    fn every_topic_is_served() {
        for t in kumikit_authoring::TOPICS {
            let (text, err) = answer(&format!("{{\"topic\":\"{}\"}}", t.name));
            assert!(!err, "{}", t.name);
            assert_eq!(Some(text), kumikit_authoring::topic(t.name));
        }
        let (text, err) = answer("{\"topic\":\"wit/kumikit-tool\"}");
        assert!(!err);
        assert!(text.contains("package kumikit:tool@"));
    }

    #[test]
    fn an_unknown_topic_is_an_error_with_the_index() {
        let (text, err) = answer("{\"topic\":\"nope\"}");
        assert!(err);
        assert!(text.starts_with("No topic `nope`"));
        assert!(text.contains("`manifest-core`"));
    }
}
