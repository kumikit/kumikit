use super::*;

const PROVIDER: &str = r#"
id = "kumikit.provider-claude"
name = "Claude Code"
version = "0.3.0"
description = "Run Claude Code as a Kumikit provider."
license = "MIT"
repository = "https://github.com/kumikit/provider-claude"
kind = ["provider"]
api = "^0.6"

[runtime]
wasm = "plugin.wasm"

[activation]
on = ["startup", "provider:claude"]

[permissions]
spawn = ["claude"]
files = "workspace"
secrets = ["anthropic-api-key"]

[limits]
memory-mb = 128

[contributes]
providers = [{ id = "claude", name = "Claude Code" }]
commands = [{ id = "claude.login", title = "Sign in" }]
"#;

const DECLARATIVE: &str = r#"
id = "community.provider-gemini"
name = "Gemini CLI"
version = "0.1.0"
kind = ["provider"]
api = "^0.6"
[permissions]
spawn = ["gemini"]
[contributes]
providers = [{ id = "gemini", name = "Gemini CLI", acp = { command = "gemini", args = ["--experimental-acp"] } }]
"#;

fn problems(text: &str) -> Vec<String> {
    match Manifest::parse(text) {
        Err(e) => e.problems,
        Ok(m) => m.check(None).err().map(|e| e.problems).unwrap_or_default(),
    }
}

/// Replaces `from` with `to` in `base` and returns the problems found.
fn with(base: &str, from: &str, to: &str) -> Vec<String> {
    assert!(base.contains(from), "{from}");
    problems(&base.replacen(from, to, 1))
}

fn has(problems: &[String], needle: &str) -> bool {
    problems.iter().any(|p| p.contains(needle))
}

#[test]
fn spec_examples_are_valid() {
    assert_eq!(problems(PROVIDER), Vec::<String>::new());
    assert_eq!(problems(DECLARATIVE), Vec::<String>::new());
    let m = Manifest::parse(DECLARATIVE).unwrap();
    let (key, table) = m.contributes.providers[0].backend().unwrap();
    assert_eq!(key, "acp");
    assert_eq!(table["command"], "gemini");
    let m = Manifest::parse(PROVIDER).unwrap();
    assert_eq!(m.memory_limit(), 128 << 20);
    assert_eq!(m.call_timeout(), crate::limits::DEFAULT_CALL_TIMEOUT);
    let g = m.permissions.to_grants();
    assert!(g.may_spawn("claude") && g.may_read_secret("anthropic-api-key"));
    assert_eq!(g.files, FilesGrant::Workspace);
}

#[test]
fn unknown_fields_are_refused() {
    assert!(!with(PROVIDER, "license = \"MIT\"", "licence = \"MIT\"").is_empty());
    assert!(
        !with(
            PROVIDER,
            "spawn = [\"claude\"]",
            "spawn = [\"claude\"]\nspwan = []"
        )
        .is_empty()
    );
}

#[test]
fn every_rule_has_a_message() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "id = \"kumikit.provider-claude\"",
            "id = \"Kumikit.Claude\"",
            "id `Kumikit.Claude`",
        ),
        (
            "id = \"kumikit.provider-claude\"",
            "id = \"noperiod\"",
            "<publisher>.<name>",
        ),
        ("version = \"0.3.0\"", "version = \"three\"", "not a semver"),
        ("api = \"^0.6\"", "api = \"^1.0\"", "does not include"),
        ("api = \"^0.6\"", "api = \"latest\"", "not a version range"),
        ("kind = [\"provider\"]", "kind = []", "kind is empty"),
        (
            "kind = [\"provider\"]",
            "kind = [\"theme\"]",
            "installed on a client",
        ),
        (
            "wasm = \"plugin.wasm\"",
            "wasm = \"../plugin.wasm\"",
            "inside the package",
        ),
        (
            "api = \"^0.6\"",
            "api = \"^0.2\"",
            "rebuild it with the 0.6.0 SDK",
        ),
        (
            "on = [\"startup\", \"provider:claude\"]",
            "on = [\"provider:other\"]",
            "trigger `provider:other`",
        ),
        (
            "on = [\"startup\", \"provider:claude\"]",
            "on = [\"sometimes\"]",
            "trigger `sometimes`",
        ),
        (
            "spawn = [\"claude\"]",
            "spawn = [\"/usr/bin/claude\"]",
            "bare program name",
        ),
        (
            "secrets = [\"anthropic-api-key\"]",
            "secrets = [\"a key\"]",
            "secret name",
        ),
        ("memory-mb = 128", "memory-mb = 4096", "limits.memory-mb"),
        (
            "memory-mb = 128",
            "call-timeout-s = 0",
            "limits.call-timeout-s",
        ),
        (
            "{ id = \"claude\", name = \"Claude Code\" }",
            "{ id = \"Claude\", name = \"Claude Code\" }",
            "provider id `Claude`",
        ),
        (
            "providers = [{ id = \"claude\", name = \"Claude Code\" }]",
            "providers = [{ id = \"claude\", name = \"A\" }, { id = \"claude\", name = \"B\" }]",
            "appears twice",
        ),
    ];
    for (from, to, needle) in cases {
        let p = with(PROVIDER, from, to);
        assert!(has(&p, needle), "{to}: expected `{needle}` in {p:?}");
    }
}

