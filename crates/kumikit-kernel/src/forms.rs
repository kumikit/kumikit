//! JSON Schema forms for approvals and confirmations (ADR 0052 §7).
//!
//! A form is a small, fixed JSON Schema subset so every accepted form can be drawn by
//! the UI kernel without plugin code. Pure validation and ADR 0047 question mapping.

use std::collections::{HashMap, HashSet};

use kumikit_protocol::model::{Decision, Question, QuestionAnswer};
use serde_json::{Map, Value, json};

use crate::error::{KernelError, KernelResult};

/// Maximum number of fields in one form (ADR 0047 / ADR 0052 §7).
pub const MAX_FIELDS: usize = 8;
/// Maximum number of options in one choice field.
pub const MAX_OPTIONS: usize = 16;
/// Maximum byte length of any text (field name, title, description, option value, answer).
pub const MAX_TEXT: usize = 4096;

fn invalid(msg: impl Into<String>) -> KernelError {
    KernelError::InvalidParams(msg.into())
}

fn check_text(what: &str, value: &str) -> KernelResult<()> {
    if value.len() > MAX_TEXT {
        return Err(invalid(format!("{what} is longer than {MAX_TEXT} bytes")));
    }
    Ok(())
}

fn check_non_empty(what: &str, value: &str) -> KernelResult<()> {
    if value.trim().is_empty() {
        return Err(invalid(format!("{what} is empty")));
    }
    check_text(what, value)
}

#[derive(Debug, Clone)]
enum FieldKind {
    Text {
        max_length: usize,
    },
    SingleChoice {
        options: Vec<String>,
        allow_other: bool,
    },
    MultiChoice {
        options: Vec<String>,
        allow_other: bool,
    },
    Boolean,
}

#[derive(Debug, Clone)]
struct ParsedField {
    kind: FieldKind,
    required: bool,
}

fn parse_one_of(field_name: &str, value: &Value) -> KernelResult<Vec<String>> {
    let arr = value
        .as_array()
        .ok_or_else(|| invalid(format!("field `{field_name}` oneOf must be an array")))?;
    if arr.len() > MAX_OPTIONS {
        return Err(invalid(format!(
            "field `{field_name}` has more than {MAX_OPTIONS} options"
        )));
    }
    let mut seen = HashSet::new();
    let mut options = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item
            .as_object()
            .ok_or_else(|| invalid(format!("option in field `{field_name}` must be an object")))?;
        for k in obj.keys() {
            if k != "const" && k != "description" {
                return Err(invalid(format!(
                    "unsupported keyword `{k}` in option of field `{field_name}`"
                )));
            }
        }
        let label = obj.get("const").and_then(Value::as_str).ok_or_else(|| {
            invalid(format!(
                "option in field `{field_name}` needs string `const`"
            ))
        })?;
        check_non_empty("an option value", label)?;
        if !seen.insert(label.to_owned()) {
            return Err(invalid(format!(
                "option `{label}` is repeated in field `{field_name}`"
            )));
        }
        if let Some(desc) = obj.get("description") {
            let s = desc.as_str().ok_or_else(|| {
                invalid(format!(
                    "option description in field `{field_name}` must be a string"
                ))
            })?;
            check_text("an option description", s)?;
        }
        options.push(label.to_owned());
    }
    Ok(options)
}

