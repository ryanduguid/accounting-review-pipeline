// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::*;
use crate::{
    engine,
    pyjson::{self, Json},
    report,
    test_support::{self, TempDir},
    viewer,
};
use std::fs;

fn tolerance() -> Decimal {
    Decimal::parse("0.01").unwrap()
}

fn copy_pack(tmp: &TempDir, example: &str, name: &str) -> std::path::PathBuf {
    let dir = tmp.join(name);
    test_support::copy_example(example, &dir);
    dir
}

fn minimal_zip(entries: &[&str]) -> Vec<u8> {
    let mut local = Vec::new();
    let mut central = Vec::new();
    for name in entries {
        let offset = local.len() as u32;
        let name_bytes = name.as_bytes();
        let name_len = (name_bytes.len() as u16).to_le_bytes();
        local.extend_from_slice(b"PK\x03\x04");
        local.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        local.extend_from_slice(&[0; 12]);
        local.extend_from_slice(&name_len);
        local.extend_from_slice(&[0, 0]);
        local.extend_from_slice(name_bytes);

        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&name_len);
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = (local.len() as u32).to_le_bytes();
    let cd_size = (central.len() as u32).to_le_bytes();
    let count = (entries.len() as u16).to_le_bytes();
    let mut out = local;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&count);
    out.extend_from_slice(&count);
    out.extend_from_slice(&cd_size);
    out.extend_from_slice(&cd_offset);
    out.extend_from_slice(&[0, 0]);
    out
}

#[test]
fn self_review_contradictions_check_no_with_figures_yes_without_and_required_artefacts() {
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "bas-ready", "bas-contra");
    let review = r#"{
  "preparer_initials": "AB",
  "prepared_on": "2026-04-10",
  "engagement_type": "bas",
  "period_end": "2026-03-31",
  "assertions": {
    "pack_complete": true,
    "tie_outs_done": true,
    "open_items_listed": true,
    "variances_explained": true,
    "self_reviewed": true
  },
  "items": [
    {"name": "gst_sales", "answer": false, "covers": ["1A"]},
    {"name": "cgt_events", "answer": true, "covers": ["9999"], "requires_artefact": "cgt_schedule.csv"},
    {"name": "bank_active", "answer": true, "covers": ["1000"], "requires_artefact": "support.txt"},
    {"name": "zero_label", "answer": false, "covers": ["NO_SUCH"]}
  ]
}"#;
    fs::write(dir.join("self_review.json"), review).unwrap();
    fs::write(dir.join("support.txt"), b"supporting schedule").unwrap();
    let pack = engine::review_pack("bas", &dir, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "NOT_READY");
    let contras: Vec<_> = pack
        .findings
        .iter()
        .filter(|f| f.code == "SELF_REVIEW_CONTRADICTION")
        .collect();
    assert_eq!(contras.len(), 3, "{contras:?}");
    assert!(contras[0].reason.contains("gst_sales") && contras[0].reason.contains("1A="));
    assert!(contras[1].reason.contains("cgt_events") && contras[1].reason.contains("9999"));
    assert!(contras[2].reason.contains("cgt_schedule.csv"));
    assert_eq!(contras[0].evidence.len(), 1);
    assert_eq!(contras[0].evidence[0].file, "self_review.json");
    assert_eq!(contras[0].evidence[0].locator, "item:gst_sales");
}

#[test]
fn self_review_movement_only_tb_account_triggers_contradiction() {
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "month-end-ready", "mov");
    let tb = "\
ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit
2026-06-30,Varrock Ventures Pty Ltd,Assets,100,Operating Bank,1000,100.00,0.00,120000.00,0.00
2026-06-30,Varrock Ventures Pty Ltd,Equity,900,Retained Earnings,3000,0.00,100.00,0.00,120000.00
2026-06-30,Varrock Ventures Pty Ltd,Expenses,550,Clearing Movement,5500,50.00,0.00,0.00,0.00
2026-06-30,Varrock Ventures Pty Ltd,Expenses,551,Clearing Offset,5501,0.00,50.00,0.00,0.00
2026-06-30,Varrock Ventures Pty Ltd,Expenses,552,Dormant Clearing,5502,0.00,0.00,0.00,0.00
";
    fs::write(dir.join("trial_balance.csv"), tb).unwrap();
    let review = r#"{
  "preparer_initials": "CD",
  "prepared_on": "2026-07-05",
  "engagement_type": "month_end",
  "period_end": "2026-06-30",
  "assertions": {
    "pack_complete": true,
    "tie_outs_done": true,
    "open_items_listed": true,
    "variances_explained": true,
    "self_reviewed": true
  },
  "items": [{"name": "clearing", "answer": false, "covers": ["5500", "5502"]}]
}"#;
    fs::write(dir.join("self_review.json"), review).unwrap();
    let pack = engine::review_pack("month_end", &dir, None, tolerance(), &[]).unwrap();
    assert!(
        pack.findings
            .iter()
            .any(|f| f.code == "SELF_REVIEW_CONTRADICTION"
                && f.reason.contains("5500=50.00")
                && !f.reason.contains("5502"))
    );
}

