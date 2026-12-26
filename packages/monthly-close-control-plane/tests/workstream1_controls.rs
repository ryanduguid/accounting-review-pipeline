// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;
#[path = "support/temp.rs"]
mod temp;

use monthly_close_control_plane::{audit_log::pseudonymise_principal, pyjson::Json, sha256};
use std::fs;

fn run_line(line: &str) -> std::process::Output {
    let args: Vec<&str> = line.split_whitespace().collect();
    child_profile::command(env!("CARGO_BIN_EXE_close-control"))
        .args(args)
        .output()
        .unwrap()
}

fn code(line: &str) -> Option<i32> {
    run_line(line).status.code()
}

fn write_audit_key(dir: &temp::TempDir) -> std::path::PathBuf {
    let p = dir.join("audit.key");
    fs::write(&p, "test-audit-hmac-key-32-bytes-ok!").unwrap();
    p
}

fn write_keyring(dir: &temp::TempDir) -> std::path::PathBuf {
    let kr = dir.join("keyring.json");
    let doc = Json::object([
        ("hmac_key", Json::str("test-hmac-key-material-32-bytes!")),
        (
            "principals",
            Json::object([
                ("prep_a1", Json::str(&sha256(b"s-a1"))),
                ("rev_b1", Json::str(&sha256(b"s-b1"))),
            ]),
        ),
    ]);
    fs::write(&kr, monthly_close_control_plane::pyjson::dumps(&doc, true)).unwrap();
    kr
}

#[test]
fn cli_health_check_and_help() {
    let dir = temp::TempDir::new();
    for cmd in ["health-check", "exceptions", "schedule-tieout", "bank-prep"] {
        assert_eq!(code(&format!("{cmd} --help")), Some(0));
    }
    let contacts = dir.join("contacts.csv");
    fs::write(&contacts, "ContactName,TaxNumber\nHarbour Co,99999\n").unwrap();
    let audit = dir.join("audit.jsonl");
    let key = write_audit_key(&dir);
    let (c, a, k) = (contacts.display(), audit.display(), key.display());
    let out = run_line(&format!(
        "health-check --contacts {c} --as-of 2026-10-31 --stale-days 30 --hash-key-file {k} --audit-log {a} --audit-key-file {k} --timestamp 2026-12-07T01:02:03Z --entity-id ent_000000000000000a --actor-id prep_a1"
    ));
    assert_eq!(out.status.code(), Some(2));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("ABN_INVALID") && !stdout.contains("Harbour Co"));
    assert_eq!(code("health-check"), Some(1));
    assert_eq!(
        code(&format!("health-check --contacts {c} --as-of bad")),
        Some(1)
    );
    assert_eq!(
        code(&format!("health-check --contacts {c} --stale-days abc")),
        Some(1)
    );
    let clean = dir.join("clean.csv");
    fs::write(&clean, "ContactName,TaxNumber\nClean Co,\n").unwrap();
    assert_eq!(
        code(&format!("health-check --contacts {}", clean.display())),
        Some(0)
    );
}