fn parse_form(schema: &Value) -> KernelResult<HashMap<String, ParsedField>> {
    let obj = schema
        .as_object()
        .ok_or_else(|| invalid("form must be a JSON object"))?;

    for k in obj.keys() {
        if !matches!(
            k.as_str(),
            "type" | "properties" | "required" | "description"
        ) {
            return Err(invalid(format!("unsupported form keyword `{k}`")));
        }
    }

    if obj.get("type").and_then(Value::as_str) != Some("object") {
        return Err(invalid("form must have `\"type\": \"object\"`"));
    }

    if let Some(desc) = obj.get("description") {
        let s = desc
            .as_str()
            .ok_or_else(|| invalid("form `description` must be a string"))?;
        check_text("form description", s)?;
    }

    let props = obj
        .get("properties")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("form must have a `properties` object"))?;

    if props.is_empty() {
        return Err(invalid("form must declare at least one field"));
    }
    if props.len() > MAX_FIELDS {
        return Err(invalid(format!("form has at most {MAX_FIELDS} fields")));
    }

    let required_set: HashSet<String> = match obj.get("required") {
        None => props.keys().cloned().collect(),
        Some(v) => {
            let arr = v
                .as_array()
                .ok_or_else(|| invalid("form `required` must be an array of field names"))?;
            let mut set = HashSet::new();
            for item in arr {
                let name = item
                    .as_str()
                    .ok_or_else(|| invalid("form `required` entries must be strings"))?;
                if !props.contains_key(name) {
                    return Err(invalid(format!(
                        "required field `{name}` is not in `properties`"
                    )));
                }
                if !set.insert(name.to_owned()) {
                    return Err(invalid(format!(
                        "required field `{name}` is listed more than once"
                    )));
                }
            }
            set
        }
    };

    let mut fields = HashMap::with_capacity(props.len());
    for (name, field_val) in props {
        check_non_empty("a field name", name)?;
        let fobj = field_val
            .as_object()
            .ok_or_else(|| invalid(format!("field `{name}` schema must be an object")))?;

        if let Some(title) = fobj.get("title") {
            let s = title
                .as_str()
                .ok_or_else(|| invalid(format!("field `{name}` title must be a string")))?;
            check_text("a field title", s)?;
        }
        if let Some(desc) = fobj.get("description") {
            let s = desc
                .as_str()
                .ok_or_else(|| invalid(format!("field `{name}` description must be a string")))?;
            check_text("a field description", s)?;
        }

        let ty = fobj
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid(format!("field `{name}` needs a `type`")))?;

        let kind = match ty {
            "string" => {
                if let Some(one_of) = fobj.get("oneOf") {
                    for k in fobj.keys() {
                        if !matches!(
                            k.as_str(),
                            "type" | "oneOf" | "title" | "description" | "default" | "x-other"
                        ) {
                            return Err(invalid(format!(
                                "unsupported keyword `{k}` on single-choice field `{name}`"
                            )));
                        }
                    }
                    let allow_other = match fobj.get("x-other") {
                        None => false,
                        Some(v) => v.as_bool().ok_or_else(|| {
                            invalid(format!("field `{name}` x-other must be a boolean"))
                        })?,
                    };
                    let options = parse_one_of(name, one_of)?;
                    if options.is_empty() && !allow_other {
                        return Err(invalid(format!(
                            "field `{name}` needs at least one option or x-other"
                        )));
                    }
                    if let Some(def) = fobj.get("default") {
                        let s = def.as_str().ok_or_else(|| {
                            invalid(format!("field `{name}` default must be a string"))
                        })?;
                        check_non_empty("a default value", s)?;
                        if !allow_other && !options.iter().any(|o| o == s) {
                            return Err(invalid(format!(
                                "field `{name}` default `{s}` is not one of its options"
                            )));
                        }
                    }
                    FieldKind::SingleChoice {
                        options,
                        allow_other,
                    }
                } else {
                    for k in fobj.keys() {
                        if !matches!(
                            k.as_str(),
                            "type" | "maxLength" | "title" | "description" | "default"
                        ) {
                            return Err(invalid(format!(
                                "unsupported keyword `{k}` on text field `{name}`"
                            )));
                        }
                    }
                    let max_length = match fobj.get("maxLength") {
                        None => MAX_TEXT,
                        Some(v) => {
                            let n = v.as_u64().ok_or_else(|| {
                                invalid(format!(
                                    "field `{name}` maxLength must be a positive integer"
                                ))
                            })?;
                            if n == 0 || n > MAX_TEXT as u64 {
                                return Err(invalid(format!(
                                    "field `{name}` maxLength must be between 1 and {MAX_TEXT}"
                                )));
                            }
                            n as usize
                        }
                    };
                    if let Some(def) = fobj.get("default") {
                        let s = def.as_str().ok_or_else(|| {
                            invalid(format!("field `{name}` default must be a string"))
                        })?;
                        if s.len() > max_length {
                            return Err(invalid(format!(
                                "field `{name}` default exceeds maxLength {max_length}"
                            )));
                        }
                    }
                    FieldKind::Text { max_length }
                }
            }
            "array" => {
                for k in fobj.keys() {
                    if !matches!(
                        k.as_str(),
                        "type"
                            | "uniqueItems"
                            | "items"
                            | "title"
                            | "description"
                            | "default"
                            | "x-other"
                    ) {
                        return Err(invalid(format!(
                            "unsupported keyword `{k}` on multi-choice field `{name}`"
                        )));
                    }
                }
                if fobj.get("uniqueItems").and_then(Value::as_bool) != Some(true) {
                    return Err(invalid(format!(
                        "multi-choice field `{name}` must set `\"uniqueItems\": true`"
                    )));
                }
                let items = fobj
                    .get("items")
                    .and_then(Value::as_object)
                    .ok_or_else(|| invalid(format!("field `{name}` needs an `items` object")))?;
                for k in items.keys() {
                    if k != "oneOf" {
                        return Err(invalid(format!(
                            "unsupported keyword `{k}` in `items` of field `{name}`"
                        )));
                    }
                }
                let one_of = items
                    .get("oneOf")
                    .ok_or_else(|| invalid(format!("field `{name}` items needs `oneOf`")))?;
                let allow_other = match fobj.get("x-other") {
                    None => false,
                    Some(v) => v.as_bool().ok_or_else(|| {
                        invalid(format!("field `{name}` x-other must be a boolean"))
                    })?,
                };
                let options = parse_one_of(name, one_of)?;
                if options.is_empty() && !allow_other {
                    return Err(invalid(format!(
                        "field `{name}` needs at least one option or x-other"
                    )));
                }
                if let Some(def) = fobj.get("default") {
                    validate_multi_value(name, def, &options, allow_other, false)?;
                }
                FieldKind::MultiChoice {
                    options,
                    allow_other,
                }
            }
            "boolean" => {
                for k in fobj.keys() {
                    if !matches!(k.as_str(), "type" | "title" | "description" | "default") {
                        return Err(invalid(format!(
                            "unsupported keyword `{k}` on boolean field `{name}`"
                        )));
                    }
                }
                if let Some(def) = fobj.get("default")
                    && !def.is_boolean()
                {
                    return Err(invalid(format!("field `{name}` default must be a boolean")));
                }
                FieldKind::Boolean
            }
            other => {
                return Err(invalid(format!(
                    "unsupported field type `{other}` on field `{name}`"
                )));
            }
        };

        fields.insert(
            name.clone(),
            ParsedField {
                kind,
                required: required_set.contains(name),
            },
        );
    }

    Ok(fields)
}