#[test]
fn declarative_rules() {
    let p = with(DECLARATIVE, "acp = { command", "acp = 3, other = { command");
    assert!(has(&p, "several backend keys"), "{p:?}");
    let p = with(
        DECLARATIVE,
        "[permissions]",
        "[activation]\non = [\"startup\"]\n[permissions]",
    );
    assert!(has(&p, "need a runtime"), "{p:?}");
    let p = with(
        DECLARATIVE,
        "providers = [{ id = \"gemini\", name = \"Gemini CLI\", acp = { command = \"gemini\", args = [\"--experimental-acp\"] } }]",
        "providers = [{ id = \"gemini\", name = \"Gemini CLI\" }]",
    );
    assert!(has(&p, "must have a component"), "{p:?}");
}

#[test]
fn backends_need_a_component() {
    let backend = r#"
id = "kumikit.provider-acp"
name = "ACP"
version = "0.1.0"
kind = ["provider"]
api = "^0.6"
[runtime]
wasm = "plugin.wasm"
[contributes]
provider-backends = [{ key = "acp" }]
"#;
    assert_eq!(problems(backend), Vec::<String>::new());
    let p = with(backend, "[runtime]\nwasm = \"plugin.wasm\"\n", "");
    assert!(has(&p, "serves provider backends"), "{p:?}");
    let p = with(backend, "key = \"acp\"", "key = \"name\"");
    assert!(has(&p, "backend key `name`"), "{p:?}");
}

#[test]
fn package_files_must_exist() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(MANIFEST_FILE), PROVIDER).unwrap();
    let err = Manifest::load(dir.path()).unwrap_err();
    assert!(has(&err.problems, "not in the package"), "{err:?}");
    std::fs::write(dir.path().join("plugin.wasm"), b"").unwrap();
    Manifest::load(dir.path()).unwrap();
}

#[test]
fn sidecars_are_refused_for_now() {
    let p = with(
        PROVIDER,
        "wasm = \"plugin.wasm\"",
        "sidecar = { command = \"node\" }",
    );
    assert!(has(&p, "sidecar plugins are not supported"), "{p:?}");
}

#[test]
fn schema_problems_say_where() {
    let p = with(PROVIDER, "files = \"workspace\"", "files = \"everything\"");
    assert!(has(&p, "/permissions/files"), "{p:?}");
    let p = with(PROVIDER, "memory-mb = 128", "memory-mb = \"lots\"");
    assert!(has(&p, "/limits/memory-mb"), "{p:?}");
    let p = problems("name = 3");
    assert!(p.len() >= 2, "every missing field and wrong type: {p:?}");
}

#[test]
fn backend_entries_are_checked_against_the_backend_schema() {
    let schema = r#"{
        "type": "object", "additionalProperties": false, "required": ["command"],
        "properties": { "command": { "type": "string" }, "args": { "type": "array", "items": { "type": "string" } } }
    }"#;
    check_backend_entry(
        schema,
        &serde_json::json!({ "command": "gemini", "args": ["-x"] }),
    )
    .unwrap();
    let err =
        check_backend_entry(schema, &serde_json::json!({ "args": [1], "cmd": "x" })).unwrap_err();
    assert!(err.problems.len() >= 2, "{err:?}");
    assert!(check_backend_entry("not json", &serde_json::json!({})).is_err());
}

