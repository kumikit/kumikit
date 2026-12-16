use super::*;

fn s(b: &[u8]) -> &str {
    std::str::from_utf8(b).unwrap()
}

/// Every `{{…}}` left in a text.
fn unresolved(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("{{") {
        let end = rest[i..].find("}}").map_or(rest.len(), |e| i + e + 2);
        out.push(rest[i..end].to_owned());
        rest = &rest[end.min(rest.len())..];
    }
    out
}

#[test]
fn every_topic_resolves_without_placeholders() {
    for t in TOPICS {
        let text = topic(t.name).unwrap_or_else(|| panic!("topic {} has no guide", t.name));
        assert!(text.starts_with("# "), "{} starts with a title", t.name);
        assert_eq!(unresolved(&text), Vec::<String>::new(), "in {}", t.name);
    }
    let mut extra: Vec<String> = vec![
        "ui-sdk/panel".into(),
        "ui-sdk/index".into(),
        "schema/plugin-manifest".into(),
        "schema/ui-plugin-manifest".into(),
        "schema/theme".into(),
        "wit/kumikit-host".into(),
    ];
    extra.extend(wit_packages().iter().map(|d| format!("wit/{d}")));
    for name in extra {
        assert!(topic(&name).is_some_and(|t| t.len() > 100), "{name}");
    }
    assert_eq!(topic("nope"), None);
    assert_eq!(topic("wit/kumikit-nope"), None);
    assert_eq!(topic("ui-sdk/nope"), None);
    assert_eq!(topic("schema/nope"), None);
}

#[test]
fn every_guide_file_is_a_topic_or_a_known_template() {
    for (path, _) in embedded::FILES {
        let Some(name) = path
            .strip_prefix("docs/plugin-authoring/")
            .and_then(|n| n.strip_suffix(".md"))
        else {
            continue;
        };
        assert!(
            TOPICS.iter().any(|t| t.name == name)
                || ["README", "project-agents", "skill"].contains(&name),
            "{path} is not a topic"
        );
    }
}

#[test]
fn topics_carry_their_machine_readable_sources() {
    assert!(
        topic("manifest-core")
            .unwrap()
            .contains("\"additionalProperties\"")
    );
    assert!(
        topic("manifest-ui")
            .unwrap()
            .contains("ui-plugin-manifest.schema.json")
    );
    assert!(topic("ui-sdk").unwrap().contains("statusbar.button"));
    assert!(topic("tokens").unwrap().contains("surface.panel"));
    assert!(topic("wit").unwrap().contains("`kumikit-host@0.3.0`: "));
    assert!(
        topic("wit/kumikit-host")
            .unwrap()
            .contains("package kumikit:host@0.2.0;")
    );
    assert!(
        topic("ui-sdk/panel")
            .unwrap()
            .contains("export function connectPanel")
    );
    let overview = topic("overview").unwrap();
    for t in templates() {
        assert!(overview.contains(&format!("kumikit plugin init {} ", t.kind)));
    }
}

/// Agents decide between a plugin and a core change from the overview (ADR 0052).
#[test]
fn overview_says_when_a_core_change_is_needed() {
    let overview = topic("overview").unwrap();
    assert!(overview.contains("## Do I need a core change?"));
    for answer in [
        "OS primitive",
        "thread or a turn",
        "contract",
        "plugin calls",
        "form",
    ] {
        assert!(overview.contains(answer), "overview lacks {answer}");
    }
}

#[test]
fn the_current_wit_packages_are_the_sdks() {
    let packages = wit_packages();
    for d in [
        "kumikit-host@0.2.0",
        "kumikit-host@0.3.0",
        "kumikit-plugin@0.2.0",
        "kumikit-provider@0.2.0",
        "kumikit-tool@0.1.0",
    ] {
        assert!(packages.contains(&d), "{d} in {packages:?}");
    }
    assert!(
        !packages.contains(&"kumikit-plugin@0.1.0"),
        "0.1.0 is not current"
    );
    assert_eq!(wit_version("kumikit-plugin").as_deref(), Some("0.2.0"));
    assert_eq!(wit_version("kumikit-nope"), None);
}

fn manifest_version(path: &str, key: &str) -> String {
    let text =
        std::fs::read_to_string(format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let v: toml::Value = if path.ends_with(".json") {
        let line = text
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("\"{key}\"")))
            .unwrap();
        let value = line
            .split(':')
            .nth(1)
            .unwrap()
            .trim()
            .trim_matches([',', '"']);
        return value.to_owned();
    } else {
        toml::from_str(&text).unwrap()
    };
    v["package"][key].as_str().unwrap().to_owned()
}