#[test]
fn an_audited_health_check_still_reports_every_finding() {
    let dir = temp::TempDir::new();
    let file = |name: &str, text: &str| {
        let path = dir.join(name);
        fs::write(&path, text).unwrap();
        path.display().to_string()
    };
    let contacts = file("contacts.csv", "ContactName,TaxNumber\n");
    let transactions = file(
        "transactions.csv",
        "Date,AccountCode,Contact,Description,Reference,TaxType,Debit,Credit\n2026-11-02,400,Fabricated Co,Fabricated supplies,R1,GST,10.00,0.00\n",
    );
    let tb = file(
        "tb.csv",
        "AccountCode,AccountName,OpeningBalance,Debit,Credit,ClosingBalance\n400,Fabricated supplies,0.00,10.00,0.00,10.00\n800,Fabricated creditors,0.00,0.00,10.00,-10.00\n",
    );
    let classes = file("classes.csv", "AccountCode,AccountClass\n400,Expense\n");
    let (audit, key) = (dir.join("audit.jsonl"), write_audit_key(&dir));
    for (inputs, finding) in [
        (format!("--contacts {contacts}"), "MISSING_EVIDENCE"),
        (
            format!("--contacts {contacts} --period-end 2026-10-31"),
            "MISSING_EVIDENCE",
        ),
        (
            format!("--transactions {transactions} --period-end 2026-10-31"),
            "OUT_OF_PERIOD_POSTING",
        ),
        (
            format!("--trial-balance {tb} --account-classes {classes}"),
            "UNMAPPED_ACCOUNT_COVERAGE",
        ),
    ] {
        let out = run_line(&format!(
            "health-check {inputs} --audit-log {} --audit-key-file {} --entity-id ent_000000000000000a --actor-id prep_a1",
            audit.display(),
            key.display()
        ));
        assert_eq!(out.status.code(), Some(2), "{inputs}: {out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains(finding));
    }
    assert_eq!(fs::read_to_string(&audit).unwrap().lines().count(), 4);
}

fn must_exc(l: &std::path::Path, rest: &str, expected: i32) {
    assert_eq!(
        code(&format!("exceptions --ledger {} {rest}", l.display())),
        Some(expected),
        "{rest}"
    );
}

#[test]
fn cli_exceptions_lifecycle_and_tamper_detection() {
    let dir = temp::TempDir::new();
    let kr = write_keyring(&dir);
    let (tp, tr) = (dir.join("prep.tok"), dir.join("rev.tok"));
    fs::write(&tp, "prep_a1:s-a1\n").unwrap();
    fs::write(&tr, "rev_b1:s-b1\n").unwrap();
    let (l, a) = (dir.join("exceptions.json"), dir.join("audit.jsonl"));
    let (k, ad, p1, p2) = (kr.display(), a.display(), tp.display(), tr.display());
    must_exc(&l, "--action init --entity-id ent_000000000000000a", 0);
    must_exc(
        &l,
        &format!("--action create --keyring {k} --actor-token prep_a1:s-a1"),
        1,
    );
    must_exc(
        &l,
        &format!(
            "--action create --keyring {k} --actor-token-file {p1} --expected-version 1 --task-id ex_000000000000000a --opaque-ref acc_000000000000000a --assignee prep_a1 --reviewer rev_b1 --source-ref tb:400 --treatment accrue --rationale cut-off --decision-owner rev_b1 --requires-review"
        ),
        0,
    );
    must_exc(&l, &format!("--action verify --keyring {k}"), 2);
    must_exc(
        &l,
        &format!(
            "--action transition --keyring {k} --actor-token-file {p1} --expected-version 2 --task-id ex_000000000000000a --state in_review"
        ),
        0,
    );
    must_exc(
        &l,
        &format!(
            "--action approve --keyring {k} --actor-token-file {p2} --expected-version 3 --task-id ex_000000000000000a --audit-log {ad}"
        ),
        0,
    );
    must_exc(
        &l,
        &format!("--action verify --keyring {k} --audit-log {ad}"),
        0,
    );
    let raw = fs::read_to_string(&l)
        .unwrap()
        .replace("acc_000000000000000a", "acc_000000000000000b");
    fs::write(&l, raw).unwrap();
    must_exc(&l, &format!("--action verify --keyring {k}"), 2);
}

#[test]
fn cli_exceptions_errors_and_refusal_audit() {
    let dir = temp::TempDir::new();
    let kr = write_keyring(&dir);
    let t_rev = dir.join("rev.tok");
    fs::write(&t_rev, "rev_b1:wrong\n").unwrap();
    let ledger = dir.join("exceptions.json");
    let audit = dir.join("audit.jsonl");
    let (l, k, t, a) = (
        ledger.display(),
        kr.display(),
        t_rev.display(),
        audit.display(),
    );
    assert_eq!(
        code(&format!(
            "exceptions --ledger {l} --action init --entity-id ent_000000000000000a"
        )),
        Some(0)
    );
    assert_eq!(
        code(&format!("exceptions --ledger {l} --action init")),
        Some(1)
    );
    assert_eq!(
        code(&format!("exceptions --ledger {l} --action bogus")),
        Some(1)
    );
    assert_eq!(
        code(&format!(
            "exceptions --ledger {l} --action approve --keyring {k} --actor-token-file {t} --expected-version abc --audit-log {a}"
        )),
        Some(1)
    );
    assert!(
        fs::read_to_string(&audit)
            .unwrap()
            .contains("\"outcome\": \"refused\"")
    );
}

#[test]
fn cli_exceptions_refusals_name_an_authenticated_actor() {
    let dir = temp::TempDir::new();
    let kr = write_keyring(&dir);
    let ledger = dir.join("exceptions.json");
    let audit = dir.join("audit.jsonl");
    must_exc(&ledger, "--action init --entity-id ent_000000000000000a", 0);
    let token = dir.join("actor.tok");
    let refused = |secret: &str, log: &std::path::Path| {
        fs::write(&token, secret).unwrap();
        let out = run_line(&format!(
            "exceptions --ledger {} --action transition --keyring {} --actor-token-file {} --expected-version 99 --task-id ex_000000000000000a --state in_review --audit-log {}",
            ledger.display(),
            kr.display(),
            token.display(),
            log.display()
        ));
        assert_eq!(out.status.code(), Some(1));
        String::from_utf8(out.stderr).unwrap()
    };
    let error = refused("prep_a1:wrong", &audit);
    assert!(error.contains("authentication failed"), "{error}");
    let error = refused("prep_a1:s-a1", &audit);
    assert!(
        error.contains("CAS version conflict") && !error.contains("audit log"),
        "{error}"
    );
    let log = fs::read_to_string(&audit).unwrap();
    assert_eq!(log.lines().count(), 2);
    for (line, actor) in log.lines().zip(["unauthenticated", "prep_a1"]) {
        let hash = pseudonymise_principal(b"test-hmac-key-material-32-bytes!", actor);
        assert!(line.contains(&hash), "{actor}: {line}");
    }
    let error = refused("prep_a1:s-a1", &dir.0);
    assert!(
        error.contains("nothing was changed and the audit log was not written"),
        "{error}"
    );
    let out = child_profile::command(env!("CARGO_BIN_EXE_close-control"))
        .env("ARP_TEST_ACTOR_TOKEN", "prep_a1:s-a1")
        .args(format!("exceptions --ledger {} --action transition --keyring {} --actor-token-env ARP_TEST_ACTOR_TOKEN --expected-version 99 --task-id ex_000000000000000a --state in_review --audit-log {}", ledger.display(), kr.display(), audit.display()).split_whitespace())
        .output()
        .unwrap();
    let log = fs::read_to_string(&audit).unwrap();
    let hash = pseudonymise_principal(b"test-hmac-key-material-32-bytes!", "prep_a1");
    assert!(out.status.code() == Some(1) && log.lines().count() == 3);
    assert!(log.lines().nth(2).unwrap().contains(&hash));
}

#[test]
fn cli_exceptions_log_a_refusal_without_a_keyring() {
    let dir = temp::TempDir::new();
    let (ledger, audit) = (dir.join("exceptions.json"), dir.join("audit.jsonl"));
    let key = write_audit_key(&dir);
    must_exc(&ledger, "--action init --entity-id ent_000000000000000a", 0);
    let refused = |rest: &str| {
        let out = run_line(&format!(
            "exceptions --ledger {} --audit-log {} {rest}",
            ledger.display(),
            audit.display()
        ));
        assert_eq!(out.status.code(), Some(1), "{rest}");
        String::from_utf8(out.stderr).unwrap()
    };
    let no_keyring = format!(
        "--action create --keyring {}",
        dir.join("absent.json").display()
    );
    let init = "--action init --entity-id ent_000000000000000b";
    let with_key = format!("--audit-key-file {}", key.display());
    for (rest, cause) in [
        (format!("{no_keyring} {with_key}"), "cannot read keyring"),
        (format!("{init} {with_key}"), "exists"),
    ] {
        let error = refused(&rest);
        assert!(
            error.contains(cause) && !error.contains("audit log"),
            "{error}"
        );
    }
    let log = fs::read_to_string(&audit).unwrap();
    assert_eq!(log.lines().count(), 2);
    for (line, action, actor) in [
        (0, "exceptions_create", "unauthenticated"),
        (1, "exceptions_init", "unauthenticated"),
    ] {
        let line = log.lines().nth(line).unwrap();
        let hash = pseudonymise_principal(b"test-audit-hmac-key-32-bytes-ok!", actor);
        for expected in [action, &hash, "ent_000000000000000a", "refused"] {
            assert!(line.contains(expected), "{expected}: {line}");
        }
    }
    for rest in [no_keyring.as_str(), init] {
        let error = refused(rest);
        assert!(error.contains("the audit log was not written"), "{error}");
    }
    assert_eq!(fs::read_to_string(&audit).unwrap(), log);
}

#[test]
fn an_exceptions_change_that_cannot_be_audited_is_not_made() {
    let dir = temp::TempDir::new();
    let (ledger, audit) = (dir.join("exceptions.json"), dir.join("audit.jsonl"));
    let (l, a) = (ledger.display(), audit.display());
    let no_folder = dir.join("absent").join("audit.jsonl");
    let key = write_audit_key(&dir);
    let refused = |rest: &str| {
        let out = run_line(&format!("exceptions --ledger {l} {rest}"));
        assert_eq!(out.status.code(), Some(1), "{rest}");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(error.contains("audit log"), "{error}");
    };
    let init = "--action init --entity-id ent_000000000000000a";
    refused(&format!("{init} --audit-log {a}"));
    refused(&format!(
        "{init} --audit-log {a} --audit-key-file {}",
        key.display()
    ));
    refused(&format!(
        "{init} --audit-log {} --audit-key-file {}",
        no_folder.display(),
        key.display()
    ));
    assert!(!ledger.exists());

    must_exc(&ledger, init, 0);
    let before = fs::read(&ledger).unwrap();
    let (kr, token) = (write_keyring(&dir), dir.join("prep.tok"));
    fs::write(&token, "prep_a1:s-a1\n").unwrap();
    let create = format!(
        "--action create --keyring {} --actor-token-file {} --expected-version 1 --task-id ex_000000000000000a --opaque-ref evd_000000000000000a --assignee prep_a1 --reviewer rev_b1 --source-ref tb:1 --decision-owner rev_b1",
        kr.display(),
        token.display()
    );
    refused(&format!(
        "{create} --audit-log {a} --timestamp 2026-12-07T1:2:3Z"
    ));
    refused(&format!("{create} --audit-log {}", no_folder.display()));
    refused(&format!("{create} --audit-log {l}"));
    refused(&format!(
        "--action verify --keyring {} --audit-log {l}",
        kr.display()
    ));
    assert_eq!(fs::read(&ledger).unwrap(), before);
    must_exc(&ledger, &format!("{create} --audit-log {a}"), 0);
}

#[test]
fn an_edited_task_the_audit_log_would_refuse_is_not_changed() {
    let dir = temp::TempDir::new();
    let (ledger, audit) = (dir.join("exceptions.json"), dir.join("audit.jsonl"));
    let (kr, token) = (write_keyring(&dir), dir.join("actor.tok"));
    for (state, change) in [
        ("to_do", "--action transition --state in_review"),
        ("in_review", "--action approve"),
    ] {
        for (task_id, opaque_ref) in [
            ("ex_000000000000000a", "Fabricated-Varrock"),
            ("Fabricated-Varrock", "acc_000000000000000a"),
        ] {
            let text = format!(
                r#"{{"schema_version":1,"ledger_version":1,"entity_id":"ent_000000000000000a","tasks":[{{"task_id":"{task_id}","opaque_ref":"{opaque_ref}","state":"{state}","preparer_principal":"prep_a1","assignee_principal":"prep_a1","reviewer_principal":"rev_b1","source_ref":"tb:1","proposed_treatment":"","rationale":"","decision_owner":"rev_b1","requires_review":true,"approved_by_principal":null,"approved_at":null,"approval_mac":null,"version":1}}]}}"#
            );
            fs::write(&ledger, &text).unwrap();
            let secret = ["prep_a1:s-a1", "rev_b1:s-b1"][usize::from(state == "in_review")];
            fs::write(&token, secret).unwrap();
            let out = run_line(&format!(
                "exceptions --ledger {} {change} --keyring {} --actor-token-file {} --expected-version 1 --task-id {task_id} --audit-log {}",
                ledger.display(),
                kr.display(),
                token.display(),
                audit.display()
            ));
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            assert_eq!(fs::read_to_string(&ledger).unwrap(), text, "{change}");
        }
    }
    let log = fs::read_to_string(&audit).unwrap();
    assert_eq!(log.matches("\"outcome\": \"refused\"").count(), 4, "{log}");
}

#[test]
fn cli_schedule_tieout_and_audit_key_env() {
    let dir = temp::TempDir::new();
    let audit = dir.join("audit.jsonl");
    let tb = dir.join("tb.csv");
    fs::write(&tb, "AccountCode,ClosingBalance\n130,900.00\n").unwrap();
    let sch_ok = dir.join("sch_ok.csv");
    fs::write(&sch_ok, "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\nprepaid_expenses,130,1000.00,200.00,300.00,900.00\n").unwrap();
    let sch_bad = dir.join("sch_bad.csv");
    fs::write(&sch_bad, "ScheduleType,AccountCode,OpeningBalance,Additions,Release,ClosingBalance\nprepaid_expenses,130,1000.00,200.00,300.00,905.00\n").unwrap();
    for (sch, expected) in [(&sch_ok, 0), (&sch_bad, 2)] {
        let out = child_profile::command(env!("CARGO_BIN_EXE_close-control"))
            .env("ARP_TEST_AUDIT_KEY", "test-audit-hmac-key-env-32-bytes")
            .args(format!("schedule-tieout --schedule {} --trial-balance {} --hash-key-env ARP_TEST_AUDIT_KEY --audit-log {} --audit-key-env ARP_TEST_AUDIT_KEY --entity-id ent_000000000000000a --actor-id prep_a1", sch.display(), tb.display(), audit.display()).split_whitespace())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(expected));
    }
}

