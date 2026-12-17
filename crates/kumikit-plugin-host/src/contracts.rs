//! Plugin contracts (`docs/spec/04-plugin-host.md#contracts`, ADR 0052).
//!
//! A contract is a named, versioned JSON description of topics and methods that plugins
//! agree on. The kernel names no contract; built-in `contracts/*.json` files are loaded
//! generically at build time for `kumikit plugin check` and install wording.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::manifest::{Scope, is_plugin_id};

include!(concat!(env!("OUT_DIR"), "/builtin_contracts.rs"));

/// Maximum byte length of a contract id (`<publisher>.<name>@<major>`).
pub const MAX_CONTRACT_ID_BYTES: usize = 64;

/// Known `kernel:` lifecycle topics (ADR 0052 §4).
pub const KERNEL_TOPICS: &[&str] = &["thread.created", "turn.finished", "usage"];

/// Whether `id` is a valid contract id: `<publisher>.<name>@<major>`, at most 64 bytes,
/// where `<publisher>.<name>` is a valid plugin id and `<major>` is a positive integer
/// without leading zeros.
pub fn is_contract_id(id: &str) -> bool {
    if id.len() > MAX_CONTRACT_ID_BYTES {
        return false;
    }
    let Some((base, major)) = id.split_once('@') else {
        return false;
    };
    is_plugin_id(base)
        && !major.is_empty()
        && !major.starts_with('0')
        && major.bytes().all(|b| b.is_ascii_digit())
        && major.parse::<u32>().is_ok_and(|n| n >= 1)
}

/// The publisher part of a valid contract id (`<publisher>` in `<publisher>.<name>@<major>`).
pub fn contract_publisher(id: &str) -> Option<&str> {
    if !is_contract_id(id) {
        return None;
    }
    id.split('.').next()
}

/// A topic or method name inside a contract: `[a-z][a-z0-9-]*`, at most 64 bytes.
pub fn is_member_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Parsed definition of a topic in a contract file.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ContractTopicDef {
    /// Whether messages on this topic are core-scoped or workspace-scoped.
    pub scope: Scope,
    /// JSON Schema for the topic's message payload.
    pub data: serde_json::Value,
}

/// Parsed definition of a method in a contract file.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ContractMethodDef {
    /// JSON Schema for the method's params.
    pub params: serde_json::Value,
    /// JSON Schema for the method's result.
    pub result: serde_json::Value,
}

/// A parsed contract JSON file (`contracts/<id>.json`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ContractSchema {
    /// Contract id (`<publisher>.<name>@<major>`).
    pub id: String,
    /// Human-readable title shown at install ("Plan limits").
    pub title: String,
    /// Optional description.
    #[serde(default)]
    pub description: Option<String>,
    /// Topics declared by the contract.
    #[serde(default)]
    pub topics: BTreeMap<String, ContractTopicDef>,
    /// Methods declared by the contract.
    #[serde(default)]
    pub methods: BTreeMap<String, ContractMethodDef>,
}

/// Every built-in contract embedded from `contracts/*.json`, keyed by id.
pub fn builtin_contracts() -> &'static BTreeMap<String, ContractSchema> {
    static CONTRACTS: OnceLock<BTreeMap<String, ContractSchema>> = OnceLock::new();
    CONTRACTS.get_or_init(|| {
        let mut map = BTreeMap::new();
        for (id, raw) in BUILTIN_CONTRACTS {
            if let Ok(schema) = serde_json::from_str::<ContractSchema>(raw) {
                map.insert((*id).to_owned(), schema);
            }
        }
        map
    })
}

/// Human-readable title of a built-in contract, if known.
pub fn contract_title(id: &str) -> Option<&'static str> {
    builtin_contracts().get(id).map(|c| c.title.as_str())
}

/// Built-in contract id for the pre-0.6 plan-limits adapters (resolved by shape from
/// embedded contract files, never by naming a plugin or contract id in kernel code).
// C3: remove
pub fn legacy_usage_contract() -> Option<&'static str> {
    builtin_contracts()
        .values()
        .find(|c| c.topics.contains_key("limits") && c.methods.contains_key("read-limits"))
        .map(|c| c.id.as_str())
}

