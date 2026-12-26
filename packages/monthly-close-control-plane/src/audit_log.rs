// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Strictly PII-free audit log writer (JSONL or CSV) with RFC 2104
//! HMAC-SHA256 keyed pseudonymisation and real UTC wall-clock timestamps.
//! Keyed pseudonymisation prevents casual re-identification without a key;
//! it is not global irreversibility if the key is compromised.

use crate::{
    Result, isodate,
    pyjson::{self, Json},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub struct AuditEvent<'a> {
    pub timestamp: &'a str,
    pub actor_hash: &'a str,
    pub opaque_entity_id: &'a str,
    pub action: &'a str,
    pub opaque_record_ids: &'a [String],
    pub outcome: &'a str,
}

/// RFC 2104 HMAC-SHA256 returned as 64 lowercase hex characters.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> String {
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

/// Real UTC wall-clock timestamp (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn utc_now() -> String {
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

/// Keyed HMAC-SHA256 pseudonym for an actor identifier.
pub fn pseudonymise_principal(key: &[u8], principal: &str) -> String {
    format!(
        "prn_{}",
        &hmac_sha256(key, format!("arp:audit-actor:{principal}").as_bytes())[..16]
    )
}

/// Generates a per-invocation random 32-byte key for opaque reference hashing.
pub fn ephemeral_hash_key() -> Result<[u8; 32]> {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|e| format!("failed to generate hash key: {e}"))?;
    Ok(key)
}

/// Keyed, domain-separated HMAC-SHA256 opaque reference (16 lowercase hex chars).
pub fn hash_ref(key: &[u8], domain: &str, raw: &str) -> String {
    let payload = format!("arp.opaque_ref.v1|{domain}|{raw}");
    format!("{domain}_{}", &hmac_sha256(key, payload.as_bytes())[..16])
}

pub fn validate_timestamp(ts: &str) -> Result<()> {
    let b = ts.as_bytes();
    // `parse` takes a leading `+`.
    let ok = b.len() == 20
        && !ts.contains('+')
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

const OPAQUE_PREFIXES: [&str; 20] = [
    "prn", "rec", "cnt", "abn", "txn", "dup", "acc", "bnk", "sch", "tim", "stm", "ent", "ex",
    "tsk", "org", "ref", "run", "evd", "cov", "oop",
];

fn is_valid_hex_hash(
    value: &str,
    expected_prefixes: &[&str],
    min_len: usize,
    max_len: usize,
) -> bool {
    let Some((prefix, hex)) = value.split_once('_') else {
        return false;
    };
    expected_prefixes.contains(&prefix)
        && (min_len..=max_len).contains(&hex.len())
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn has_hyphen_digit_pii(value: &str) -> bool {
    let parts: Vec<&str> = value
        .split('-')
        .filter(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        .collect();
    if parts.len() == 2 && parts[0].len() == 4 && parts[1].len() == 2 {
        return false;
    }
    let digit_groups: usize = parts.iter().map(|p| p.len()).sum();
    let max_run = value
        .split(|c: char| !c.is_ascii_digit())
        .map(str::len)
        .max()
        .unwrap_or(0);
    digit_groups >= 6 || max_run >= 8
}

fn has_personal_name(value: &str) -> bool {
    const PERSON_LABELS: [&str; 7] = [
        "contact", "client", "vendor", "customer", "payee", "employee", "director",
    ];
    let mut prev_person_label = false;
    for word in value.split_whitespace() {
        let base = word.trim_end_matches(['.', ',', ';', ':', '!', '?']);
        let mixed_case = base.bytes().any(|b| b.is_ascii_uppercase())
            && base.bytes().any(|b| b.is_ascii_lowercase());
        if mixed_case || (prev_person_label && base.bytes().any(|b| b.is_ascii_alphabetic())) {
            return true;
        }
        prev_person_label = PERSON_LABELS.contains(&base.to_ascii_lowercase().as_str());
    }
    false
}

/// Validates structured `source_ref` tokens (`<kind>:<code_or_opaque>`).
/// Rejects spaces, uppercase personal names, emails, currency symbols and raw numeric IDs.
pub fn validate_source_ref(value: &str) -> Result<()> {
    let ok = (3..=96).contains(&value.len())
        && value.contains(':')
        && value.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b':' | b'.')
        })
        && !value
            .split(':')
            .any(|seg| seg.is_empty() || has_hyphen_digit_pii(seg));
    if !ok {
        return Err(
            "field 'source_ref' must be a structured lowercase '<kind>:<code_or_opaque>' reference without PII"
                .into(),
        );
    }
    Ok(())
}

