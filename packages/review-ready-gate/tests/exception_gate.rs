// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        let mut p = std::env::temp_dir();
        let unique = format!(
            "rrg-exc-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
        );
        p.push(unique);
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_keyring(tmp: &TempDir) -> PathBuf {
    let p = tmp.0.join("keyring.json");
    fs::write(&p, r#"{"hmac_key":"test-hmac-key-material-32-bytes!","principals":{"prep_a":"x","rev_b":"y"}}"#).unwrap();
    p
}

fn run_gate(out: PathBuf, extra: &[&str]) -> std::process::Output {
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/month-end-ready");
    child_profile::command(env!("CARGO_BIN_EXE_review-ready"))
        .env("RRG_TEST_AUDIT_KEY", "sixteen-byte-key")
        .env("RRG_TEST_SHORT_KEY", "fifteen-byte-ke")
        .args(["gate", "--profile", "month_end", "--pack"])
        .arg(&examples)
        .arg("--output")
        .arg(out)
        .args(extra)
        .output()
        .unwrap()
}

#[test]
fn the_audit_line_names_the_ledger_entity_or_the_one_supplied() {
    let tmp = TempDir::new();
    let audit = tmp.0.join("audit.jsonl");
    let log = audit.to_str().unwrap();
    let ledger = tmp.0.join("ledger.json");
    fs::write(
        &ledger,
        r#"{"schema_version":1,"ledger_version":1,"entity_id":"ent_00000000000000c1","tasks":[]}"#,
    )
    .unwrap();
    let supplied = [
        "--audit-log",
        log,
        "--audit-key-env",
        "RRG_TEST_AUDIT_KEY",
        "--entity-id",
        "ent_00000000000000c2",
    ];
    let with_ledger = [
        &supplied[..],
        &["--exception-ledger", ledger.to_str().unwrap()],
    ]
    .concat();
    for (index, args) in [&with_ledger[..], &supplied].into_iter().enumerate() {
        let run = run_gate(tmp.0.join(format!("out{index}")), args);
        assert_eq!(run.status.code(), Some(0), "{run:?}");
    }
    let text = fs::read_to_string(&audit).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    for (line, entity) in lines
        .iter()
        .zip(["ent_00000000000000c1", "ent_00000000000000c2"])
    {
        assert!(
            line.contains(&format!("\"opaque_entity_id\": \"{entity}\"")),
            "{line}"
        );
    }
    let mut unwritable = supplied;
    unwritable[1] = tmp.0.to_str().unwrap();
    let run = run_gate(tmp.0.join("out_unwritable"), &unwritable);
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    let error = String::from_utf8(run.stderr).unwrap();
    assert!(error.contains("output error"), "{error}");
}

#[test]
fn audit_log_aliases_never_modify_the_ledger_or_publish_a_pack() {
    let tmp = TempDir::new();
    let ledger = tmp.0.join("ledger.json");
    let original =
        r#"{"schema_version":1,"ledger_version":1,"entity_id":"ent_00000000000000c1","tasks":[]}"#;
    fs::write(&ledger, original).expect("write ledger fixture");
    let hard = tmp.0.join("hard.jsonl");
    let link = tmp.0.join("link.csv");
    fs::hard_link(&ledger, &hard).expect("link ledger fixture");
    #[cfg(unix)]
    let symlink = std::os::unix::fs::symlink(&ledger, &link);
    #[cfg(windows)]
    let symlink = std::os::windows::fs::symlink_file(&ledger, &link);
    let optional_link = match symlink {
        Ok(()) => Some(&link),
        #[cfg(windows)]
        Err(e) if e.raw_os_error() == Some(1314) => None, // ERROR_PRIVILEGE_NOT_HELD
        Err(e) => panic!("symlink ledger fixture: {e}"),
    };
    let with_ledger = [
        "--audit-key-env",
        "RRG_TEST_AUDIT_KEY",
        "--exception-ledger",
        ledger.to_str().expect("UTF-8 ledger path"),
    ];
    let run = |log: &std::path::Path, out| {
        let audit = ["--audit-log", log.to_str().expect("UTF-8 log path")];
        run_gate(out, &[&with_ledger[..], &audit].concat())
    };
    let rejected = tmp.0.join("rejected");
    for alias in [&ledger, &hard].into_iter().chain(optional_link) {
        let result = run(alias, rejected.clone());
        assert_eq!(result.status.code(), Some(1), "{alias:?}: {result:?}");
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(
            error.contains("--audit-log") && error.contains("--exception-ledger"),
            "{error}"
        );
        assert!(!rejected.exists(), "published a pack for {alias:?}");
        assert_eq!(
            fs::read(alias).expect("preserved input"),
            original.as_bytes()
        );
    }
    let log = tmp.0.join("separate.jsonl");
    for output in ["first", "next"] {
        let result = run(&log, tmp.0.join(output));
        assert_eq!(result.status.code(), Some(0), "{result:?}");
    }
    let events = fs::read_to_string(log).expect("read audit");
    assert_eq!(events.lines().count(), 2);
    assert_eq!(fs::read_to_string(ledger).expect("read ledger"), original);
}

#[test]
fn audit_cannot_append_to_key_material_or_create_an_absent_pack_input() {
    let tmp = TempDir::new();
    let keyring = write_keyring(&tmp);
    let before = fs::read(&keyring).expect("read keyring fixture");
    let key = keyring.to_str().expect("UTF-8 keyring path");
    let output = tmp.0.join("output");
    for flag in ["--audit-key-file", "--keyring"] {
        let result = run_gate(
            output.clone(),
            &[
                "--audit-log",
                key,
                flag,
                key,
                "--entity-id",
                "ent_00000000000000c1",
            ],
        );
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains(flag));
        assert_eq!(fs::read(&keyring).expect("read keyring fixture"), before);
    }
    let pack = tmp.0.join("input");
    fs::create_dir(&pack).unwrap();
    let evidence = pack.join("supporting.csv");
    fs::write(&evidence, "original").unwrap();
    let alias = tmp.0.join("alias.jsonl");
    fs::hard_link(&evidence, &alias).unwrap();
    let slot = pack.join("prior_findings.csv");
    let schedule = pack.join("loan_schedule.csv");
    for path in [&slot, &schedule, &evidence, &alias] {
        let result = child_profile::command(env!("CARGO_BIN_EXE_review-ready"))
            .args(["gate", "--profile", "month_end", "--pack"])
            .arg(&pack)
            .arg("--output")
            .arg(&output)
            .arg("--audit-log")
            .arg(path)
            .args(["--keyring", key, "--entity-id", "ent_00000000000000c1"])
            .output()
            .expect("run gate");
        assert_eq!(result.status.code(), Some(1), "{path:?}: {result:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("--pack inputs"));
        assert!(!output.exists() && !slot.exists() && !schedule.exists());
        assert_eq!(fs::read(&evidence).unwrap(), b"original");
    }
}

#[test]
fn a_run_that_cannot_be_audited_publishes_nothing() {
    let tmp = TempDir::new();
    let audit = tmp.0.join("audit.jsonl");
    let short = tmp.0.join("short.key");
    fs::write(&short, "k1\n").unwrap();
    let entity = ["--entity-id", "ent_00000000000000c1"];
    let env_key = ["--audit-key-env", "RRG_TEST_AUDIT_KEY"];
    for (index, (extra, diagnostic)) in [
        (
            vec!["--audit-key-file", short.to_str().unwrap()],
            "at least 16 bytes",
        ),
        (
            vec!["--audit-key-env", "RRG_TEST_SHORT_KEY"],
            "at least 16 bytes",
        ),
        (
            vec!["--audit-key-env", "RRG_TEST_UNSET_KEY"],
            "'RRG_TEST_UNSET_KEY' is not set",
        ),
        (vec![], "requires --audit-key-file"),
    ]
    .into_iter()
    .map(|(key, diagnostic)| ([key, entity.to_vec()].concat(), diagnostic))
    .chain([
        (
            env_key.to_vec(),
            "requires --exception-ledger or --entity-id",
        ),
        (
            [&env_key[..], &["--entity-id", "acc_00000000000000c1"]].concat(),
            "must be an ent_ opaque identifier",
        ),
    ])
    .enumerate()
    {
        let output = tmp.0.join(format!("out{index}"));
        let args = [&["--audit-log", audit.to_str().unwrap()], &extra[..]].concat();
        let run = run_gate(output.clone(), &args);
        assert_eq!(run.status.code(), Some(1), "{run:?}");
        let error = String::from_utf8(run.stderr).unwrap();
        assert!(error.contains(diagnostic), "{diagnostic}: {error}");
        assert!(!output.exists() && !audit.exists(), "{diagnostic}");
    }
}

#[test]
fn gate_blocks_unsigned_or_tampered_ledger_and_writes_audit() {
    let tmp = TempDir::new();
    let kr = write_keyring(&tmp);
    let unsigned = tmp.0.join("unsigned.json");
    fs::write(&unsigned, r#"{"schema_version":1,"ledger_version":2,"entity_id":"ent_000000000000000a","tasks":[{"task_id":"ex_000000000000000a","opaque_ref":"acc_000000000000000a","state":"in_review","preparer_principal":"prep_a","assignee_principal":"prep_a","reviewer_principal":"rev_b","source_ref":"tb:1","proposed_treatment":"Accrue","rationale":"Cut-off","decision_owner":"rev_b","requires_review":true,"approved_by_principal":null,"approved_at":null,"approval_mac":null,"version":1}]}"#).unwrap();
    let audit = tmp.0.join("audit.jsonl");
    let blocked = run_gate(
        tmp.0.join("out_blocked"),
        &[
            "--exception-ledger",
            unsigned.to_str().unwrap(),
            "--keyring",
            kr.to_str().unwrap(),
            "--audit-log",
            audit.to_str().unwrap(),
        ],
    );
    assert_eq!(blocked.status.code(), Some(2), "{blocked:?}");
    assert!(
        String::from_utf8(blocked.stdout)
            .unwrap()
            .contains("BLOCKED")
    );
    assert!(
        fs::read_to_string(&audit)
            .unwrap()
            .contains("\"outcome\": \"blocked\"")
    );

    let key = tmp.0.join("audit.key");
    fs::write(&key, "test-hmac-key-material-32-bytes!").unwrap();
    let signed = tmp.0.join("signed.json");
    fs::write(&signed, r#"{"schema_version":1,"ledger_version":3,"entity_id":"ent_000000000000000a","tasks":[{"task_id":"ex_000000000000000a","opaque_ref":"acc_000000000000000a","state":"done","preparer_principal":"prep_a","assignee_principal":"prep_a","reviewer_principal":"rev_b","source_ref":"tb:1","proposed_treatment":"Accrue","rationale":"Cut-off","decision_owner":"rev_b","requires_review":true,"approved_by_principal":"rev_b","approved_at":"2026-12-07T01:02:03Z","approval_mac":"467e102e9f2f9231f0f698f888685c3726c89d9b7f7e9c7a4e677a9bb5835f8c","version":2}]}"#).unwrap();
    let bad_mac = run_gate(
        tmp.0.join("out_bad_mac"),
        &[
            "--exception-ledger",
            signed.to_str().unwrap(),
            "--keyring",
            kr.to_str().unwrap(),
            "--audit-log",
            tmp.0.join("audit.csv").to_str().unwrap(),
            "--audit-key-file",
            key.to_str().unwrap(),
        ],
    );
    assert_eq!(bad_mac.status.code(), Some(2), "{bad_mac:?}");
}

#[test]
fn gate_reports_errors_and_passes_clean_ledger() {
    let tmp = TempDir::new();
    let err = run_gate(
        tmp.0.join("out_err"),
        &[
            "--exception-ledger",
            tmp.0.join("nonexistent.json").to_str().unwrap(),
        ],
    );
    assert_eq!(err.status.code(), Some(1), "{err:?}");
    let audit_err = run_gate(
        tmp.0.join("out_audit_err"),
        &["--audit-log", tmp.0.join("audit.jsonl").to_str().unwrap()],
    );
    assert_eq!(audit_err.status.code(), Some(1), "{audit_err:?}");
    let key_err = run_gate(
        tmp.0.join("out_key_err"),
        &[
            "--audit-log",
            tmp.0.join("audit.jsonl").to_str().unwrap(),
            "--audit-key-file",
            tmp.0.join("missing.key").to_str().unwrap(),
        ],
    );
    assert_eq!(key_err.status.code(), Some(1), "{key_err:?}");
    let clean = tmp.0.join("clean.json");
    fs::write(
        &clean,
        r#"{"schema_version":1,"ledger_version":1,"entity_id":"ent_000000000000000a","tasks":[]}"#,
    )
    .unwrap();
    let ok = run_gate(
        tmp.0.join("out_ok"),
        &["--exception-ledger", clean.to_str().unwrap()],
    );
    assert_eq!(ok.status.code(), Some(0), "{ok:?}");
}
