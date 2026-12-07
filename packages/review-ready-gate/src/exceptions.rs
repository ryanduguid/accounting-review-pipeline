// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Exception ledger cryptographic sign-off and segregation-of-duties gate check,
//! plus strictly PII-free keyed HMAC-SHA256 audit log emission (JSONL or CSV).

use crate::{
    Result,
    models::Finding,
    pyjson::{self, Json},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashSet},
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const VALID_STATES: [&str; 6] = [
    "to_do",
    "in_progress",
    "waiting_on_client",
    "in_review",
    "done",
    "skipped",
];

fn hmac_sha256(key: &[u8], data: &[u8]) -> String {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= block[i];
        opad[i] ^= block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if mo <= 2 { y + 1 } else { y };
    format!("{yr:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

pub struct VerifierKeyring {
    pub hmac_key: Vec<u8>,
    pub principals: HashSet<String>,
}

impl VerifierKeyring {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path).map_err(|e| format!("cannot read keyring: {e}"))?;
        let doc = pyjson::loads(&raw).map_err(|e| format!("invalid keyring JSON: {e:?}"))?;
        let hmac_key = req_str(&doc, "hmac_key")?;
        if hmac_key.len() < 16 {
            return Err("keyring 'hmac_key' must be at least 16 bytes".into());
        }
        let map = doc
            .get("principals")
            .and_then(Json::as_object)
            .ok_or("keyring missing 'principals' object")?;
        let mut principals = HashSet::new();
        for (k, _) in map {
            let id = k.to_utf8().ok_or("keyring principal must be UTF-8")?;
            principals.insert(id);
        }
        Ok(Self {
            hmac_key: hmac_key.into_bytes(),
            principals,
        })
    }
}

fn req_str(obj: &Json, key: &str) -> Result<String> {
    obj.get(key)
        .and_then(Json::as_pystr)
        .and_then(|s| s.to_utf8())
        .ok_or_else(|| format!("exception ledger missing string '{key}'"))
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

fn req_u64(obj: &Json, key: &str) -> Result<u64> {
    obj.get(key)
        .and_then(Json::as_plain_int)
        .and_then(|n| u64::try_from(n).ok())
        .ok_or_else(|| format!("exception ledger missing non-negative integer '{key}'"))
}

fn blocked(code: &str, reason: String, action: &str) -> Finding {
    Finding::new(code, "BLOCKED", "exception_ledger", reason, action)
}

struct LedgerCtx<'a> {
    schema_version: u64,
    ledger_version: u64,
    entity_id: &'a str,
    keyring: Option<&'a VerifierKeyring>,
}

struct ParsedTask {
    task_id: String,
    opaque_ref: String,
    state: String,
    preparer: String,
    assignee: String,
    reviewer: Option<String>,
    approved_by: Option<String>,
    approved_at: Option<String>,
    approval_mac: Option<String>,
    treatment: String,
    decision_owner: String,
    version: u64,
    requires_review: bool,
}

impl ParsedTask {
    fn from_json(item: &Json) -> Result<Self> {
        let requires_review = match item.get("requires_review") {
            Some(Json::Bool(b)) => *b,
            _ => return Err("exception ledger task missing boolean 'requires_review'".into()),
        };
        Ok(Self {
            task_id: req_str(item, "task_id")?,
            opaque_ref: req_str(item, "opaque_ref")?,
            state: req_str(item, "state")?,
            preparer: req_str(item, "preparer_principal")?,
            assignee: req_str(item, "assignee_principal")?,
            reviewer: opt_str(item, "reviewer_principal")?,
            approved_by: opt_str(item, "approved_by_principal")?,
            approved_at: opt_str(item, "approved_at")?,
            approval_mac: opt_str(item, "approval_mac")?,
            treatment: req_str(item, "proposed_treatment")?,
            decision_owner: req_str(item, "decision_owner")?,
            version: req_u64(item, "version")?,
            requires_review,
        })
    }
}