#[test]
fn self_review_loader_rejects_malformed_items_and_schedules() {
    let tmp = TempDir::new();
    let bad_cases = [
        r#""items": "not-a-list""#,
        r#""items": [{}]"#,
        r#""items": [{"name": "", "answer": true, "covers": ["1A"]}]"#,
        r#""items": [{"name": 7, "answer": true, "covers": ["1A"]}]"#,
        r#""items": [{"name": "x", "answer": "yes", "covers": ["1A"]}]"#,
        r#""items": [{"name": "x", "answer": true, "covers": []}]"#,
        r#""items": [{"name": "x", "answer": true, "covers": ["1A"], "requires_artefact": "../bad.csv"}]"#,
        r#""items": [{"name": "x", "answer": true, "covers": ["1A"], "requires_artefact": "sub/file.csv"}]"#,
        r#""schedules": ["unknown_schedule"]"#,
        r#""schedules": "not-a-list""#,
    ];
    for extra in bad_cases {
        let bad = format!(
            "{{\"preparer_initials\":\"CD\",\"prepared_on\":\"2026-07-05\",\"engagement_type\":\"month_end\",\"period_end\":\"2026-06-30\",\"assertions\":{{\"pack_complete\":true,\"tie_outs_done\":true,\"open_items_listed\":true,\"variances_explained\":true,\"self_reviewed\":true}},{extra}}}"
        );
        let path = tmp.join("bad_self_review.json");
        fs::write(&path, bad).unwrap();
        let snap = SourceSnapshot::capture(&path, "self_review").unwrap();
        assert!(
            crate::loader::load_self_review(&snap, "month_end").is_err(),
            "{extra}"
        );
    }
}

const MULTI_BANK_TB: &str = "\
ReportDate,Tenant,Section,AccountID,AccountName,AccountCode,Debit,Credit,YTDDebit,YTDCredit
2026-06-30,Varrock Ventures Pty Ltd,Assets,100,Operating Bank,1000,15000.00,0.00,120000.00,0.00
2026-06-30,Varrock Ventures Pty Ltd,Assets,101,Savings Bank,1001,1000.00,0.00,5000.00,0.00
2026-06-30,Varrock Ventures Pty Ltd,Assets,102,Trust Bank,1002,500.00,0.00,2000.00,0.00
2026-06-30,Varrock Ventures Pty Ltd,Assets,103,Term Deposit,1003,0.00,0.00,3000.00,0.00
2026-06-30,Varrock Ventures Pty Ltd,Assets,104,FX Clearing,1004,0.00,0.00,1000.00,0.00
2026-06-30,Varrock Ventures Pty Ltd,Assets,105,Card Account,1005,0.00,0.00,0.00,0.00
2026-06-30,Varrock Ventures Pty Ltd,Equity,900,Retained Earnings,3000,0.00,16500.00,0.00,131000.00
";

const MULTI_BANK_REC: &str = "\
AccountID,StatementBalance,GLBalance,AsAtDate,Status
100,120000.00,120000.00,2026-06-30,RECONCILED
101,4900.00,5000.00,2026-06-30,DIFFERENCE
102,2000.00,1900.00,,
103,,,2026-06-30,UNVERIFIED
104,1000.00,1000.00,2026-05-31,RECONCILED
";

/// 100 is verified, 101 is marked DIFFERENCE (its break is also `BANK_REC_BREAK`'s)
/// and 102's row has no date; 103's row is marked UNVERIFIED although 103 is not declared, 104's is
/// dated before period end, 105 has no row and 106 is not in the trial balance.
/// 100 is declared twice and checked once.
const DECLARED: &str = r#""bank_accounts": ["106", "105", "104", "101", "100", "100"],"#;

fn replace_in_review(dir: &std::path::Path, from: &str, to: &str) {
    let review = fs::read_to_string(dir.join("self_review.json"))
        .unwrap()
        .replace(from, to);
    fs::write(dir.join("self_review.json"), review).unwrap();
}

fn bank_pack(tmp: &TempDir, example: &str, extra: &str) -> std::path::PathBuf {
    let dir = copy_pack(tmp, example, &format!("{example}-bank"));
    fs::write(dir.join("trial_balance.csv"), MULTI_BANK_TB).unwrap();
    fs::write(dir.join("bank_rec.csv"), MULTI_BANK_REC).unwrap();
    review_without_bank_accounts(&dir);
    replace_in_review(
        &dir,
        "\"period_end\": \"2026-06-30\",",
        &format!("\"period_end\": \"2026-06-30\",\n  {DECLARED}{extra}"),
    );
    dir
}

fn unverified(pack: &ReadinessPack) -> Vec<&Finding> {
    pack.findings
        .iter()
        .filter(|f| f.code == "BANK_REC_UNVERIFIED")
        .collect()
}

#[test]
fn bank_coverage_blocks_year_end_for_each_unverified_declared_account() {
    let tmp = TempDir::new();
    let dir = bank_pack(&tmp, "year-end-ready", "");
    let pack = engine::review_pack("year_end", &dir, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "BLOCKED");
    let found = unverified(&pack);
    let reasons: Vec<_> = found.iter().map(|f| f.reason.as_str()).collect();
    let expected = [
        ("101", "its bank reconciliation row is marked DIFFERENCE"),
        ("103", "its bank reconciliation row is marked UNVERIFIED"),
        (
            "104",
            "its bank reconciliation is dated 2026-05-31, not period_end 2026-06-30",
        ),
        ("105", "no bank reconciliation row was supplied for it"),
        ("106", "the trial balance holds no such AccountID"),
    ];
    assert_eq!(reasons.len(), expected.len(), "{reasons:?}");
    for (finding, (account, reason)) in found.iter().zip(expected) {
        assert_eq!(finding.status, "BLOCKED");
        assert_eq!(
            finding.reason,
            format!(
                "Bank account {account} is unverified at period end: {reason}. No evidence sources were declared searched, so no client statement request was raised."
            )
        );
        assert_eq!(finding.evidence[0].file, "trial_balance.csv");
        assert_eq!(finding.evidence[0].locator, format!("account:{account}"));
    }
}

