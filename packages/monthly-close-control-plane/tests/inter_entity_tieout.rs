// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mccp-inter-entity-tieout-{}-{}",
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
    Command::new(env!("CARGO_BIN_EXE_close-control"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn cli_inter_entity_tieout_help_and_pass() {
    let help = run_cli(&["inter-entity-tieout", "--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains("--out-json")
    );

    let dir = TempDir::new();
    let pass_in = dir.0.join("pass.json");
    let fp = "a".repeat(64);
    fs::write(
        &pass_in,
        format!(
            concat!(
                r#"{{"reporting_period":"2026-06-30","currency":"AUD","max_timing_days":5,"entities":["#,
                r#"{{"entity_id":"ent_000000000000000a","counterparty_id":"ent_000000000000000b","entity_type":"trust","reporting_period":"2026-06-30","account_code":"1-2100","currency":"AUD","opening_balance_cents":100000,"closing_balance_cents":150000,"source_fingerprint":"{fp}","movements":[{{"tx_id":"TX-001","date":"2026-06-15","amount_cents":50000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}}]}},"#,
                r#"{{"entity_id":"ent_000000000000000b","counterparty_id":"ent_000000000000000a","entity_type":"trust","reporting_period":"2026-06-30","account_code":"2-2100","currency":"AUD","opening_balance_cents":-100000,"closing_balance_cents":-150000,"source_fingerprint":"{fp}","movements":[{{"tx_id":"TX-002","date":"2026-06-15","amount_cents":-50000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}}]}}]}}"#
            ),
            fp = fp
        ),
    )
    .unwrap();
    let out_json = dir.0.join("out.json");
    let out_md = dir.0.join("out.md");
    let pass = run_cli(&[
        "inter-entity-tieout",
        "--input",
        pass_in.to_str().unwrap(),
        "--out-json",
        out_json.to_str().unwrap(),
        "--out-md",
        out_md.to_str().unwrap(),
    ]);
    assert_eq!(pass.status.code(), Some(0), "{pass:?}");
    let json_text = fs::read_to_string(&out_json).unwrap();
    assert!(json_text.contains("\"status\": \"PASS\""));
    assert!(!json_text.contains("\"account_codes\""));
    assert!(!json_text.contains("\"entity_a_account_codes\""));
    assert!(
        fs::read_to_string(&out_md)
            .unwrap()
            .contains("Bendel [2026] HCA 18")
    );
}

#[test]
fn cli_inter_entity_tieout_review_and_error() {
    let dir = TempDir::new();
    let rev_in = dir.0.join("review.json");
    let fp = "b".repeat(64);
    fs::write(
        &rev_in,
        format!(
            concat!(
                r#"{{"reporting_period":"2026-06-30","currency":"AUD","entities":["#,
                r#"{{"entity_id":"ent_000000000000000a","counterparty_id":"ent_000000000000000b","entity_type":"private_company","reporting_period":"2026-06-30","account_code":"1-2100","currency":"AUD","opening_balance_cents":100000,"closing_balance_cents":100000,"source_fingerprint":"{fp}","movements":[]}},"#,
                r#"{{"entity_id":"ent_000000000000000b","counterparty_id":"ent_000000000000000a","entity_type":"trust","reporting_period":"2026-06-30","account_code":"2-2100","currency":"AUD","opening_balance_cents":-100000,"closing_balance_cents":-100000,"source_fingerprint":"{fp}","movements":[]}}]}}"#
            ),
            fp = fp
        ),
    )
    .unwrap();
    let rev = run_cli(&["inter-entity-tieout", "--input", rev_in.to_str().unwrap()]);
    assert_eq!(rev.status.code(), Some(2), "{rev:?}");
    assert!(
        String::from_utf8(rev.stdout)
            .unwrap()
            .contains("loan_documentation_required")
    );

    let err = run_cli(&[
        "inter-entity-tieout",
        "--input",
        dir.0.join("missing.json").to_str().unwrap(),
    ]);
    assert_eq!(err.status.code(), Some(1), "{err:?}");
}

#[test]
fn cli_inter_entity_tieout_multi_account_trust_vs_company() {
    let dir = TempDir::new();
    let input = dir.0.join("multi.json");
    let out_json = dir.0.join("multi-out.json");
    let out_md = dir.0.join("multi-out.md");
    let fp = "c".repeat(64);
    fs::write(
        &input,
        format!(
            concat!(
                r#"{{"reporting_period":"2026-06-30","currency":"AUD","entities":["#,
                r#"{{"entity_id":"ent_000000000000000a","counterparty_id":"ent_000000000000000b","entity_type":"trust","trustee_capacity":"corporate_trustee","reporting_period":"2026-06-30","currency":"AUD","accounts":[{{"account_code":"501-004","opening_balance_cents":-100000,"closing_balance_cents":-120000}},{{"account_code":"503-004","opening_balance_cents":0,"closing_balance_cents":-30000}}],"source_fingerprint":"{fp}","movements":[{{"tx_id":"TX-001","account_code":"501-004","date":"2026-06-15","amount_cents":-20000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}},{{"tx_id":"TX-002","account_code":"503-004","date":"2026-06-15","amount_cents":-30000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}}]}},"#,
                r#"{{"entity_id":"ent_000000000000000b","counterparty_id":"ent_000000000000000a","entity_type":"trust","trustee_capacity":"individual_trustee","reporting_period":"2026-06-30","account_code":"1-2100","currency":"AUD","opening_balance_cents":100000,"closing_balance_cents":150000,"source_fingerprint":"{fp}","movements":[{{"tx_id":"TX-003","date":"2026-06-15","amount_cents":20000,"reference":"REF-001","evidence":["bank_transfer_receipt"]}},{{"tx_id":"TX-004","date":"2026-06-15","amount_cents":30000,"reference":"REF-002","evidence":["bank_transfer_receipt"]}}]}}]}}"#
            ),
            fp = fp
        ),
    )
    .unwrap();
    let res = run_cli(&[
        "inter-entity-tieout",
        "--input",
        input.to_str().unwrap(),
        "--out-json",
        out_json.to_str().unwrap(),
        "--out-md",
        out_md.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(0), "{res:?}");
    let json_text = fs::read_to_string(&out_json).unwrap();
    let md_text = fs::read_to_string(&out_md).unwrap();
    assert!(json_text.contains("\"status\": \"PASS\""));
    assert!(json_text.contains("\"account_codes\""));
    assert!(json_text.contains("\"501-004\""));
    assert!(json_text.contains("\"503-004\""));
    assert!(md_text.contains("### Per-Account Breakdown"));
    assert!(md_text.contains("TX-001 [501-004]"));
}