fn verify_approval_mac(ctx: &LedgerCtx<'_>, t: &ParsedTask, key: &[u8]) -> bool {
    let rev = t.reviewer.as_deref().unwrap_or("");
    let (Some(app), Some(at), Some(mac)) = (
        t.approved_by.as_deref(),
        t.approved_at.as_deref(),
        t.approval_mac.as_deref(),
    ) else {
        return false;
    };
    let payload = format!(
        "arp:exception-approval:v1\x00{}\x00{}\x00{}\x00{}\x00{}\x00{}\x00{rev}\x00{app}\x00done\x00{}\x00{at}",
        ctx.schema_version,
        ctx.entity_id,
        t.task_id,
        t.opaque_ref,
        t.preparer,
        t.assignee,
        t.version
    );
    ct_eq(
        mac.as_bytes(),
        hmac_sha256(key, payload.as_bytes()).as_bytes(),
    )
}

fn verify_done_task(ctx: &LedgerCtx<'_>, t: &ParsedTask, findings: &mut Vec<Finding>) {
    let Some(kr) = ctx.keyring else {
        findings.push(blocked(
            "KEYRING_REQUIRED",
            format!("Task {} is done without --keyring.", t.task_id),
            "Supply --keyring to verify approval_mac.",
        ));
        return;
    };
    if !verify_approval_mac(ctx, t, &kr.hmac_key) {
        findings.push(blocked(
            "INVALID_APPROVAL_MAC",
            format!(
                "Task {} has missing or invalid HMAC-SHA256 approval MAC.",
                t.task_id
            ),
            "Re-approve the task with a valid keyring.",
        ));
    }
    let rev = t.reviewer.as_deref().unwrap_or("");
    if !rev.is_empty() && t.approved_by.as_deref().is_some_and(|a| a != rev) {
        findings.push(blocked(
            "REVIEWER_MISMATCH",
            format!(
                "Task {} approver does not match assigned reviewer.",
                t.task_id
            ),
            "Require sign-off from the assigned independent reviewer.",
        ));
    }
}

fn check_sod(t: &ParsedTask, findings: &mut Vec<Finding>) {
    let sod_bad = t
        .approved_by
        .as_deref()
        .is_some_and(|a| a == t.preparer || a == t.assignee)
        || t.reviewer
            .as_deref()
            .is_some_and(|r| r == t.preparer || r == t.assignee)
        || (t.requires_review && t.decision_owner == t.preparer);
    if sod_bad {
        findings.push(blocked(
            "SEGREGATION_OF_DUTIES_VIOLATION",
            format!("Task {} violates segregation of duties.", t.task_id),
            "Assign distinct preparer and reviewer principals.",
        ));
    }
}

fn check_task_principals_and_sod(ctx: &LedgerCtx<'_>, t: &ParsedTask, findings: &mut Vec<Finding>) {
    let empty_p = t.preparer.trim().is_empty()
        || t.assignee.trim().is_empty()
        || t.decision_owner.trim().is_empty();
    let unreg = ctx.keyring.is_some_and(|kr| {
        !kr.principals.contains(&t.preparer)
            || !kr.principals.contains(&t.assignee)
            || !kr.principals.contains(&t.decision_owner)
            || t.reviewer
                .as_deref()
                .is_some_and(|r| !kr.principals.contains(r))
            || t.approved_by
                .as_deref()
                .is_some_and(|a| !kr.principals.contains(a))
    });
    if empty_p || unreg {
        findings.push(blocked(
            "UNREGISTERED_PRINCIPAL",
            format!(
                "Task {} references an empty or unregistered principal.",
                t.task_id
            ),
            "Use registered keyring principals.",
        ));
    }
    if t.state == "done" {
        verify_done_task(ctx, t, findings);
    } else if t.state != "skipped" || t.requires_review || !t.treatment.is_empty() {
        findings.push(blocked(
            "EXCEPTION_SIGN_OFF_MISSING",
            format!(
                "Task {} is '{}' without independent sign-off.",
                t.task_id, t.state
            ),
            "Complete independent reviewer sign-off.",
        ));
    }
    check_sod(t, findings);
}