fn validate_multi_value(
    field_name: &str,
    value: &Value,
    options: &[String],
    allow_other: bool,
    required: bool,
) -> KernelResult<()> {
    let arr = value
        .as_array()
        .ok_or_else(|| invalid(format!("field `{field_name}` expects an array of strings")))?;
    if required && arr.is_empty() {
        return Err(invalid(format!("field `{field_name}` has no answer")));
    }
    let mut seen = HashSet::new();
    let mut written = 0usize;
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| invalid(format!("field `{field_name}` values must be strings")))?;
        check_non_empty("an answer", s)?;
        if !seen.insert(s) {
            return Err(invalid(format!(
                "duplicate value `{s}` in field `{field_name}`"
            )));
        }
        if !options.iter().any(|o| o == s) {
            if !allow_other {
                return Err(invalid(format!(
                    "`{s}` is not one of the options of field `{field_name}`"
                )));
            }
            written += 1;
        }
    }
    if written > 1 {
        return Err(invalid(format!(
            "field `{field_name}` takes at most one written answer"
        )));
    }
    Ok(())
}

/// Validates a JSON Schema form against the ADR 0052 §7 subset and bounds.
pub fn check_form(schema: &Value) -> KernelResult<()> {
    parse_form(schema).map(|_| ())
}

