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
        .args(["gate", "--profile", "month_end", "--pack"])
        .arg(&examples)
        .arg("--output")
        .arg(out)
        .args(extra)
        .output()
        .unwrap()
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
