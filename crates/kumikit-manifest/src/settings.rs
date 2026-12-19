//! Checks of a plugin's settings schema file (`settings.schema`), done when its manifest is
//! checked. Reading and storing settings values is the plugin host's (`settings.rs` there).

use serde_json::Value;

/// Problems with a settings schema file's text, for the manifest check: it must be a
/// JSON Schema for an object, and each `x-secret` must name one of `secrets`.
pub fn schema_file_problems(text: &str, secrets: &[String]) -> Vec<String> {
    let schema: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return vec![format!("settings schema is not JSON: {e}")],
    };
    let mut p = Vec::new();
    if schema.get("type").and_then(Value::as_str) != Some("object") {
        p.push("settings schema must describe an object (`\"type\": \"object\"`)".into());
    }
    if let Err(e) = jsonschema::validator_for(&schema) {
        p.push(format!("settings schema is not a JSON Schema: {e}"));
    }
    if let Some(props) = schema.get("properties").and_then(Value::as_object) {
        for (key, prop) in props {
            match prop.get("x-secret") {
                None => {}
                Some(Value::String(name)) if secrets.contains(name) => {}
                Some(Value::String(name)) => p.push(format!(
                    "settings field `{key}` is the secret `{name}`, which is not in permissions.secrets"
                )),
                Some(_) => p.push(format!("settings field `{key}`: `x-secret` must be a secret name")),
            }
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn schema_files_are_checked() {
        let ok = json!({
            "type": "object",
            "properties": {
                "token": { "type": "string", "x-secret": "bot-token" },
                "name": { "type": "string" }
            }
        })
        .to_string();
        assert!(schema_file_problems(&ok, &["bot-token".into()]).is_empty());
        let p = schema_file_problems(&ok, &[]);
        assert!(p[0].contains("not in permissions.secrets"), "{p:?}");
        assert!(schema_file_problems("[]", &[])[0].contains("object"));
        assert!(schema_file_problems("{", &[])[0].contains("not JSON"));
    }
}
