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
    fs::OpenOptions,
    io::Write,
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

/// Opaque hashed reference for read-only report exports.
pub fn hash_ref(prefix: &str, raw: &str) -> String {
    format!("{prefix}_{}", &crate::sha256(raw.as_bytes())[..12])
}

pub fn validate_timestamp(ts: &str) -> Result<()> {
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
        && hex.bytes().any(|b| (b'a'..=b'f').contains(&b))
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
    digit_groups >= 6
}

fn has_raw_number_pii(value: &str) -> bool {
    const HASH_PREFIXES: [&str; 12] = [
        "prn", "rec", "cnt", "abn", "txn", "dup", "acc", "bnk", "sch", "tim", "stm", "ent",
    ];
    if is_valid_hex_hash(value, &HASH_PREFIXES, 12, 16) {
        return false;
    }
    if has_hyphen_digit_pii(value) {
        return true;
    }
    let digits: usize = value.bytes().filter(u8::is_ascii_digit).count();
    let suffix_digits = value
        .split_once('_')
        .is_some_and(|(_, s)| s.len() >= 6 && s.bytes().all(|b| b.is_ascii_digit()));
    if digits >= 6
        && (suffix_digits
            || value
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'-' || b == b'_'))
    {
        return true;
    }
    let mut run = 0usize;
    for b in value.bytes() {
        run = if b.is_ascii_digit() { run + 1 } else { 0 };
        if run >= 8 {
            return true;
        }
    }
    false
}

/// Rejects free-text fields containing raw emails, currency amounts, BSBs, ABNs or TFNs.
pub fn reject_text_pii(value: &str, field: &str) -> Result<()> {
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
    let tokens = value.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
    for tok in tokens {
        if has_hyphen_digit_pii(tok) {
            return Err(format!(
                "field '{field}' contains raw numeric identifier pattern"
            ));
        }
    }
    Ok(())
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

pub fn validate_prefixed_opaque(value: &str, prefix: &str, field: &str) -> Result<()> {
    validate_opaque_token(value, field)?;
    if !value.starts_with(prefix) || value.len() <= prefix.len() {
        return Err(format!(
            "field '{field}' must be a prefixed opaque identifier starting with '{prefix}'"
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

        let dir = TempDir::new();
        let ids = vec![hash_ref("rec", "line-1"), hash_ref("rec", "line-2")];
        let actor = pseudonymise_principal(b"test-audit-key", "prn_alice01");
        let event = AuditEvent {
            timestamp: "2026-12-07T01:02:03Z",
            actor_hash: &actor,
            opaque_entity_id: "ent_demo01",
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
        let bsb_txt = format!("{} {}", "bsb", bsb_num);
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
            let e = AuditEvent {
                timestamp: "2026-12-07T01:02:03Z",
                actor_hash: "prn_0123456789abcdef",
                opaque_entity_id: "ent_demo01",
                action: "check",
                opaque_record_ids: &[bad.to_string()],
                outcome: "ok",
            };
            if bad == "alice" || bad == "alice_smith" {
                assert!(validate_prefixed_opaque(bad, "ent_", "entity").is_err());
                let bad_actor = AuditEvent {
                    actor_hash: bad,
                    ..e
                };
                assert!(validate_event(&bad_actor).is_err());
            } else {
                assert!(validate_event(&e).is_err(), "should reject {bad}");
            }
        }
        assert!(reject_text_pii("normal rationale", "r").is_ok());
        assert!(reject_text_pii("ctrl\x07char", "r").is_err());
        assert!(reject_text_pii("email a@b.com", "r").is_err());
        assert!(reject_text_pii("pay $50", "r").is_err());
        assert!(reject_text_pii(&bsb_txt, "r").is_err());
        assert!(reject_text_pii("id 12345678", "r").is_err());
    }
}
