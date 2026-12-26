// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Monthly Close Controls' MCP Bundle manifest validates against the vendored v0.3 schema.
//!
//! The schema is vendored under `tests/schemas`, so the check runs offline.

use std::fs;
use std::path::Path;

use jsonschema::Validator;
use serde_json::{Value, json};

fn read_json(relative: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(relative);
    let text = fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn validator() -> Validator {
    let schema = read_json("tools/xtask/tests/schemas/mcpb-manifest-v0.3.schema.json");
    jsonschema::validator_for(&schema).unwrap_or_else(|error| panic!("schema: {error}"))
}

fn manifest() -> Value {
    read_json("packages/monthly-close-control-plane/mcpb/manifest.json")
}

#[test]
fn the_bundle_manifest_matches_its_schema() {
    let errors: Vec<String> = validator()
        .iter_errors(&manifest())
        .map(|error| error.to_string())
        .collect();
    assert_eq!(errors, Vec::<String>::new());
}

#[test]
fn a_manifest_that_breaks_the_schema_is_refused() {
    let validator = validator();
    let mut wrong_version = manifest();
    wrong_version["manifest_version"] = json!("0.2");
    assert!(!validator.is_valid(&wrong_version), "a wrong manifest version");
    let mut missing = manifest();
    missing.as_object_mut().unwrap().remove("description");
    assert!(!validator.is_valid(&missing), "a missing required key");
    let mut unknown = manifest();
    unknown["unknownKey"] = json!(1);
    assert!(!validator.is_valid(&unknown), "an unknown key");
}
