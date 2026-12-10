// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! One-way credential redaction tests for `evatt` (`R5997`).
//!
//! Credentials use `[REDACTED credential 1]` onwards, never enter entity maps
//! or `hook::SessionMap`, are never restored, never leak into triage output and
//! are detected by `verify`.

use evatt::{
    cli, credentials,
    entities::Entity,
    hook::{self, SessionMap},
    redact, verify,
};
use std::fs;
use tempfile::TempDir;

const GITHUB_TOKEN: &str = concat!("ghp_", "9Lm2Xv8Rt4Kp6Wq1Zn3Bv7Yc5Df0Hj2M");
const AWS_KEY: &str = concat!("AK", "IAQ7XRDW3MFB2LZK5T");
const STRIPE_KEY: &str = concat!("sk_live_", "4eC39HqLyjWDarjtT1zdp7dc");
const BEARER_TOKEN: &str = concat!("Zq7Lm2Xv", "9Rt4Kp8W1nBc3Df5");
const PASSWORD_SECRET: &str = concat!("V8mQ2", "xL9pR4");

fn sample_entity() -> Entity {
    Entity {
        value: "Harbour Advisory Pty Ltd".into(),
        placeholder: "CLIENT_01".into(),
        kind: "client".into(),
        added: "2026-12-10".into(),
    }
}

#[test]
fn repeated_and_distinct_credentials_get_consistent_markers_and_preserve_offsets() {
    let input = format!(
        "Client Harbour Advisory Pty Ltd sent {GITHUB_TOKEN} then {AWS_KEY} then {GITHUB_TOKEN}. Call 987654321."
    );
    let result = redact::redact(&input, &[sample_entity()]).unwrap();

    assert!(!result.text.contains(GITHUB_TOKEN), "{}", result.text);
    assert!(!result.text.contains(AWS_KEY), "{}", result.text);
    assert!(result.text.contains("CLIENT_01"), "{}", result.text);
    assert_eq!(
        result.text.matches("[REDACTED credential 1]").count(),
        2,
        "{}",
        result.text
    );
    assert_eq!(
        result.text.matches("[REDACTED credential 2]").count(),
        1,
        "{}",
        result.text
    );

    // Original source and byte offsets are preserved through origin tracing.
    assert_eq!(result.source, input);
    let gh_start = input.find(GITHUB_TOKEN).unwrap();
    assert!(!result.exposed(gh_start, gh_start + GITHUB_TOKEN.len()));

    let num = "987654321";
    let num_start = input.find(num).unwrap();
    let unknown = result
        .unknowns
        .iter()
        .find(|u| u.kind == "number" && u.value == num)
        .expect("unclassified number should be flagged");
    assert_eq!(unknown.spans, vec![(num_start, num_start + num.len())]);
}

#[test]
fn restore_leaves_credential_markers_untouched_whilst_restoring_entities() {
    let entity = sample_entity();
    let input = format!("Harbour Advisory Pty Ltd note: password={PASSWORD_SECRET}; token={STRIPE_KEY}.");
    let redacted = redact::redact(&input, std::slice::from_ref(&entity)).unwrap();
    assert!(redacted.unknowns.is_empty(), "{:?}", redacted.unknowns);
    assert!(redacted.text.contains("CLIENT_01"));
    assert!(redacted.text.contains("[REDACTED credential 1]"));
    assert!(redacted.text.contains("[REDACTED credential 2]"));

    let restored = verify::restore(&redacted.text, &[entity]).unwrap();
    assert!(restored.contains("Harbour Advisory Pty Ltd"));
    assert!(restored.contains("[REDACTED credential 1]"));
    assert!(restored.contains("[REDACTED credential 2]"));
    assert!(!restored.contains(PASSWORD_SECRET));
    assert!(!restored.contains(STRIPE_KEY));
}

