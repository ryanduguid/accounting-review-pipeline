// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::{
    fs,
    path::PathBuf,
    process::Output,
    sync::atomic::{AtomicUsize, Ordering},
};

#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mccp-entity-register-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_cli(args: &[&str]) -> Output {
    child_profile::command(env!("CARGO_BIN_EXE_close-control"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn cli_entity_register_help_and_pass() {
    let help = run_cli(&["entity-register", "--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(help.stdout)
            .unwrap()
            .replace("\r\n", "\n"),
        include_str!("../src/help/entity-register-help.txt")
    );

    let dir = TempDir::new();
    let pass_in = dir.0.join("pass.json");
    fs::write(
        &pass_in,
        concat!(
            r#"{"schema_version":1,"as_of":"2026-06-30","sources":["#,
            r#"{"source_id":"SRC-PMS","source_kind":"practice_management","entities":[{"entity_id":"ENT-001","entity_type":"private_company","abn":"51 824 753 556","acn":"004 085 616","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-001"}]},"#,
            r#"{"source_id":"SRC-XERO","source_kind":"ledger","entities":[{"entity_id":"ENT-001","entity_type":"private_company","abn":"51824753556","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-001"}]}]}"#
        ),
    )
    .unwrap();
    let out_json = dir.0.join("workpaper.json");
    let out_md = dir.0.join("workpaper.md");
    let res = run_cli(&[
        "entity-register",
        "--input",
        pass_in.to_str().unwrap(),
        "--out-json",
        out_json.to_str().unwrap(),
        "--out-md",
        out_md.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(0), "{res:?}");
    let json_text = fs::read_to_string(&out_json).unwrap();
    assert!(json_text.contains("\"status\": \"PASS\""));
    assert!(json_text.contains("\"evidence_sha256\""));
    assert!(json_text.contains("\"digest_scope_notice\""));
    assert!(
        fs::read_to_string(&out_md)
            .unwrap()
            .contains("This workpaper is a review aid only.")
    );
}

#[test]
fn cli_entity_register_review_and_pii_fail_closed() {
    let dir = TempDir::new();
    let rev_in = dir.0.join("review.json");
    let bad_abn = "80000000002";
    fs::write(
        &rev_in,
        format!(
            concat!(
                r#"{{"as_of":"2026-06-30","sources":["#,
                r#"{{"source_id":"SRC-PMS","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{bad_abn}","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-001"}}]}},"#,
                r#"{{"source_id":"SRC-XERO","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{bad_abn}","acn":"004085616","gst_basis":"accrual","bas_frequency":"monthly","group_id":"GRP-001"}}]}}]}}"#
            ),
            bad_abn = bad_abn
        ),
    )
    .unwrap();
    let rev = run_cli(&["entity-register", "--input", rev_in.to_str().unwrap()]);
    assert_eq!(rev.status.code(), Some(2), "{rev:?}");
    let stdout = String::from_utf8(rev.stdout).unwrap();
    assert!(stdout.contains("invalid_abn_acn_checksum"));
    assert!(stdout.contains("gst_bas_config_drift"));

    let pii_in = dir.0.join("pii.json");
    let tfn_val = format!("{}{}{}", "123", "456", "782");
    fs::write(
        &pii_in,
        format!(
            concat!(
                r#"{{"as_of":"2026-06-30","sources":["#,
                r#"{{"source_id":"SRC-PMS","entities":[{{"entity_id":"ENT-001","entity_type":"trust","tfn":"{tfn_val}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},"#,
                r#"{{"source_id":"SRC-XERO","entities":[]}}]}}"#
            ),
            tfn_val = tfn_val
        ),
    )
    .unwrap();
    let pii = run_cli(&["entity-register", "--input", pii_in.to_str().unwrap()]);
    assert_eq!(pii.status.code(), Some(1), "{pii:?}");
    assert!(pii.stdout.is_empty());
    assert!(
        String::from_utf8(pii.stderr)
            .unwrap()
            .contains("disallowed PII field 'tfn'")
    );

    let missing = run_cli(&[
        "entity-register",
        "--input",
        dir.0.join("missing.json").to_str().unwrap(),
    ]);
    assert_eq!(missing.status.code(), Some(1));
}