#[test]
fn cli_bank_prep() {
    let dir = temp::TempDir::new();
    let audit = dir.join("audit.jsonl");
    let key = write_audit_key(&dir);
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
    let (l, a, k) = (led.display(), audit.display(), key.display());
    for (s, close_s, expected) in [
        (&stmt, "600.00", 0),
        (&stmt_fee, "590.00", 2),
        (&stmt, "601.00", 2),
    ] {
        assert_eq!(
            code(&format!(
                "bank-prep --statement {} --ledger {l} --opening-statement 500.00 --closing-statement {close_s} --opening-ledger 500.00 --closing-ledger 600.00 --audit-log {a} --audit-key-file {k} --entity-id ent_000000000000000a --actor-id prep_a1",
                s.display()
            )),
            Some(expected)
        );
    }
    assert_eq!(
        code(&format!(
            "bank-prep --statement {} --ledger {l} --opening-statement 500.00 --closing-statement 600.00 --opening-ledger 500.00 --closing-ledger 600.00",
            dir.join("missing.csv").display()
        )),
        Some(1)
    );
}

#[test]
fn cli_audit_key_validation_errors() {
    let dir = temp::TempDir::new();
    let contacts = dir.join("c.csv");
    fs::write(&contacts, "ContactName,TaxNumber\nClean Co,\n").unwrap();
    let audit = dir.join("a.jsonl");
    let short_key = dir.join("short.key");
    fs::write(&short_key, "short").unwrap();
    let (c, a, sk) = (contacts.display(), audit.display(), short_key.display());
    for args in [
        format!(
            "health-check --contacts {c} --audit-log {a} --entity-id ent_000000000000000a --actor-id prep_a1"
        ),
        format!(
            "health-check --contacts {c} --audit-log {a} --audit-key-file {} --entity-id ent_000000000000000a --actor-id prep_a1",
            dir.join("no.key").display()
        ),
        format!(
            "health-check --contacts {c} --audit-log {a} --audit-key-file {sk} --entity-id ent_000000000000000a --actor-id prep_a1"
        ),
    ] {
        assert_eq!(code(&args), Some(1));
    }
    let out = child_profile::command(env!("CARGO_BIN_EXE_close-control"))
        .env("ARP_SHORT_KEY", "short")
        .args(format!("health-check --contacts {c} --audit-log {a} --audit-key-env ARP_SHORT_KEY --entity-id ent_000000000000000a --actor-id prep_a1").split_whitespace())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn cli_mutate_version_mismatch_errors() {
    let dir = temp::TempDir::new();
    let kr = write_keyring(&dir);
    let tp = dir.join("p.tok");
    fs::write(&tp, "prep_a1:s-a1\n").unwrap();
    let l = dir.join("e.json");
    must_exc(&l, "--action init --entity-id ent_000000000000000a", 0);
    must_exc(
        &l,
        &format!(
            "--action create --keyring {} --actor-token-file {} --expected-version 99 --task-id ex_000000000000000a --opaque-ref acc_000000000000000a --assignee prep_a1 --source-ref tb:1 --decision-owner rev_b1",
            kr.display(),
            tp.display()
        ),
        1,
    );
    must_exc(
        &l,
        &format!(
            "--action transition --keyring {} --actor-token-file {} --expected-version 99 --task-id ex_000000000000000a --state in_review",
            kr.display(),
            tp.display()
        ),
        1,
    );
}
