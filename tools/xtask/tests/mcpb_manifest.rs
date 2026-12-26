// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Monthly Close Controls' MCP Bundle manifest validates against the vendored v0.3 schema.
//!
//! The schema is vendored under `tests/schemas`, so the check runs offline without
//! pulling a full JSON Schema crate into every PR build of `xtask`.

use std::fs;
use std::path::Path;

use regex::RegexBuilder;
use serde_json::{Map, Value, json};

const KNOWN_KEYWORDS: &[&str] = &[
    "$ref",
    "$schema",
    "additionalProperties",
    "anyOf",
    "const",
    "description",
    "enum",
    "format",
    "items",
    "minLength",
    "pattern",
    "properties",
    "required",
    "type",
];

fn read_json(relative: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(relative);
    let text = fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn type_matches(kind: &str, value: &Value) -> bool {
    match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "number" => value.is_number(),
        other => panic!("unsupported schema type: {other}"),
    }
}

fn format_ok(format: &str, text: &str) -> bool {
    match format {
        "uri" => {
            let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://"));
            rest.is_some_and(|body| !body.is_empty() && !body.chars().any(char::is_whitespace))
        }
        "email" => {
            let Some((local, domain)) = text.split_once('@') else {
                return false;
            };
            !local.is_empty()
                && !domain.is_empty()
                && !text.chars().any(char::is_whitespace)
                && domain.split('.').all(|part| !part.is_empty())
                && domain.contains('.')
                && !domain.contains('@')
        }
        other => panic!("unsupported schema format: {other}"),
    }
}

fn compile_ascii_regex(pattern: &str) -> regex::Regex {
    RegexBuilder::new(pattern)
        .unicode(false)
        .build()
        .unwrap_or_else(|e| panic!("pattern {pattern}: {e}"))
}

fn check_schema_tree(root: &Value, node: &Value, at: &str) {
    let map = node.as_object().expect("schema node must be an object");
    for key in map.keys() {
        assert!(
            KNOWN_KEYWORDS.contains(&key.as_str()),
            "unsupported schema keyword '{key}' at {at}"
        );
    }
    if let Some(target) = map.get("$ref").and_then(Value::as_str) {
        let ptr = target.strip_prefix('#').expect("local JSON pointer $ref");
        assert!(root.pointer(ptr).is_some(), "unresolved $ref {target} at {at}");
    }
    if let Some(kind) = map.get("type").and_then(Value::as_str) {
        assert!(
            ["object", "array", "string", "boolean", "number"].contains(&kind),
            "unsupported schema type '{kind}' at {at}"
        );
    }
    if let Some(fmt) = map.get("format").and_then(Value::as_str) {
        assert!(
            ["uri", "email"].contains(&fmt),
            "unsupported schema format '{fmt}' at {at}"
        );
    }
    if let Some(pat) = map.get("pattern").and_then(Value::as_str) {
        let _ = compile_ascii_regex(pat);
    }
    if let Some(props) = map.get("properties").and_then(Value::as_object) {
        for (name, sub) in props {
            check_schema_tree(root, sub, &format!("{at}/properties/{name}"));
        }
    }
    if let Some(sub) = map.get("additionalProperties").filter(|v| v.is_object()) {
        check_schema_tree(root, sub, &format!("{at}/additionalProperties"));
    }
    if let Some(sub) = map.get("items") {
        check_schema_tree(root, sub, &format!("{at}/items"));
    }
    if let Some(branches) = map.get("anyOf").and_then(Value::as_array) {
        for (idx, sub) in branches.iter().enumerate() {
            check_schema_tree(root, sub, &format!("{at}/anyOf/{idx}"));
        }
    }
}

fn check_string(schema: &Map<String, Value>, text: &str, at: &str, errors: &mut Vec<String>) {
    if let Some(min) = schema.get("minLength").and_then(Value::as_u64)
        && (text.chars().count() as u64) < min
    {
        errors.push(format!("{at}: shorter than minLength {min}"));
    }
    if let Some(pat) = schema.get("pattern").and_then(Value::as_str)
        && !compile_ascii_regex(pat).is_match(text)
    {
        errors.push(format!("{at}: does not match pattern {pat}"));
    }
    if let Some(fmt) = schema.get("format").and_then(Value::as_str)
        && !format_ok(fmt, text)
    {
        errors.push(format!("{at}: invalid {fmt} format: {text}"));
    }
}

fn check_object(
    root: &Value,
    schema: &Map<String, Value>,
    obj: &Map<String, Value>,
    at: &str,
    errors: &mut Vec<String>,
) {
    if let Some(reqs) = schema.get("required").and_then(Value::as_array) {
        for req in reqs.iter().filter_map(Value::as_str) {
            if !obj.contains_key(req) {
                errors.push(format!("{at}: missing required property '{req}'"));
            }
        }
    }
    let props = schema.get("properties").and_then(Value::as_object);
    let additional = schema.get("additionalProperties");
    for (key, child) in obj {
        let path = format!("{at}/{key}");
        if let Some(sub) = props.and_then(|map| map.get(key)) {
            validate_node(root, sub, child, &path, errors);
        } else if additional == Some(&Value::Bool(false)) {
            errors.push(format!("{path}: additional property not allowed"));
        } else if let Some(sub) = additional.filter(|v| v.is_object()) {
            validate_node(root, sub, child, &path, errors);
        }
    }
}

