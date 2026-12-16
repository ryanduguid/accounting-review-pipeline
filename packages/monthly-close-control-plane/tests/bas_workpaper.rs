// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! `close-control bas`, run on the fabricated example ledger as a reviewer
//! would.

#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;

use monthly_close_control_plane::pyjson::{self, Json};
use std::{path::PathBuf, process::Output};

const BIN: &str = env!("CARGO_BIN_EXE_close-control");

fn example(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(name)
        .to_str()
        .unwrap()
        .to_owned()
}

fn bas(extra: &[&str]) -> Output {
    child_profile::command(BIN)
        .arg("bas")
        .args([
            "--ledger",
            &example("bas_ledger.csv"),
            "--tax-codes",
            &example("bas_tax_codes.csv"),
            "--currency",
            "AUD",
            "--period-start",
            "2026-07-01",
            "--period-end",
            "2026-09-30",
        ])
        .args(extra)
        .output()
        .unwrap()
}

fn text(value: &Json) -> String {
    value.as_pystr().unwrap().to_utf8().unwrap()
}

#[test]
fn the_example_ledger_drafts_every_label_and_blocks_on_its_unmapped_row() {
    let payroll = example("payroll.csv");
    let output = bas(&["--basis", "accruals", "--payroll", &payroll]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let result = pyjson::loads(&String::from_utf8(output.stdout).unwrap()).unwrap();
    assert!(result.at("status").is_str("BLOCKED"));
    let labels: Vec<_> = result
        .at("labels")
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            let rows: Vec<_> = item
                .at("rows")
                .as_array()
                .unwrap()
                .iter()
                .map(text)
                .collect();
            format!(
                "{} {} {}",
                text(item.at("label")),
                text(item.at("amount")),
                rows.join(" ")
            )
        })
        .collect();
    assert_eq!(
        labels,
        [
            "G1 8610.00 S-1 S-5 S-2 S-3 S-4 S-6",
            "G2 5000.00 S-3",
            "G3 300.00 S-4",
            "G10 2750.00 P-2",
            "G11 825.00 P-1 P-3 P-4",
            "1A 290.00 S-1 S-2 S-6",
            "1B 280.00 P-1 P-2",
            "W1 8533.08 payroll row 2 payroll row 3 payroll row 4 payroll row 5",
            "W2 1242.00 payroll row 2 payroll row 3 payroll row 4 payroll row 5",
        ]
    );
    let unplaced = &result.at("unplaced").as_array().unwrap()[0];
    assert_eq!(text(unplaced.at("line_id")), "U-1");
    assert!(result.at("findings").as_array().unwrap().is_empty());
    assert_eq!(
        pyjson::canonical(result.at("bas_excluded_rows")),
        "[\"X-1\"]"
    );
}