#[test]
fn bank_coverage_is_not_ready_outside_year_end_and_raises_a_client_query_once_searched() {
    let tmp = TempDir::new();
    let dir = bank_pack(
        &tmp,
        "month-end-ready",
        "\n  \"bank_evidence_searched\": [\"client_folder\", \"mailbox\"],",
    );
    let pack = engine::review_pack("month_end", &dir, None, tolerance(), &[]).unwrap();
    let found = unverified(&pack);
    assert_eq!(found.len(), 5);
    assert!(found.iter().all(|f| f.status == "NOT_READY"));
    assert!(found[3].reason.ends_with(
        "Client query: please supply the period-end bank statement for account 105; searched client_folder, mailbox."
    ));
}

#[test]
fn only_profiles_with_a_bank_rec_slot_accept_bank_accounts_and_bad_status_is_refused() {
    let tmp = TempDir::new();
    let path = tmp.join("self_review.json");
    for key in ["bank_accounts", "bank_evidence_searched"] {
        let review = format!(
            "{{\"preparer_initials\":\"CD\",\"prepared_on\":\"2026-07-05\",\"engagement_type\":\"ias\",\"period_end\":\"2026-06-30\",\"assertions\":{{\"pack_complete\":true,\"tie_outs_done\":true,\"open_items_listed\":true,\"variances_explained\":true,\"self_reviewed\":true}},\"{key}\":[\"100\"]}}"
        );
        fs::write(&path, &review).unwrap();
        let snap = SourceSnapshot::capture(&path, "self_review").unwrap();
        assert!(
            crate::loader::load_self_review(&snap, "ias").is_err(),
            "{key}"
        );
        fs::write(&path, review.replace("\"ias\"", "\"bas\"")).unwrap();
        let snap = SourceSnapshot::capture(&path, "self_review").unwrap();
        assert!(
            crate::loader::load_self_review(&snap, "bas").is_ok(),
            "{key}"
        );
    }

    let bad_rec = tmp.join("bad_bank_rec.csv");
    fs::write(
        &bad_rec,
        "AccountID,StatementBalance,GLBalance,Status\n100,10.00,10.00,BOGUS\n",
    )
    .unwrap();
    let snap = SourceSnapshot::capture(&bad_rec, "bank_rec").unwrap();
    assert!(crate::loader::load_bank_rec(&snap).is_err());
}

fn damaged_year_end_pack(tmp: &TempDir) -> std::path::PathBuf {
    let dir = copy_pack(tmp, "year-end-ready", "ev-ctrl");
    replace_in_review(
        &dir,
        "\"period_end\": \"2026-06-30\",",
        "\"period_end\": \"2026-06-30\",\n  \"schedules\": [\"fixed_assets\", \"loans\", \"loans\"],",
    );
    fs::write(dir.join("loan_schedule.csv"), b"").unwrap();
    fs::write(dir.join("broken.pdf"), b"%PDF-1.4 truncated").unwrap();
    fs::write(
        dir.join("zero_sheets.xlsx"),
        minimal_zip(&["xl/workbook.xml"]),
    )
    .unwrap();
    fs::write(dir.join("stray.txt"), b"unreferenced file").unwrap();
    let matrix = fs::read_to_string(dir.join("tie_out_matrix.csv"))
        .unwrap()
        .replacen(",trial_balance.csv,", ",ledger_export.csv,", 1);
    fs::write(dir.join("tie_out_matrix.csv"), matrix).unwrap();
    fs::write(
        dir.join("ledger_export.csv"),
        b"cited by the tie-out matrix",
    )
    .unwrap();
    dir
}

#[test]
fn pack_evidence_controls_flag_unreferenced_damaged_and_schedule_required_files() {
    let tmp = TempDir::new();
    let dir = damaged_year_end_pack(&tmp);
    let note = dir.join("ack.json");
    fs::write(
        &note,
        r#"{"reviewer_initials":"RV","reviewed_on":"2026-07-05","comment":"checked"}"#,
    )
    .unwrap();
    let pack = engine::review_pack("year_end", &dir, Some(&note), tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "NOT_READY");
    let has = |code: &str, needle: &str| {
        pack.findings
            .iter()
            .any(|f| f.code == code && f.reason.contains(needle))
    };
    assert!(has("MISSING_ARTEFACT", "fixed_asset_register.csv"));
    assert!(has("EMPTY_ARTEFACT", "loan_schedule.csv"));
    let loans = pack.findings.iter().filter(|f| f.slot == "loans").count();
    assert_eq!(loans, 1, "a schedule named twice is checked once");
    assert!(has("DAMAGED_ARTEFACT", "broken.pdf"));
    assert!(has("DAMAGED_ARTEFACT", "zero_sheets.xlsx"));
    assert!(has("UNREFERENCED_EVIDENCE", "stray.txt"));
    assert!(!has("UNREFERENCED_EVIDENCE", "ack.json"));
    assert!(!has("UNREFERENCED_EVIDENCE", "ledger_export.csv"));

    fs::write(dir.join("fixed_asset_register.csv"), b"id,name\n1,Ute\n").unwrap();
    fs::write(dir.join("loan_schedule.csv"), b"id,bal\n1,100.00\n").unwrap();
    fs::remove_file(dir.join("broken.pdf")).unwrap();
    fs::remove_file(dir.join("zero_sheets.xlsx")).unwrap();
    fs::remove_file(dir.join("stray.txt")).unwrap();
    let clean = engine::review_pack("year_end", &dir, Some(&note), tolerance(), &[]).unwrap();
    assert_eq!(clean.status, "READY", "{:?}", clean.findings);
}