fn check_task(
    ctx: &LedgerCtx<'_>,
    item: &Json,
    seen: &mut BTreeSet<String>,
    findings: &mut Vec<Finding>,
) -> Result<()> {
    let t = ParsedTask::from_json(item)?;
    if !is_opaque_id(&t.task_id) || !is_opaque_id(&t.opaque_ref) {
        findings.push(blocked(
            "INVALID_OPAQUE_REF",
            "Task identifier or opaque_ref contains disallowed PII shape.".into(),
            "Use opaque lowercase identifiers.",
        ));
    }
    if !seen.insert(t.task_id.clone()) {
        findings.push(blocked(
            "DUPLICATE_TASK_ID",
            format!("Duplicate task_id {}.", t.task_id),
            "Deduplicate task_id entries.",
        ));
    }
    if !VALID_STATES.contains(&t.state.as_str()) {
        findings.push(blocked(
            "INVALID_TASK_STATE",
            format!("Task {} has invalid state '{}'.", t.task_id, t.state),
            "Use a valid TaskState.",
        ));
    }
    if t.version == 0 || t.version > ctx.ledger_version {
        findings.push(blocked(
            "LEDGER_VERSION_INCONSISTENT",
            format!(
                "Task {} version {} exceeds ledger_version.",
                t.task_id, t.version
            ),
            "Regenerate ledger cleanly.",
        ));
    }
    check_task_principals_and_sod(ctx, &t, findings);
    Ok(())
}

pub fn validate_exception_ledger(path: &Path, keyring_path: Option<&Path>) -> Result<Vec<Finding>> {
    let raw = fs::read_to_string(path).map_err(|e| format!("cannot read exception ledger: {e}"))?;
    let doc = pyjson::loads(&raw).map_err(|e| format!("invalid exception ledger JSON: {e:?}"))?;
    let keyring = match keyring_path {
        Some(p) => Some(VerifierKeyring::load(p)?),
        None => None,
    };
    let schema_version = req_u64(&doc, "schema_version")?;
    let ledger_version = req_u64(&doc, "ledger_version")?;
    let entity_id = req_str(&doc, "entity_id")?;
    let tasks = doc
        .get("tasks")
        .and_then(Json::as_array)
        .ok_or("exception ledger missing 'tasks' array")?;
    let mut findings = Vec::new();
    if schema_version != 1 {
        findings.push(blocked(
            "UNSUPPORTED_SCHEMA_VERSION",
            format!("Unsupported exception ledger schema_version {schema_version}."),
            "Use schema_version 1.",
        ));
    }
    if ledger_version == 0 {
        findings.push(blocked(
            "LEDGER_VERSION_INCONSISTENT",
            "Ledger version must be >= 1.".into(),
            "Initialise ledger properly.",
        ));
    }
    if !entity_id.starts_with("ent_") || !is_opaque_id(&entity_id) {
        findings.push(blocked(
            "INVALID_OPAQUE_REF",
            "Ledger entity_id must be a prefixed opaque identifier.".into(),
            "Use an ent_* opaque identifier.",
        ));
    }
    let ctx = LedgerCtx {
        schema_version,
        ledger_version,
        entity_id: &entity_id,
        keyring: keyring.as_ref(),
    };
    let mut seen = BTreeSet::new();
    for item in tasks {
        check_task(&ctx, item, &mut seen, &mut findings)?;
    }
    Ok(findings)
}

fn is_valid_hex_hash(value: &str) -> bool {
    value.split_once('_').is_some_and(|(p, h)| {
        matches!(
            p,
            "prn"
                | "rec"
                | "cnt"
                | "abn"
                | "txn"
                | "dup"
                | "acc"
                | "bnk"
                | "sch"
                | "tim"
                | "stm"
                | "ent"
        ) && (12..=16).contains(&h.len())
            && h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && h.bytes().any(|b| (b'a'..=b'f').contains(&b))
    })
}

pub fn is_opaque_id(value: &str) -> bool {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return false;
    }
    if is_valid_hex_hash(value) {
        return true;
    }
    let hyphen_digits: usize = value
        .split('-')
        .filter(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        .map(str::len)
        .sum();
    let digits: usize = value.bytes().filter(u8::is_ascii_digit).count();
    let suffix_digits = value
        .split_once('_')
        .is_some_and(|(_, s)| s.len() >= 6 && s.bytes().all(|b| b.is_ascii_digit()));
    if hyphen_digits >= 6
        || (digits >= 6
            && (suffix_digits
                || value
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b == b'-' || b == b'_')))
    {
        return false;
    }
    let mut run = 0usize;
    for b in value.bytes() {
        run = if b.is_ascii_digit() { run + 1 } else { 0 };
        if run >= 8 {
            return false;
        }
    }
    true
}

fn io_err(e: std::io::Error) -> String {
    format!("audit log I/O error: {e}")
}

