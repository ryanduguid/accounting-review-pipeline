// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! One-way credential redaction tests across CSV, JSON, diagnostics, CLI stderr
//! and persisted readiness pack files (`R5997`).

#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;
#[path = "support/temp.rs"]
mod temp;

use review_ready_gate::{cli, engine, loader, redact, report, viewer};
use std::{fs, path::Path};
use temp::TempDir;

const GITHUB_TOKEN: &str = concat!("ghp_", "9Lm2Xv8Rt4Kp6Wq1Zn3Bv7Yc5Df0Hj2M");
const AWS_KEY: &str = concat!("AK", "IAQ7XRDW3MFB2LZK5T");
const STRIPE_KEY: &str = concat!("sk_live_", "4eC39HqLyjWDarjtT1zdp7dc");
const BEARER_TOKEN: &str = concat!("Zq7Lm2Xv", "9Rt4Kp8W1nBc3Df5");
const URL_SECRET: &str = concat!("Tr9Kp4", "Mx2Qw7");
const PASSWORD_SECRET: &str = concat!("V8mQ2", "xL9pR4");
const JWT_TOKEN: &str = concat!(
    "ey",
    "JhbGciOiJIUzI1NiJ9.",
    "ey",
    "JzdWIiOiJ4In0.",
    "c2lnbmF0dXJlMTIzNDU"
);

fn examples_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples")
}

fn review_bas(
    pack_dir: &Path,
) -> review_ready_gate::Result<review_ready_gate::models::ReadinessPack> {
    let tolerance = loader::parse_money(Some("0.01"), "tolerance", 1, Path::new("t")).unwrap();
    engine::review_requiring("bas", pack_dir, None, tolerance, &[], &[])
}

fn copy_example(name: &str, dest: &Path) {
    fs::create_dir_all(dest).unwrap();
    for entry in fs::read_dir(examples_dir().join(name)).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), dest.join(entry.file_name())).unwrap();
    }
}

fn plant_credentials_in_pack(tmp: &TempDir) -> (std::path::PathBuf, std::path::PathBuf, String) {
    let pack_dir = tmp.join("pack");
    copy_example("bas-not-ready", &pack_dir);

    let tb_path = pack_dir.join("trial_balance.csv");
    let tb_original = fs::read_to_string(&tb_path).unwrap();
    let tb_planted = tb_original.replace(
        "Bank",
        &format!("Bank https://svc:{URL_SECRET}@xero.example"),
    );
    let expected_tb_sha = review_ready_gate::sha256(tb_planted.as_bytes());
    fs::write(&tb_path, tb_planted.as_bytes()).unwrap();

    let open_csv = format!(
        "ItemID,Severity,Owner,DueDate,Status,Description,Resolution\n\
         OI-1,BLOCKING,Owner Bearer {BEARER_TOKEN},2026-03-31,OPEN,Token {GITHUB_TOKEN} in memo,\n\
         OI-2,EXPLAIN,Staff,2026-03-31,CLEARED,Check key {AWS_KEY},Cleared password={PASSWORD_SECRET}\n"
    );
    fs::write(pack_dir.join("open_items.csv"), open_csv).unwrap();

    let note_path = tmp.join("note.json");
    let note_json = format!(
        r#"{{"reviewer_initials":"RV","reviewed_on":"2026-04-12","comment":"Checked {STRIPE_KEY} and {JWT_TOKEN}"}}"#
    );
    fs::write(&note_path, note_json).unwrap();
    (pack_dir, note_path, expected_tb_sha)
}