#[test]
fn pdf_and_xlsx_structural_validators_accept_intact_and_reject_corrupt_bytes() {
    assert!(pdf_intact(b"%PDF-1.7\nbody\n%%EOF\n"));
    assert!(!pdf_intact(b"NOTPDF\n%%EOF\n"));
    let valid_xlsx = minimal_zip(&["xl/workbook.xml", "xl/worksheets/sheet1.xml"]);
    assert!(xlsx_has_worksheets(&valid_xlsx));
    assert!(!xlsx_has_worksheets(b"short"));
    assert!(!xlsx_has_worksheets(&[
        b'P', b'K', 3, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
    ]));
    let mut bad_cd = valid_xlsx.clone();
    let cd_pos = bad_cd.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    bad_cd[cd_pos] = b'X';
    assert!(!xlsx_has_worksheets(&bad_cd));
    let mut trunc_cd = valid_xlsx;
    trunc_cd[cd_pos + 28] = 250;
    trunc_cd[cd_pos + 29] = 10;
    assert!(!xlsx_has_worksheets(&trunc_cd));
}

#[test]
fn evidence_links_round_trip_through_render_and_detect_csv_or_md_tampering() {
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "bas-ready", "ev-link");
    fs::write(dir.join("extra note.txt"), b"unreferenced").unwrap();
    let pack = engine::review_pack("bas", &dir, None, tolerance(), &[]).unwrap();
    let output = tmp.join("rendered");
    report::write_review_pack(&pack, &output).unwrap();

    let verified = viewer::verify_pack(&output).unwrap();
    assert!(verified.summary.contains("| Evidence |"));
    let sha = &pack.findings.last().unwrap().evidence[0].sha256;
    assert!(
        verified
            .summary
            .contains(&format!("| extra note.txt (file, sha256 {sha}) |"))
    );
    let csv = fs::read_to_string(output.join("findings.csv")).unwrap();
    assert!(csv.contains("evidence_file") && csv.contains("extra note.txt"));
    assert_eq!(report::evidence_markdown(&[]), "-");

    let tamper = |name: &str, file: &str, from: &str, to: &str| {
        let out = tmp.join(name);
        report::write_review_pack(&pack, &out).unwrap();
        let edited = fs::read_to_string(out.join(file))
            .unwrap()
            .replace(from, to);
        fs::write(out.join(file), edited).unwrap();
        viewer::verify_pack(&out).err().unwrap()
    };
    let zeros = "0".repeat(64);
    assert!(
        tamper(
            "bad-csv",
            "findings.csv",
            ",extra note.txt\r\n",
            ",other.txt\r\n"
        )
        .contains("evidence_file disagrees")
    );
    assert!(tamper("bad-sha", "readiness-pack.json", sha, &zeros).contains("evidence disagrees"));
    assert!(
        tamper(
            "bad-md",
            "readiness-summary.md",
            "| extra note.txt (file, sha256 ",
            "| other.txt (file, sha256 ",
        )
        .contains("evidence disagrees")
    );
}

#[test]
fn evidence_validator_rejects_unsafe_paths() {
    for bad in [
        "",
        " leading.txt",
        "../outside.txt",
        "/etc/passwd",
        "a\\b.txt",
        "https://example.com/a.pdf",
        "javascript:alert(1)",
        "data:text/plain,hi",
        "C:file.txt",
        "a//b.txt",
        "./a.txt",
        "a<b>.txt",
    ] {
        assert!(report::validate_evidence_file(bad).is_err(), "{bad}");
    }
    for good in [
        "Bank statement (June).pdf",
        "[draft] notes.txt",
        "sub dir/a b.pdf",
    ] {
        assert!(report::validate_evidence_file(good).is_ok(), "{good}");
    }
}

#[test]
fn evidence_schema_rejects_malformed_json_shapes() {
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "bas-ready", "ev-bad");
    fs::write(dir.join("extra note.txt"), b"unreferenced").unwrap();
    let pack = engine::review_pack("bas", &dir, None, tolerance(), &[]).unwrap();
    let output = tmp.join("rendered");
    report::write_review_pack(&pack, &output).unwrap();
    let raw = fs::read_to_string(output.join("readiness-pack.json")).unwrap();
    let doc = pyjson::loads(&raw).unwrap();
    let sha = "a".repeat(64);
    let link = |f: Json, s: &str, l: &str| {
        Json::Array(vec![Json::object([
            ("file", f),
            ("sha256", Json::str(s)),
            ("locator", Json::str(l)),
        ])])
    };
    let bad_ev_values = [
        Json::Array(Vec::new()),
        Json::Null,
        Json::Array(vec![Json::object([("file", Json::str("a.txt"))])]),
        link(Json::int(1), &sha, "row:1"),
        link(Json::str("../escape.txt"), &sha, "row:1"),
        link(Json::str("ok.txt"), "not-a-sha", "row:1"),
        link(Json::str("ok.txt"), &sha, "   "),
    ];
    for bad_ev in bad_ev_values {
        let mut cloned = doc.clone();
        let finding = &mut cloned.get_mut("findings").unwrap().as_array_mut().unwrap()[0];
        *finding.get_mut("evidence").unwrap() = bad_ev;
        assert!(viewer::verify_schema(&cloned).is_err());
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_pack_file_stops_the_review_instead_of_passing_unchecked() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "bas-ready", "locked");
    let locked = dir.join("locked.txt");
    fs::write(&locked, b"stray").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    // A root runner reads any file; the review must fail exactly when the file is unreadable.
    let readable = fs::read(&locked).is_ok();
    let result = engine::review_pack("bas", &dir, None, tolerance(), &[]);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(result.is_err(), !readable);
    assert!(
        readable
            || result
                .err()
                .unwrap()
                .contains("pack evidence file could not be read")
    );
}

