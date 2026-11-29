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

/// Each file of the project, report and model that parses as JSON and names a `$schema`.
fn schema_documents() -> Vec<(PathBuf, Value)> {
    let mut paths = vec![app().join(format!("{NAME}.pbip"))];
    let mut pending = vec![report(), model()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path)
            } else {
                paths.push(path)
            }
        }
    }
    paths.sort();
    paths
        .into_iter()
        .filter_map(|path| {
            let document: Value = serde_json::from_str(&fs::read_to_string(&path).ok()?).ok()?;
            document.get("$schema")?.as_str()?;
            Some((path, document))
        })
        .collect()
}

#[test]
fn every_pbip_document_matches_its_schema() {
    let documents = schema_documents();
    // The project, report, pages and 2 files for each visual all carry a `$schema`.
    assert!(documents.len() > 100, "found only {} schema documents", documents.len());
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
    let mut document = read_json(&path);
    let validator = validator(document["$schema"].as_str().unwrap());
    assert!(validator.is_valid(&document), "{} should start valid", path.display());
    document["position"] = json!("top left");
    assert!(!validator.is_valid(&document));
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