#[test]
fn manifests_for_an_earlier_plugin_api_say_what_to_do() {
    let old_api = PROVIDER.replacen("api = \"^0.6\"", "api = \"^0.2\"", 1);
    let worlds = PROVIDER.replacen(
        "wasm = \"plugin.wasm\"",
        "wasm = \"plugin.wasm\"\nworlds = [\"kumikit:provider/plugin@0.2.0\"]",
        1,
    );
    // `kumikit plugin check` and install: before the schema, so the message is not
    // "unknown field".
    for text in [&old_api, &worlds] {
        let p = Manifest::parse(text).unwrap_err().problems;
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(has(&p, "0.6.0 SDK"), "{p:?}");
    }
    // An installed copy: the plugin list shows the same message, and update replaces it.
    for text in [&old_api, &worlds] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(MANIFEST_FILE), text).unwrap();
        std::fs::write(dir.path().join("plugin.wasm"), b"").unwrap();
        let p = Manifest::load_installed(dir.path()).unwrap_err().problems;
        assert!(has(&p, "kumikit plugin update"), "{p:?}");
    }
}

#[test]
fn provider_icons_are_small_svg_or_png_files_in_the_package() {
    // A declarative entry keeps its single backend key next to `icon`.
    let m = Manifest::parse(&DECLARATIVE.replacen(
        "name = \"Gemini CLI\", acp",
        "name = \"Gemini CLI\", icon = \"gemini.svg\", acp",
        1,
    ))
    .unwrap();
    let entry = &m.contributes.providers[0];
    assert_eq!(entry.icon.as_deref(), Some("gemini.svg"));
    assert_eq!(entry.backend().map(|(k, _)| k), Some("acp"));
    m.check(None).unwrap();

    let p = with(
        DECLARATIVE,
        "name = \"Gemini CLI\", acp",
        "name = \"Gemini CLI\", icon = \"gemini.gif\", acp",
    );
    assert!(has(&p, "must be an .svg or .png file"), "{p:?}");
    let p = with(
        DECLARATIVE,
        "name = \"Gemini CLI\", acp",
        "name = \"Gemini CLI\", icon = \"../gemini.svg\", acp",
    );
    assert!(has(&p, "must be a path inside the package"), "{p:?}");

    let dir = tempfile::tempdir().unwrap();
    let text = PROVIDER.replacen(
        "{ id = \"claude\", name = \"Claude Code\" }",
        "{ id = \"claude\", name = \"Claude Code\", icon = \"icon.svg\" }",
        1,
    );
    std::fs::write(dir.path().join(MANIFEST_FILE), text).unwrap();
    std::fs::write(dir.path().join("plugin.wasm"), b"").unwrap();
    let err = Manifest::load(dir.path()).unwrap_err();
    assert!(
        has(
            &err.problems,
            "icon of provider `claude` `icon.svg` is not in the package"
        ),
        "{err:?}"
    );
    std::fs::write(
        dir.path().join("icon.svg"),
        vec![b' '; ICON_MAX_BYTES as usize + 1],
    )
    .unwrap();
    let err = Manifest::load(dir.path()).unwrap_err();
    assert!(has(&err.problems, "the limit is 32768"), "{err:?}");
    std::fs::write(
        dir.path().join("icon.svg"),
        b"<svg xmlns='http://www.w3.org/2000/svg'/>",
    )
    .unwrap();
    Manifest::load(dir.path()).unwrap();

    let reserved = with(
        PROVIDER,
        "[contributes]",
        "[contributes]\nprovider-backends = [{ key = \"icon\" }]",
    );
    assert!(
        has(&reserved, "provider backend key `icon` is not valid"),
        "{reserved:?}"
    );
}