/// Enforces an explicit ASCII-only lowercase + pure uppercase-acronym character policy for
/// free-text fields (`proposed_treatment`, `rationale`): rejects non-ASCII text, any mixed-case
/// token (catching personal names including hyphenated/apostrophe/compound forms), person-label
/// patterns, control characters, emails, currency amounts and raw numeric IDs.
/// Lowercase accounting notes and pure uppercase acronyms (e.g. "reclassify GST and BAS under AASB 16") are permitted.
pub fn reject_text_pii(value: &str, field: &str) -> Result<()> {
    if !value.is_ascii() {
        return Err(format!("field '{field}' must be ASCII-only"));
    }
    if value.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(format!(
            "field '{field}' must not contain control characters"
        ));
    }
    if value.contains('@') || value.contains('$') {
        return Err(format!(
            "field '{field}' must not contain email or currency PII"
        ));
    }
    if has_personal_name(value) {
        return Err(format!(
            "field '{field}' must not contain personal names; use coded accounting notes only"
        ));
    }
    for tok in value.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_') {
        if has_hyphen_digit_pii(tok) {
            return Err(format!(
                "field '{field}' contains raw numeric identifier pattern"
            ));
        }
    }
    Ok(())
}

/// Accepts only prefixed lowercase hex opaque identifiers (`<prefix>_<16..64 hex>`).
pub fn validate_opaque_token(value: &str, field: &str) -> Result<()> {
    if !is_valid_hex_hash(value, &OPAQUE_PREFIXES, 16, 64) {
        return Err(format!(
            "field '{field}' must be a prefixed opaque hex identifier (<prefix>_<16..64 hex>)"
        ));
    }
    Ok(())
}

pub fn validate_prefixed_opaque(value: &str, prefix: &str, field: &str) -> Result<()> {
    validate_opaque_token(value, field)?;
    if !value.starts_with(prefix) {
        return Err(format!(
            "field '{field}' must be a prefixed opaque identifier starting with '{prefix}'"
        ));
    }
    Ok(())
}

fn validate_audit_label(value: &str, field: &str) -> Result<()> {
    let ok = !value.is_empty()
        && value.len() <= 32
        && value.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    if !ok {
        return Err(format!(
            "audit log field '{field}' must be a lowercase label"
        ));
    }
    Ok(())
}

pub fn validate_event(event: &AuditEvent<'_>) -> Result<()> {
    validate_timestamp(event.timestamp)?;
    if !is_valid_hex_hash(event.actor_hash, &["prn"], 16, 16) {
        return Err("audit log 'actor_hash' must be a keyed prn_<16-hex> pseudonym".into());
    }
    validate_prefixed_opaque(event.opaque_entity_id, "ent_", "opaque_entity_id")?;
    validate_audit_label(event.action, "action")?;
    validate_audit_label(event.outcome, "outcome")?;
    for id in event.opaque_record_ids {
        validate_opaque_token(id, "opaque_record_ids")?;
    }
    Ok(())
}

fn io_err(e: std::io::Error) -> String {
    format!("audit log I/O error: {e}")
}

/// Refuses to append to a file that holds something else, such as the ledger. A
/// log that may be written but not read is taken on trust.
fn check_log(path: &Path) -> Result<()> {
    let mut start = Vec::new();
    let read = path.is_file()
        && File::open(path).is_ok_and(|file| file.take(16).read_to_end(&mut start).is_ok());
    let start = String::from_utf8_lossy(&start);
    let start = start.trim_start_matches('\u{feff}');
    let known = ["timestamp,", "{\"timestamp\""];
    if read && !start.is_empty() && !known.iter().any(|head| start.starts_with(head)) {
        return Err("the --audit-log file is not an audit log; nothing was added to it".into());
    }
    Ok(())
}

/// The log open to append to, created if there is none.
pub fn open(path: &Path) -> Result<File> {
    check_log(path)?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(io_err)
}

