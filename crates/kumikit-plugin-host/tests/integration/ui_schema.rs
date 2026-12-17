//! The published JSON Schema of UI plugin and theme manifests
//! (`sdk/schema/ui-plugin-manifest.schema.json`, 07-ui-plugins) accepts the first-party and
//! test manifests and refuses what the app's store refuses by structure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

fn validator() -> jsonschema::Validator {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text =
        std::fs::read_to_string(root.join("sdk/schema/ui-plugin-manifest.schema.json")).unwrap();
    jsonschema::validator_for(&serde_json::from_str(&text).unwrap()).unwrap()
}

fn manifest(path: &str) -> serde_json::Value {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(path)).unwrap();
    serde_json::to_value(toml::from_str::<toml::Value>(&text).unwrap()).unwrap()
}

#[test]
fn first_party_and_test_manifests_validate() {
    let v = validator();
    for path in [
        "plugins/ui-chat/plugin.toml",
        "plugins/ui-settings/plugin.toml",
        "plugins/ui-usage/plugin.toml",
        "test-plugins/panel-smoke/plugins/test.panel-smoke/plugin.toml",
        "test-plugins/ui-panel/plugin.toml",
        "test-plugins/ui-web/plugin.toml",
    ] {
        let m = manifest(path);
        let errors: Vec<String> = v.iter_errors(&m).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{path}: {errors:?}");
    }
}

#[test]
fn bundled_themes_validate_against_theme_schema() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema_text = std::fs::read_to_string(root.join("sdk/schema/theme.schema.json")).unwrap();
    let v = jsonschema::validator_for(&serde_json::from_str(&schema_text).unwrap()).unwrap();
    let mut count = 0;
    for entry in std::fs::read_dir(root.join("themes")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let errors: Vec<String> = v.iter_errors(&doc).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{}: {errors:?}", path.display());
        count += 1;
    }
    assert!(count >= 20, "expected bundled themes, found {count}");
}

#[test]
fn wrong_structures_are_refused() {
    let v = validator();
    let base = manifest("test-plugins/panel-smoke/plugins/test.panel-smoke/plugin.toml");
    type Change = fn(&mut serde_json::Value);
    let cases: [(&str, Change); 6] = [
        ("unknown field", |m| m["surprise"] = true.into()),
        ("core kind", |m| m["kind"] = serde_json::json!(["provider"])),
        ("isolation", |m| m["ui"]["isolation"] = "worker".into()),
        ("permissions", |m| {
            m["permissions"] = serde_json::json!({"spawn": ["sh"]})
        }),
        ("unknown placement", |m| {
            m["contributes"]["slots"] = serde_json::json!([
                {"slot": "inspector.tab", "id": "x", "title": "X", "placements": ["statusbar.item"]}
            ])
        }),
        (
            "palette not a boolean",
            |m| {
                m["contributes"]["slots"] =
                    serde_json::json!([{"slot": "view", "id": "x", "title": "X", "palette": "no"}])
            },
        ),
    ];
    for (name, change) in cases {
        let mut m = base.clone();
        change(&mut m);
        assert!(!v.is_valid(&m), "{name} should be refused");
    }
}

#[test]
fn placements_and_palette_validate() {
    let v = validator();
    let mut m = manifest("test-plugins/panel-smoke/plugins/test.panel-smoke/plugin.toml");
    m["contributes"]["slots"] = serde_json::json!([
        {"slot": "inspector.tab", "id": "x", "title": "X", "placements": ["inspector.tab", "view", "sidebar.section"]},
        {"slot": "view", "id": "y", "title": "Y", "palette": false}
    ]);
    let errors: Vec<String> = v.iter_errors(&m).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn automation_and_client_tools_validate() {
    let v = validator();
    let mut m = manifest("test-plugins/ui-web/plugin.toml");
    m["contributes"]["tools"] = serde_json::json!([
        {"name": "read_page", "title": "Read page", "description": "Reads the page", "input": "tools/read.json", "effect": "read"},
        {"name": "click", "description": "Clicks", "input": "tools/click.json"}
    ]);
    let errors: Vec<String> = v.iter_errors(&m).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:?}");
    type Change = fn(&mut serde_json::Value);
    let cases: [(&str, Change); 4] = [
        ("automate not a boolean", |m| {
            m["ui"]["automate"] = "yes".into()
        }),
        ("tool name", |m| {
            m["contributes"]["tools"][0]["name"] = "Read-Page".into()
        }),
        ("tool without input", |m| {
            m["contributes"]["tools"] = serde_json::json!([{"name": "x", "description": "X"}])
        }),
        ("tool effect", |m| {
            m["contributes"]["tools"][0]["effect"] = "delete".into()
        }),
    ];
    for (name, change) in cases {
        let mut bad = m.clone();
        change(&mut bad);
        assert!(!v.is_valid(&bad), "{name} should be refused");
    }
}

#[test]
fn requires_uses_and_contract_button_topic_validate() {
    let v = validator();
    let mut m = manifest("test-plugins/ui-panel/plugin.toml");
    m["requires"] = serde_json::json!({ "uses": ["kumikit.usage@1"] });
    m["contributes"]["slots"] = serde_json::json!([
        {
            "slot": "statusbar.button",
            "id": "meter",
            "title": "Plan limits",
            "topic": { "contract": "kumikit.usage@1", "name": "limits", "scope": "core" }
        }
    ]);
    let errors: Vec<String> = v.iter_errors(&m).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:?}");
}
