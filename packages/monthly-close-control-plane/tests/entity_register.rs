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
    let abn_co_spaced = format!("53 004 {} 616", "085");
    let abn_co = format!("53{}616", "004085");
    fs::write(
        &pass_in,
        format!(
            concat!(
                r#"{{"schema_version":1,"as_of":"2026-06-30","sources":["#,
                r#"{{"source_id":"src_pms","source_kind":"practice_management","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_co_spaced}","acn":"004 085 616","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-001"}}]}},"#,
                r#"{{"source_id":"xero","source_kind":"ledger","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_co}","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-001"}}]}}]}}"#
            ),
            abn_co_spaced = abn_co_spaced,
            abn_co = abn_co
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
    assert!(json_text.contains("\"gst_bas_status\": \"reconciled\""));
    assert!(json_text.contains("\"evidence_sha256\""));
    assert!(
        fs::read_to_string(&out_md)
            .unwrap()
            .contains("This workpaper is a review aid only.")
    );
}

#[test]
fn cli_entity_register_review_redacts_invalid_identifiers() {
    let dir = TempDir::new();
    let rev_in = dir.0.join("review.json");
    let bad_abn = "80000000002";
    fs::write(
        &rev_in,
        format!(
            concat!(
                r#"{{"as_of":"2026-06-30","sources":["#,
                r#"{{"source_id":"src_pms","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{bad_abn}","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-001"}}]}},"#,
                r#"{{"source_id":"xero","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{bad_abn}","acn":"004085616","gst_basis":"accrual","bas_frequency":"monthly","group_id":"GRP-001"}}]}}]}}"#
            ),
            bad_abn = bad_abn
        ),
    )
    .unwrap();
    let out_json = dir.0.join("rev.json");
    let out_md = dir.0.join("rev.md");
    let rev = run_cli(&[
        "entity-register",
        "--input",
        rev_in.to_str().unwrap(),
        "--out-json",
        out_json.to_str().unwrap(),
        "--out-md",
        out_md.to_str().unwrap(),
    ]);
    assert_eq!(rev.status.code(), Some(2), "{rev:?}");
    let stdout = String::from_utf8(rev.stdout).unwrap();
    let json_text = fs::read_to_string(&out_json).unwrap();
    let md_text = fs::read_to_string(&out_md).unwrap();
    assert!(stdout.contains("invalid_abn_acn_checksum"));
    assert!(stdout.contains("gst_bas_config_drift"));
    assert!(!stdout.contains(bad_abn));
    assert!(!json_text.contains(bad_abn));
    assert!(!md_text.contains(bad_abn));
    assert!(json_text.contains("<redacted-invalid-identifier>"));
}

#[test]
fn cli_entity_register_rejects_pii_and_preserves_outputs() {
    let dir = TempDir::new();
    let existing_j = dir.0.join("existing.json");
    let existing_m = dir.0.join("existing.md");
    fs::write(&existing_j, "{\"sentinel\":1}\n").unwrap();
    fs::write(&existing_m, "# Sentinel\n").unwrap();
    let tfn_val = format!("{}{}{}", "123", "456", "782");
    let abn_co = format!("53{}616", "004085");
    let pii_in = dir.0.join("pii.json");
    fs::write(
        &pii_in,
        format!(
            concat!(
                r#"{{"as_of":"2026-06-30","sources":["#,
                r#"{{"source_id":"src_pms","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_co}","acn":"{tfn_val}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},"#,
                r#"{{"source_id":"xero","entities":[]}}]}}"#
            ),
            abn_co = abn_co,
            tfn_val = tfn_val
        ),
    )
    .unwrap();
    let pii = run_cli(&[
        "entity-register",
        "--input",
        pii_in.to_str().unwrap(),
        "--out-json",
        existing_j.to_str().unwrap(),
        "--out-md",
        existing_m.to_str().unwrap(),
    ]);
    assert_eq!(pii.status.code(), Some(1), "{pii:?}");
    assert!(pii.stdout.is_empty());
    let stderr = String::from_utf8(pii.stderr).unwrap();
    assert!(stderr.contains("failed ASIC checksum and matched 9-digit TFN pattern"));
    assert!(!stderr.contains(&tfn_val));
    assert_eq!(
        fs::read_to_string(&existing_j).unwrap(),
        "{\"sentinel\":1}\n"
    );
    assert_eq!(fs::read_to_string(&existing_m).unwrap(), "# Sentinel\n");
}

#[test]
fn cli_entity_register_sanitises_bad_enum_and_leaves_fresh_output_unwritten() {
    let dir = TempDir::new();
    let fresh_j = dir.0.join("fresh.json");
    let bad_enum_in = dir.0.join("bad_enum.json");
    fs::write(
        &bad_enum_in,
        r#"{"as_of":"2026-06-30","sources":[{"source_id":"src_pms","entities":[{"entity_id":"ENT-001","entity_type":"AliceSecretCo","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"xero","entities":[]}]}"#,
    )
    .unwrap();
    let bad = run_cli(&[
        "entity-register",
        "--input",
        bad_enum_in.to_str().unwrap(),
        "--out-json",
        fresh_j.to_str().unwrap(),
    ]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(bad.stdout.is_empty());
    assert!(
        !String::from_utf8(bad.stderr)
            .unwrap()
            .contains("AliceSecretCo")
    );
    assert!(!fresh_j.exists());

    let pii_key_in = dir.0.join("pii_key.json");
    fs::write(
        &pii_key_in,
        r#"{"as_of":"2026-06-30","Alice_Tax_File_99":1,"sources":[{"source_id":"src_pms","entities":[]},{"source_id":"xero","entities":[]}]}"#,
    )
    .unwrap();
    let pii_key = run_cli(&[
        "entity-register",
        "--input",
        pii_key_in.to_str().unwrap(),
        "--out-json",
        fresh_j.to_str().unwrap(),
    ]);
    assert_eq!(pii_key.status.code(), Some(1));
    assert!(pii_key.stdout.is_empty());
    let key_err = String::from_utf8(pii_key.stderr).unwrap();
    assert!(!key_err.contains("Alice_Tax_File_99"));
    assert!(!fresh_j.exists());
}

#[test]
fn cli_entity_register_rejects_uncorroborated_overlap_acn() {
    let dir = TempDir::new();
    let acn_ov = format!("{}{}{}", "004", "085", "063");
    let abn_ok = format!("{}{acn_ov}", "26");
    let standalone = dir.0.join("standalone_overlap.json");
    fs::write(
        &standalone,
        format!(
            r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"xero","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","acn":"{acn_ov}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"asic","entities":[]}}]}}"#
        ),
    )
    .unwrap();
    let bad = run_cli(&["entity-register", "--input", standalone.to_str().unwrap()]);
    assert_eq!(bad.status.code(), Some(1), "{bad:?}");
    assert!(bad.stdout.is_empty());
    assert!(!String::from_utf8(bad.stderr).unwrap().contains(&acn_ov));

    let corrob = dir.0.join("corrob_overlap.json");
    fs::write(
        &corrob,
        format!(
            r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"xero","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_ok}","acn":"{acn_ov}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"asic","entities":[{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_ok}","acn":"{acn_ov}","gst_basis":"cash","bas_frequency":"quarterly"}}]}}]}}"#
        ),
    )
    .unwrap();
    let ok = run_cli(&["entity-register", "--input", corrob.to_str().unwrap()]);
    assert_eq!(ok.status.code(), Some(0), "{ok:?}");
}
