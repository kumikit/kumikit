use super::*;

const PROVIDER: &str = r#"
id = "kumikit.provider-claude"
name = "Claude Code"
version = "0.3.0"
description = "Run Claude Code as a Kumikit provider."
license = "MIT"
repository = "https://github.com/kumikit/provider-claude"
kind = ["provider"]
api = "^0.2"

[runtime]
wasm = "plugin.wasm"
worlds = ["kumikit:provider/plugin@0.2.0"]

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
api = "^0.2"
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
    assert_eq!(m.call_timeout(), crate::engine::DEFAULT_CALL_TIMEOUT);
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
        ("api = \"^0.2\"", "api = \"^1.0\"", "does not include"),
        ("api = \"^0.2\"", "api = \"latest\"", "not a version range"),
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
            "worlds = [\"kumikit:provider/plugin@0.2.0\"]",
            "worlds = [\"kumikit:provider/plugin@9.0.0\"]",
            "not supported",
        ),
        (
            "worlds = [\"kumikit:provider/plugin@0.2.0\"]",
            "worlds = [\"kumikit:provider/plugin@0.1.0\"]",
            "rebuild the plugin with the 0.2.0 SDK",
        ),
        ("api = \"^0.2\"", "api = \"^0.1\"", "does not include"),
        (
            "worlds = [\"kumikit:provider/plugin@0.2.0\"]",
            "worlds = [\"kumikit:plugin/plugin@0.2.0\"]",
            "must implement",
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
    assert!(has(&p, "must implement"), "{p:?}");
}

#[test]
fn backends_need_the_provider_world() {
    let backend = r#"
id = "kumikit.provider-acp"
name = "ACP"
version = "0.1.0"
kind = ["provider"]
api = "^0.2"
[runtime]
wasm = "plugin.wasm"
worlds = ["kumikit:provider/plugin@0.2.0"]
[contributes]
provider-backends = [{ key = "acp" }]
"#;
    assert_eq!(problems(backend), Vec::<String>::new());
    let p = with(
        backend,
        "kumikit:provider/plugin@0.2.0",
        "kumikit:plugin/plugin@0.2.0",
    );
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
fn the_steering_world_comes_with_the_provider_world() {
    let both = with(
        PROVIDER,
        r#"worlds = ["kumikit:provider/plugin@0.2.0"]"#,
        r#"worlds = ["kumikit:provider/plugin@0.2.0", "kumikit:turn/provider@0.1.0"]"#,
    );
    assert_eq!(both, Vec::<String>::new());
    let m = Manifest::parse(&PROVIDER.replacen(
        r#"worlds = ["kumikit:provider/plugin@0.2.0"]"#,
        r#"worlds = ["kumikit:provider/plugin@0.2.0", "kumikit:turn/provider@0.1.0"]"#,
        1,
    ))
    .unwrap();
    assert_eq!(m.world(), Some(WORLD_PROVIDER), "it runs as a provider");

    let alone = with(
        PROVIDER,
        r#"worlds = ["kumikit:provider/plugin@0.2.0"]"#,
        r#"worlds = ["kumikit:turn/provider@0.1.0"]"#,
    );
    assert!(has(&alone, "list that world too"), "{alone:?}");
}

#[test]
fn the_limits_reader_comes_with_a_component_world() {
    const WORLDS: &str = r#"worlds = ["kumikit:provider/plugin@0.2.0"]"#;
    let provider = with(
        PROVIDER,
        WORLDS,
        r#"worlds = ["kumikit:provider/plugin@0.2.0", "kumikit:usage/reader@0.1.0"]"#,
    );
    assert_eq!(provider, Vec::<String>::new());
    let m = Manifest::parse(&PROVIDER.replacen(
        WORLDS,
        r#"worlds = ["kumikit:provider/plugin@0.2.0", "kumikit:usage/reader@0.1.0"]"#,
        1,
    ))
    .unwrap();
    assert_eq!(m.world(), Some(WORLD_PROVIDER), "it runs as a provider");
    assert!(m.reads_limits());
    assert!(!Manifest::parse(PROVIDER).unwrap().reads_limits());

    // A declarative provider's plugin may add a component only for the reader.
    let declarative = DECLARATIVE.replacen(
        "[permissions]",
        "[runtime]\nwasm = \"reader.wasm\"\nworlds = [\"kumikit:plugin/plugin@0.2.0\", \"kumikit:usage/reader@0.1.0\"]\n[permissions]",
        1,
    );
    assert_eq!(problems(&declarative), Vec::<String>::new());
    assert!(Manifest::parse(&declarative).unwrap().reads_limits());

    let alone = with(
        PROVIDER,
        WORLDS,
        r#"worlds = ["kumikit:usage/reader@0.1.0"]"#,
    );
    assert!(has(&alone, "adds a limits reader"), "{alone:?}");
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
fn plugin_api_0_6_contracts_uses_subscribe_and_optional_worlds() {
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
    assert!(m.is_api_0_6());
    assert_eq!(m.world(), None, "0.6 worlds are detected from exports");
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