#[test]
fn embedded_versions_match_the_sdks() {
    assert_eq!(
        version("plugin_sdk_version").unwrap(),
        manifest_version("sdk/rust/Cargo.toml", "version")
    );
    assert_eq!(
        version("provider_sdk_version").unwrap(),
        manifest_version("sdk/rust-provider/Cargo.toml", "version")
    );
    assert_eq!(
        version("tool_sdk_version").unwrap(),
        manifest_version("sdk/rust-tool/Cargo.toml", "version")
    );
    assert_eq!(
        version("ui_sdk_version").unwrap(),
        manifest_version("web/sdk/package.json", "version")
    );
    let api = version("ui_api").unwrap();
    assert!(file(&format!("web/sdk/api/{api}/slots.json")).is_some());
    assert_eq!(version("ui_api_range").unwrap(), format!("^{api}"));
    let plugin_api = version("plugin_api").unwrap();
    assert!(version("plugin_api_range").unwrap().starts_with(&format!(
        "^{}",
        &plugin_api[..plugin_api.rfind('.').unwrap()]
    )));
}

fn template_text(t: &Template, rel: &str) -> String {
    s(file(&format!("templates/{}/{rel}", t.dir)).unwrap()).to_owned()
}

#[test]
fn templates_use_the_current_sdks_and_interfaces() {
    let kinds: Vec<&str> = templates().iter().map(|t| t.kind).collect();
    assert_eq!(
        kinds,
        ["provider-acp", "core-rust", "ui-panel", "core-and-ui"]
    );
    let ui_minor = {
        let v = version("ui_sdk_version").unwrap();
        v[..v.rfind('.').unwrap()].to_owned()
    };
    for t in templates() {
        for p in t.packages {
            let m: toml::Value =
                toml::from_str(&template_text(t, &format!("{}/plugin.toml", p.dir))).unwrap();
            let api = m["api"].as_str().unwrap();
            match p.side {
                Side::Core => {
                    assert_eq!(api, version("plugin_api_range").unwrap(), "{}", t.kind);
                    for w in m
                        .get("runtime")
                        .and_then(|r| r.get("worlds"))
                        .and_then(toml::Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        let w = w.as_str().unwrap();
                        // `kumikit:provider/plugin@0.2.0` → `kumikit-provider`, `0.2.0`.
                        let (package, rest) = w.split_once('/').unwrap();
                        let v = rest.split_once('@').unwrap().1;
                        let package = package.replace(':', "-");
                        assert_eq!(wit_version(&package).as_deref(), Some(v), "{w} is current");
                    }
                }
                Side::Ui => assert!(api.starts_with(&format!("^{ui_minor}.")), "{api}"),
            }
        }
    }
    let req = |t: &str, file: &str, krate: &str, key: &str| {
        let t = templates().iter().find(|x| x.kind == t).unwrap();
        let text = template_text(t, file);
        assert!(
            text.contains(&format!("{krate} = \"{}\"", version(key).unwrap())),
            "{file} of {} depends on {krate} {}",
            t.kind,
            version(key).unwrap()
        );
    };
    req(
        "core-rust",
        "Cargo.toml",
        "kumikit-provider",
        "provider_sdk_req",
    );
    req(
        "core-and-ui",
        "core/Cargo.toml",
        "kumikit-plugin",
        "plugin_sdk_req",
    );
    for (kind, file) in [
        ("ui-panel", "package.json"),
        ("core-and-ui", "ui/package.json"),
    ] {
        let t = templates().iter().find(|x| x.kind == kind).unwrap();
        assert!(
            template_text(t, file).contains(&format!(
                "\"@kumikit/ui-sdk\": \"^{}\"",
                version("ui_sdk_version").unwrap()
            )),
            "{kind} depends on the current UI SDK"
        );
    }
}

#[test]
fn every_css_token_named_is_a_token() {
    let tokens = s(file(&format!(
        "web/sdk/api/{}/tokens.json",
        version("ui_api").unwrap()
    ))
    .unwrap());
    for (path, bytes) in embedded::FILES {
        if !(path.starts_with("templates/") || path.starts_with("docs/plugin-authoring/")) {
            continue;
        }
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        for (i, _) in text.match_indices("var(--kk-") {
            let name: String = text[i + 9..]
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
                .collect();
            let known = tokens.lines().any(|l| {
                l.trim()
                    .strip_prefix("\"name\": \"")
                    .and_then(|r| r.strip_suffix("\","))
                    .is_some_and(|t| t.replace('.', "-") == name)
            });
            assert!(known, "{path}: --kk-{name} is not a token");
        }
    }
}