fn check_any_of(root: &Value, map: &Map<String, Value>, value: &Value, at: &str, errors: &mut Vec<String>) {
    if let Some(branches) = map.get("anyOf").and_then(Value::as_array)
        && !branches.iter().any(|sub| {
            let mut branch_errors = Vec::new();
            validate_node(root, sub, value, at, &mut branch_errors);
            branch_errors.is_empty()
        })
    {
        errors.push(format!("{at}: matches no anyOf branch"));
    }
}

fn validate_node(root: &Value, schema: &Value, value: &Value, at: &str, errors: &mut Vec<String>) {
    let map = schema.as_object().expect("schema node must be an object");
    if let Some(target) = map.get("$ref").and_then(Value::as_str) {
        let ptr = target.strip_prefix('#').expect("local JSON pointer $ref");
        let resolved = root.pointer(ptr).unwrap_or_else(|| panic!("unresolved $ref {target}"));
        validate_node(root, resolved, value, at, errors);
    }
    if let Some(kind) = map.get("type").and_then(Value::as_str)
        && !type_matches(kind, value)
    {
        errors.push(format!("{at}: expected {kind}"));
        return;
    }
    if let Some(expected) = map.get("const")
        && value != expected
    {
        errors.push(format!("{at}: expected {expected}"));
    }
    if let Some(allowed) = map.get("enum").and_then(Value::as_array)
        && !allowed.contains(value)
    {
        errors.push(format!("{at}: value not in enum"));
    }
    check_any_of(root, map, value, at, errors);
    if let Some(text) = value.as_str() {
        check_string(map, text, at, errors);
    }
    if let Some(obj) = value.as_object() {
        check_object(root, map, obj, at, errors);
    }
    if let Some(items) = value.as_array()
        && let Some(item_schema) = map.get("items")
    {
        for (idx, item) in items.iter().enumerate() {
            validate_node(root, item_schema, item, &format!("{at}/{idx}"), errors);
        }
    }
}

fn validate(schema: &Value, instance: &Value) -> Vec<String> {
    check_schema_tree(schema, schema, "#");
    let mut errors = Vec::new();
    validate_node(schema, schema, instance, "", &mut errors);
    errors
}

fn schema() -> Value {
    read_json("tools/xtask/tests/schemas/mcpb-manifest-v0.3.schema.json")
}

fn manifest() -> Value {
    read_json("packages/monthly-close-control-plane/mcpb/manifest.json")
}

#[test]
fn the_bundle_manifest_matches_its_schema() {
    assert_eq!(validate(&schema(), &manifest()), Vec::<String>::new());
}

#[test]
fn a_manifest_that_breaks_the_schema_is_refused() {
    let schema = schema();
    type Mutator = fn(&mut Value);
    let cases: [(&str, Mutator); 9] = [
        ("wrong manifest version", |m: &mut Value| {
            m["manifest_version"] = json!("0.2");
        }),
        ("missing required key", |m: &mut Value| {
            m.as_object_mut().expect("manifest root object").remove("description");
        }),
        ("unknown top-level key", |m: &mut Value| {
            m["unknownKey"] = json!(1);
        }),
        ("invalid server type enum", |m: &mut Value| {
            m["server"]["type"] = json!("ruby");
        }),
        ("bad uri format", |m: &mut Value| {
            m["homepage"] = json!("https://");
        }),
        ("bad email format", |m: &mut Value| {
            m["author"]["email"] = json!("a@.b");
        }),
        ("bad icon size pattern and empty theme", |m: &mut Value| {
            m["icons"] = json!([{"src": "a.png", "size": "big", "theme": ""}]);
        }),
        ("bad user_config default anyOf", |m: &mut Value| {
            m["user_config"]["client_folder"]["default"] = json!({"nested": true});
        }),
        ("bad $ref platform_overrides command type", |m: &mut Value| {
            m["server"]["mcp_config"]["platform_overrides"]["win32"]["command"] = json!(42);
        }),
    ];
    for (label, mutate) in cases {
        let mut candidate = manifest();
        mutate(&mut candidate);
        assert!(!validate(&schema, &candidate).is_empty(), "{label}");
    }
}

#[test]
#[should_panic(expected = "unsupported schema keyword")]
fn unsupported_keyword_in_unused_schema_branch_fails_closed() {
    let mut candidate = schema();
    candidate["properties"]["icons"]["maxItems"] = json!(5);
    let _ = validate(&candidate, &manifest());
}