#[test]
fn a_ledger_with_every_row_placed_exits_0() {
    let temp = std::env::temp_dir().join(format!("closecontrol-bas-{}", std::process::id()));
    std::fs::create_dir_all(&temp).unwrap();
    let clean = temp.join("ledger.csv");
    let source = std::fs::read_to_string(example("bas_ledger.csv")).unwrap();
    let kept: Vec<_> = source
        .lines()
        .filter(|line| !line.contains(",U-1,"))
        .collect();
    std::fs::write(&clean, kept.join("\n") + "\n").unwrap();
    let output = child_profile::command(BIN)
        .args(["bas", "--ledger", clean.to_str().unwrap(), "--tax-codes"])
        .arg(example("bas_tax_codes.csv"))
        .args(["--currency", "AUD", "--period-start", "2026-07-01"])
        .args(["--period-end", "2026-09-30", "--basis", "cash"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(&temp).unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let result = pyjson::loads(&String::from_utf8(output.stdout).unwrap()).unwrap();
    assert!(result.at("status").is_str("PASS"));
    assert_eq!(pyjson::canonical(result.at("rows_unpaid")), "4");
}

fn compare_source(temp: &std::path::Path, rows: &str, exit: i32) -> Json {
    let ledger = temp.join("ledger.csv");
    std::fs::write(&ledger, rows).unwrap();
    let output = child_profile::command(BIN)
        .args(["bas", "--ledger"])
        .arg(&ledger)
        .arg("--source-ledger")
        .arg(temp.join("source.csv"))
        .arg("--tax-codes")
        .arg(example("bas_tax_codes.csv"))
        .args(["--currency", "AUD", "--period-start", "2026-07-01"])
        .args(["--period-end", "2026-09-30", "--basis", "cash"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(exit), "{output:?}");
    if exit == 1 {
        assert!(output.stdout.is_empty());
        return Json::Null;
    }
    pyjson::loads(&String::from_utf8(output.stdout).unwrap()).unwrap()
}

#[test]
fn source_comparison_checks_both_directions_even_when_gst_ties() {
    let temp = std::env::temp_dir().join(format!("bas-source-{}", std::process::id()));
    std::fs::create_dir(&temp).unwrap();
    let source = temp.join("source.csv");
    let header = "Tenant,LineID,Date,PaidDate,AccountID,TaxCode,Gross,GST,Currency\n";
    let paid = "2026-07-01,2026-07-02,610";
    let taxable = format!("T,A,{paid},INPUT,330,30,AUD\n");
    let free = format!("T,B,{paid},INPUTTAXEDEXP,330,0,AUD\n");
    let original = format!("{header}{taxable}{free}");
    std::fs::write(&source, &original).unwrap();
    let run = |rows: &str, exit| compare_source(&temp, rows, exit);
    let clean = run(&format!("{header}{free}{taxable}"), 0);
    assert!(clean.at("status").is_str("PASS"));
    assert_eq!(
        text(clean.at("source_sha256").at("source_ledger")).len(),
        64
    );
    let swapped = run(
        &format!(
            "{header}{}{}",
            free.replace(",B,", ",A,"),
            taxable.replace(",A,", ",B,")
        ),
        2,
    );
    assert!(swapped.at("status").is_str("REVIEW"));
    let findings = swapped.at("findings").as_array().unwrap();
    assert_eq!(findings.len(), 2);
    for (finding, id) in findings.iter().zip(["A", "B"]) {
        assert!(finding.at("code").is_str("BAS_SOURCE_DIFFERENCE"));
        assert!(finding.at("line_id").is_str(id));
        assert!(text(finding.at("reason")).contains("TaxCode, GST"));
    }
    let missing = run(&format!("{header}{taxable}"), 2);
    let item = &missing.at("findings").as_array().unwrap()[0];
    assert!(item.at("line_id").is_str("B"));
    assert!(text(item.at("reason")).contains("missing"));
    let extra = run(&original.replace(",B,", ",C,"), 2);
    assert_eq!(extra.at("findings").as_array().unwrap().len(), 2);
    run(&original.replace("\nT,", "\nTT,"), 1);
    std::fs::write(&source, original.replacen("\nT,", "\nTT,", 1)).unwrap();
    run(&original, 1);
    std::fs::write(&source, format!("{original}{free}")).unwrap();
    run(&original, 1);
    std::fs::remove_dir_all(&temp).unwrap();
}

#[test]
fn a_bad_basis_or_missing_file_exits_1() {
    for args in [
        &["--basis", "payments"][..],
        &["--basis", "cash", "--source-ledger", "no-such-ledger.csv"],
        &["--basis", "cash", "--payroll", "no-such-register.csv"],
        &[
            "--basis",
            "cash",
            "--bank-reconciliation",
            "no-such-bank.json",
        ],
    ] {
        let output = bas(args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn help_names_every_option() {
    let output = child_profile::command(BIN)
        .args(["bas", "--help"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let help = String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(help, include_str!("../src/help/bas-help.txt"));
}

fn run_bas_bank(ledger: &std::path::Path, bank: &std::path::Path) -> Output {
    child_profile::command(BIN)
        .args(["bas", "--ledger", ledger.to_str().unwrap(), "--tax-codes"])
        .arg(example("bas_tax_codes.csv"))
        .args(["--bank-reconciliation", bank.to_str().unwrap()])
        .args(["--currency", "AUD", "--period-start", "2026-07-01"])
        .args(["--period-end", "2026-09-30", "--basis", "cash"])
        .output()
        .unwrap()
}

#[test]
fn bank_reconciliation_flag_enforces_hold_and_exits_2_on_unreconciled_lines() {
    let temp = std::env::temp_dir().join(format!("closecontrol-bas-bank-{}", std::process::id()));
    std::fs::create_dir_all(&temp).unwrap();
    let clean = temp.join("ledger.csv");
    let source = std::fs::read_to_string(example("bas_ledger.csv")).unwrap();
    let kept: Vec<_> = source.lines().filter(|l| !l.contains(",U-1,")).collect();
    std::fs::write(&clean, kept.join("\n") + "\n").unwrap();

    let complete = temp.join("bank-complete.json");
    std::fs::write(
        &complete,
        r#"{"tenant":"Varrock Ventures Pty Ltd","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["BANK-01"],"accounts_reconciled":["BANK-01"],"unreconciled_lines":[]}"#,
    )
    .unwrap();
    let pass = run_bas_bank(&clean, &complete);
    assert_eq!(pass.status.code(), Some(0), "{pass:?}");
    let pass_json = pyjson::loads(&String::from_utf8(pass.stdout).unwrap()).unwrap();
    assert!(pass_json.at("status").is_str("PASS"));
    assert_eq!(pass_json.at("ready_for_lodgment").as_bool(), Some(true));

    let hold = temp.join("bank-hold.json");
    std::fs::write(
        &hold,
        r#"{"tenant":"Varrock Ventures Pty Ltd","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["BANK-01"],"accounts_reconciled":["BANK-01"],"unreconciled_lines":[{"row_id":"BNK-1","bank_account":"BANK-01","date":"2026-09-10","amount":"500.00","classification":"unreconciled"},{"row_id":"BNK-2","bank_account":"BANK-01","date":"2026-09-11","amount":"-500.00","classification":"unreconciled"}]}"#,
    )
    .unwrap();
    let rev = run_bas_bank(&clean, &hold);
    std::fs::remove_dir_all(&temp).unwrap();
    assert_eq!(rev.status.code(), Some(2), "{rev:?}");
    let rev_json = pyjson::loads(&String::from_utf8(rev.stdout).unwrap()).unwrap();
    assert!(rev_json.at("status").is_str("REVIEW"));
    assert_eq!(rev_json.at("ready_for_lodgment").as_bool(), Some(false));
    let unrec = rev_json.at("bank_reconciliation").at("unreconciled");
    assert_eq!(text(unrec.at("absolute_exposure")), "1000.00");
    assert!(!rev_json.at("labels").as_array().unwrap().is_empty());
}

#[test]
fn bank_reconciliation_contradictory_accounts_exit_1() {
    let temp =
        std::env::temp_dir().join(format!("closecontrol-bas-bank-bad-{}", std::process::id()));
    std::fs::create_dir_all(&temp).unwrap();
    let clean = temp.join("ledger.csv");
    let source = std::fs::read_to_string(example("bas_ledger.csv")).unwrap();
    let kept: Vec<_> = source.lines().filter(|l| !l.contains(",U-1,")).collect();
    std::fs::write(&clean, kept.join("\n") + "\n").unwrap();

    for (name, payload) in [
        (
            "unknown-reconciled.json",
            r#"{"tenant":"Varrock Ventures Pty Ltd","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"complete","accounts_expected":["BANK-01"],"accounts_reconciled":["BANK-01","UNKNOWN"],"unreconciled_lines":[]}"#,
        ),
        (
            "empty-expected-with-line.json",
            r#"{"tenant":"Varrock Ventures Pty Ltd","currency":"AUD","period_start":"2026-07-01","period_end":"2026-09-30","reconciliation_state":"incomplete","accounts_expected":[],"accounts_reconciled":[],"unreconciled_lines":[{"row_id":"BNK-1","bank_account":"BANK-01","date":"2026-09-10","amount":"500.00","classification":"unreconciled"}]}"#,
        ),
    ] {
        let path = temp.join(name);
        std::fs::write(&path, payload).unwrap();
        let out = run_bas_bank(&clean, &path);
        assert_eq!(out.status.code(), Some(1), "{name}: {out:?}");
        assert!(out.stdout.is_empty(), "{name}: {out:?}");
    }
    std::fs::remove_dir_all(&temp).unwrap();
}