#[test]
fn credentials_in_text_descriptions_resolutions_and_json_are_redacted_across_all_outputs() {
    let tmp = TempDir::new();
    let (pack_dir, note_path, expected_tb_sha) = plant_credentials_in_pack(&tmp);
    let out_dir = tmp.join("out");
    let output = child_profile::command(env!("CARGO_BIN_EXE_review-ready"))
        .args(["gate", "--profile", "bas", "--pack"])
        .arg(&pack_dir)
        .args(["--review-note"])
        .arg(&note_path)
        .args(["--output"])
        .arg(&out_dir)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");

    let pack_json = fs::read_to_string(out_dir.join("readiness-pack.json")).unwrap();
    let summary_md = fs::read_to_string(out_dir.join("readiness-summary.md")).unwrap();
    let findings_csv = fs::read_to_string(out_dir.join("findings.csv")).unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert!(pack_json.contains(&expected_tb_sha));
    assert!(pack_json.contains("\"redacted_credentials\":"));
    assert!(summary_md.contains("- Credential-shaped input values redacted:"));
    let verified = viewer::verify_pack(&out_dir).unwrap();
    assert!(verified.document.get("redacted_credentials").is_some());

    for (label, token) in [
        ("github", GITHUB_TOKEN),
        ("aws", AWS_KEY),
        ("stripe", STRIPE_KEY),
        ("bearer", BEARER_TOKEN),
        ("url", URL_SECRET),
        ("password", PASSWORD_SECRET),
        ("jwt", JWT_TOKEN),
    ] {
        for (name, body) in [
            ("readiness-pack.json", &pack_json),
            ("readiness-summary.md", &summary_md),
            ("findings.csv", &findings_csv),
            ("stdout", &stdout),
            ("stderr", &stderr),
        ] {
            assert!(
                !body.contains(token),
                "{name} leaked synthetic {label} value"
            );
        }
    }
    assert!(pack_json.contains(redact::MARKER));
    assert!(summary_md.contains(redact::MARKER));
    assert!(findings_csv.contains(redact::MARKER));
}

#[test]
fn credential_free_pack_omits_redacted_credentials_from_json_and_markdown() {
    let tmp = TempDir::new();
    let pack = review_bas(&examples_dir().join("bas-ready")).unwrap();
    assert_eq!(pack.redacted_credentials, 0);
    let json = report::as_json(&pack).unwrap();
    assert!(json.get("redacted_credentials").is_none());
    let md = report::as_markdown(&pack).unwrap();
    assert!(!md.contains("Credential-shaped input values redacted"));

    let out_dir = tmp.join("clean-out");
    report::write_review_pack(&pack, &out_dir).unwrap();
    viewer::verify_pack(&out_dir).unwrap();
}

#[test]
fn malformed_money_and_csv_header_errors_redact_credentials() {
    let tmp = TempDir::new();

    let bad_path = tmp.join(format!("dir-{AWS_KEY}")).join("tb.csv");
    let err = loader::parse_money(Some(GITHUB_TOKEN), "Debit", 2, &bad_path).unwrap_err();
    assert!(!err.contains(GITHUB_TOKEN), "{err}");
    assert!(!err.contains(AWS_KEY), "{err}");
    assert!(err.contains(redact::MARKER), "{err}");

    let dup_hdr_csv = tmp.join("dup.csv");
    fs::write(
        &dup_hdr_csv,
        format!("Label,Amount,{STRIPE_KEY},{STRIPE_KEY}\n1A,10,1,2\n"),
    )
    .unwrap();
    let snap = loader::SourceSnapshot::capture(&dup_hdr_csv, "Activity-statement file").unwrap();
    let err = loader::load_activity_statement(&snap).unwrap_err();
    assert!(!err.contains(STRIPE_KEY), "{err}");
    assert!(err.contains(redact::MARKER), "{err}");

    let unexp_hdr_csv = tmp.join("unexp.csv");
    fs::write(
        &unexp_hdr_csv,
        format!("Label,Amount,password={PASSWORD_SECRET}\n1A,10,1\n"),
    )
    .unwrap();
    let snap = loader::SourceSnapshot::capture(&unexp_hdr_csv, "Activity-statement file").unwrap();
    let err = loader::load_activity_statement(&snap).unwrap_err();
    assert!(!err.contains(PASSWORD_SECRET), "{err}");
    assert!(err.contains(redact::MARKER), "{err}");
}

