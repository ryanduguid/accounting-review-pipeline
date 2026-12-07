// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Strictly PII-free audit log writer (JSONL or CSV).
//! Rejects raw names, emails, amounts, ABNs, TFNs and BSBs before writing.

use crate::{
    Result, isodate,
    pyjson::{self, Json},
};
use std::{fs::OpenOptions, io::Write, path::Path};

pub struct AuditEvent<'a> {
    pub timestamp: &'a str,
    pub actor_hash: &'a str,
    pub opaque_entity_id: &'a str,
    pub action: &'a str,
    pub opaque_record_ids: &'a [String],
    pub outcome: &'a str,
}

pub fn hash_principal(principal: &str) -> String {
    format!("prn_{}", &crate::sha256(principal.as_bytes())[..16])
}

pub fn hash_ref(prefix: &str, raw: &str) -> String {
    format!("{prefix}_{}", &crate::sha256(raw.as_bytes())[..12])
}

fn validate_timestamp(ts: &str) -> Result<()> {
    let b = ts.as_bytes();
    let ok = b.len() == 20
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[19] == b'Z'
        && isodate::date_fromisoformat(&ts[..10]).is_some()
        && ts[11..13].parse::<u8>().is_ok_and(|h| h < 24)
        && ts[14..16].parse::<u8>().is_ok_and(|m| m < 60)
        && ts[17..19].parse::<u8>().is_ok_and(|s| s < 60);
    if !ok {
        return Err("audit log timestamp must be UTC YYYY-MM-DDTHH:MM:SSZ".into());
    }
    Ok(())
}

fn is_opaque_hash(value: &str) -> bool {
    let Some((prefix, hex)) = value.split_once('_') else {
        return false;
    };
    matches!(
        prefix,
        "prn" | "rec" | "cnt" | "abn" | "txn" | "dup" | "acc" | "bnk" | "sch" | "tim" | "stm"
    ) && (12..=16).contains(&hex.len())
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn has_raw_number_pii(value: &str) -> bool {
    if is_opaque_hash(value) {
        return false;
    }
    let digits: usize = value.bytes().filter(u8::is_ascii_digit).count();
    let only_num_sep = value
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'-' || b == b'_');
    if only_num_sep && digits >= 6 {
        return true;
    }
    let mut run = 0usize;
    for b in value.bytes() {
        if b.is_ascii_digit() {
            run += 1;
            if run >= 8 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

pub fn validate_opaque_token(value: &str, field: &str) -> Result<()> {
    let valid_chars = !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if !valid_chars || has_raw_number_pii(value) {
        return Err(format!(
            "audit log field '{field}' must be an opaque lowercase identifier without PII or raw numbers"
        ));
    }
    Ok(())
}

pub fn validate_event(event: &AuditEvent<'_>) -> Result<()> {
    validate_timestamp(event.timestamp)?;
    validate_opaque_token(event.actor_hash, "actor_hash")?;
    validate_opaque_token(event.opaque_entity_id, "opaque_entity_id")?;
    validate_opaque_token(event.action, "action")?;
    validate_opaque_token(event.outcome, "outcome")?;
    for id in event.opaque_record_ids {
        validate_opaque_token(id, "opaque_record_ids")?;
    }
    Ok(())
}

fn io_err(e: std::io::Error) -> String {
    format!("audit log I/O error: {e}")
}

pub fn append_event(path: &Path, event: &AuditEvent<'_>) -> Result<()> {
    validate_event(event)?;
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
        format!(
            "{},{},{},{},{},{}",
            event.timestamp,
            event.actor_hash,
            event.opaque_entity_id,
            event.action,
            event.opaque_record_ids.join(";"),
            event.outcome
        )
    } else {
        let obj = Json::object([
            ("timestamp", Json::str(event.timestamp)),
            ("actor_hash", Json::str(event.actor_hash)),
            ("opaque_entity_id", Json::str(event.opaque_entity_id)),
            ("action", Json::str(event.action)),
            (
                "opaque_record_ids",
                Json::Array(
                    event
                        .opaque_record_ids
                        .iter()
                        .map(|id| Json::str(id))
                        .collect(),
                ),
            ),
            ("outcome", Json::str(event.outcome)),
        ]);
        pyjson::dumps(&obj, false)
    };
    writeln!(file, "{line}").map_err(io_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn appends_jsonl_and_csv_and_rejects_raw_pii() {
        let dir = TempDir::new();
        let ids = vec![hash_ref("rec", "line-1"), hash_ref("rec", "line-2")];
        let event = AuditEvent {
            timestamp: "2026-12-07T01:02:03Z",
            actor_hash: &hash_principal("reviewer-alice"),
            opaque_entity_id: "ent_demo01",
            action: "health_check",
            opaque_record_ids: &ids,
            outcome: "review",
        };
        let jsonl = dir.join("audit.jsonl");
        append_event(&jsonl, &event).unwrap();
        let line = std::fs::read_to_string(&jsonl).unwrap();
        assert!(line.contains("\"action\": \"health_check\""));
        assert!(!line.contains("reviewer-alice"));

        let csv = dir.join("audit.csv");
        append_event(&csv, &event).unwrap();
        append_event(&csv, &event).unwrap();
        let lines: Vec<_> = std::fs::read_to_string(&csv)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("timestamp,actor_hash,"));

        // Reject bad timestamp, raw ABN, raw BSB, raw email, raw dollar amount, raw name with spaces
        let mut bad = AuditEvent {
            timestamp: "2026-13-01T00:00:00Z",
            ..event
        };
        assert!(validate_event(&bad).is_err());
        bad.timestamp = event.timestamp;
        for pii in [
            "51824753556",
            "062-000",
            "alice@example.com",
            "$125.00",
            "Alice Smith",
            "ref_12345678",
        ] {
            bad.actor_hash = pii;
            assert!(
                validate_event(&bad).is_err(),
                "expected rejection for {pii}"
            );
        }
        assert!(append_event(&dir.0, &event).is_err());
    }
}