pub fn append_event(path: &Path, event: &AuditEvent<'_>) -> Result<()> {
    validate_event(event)?;
    let is_csv = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("csv"));
    let mut file = open(path)?;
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
    fn hmac_utc_and_audit_log_write_and_reject_pii() {
        // RFC 4231 Test Case 2 (key = "Jefe", data = "what do ya want for nothing?")
        assert_eq!(
            hmac_sha256(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // Long key (> 64 bytes) branch
        assert_eq!(hmac_sha256(&[0xaa; 80], b"data").len(), 64);
        assert!(validate_timestamp(&utc_now()).is_ok());
        assert!(validate_timestamp("2026-13-01T00:00:00Z").is_err());
        assert!(validate_timestamp("2026-12-07T+1:+2:+3Z").is_err());

        let dir = TempDir::new();
        let k1 = ephemeral_hash_key().unwrap();
        let k2 = b"second-distinct-key-material-32b";
        assert_ne!(
            hash_ref(&k1, "abn", "51824753556"),
            hash_ref(k2, "abn", "51824753556")
        );
        assert_eq!(
            hash_ref(k2, "abn", "51824753556"),
            hash_ref(k2, "abn", "51824753556")
        );
        let ids = vec![
            hash_ref(&k1, "rec", "line-1"),
            hash_ref(&k1, "rec", "line-2"),
        ];
        let actor = pseudonymise_principal(b"test-audit-key", "prn_alice01");
        let event = AuditEvent {
            timestamp: "2026-12-07T01:02:03Z",
            actor_hash: &actor,
            opaque_entity_id: "ent_000000000000000a",
            action: "health_check",
            opaque_record_ids: &ids,
            outcome: "review",
        };
        let jsonl = dir.join("audit.jsonl");
        append_event(&jsonl, &event).unwrap();
        assert!(
            std::fs::read_to_string(&jsonl)
                .unwrap()
                .contains("\"action\": \"health_check\"")
        );
        let csv = dir.join("audit.csv");
        append_event(&csv, &event).unwrap();
        append_event(&csv, &event).unwrap();
        assert_eq!(std::fs::read_to_string(&csv).unwrap().lines().count(), 3);
        assert!(append_event(&dir.0, &event).is_err());
    }

    #[test]
    fn rejects_raw_names_and_numeric_pii_shapes() {
        let abn_id = format!("{}-{}-{}-{}", "abn-51", "824", "753", "556");
        let tfn_id = format!("{}-{}-{}", "tfn-123", "456", "789");
        let bsb_id = format!("{}-{}-{}", "bsb", "062", "000");
        let bsb_num = format!("{}-{}", "062", "000");
        for bad in [
            "alice",
            "alice_smith",
            "acc_123456789012",
            "bnk_062000123456",
            abn_id.as_str(),
            tfn_id.as_str(),
            bsb_id.as_str(),
            bsb_num.as_str(),
            "alice@example.com",
            "$125.00",
            "ref_12345678",
            "123456",
            "x12345678y",
        ] {
            assert!(
                validate_opaque_token(bad, "id").is_err(),
                "should reject {bad}"
            );
        }
        let numeric_hash = format!("{}{}{}", "ent_", "00000000", "12345678");
        assert!(validate_opaque_token(&numeric_hash, "id").is_ok());
        assert!(validate_prefixed_opaque(&numeric_hash, "ent_", "entity").is_ok());
        assert!(validate_prefixed_opaque("acc_000000000000000a", "ent_", "entity").is_err());
        let bad_actor = AuditEvent {
            timestamp: "2026-12-07T01:02:03Z",
            actor_hash: "alice",
            opaque_entity_id: "ent_000000000000000a",
            action: "check",
            opaque_record_ids: &[],
            outcome: "ok",
        };
        assert!(validate_event(&bad_actor).is_err());
        assert!(validate_audit_label("Bad!", "action").is_err());
    }

    #[test]
    fn rejects_personal_names_and_bad_source_refs() {
        let bsb_txt = format!("{} {}-{}", "bsb", "062", "000");
        assert!(validate_source_ref("tb:2026-10:400").is_ok());
        assert!(validate_source_ref("Alice Smith").is_err());
        assert!(validate_source_ref("bad").is_err());
        assert!(validate_source_ref("tb:").is_err());
        assert!(reject_text_pii("accrue prepaid insurance per schedule 2026-10", "r").is_ok());
        assert!(reject_text_pii("reclassify GST and BAS under AASB 16 for FY26", "r").is_ok());
        assert!(reject_text_pii("Alice re invoice", "r").is_err());
        assert!(reject_text_pii("\u{00c9}lodie re invoice", "r").is_err());
        assert!(reject_text_pii("Anne-Marie re invoice", "r").is_err());
        assert!(reject_text_pii("O'Connor re invoice", "r").is_err());
        assert!(reject_text_pii("Contact Alice re invoice", "r").is_err());
        assert!(reject_text_pii("contact alice re invoice", "r").is_err());
        assert!(reject_text_pii("Alice Smith", "r").is_err());
        assert!(reject_text_pii("Reclassify Alice Smith invoice", "r").is_err());
        assert!(reject_text_pii("Alice's expense claim", "r").is_err());
        assert!(reject_text_pii("ctrl\x07char", "r").is_err());
        assert!(reject_text_pii("email a@b.com", "r").is_err());
        assert!(reject_text_pii("pay $50", "r").is_err());
        assert!(reject_text_pii(&bsb_txt, "r").is_err());
        assert!(reject_text_pii("id 12345678", "r").is_err());
    }
}
