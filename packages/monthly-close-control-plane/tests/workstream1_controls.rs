// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;
#[path = "support/temp.rs"]
mod temp;

use monthly_close_control_plane::{pyjson::Json, sha256};
use std::fs;

fn run_code(args: &[&str]) -> Option<i32> {
    child_profile::command(env!("CARGO_BIN_EXE_close-control"))
        .args(args)
        .output()
        .unwrap()
        .status
        .code()
}

#[test]
fn cli_health_check_and_help() {
    let dir = temp::TempDir::new();
    for cmd in ["health-check", "exceptions", "schedule-tieout", "bank-prep"] {
        assert_eq!(run_code(&[cmd, "--help"]), Some(0));
    }
    let contacts = dir.join("contacts.csv");
    fs::write(&contacts, "ContactName,TaxNumber\nHarbour Co,99999\n").unwrap();
    let audit = dir.join("audit.jsonl");
    let c = contacts.to_str().unwrap();
    let a = audit.to_str().unwrap();
    let out = child_profile::command(env!("CARGO_BIN_EXE_close-control"))
        .args([
            "health-check",
            "--contacts",
            c,
            "--as-of",
            "2026-10-31",
            "--stale-days",
            "30",
            "--audit-log",
            a,
            "--entity-id",
            "ent_demo01",
            "--actor-id",
            "prep_alice",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("ABN_INVALID") && !stdout.contains("Harbour Co"));
    assert_eq!(run_code(&["health-check"]), Some(1));
    assert_eq!(
        run_code(&["health-check", "--contacts", c, "--as-of", "bad"]),
        Some(1)
    );
    assert_eq!(
        run_code(&["health-check", "--contacts", c, "--stale-days", "abc"]),
        Some(1)
    );
    let clean = dir.join("clean.csv");
    fs::write(&clean, "ContactName,TaxNumber\nClean Co,\n").unwrap();
    assert_eq!(
        run_code(&["health-check", "--contacts", clean.to_str().unwrap()]),
        Some(0)
    );
}

#[test]
fn cli_exceptions_lifecycle() {
    let dir = temp::TempDir::new();
    let kr = dir.join("keyring.json");
    let doc = Json::object([(
        "principals",
        Json::object([
            ("prep_alice", Json::str(&sha256(b"s-alice"))),
            ("rev_bob", Json::str(&sha256(b"s-bob"))),
        ]),
    )]);
    fs::write(&kr, monthly_close_control_plane::pyjson::dumps(&doc, true)).unwrap();
    let ledger = dir.join("exceptions.json");
    let audit = dir.join("audit.jsonl");
    let (l, k, a) = (
        ledger.to_str().unwrap(),
        kr.to_str().unwrap(),
        audit.to_str().unwrap(),
    );
    let run = |extra: &[&str]| {
        let mut v = vec!["exceptions", "--ledger", l];
        v.extend_from_slice(extra);
        run_code(&v)
    };
    assert_eq!(
        run(&["--action", "init", "--entity-id", "ent_demo01"]),
        Some(0)
    );
    let create_args = format!(
        "--action create --keyring {k} --actor-token prep_alice:s-alice --expected-version 1 --task-id EX-1 --opaque-ref acc_deadbeef1234 --assignee prep_alice --reviewer rev_bob --source-ref tb:400 --treatment Accrue --rationale Cut-off --decision-owner rev_bob --requires-review"
    );
    let parts: Vec<&str> = create_args.split_whitespace().collect();
    assert_eq!(run(&parts), Some(0));
    assert_eq!(run(&["--action", "verify"]), Some(2));
    let tr_s = format!(
        "--action transition --keyring {k} --actor-token prep_alice:s-alice --expected-version 2 --task-id EX-1 --state in_review"
    );
    let tr: Vec<&str> = tr_s.split_whitespace().collect();
    assert_eq!(run(&tr), Some(0));
    let ap_s = format!(
        "--action approve --keyring {k} --actor-token rev_bob:s-bob --expected-version 3 --task-id EX-1 --audit-log {a}"
    );
    let ap: Vec<&str> = ap_s.split_whitespace().collect();
    assert_eq!(run(&ap), Some(0));
    assert_eq!(run(&["--action", "verify"]), Some(0));
    assert_eq!(run(&["--action", "bogus"]), Some(1));
}

#[test]
fn cli_exceptions_errors() {
    let dir = temp::TempDir::new();
    let kr = dir.join("keyring.json");
    let doc = Json::object([(
        "principals",
        Json::object([("rev_bob", Json::str(&sha256(b"s-bob")))]),
    )]);
    fs::write(&kr, monthly_close_control_plane::pyjson::dumps(&doc, true)).unwrap();
    let ledger = dir.join("exceptions.json");
    let (l, k) = (ledger.to_str().unwrap(), kr.to_str().unwrap());
    assert_eq!(
        run_code(&["exceptions", "--ledger", l, "--action", "init"]),
        Some(1)
    );
    assert_eq!(
        run_code(&[
            "exceptions",
            "--ledger",
            l,
            "--action",
            "approve",
            "--keyring",
            k,
            "--actor-token",
            "rev_bob:s-bob",
            "--expected-version",
            "abc",
        ]),
        Some(1)
    );
}

#[test]
fn cli_schedule_tieout() {
    let dir = temp::TempDir::new();
    let audit = dir.join("audit.jsonl");
    let tb = dir.join("tb.csv");
    fs::write(&tb, "AccountCode,ClosingBalance\n130,900.00\n").unwrap();
    let sch_ok = dir.join("sch_ok.csv");
    fs::write(&sch_ok, "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\nprepaid_expenses,130,1000.00,200.00,300.00,900.00\n").unwrap();
    let sch_bad = dir.join("sch_bad.csv");
    fs::write(&sch_bad, "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\nprepaid_expenses,130,1000.00,200.00,300.00,905.00\n").unwrap();
    let (t, a) = (tb.to_str().unwrap(), audit.to_str().unwrap());
    for (sch, expected) in [(&sch_ok, 0), (&sch_bad, 2)] {
        assert_eq!(
            run_code(&[
                "schedule-tieout",
                "--schedule",
                sch.to_str().unwrap(),
                "--trial-balance",
                t,
                "--audit-log",
                a
            ]),
            Some(expected)
        );
    }
}

#[test]
fn cli_bank_prep() {
    let dir = temp::TempDir::new();
    let audit = dir.join("audit.jsonl");
    let stmt = dir.join("stmt.csv");
    fs::write(&stmt, "Date,Reference,Amount\n2026-10-01,DEP1,100.00\n").unwrap();
    let stmt_fee = dir.join("stmt_fee.csv");
    fs::write(
        &stmt_fee,
        "Date,Reference,Amount\n2026-10-01,DEP1,100.00\n2026-10-02,FEE,-10.00\n",
    )
    .unwrap();
    let led = dir.join("led.csv");
    fs::write(&led, "Date,Reference,Amount\n2026-10-01,DEP1,100.00\n").unwrap();
    let (l, a) = (led.to_str().unwrap(), audit.to_str().unwrap());
    for (s, close_s, expected) in [
        (&stmt, "600.00", 0),
        (&stmt_fee, "590.00", 2),
        (&stmt, "601.00", 2),
    ] {
        let args_str = format!(
            "bank-prep --statement {} --ledger {l} --opening-statement 500.00 --closing-statement {close_s} --opening-ledger 500.00 --closing-ledger 600.00 --audit-log {a}",
            s.display()
        );
        let parts: Vec<&str> = args_str.split_whitespace().collect();
        assert_eq!(run_code(&parts), Some(expected));
    }
    let bad = format!(
        "bank-prep --statement {} --ledger {l} --opening-statement 500.00 --closing-statement 600.00 --opening-ledger 500.00 --closing-ledger 600.00",
        dir.join("missing.csv").display()
    );
    let bad_parts: Vec<&str> = bad.split_whitespace().collect();
    assert_eq!(run_code(&bad_parts), Some(1));
}