#[test]
fn generate_replaces_the_template_names() {
    for t in templates() {
        let files = generate(t.kind, "notes-app", Some("acme.notes")).unwrap();
        assert!(files.iter().any(|f| f.path == "AGENTS.md"));
        assert!(!files.iter().any(|f| f.path == TEMPLATE_FILE));
        for f in &files {
            let text = s(&f.contents);
            for (old, _) in t.replace {
                assert!(
                    !text.contains(old),
                    "{}: {} still has {old}",
                    t.kind,
                    f.path
                );
            }
            assert!(
                !text.contains("yourname"),
                "{}: {} still has yourname",
                t.kind,
                f.path
            );
            assert_eq!(f.executable, f.path.ends_with(".sh"));
        }
        for p in t.packages {
            let m = files
                .iter()
                .find(|f| f.path == format!("{}/plugin.toml", p.dir))
                .unwrap();
            let id = p.id.replace("{id}", "acme.notes");
            assert!(
                s(&m.contents).contains(&format!("id = \"{id}\"")),
                "{}",
                t.kind
            );
        }
        let agents = s(&files
            .iter()
            .find(|f| f.path == "AGENTS.md")
            .unwrap()
            .contents)
        .to_owned();
        assert_eq!(unresolved(&agents), Vec::<String>::new(), "{}", t.kind);
        assert!(agents.starts_with("# acme.notes\n"));
        assert!(agents.contains("--replace"));
    }
    let core = generate("core-rust", "notes-app", None).unwrap();
    let cargo = core.iter().find(|f| f.path == "Cargo.toml").unwrap();
    assert!(s(&cargo.contents).contains("name = \"notes-app\""));
    let build = core.iter().find(|f| f.path == "build.sh").unwrap();
    assert!(s(&build.contents).contains("release/notes_app.wasm"));
    let agents = s(&core
        .iter()
        .find(|f| f.path == "AGENTS.md")
        .unwrap()
        .contents)
    .to_owned();
    assert!(agents.contains("kumikit plugin logs local.notes-app"));
    assert!(agents.contains("`local` publisher"));
    let ui = generate("core-and-ui", "notes", Some("acme.notes")).unwrap();
    let panel = ui.iter().find(|f| f.path == "ui/src/Panel.svelte").unwrap();
    assert!(s(&panel.contents).contains("'acme.notes/list'"));
    let m = ui
        .iter()
        .find(|f| f.path == "ui/package/plugin.toml")
        .unwrap();
    assert!(s(&m.contents).contains("core = [\"acme.notes@^0.1\"]"));
}

#[test]
fn generate_refuses_bad_arguments() {
    assert!(matches!(
        generate("nope", "x", None),
        Err(InitError::UnknownKind(k, kinds)) if k == "nope" && kinds.contains("core-rust")
    ));
    for bad in ["", "Echo", "1echo", "echo-", "my_echo", "a--b", "e.cho"] {
        assert_eq!(
            generate("core-rust", bad, None),
            Err(InitError::BadName(bad.into())),
            "{bad}"
        );
    }
    for bad in ["acme", "Acme.echo", "acme.", ".echo", "acme.e_cho"] {
        assert_eq!(
            generate("core-rust", "echo", Some(bad)),
            Err(InitError::BadId(bad.into())),
            "{bad}"
        );
    }
}

#[test]
fn replacements_are_one_pass_longest_first() {
    let map = vec![
        ("abc".to_owned(), "x".to_owned()),
        ("a".to_owned(), "abc".to_owned()),
    ];
    assert_eq!(replace_all("abc a é", &map), "x abc é");
}

#[test]
fn render_fills_versions_wit_and_vars() {
    assert_eq!(
        render(
            "{{who}} {{wit.kumikit-plugin}} {{nope}} {{",
            &[("who", "me")]
        ),
        "me 0.2.0 {{nope}} {{"
    );
}

#[test]
fn skill_is_a_standard_skill_file() {
    let skill = skill_md();
    assert!(skill.starts_with("---\nname: kumikit-plugins\ndescription: "));
    assert_eq!(unresolved(&skill), Vec::<String>::new());
    assert!(skill.contains("`provider-acp`"));
    assert!(skill.contains("`local-dev`"));
}