#[test]
fn json_duplicate_keys_paths_and_cli_stderr_redact_credentials() {
    let tmp = TempDir::new();

    let dup_json = tmp.join("note.json");
    fs::write(
        &dup_json,
        format!(r#"{{"token={PASSWORD_SECRET}":1,"token={PASSWORD_SECRET}":2}}"#),
    )
    .unwrap();
    let err = loader::load_reviewer_acknowledgement(Some(&dup_json)).unwrap_err();
    assert!(!err.contains(PASSWORD_SECRET), "{err}");
    assert!(err.contains(redact::MARKER), "{err}");

    let missing_pack = tmp.join(format!("pack-{GITHUB_TOKEN}"));
    let err = review_bas(&missing_pack).unwrap_err();
    assert!(!err.contains(GITHUB_TOKEN), "{err}");
    assert!(err.contains(redact::MARKER), "{err}");

    let output = child_profile::command(env!("CARGO_BIN_EXE_review-ready"))
        .args([
            "gate",
            "--profile",
            "bas",
            "--pack",
            missing_pack.to_str().unwrap(),
            "--output",
            tmp.join("out").to_str().unwrap(),
            "--tieout-tolerance",
            STRIPE_KEY,
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stderr.contains(STRIPE_KEY), "{stderr}");
    assert!(stderr.contains(redact::MARKER), "{stderr}");
}

#[test]
fn redaction_state_resets_across_runs_including_after_failure() {
    let tmp = TempDir::new();
    let broken = tmp.join("broken");
    copy_example("bas-ready", &broken);
    // Corrupt Debit on row 2 with a credential so the run fails mid-load.
    let tb_path = broken.join("trial_balance.csv");
    let tb = fs::read_to_string(&tb_path).unwrap();
    let broken_tb = tb.replacen("0.00", GITHUB_TOKEN, 1);
    fs::write(&tb_path, broken_tb).unwrap();

    let err = review_bas(&broken).unwrap_err();
    assert!(!err.contains(GITHUB_TOKEN), "{err}");

    // The next clean run must reset the thread-local redaction counter to 0.
    let clean = review_bas(&examples_dir().join("bas-ready")).unwrap();
    assert_eq!(clean.redacted_credentials, 0);
}

#[test]
fn diagnostic_preserves_valid_markers_and_quotes_malformed_ones() {
    redact::begin();
    let issued = redact::credentials(&format!("token={PASSWORD_SECRET}"));
    assert_eq!(issued, "token=[REDACTED credential 1]");

    let combined = redact::diagnostic(&format!(
        "{issued}; extra {AWS_KEY}; fake [REDACTED credential nope]"
    ));
    assert!(combined.contains("[REDACTED credential 1]"), "{combined}");
    assert!(!combined.contains(AWS_KEY), "{combined}");
    assert!(
        combined.contains("[quoted REDACTED credential nope]"),
        "{combined}"
    );

    // Ensure CLI main in-process also handles error redaction cleanly.
    let code = cli::main(vec![
        "gate".into(),
        "--profile".into(),
        GITHUB_TOKEN.into(),
        "--pack".into(),
        tmp_missing_path().into_os_string(),
        "--output".into(),
        tmp_missing_path().into_os_string(),
    ]);
    assert_eq!(code, 1);
}

fn tmp_missing_path() -> std::path::PathBuf {
    std::env::temp_dir().join("rrg-nonexistent-redaction-check")
}

#[test]
fn viewer_rejects_zero_or_non_integer_redacted_credentials() {
    let tmp = TempDir::new();
    let pack = review_bas(&examples_dir().join("bas-ready")).unwrap();
    let out = tmp.join("out");
    report::write_review_pack(&pack, &out).unwrap();

    for bad_value in ["0", "-1", "\"1\""] {
        let json_path = out.join("readiness-pack.json");
        let original = fs::read_to_string(&json_path).unwrap();
        let mutated = original.replacen(
            "\"overall_status\"",
            &format!("\"redacted_credentials\": {bad_value},\n  \"overall_status\""),
            1,
        );
        fs::write(&json_path, &mutated).unwrap();
        let err = viewer::verify_pack(&out).err().expect("expected refusal");
        assert!(
            err.contains("redacted_credentials must be a positive integer"),
            "unexpected error for {bad_value}: {err}"
        );
        fs::write(&json_path, original).unwrap();
    }
}

#[test]
fn diagnostic_preserves_hex_temp_paths_whilst_redacting_credentials() {
    redact::begin();
    let unix_path = "/tmp/reviewready-test-f33b45766b4b0072ed9778bbdcc9e9dc/output";
    let win_path = r"C:\Users\demo\Temp\reviewready-test-f33b45766b4b0072ed9778bbdcc9e9dc\output";
    let msg = format!(
        "output error: {unix_path} and {win_path}; leak /tmp/dir-{GITHUB_TOKEN}/x password={PASSWORD_SECRET} https://svc:{URL_SECRET}@xero.example"
    );
    let cleaned = redact::diagnostic(&msg);
    assert!(cleaned.contains(unix_path), "{cleaned}");
    assert!(cleaned.contains(win_path), "{cleaned}");
    assert!(
        !cleaned.contains(GITHUB_TOKEN),
        "diagnostic leaked github token"
    );
    assert!(
        !cleaned.contains(PASSWORD_SECRET),
        "diagnostic leaked password"
    );
    assert!(
        !cleaned.contains(URL_SECRET),
        "diagnostic leaked url password"
    );
}

#[test]
fn document_intake_and_render_redact_credentials_whilst_preserving_source_bytes() {
    let tmp = TempDir::new();
    let source = tmp.join("invoice.txt");
    let raw_text = format!(
        "Supplier: Harbour {GITHUB_TOKEN}\nInvoice number: INV-1001\nInvoice date: 2026-03-15\nCurrency: AUD\nTotal: 110.00\nGST: 10.00\n"
    );
    let expected_sha = review_ready_gate::sha256(raw_text.as_bytes());
    fs::write(&source, &raw_text).unwrap();
    let bundle_dir = tmp.join(format!("bundle-{AWS_KEY}"));

    let output = child_profile::command(env!("CARGO_BIN_EXE_review-ready"))
        .args([
            "intake",
            "--synthetic",
            "--source",
            source.to_str().unwrap(),
            "--text",
            source.to_str().unwrap(),
            "--text-origin",
            "manual",
            "--entity",
            "Demo Pty Ltd",
            "--period-end",
            "2026-03-31",
            "--output",
            bundle_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains(AWS_KEY), "intake stdout leaked path key");

    let intake_json = fs::read_to_string(bundle_dir.join("document-intake.json")).unwrap();
    assert!(intake_json.contains(&expected_sha));
    assert!(
        !intake_json.contains(GITHUB_TOKEN),
        "intake json leaked token"
    );
    assert!(intake_json.contains(redact::MARKER));

    let loaded = review_ready_gate::documents::load_document(&bundle_dir).unwrap();
    let rendered = review_ready_gate::documents::render_document(&loaded);
    assert!(
        !rendered.contains(GITHUB_TOKEN),
        "rendered document leaked token"
    );
    assert!(rendered.contains(redact::MARKER));
}

#[test]
fn gate_stdout_path_hex_account_id_cookies_and_marker_rejection_work() {
    let tmp = TempDir::new();
    let out_dir = tmp.join(format!("out-{GITHUB_TOKEN}"));
    let output = child_profile::command(env!("CARGO_BIN_EXE_review-ready"))
        .args(["gate", "--profile", "bas", "--pack"])
        .arg(examples_dir().join("bas-ready"))
        .args(["--output"])
        .arg(&out_dir)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        !stdout.contains(GITHUB_TOKEN),
        "gate stdout leaked path token"
    );
    assert!(stdout.contains(redact::MARKER));

    // 64-char mixed-hex secret in AccountID must be redacted (not bypassed by identifier()).
    let hex64 = concat!(
        "9f86d081884c7d659a2feaa0c55ad015",
        "a3bf4f1b2b0b822cd15d6c15b0f00a08"
    );
    assert!(!redact::identifier(hex64));
    redact::begin();
    let cookie = concat!("sess", "9Lm2Xv8Rt4Kp6W");
    let csrf = concat!("tok", "8Rt4Kp6Wq1Zn3B");
    let line = format!("Cookie: sessionid={cookie}; csrf={csrf}");
    let cleaned = redact::credentials(&line);
    assert!(!cleaned.contains(cookie), "cookie value leaked");
    assert!(!cleaned.contains(csrf), "csrf value leaked");

    // Existing redaction marker in a joining identifier column is rejected.
    let marker_csv = tmp.join("marker_tb.csv");
    fs::write(
        &marker_csv,
        "ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit\n\
         2026-03-31,Demo,Assets,[REDACTED credential 1],Bank,100,10.00,10.00,10.00,10.00\n",
    )
    .unwrap();
    let snap = loader::SourceSnapshot::capture(&marker_csv, "Trial-balance file").unwrap();
    let err = loader::load_canonical_tb(&snap).unwrap_err();
    assert!(err.contains("holds a redaction marker"), "{err}");
}
