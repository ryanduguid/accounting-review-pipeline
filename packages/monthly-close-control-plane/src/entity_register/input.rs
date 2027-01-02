// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::{
    BasFrequency, DISALLOWED_PII_FIELDS, EntityRecord, EntityType, GstBasis, Identifier,
    SourceKind, SourceRegister, TaxConfig, check_allowed_keys, has_bsb_pattern, is_valid_acn,
    is_valid_tfn9, screen_ascii_safe,
};
use crate::{
    Result, audit_log,
    clearing_tieout::has_digit_run_pii,
    health_check, isodate,
    pyjson::{self, Json},
};
use num_traits::ToPrimitive;
use std::collections::BTreeSet;

const ROOT_KEYS: &[&str] = &["schema_version", "as_of", "sources"];
const SOURCE_KEYS: &[&str] = &[
    "source_id",
    "source_kind",
    "source_fingerprint",
    "tracks_tax_config",
    "entities",
];
const ENTITY_KEYS: &[&str] = &[
    "entity_id",
    "entity_type",
    "abn",
    "acn",
    "gst_basis",
    "bas_frequency",
    "group_id",
];

const PII_WORDS: &[&str] = &[
    "tfn", "dob", "bsb", "phone", "mobile", "bank", "acct", "email", "alice", "bob", "john",
    "jane", "smith", "doe", "jones", "emily", "brown",
];

fn to_utf8_str(v: &Json) -> Option<String> {
    v.as_pystr().and_then(pyjson::PyStr::to_utf8)
}

fn req_str(obj: &Json, key: &str) -> Result<String> {
    obj.get(key)
        .and_then(to_utf8_str)
        .ok_or_else(|| format!("entity-register input missing string '{key}'"))
}

fn opt_str(obj: &Json, key: &str) -> Result<Option<String>> {
    match obj.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(v) => to_utf8_str(v)
            .map(Some)
            .ok_or_else(|| format!("field '{key}' must be a string or null")),
    }
}

fn opt_bool_default(obj: &Json, key: &str, default: bool) -> Result<bool> {
    match obj.get(key) {
        None => Ok(default),
        Some(Json::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("field '{key}' must be a boolean")),
    }
}

fn screen_token_string(text: &str, field: &str) -> Result<()> {
    screen_ascii_safe(text, field, 64)?;
    let allow = text
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'));
    if !allow {
        return Err(format!("field '{field}' contains disallowed characters"));
    }
    audit_log::reject_text_pii(text, field)?;
    let words_ok = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .all(|w| !PII_WORDS.contains(&w.to_ascii_lowercase().as_str()));
    if !words_ok || has_digit_run_pii(text) || has_bsb_pattern(text) {
        return Err(format!("field '{field}' failed TFN/BSB/PII screening"));
    }
    Ok(())
}

fn static_schema_label(parent_key: Option<&str>) -> (&'static str, bool) {
    match parent_key {
        Some("abn") => ("abn", true),
        Some("acn") => ("acn", true),
        Some("as_of") => ("as_of", true),
        Some("source_fingerprint") => ("source_fingerprint", true),
        Some(k) if ROOT_KEYS.contains(&k) => ("root field", false),
        Some(k) if SOURCE_KEYS.contains(&k) => ("source field", false),
        Some(k) if ENTITY_KEYS.contains(&k) => ("entity field", false),
        Some(_) => ("object value", false),
        None => ("array item", false),
    }
}

fn reject_pii_tree(value: &Json, parent_key: Option<&str>) -> Result<()> {
    match value {
        Json::Str(s) => {
            let text = s
                .to_utf8()
                .ok_or("entity-register input contains invalid UTF-8 surrogate")?;
            let (field, schema_typed) = static_schema_label(parent_key);
            if schema_typed {
                screen_ascii_safe(&text, field, 64)?;
            } else {
                screen_token_string(&text, field)?;
            }
        }
        Json::Array(items) => {
            for item in items {
                reject_pii_tree(item, None)?;
            }
        }
        Json::Object(pairs) => {
            for (k, v) in pairs {
                let key = k
                    .to_utf8()
                    .ok_or("entity-register input key contains invalid UTF-8 surrogate")?;
                let norm = key.to_ascii_lowercase().replace(['-', ' '], "_");
                if DISALLOWED_PII_FIELDS.contains(&norm.as_str()) {
                    return Err("disallowed PII field rejected".into());
                }
                screen_token_string(&key, "object key")?;
                reject_pii_tree(v, Some(norm.as_str()))?;
            }
        }
        Json::Null | Json::Bool(_) | Json::Int(_) | Json::Float(_) => {}
    }
    Ok(())
}