#[cfg(unix)]
#[test]
fn an_unlistable_pack_directory_stops_the_review() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "bas-ready", "unlistable");
    // Write and search but no read: the slots open by name, the listing fails.
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o300)).unwrap();
    let listable = fs::read_dir(&dir).is_ok();
    let result = engine::review_pack("bas", &dir, None, tolerance(), &[]);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(result.is_err(), !listable);
    assert!(
        listable
            || result
                .err()
                .unwrap()
                .contains("pack directory could not be listed")
    );
}

fn review_without_bank_accounts(dir: &std::path::Path) {
    replace_in_review(dir, "\"bank_accounts\": [\"100\"],", "");
}

fn undeclared(pack: &ReadinessPack) -> bool {
    unverified(pack).iter().any(|f| {
        f.reason
            .starts_with("The self-review declares no bank_accounts")
    })
}

#[test]
fn a_year_end_pack_holding_a_bank_account_is_not_ready_without_its_reconciliation() {
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "year-end-ready", "no-bank-rec");
    let ready = engine::review_pack("year_end", &dir, None, tolerance(), &[]).unwrap();
    assert_eq!(ready.status, "READY", "{:?}", ready.findings);

    // A declared account with no bank_rec.csv has no row.
    fs::remove_file(dir.join("bank_rec.csv")).unwrap();
    let pack = engine::review_pack("year_end", &dir, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "BLOCKED");
    let found = unverified(&pack);
    assert_eq!(found.len(), 1);
    assert!(found[0].reason.starts_with(
        "Bank account 100 is unverified at period end: no bank reconciliation row was supplied for it."
    ));
    let not_run = pack.controls_not_run.unwrap();
    assert!(not_run.iter().any(|c| c.slot == "bank_rec"));

    // The example as first shipped: no reconciliation and no declared account.
    review_without_bank_accounts(&dir);
    let pack = engine::review_pack("year_end", &dir, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "BLOCKED");
    assert!(undeclared(&pack));
    let link = &unverified(&pack)[0].evidence[0];
    assert_eq!(
        (link.file.as_str(), link.locator.as_str()),
        ("self_review.json", "key:bank_accounts")
    );

    // An empty list declares nothing either.
    replace_in_review(
        &dir,
        "\"period_end\": \"2026-06-30\",",
        "\"period_end\": \"2026-06-30\", \"bank_accounts\": [],",
    );
    let pack = engine::review_pack("year_end", &dir, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "BLOCKED");
    assert!(undeclared(&pack));
}

#[test]
fn month_end_and_bas_require_reconciled_declared_bank_accounts() {
    let tmp = TempDir::new();
    let month = copy_pack(&tmp, "month-end-ready", "month-no-bank-rec");
    fs::remove_file(month.join("bank_rec.csv")).unwrap();
    let pack = engine::review_pack("month_end", &month, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "NOT_READY");
    assert!(
        pack.findings
            .iter()
            .any(|f| f.code == "MISSING_ARTEFACT" && f.slot == "bank_rec")
    );
    assert!(unverified(&pack).iter().any(|f| f.reason.starts_with(
        "Bank account 100 is unverified at period end: no bank reconciliation row was supplied for it."
    )));
    assert!(!undeclared(&pack));

    let ready = test_support::ready_pack();
    assert_eq!(ready.status, "READY");

    let bas = copy_pack(&tmp, "bas-ready", "bas-no-bank-rec");
    fs::remove_file(bas.join("bank_rec.csv")).unwrap();
    let bas_pack = engine::review_pack("bas", &bas, None, tolerance(), &[]).unwrap();
    assert_eq!(bas_pack.status, "NOT_READY");
    assert!(unverified(&bas_pack).iter().any(|f| f.reason.starts_with(
        "Bank account 100 is unverified at period end: no bank reconciliation row was supplied for it."
    )));
    assert!(
        bas_pack
            .controls_not_run
            .unwrap()
            .iter()
            .any(|c| c.slot == "bank_rec")
    );
}

#[test]
fn month_end_and_bas_require_declared_bank_accounts() {
    for (profile, example, period_end) in [
        ("month_end", "month-end-ready", "2026-06-30"),
        ("bas", "bas-ready", "2026-03-31"),
    ] {
        for remove_rec in [false, true] {
            let tmp = TempDir::new();
            let dir = copy_pack(&tmp, example, &format!("{profile}-{remove_rec}"));
            if remove_rec {
                fs::remove_file(dir.join("bank_rec.csv")).unwrap();
            }
            review_without_bank_accounts(&dir);
            let pack = engine::review_pack(profile, &dir, None, tolerance(), &[]).unwrap();
            assert_eq!(pack.status, "NOT_READY", "{profile}/{remove_rec}");
            assert!(undeclared(&pack), "{profile}/{remove_rec}");
            let link = &unverified(&pack)[0].evidence[0];
            assert_eq!(
                (link.file.as_str(), link.locator.as_str()),
                ("self_review.json", "key:bank_accounts")
            );
        }

        let tmp = TempDir::new();
        let dir = copy_pack(&tmp, example, &format!("{profile}-empty-bank"));
        let review = fs::read_to_string(dir.join("self_review.json"))
            .unwrap()
            .replace(
                &format!("\"period_end\": \"{period_end}\",\n  \"bank_accounts\": [\"100\"],"),
                &format!("\"period_end\": \"{period_end}\",\n  \"bank_accounts\": [],"),
            );
        assert!(review.contains("\"bank_accounts\": []"), "{review}");
        fs::write(dir.join("self_review.json"), review).unwrap();
        let pack = engine::review_pack(profile, &dir, None, tolerance(), &[]).unwrap();
        assert_eq!(pack.status, "NOT_READY", "{profile}");
        assert!(undeclared(&pack), "{profile}");
    }
}