#[test]
fn verify_detects_residual_credentials_and_accepts_intentional_markers() {
    let entity = sample_entity();
    let raw = format!("Harbour Advisory Pty Ltd Bearer {BEARER_TOKEN} and {GITHUB_TOKEN}.");
    let raw_findings = verify::findings(&raw, std::slice::from_ref(&entity)).unwrap();
    let cred_findings: Vec<_> = raw_findings.iter().filter(|f| f.kind == "credential").collect();
    assert_eq!(cred_findings.len(), 2, "{raw_findings:?}");

    let redacted = redact::redact(&raw, std::slice::from_ref(&entity)).unwrap();
    assert!(redacted.unknowns.is_empty(), "{:?}", redacted.unknowns);
    let clean_findings = verify::findings(&redacted.text, &[entity]).unwrap();
    assert!(
        clean_findings.is_empty(),
        "intentional credential markers must not be flagged: {clean_findings:?}"
    );
}

#[test]
fn hook_mask_tool_result_redacts_credentials_one_way_and_never_stores_them_in_session_map() {
    let mut map = SessionMap::default();
    let tool_result = format!("TFN 123 456 782 token={GITHUB_TOKEN} repeat={GITHUB_TOKEN} other={AWS_KEY}");
    let masked = hook::mask_tool_result(&tool_result, &mut map).unwrap();

    assert!(!masked.contains(GITHUB_TOKEN), "{masked}");
    assert!(!masked.contains(AWS_KEY), "{masked}");
    assert!(!masked.contains("123 456 782"), "{masked}");
    assert_eq!(masked.matches("[REDACTED credential 1]").count(), 2, "{masked}");
    assert_eq!(masked.matches("[REDACTED credential 2]").count(), 1, "{masked}");

    // Only the reversible TFN enters SessionMap; credentials never do.
    assert_eq!(map.entries.len(), 1, "{:?}", map.entries);
    assert_eq!(map.entries[0].kind, "tfn");
    for entry in &map.entries {
        assert!(!entry.value.contains(GITHUB_TOKEN));
        assert!(!entry.value.contains(AWS_KEY));
        assert!(!entry.placeholder.contains(credentials::MARKER));
    }
}

#[test]
fn triage_output_never_leaks_credentials() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        root.join(".gitignore"),
        "entities.json\n*.triage.md\n*.disclosure.json\n",
    )
    .unwrap();
    fs::write(root.join("entities.json"), "{\"schema_version\": 1, \"entries\": []}\n").unwrap();
    let input_path = root.join("notes.md");
    fs::write(
        &input_path,
        format!("Memo {GITHUB_TOKEN} for Jane Citizen account 987654321.\n"),
    )
    .unwrap();
    let out_path = root.join("out.md");
    let triage_path = root.join("out.md.triage.md");

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = cli::main(
        &[
            "redact".into(),
            "--in".into(),
            input_path.to_string_lossy().into_owned(),
            "--map".into(),
            root.join("entities.json").to_string_lossy().into_owned(),
            "--out".into(),
            out_path.to_string_lossy().into_owned(),
        ],
        &mut stdout,
        &mut stderr,
    );
    assert_eq!(code, 2, "stderr: {}", String::from_utf8_lossy(&stderr));
    let triage = fs::read_to_string(&triage_path).unwrap();
    assert!(!triage.contains(GITHUB_TOKEN), "triage leaked token:\n{triage}");
    assert!(triage.contains("[REDACTED credential 1]"), "{triage}");
}

#[test]
fn hook_failure_writes_no_unredacted_result_to_stdout() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    // Deliberately do NOT gitignore session.json so hook post-tool fails closed.
    let session = root.join("session.json");
    let input_path = root.join("result.txt");
    fs::write(&input_path, format!("TFN 123 456 782 secret={STRIPE_KEY}\n")).unwrap();

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = cli::main(
        &[
            "hook".into(),
            "post-tool".into(),
            "--session".into(),
            session.to_string_lossy().into_owned(),
            "--in".into(),
            input_path.to_string_lossy().into_owned(),
        ],
        &mut stdout,
        &mut stderr,
    );
    assert_eq!(code, 1);
    assert!(stdout.is_empty(), "failed hook wrote to stdout");
    let err = String::from_utf8_lossy(&stderr);
    assert!(!err.contains(STRIPE_KEY), "stderr leaked secret: {err}");
}