/// Validates submitted form `values` against `schema` and returns the validated map.
pub fn check_values(schema: &Value, values: &Value) -> KernelResult<Map<String, Value>> {
    let fields = parse_form(schema)?;
    let obj = values
        .as_object()
        .ok_or_else(|| invalid("form values must be a JSON object"))?;

    for key in obj.keys() {
        if !fields.contains_key(key) {
            return Err(invalid(format!("unknown form field `{key}`")));
        }
    }

    for (name, field) in &fields {
        let Some(val) = obj.get(name) else {
            if field.required {
                return Err(invalid(format!("required field `{name}` is missing")));
            }
            continue;
        };
        match &field.kind {
            FieldKind::Text { max_length } => {
                let s = val
                    .as_str()
                    .ok_or_else(|| invalid(format!("field `{name}` expects a string")))?;
                if field.required && s.trim().is_empty() {
                    return Err(invalid(format!("field `{name}` is empty")));
                }
                if s.len() > *max_length {
                    return Err(invalid(format!(
                        "field `{name}` is longer than {max_length} bytes"
                    )));
                }
            }
            FieldKind::SingleChoice {
                options,
                allow_other,
            } => {
                let s = val
                    .as_str()
                    .ok_or_else(|| invalid(format!("field `{name}` expects a string")))?;
                check_non_empty("an answer", s)?;
                if !options.iter().any(|o| o == s) && !allow_other {
                    return Err(invalid(format!(
                        "`{s}` is not one of the options of field `{name}`"
                    )));
                }
            }
            FieldKind::MultiChoice {
                options,
                allow_other,
            } => {
                validate_multi_value(name, val, options, *allow_other, field.required)?;
            }
            FieldKind::Boolean => {
                if !val.is_boolean() {
                    return Err(invalid(format!("field `{name}` expects a boolean")));
                }
            }
        }
    }

    Ok(obj.clone())
}

/// Validates a response to an approval that may carry a form (ADR 0052 §7).
pub fn check_approval_values(
    form: Option<&Value>,
    decision: Decision,
    values: Option<Value>,
) -> KernelResult<Option<Value>> {
    let Some(schema) = form else {
        if values.is_some() {
            return Err(invalid("this approval has no form to answer"));
        }
        return Ok(None);
    };
    match decision {
        Decision::AllowAlways => Err(invalid(
            "a form approval cannot be answered with allow_always",
        )),
        Decision::Deny => {
            if values.is_some() {
                return Err(invalid("a declined approval takes no values"));
            }
            Ok(None)
        }
        Decision::Allow => {
            let v = values.ok_or_else(|| invalid("answer the form to allow"))?;
            let map = check_values(schema, &v)?;
            Ok(Some(Value::Object(map)))
        }
    }
}

/// Validates a response to a confirmation dialog that may carry a form (ADR 0052 §7).
pub fn check_confirm_values(
    form: Option<&Value>,
    confirmed: bool,
    values: Option<Value>,
) -> KernelResult<Option<Value>> {
    let Some(schema) = form else {
        if values.is_some() {
            return Err(invalid("this confirmation has no form"));
        }
        return Ok(None);
    };
    if !confirmed {
        if values.is_some() {
            return Err(invalid("a declined confirmation takes no values"));
        }
        return Ok(None);
    }
    let v = values.ok_or_else(|| invalid("answer the form to confirm"))?;
    let map = check_values(schema, &v)?;
    Ok(Some(Value::Object(map)))
}

/// Maps ADR 0047 `Question` records 1-to-1 into an ADR 0052 §7 JSON Schema form.
/// Returns `None` when `questions` is empty.
pub fn questions_to_form(questions: &[Question]) -> Option<Value> {
    if questions.is_empty() {
        return None;
    }
    let mut properties = Map::new();
    let mut required = Vec::with_capacity(questions.len());
    for q in questions {
        required.push(Value::String(q.id.clone()));
        let mut field = Map::new();
        if let Some(header) = &q.header {
            field.insert("title".into(), Value::String(header.clone()));
        }
        field.insert("description".into(), Value::String(q.question.clone()));
        let one_of: Vec<Value> = q
            .options
            .iter()
            .map(|o| {
                let mut entry = Map::new();
                entry.insert("const".into(), Value::String(o.label.clone()));
                if let Some(desc) = &o.description {
                    entry.insert("description".into(), Value::String(desc.clone()));
                }
                Value::Object(entry)
            })
            .collect();
        if q.options.is_empty() && !q.multi_select {
            field.insert("type".into(), Value::String("string".into()));
        } else if q.multi_select {
            field.insert("type".into(), Value::String("array".into()));
            field.insert("uniqueItems".into(), Value::Bool(true));
            field.insert("items".into(), json!({ "oneOf": one_of }));
            if q.allow_other {
                field.insert("x-other".into(), Value::Bool(true));
            }
        } else {
            field.insert("type".into(), Value::String("string".into()));
            field.insert("oneOf".into(), Value::Array(one_of));
            if q.allow_other {
                field.insert("x-other".into(), Value::Bool(true));
            }
        }
        properties.insert(q.id.clone(), Value::Object(field));
    }
    Some(json!({
        "type": "object",
        "properties": Value::Object(properties),
        "required": required,
    }))
}