#[test]
fn bas_checks_declared_accounts_and_ias_does_not_require_bank_accounts() {
    let tmp = TempDir::new();
    let extra = copy_pack(&tmp, "bas-ready", "bas-second-bank");
    replace_in_review(
        &extra,
        "\"bank_accounts\": [\"100\"]",
        "\"bank_accounts\": [\"100\", \"101\"]",
    );
    let pack = engine::review_pack("bas", &extra, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "NOT_READY");
    assert!(unverified(&pack).iter().any(|f| {
        f.reason
            .starts_with("Bank account 101 is unverified at period end:")
    }));

    let ias = test_support::review("ias", &test_support::examples().join("ias-ready")).unwrap();
    assert_eq!(ias.status, "READY", "{:?}", ias.findings);
}

#[test]
fn an_undeclared_unreconciled_bank_account_blocks_year_end() {
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "year-end-ready", "second-bank");
    // A second bank account, 101, which bank_rec.csv does not reconcile.
    let tb = fs::read_to_string(dir.join("trial_balance.csv"))
        .unwrap()
        .replace("0.00,180000.00\n", "0.00,185000.00\n")
        + "2026-06-30,Varrock Ventures Pty Ltd,Assets,101,Savings Bank,1010,0.00,0.00,5000.00,0.00\n";
    fs::write(dir.join("trial_balance.csv"), tb).unwrap();
    review_without_bank_accounts(&dir);
    let pack = engine::review_pack("year_end", &dir, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "BLOCKED", "{:?}", pack.findings);
    assert!(undeclared(&pack));

    replace_in_review(
        &dir,
        "\"period_end\": \"2026-06-30\",",
        "\"period_end\": \"2026-06-30\", \"bank_accounts\": [\"100\", \"101\"],",
    );
    let pack = engine::review_pack("year_end", &dir, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "BLOCKED", "{:?}", pack.findings);
    let found = unverified(&pack);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0]
            .reason
            .starts_with("Bank account 101 is unverified")
    );
}

#[test]
fn a_bank_rec_row_marked_difference_is_not_a_verified_reconciliation() {
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "month-end-ready", "difference");
    fs::write(
        dir.join("bank_rec.csv"),
        "AccountID,StatementBalance,GLBalance,Status\n100,120000.00,120000.00,DIFFERENCE\n",
    )
    .unwrap();
    let pack = engine::review_pack("month_end", &dir, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "NOT_READY");
    let found = unverified(&pack);
    assert_eq!(found.len(), 1);
    assert!(
        found[0]
            .reason
            .contains("its bank reconciliation row is marked DIFFERENCE")
    );
}

#[test]
fn a_pack_file_with_spaces_and_parentheses_round_trips_through_view_queue_and_compare() {
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "bas-ready", "bracketed");
    let name = "Bank statement (June) [scan].pdf";
    fs::write(dir.join(name), b"not a pdf").unwrap();
    let pack = engine::review_pack("bas", &dir, None, tolerance(), &[]).unwrap();
    let cited: Vec<_> = pack
        .findings
        .iter()
        .filter(|f| f.evidence.iter().any(|e| e.file == name))
        .map(|f| f.code.as_str())
        .collect();
    assert_eq!(cited, ["DAMAGED_ARTEFACT", "UNREFERENCED_EVIDENCE"]);
    let output = tmp.join("rendered");
    report::write_review_pack(&pack, &output).unwrap();
    let verified = viewer::verify_pack(&output).unwrap();
    assert!(verified.summary.contains(&report::md_cell(name)));
    let options = crate::queue::Options {
        status: None,
        summary: false,
    };
    crate::queue::render_queue(std::slice::from_ref(&output), &options).unwrap();
    crate::comparison::compare_packs(&output, &output).unwrap();

    // A self-review item may cite the same name.
    let snap_path = tmp.join("self_review.json");
    fs::write(&snap_path, self_review_citing(name)).unwrap();
    let snap = SourceSnapshot::capture(&snap_path, "self_review").unwrap();
    crate::loader::load_self_review(&snap, "bas").unwrap();
}

#[test]
fn a_pack_file_no_reader_could_cite_stops_the_review() {
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "bas-ready", "uncitable");
    fs::write(dir.join(" leading.txt"), b"stray").unwrap();
    let error = engine::review_pack("bas", &dir, None, tolerance(), &[]).unwrap_err();
    assert_eq!(
        error,
        "pack file ' leading.txt' cannot be cited as evidence: it must be a safe relative path inside the pack. Rename it."
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_pack_file_is_inspected_as_the_file_it_names() {
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "bas-ready", "linked");
    let target = tmp.join("outside.pdf");
    fs::write(&target, b"not a pdf").unwrap();
    std::os::unix::fs::symlink(&target, dir.join("linked.pdf")).unwrap();
    let pack = engine::review_pack("bas", &dir, None, tolerance(), &[]).unwrap();
    for code in ["DAMAGED_ARTEFACT", "UNREFERENCED_EVIDENCE"] {
        assert!(
            pack.findings
                .iter()
                .any(|f| f.code == code && f.evidence[0].file == "linked.pdf"),
            "{code}"
        );
    }
}