fn is_coded_segment(seg: &str) -> bool {
    if (1..=5).contains(&seg.len()) && seg.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if matches!(seg, "Q1" | "Q2" | "Q3" | "Q4" | "H1" | "H2") {
        return true;
    }
    if let Some(m) = seg.strip_prefix('M') {
        return matches!(
            m,
            "01" | "02" | "03" | "04" | "05" | "06" | "07" | "08" | "09" | "10" | "11" | "12"
        );
    }
    if let Some(fy) = seg.strip_prefix("FY") {
        return matches!(fy.len(), 2 | 4) && fy.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

fn is_hex_opaque(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|hex| {
        (16..=64).contains(&hex.len())
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn validate_coded_id(
    value: &str,
    opaque_prefixes: &[&str],
    code_prefix: &str,
    field: &str,
) -> Result<()> {
    let opaque_ok = opaque_prefixes.iter().any(|p| is_hex_opaque(value, p));
    let coded_ok = value.split_once('-').is_some_and(|(prefix, rest)| {
        prefix == code_prefix
            && !rest.is_empty()
            && rest.split('-').all(is_coded_segment)
            && rest.bytes().any(|b| b.is_ascii_digit())
    });
    if !(opaque_ok || coded_ok) || has_digit_run_pii(value) || has_bsb_pattern(value) {
        return Err(format!(
            "field '{field}' must be a coded '{code_prefix}-...' or opaque identifier without TFN/BSB/PII"
        ));
    }
    Ok(())
}

const SOURCE_EXACT_TOKENS: &[&str] = &[
    "xero",
    "myob",
    "qbo",
    "ato",
    "asic",
    "xpm",
    "bgl",
    "class",
    "sf360",
    "practice_register",
    "trust_register",
    "corporate_register",
    "tax_register",
    "practice_management",
    "ledger",
];
const SOURCE_HEX_PREFIXES: &[&str] = &[
    "src_", "reg_", "sys_", "ato_", "asic_", "xero_", "myob_", "qbo_",
];
const SOURCE_CODED_PREFIXES: &[&str] = &[
    "src_",
    "reg_",
    "sys_",
    "ato_",
    "asic_",
    "xero_",
    "myob_",
    "qbo_",
    "xpm_",
    "bgl_",
    "class_",
    "sf360_",
    "practice_register_",
    "trust_register_",
    "corporate_register_",
    "tax_register_",
];
const SOURCE_SUFFIX_TAGS: &[&str] = &[
    "pms",
    "gl",
    "ledger",
    "register",
    "main",
    "primary",
    "secondary",
    "au",
    "nz",
    "prod",
    "xero",
    "myob",
    "qbo",
    "ato",
    "asic",
    "xpm",
    "bgl",
    "class",
    "sf360",
    "trust",
    "tax",
    "corp",
    "corporate",
    "practice",
    "entity",
    "group",
];

fn is_valid_source_suffix_seg(seg: &str) -> bool {
    let single_alpha = seg.len() == 1 && seg.bytes().all(|b| b.is_ascii_lowercase());
    let digits = (1..=5).contains(&seg.len()) && seg.bytes().all(|b| b.is_ascii_digit());
    let fy = seg
        .strip_prefix("fy")
        .is_some_and(|y| matches!(y.len(), 2 | 4) && y.bytes().all(|b| b.is_ascii_digit()));
    single_alpha || digits || fy || SOURCE_SUFFIX_TAGS.contains(&seg)
}

fn validate_source_id(value: &str) -> Result<()> {
    let lower_ok = (3..=48).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !value.starts_with('_')
        && !value.ends_with('_')
        && !value.contains("__");
    let exact_ok = SOURCE_EXACT_TOKENS.contains(&value);
    let hex_ok = SOURCE_HEX_PREFIXES.iter().any(|p| is_hex_opaque(value, p));
    let coded_ok = SOURCE_CODED_PREFIXES.iter().any(|prefix| {
        value.strip_prefix(prefix).is_some_and(|rest| {
            let count = rest.split('_').count();
            (1..=4).contains(&count) && rest.split('_').all(is_valid_source_suffix_seg)
        })
    });
    if !lower_ok
        || !(exact_ok || hex_ok || coded_ok)
        || has_digit_run_pii(value)
        || has_bsb_pattern(value)
    {
        return Err("invalid source_id format".into());
    }
    Ok(())
}

fn derive_source_fingerprint_digest(value: &str, field: &str) -> Result<String> {
    let ok = value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !ok || has_digit_run_pii(value) || has_bsb_pattern(value) {
        return Err(format!(
            "field '{field}' must be 64 lowercase hex characters without TFN/digit runs"
        ));
    }
    Ok(crate::sha256(
        format!("source-fingerprint:v1:{value}").as_bytes(),
    ))
}

fn parse_digit_identifier(raw: &str, expected_len: usize, field: &str) -> Result<String> {
    let bytes = raw.as_bytes();
    let mut prev_sep = true;
    for (idx, &b) in bytes.iter().enumerate() {
        if b.is_ascii_digit() {
            prev_sep = false;
        } else if matches!(b, b' ' | b'-') && !prev_sep && idx + 1 < bytes.len() {
            prev_sep = true;
        } else {
            return Err(format!(
                "field '{field}' must contain ASCII digits with optional single spaces or hyphens"
            ));
        }
    }
    let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    if digits.len() == 6 {
        return Err(format!(
            "field '{field}' has 6 digits (BSB-length rejected); expected {expected_len} digits"
        ));
    }
    if (8..=9).contains(&digits.len()) && expected_len != digits.len() {
        return Err(format!(
            "field '{field}' has TFN/account-number digit length rejected; expected {expected_len} digits"
        ));
    }
    if digits.len() != expected_len {
        return Err(format!(
            "field '{field}' must contain exactly {expected_len} ASCII digits"
        ));
    }
    Ok(digits)
}

fn parse_tax_config(raw: &Json, tracks_tax_config: bool) -> Result<TaxConfig> {
    let gst_basis = opt_str(raw, "gst_basis")?
        .as_deref()
        .map(GstBasis::parse)
        .transpose()?;
    let bas_frequency = opt_str(raw, "bas_frequency")?
        .as_deref()
        .map(BasFrequency::parse)
        .transpose()?;
    match (gst_basis, bas_frequency) {
        (None, _) if tracks_tax_config => {
            Err("entity missing required 'gst_basis' on tax-tracking source".into())
        }
        (None, Some(_)) => Err("field 'bas_frequency' requires an explicit 'gst_basis'".into()),
        (None, None) => Ok(TaxConfig::Unreported),
        (Some(basis), Some(frequency)) => Ok(TaxConfig::WithFrequency(basis, frequency)),
        (Some(GstBasis::NotRegistered), None) => Ok(TaxConfig::NotRegistered),
        (Some(GstBasis::Cash | GstBasis::Accrual), None) => Err(
            "GST-registered entity requires 'bas_frequency' ('monthly', 'quarterly', or 'annual')"
                .into(),
        ),
    }
}

fn identifier(raw: &Json, key: &str, len: usize, valid: fn(&str) -> bool) -> Result<Identifier> {
    let Some(value) = opt_str(raw, key)? else {
        return Ok(Identifier::Missing);
    };
    let digits = parse_digit_identifier(&value, len, key)?;
    Ok(if valid(&digits) {
        Identifier::Valid(digits)
    } else {
        Identifier::Invalid(digits)
    })
}

fn check_acn(entity_type: EntityType, abn: &Identifier, acn: &Identifier) -> Result<()> {
    let Some(digits) = acn.raw() else {
        return Ok(());
    };
    if entity_type != EntityType::PrivateCompany {
        return Err("only private_company entities may hold an ASIC ACN".into());
    }
    if !is_valid_tfn9(digits) {
        return Ok(());
    }
    if matches!(acn, Identifier::Invalid(_)) {
        return Err(
            "field 'acn' rejected: failed ASIC checksum and matched 9-digit TFN pattern".into(),
        );
    }
    if !matches!(abn, Identifier::Valid(value) if &value[2..] == digits) {
        return Err("field 'acn' rejected: matched 9-digit TFN pattern without corroborating matching company ABN".into());
    }
    Ok(())
}

fn parse_entity_record(raw: &Json, tracks_tax_config: bool) -> Result<EntityRecord> {
    check_allowed_keys(raw, ENTITY_KEYS, "entity record")?;
    let entity_id = req_str(raw, "entity_id")?;
    validate_coded_id(&entity_id, &["ent_"], "ENT", "entity_id")?;
    let entity_type = EntityType::parse(&req_str(raw, "entity_type")?)?;
    let abn = identifier(raw, "abn", 11, health_check::is_valid_abn)?;
    let acn = identifier(raw, "acn", 9, is_valid_acn)?;
    check_acn(entity_type, &abn, &acn)?;
    let group_id = opt_str(raw, "group_id")?;
    if let Some(gid) = &group_id {
        validate_coded_id(gid, &["grp_", "org_"], "GRP", "group_id")?;
    }
    Ok(EntityRecord {
        entity_id,
        entity_type,
        abn,
        acn,
        tax: parse_tax_config(raw, tracks_tax_config)?,
        group_id,
    })
}

fn parse_source(raw: &Json, src_idx: usize) -> Result<SourceRegister> {
    check_allowed_keys(raw, SOURCE_KEYS, "source register")?;
    let source_id = req_str(raw, "source_id")?;
    validate_source_id(&source_id)?;
    let source_kind = opt_str(raw, "source_kind")?
        .as_deref()
        .map(SourceKind::parse)
        .transpose()?;
    let source_fingerprint_digest = opt_str(raw, "source_fingerprint")?
        .as_deref()
        .map(|fp| derive_source_fingerprint_digest(fp, "source_fingerprint"))
        .transpose()?;
    let tracks_tax_config = opt_bool_default(raw, "tracks_tax_config", true)?;
    let arr = raw
        .get("entities")
        .and_then(Json::as_array)
        .ok_or("source register missing 'entities' array")?;
    let mut entities = Vec::with_capacity(arr.len());
    for (ent_idx, item) in arr.iter().enumerate() {
        let rec = parse_entity_record(item, tracks_tax_config)
            .map_err(|e| format!("source index {src_idx}, entity index {ent_idx}: {e}"))?;
        entities.push(rec);
    }
    Ok(SourceRegister {
        source_id,
        source_kind,
        source_fingerprint_digest,
        tracks_tax_config,
        entities,
    })
}

pub(super) fn parse_input(raw: &str) -> Result<(String, Vec<SourceRegister>)> {
    let doc = pyjson::loads(raw).map_err(|_| "invalid entity-register JSON".to_string())?;
    reject_pii_tree(&doc, None)?;
    check_allowed_keys(&doc, ROOT_KEYS, "entity-register input")?;
    if let Some(sv) = doc.get("schema_version")
        && sv.as_plain_int().and_then(ToPrimitive::to_i64) != Some(1)
    {
        return Err("schema_version must equal 1".into());
    }
    let as_of = req_str(&doc, "as_of")?;
    if as_of.len() != 10 || isodate::date_fromisoformat(&as_of).is_none() {
        return Err("invalid ISO date for as_of".into());
    }
    let arr = doc
        .get("sources")
        .and_then(Json::as_array)
        .ok_or("entity-register input missing 'sources' array")?;
    if arr.len() < 2 {
        return Err("entity-register input requires at least 2 source registers".into());
    }
    let mut seen_sources = BTreeSet::new();
    let mut sources = Vec::with_capacity(arr.len());
    for (src_idx, item) in arr.iter().enumerate() {
        let src =
            parse_source(item, src_idx).map_err(|e| format!("source index {src_idx}: {e}"))?;
        if !seen_sources.insert(src.source_id.clone()) {
            return Err(format!("duplicate source_id at source index {src_idx}"));
        }
        sources.push(src);
    }
    sources.sort_by(|a, b| a.source_id.cmp(&b.source_id));
    if sources.iter().all(|s| s.entities.is_empty()) {
        return Err("entity-register input contains zero entity records across all sources".into());
    }
    Ok((as_of, sources))
}