/// Converts submitted form `values` back into ADR 0047 `QuestionAnswer` records.
pub fn values_to_answers(
    questions: &[Question],
    values: &Value,
) -> KernelResult<Vec<QuestionAnswer>> {
    let obj = values
        .as_object()
        .ok_or_else(|| invalid("form values must be a JSON object"))?;
    let mut out = Vec::with_capacity(questions.len());
    for q in questions {
        let Some(v) = obj.get(&q.id) else {
            return Err(invalid(format!("question {} is not answered", q.id)));
        };
        let vals = if q.multi_select {
            v.as_array()
                .ok_or_else(|| invalid(format!("question {} expects an array", q.id)))?
                .iter()
                .map(|x| {
                    x.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| invalid(format!("question {} values must be strings", q.id)))
                })
                .collect::<KernelResult<Vec<_>>>()?
        } else {
            let s = v
                .as_str()
                .ok_or_else(|| invalid(format!("question {} expects a string", q.id)))?;
            vec![s.to_owned()]
        };
        out.push(QuestionAnswer {
            question: q.id.clone(),
            values: vals,
        });
    }
    Ok(out)
}

/// Converts ADR 0047 `QuestionAnswer` records into an ADR 0052 §7 form `values` object.
pub fn answers_to_values(questions: &[Question], answers: &[QuestionAnswer]) -> Value {
    let mut map = Map::new();
    for a in answers {
        let multi = questions
            .iter()
            .find(|q| q.id == a.question)
            .is_some_and(|q| q.multi_select);
        if multi {
            map.insert(
                a.question.clone(),
                Value::Array(a.values.iter().cloned().map(Value::String).collect()),
            );
        } else if let Some(first) = a.values.first() {
            map.insert(a.question.clone(), Value::String(first.clone()));
        }
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumikit_protocol::model::QuestionOption;

    #[test]
    fn valid_forms_and_values_pass() {
        let form = json!({
            "type": "object",
            "description": "Configure the deployment.",
            "properties": {
                "env": {
                    "type": "string",
                    "title": "Environment",
                    "oneOf": [
                        { "const": "staging", "description": "Pre-prod" },
                        { "const": "prod" }
                    ],
                    "x-other": true
                },
                "features": {
                    "type": "array",
                    "uniqueItems": true,
                    "items": {
                        "oneOf": [
                            { "const": "metrics" },
                            { "const": "tracing" }
                        ]
                    },
                    "x-other": true
                },
                "note": {
                    "type": "string",
                    "maxLength": 100
                },
                "dryRun": {
                    "type": "boolean",
                    "default": false
                }
            },
            "required": ["env", "features", "dryRun"]
        });
        check_form(&form).unwrap();

        let vals = json!({
            "env": "custom-env",
            "features": ["metrics", "custom-feat"],
            "dryRun": true
        });
        check_values(&form, &vals).unwrap();
    }

    #[test]
    fn unsupported_keywords_nesting_ref_and_bounds_are_refused() {
        let bad_forms = [
            // Missing type: object
            json!({ "properties": { "a": { "type": "string" } } }),
            // Empty properties
            json!({ "type": "object", "properties": {} }),
            // $ref refused
            json!({ "type": "object", "$ref": "#/defs/x", "properties": { "a": { "type": "string" } } }),
            // Nested object refused
            json!({ "type": "object", "properties": { "a": { "type": "object", "properties": {} } } }),
            // Unknown top-level keyword
            json!({ "type": "object", "additionalProperties": false, "properties": { "a": { "type": "string" } } }),
            // Unknown field keyword
            json!({ "type": "object", "properties": { "a": { "type": "string", "pattern": "^x$" } } }),
            // Choice without options and without x-other
            json!({ "type": "object", "properties": { "a": { "type": "string", "oneOf": [] } } }),
            // Duplicate option values
            json!({ "type": "object", "properties": { "a": { "type": "string", "oneOf": [{ "const": "x" }, { "const": "x" }] } } }),
            // Multi-choice missing uniqueItems: true
            json!({ "type": "object", "properties": { "a": { "type": "array", "items": { "oneOf": [{ "const": "x" }] } } } }),
            // Text over 4096 bytes
            json!({ "type": "object", "description": "a".repeat(MAX_TEXT + 1), "properties": { "a": { "type": "string" } } }),
        ];
        for (i, f) in bad_forms.iter().enumerate() {
            assert!(check_form(f).is_err(), "case {i} should fail");
        }

        // More than 8 fields
        let mut too_many = Map::new();
        for i in 0..=MAX_FIELDS {
            too_many.insert(format!("f{i}"), json!({ "type": "string" }));
        }
        assert!(check_form(&json!({ "type": "object", "properties": too_many })).is_err());

        // More than 16 options
        let opts: Vec<Value> = (0..=MAX_OPTIONS)
            .map(|i| json!({ "const": format!("o{i}") }))
            .collect();
        assert!(
            check_form(&json!({
                "type": "object",
                "properties": { "a": { "type": "string", "oneOf": opts } }
            }))
            .is_err()
        );
    }

    #[test]
    fn answer_validation_enforces_required_options_and_written_cap() {
        let form = json!({
            "type": "object",
            "properties": {
                "pick": {
                    "type": "string",
                    "oneOf": [{ "const": "A" }, { "const": "B" }]
                },
                "multi": {
                    "type": "array",
                    "uniqueItems": true,
                    "items": { "oneOf": [{ "const": "X" }, { "const": "Y" }] },
                    "x-other": true
                }
            }
        });
        // Omitted `required` defaults to all properties.
        assert!(check_values(&form, &json!({ "pick": "A" })).is_err());
        // Unknown option when x-other is absent.
        assert!(check_values(&form, &json!({ "pick": "C", "multi": ["X"] })).is_err());
        // Two written answers in multi-choice refused.
        assert!(
            check_values(
                &form,
                &json!({ "pick": "A", "multi": ["custom1", "custom2"] })
            )
            .is_err()
        );
        // One written answer in multi-choice allowed.
        check_values(&form, &json!({ "pick": "A", "multi": ["X", "custom1"] })).unwrap();
        // Approval allow_always refused with form.
        assert!(
            check_approval_values(
                Some(&form),
                Decision::AllowAlways,
                Some(json!({ "pick": "A", "multi": ["X"] })),
            )
            .is_err()
        );
        // Deny takes no values.
        assert_eq!(
            check_approval_values(Some(&form), Decision::Deny, None).unwrap(),
            None
        );
        assert!(check_approval_values(Some(&form), Decision::Deny, Some(json!({}))).is_err());
    }

    #[test]
    fn adr_0047_questions_map_one_to_one_to_form() {
        let questions = vec![
            Question {
                id: "auth".into(),
                header: Some("Auth".into()),
                question: "How to authenticate?".into(),
                options: vec![
                    QuestionOption {
                        label: "OAuth".into(),
                        description: Some("PKCE".into()),
                    },
                    QuestionOption {
                        label: "API Key".into(),
                        description: None,
                    },
                ],
                multi_select: false,
                allow_other: true,
            },
            Question {
                id: "os".into(),
                header: None,
                question: "Which OSes?".into(),
                options: vec![
                    QuestionOption {
                        label: "Linux".into(),
                        description: None,
                    },
                    QuestionOption {
                        label: "macOS".into(),
                        description: None,
                    },
                ],
                multi_select: true,
                allow_other: false,
            },
            Question {
                id: "notes".into(),
                header: Some("Notes".into()),
                question: "Anything else?".into(),
                options: vec![],
                multi_select: false,
                allow_other: true,
            },
        ];

        let form = questions_to_form(&questions).unwrap();
        check_form(&form).unwrap();

        let vals = json!({
            "auth": "OAuth",
            "os": ["Linux", "macOS"],
            "notes": "Keep it simple"
        });
        check_values(&form, &vals).unwrap();
        let answers = values_to_answers(&questions, &vals).unwrap();
        crate::questions::check_answers(&questions, Decision::Allow, Some(answers.clone()))
            .unwrap();
        assert_eq!(answers_to_values(&questions, &answers), vals);
    }
}
