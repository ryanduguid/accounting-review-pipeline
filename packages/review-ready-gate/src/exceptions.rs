// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Exception ledger sign-off and segregation-of-duties gate check, plus
//! strictly PII-free audit log emission.

use crate::{
    Result,
    models::Finding,
    pyjson::{self, Json},
};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

fn req_str(obj: &Json, key: &str) -> Result<String> {
    obj.get(key)
        .and_then(Json::as_pystr)
        .and_then(|s| s.to_utf8())
        .ok_or_else(|| format!("exception ledger task missing string '{key}'"))
}

fn opt_str(obj: &Json, key: &str) -> Result<Option<String>> {
    match obj.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Str(s)) => Ok(Some(s.to_utf8().ok_or("field must be UTF-8")?)),
        _ => Err(format!(
            "exception ledger field '{key}' must be string or null"
        )),
    }
}

fn check_task(item: &Json, findings: &mut Vec<Finding>) -> Result<()> {
    let task_id = req_str(item, "task_id")?;
    let state = req_str(item, "state")?;
    let preparer = req_str(item, "preparer_principal")?;
    let assignee = req_str(item, "assignee_principal")?;
    let reviewer = opt_str(item, "reviewer_principal")?;
    let approved_by = opt_str(item, "approved_by_principal")?;
    let treatment = req_str(item, "proposed_treatment")?;
    let requires_review = match item.get("requires_review") {
        Some(Json::Bool(b)) => *b,
        _ => return Err("exception ledger task missing boolean 'requires_review'".into()),
    };
    let gated = requires_review || !treatment.is_empty();
    if state == "done" && approved_by.is_none() {
        findings.push(Finding::new(
            "APPROVAL_BYPASS_DETECTED",
            "BLOCKED",
            "exception_ledger",
            format!("Exception task {task_id} is marked done without reviewer approval."),
            "Return the pack and require independent reviewer approval through in_review.",
        ));
    } else if gated && (state != "done" || approved_by.is_none()) {
        findings.push(Finding::new(
            "EXCEPTION_SIGN_OFF_MISSING",
            "BLOCKED",
            "exception_ledger",
            format!("Reviewer-gated exception task {task_id} is '{state}' without sign-off."),
            "Complete independent reviewer sign-off before releasing the close pack.",
        ));
    }
    let sod_bad = approved_by
        .as_deref()
        .is_some_and(|a| a == preparer || a == assignee)
        || reviewer
            .as_deref()
            .is_some_and(|r| r == preparer || r == assignee);
    if sod_bad {
        findings.push(Finding::new(
            "SEGREGATION_OF_DUTIES_VIOLATION",
            "BLOCKED",
            "exception_ledger",
            format!("Exception task {task_id} violates preparer/reviewer segregation of duties."),
            "Assign an independent reviewer principal distinct from preparer and assignee.",
        ));
    }
    Ok(())
}

pub fn validate_exception_ledger(path: &Path) -> Result<Vec<Finding>> {
    let raw = fs::read_to_string(path).map_err(|e| format!("cannot read exception ledger: {e}"))?;
    let doc = pyjson::loads(&raw).map_err(|e| format!("invalid exception ledger JSON: {e:?}"))?;
    let tasks = doc
        .get("tasks")
        .and_then(Json::as_array)
        .ok_or("exception ledger missing 'tasks' array")?;
    let mut findings = Vec::new();
    for item in tasks {
        check_task(item, &mut findings)?;
    }
    Ok(findings)
}

fn is_opaque_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

pub fn append_audit_log(path: &Path, entity_id: &str, actor_id: &str, status: &str) -> Result<()> {
    let outcome = status.to_ascii_lowercase();
    if !is_opaque_id(entity_id) || !is_opaque_id(&outcome) {
        return Err("audit log entity_id and outcome must be opaque lowercase identifiers".into());
    }
    let actor_hash = format!("prn_{}", &crate::sha256(actor_id.as_bytes())[..16]);
    let event = Json::object([
        ("timestamp", Json::str("2026-12-07T00:00:00Z")),
        ("actor_hash", Json::str(&actor_hash)),
        ("opaque_entity_id", Json::str(entity_id)),
        ("action", Json::str("review_ready_gate")),
        ("opaque_record_ids", Json::Array(Vec::new())),
        ("outcome", Json::str(&outcome)),
    ]);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("cannot open audit log: {e}"))?;
    writeln!(file, "{}", pyjson::dumps(&event, false)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn validates_unsigned_bypass_sod_and_clean_ledgers() {
        let dir = TempDir::new();
        let ledger = dir.join("ledger.json");
        fs::write(
            &ledger,
            r#"{"schema_version":1,"ledger_version":3,"entity_id":"ent_demo01","tasks":[{"task_id":"EX-1","opaque_ref":"acc_1","state":"in_review","preparer_principal":"prep_a","assignee_principal":"prep_a","reviewer_principal":"rev_b","source_ref":"tb:1","proposed_treatment":"Accrue","rationale":"Cut-off","decision_owner":"rev_b","requires_review":true,"approved_by_principal":null,"version":1},{"task_id":"EX-2","opaque_ref":"acc_2","state":"done","preparer_principal":"prep_a","assignee_principal":"prep_a","reviewer_principal":"prep_a","source_ref":"tb:2","proposed_treatment":"","rationale":"Bypass","decision_owner":"prep_a","requires_review":false,"approved_by_principal":null,"version":1}]}"#,
        )
        .unwrap();
        let findings = validate_exception_ledger(&ledger).unwrap();
        let codes: Vec<&str> = findings.iter().map(|f| f.code.as_str()).collect();
        assert_eq!(
            codes,
            vec![
                "EXCEPTION_SIGN_OFF_MISSING",
                "APPROVAL_BYPASS_DETECTED",
                "SEGREGATION_OF_DUTIES_VIOLATION"
            ]
        );
        assert!(findings.iter().all(|f| f.status == "BLOCKED"));

        let clean = dir.join("clean.json");
        fs::write(
            &clean,
            r#"{"schema_version":1,"ledger_version":4,"entity_id":"ent_demo01","tasks":[{"task_id":"EX-1","opaque_ref":"acc_1","state":"done","preparer_principal":"prep_a","assignee_principal":"prep_a","reviewer_principal":"rev_b","source_ref":"tb:1","proposed_treatment":"Accrue","rationale":"Cut-off","decision_owner":"rev_b","requires_review":true,"approved_by_principal":"rev_b","version":2}]}"#,
        )
        .unwrap();
        assert!(validate_exception_ledger(&clean).unwrap().is_empty());

        let log = dir.join("audit.jsonl");
        append_audit_log(&log, "ent_demo01", "reviewer_bob", "BLOCKED").unwrap();
        let text = fs::read_to_string(&log).unwrap();
        assert!(text.contains("\"outcome\": \"blocked\"") && !text.contains("reviewer_bob"));
        assert!(append_audit_log(&log, "Bad Name!", "bob", "READY").is_err());
        assert!(append_audit_log(&dir.0, "ent_demo01", "bob", "READY").is_err());
        assert!(req_str(&Json::object([]), "k").is_err());
        assert!(opt_str(&Json::object([("k", Json::int(1))]), "k").is_err());
        let bad_bool = dir.join("bad_bool.json");
        fs::write(&bad_bool, r#"{"tasks":[{"task_id":"T","state":"to_do","preparer_principal":"a","assignee_principal":"a","reviewer_principal":null,"approved_by_principal":null,"proposed_treatment":"","requires_review":"yes"}]}"#).unwrap();
        assert!(validate_exception_ledger(&bad_bool).is_err());
    }
}
