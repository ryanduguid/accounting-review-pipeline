// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Every PBIP document validates against the Microsoft schema its `$schema` names.
//!
//! The schemas are vendored under `tests/schemas`, so the check runs offline and a
//! reference outside that copy is refused rather than fetched.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use common::*;
use jsonschema::{Retrieve, Uri, Validator};
use serde_json::{Value, json};

const PREFIX: &str = "https://developer.microsoft.com/json-schemas/fabric/";

/// The vendored schema at `uri`, or why it cannot be served.
fn vendored(uri: &str) -> Result<Value, String> {
    let relative = uri.strip_prefix(PREFIX).ok_or_else(|| format!("not vendored: {uri}"))?;
    let path = app().join("tests/schemas/fabric").join(relative);
    let text = fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

/// Serves `$ref` targets from the vendored copy only.
struct Vendored;

impl Retrieve for Vendored {
    fn retrieve(&self, uri: &Uri<String>) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        Ok(vendored(uri.as_str())?)
    }
}

fn validator(uri: &str) -> Validator {
    let schema = vendored(uri).unwrap_or_else(|error| panic!("{error}"));
    jsonschema::options()
        .with_retriever(Vendored)
        .build(&schema)
        .unwrap_or_else(|error| panic!("{uri}: {error}"))
}

/// The one project document that is not a Power BI item and so names no schema: the report theme.
const THEME: &str = "StaticResources/RegisteredResources/AccountingReview.json";

/// Files under `roots` (a root may be a file) that hold a Power BI JSON document.
fn document_paths(roots: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    let mut pending = roots.to_vec();
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            let entries = fs::read_dir(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            for entry in entries {
                pending.push(entry.map_err(|error| format!("{}: {error}", path.display()))?.path());
            }
        } else if path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
            [".json", ".pbip", ".pbir", ".pbism", ".platform"]
                .iter()
                .any(|ext| name.ends_with(ext))
        }) {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

/// Each JSON document under `roots` with its parsed text. A file that does not parse or names no
/// `$schema` is an error naming it, except the theme.
fn schema_documents(roots: &[PathBuf]) -> Result<Vec<(PathBuf, Value)>, String> {
    let mut documents = Vec::new();
    for path in document_paths(roots)? {
        let text = fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let document: Value = serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        if document.get("$schema").and_then(Value::as_str).is_some() {
            documents.push((path, document));
        } else if !path.ends_with(THEME) {
            return Err(format!("{}: no `$schema` string", path.display()));
        }
    }
    Ok(documents)
}

fn project_roots() -> Vec<PathBuf> {
    vec![app().join(format!("{NAME}.pbip")), report(), model()]
}

#[test]
fn every_pbip_document_matches_its_schema() {
    let documents = schema_documents(&project_roots()).unwrap_or_else(|error| panic!("{error}"));
    // The project, report, pages and 2 files for each visual all carry a `$schema`. Only the theme
    // is exempt, so a new or changed document moves this count on purpose.
    assert_eq!(documents.len(), 131, "schema documents found");
    assert!(report().join(THEME).is_file(), "the theme exemption is stale");
    let mut validators = BTreeMap::new();
    let mut failures = Vec::new();
    for (path, document) in &documents {
        let uri = document["$schema"].as_str().unwrap();
        let validator = validators.entry(uri.to_owned()).or_insert_with(|| validator(uri));
        failures.extend(
            validator
                .iter_errors(document)
                .map(|error| format!("{}: {error}", path.display())),
        );
    }
    assert_eq!(failures, Vec::<String>::new());
}

#[test]
fn a_document_that_breaks_its_schema_is_refused() {
    let path = all_visual_files().into_iter().next().expect("a visual");
    let document = read_json(&path);
    let validator = validator(document["$schema"].as_str().unwrap());
    assert!(validator.is_valid(&document), "{} should start valid", path.display());
    let mut wrong_type = document.clone();
    wrong_type["position"] = json!("top left");
    assert!(!validator.is_valid(&wrong_type), "a wrong type");
    let mut missing = document.clone();
    missing.as_object_mut().unwrap().remove("name");
    assert!(!validator.is_valid(&missing), "a missing required key");
    let mut unknown = document;
    unknown["unknownKey"] = json!(1);
    assert!(!validator.is_valid(&unknown), "an unknown key");
}

/// Collection over a folder holding `file` with `text`, then the folder is removed.
fn collect_one(file: &str, text: &str) -> Result<Vec<(PathBuf, Value)>, String> {
    let root = std::env::temp_dir().join(format!("pbip-schemas-{}-{file}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join(file), text).unwrap();
    let found = schema_documents(std::slice::from_ref(&root));
    fs::remove_dir_all(&root).unwrap();
    found
}

#[test]
fn a_document_that_does_not_parse_is_refused() {
    let error = collect_one("broken.json", "{").unwrap_err();
    assert!(error.contains("broken.json"), "{error}");
}

#[test]
fn a_document_without_a_schema_is_refused_except_the_theme() {
    let error = collect_one("bare.json", "{}").unwrap_err();
    assert!(error.contains("bare.json") && error.contains("$schema"), "{error}");
    let root = std::env::temp_dir().join(format!("pbip-schemas-{}-theme", std::process::id()));
    let folder = root.join("StaticResources/RegisteredResources");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("AccountingReview.json"), "{}").unwrap();
    let found = schema_documents(std::slice::from_ref(&root));
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(found, Ok(Vec::new()));
}

#[test]
fn a_schema_outside_the_vendored_copy_is_refused() {
    assert_eq!(
        vendored("https://example.com/schema.json"),
        Err("not vendored: https://example.com/schema.json".to_owned())
    );
    assert!(
        vendored(&format!("{PREFIX}missing/schema.json"))
            .unwrap_err()
            .contains("missing")
    );
}