pub fn append_audit_log(
    path: &Path,
    hmac_key: &[u8],
    entity_id: &str,
    actor_id: &str,
    status: &str,
) -> Result<()> {
    let outcome = status.to_ascii_lowercase();
    if !entity_id.starts_with("ent_") || !is_opaque_id(entity_id) || !is_opaque_id(&outcome) {
        return Err("audit log entity_id and outcome must be opaque lowercase identifiers".into());
    }
    let ts = utc_now();
    let actor_hash = format!(
        "prn_{}",
        &hmac_sha256(hmac_key, format!("arp:audit-actor:{actor_id}").as_bytes())[..16]
    );
    let is_csv = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("csv"));
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(io_err)?;
    let line = if is_csv {
        if file.metadata().map_err(io_err)?.len() == 0 {
            writeln!(
                file,
                "timestamp,actor_hash,opaque_entity_id,action,opaque_record_ids,outcome"
            )
            .map_err(io_err)?;
        }
        format!("{ts},{actor_hash},{entity_id},review_ready_gate,,{outcome}")
    } else {
        let event = Json::object([
            ("timestamp", Json::str(&ts)),
            ("actor_hash", Json::str(&actor_hash)),
            ("opaque_entity_id", Json::str(entity_id)),
            ("action", Json::str("review_ready_gate")),
            ("opaque_record_ids", Json::Array(Vec::new())),
            ("outcome", Json::str(&outcome)),
        ]);
        pyjson::dumps(&event, false)
    };
    writeln!(file, "{line}").map_err(io_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn write_keyring(dir: &TempDir) -> std::path::PathBuf {
        let p = dir.join("keyring.json");
        fs::write(&p, r#"{"hmac_key":"test-hmac-key-material-32-bytes!","principals":{"prep_a":"x","rev_b":"y","rev_c":"z"}}"#).unwrap();
        p
    }

    #[test]
    fn verifies_valid_hmac_and_blocks_tampering_sod_and_missing_keyring() {
        let dir = TempDir::new();
        let kr = write_keyring(&dir);
        let key = b"test-hmac-key-material-32-bytes!";
        let mac = hmac_sha256(
            key,
            b"arp:exception-approval:v1\x001\x00ent_demo01\x00ex_1\x00acc_deadbeef1234\x00prep_a\x00prep_a\x00rev_b\x00rev_b\x00done\x002\x002026-12-07T01:02:03Z",
        );
        let clean = dir.join("clean.json");
        fs::write(&clean, format!(r#"{{"schema_version":1,"ledger_version":3,"entity_id":"ent_demo01","tasks":[{{"task_id":"ex_1","opaque_ref":"acc_deadbeef1234","state":"done","preparer_principal":"prep_a","assignee_principal":"prep_a","reviewer_principal":"rev_b","source_ref":"tb:1","proposed_treatment":"Accrue","rationale":"Cut-off","decision_owner":"rev_b","requires_review":true,"approved_by_principal":"rev_b","approved_at":"2026-12-07T01:02:03Z","approval_mac":"{mac}","version":2}},{{"task_id":"ex_skip","opaque_ref":"acc_deadbeef1234","state":"skipped","preparer_principal":"prep_a","assignee_principal":"prep_a","reviewer_principal":null,"source_ref":"tb:2","proposed_treatment":"","rationale":"N/A","decision_owner":"rev_b","requires_review":false,"approved_by_principal":null,"approved_at":null,"approval_mac":null,"version":1}}]}}"#)).unwrap();
        assert!(
            validate_exception_ledger(&clean, Some(&kr))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            validate_exception_ledger(&clean, None).unwrap()[0].code,
            "KEYRING_REQUIRED"
        );
        let null_mac = dir.join("null_mac.json");
        fs::write(&null_mac, r#"{"schema_version":1,"ledger_version":2,"entity_id":"ent_demo01","tasks":[{"task_id":"ex_1","opaque_ref":"acc_deadbeef1234","state":"done","preparer_principal":"prep_a","assignee_principal":"prep_a","reviewer_principal":"rev_b","source_ref":"tb:1","proposed_treatment":"","rationale":"ok","decision_owner":"rev_b","requires_review":false,"approved_by_principal":"rev_b","approved_at":null,"approval_mac":null,"version":1}]}"#).unwrap();
        assert_eq!(
            validate_exception_ledger(&null_mac, Some(&kr)).unwrap()[0].code,
            "INVALID_APPROVAL_MAC"
        );
        let bad = dir.join("bad.json");
        fs::write(&bad, r#"{"schema_version":2,"ledger_version":0,"entity_id":"alice","tasks":[{"task_id":"ex_1","opaque_ref":"acc_123456789012","state":"done","preparer_principal":"prep_a","assignee_principal":"prep_a","reviewer_principal":"rev_b","source_ref":"tb:1","proposed_treatment":"Accrue","rationale":"Cut-off","decision_owner":"prep_a","requires_review":true,"approved_by_principal":"rev_c","approved_at":"2026-12-07T01:02:03Z","approval_mac":"bad","version":5},{"task_id":"ex_1","opaque_ref":"acc_deadbeef1234","state":"bogus","preparer_principal":"","assignee_principal":"ghost","reviewer_principal":null,"source_ref":"tb:2","proposed_treatment":"","rationale":"ok","decision_owner":"rev_b","requires_review":false,"approved_by_principal":null,"approved_at":null,"approval_mac":null,"version":1}]}"#).unwrap();
        let codes: Vec<String> = validate_exception_ledger(&bad, Some(&kr))
            .unwrap()
            .into_iter()
            .map(|f| f.code)
            .collect();
        for exp in [
            "UNSUPPORTED_SCHEMA_VERSION",
            "LEDGER_VERSION_INCONSISTENT",
            "INVALID_OPAQUE_REF",
            "INVALID_APPROVAL_MAC",
            "REVIEWER_MISMATCH",
            "SEGREGATION_OF_DUTIES_VIOLATION",
            "DUPLICATE_TASK_ID",
            "INVALID_TASK_STATE",
            "UNREGISTERED_PRINCIPAL",
            "EXCEPTION_SIGN_OFF_MISSING",
        ] {
            assert!(codes.iter().any(|c| c == exp), "missing {exp} in {codes:?}");
        }
    }

    #[test]
    fn audit_log_supports_jsonl_csv_and_rejects_pii() {
        let dir = TempDir::new();
        let key = b"test-hmac-key-material-32-bytes!";
        assert_eq!(hmac_sha256(&[0xaa; 80], b"x").len(), 64);
        for bad in [
            "acc_123456789012",
            "bnk_062000123456",
            "abn-51-824-753-556",
            "tfn-123-456-789",
            "bsb-062-000",
            "ref_12345678",
            "123456",
            "x12345678y",
            "Bad Name!",
        ] {
            assert!(!is_opaque_id(bad), "should reject {bad}");
        }
        let log = dir.join("audit.jsonl");
        append_audit_log(&log, key, "ent_demo01", "rev_b", "BLOCKED").unwrap();
        assert!(
            fs::read_to_string(&log)
                .unwrap()
                .contains("\"outcome\": \"blocked\"")
        );
        let csv = dir.join("audit.csv");
        append_audit_log(&csv, key, "ent_demo01", "rev_b", "READY").unwrap();
        append_audit_log(&csv, key, "ent_demo01", "rev_b", "READY").unwrap();
        assert_eq!(fs::read_to_string(&csv).unwrap().lines().count(), 3);
        assert!(append_audit_log(&log, key, "alice", "rev_b", "READY").is_err());
        assert!(append_audit_log(&dir.0, key, "ent_demo01", "rev_b", "READY").is_err());
        assert!(req_str(&Json::object([]), "k").is_err());
        assert!(opt_str(&Json::object([("k", Json::int(1))]), "k").is_err());
        assert!(req_u64(&Json::object([]), "k").is_err());
        let short_kr = dir.join("short.json");
        fs::write(&short_kr, r#"{"hmac_key":"short","principals":{}}"#).unwrap();
        assert!(VerifierKeyring::load(&short_kr).is_err());
        let bad_bool = dir.join("bad_bool.json");
        fs::write(&bad_bool, r#"{"schema_version":1,"ledger_version":1,"entity_id":"ent_demo01","tasks":[{"task_id":"t1","opaque_ref":"acc_deadbeef1234","state":"to_do","preparer_principal":"a","assignee_principal":"a","reviewer_principal":null,"source_ref":"s","proposed_treatment":"","rationale":"r","decision_owner":"a","requires_review":"yes","approved_by_principal":null,"version":1}]}"#).unwrap();
        assert!(validate_exception_ledger(&bad_bool, None).is_err());
    }
}
