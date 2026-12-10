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
    assert!(!err.contains(STRIPE_KEY), "stderr leaked synthetic secret");
}

fn run_cli(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = cli::main(&args, &mut stdout, &mut stderr);
    (
        code,
        String::from_utf8_lossy(&stdout).into_owned(),
        String::from_utf8_lossy(&stderr).into_owned(),
    )
}

#[test]
fn cli_errors_collisions_and_stdout_paths_redact_credentials() {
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
    fs::write(root.join(".gitignore"), "entities.json\n*.triage.md\n").unwrap();
    let map_path = root.join("entities.json");
    fs::write(&map_path, "{\"schema_version\": 1, \"entries\": []}\n").unwrap();
    let in_path = root.join(format!("notes-{GITHUB_TOKEN}.md"));
    fs::write(&in_path, "Clean note.\n").unwrap();
    let (in_s, map_s) = (in_path.to_string_lossy(), map_path.to_string_lossy());

    let (code, _, err) = run_cli(&[GITHUB_TOKEN]);
    assert_eq!(code, 1);
    assert!(!err.contains(GITHUB_TOKEN), "argparse stderr leaked token");
    assert!(err.contains(credentials::MARKER), "{err}");

    let (code, _, err) = run_cli(&["redact", "--in", &in_s, "--map", &map_s, "--out", &in_s]);
    assert_eq!(code, 1);
    assert!(!err.contains(GITHUB_TOKEN), "collision stderr leaked token");

    let out_path = root.join(format!("out-{AWS_KEY}.md"));
    let out_s = out_path.to_string_lossy();
    let (code, out, err) = run_cli(&["redact", "--in", &in_s, "--map", &map_s, "--out", &out_s]);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(!out.contains(AWS_KEY), "stdout leaked output path key");
    assert!(out.contains(credentials::MARKER), "{out}");
}

#[test]
fn diagnostic_preserves_hex_temp_paths_and_handles_cookies_and_malformed_markers() {
    let unix_path = "/tmp/reviewready-test-f33b45766b4b0072ed9778bbdcc9e9dc/out.md";
    let diag = credentials::diagnostic(&format!(
        "{unix_path} [REDACTED credential 1] [REDACTED credential nope] password={PASSWORD_SECRET}"
    ));
    assert!(diag.contains(unix_path), "{diag}");
    assert!(diag.contains("[REDACTED credential 1]"), "{diag}");
    assert!(diag.contains("[quoted REDACTED credential nope]"), "{diag}");
    assert!(!diag.contains(PASSWORD_SECRET), "diagnostic leaked password");

    let cookie = concat!("sess", "9Lm2Xv8Rt4Kp6W");
    let csrf = concat!("tok", "8Rt4Kp6Wq1Zn3B");
    let found = credentials::find_credentials(&format!(
        "[REDACTED credential 1] [REDACTED credential nope] Cookie: sessionid={cookie}; csrf={csrf}"
    ));
    assert_eq!(found.len(), 2, "{found:?}");
}

#[test]
fn hook_run_hook_io_redacts_credential_bearing_paths_on_stderr() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let session = root.join(format!("session-{GITHUB_TOKEN}.json"));
    let missing_input = root.join(format!("missing-{STRIPE_KEY}.txt"));
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = hook::run_hook_io(
        "post-tool",
        &session,
        Some(&missing_input),
        None,
        std::io::empty(),
        &mut stdout,
        &mut stderr,
    );
    assert_eq!(code, 1);
    assert!(stdout.is_empty());
    let err = String::from_utf8_lossy(&stderr);
    assert!(!err.contains(GITHUB_TOKEN), "hook stderr leaked session path token");
    assert!(!err.contains(STRIPE_KEY), "hook stderr leaked input path key");
    assert!(err.contains(credentials::MARKER), "{err}");
}

#[cfg(feature = "probe")]
#[test]
fn probe_does_not_emit_raw_credential_values_in_any_response_field() {
    use std::io::Write;
    let numeric_pw = concat!("1234", "56782");
    let payload = format!("{{\"text\":\"Token {GITHUB_TOKEN} password={numeric_pw}\",\"entries\":[]}}\n");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_evatt-probe"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.as_mut().unwrap().write_all(payload.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let response = String::from_utf8(output.stdout).unwrap();
    assert!(!response.contains(GITHUB_TOKEN), "probe response leaked provider token");
    assert!(!response.contains(numeric_pw), "probe response leaked numeric password");
    let doc = evatt::pyjson::loads(response.trim()).unwrap();
    let findings = evatt::pyjson::pretty_ordered(doc.get("findings").unwrap());
    assert!(
        findings.contains("\"credential\"") && findings.contains("\"[REDACTED]\""),
        "{findings}"
    );
}
