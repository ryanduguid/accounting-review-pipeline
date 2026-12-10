// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! One-way credential redaction tests for `elizabeth-anne-alexander` (`R5997`).
//!
//! Deliberate security divergence from Python 0.2.6: credential-free inputs
//! remain byte-identical, whilst planted credentials in reviewer evidence,
//! stderr errors and echoed paths are replaced one-way and checked independently
//! of raw-source-display disclosure rules.

use super::*;
use crate::gateway::assert_model_is_redacted;
use crate::redact;
use crate::util::{canonical_json, sha256_hex};

const GITHUB_TOKEN: &str = concat!("ghp_", "9Lm2Xv8Rt4Kp6Wq1Zn3Bv7Yc5Df0Hj2M");
const AWS_KEY: &str = concat!("AK", "IAQ7XRDW3MFB2LZK5T");
const STRIPE_KEY: &str = concat!("sk_live_", "4eC39HqLyjWDarjtT1zdp7dc");
const URL_SECRET: &str = concat!("Tr9Kp4", "Mx2Qw7");
const PASSWORD_SECRET: &str = concat!("V8mQ2", "xL9pR4");

fn update_bundled_csv(sandbox: &mut Env, csv_rel: &str, manifest_rel: &str, content: &str) {
    let digest = sha256_hex(content.as_bytes());
    sandbox.bundle.files.insert(csv_rel.into(), content.as_bytes().to_vec());
    let mut manifest = parse(std::str::from_utf8(&sandbox.bundle.files[manifest_rel]).unwrap());
    set(&mut manifest, &["export", "sha256"], Json::str(&digest));
    sandbox
        .bundle
        .files
        .insert(manifest_rel.into(), dumps(&manifest).into_bytes());
}

fn assert_no_secrets(secrets: &[&str], outputs: &[(&str, &str)]) {
    for secret in secrets {
        for (name, body) in outputs {
            assert!(!body.contains(secret), "{name} leaked {secret}:\n{body}");
        }
    }
}

#[test]
fn reviewer_evidence_redacts_credentials_whilst_keeping_original_finding_refs_and_valid_receipt() {
    let dir = TempDir::new();
    let mut sandbox = env(dir.path());
    let mut current = shipped(CURRENT_CSV);
    let raw_account_id = format!("acct-cred-{GITHUB_TOKEN}");
    current.push_str(&format!(
        "2026-06-30,Demo Entity Pty Ltd,Revenue,{raw_account_id},Sales https://svc:{URL_SECRET}@xero.example,code-{AWS_KEY},0.00,0.00,0.00,15000.00\n"
    ));
    current
        .push_str("2026-06-30,Demo Entity Pty Ltd,Assets,acct-offset,Offset Clearing,1099,0.00,0.00,15000.00,0.00\n");
    update_bundled_csv(&mut sandbox, CURRENT_CSV, CURRENT_MANIFEST, &current);

    let out_rel = format!("build/run-{STRIPE_KEY}");
    let mut args = EVALUATE.to_vec();
    args.extend(["--out", &out_rel]);
    let result = run(&sandbox, &args);
    assert_eq!(result.code, 0, "stderr: {}", result.err);
    assert!(!result.out.contains(STRIPE_KEY), "{}", result.out);
    assert!(result.out.contains(redact::MARKER), "{}", result.out);

    let out_dir = dir.path().join(&out_rel);
    let model_text = std::fs::read_to_string(out_dir.join("model-result.json")).unwrap();
    let evidence_text = std::fs::read_to_string(out_dir.join("reviewer-evidence.json")).unwrap();
    let receipt_text = std::fs::read_to_string(out_dir.join("receipt.json")).unwrap();
    assert_no_secrets(
        &[GITHUB_TOKEN, AWS_KEY, URL_SECRET, STRIPE_KEY],
        &[
            ("model-result.json", &model_text),
            ("reviewer-evidence.json", &evidence_text),
            ("receipt.json", &receipt_text),
            ("stderr", &result.err),
        ],
    );
    assert!(evidence_text.contains(redact::MARKER));

    let entity_ref = text(get(&shipped_json(CURRENT_MANIFEST), &["entity_ref"]));
    let expected_acct_ref = format!(
        "acct:{}",
        &sha256_hex(format!("{entity_ref}:{raw_account_id}").as_bytes())[..24]
    );
    assert!(model_text.contains(&expected_acct_ref), "model_text: {model_text}");

    let (model_json, evidence_json, receipt_json) = (parse(&model_text), parse(&evidence_text), parse(&receipt_text));
    assert_eq!(
        text(get(&receipt_json, &["result_sha256"])),
        format!("sha256:{}", sha256_hex(&canonical_json(&model_json)))
    );
    assert_eq!(
        text(get(&receipt_json, &["evidence_sha256"])),
        format!("sha256:{}", sha256_hex(&canonical_json(&evidence_json)))
    );
}

#[test]
fn disclosure_assertion_rejects_credentials_independently_of_source_display_fields() {
    let model = Json::object([
        (
            "run_id",
            Json::str("sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"),
        ),
        (
            "findings",
            Json::Array(vec![Json::object([(
                "review_reason",
                Json::str(&format!("Unexpected leak password={PASSWORD_SECRET}")),
            )])]),
        ),
    ]);
    let err = assert_model_is_redacted(&model, &[]).unwrap_err();
    let message = String::from(err);
    assert!(
        message.contains("credential-shaped value"),
        "expected independent credential disclosure failure, got: {message}"
    );
}

#[test]
fn stderr_redacts_credentials_in_usage_and_gateway_errors() {
    let dir = TempDir::new();
    let mut sandbox = env(dir.path());

    let usage = run(&sandbox, &[GITHUB_TOKEN]);
    assert_eq!(usage.code, 2);
    assert!(!usage.err.contains(GITHUB_TOKEN), "usage stderr leaked: {}", usage.err);
    assert!(usage.err.contains(redact::MARKER), "{}", usage.err);

    let mut current = shipped(CURRENT_CSV);
    let dup_id = format!("acct-{STRIPE_KEY}");
    current.push_str(&format!(
        "2026-06-30,Demo Entity Pty Ltd,Revenue,{dup_id},First,4091,0.00,0.00,0.00,100.00\n\
         2026-06-30,Demo Entity Pty Ltd,Revenue,{dup_id},Second,4092,0.00,0.00,0.00,100.00\n"
    ));
    update_bundled_csv(&mut sandbox, CURRENT_CSV, CURRENT_MANIFEST, &current);
    let mut args = EVALUATE.to_vec();
    args.extend(["--out", "build/dup-err"]);
    let blocked = run(&sandbox, &args);
    assert_eq!(blocked.code, 2);
    assert!(
        !blocked.err.contains(STRIPE_KEY),
        "gateway stderr leaked: {}",
        blocked.err
    );
    assert!(blocked.err.contains(redact::MARKER), "{}", blocked.err);
}

#[test]
fn redact_has_credential_preserves_thread_local_state() {
    redact::begin();
    assert!(!redact::has_credential("ordinary accounting memo"));
    assert!(redact::has_credential(&format!("token={PASSWORD_SECRET}")));
    assert_eq!(redact::take(), 0);
}