fn self_review_citing(artefact: &str) -> String {
    let escaped = artefact.replace('\\', "\\\\");
    format!(
        "{{\"preparer_initials\":\"CD\",\"prepared_on\":\"2026-07-05\",\"engagement_type\":\"bas\",\"period_end\":\"2026-06-30\",\"assertions\":{{\"pack_complete\":true,\"tie_outs_done\":true,\"open_items_listed\":true,\"variances_explained\":true,\"self_reviewed\":true}},\"items\":[{{\"name\":\"n\",\"answer\":false,\"covers\":[\"zz\"],\"requires_artefact\":\"{escaped}\"}}]}}"
    )
}

#[test]
fn the_schema_pattern_for_requires_artefact_accepts_exactly_what_the_loader_accepts() {
    let schema = fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/self_review.json"),
    )
    .unwrap();
    let schema = pyjson::loads(&schema).unwrap();
    let pattern = schema
        .at("properties")
        .at("items")
        .at("items")
        .at("properties")
        .at("requires_artefact")
        .at("pattern")
        .as_pystr()
        .unwrap()
        .to_utf8()
        .unwrap();
    let pattern = regex_lite::Regex::new(&pattern).unwrap();
    let tmp = TempDir::new();
    let path = tmp.join("self_review.json");
    for (case, accepted) in [
        ("a.csv", true),
        ("Bank statement (June).pdf", true),
        ("[draft] notes.txt", true),
        (" padded.csv ", true),
        ("x", true),
        ("a.", true),
        (".a", true),
        ("...", true),
        ("sub/file.csv", false),
        ("../x.csv", false),
        ("a\\b.csv", false),
        ("/abs.csv", false),
        ("C:file.csv", false),
        ("https://example.com/a.pdf", false),
        ("a<b>.csv", false),
        (".", false),
        ("..", false),
        (" .. ", false),
        ("", false),
        ("   ", false),
    ] {
        fs::write(&path, self_review_citing(case)).unwrap();
        let snap = SourceSnapshot::capture(&path, "self_review").unwrap();
        let loads = crate::loader::load_self_review(&snap, "bas").is_ok();
        assert_eq!(loads, accepted, "loader on {case:?}");
        assert_eq!(pattern.is_match(case), accepted, "schema on {case:?}");
    }
}

#[test]
fn bank_coverage_without_a_trial_balance_cites_no_trial_balance_evidence() {
    let tmp = TempDir::new();
    let dir = bank_pack(&tmp, "year-end-ready", "");
    fs::remove_file(dir.join("trial_balance.csv")).unwrap();
    let pack = engine::review_pack("year_end", &dir, None, tolerance(), &[]).unwrap();
    let found = unverified(&pack);
    assert!(!found.is_empty());
    assert!(found.iter().all(|f| f.evidence.is_empty()), "{found:?}");
}

#[test]
fn a_cited_pdf_is_checked_without_an_unreferenced_finding_and_folders_are_skipped() {
    let tmp = TempDir::new();
    let dir = copy_pack(&tmp, "bas-ready", "cited");
    fs::write(
        dir.join("self_review.json"),
        self_review_citing("cited.pdf"),
    )
    .unwrap();
    fs::write(dir.join("cited.pdf"), b"not a pdf").unwrap();
    fs::create_dir(dir.join("folder")).unwrap();
    let pack = engine::review_pack("bas", &dir, None, tolerance(), &[]).unwrap();
    let cites = |code: &str, file: &str| {
        pack.findings
            .iter()
            .any(|f| f.code == code && f.evidence.iter().any(|e| e.file == file))
    };
    assert!(cites("DAMAGED_ARTEFACT", "cited.pdf"));
    assert!(!cites("UNREFERENCED_EVIDENCE", "cited.pdf"));
    assert!(!pack.findings.iter().any(|f| f.reason.contains("folder")));
}

fn codes_of(pack: &ReadinessPack) -> Vec<&str> {
    pack.findings.iter().map(|f| f.code.as_str()).collect()
}

#[test]
fn bas_metadata_missing_is_reported_separately_for_method_and_stage() {
    let tmp = TempDir::new();
    let both = copy_pack(&tmp, "bas-ready", "missing-both");
    replace_in_review(&both, "\"reporting_method\": \"simpler\",\n", "");
    replace_in_review(&both, "\"submission_stage\": \"draft\",\n", "");
    let pack = engine::review_pack("bas", &both, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "NOT_READY");
    assert_eq!(
        codes_of(&pack),
        ["BAS_METADATA_MISSING", "BAS_METADATA_MISSING"]
    );
    assert_eq!(pack.findings[0].evidence[0].locator, "key:reporting_method");
    assert_eq!(pack.findings[1].evidence[0].locator, "key:submission_stage");

    let one = copy_pack(&tmp, "bas-ready", "missing-stage");
    replace_in_review(&one, "\"submission_stage\": \"draft\",\n", "");
    let pack = engine::review_pack("bas", &one, None, tolerance(), &[]).unwrap();
    assert_eq!(codes_of(&pack), ["BAS_METADATA_MISSING"]);
    assert_eq!(pack.findings[0].evidence[0].locator, "key:submission_stage");
}

