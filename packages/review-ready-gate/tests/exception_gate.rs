// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

#[path = "../../../tests/support/child_profile.rs"]
mod child_profile;

use std::{fs, path::PathBuf};

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        let mut p = std::env::temp_dir();
        let unique = format!(
            "rrg-exc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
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

fn ledger_json(state: &str, approved_by: &str) -> String {
    format!(
        r#"{{"schema_version":1,"ledger_version":2,"entity_id":"ent_demo01","tasks":[{{"task_id":"EX-1","opaque_ref":"acc_1","state":"{state}","preparer_principal":"prep_a","assignee_principal":"prep_a","reviewer_principal":"rev_b","source_ref":"tb:1","proposed_treatment":"Accrue","rationale":"Cut-off","decision_owner":"rev_b","requires_review":true,"approved_by_principal":{approved_by},"version":1}}]}}"#
    )
}

#[test]
fn gate_blocks_on_unsigned_exception_ledger_and_passes_when_signed_off() {
    let tmp = TempDir::new();
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/month-end-ready");
    let unsigned = tmp.0.join("unsigned.json");
    fs::write(&unsigned, ledger_json("in_review", "null")).unwrap();
    let audit = tmp.0.join("audit.jsonl");
    let blocked = child_profile::command(env!("CARGO_BIN_EXE_review-ready"))
        .args(["gate", "--profile", "month_end", "--pack"])
        .arg(&examples)
        .arg("--output")
        .arg(tmp.0.join("out_blocked"))
        .arg("--exception-ledger")
        .arg(&unsigned)
        .arg("--audit-log")
        .arg(&audit)
        .output()
        .unwrap();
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

    let signed = tmp.0.join("signed.json");
    fs::write(&signed, ledger_json("done", "\"rev_b\"")).unwrap();
    let ready = child_profile::command(env!("CARGO_BIN_EXE_review-ready"))
        .args(["gate", "--profile", "month_end", "--pack"])
        .arg(&examples)
        .arg("--output")
        .arg(tmp.0.join("out_ready"))
        .arg("--exception-ledger")
        .arg(&signed)
        .output()
        .unwrap();
    assert_eq!(ready.status.code(), Some(0), "{ready:?}");
}

#[test]
fn gate_reports_missing_ledger_and_unwritable_audit_log() {
    let tmp = TempDir::new();
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/month-end-ready");
    let err = child_profile::command(env!("CARGO_BIN_EXE_review-ready"))
        .args(["gate", "--profile", "month_end", "--pack"])
        .arg(&examples)
        .arg("--output")
        .arg(tmp.0.join("out_err"))
        .arg("--exception-ledger")
        .arg(tmp.0.join("nonexistent.json"))
        .output()
        .unwrap();
    assert_eq!(err.status.code(), Some(1), "{err:?}");
    let audit_err = child_profile::command(env!("CARGO_BIN_EXE_review-ready"))
        .args(["gate", "--profile", "month_end", "--pack"])
        .arg(&examples)
        .arg("--output")
        .arg(tmp.0.join("out_audit_err"))
        .arg("--audit-log")
        .arg(&tmp.0)
        .output()
        .unwrap();
    assert_eq!(audit_err.status.code(), Some(1), "{audit_err:?}");
}