#[test]
fn plugin_api_0_6_contracts_uses_and_subscribe() {
    let valid = r#"
id = "acme.monitor"
name = "Monitor"
version = "0.1.0"
kind = ["integration"]
api = "^0.6"

[runtime]
wasm = "plugin.wasm"

[permissions]
workspaces = "linked"
uses = ["kumikit.usage@1"]
subscribe = [
  { topic = "contract:kumikit.usage@1/limits" },
  { topic = "plugin:acme.git/changes", activate = false },
  { topic = "kernel:turn.finished", activate = false },
]

[contributes]
contracts = [{ id = "kumikit.usage@1", topics = ["limits"], methods = ["read-limits"] }]
"#;
    let m = Manifest::parse(valid).unwrap();
    m.check(None).unwrap();
    assert!(
        m.permissions.subscribe[0].activate,
        "activate defaults to true"
    );
    assert!(!m.permissions.subscribe[1].activate);
    let req = m.requested();
    assert_eq!(req.uses, ["kumikit.usage@1"]);
    assert_eq!(req.subscribe.len(), 3);

    // Contract topic without contract in `uses` is refused.
    let no_uses = valid.replace("uses = [\"kumikit.usage@1\"]", "uses = []");
    let p = Manifest::parse(&no_uses)
        .unwrap()
        .check(None)
        .unwrap_err()
        .problems;
    assert!(
        has(&p, "needs `kumikit.usage@1` in permissions.uses"),
        "{p:?}"
    );

    // `kernel:` topic without workspaces != none is refused.
    let no_ws = valid.replace("workspaces = \"linked\"", "workspaces = \"none\"");
    let p = Manifest::parse(&no_ws)
        .unwrap()
        .check(None)
        .unwrap_err()
        .problems;
    assert!(has(&p, "needs permissions.workspaces"), "{p:?}");

    // Unknown topic/method in a built-in contract is refused.
    let bad_member = valid.replace("methods = [\"read-limits\"]", "methods = [\"nope\"]");
    let p = Manifest::parse(&bad_member)
        .unwrap()
        .check(None)
        .unwrap_err()
        .problems;
    assert!(
        has(&p, "contract `kumikit.usage@1` has no method `nope`"),
        "{p:?}"
    );

    let bad_sub_topic = valid.replace(
        "contract:kumikit.usage@1/limits",
        "contract:kumikit.usage@1/nope",
    );
    let p = Manifest::parse(&bad_sub_topic)
        .unwrap()
        .check(None)
        .unwrap_err()
        .problems;
    assert!(
        has(&p, "contract `kumikit.usage@1` has no topic `nope`"),
        "{p:?}"
    );

    // Unknown kernel topic is refused.
    let bad_kernel = valid.replace("kernel:turn.finished", "kernel:nonexistent");
    let p = Manifest::parse(&bad_kernel)
        .unwrap()
        .check(None)
        .unwrap_err()
        .problems;
    assert!(has(&p, "not a known kernel topic"), "{p:?}");

    // Bad contract id in uses is refused.
    let bad_id = valid.replace(
        "uses = [\"kumikit.usage@1\"]",
        "uses = [\"kumikit.usage@1\", \"not-a-contract\"]",
    );
    let p = Manifest::parse(&bad_id)
        .unwrap()
        .check(None)
        .unwrap_err()
        .problems;
    assert!(has(&p, "must be `<publisher>.<name>@<major>`"), "{p:?}");
}

#[test]
fn tool_instructions_manifest_validation() {
    let valid = r#"
id = "acme.helper"
name = "Helper"
version = "0.1.0"
kind = ["tool"]
api = "^0.6"

[runtime]
wasm = "plugin.wasm"

[contributes]
tool-instructions = "Use acme_helper__ping when checking connectivity."

[[contributes.tools]]
name = "ping"
title = "Ping"
description = "Ping the helper."
input = "tools/ping.json"
effect = "read"
"#;
    let m = Manifest::parse(valid).unwrap();
    m.check(None).unwrap();
    assert_eq!(
        m.contributes.tool_instructions.as_deref(),
        Some("Use acme_helper__ping when checking connectivity.")
    );

    // Without any tools, tool-instructions is refused.
    let no_tools = r#"
id = "acme.helper"
name = "Helper"
version = "0.1.0"
kind = ["tool"]
api = "^0.6"

[runtime]
wasm = "plugin.wasm"

[contributes]
tool-instructions = "No tools declared."
"#;
    let p = Manifest::parse(no_tools)
        .unwrap()
        .check(None)
        .unwrap_err()
        .problems;
    assert!(has(&p, "requires at least one tool"), "{p:?}");

    // Whitespace-only is refused.
    let empty = valid.replace(
        "Use acme_helper__ping when checking connectivity.",
        "   \\n ",
    );
    let p = Manifest::parse(&empty)
        .unwrap()
        .check(None)
        .unwrap_err()
        .problems;
    assert!(has(&p, "tool-instructions is empty"), "{p:?}");

    // Over the byte limit is refused.
    let huge = "x".repeat(TOOL_INSTRUCTIONS_MAX_BYTES + 1);
    let too_long = valid.replace("Use acme_helper__ping when checking connectivity.", &huge);
    let p = Manifest::parse(&too_long)
        .unwrap()
        .check(None)
        .unwrap_err()
        .problems;
    assert!(has(&p, "the limit is 2048"), "{p:?}");
}