/// Built-in contract id for the pre-0.6 slash-commands adapter (resolved by shape from
/// embedded contract files).
// C3: remove
pub fn legacy_commands_contract() -> Option<&'static str> {
    builtin_contracts()
        .values()
        .find(|c| {
            c.topics
                .get("commands")
                .is_some_and(|t| t.scope == Scope::Workspace)
                && c.methods.is_empty()
        })
        .map(|c| c.id.as_str())
}

/// Parses and validates a contract JSON file's contents.
pub fn parse_contract_json(expected_id: &str, text: &str) -> Result<ContractSchema, Vec<String>> {
    let mut problems = Vec::new();
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return Err(vec![format!("contract `{expected_id}` is not JSON: {e}")]),
    };
    let schema: ContractSchema = match serde_json::from_value(value.clone()) {
        Ok(s) => s,
        Err(e) => {
            return Err(vec![format!(
                "contract `{expected_id}` has invalid structure: {e}"
            )]);
        }
    };
    if !is_contract_id(&schema.id) {
        problems.push(format!(
            "contract id `{}` must be `<publisher>.<name>@<major>`",
            schema.id
        ));
    }
    if schema.id != expected_id {
        problems.push(format!(
            "contract file `{expected_id}.json` declares id `{}`",
            schema.id
        ));
    }
    if schema.title.trim().is_empty() {
        problems.push(format!("contract `{}` has an empty title", schema.id));
    }
    for name in schema.topics.keys() {
        if !is_member_name(name) {
            problems.push(format!(
                "contract `{}`: topic name `{name}` must match `[a-z][a-z0-9-]*`",
                schema.id
            ));
        }
    }
    for name in schema.methods.keys() {
        if !is_member_name(name) {
            problems.push(format!(
                "contract `{}`: method name `{name}` must match `[a-z][a-z0-9-]*`",
                schema.id
            ));
        }
    }
    if let Err(e) = jsonschema::validator_for(&value) {
        problems.push(format!(
            "contract `{}` is not a valid JSON Schema: {e}",
            schema.id
        ));
    }
    if problems.is_empty() {
        Ok(schema)
    } else {
        Err(problems)
    }
}

/// Loads and validates any `contracts/<id>.json` files shipped inside a plugin package,
/// enforcing publisher ownership (a plugin may only ship contracts under its own publisher).
pub fn load_package_contracts(
    plugin_id: &str,
    package: &Path,
    problems: &mut Vec<String>,
) -> BTreeMap<String, ContractSchema> {
    let mut out = BTreeMap::new();
    let dir = package.join("contracts");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return out;
    };
    let plugin_pub = plugin_id.split('.').next().unwrap_or_default();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(id) = name.strip_suffix(".json") else {
            problems.push(format!(
                "contracts/{name}: contract files must end in .json"
            ));
            continue;
        };
        if !is_contract_id(id) {
            problems.push(format!(
                "contracts/{name}: `{id}` is not a valid contract id (`<publisher>.<name>@<major>`)"
            ));
            continue;
        }
        if contract_publisher(id) != Some(plugin_pub) {
            problems.push(format!(
                "contracts/{name}: plugin `{plugin_id}` may only define contracts under publisher `{plugin_pub}`"
            ));
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => match parse_contract_json(id, &text) {
                Ok(schema) => {
                    out.insert(id.to_owned(), schema);
                }
                Err(errs) => problems.extend(errs),
            },
            Err(e) => problems.push(format!("cannot read contracts/{name}: {e}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_id_validation() {
        for good in ["acme.metrics@1", "local.demo@2", "a.b@10"] {
            assert!(is_contract_id(good), "{good}");
        }
        for bad in [
            "",
            "acme.metrics",
            "acme.metrics@0",
            "acme.metrics@01",
            "acme.metrics@1.0",
            "acme.metrics@-1",
            "Acme.metrics@1",
            "acme@1",
            "acme.a.b@1",
            &format!("acme.{}@1", "a".repeat(60)),
        ] {
            assert!(!is_contract_id(bad), "{bad}");
        }
    }

    #[test]
    fn builtin_contracts_parse_cleanly() {
        assert!(!BUILTIN_CONTRACTS.is_empty());
        for (id, raw) in BUILTIN_CONTRACTS {
            let schema = parse_contract_json(id, raw)
                .unwrap_or_else(|e| panic!("built-in contract {id} invalid: {e:?}"));
            assert_eq!(schema.id, *id);
        }
    }
}
