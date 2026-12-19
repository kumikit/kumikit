//! Generates the language-neutral protocol schema (JSON Schema 2020-12) from the Rust types
//! and fails when `web/protocol/protocol.schema.json` is stale.
//! `KUMIKIT_BLESS=1 cargo test -p kumikit-protocol` rewrites it. See ADR 0054.
//!
//! The tests below also check that every recorded fixture is valid against the schema, so
//! the schema, the Rust types and the recorded wire messages agree.

// Integration-test crate: clippy's allow-*-in-tests does not cover helper functions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use jsonschema::Validator;
use kumikit_protocol::PROTOCOL_VERSION;
use kumikit_protocol::jsonrpc::{
    ErrorResponse, Notification, Request, RequestId, ServerMessage, SuccessResponse,
};
use kumikit_protocol::methods::{self, Method, MethodVisitor, NotificationMethod};
use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, SchemaGenerator};
use serde_json::{Map, Value, json};

/// Where the schema lives, next to the generated TypeScript.
const SCHEMA_FILE: &str = "web/protocol/protocol.schema.json";

/// Doc comment text as one string: lines trimmed, joined with newlines.
fn description(doc: &str) -> String {
    doc.lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

struct Collector {
    generator: SchemaGenerator,
    methods: Map<String, Value>,
    notifications: Map<String, Value>,
    requests: Vec<Value>,
    notification_messages: Vec<Value>,
}

impl Collector {
    fn schema<T: JsonSchema>(&mut self) -> Value {
        self.generator.subschema_for::<T>().to_value()
    }
}

impl MethodVisitor for Collector {
    fn method<M: Method>(&mut self) {
        let params = self.schema::<M::Params>();
        let result = self.schema::<M::Result>();
        self.requests.push(json!({
            "title": M::NAME,
            "type": "object",
            "required": ["jsonrpc", "method"],
            "properties": {
                "jsonrpc": { "$ref": "#/$defs/Version" },
                "id": { "$ref": "#/$defs/RequestId" },
                "method": { "const": M::NAME },
                "params": params,
            },
        }));
        self.methods.insert(
            M::NAME.to_owned(),
            json!({
                "description": description(M::DESCRIPTION),
                "params": params,
                "result": result,
            }),
        );
    }

    fn notification<N: NotificationMethod>(&mut self) {
        let params = self.schema::<N::Params>();
        self.notification_messages.push(json!({
            "title": N::NAME,
            "type": "object",
            "required": ["jsonrpc", "method", "params"],
            "properties": {
                "jsonrpc": { "$ref": "#/$defs/Version" },
                "method": { "const": N::NAME },
                "params": params,
            },
        }));
        self.notifications.insert(
            N::NAME.to_owned(),
            json!({ "description": description(N::DESCRIPTION), "params": params }),
        );
    }
}

/// Builds the whole schema document.
fn generate() -> Value {
    let mut c = Collector {
        generator: SchemaSettings::draft2020_12().into_generator(),
        methods: Map::new(),
        notifications: Map::new(),
        requests: Vec::new(),
        notification_messages: Vec::new(),
    };
    methods::visit_all(&mut c);
    // The envelopes, and types clients need that no method names directly.
    for envelope in [
        c.schema::<Request>(),
        c.schema::<ServerMessage>(),
        c.schema::<SuccessResponse>(),
        c.schema::<ErrorResponse>(),
        c.schema::<Notification>(),
        c.schema::<RequestId>(),
        c.schema::<kumikit_protocol::ThreadEvent>(),
        // The payload of the built-in plan limits contract's bus topic and methods.
        c.schema::<kumikit_protocol::model::ProviderLimits>(),
    ] {
        assert!(
            envelope.get("$ref").is_some(),
            "{envelope} is not a definition"
        );
    }
    let mut defs = c.generator.take_definitions(true);
    // `Version` is inlined where it is used; the unions below refer to it by name.
    defs.insert(
        "Version".into(),
        json!({ "description": "The `\"jsonrpc\": \"2.0\"` marker.", "type": "string", "const": "2.0" }),
    );
    for (name, union, description) in [
        (
            "RequestMessage",
            c.requests,
            "A request (or, without `id`, a notification) to the core, by method: `params` must match the method's params.",
        ),
        (
            "NotificationMessage",
            c.notification_messages,
            "A notification in `x-notifications`, by name: `params` must match its params. The core sends all of them except `client.focus`, which a client sends.",
        ),
    ] {
        let previous = defs.insert(
            name.into(),
            json!({ "description": description, "oneOf": union }),
        );
        assert!(previous.is_none(), "a protocol type is named {name}");
    }

    let version = format!("{}.{}", PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor);
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": format!("Kumikit protocol {version}"),
        "description": "Every message on a Kumikit client–core connection (JSON-RPC 2.0). Generated from crates/kumikit-protocol by `KUMIKIT_BLESS=1 cargo test -p kumikit-protocol`; do not edit. `x-methods` gives each request method's params and result, `x-notifications` each notification's params. See docs/spec/02-protocol.md.",
        "x-protocolVersion": version,
        "anyOf": [
            { "$ref": "#/$defs/RequestMessage" },
            { "$ref": "#/$defs/NotificationMessage" },
            { "$ref": "#/$defs/SuccessResponse" },
            { "$ref": "#/$defs/ErrorResponse" },
        ],
        "x-methods": c.methods,
        "x-notifications": c.notifications,
        "$defs": defs,
    })
}

