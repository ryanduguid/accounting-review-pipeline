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
            "mccp-clearing-tieout-{}-{}",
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
fn cli_clearing_tieout_help_and_pass() {
    let help = run_cli(&["clearing-tieout", "--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains("--out-json")
    );

    let dir = TempDir::new();
    let pass_in = dir.0.join("pass.json");
    fs::write(
        &pass_in,
        concat!(
            r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"quarterly","accounts":["#,
            r#"{"account_kind":"gst_control","account_code":"820","gl_balance_cents":10000,"source_balance_cents":10000,"gst_basis":"accrual","reconciling_items":[]},"#,
            r#"{"account_kind":"paygw_payable","account_code":"825","gl_balance_cents":25000,"source_balance_cents":25000,"stp_ytd_paygw_cents":100000,"reconciling_items":[]},"#,
            r#"{"account_kind":"super_payable","account_code":"826","gl_balance_cents":15000,"source_balance_cents":15000,"reconciling_items":[]},"#,
            r#"{"account_kind":"wages_payable","account_code":"804","gl_balance_cents":0,"source_balance_cents":0,"reconciling_items":[]},"#,
            r#"{"account_kind":"ato_ica","account_code":"850","gl_balance_cents":35000,"source_balance_cents":35000,"reconciling_items":[]}]}"#
        ),
    )
    .unwrap();
    let out_json = dir.0.join("out.json");
    let out_md = dir.0.join("out.md");
    let pass = run_cli(&[
        "clearing-tieout",
        "--input",
        pass_in.to_str().unwrap(),
        "--out-json",
        out_json.to_str().unwrap(),
        "--out-md",
        out_md.to_str().unwrap(),
    ]);
    assert_eq!(pass.status.code(), Some(0), "{pass:?}");
    assert!(
        fs::read_to_string(&out_json)
            .unwrap()
            .contains("\"status\": \"PASS\"")
    );
    assert!(
        fs::read_to_string(&out_md)
            .unwrap()
            .contains("not proof of payment to the ATO")
    );
}

#[test]
fn cli_clearing_tieout_review_and_error() {
    let dir = TempDir::new();
    let rev_in = dir.0.join("review.json");
    fs::write(
        &rev_in,
        r#"{"entity_id":"ent_000000000000000a","period_end":"2026-06-30","basis":"year_end","accounts":[{"account_kind":"ato_ica","account_code":"850","gl_balance_cents":40000,"source_balance_cents":35000,"reconciling_items":[]}]}"#,
    )
    .unwrap();
    let rev = run_cli(&["clearing-tieout", "--input", rev_in.to_str().unwrap()]);
    assert_eq!(rev.status.code(), Some(2), "{rev:?}");
    assert!(
        String::from_utf8(rev.stdout)
            .unwrap()
            .contains("\"status\": \"REVIEW\"")
    );

    let err = run_cli(&[
        "clearing-tieout",
        "--input",
        dir.0.join("missing.json").to_str().unwrap(),
    ]);
    assert_eq!(err.status.code(), Some(1), "{err:?}");
}

#[test]
fn cli_clearing_tieout_tied_but_review_exits_two() {
    let dir = TempDir::new();
    let plug_in = dir.0.join("tied-rounding-plug.json");
    fs::write(
        &plug_in,
        concat!(
            r#"{"entity_id":"ent_000000000000000b","period_end":"2026-09-30","basis":"quarterly","accounts":["#,
            r#"{"account_kind":"gst_control","account_code":"820","gst_basis":"accrual","#,
            r#""gl_balance_cents":1450000,"source_balance_cents":1320000,"reconciling_items":["#,
            r#"{"item_id":"GST-001","category":"timing","description":"bas timing adjustment","amount_cents":80000,"evidence_ref":"BAS-2026-Q3"},"#,
            r#"{"item_id":"GST-002","category":"rounding","description":"balance plug","amount_cents":50000}"#,
            r#"]}]}"#
        ),
    )
    .unwrap();
    let res = run_cli(&["clearing-tieout", "--input", plug_in.to_str().unwrap()]);
    assert_eq!(res.status.code(), Some(2), "{res:?}");
    let stdout = String::from_utf8(res.stdout).unwrap();
    assert!(stdout.contains("\"arithmetic_status\": \"TIED\""));
    assert!(stdout.contains("\"status\": \"REVIEW\""));
    assert!(stdout.contains("\"requires_manager_signoff\": true"));
}
