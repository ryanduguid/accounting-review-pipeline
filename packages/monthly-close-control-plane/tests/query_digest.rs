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
            "mccp-query-digest-{}-{}",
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
fn cli_query_digest_help_and_empty_pass() {
    let help = run_cli(&["query-digest", "--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(help.stdout)
            .unwrap()
            .replace("\r\n", "\n"),
        include_str!("../src/help/query-digest-help.txt")
    );
    let dir = TempDir::new();
    let empty_in = dir.0.join("empty.json");
    fs::write(&empty_in, r#"{"schema_version":1,"queries":[]}"#).unwrap();
    let out_j = dir.0.join("pass.json");
    let out_m = dir.0.join("pass.md");
    let res = run_cli(&[
        "query-digest",
        "--input",
        empty_in.to_str().unwrap(),
        "--out-json",
        out_j.to_str().unwrap(),
        "--out-md",
        out_m.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(0), "{res:?}");
    let json_text = fs::read_to_string(&out_j).unwrap();
    assert!(json_text.contains("\"status\": \"PASS\""));
    assert!(json_text.contains("\"draft_only\": true"));
    assert!(json_text.contains("\"practitioner_review_required\": true"));
    assert!(json_text.contains("\"evidence_sha256\""));
    assert!(
        fs::read_to_string(&out_m)
            .unwrap()
            .contains("Zero open queries require practitioner follow-up.")
    );
}

#[test]
fn cli_query_digest_multi_entity_draft_ready_sorted() {
    let dir = TempDir::new();
    let wp1 = dir.0.join("wp1.json");
    let wp2 = dir.0.join("wp2.json");
    fs::write(
        &wp1,
        concat!(
            r#"{"schema_version":1,"entity_id":"ENT-002","tenant_id":"TNT-002","period_end":"2026-06-30","source_control":"clearing_tieout","exceptions":["#,
            r#"{"query_id":"Q-020","status":"REVIEW","account_code":"820","action_required":"confirm unpaid GST variance"}, "#,
            r#"{"query_id":"Q-010","status":"BLOCKED","account_code":"850","action_required":"supply ATO ICA remittance receipt"}]}"#
        ),
    )
    .unwrap();
    fs::write(
        &wp2,
        concat!(
            r#"{"schema_version":1,"queries":["#,
            r#"{"query_id":"Q-002","entity_id":"ENT-001","tenant_id":"TNT-001","period":"2026-06-30","severity":"LOW","source_control":"bas","question":"confirm fuel tax credit"}, "#,
            r#"{"query_id":"Q-001","entity_id":"ENT-001","tenant_id":"TNT-001","period":"2026-06-30","severity":"HIGH","source_control":"bank_prep","question":"supply june bank statement","evidence_requested":"closing bank statement"}]}"#
        ),
    )
    .unwrap();
    let out_j = dir.0.join("draft.json");
    let out_m = dir.0.join("draft.md");
    let res = run_cli(&[
        "query-digest",
        "--input",
        wp1.to_str().unwrap(),
        "--input",
        wp2.to_str().unwrap(),
        "--out-json",
        out_j.to_str().unwrap(),
        "--out-md",
        out_m.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(2), "{res:?}");
    let json_text = fs::read_to_string(&out_j).unwrap();
    let md_text = fs::read_to_string(&out_m).unwrap();
    assert!(json_text.contains("\"status\": \"REVIEW\""));
    assert!(json_text.contains("\"digest_state\": \"DRAFT_READY\""));
    assert!(json_text.contains("\"draft_only\": true"));
    assert!(json_text.contains("\"practitioner_review_required\": true"));
    let pos_ent1 = md_text.find("ENT-001").unwrap();
    let pos_ent2 = md_text.find("ENT-002").unwrap();
    assert!(pos_ent1 < pos_ent2);
    assert!(md_text.find("Q-001").unwrap() < md_text.find("Q-002").unwrap());
    assert!(md_text.find("Q-010").unwrap() < md_text.find("Q-020").unwrap());
}

#[test]
fn cli_query_digest_rejects_pii_and_preserves_existing_outputs() {
    let dir = TempDir::new();
    let existing_j = dir.0.join("existing.json");
    let existing_m = dir.0.join("existing.md");
    fs::write(&existing_j, "{\"sentinel\":1}\n").unwrap();
    fs::write(&existing_m, "# Sentinel\n").unwrap();
    let tfn_val = format!("{}{}{}", "123", "456", "782");
    let bsb_val = format!("{}{}{}", "062", "-", "000");
    let pii_in = dir.0.join("pii.json");
    fs::write(
        &pii_in,
        format!(
            r#"{{"schema_version":1,"Secret_Alice_Field":1,"queries":[{{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"LOW","source_control":"bas","question":"check {tfn_val} and {bsb_val}"}}]}}"#,
        ),
    )
    .unwrap();
    let res = run_cli(&[
        "query-digest",
        "--input",
        pii_in.to_str().unwrap(),
        "--out-json",
        existing_j.to_str().unwrap(),
        "--out-md",
        existing_m.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(1), "{res:?}");
    assert!(res.stdout.is_empty());
    let stderr = String::from_utf8(res.stderr).unwrap();
    assert!(!stderr.contains("Secret_Alice_Field"));
    assert!(!stderr.contains(&tfn_val));
    assert!(!stderr.contains(&bsb_val));
    assert_eq!(
        fs::read_to_string(&existing_j).unwrap(),
        "{\"sentinel\":1}\n"
    );
    assert_eq!(fs::read_to_string(&existing_m).unwrap(), "# Sentinel\n");
}

#[test]
fn cli_query_digest_rejects_pii_value_and_leaves_fresh_output_unwritten() {
    let dir = TempDir::new();
    let fresh_j = dir.0.join("fresh.json");
    let tfn_val = format!("{}{}{}", "123", "456", "782");
    let bsb_val = format!("{}{}{}", "062", "-", "000");
    let bad_val = dir.0.join("bad_val.json");
    fs::write(
        &bad_val,
        format!(
            r#"{{"schema_version":1,"queries":[{{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"HIGH","source_control":"bas","question":"remit to {tfn_val} via {bsb_val}"}}]}}"#
        ),
    )
    .unwrap();
    let res = run_cli(&[
        "query-digest",
        "--input",
        bad_val.to_str().unwrap(),
        "--out-json",
        fresh_j.to_str().unwrap(),
    ]);
    assert_eq!(res.status.code(), Some(1));
    assert!(res.stdout.is_empty());
    let stderr = String::from_utf8(res.stderr).unwrap();
    assert!(!stderr.contains(&tfn_val));
    assert!(!stderr.contains(&bsb_val));
    assert!(!fresh_j.exists());
}

#[test]
fn cli_query_digest_escapes_markdown_and_rejects_overlap() {
    let dir = TempDir::new();
    let md_in = dir.0.join("md_escape.json");
    fs::write(
        &md_in,
        concat!(
            r#"{"schema_version":1,"queries":[{"query_id":"Q-001","entity_id":"ENT-001","tenant_id":"TNT-001","period":"2026-06-30","severity":"REVIEW","source_control":"bas","#,
            r#""question":"~~draft~~ <script>alert(1)</script> [link](https://example.invalid) | *x* _y_ `z`"}]}"#
        ),
    )
    .unwrap();
    let out_m = dir.0.join("escaped.md");
    let ok = run_cli(&[
        "query-digest",
        "--input",
        md_in.to_str().unwrap(),
        "--out-md",
        out_m.to_str().unwrap(),
    ]);
    assert_eq!(ok.status.code(), Some(2), "{ok:?}");
    let md = fs::read_to_string(&out_m).unwrap();
    assert!(!md.contains("<script>"));
    assert!(md.contains(r"\~\~draft\~\~"));
    assert!(md.contains(r"https\://example\.invalid"));

    let overlap = run_cli(&[
        "query-digest",
        "--input",
        md_in.to_str().unwrap(),
        "--out-json",
        md_in.to_str().unwrap(),
    ]);
    assert_eq!(overlap.status.code(), Some(1));
    assert!(overlap.stdout.is_empty());
}

#[test]
fn cli_query_digest_rejects_duplicate_query_ids() {
    let dir = TempDir::new();
    let dup_in = dir.0.join("dup.json");
    fs::write(
        &dup_in,
        concat!(
            r#"{"schema_version":1,"queries":["#,
            r#"{"query_id":"Q-001","entity_id":"ENT-001","tenant_id":"TNT-001","period":"2026-06-30","severity":"HIGH","source_control":"bas","question":"first"}, "#,
            r#"{"query_id":"Q-001","entity_id":"ENT-001","tenant_id":"TNT-001","period":"2026-06-30","severity":"LOW","source_control":"bas","question":"second"}]}"#
        ),
    )
    .unwrap();
    let dup = run_cli(&["query-digest", "--input", dup_in.to_str().unwrap()]);
    assert_eq!(dup.status.code(), Some(1));
    assert!(dup.stdout.is_empty());
    assert!(
        String::from_utf8(dup.stderr)
            .unwrap()
            .contains("duplicate query_id detected within entity")
    );
}

#[cfg(unix)]
#[test]
fn cli_query_digest_rejects_symlinks() {
    let dir = TempDir::new();
    let real_dir = dir.0.join("real_dir");
    fs::create_dir_all(&real_dir).unwrap();
    let target = real_dir.join("real.json");
    fs::write(&target, r#"{"schema_version":1,"queries":[]}"#).unwrap();
    let link = dir.0.join("sym.json");
    let sym_dir = dir.0.join("sym_dir");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    std::os::unix::fs::symlink(&real_dir, &sym_dir).unwrap();
    for args in [
        vec!["query-digest", "--input", link.to_str().unwrap()],
        vec![
            "query-digest",
            "--input",
            target.to_str().unwrap(),
            "--out-json",
            link.to_str().unwrap(),
        ],
        vec![
            "query-digest",
            "--input",
            sym_dir.join("real.json").to_str().unwrap(),
        ],
        vec![
            "query-digest",
            "--input",
            target.to_str().unwrap(),
            "--out-json",
            sym_dir.join("out.json").to_str().unwrap(),
        ],
        vec![
            "query-digest",
            "--input",
            target.to_str().unwrap(),
            "--out-md",
            sym_dir.join("out.md").to_str().unwrap(),
        ],
    ] {
        let res = run_cli(&args);
        assert_eq!(res.status.code(), Some(1), "{res:?}");
        assert!(res.stdout.is_empty());
        let err = String::from_utf8(res.stderr).unwrap();
        assert!(!err.contains("sym_dir"));
        assert!(!err.contains("sym.json"));
    }
}

#[test]
fn cli_query_digest_sanitises_argument_errors() {
    let dir = TempDir::new();
    let empty_in = dir.0.join("empty.json");
    fs::write(&empty_in, r#"{"schema_version":1,"queries":[]}"#).unwrap();
    let bad_cli_cases = [
        vec!["query-digest", "--secret-unknown-flag", "secret-val"],
        vec![
            "--secret-top-flag",
            "query-digest",
            "--input",
            empty_in.to_str().unwrap(),
        ],
        vec!["query-digest", "--input"],
    ];
    for args in bad_cli_cases {
        let res = run_cli(&args);
        assert_eq!(res.status.code(), Some(1), "{res:?}");
        assert!(res.stdout.is_empty());
        let err = String::from_utf8(res.stderr).unwrap();
        assert!(!err.contains("secret-unknown-flag"));
        assert!(!err.contains("secret-val"));
        assert!(!err.contains("secret-top-flag"));
        assert!(err.contains("invalid or unrecognised query-digest arguments"));
    }
}

#[test]
fn cli_query_digest_sanitises_io_errors() {
    let dir = TempDir::new();
    let empty_in = dir.0.join("empty.json");
    fs::write(&empty_in, r#"{"schema_version":1,"queries":[]}"#).unwrap();
    let miss_in = run_cli(&[
        "query-digest",
        "--input",
        dir.0.join("secret_missing_in.json").to_str().unwrap(),
    ]);
    assert_eq!(miss_in.status.code(), Some(1));
    assert!(miss_in.stdout.is_empty());
    assert!(
        !String::from_utf8(miss_in.stderr)
            .unwrap()
            .contains("secret_missing_in")
    );
    let secret_dir = dir.0.join("secret_out_dir");
    fs::create_dir_all(&secret_dir).unwrap();
    let bad_out = run_cli(&[
        "query-digest",
        "--input",
        empty_in.to_str().unwrap(),
        "--out-json",
        secret_dir.to_str().unwrap(),
    ]);
    assert_eq!(bad_out.status.code(), Some(1));
    assert!(bad_out.stdout.is_empty());
    assert!(
        !String::from_utf8(bad_out.stderr)
            .unwrap()
            .contains("secret_out_dir")
    );
}

#[test]
fn cli_query_digest_rejects_empty_isolation_conflict_and_numeric_tfn() {
    let dir = TempDir::new();
    let wp_a = dir.0.join("wp_a.json");
    let wp_b = dir.0.join("wp_b.json");
    fs::write(
        &wp_a,
        r#"{"schema_version":1,"entity_id":"ENT-1","tenant_id":"TNT-1","queries":[]}"#,
    )
    .unwrap();
    fs::write(
        &wp_b,
        r#"{"schema_version":1,"entity_id":"ENT-1","tenant_id":"TNT-2","queries":[]}"#,
    )
    .unwrap();
    let iso = run_cli(&[
        "query-digest",
        "--input",
        wp_a.to_str().unwrap(),
        "--input",
        wp_b.to_str().unwrap(),
    ]);
    assert_eq!(iso.status.code(), Some(1));
    assert!(iso.stdout.is_empty());

    let tfn_num = format!("{}{}{}", "123", "456", "782");
    let pii_in = dir.0.join("num_tfn.json");
    fs::write(
        &pii_in,
        format!(
            r#"{{"schema_version":1,"summary":{{"nested":{{"tax_ref":{tfn_num}}}}},"queries":[]}}"#
        ),
    )
    .unwrap();
    let pii = run_cli(&["query-digest", "--input", pii_in.to_str().unwrap()]);
    assert_eq!(pii.status.code(), Some(1));
    assert!(pii.stdout.is_empty());
    assert!(!String::from_utf8(pii.stderr).unwrap().contains(&tfn_num));
}

#[test]
fn cli_query_digest_escapes_html_entities_and_bare_domains_in_md() {
    let dir = TempDir::new();
    let esc_in = dir.0.join("esc.json");
    let esc_md = dir.0.join("esc.md");
    fs::write(
        &esc_in,
        concat!(
            r#"{"schema_version":1,"queries":[{"query_id":"Q-1","entity_id":"ENT-1","tenant_id":"TNT-1","period":"2026-06","severity":"REVIEW","source_control":"bas","#,
            r#""question":"check &rlm; &#x202e; www.example.invalid"}]}"#
        ),
    )
    .unwrap();
    let ok = run_cli(&[
        "query-digest",
        "--input",
        esc_in.to_str().unwrap(),
        "--out-md",
        esc_md.to_str().unwrap(),
    ]);
    assert_eq!(ok.status.code(), Some(2), "{ok:?}");
    let md = fs::read_to_string(&esc_md).unwrap();
    assert!(md.contains(r"check \&rlm; \&#x202e; www\.example\.invalid"));
}