fn render(schema: &Value) -> String {
    let mut text = serde_json::to_string_pretty(schema).unwrap();
    text.push('\n');
    text
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn generated_schema_is_current() {
    let expected = render(&generate());
    let path = repo().join(SCHEMA_FILE);
    if std::env::var_os("KUMIKIT_BLESS").is_some() {
        fs::write(&path, expected).unwrap();
        return;
    }
    // Normalize line endings so a Windows checkout with autocrlf compares equal.
    let actual = fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        actual == expected,
        "{SCHEMA_FILE} is out of date.\nRun `KUMIKIT_BLESS=1 cargo test -p kumikit-protocol` and commit the result."
    );
}

/// Compiles validators for parts of the schema, each with the whole document around it so
/// `#/$defs/…` references resolve.
struct Schema {
    root: Value,
    cache: BTreeMap<String, Validator>,
}

impl Schema {
    fn new() -> Self {
        Self {
            root: generate(),
            cache: BTreeMap::new(),
        }
    }

    /// A validator for the part of the document at `pointer` (empty for the root).
    fn at(&mut self, pointer: &str) -> &Validator {
        if !self.cache.contains_key(pointer) {
            let mut doc = self.root.clone();
            if !pointer.is_empty() {
                let part = self
                    .root
                    .pointer(pointer)
                    .unwrap_or_else(|| panic!("no {pointer} in the schema"))
                    .clone();
                let obj = doc.as_object_mut().unwrap();
                obj.remove("anyOf");
                obj.insert("allOf".into(), json!([part]));
            }
            let validator = jsonschema::validator_for(&doc)
                .unwrap_or_else(|e| panic!("the schema at {pointer:?} does not compile: {e}"));
            self.cache.insert(pointer.to_owned(), validator);
        }
        &self.cache[pointer]
    }

    /// Validation errors of `value` against the part at `pointer`, as one line.
    fn check(&mut self, pointer: &str, value: &Value) -> Result<(), String> {
        let errors: Vec<String> = self
            .at(pointer)
            .iter_errors(value)
            .map(|e| format!("{} at {}", e, e.instance_path()))
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(format!("{pointer:?}: {}", errors.join("; ")))
        }
    }
}

/// JSON Pointer escaping for a method name (`/` in plugin method names).
fn escape(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

fn fixtures(sub: &str) -> Vec<(String, Vec<Value>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(sub);
    let mut out: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .map(|p| {
            let stem = p.file_stem().unwrap().to_string_lossy().into_owned();
            let messages: Vec<Value> =
                serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
            (stem, messages)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[test]
fn every_method_fixture_is_valid_against_the_schema() {
    let mut schema = Schema::new();
    let mut failures = Vec::new();
    let mut checked = 0;
    for (method, messages) in fixtures("methods") {
        let at = format!("/x-methods/{}", escape(&method));
        for (i, msg) in messages.iter().enumerate() {
            // Every message is a valid wire message, and requests match their method's
            // params through the `RequestMessage` union.
            let mut outcome = schema.check("", msg);
            if outcome.is_ok() && msg.get("method").is_some() {
                outcome = schema.check("/$defs/RequestMessage", msg);
            }
            if outcome.is_ok() && msg.get("result").is_some() {
                outcome = schema.check(&format!("{at}/result"), &msg["result"]);
            }
            if outcome.is_ok() && msg.get("error").is_some() {
                outcome = schema.check("/$defs/ErrorResponse", msg);
            }
            if let Err(e) = outcome {
                failures.push(format!("{method}[{i}]: {e}"));
            }
            checked += 1;
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(checked > 100, "only {checked} method fixtures were checked");
}

#[test]
fn every_event_and_notification_fixture_is_valid_against_the_schema() {
    let mut schema = Schema::new();
    let mut failures = Vec::new();
    for sub in ["events", "notifications"] {
        for (name, messages) in fixtures(sub) {
            for (i, msg) in messages.iter().enumerate() {
                let outcome = schema
                    .check("", msg)
                    .and_then(|()| schema.check("/$defs/NotificationMessage", msg));
                if let Err(e) = outcome {
                    failures.push(format!("{sub}/{name}[{i}]: {e}"));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_schema_rejects_malformed_messages() {
    let mut schema = Schema::new();
    let rejected = [
        // Not JSON-RPC 2.0.
        json!({ "jsonrpc": "1.0", "id": 1, "method": "core.hello", "params": {} }),
        // A required param is missing.
        json!({ "jsonrpc": "2.0", "id": 1, "method": "thread.get", "params": {} }),
        // A param has the wrong type.
        json!({ "jsonrpc": "2.0", "id": 1, "method": "thread.get", "params": { "thread": 7 } }),
        // An unknown event kind.
        json!({ "jsonrpc": "2.0", "method": "events.event", "params": { "kind": "no.such.kind" } }),
        // An error without its stable code.
        json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32000, "message": "x", "data": {} } }),
    ];
    for msg in rejected {
        assert!(schema.check("", &msg).is_err(), "accepted {msg}");
    }
    // A result is checked against its method's result type.
    assert!(
        schema
            .check(
                "/x-methods/thread.list/result",
                &json!({ "threads": "none" })
            )
            .is_err()
    );
}

#[test]
fn every_method_and_notification_is_in_the_schema() {
    let root = generate();
    for name in methods::METHOD_NAMES {
        let m = &root["x-methods"][name];
        assert!(m["params"].is_object() && m["result"].is_object(), "{name}");
        assert!(
            !m["description"].as_str().unwrap_or_default().is_empty(),
            "{name} has no description"
        );
    }
    for name in methods::NOTIFICATION_NAMES {
        assert!(
            root["x-notifications"][name]["params"].is_object(),
            "{name}"
        );
    }
}