#[test]
fn bas_reporting_method_and_stage_conflicts_are_checked_separately() {
    let tmp = TempDir::new();
    // Simpler declared with Full-BAS-only labels (G2, G10, G11) -> conflict, not missing.
    let simpler_bad = copy_pack(&tmp, "bas-ready", "simpler-conflict");
    fs::write(
        simpler_bad.join("activity_statement.csv"),
        "Label,Amount\nG1,110000.00\nG2,5000.00\nG10,1100.00\n1A,10000.00\n1B,2500.00\n",
    )
    .unwrap();
    let pack = engine::review_pack("bas", &simpler_bad, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "NOT_READY");
    assert_eq!(codes_of(&pack), ["BAS_REPORTING_METHOD_CONFLICT"]);
    assert!(pack.findings[0].reason.contains("G2, G10"));
    assert_eq!(pack.findings[0].evidence[1].locator, "label:G2");

    // Full declared on Simpler-only labels -> conflict; supplying G1, G10, G11 clears it.
    let full_pack = copy_pack(&tmp, "bas-ready", "full-method");
    replace_in_review(
        &full_pack,
        "\"reporting_method\": \"simpler\"",
        "\"reporting_method\": \"full\"",
    );
    let conflict = engine::review_pack("bas", &full_pack, None, tolerance(), &[]).unwrap();
    assert_eq!(codes_of(&conflict), ["BAS_REPORTING_METHOD_CONFLICT"]);
    assert!(conflict.findings[0].reason.contains("G1, G10, G11"));
    assert_eq!(conflict.findings[0].evidence[1].locator, "file");

    fs::write(
        full_pack.join("activity_statement.csv"),
        "Label,Amount\nG1,110000.00\nG10,5500.00\nG11,22000.00\n1A,10000.00\n1B,2500.00\n",
    )
    .unwrap();
    let ready = engine::review_pack("bas", &full_pack, None, tolerance(), &[]).unwrap();
    assert_eq!(ready.status, "READY");
    assert!(ready.findings.is_empty());

    // Lodged stage conflicts with pre-lodgement review gating, independent of method.
    let lodged = copy_pack(&tmp, "bas-ready", "lodged-copy");
    replace_in_review(
        &lodged,
        "\"submission_stage\": \"draft\"",
        "\"submission_stage\": \"lodged\"",
    );
    let pack = engine::review_pack("bas", &lodged, None, tolerance(), &[]).unwrap();
    assert_eq!(pack.status, "NOT_READY");
    assert_eq!(codes_of(&pack), ["BAS_SUBMISSION_STAGE_CONFLICT"]);
    assert_eq!(pack.findings[0].evidence[0].locator, "key:submission_stage");

    // Missing method + lodged stage emits both codes separately.
    replace_in_review(&lodged, "\"reporting_method\": \"simpler\",\n", "");
    let both = engine::review_pack("bas", &lodged, None, tolerance(), &[]).unwrap();
    assert_eq!(
        codes_of(&both),
        ["BAS_METADATA_MISSING", "BAS_SUBMISSION_STAGE_CONFLICT"]
    );
}

#[test]
fn bas_method_conflict_skips_when_activity_statement_is_missing() {
    let tmp = TempDir::new();
    let no_stmt = copy_pack(&tmp, "bas-ready", "missing-activity");
    fs::remove_file(no_stmt.join("activity_statement.csv")).unwrap();
    let missing_stmt = engine::review_pack("bas", &no_stmt, None, tolerance(), &[]).unwrap();
    assert!(!codes_of(&missing_stmt).contains(&"BAS_REPORTING_METHOD_CONFLICT"));
    assert!(codes_of(&missing_stmt).contains(&"MISSING_ARTEFACT"));
}

#[test]
fn bas_metadata_loader_rejects_bad_values_and_non_bas_profiles() {
    let tmp = TempDir::new();
    let path = tmp.join("self_review.json");
    let base =
        fs::read_to_string(test_support::examples().join("bas-ready/self_review.json")).unwrap();
    for (from, to, expected) in [
        ("\"simpler\"", "123", "reporting_method must be a string."),
        (
            "\"simpler\"",
            "\"quarterly\"",
            "reporting_method must be one of simpler, full; got 'quarterly'.",
        ),
        ("\"draft\"", "true", "submission_stage must be a string."),
        (
            "\"draft\"",
            "\"amended\"",
            "submission_stage must be one of draft, lodged; got 'amended'.",
        ),
    ] {
        fs::write(&path, base.replace(from, to)).unwrap();
        let snap = SourceSnapshot::capture(&path, "self_review").unwrap();
        let err = crate::loader::load_self_review(&snap, "bas").unwrap_err();
        assert!(err.contains(expected), "{err}");
    }
    for (profile, example) in [
        ("ias", "ias-ready"),
        ("month_end", "month-end-ready"),
        ("year_end", "year-end-ready"),
    ] {
        let src = fs::read_to_string(
            test_support::examples().join(format!("{example}/self_review.json")),
        )
        .unwrap();
        for key in [
            "\"reporting_method\": \"simpler\"",
            "\"submission_stage\": \"draft\"",
        ] {
            let edited = src.replace("\"assertions\":", &format!("{key},\n  \"assertions\":"));
            fs::write(&path, edited).unwrap();
            let snap = SourceSnapshot::capture(&path, "self_review").unwrap();
            let err = crate::loader::load_self_review(&snap, profile).unwrap_err();
            assert!(err.contains("self-review must contain exactly"), "{err}");
        }
    }
}
