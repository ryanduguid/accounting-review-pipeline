// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Deterministic, TFN-free client-group entity-register reconciliation across
//! two or more source exports (practice management, ledger and corporate
//! registers). Validates ATO modulus-89 ABN and ASIC modulus-10 ACN check
//! digits and fails closed on any TFN, BSB, bank-account or personal PII input.

use crate::{
    Result, audit_log,
    clearing_tieout::{
        has_digit_run_pii, read_input_no_follow, resolve_output_paths, write_atomic,
    },
    health_check, isodate,
    pyjson::{self, Json},
};
use num_traits::ToPrimitive;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::Path,
};

pub const POLICY_VERSION: &str = "entity-register-v1";
pub const DIGEST_SCOPE_NOTICE: &str = "evidence_sha256 proves content integrity of evidence_payload only; it does not prove authorship, authorisation, ABR/ASIC registration accuracy or practitioner sign-off.";
const REVIEW_NOTICE: &str = "This workpaper is a review aid only. It does not approve a close, update ASIC, ATO or Xero records, or confirm legal entity status.";

const SCOPE_LIMITATIONS: &[&str] = &[
    "Offline register reconciliation only: validates ABN (ATO modulus-89) and ACN (ASIC modulus-10) check digits without querying ABR ABN Lookup, ASIC, ATO or Xero.",
    "Read-only review aid: never updates ASIC, ATO, Xero or practice-management records.",
    "Caller-supplied coded identifiers undergo format and heuristic TFN/PII screening only; callers must sanitise source exports upstream.",
];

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

const DISALLOWED_PII_FIELDS: &[&str] = &[
    "tfn",
    "tax_file_number",
    "taxfilenumber",
    "date_of_birth",
    "dateofbirth",
    "dob",
    "birth_date",
    "birthdate",
    "bank_account",
    "bankaccount",
    "account_number",
    "accountnumber",
    "bsb",
    "bsb_number",
    "medicare",
    "medicare_number",
    "passport",
    "driver_licence",
    "drivers_licence",
    "drivers_license",
    "email",
    "phone",
    "mobile",
    "address",
    "street_address",
    "residential_address",
    "name",
    "full_name",
    "first_name",
    "last_name",
    "given_name",
    "family_name",
    "surname",
    "client_name",
    "entity_name",
    "legal_name",
    "trading_name",
    "person_name",
    "director_name",
    "trustee_name",
];

const SOURCE_PII_WORDS: &[&str] = &[
    "tfn", "dob", "bsb", "phone", "mobile", "bank", "acct", "email", "alice", "bob", "john",
    "jane", "smith", "doe", "jones", "emily", "brown",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntityType {
    PrivateCompany,
    Trust,
    IndividualAssociate,
    Partnership,
    Smsf,
}

impl EntityType {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "private_company" => Ok(Self::PrivateCompany),
            "trust" => Ok(Self::Trust),
            "individual_associate" => Ok(Self::IndividualAssociate),
            "partnership" => Ok(Self::Partnership),
            "smsf" => Ok(Self::Smsf),
            _ => Err(format!("unsupported entity_type '{s}'")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PrivateCompany => "private_company",
            Self::Trust => "trust",
            Self::IndividualAssociate => "individual_associate",
            Self::Partnership => "partnership",
            Self::Smsf => "smsf",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GstBasis {
    Cash,
    Accrual,
    NotRegistered,
}

impl GstBasis {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "cash" => Ok(Self::Cash),
            "accrual" => Ok(Self::Accrual),
            "not_registered" => Ok(Self::NotRegistered),
            _ => Err(format!("unsupported gst_basis '{s}'")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cash => "cash",
            Self::Accrual => "accrual",
            Self::NotRegistered => "not_registered",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BasFrequency {
    Monthly,
    Quarterly,
    Annual,
}

impl BasFrequency {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "monthly" => Ok(Self::Monthly),
            "quarterly" => Ok(Self::Quarterly),
            "annual" => Ok(Self::Annual),
            _ => Err(format!("unsupported bas_frequency '{s}'")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Monthly => "monthly",
            Self::Quarterly => "quarterly",
            Self::Annual => "annual",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceKind {
    PracticeManagement,
    Ledger,
    CorporateRegister,
    TaxRegister,
    Other,
}

impl SourceKind {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "practice_management" => Ok(Self::PracticeManagement),
            "ledger" => Ok(Self::Ledger),
            "corporate_register" => Ok(Self::CorporateRegister),
            "tax_register" => Ok(Self::TaxRegister),
            "other" => Ok(Self::Other),
            _ => Err(format!("unsupported source_kind '{s}'")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PracticeManagement => "practice_management",
            Self::Ledger => "ledger",
            Self::CorporateRegister => "corporate_register",
            Self::TaxRegister => "tax_register",
            Self::Other => "other",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Classification {
    DuplicateEntityKey,
    InvalidAbnAcnChecksum,
    AbnAcnMismatch,
    MissingInSource,
    EntityTypeOrGroupDrift,
    GstBasConfigDrift,
    Matched,
}

impl Classification {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DuplicateEntityKey => "duplicate_entity_key",
            Self::InvalidAbnAcnChecksum => "invalid_abn_acn_checksum",
            Self::AbnAcnMismatch => "abn_acn_mismatch",
            Self::MissingInSource => "missing_in_source",
            Self::EntityTypeOrGroupDrift => "entity_type_or_group_drift",
            Self::GstBasConfigDrift => "gst_bas_config_drift",
            Self::Matched => "matched",
        }
    }
}

#[derive(Clone, Debug)]
struct EntityRecord {
    entity_id: String,
    entity_type: EntityType,
    abn: Option<String>,
    acn: Option<String>,
    gst_basis: Option<GstBasis>,
    bas_frequency: Option<BasFrequency>,
    group_id: Option<String>,
}

#[derive(Clone, Debug)]
struct SourceRegister {
    source_id: String,
    source_kind: Option<SourceKind>,
    source_fingerprint: Option<String>,
    tracks_tax_config: bool,
    entities: Vec<EntityRecord>,
}

#[derive(Clone, Debug)]
struct SourceRecordRef<'a> {
    source_id: &'a str,
    record: &'a EntityRecord,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ExceptionItem {
    classification: Classification,
    entity_id: String,
    source_ids: Vec<String>,
    detail: String,
}

struct EntityResult {
    entity_id: String,
    classifications: Vec<Classification>,
    present_in_sources: Vec<String>,
    missing_from_sources: Vec<String>,
    records: Vec<(String, EntityRecord)>,
}

pub struct EntityRegisterOutput {
    pub json: Json,
    pub markdown: String,
}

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

fn reject_pii_tree(value: &Json) -> Result<()> {
    match value {
        Json::Str(s) => {
            s.to_utf8()
                .ok_or("entity-register input contains invalid UTF-8 surrogate")?;
        }
        Json::Array(items) => {
            for item in items {
                reject_pii_tree(item)?;
            }
        }
        Json::Object(pairs) => {
            for (k, v) in pairs {
                let key = k
                    .to_utf8()
                    .ok_or("entity-register input key contains invalid UTF-8 surrogate")?;
                let norm = key.to_ascii_lowercase().replace(['-', ' '], "_");
                if DISALLOWED_PII_FIELDS.contains(&norm.as_str()) {
                    return Err(format!("disallowed PII field '{key}' rejected"));
                }
                reject_pii_tree(v)?;
            }
        }
        Json::Null | Json::Bool(_) | Json::Int(_) | Json::Float(_) => {}
    }
    Ok(())
}

fn check_allowed_keys(obj: &Json, allowed: &[&str], context: &str) -> Result<()> {
    let pairs = obj
        .as_object()
        .ok_or_else(|| format!("{context} must be a JSON object"))?;
    for (k, _) in pairs {
        if !allowed.iter().any(|name| k.is(name)) {
            let key = k.os_text();
            return Err(format!("unexpected field '{key}' in {context}"));
        }
    }
    Ok(())
}

fn has_bsb_pattern(value: &str) -> bool {
    let b = value.as_bytes();
    (0..b.len()).any(|i| {
        i + 7 <= b.len()
            && b[i..i + 3].iter().all(u8::is_ascii_digit)
            && matches!(b[i + 3], b'-' | b'_' | b' ')
            && b[i + 4..i + 7].iter().all(u8::is_ascii_digit)
            && (i == 0 || !b[i - 1].is_ascii_digit())
            && (i + 7 == b.len() || !b[i + 7].is_ascii_digit())
    })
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

fn validate_coded_id(value: &str, code_prefix: &str, field: &str) -> Result<()> {
    if field == "entity_id" && value.starts_with("ent_") {
        return audit_log::validate_prefixed_opaque(value, "ent_", field);
    }
    if field == "group_id" && value.starts_with("org_") {
        return audit_log::validate_prefixed_opaque(value, "org_", field);
    }
    if field == "group_id" && is_hex_opaque(value, "grp_") {
        return Ok(());
    }
    let ok = value.len() <= 48
        && value.split_once('-').is_some_and(|(prefix, rest)| {
            prefix == code_prefix
                && !rest.is_empty()
                && rest.split('-').all(is_coded_segment)
                && rest.bytes().any(|b| b.is_ascii_digit())
        })
        && !has_digit_run_pii(value)
        && !has_bsb_pattern(value);
    if !ok {
        return Err(format!(
            "field '{field}' must be a coded '{code_prefix}-...' or opaque identifier without TFN/BSB/PII"
        ));
    }
    Ok(())
}

fn max_digit_run(value: &str) -> usize {
    let (mut best, mut cur) = (0usize, 0usize);
    for b in value.bytes() {
        if b.is_ascii_digit() {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

fn validate_source_id(value: &str) -> Result<()> {
    if is_hex_opaque(value, "src_") {
        return Ok(());
    }
    audit_log::reject_text_pii(value, "source_id")?;
    let words_ok = value
        .split(|c: char| !c.is_ascii_alphanumeric())
        .all(|w| !SOURCE_PII_WORDS.contains(&w.to_ascii_lowercase().as_str()));
    let chars_ok = (2..=32).contains(&value.len())
        && value
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && value
            .bytes()
            .last()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && !value.contains("--")
        && !value.contains("__")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    if !chars_ok
        || !words_ok
        || has_digit_run_pii(value)
        || has_bsb_pattern(value)
        || max_digit_run(value) >= 6
    {
        return Err(
            "field 'source_id' must be a coded 2..=32 character register ID without PII, BSB or TFN patterns"
                .into(),
        );
    }
    Ok(())
}

fn validate_sha256_hex(value: &str, field: &str) -> Result<()> {
    let ok = value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !ok {
        return Err(format!(
            "field '{field}' must be 64 lowercase hex characters"
        ));
    }
    Ok(())
}

fn parse_digit_identifier(raw: &str, expected_len: usize, field: &str) -> Result<String> {
    if raw.is_empty() {
        return Err(format!(
            "field '{field}' must not be empty; use null when absent"
        ));
    }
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
            "field '{field}' has {}-digit TFN/account-number length rejected; expected {expected_len} digits",
            digits.len()
        ));
    }
    if digits.len() != expected_len {
        return Err(format!(
            "field '{field}' must contain exactly {expected_len} ASCII digits"
        ));
    }
    Ok(digits)
}

/// Validates an Australian Company Number (ACN) using ASIC's 9-digit modulus-10 check digit.
pub fn is_valid_acn(raw: &str) -> bool {
    const WEIGHTS: [u32; 8] = [8, 7, 6, 5, 4, 3, 2, 1];
    let digits: Vec<u32> = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_digit(10))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    if digits.len() != 9 || digits.iter().all(|&d| d == 0) {
        return false;
    }
    let sum: u32 = digits[..8].iter().zip(WEIGHTS).map(|(d, w)| d * w).sum();
    (10 - (sum % 10)) % 10 == digits[8]
}

fn parse_tax_config(
    raw: &Json,
    tracks_tax_config: bool,
) -> Result<(Option<GstBasis>, Option<BasFrequency>)> {
    let gst_basis = opt_str(raw, "gst_basis")?
        .as_deref()
        .map(GstBasis::parse)
        .transpose()?;
    let bas_frequency = opt_str(raw, "bas_frequency")?
        .as_deref()
        .map(BasFrequency::parse)
        .transpose()?;
    if tracks_tax_config && gst_basis.is_none() {
        return Err("entity missing required 'gst_basis' on tax-tracking source".into());
    }
    if matches!(gst_basis, Some(GstBasis::Cash | GstBasis::Accrual)) && bas_frequency.is_none() {
        return Err(
            "GST-registered entity requires 'bas_frequency' ('monthly', 'quarterly', or 'annual')"
                .into(),
        );
    }
    if gst_basis.is_none() && bas_frequency.is_some() {
        return Err("field 'bas_frequency' requires an explicit 'gst_basis'".into());
    }
    Ok((gst_basis, bas_frequency))
}

fn parse_entity_record(raw: &Json, tracks_tax_config: bool) -> Result<EntityRecord> {
    check_allowed_keys(raw, ENTITY_KEYS, "entity record")?;
    let entity_id = req_str(raw, "entity_id")?;
    validate_coded_id(&entity_id, "ENT", "entity_id")?;
    let entity_type = EntityType::parse(&req_str(raw, "entity_type")?)?;
    let abn = opt_str(raw, "abn")?
        .map(|s| parse_digit_identifier(&s, 11, "abn"))
        .transpose()?;
    let acn = opt_str(raw, "acn")?
        .map(|s| parse_digit_identifier(&s, 9, "acn"))
        .transpose()?;
    if entity_type == EntityType::IndividualAssociate && acn.is_some() {
        return Err(
            "individual_associate cannot hold an ACN (rejecting potential TFN or personal identifier)"
                .into(),
        );
    }
    let group_id = opt_str(raw, "group_id")?;
    if let Some(gid) = &group_id {
        validate_coded_id(gid, "GRP", "group_id")?;
    }
    let (gst_basis, bas_frequency) = parse_tax_config(raw, tracks_tax_config)?;
    Ok(EntityRecord {
        entity_id,
        entity_type,
        abn,
        acn,
        gst_basis,
        bas_frequency,
        group_id,
    })
}

fn parse_source(raw: &Json) -> Result<SourceRegister> {
    check_allowed_keys(raw, SOURCE_KEYS, "source register")?;
    let source_id = req_str(raw, "source_id")?;
    validate_source_id(&source_id)?;
    let source_kind = opt_str(raw, "source_kind")?
        .as_deref()
        .map(SourceKind::parse)
        .transpose()?;
    let source_fingerprint = opt_str(raw, "source_fingerprint")?;
    if let Some(fp) = &source_fingerprint {
        validate_sha256_hex(fp, "source_fingerprint")?;
    }
    let tracks_tax_config = opt_bool_default(raw, "tracks_tax_config", true)?;
    let arr = raw
        .get("entities")
        .and_then(Json::as_array)
        .ok_or("source register missing 'entities' array")?;
    let mut entities = Vec::with_capacity(arr.len());
    for item in arr {
        entities.push(parse_entity_record(item, tracks_tax_config)?);
    }
    Ok(SourceRegister {
        source_id,
        source_kind,
        source_fingerprint,
        tracks_tax_config,
        entities,
    })
}

fn parse_input(raw: &str) -> Result<(String, Vec<SourceRegister>)> {
    let doc = pyjson::loads(raw).map_err(|e| format!("invalid entity-register JSON: {e:?}"))?;
    reject_pii_tree(&doc)?;
    check_allowed_keys(&doc, ROOT_KEYS, "entity-register input")?;
    if let Some(sv) = doc.get("schema_version")
        && sv.as_plain_int().and_then(ToPrimitive::to_i64) != Some(1)
    {
        return Err("schema_version must equal 1".into());
    }
    let as_of = req_str(&doc, "as_of")?;
    isodate::date_fromisoformat(&as_of)
        .ok_or_else(|| format!("invalid ISO date '{as_of}' for as_of"))?;
    let arr = doc
        .get("sources")
        .and_then(Json::as_array)
        .ok_or("entity-register input missing 'sources' array")?;
    if arr.len() < 2 {
        return Err("entity-register input requires at least 2 source registers".into());
    }
    let mut seen_sources = BTreeSet::new();
    let mut sources = Vec::with_capacity(arr.len());
    for item in arr {
        let src = parse_source(item)?;
        if !seen_sources.insert(src.source_id.clone()) {
            return Err(format!("duplicate source_id '{}'", src.source_id));
        }
        sources.push(src);
    }
    sources.sort_by(|a, b| a.source_id.cmp(&b.source_id));
    if sources.iter().all(|s| s.entities.is_empty()) {
        return Err("entity-register input contains zero entity records across all sources".into());
    }
    Ok((as_of, sources))
}

struct DuplicateIndex {
    affected_entities: BTreeSet<String>,
    exceptions: Vec<ExceptionItem>,
}

fn push_within_source_dups(
    source_id: &str,
    key_kind: &str,
    buckets: BTreeMap<String, Vec<String>>,
    index: &mut DuplicateIndex,
) {
    for (key_val, mut entity_ids) in buckets {
        if entity_ids.len() < 2 {
            continue;
        }
        entity_ids.sort();
        entity_ids.dedup();
        for eid in &entity_ids {
            index.affected_entities.insert(eid.clone());
        }
        let primary = entity_ids[0].clone();
        let detail = if entity_ids.len() == 1 {
            format!(
                "Duplicate {key_kind} '{key_val}' within source '{source_id}' for entity '{}'.",
                primary
            )
        } else {
            format!(
                "Duplicate {key_kind} '{key_val}' within source '{source_id}' shared by entities: {}.",
                entity_ids.join(", ")
            )
        };
        index.exceptions.push(ExceptionItem {
            classification: Classification::DuplicateEntityKey,
            entity_id: primary,
            source_ids: vec![source_id.to_string()],
            detail,
        });
    }
}

fn push_cross_source_dups(
    key_kind: &str,
    buckets: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
    index: &mut DuplicateIndex,
) {
    for (key_val, ent_map) in buckets {
        if ent_map.len() < 2 {
            continue;
        }
        let mut all_sources = BTreeSet::new();
        let mut entity_ids = Vec::with_capacity(ent_map.len());
        for (eid, srcs) in &ent_map {
            entity_ids.push(eid.clone());
            all_sources.extend(srcs.iter().cloned());
        }
        if all_sources.len() < 2 {
            continue;
        }
        for eid in &entity_ids {
            index.affected_entities.insert(eid.clone());
        }
        index.exceptions.push(ExceptionItem {
            classification: Classification::DuplicateEntityKey,
            entity_id: entity_ids[0].clone(),
            source_ids: all_sources.into_iter().collect(),
            detail: format!(
                "Ambiguous {key_kind} '{key_val}' mapped to multiple entity_id values across sources: {}.",
                entity_ids.join(", ")
            ),
        });
    }
}

type CrossKeyMap = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

fn record_key_occ(
    key_val: Option<&str>,
    entity_id: &str,
    source_id: &str,
    local: &mut BTreeMap<String, Vec<String>>,
    cross: &mut CrossKeyMap,
) {
    let Some(val) = key_val else {
        return;
    };
    local
        .entry(val.to_string())
        .or_default()
        .push(entity_id.to_string());
    cross
        .entry(val.to_string())
        .or_default()
        .entry(entity_id.to_string())
        .or_default()
        .insert(source_id.to_string());
}

fn collect_duplicates(sources: &[SourceRegister]) -> DuplicateIndex {
    let mut index = DuplicateIndex {
        affected_entities: BTreeSet::new(),
        exceptions: Vec::new(),
    };
    let mut cross_abn: CrossKeyMap = BTreeMap::new();
    let mut cross_acn: CrossKeyMap = BTreeMap::new();
    for src in sources {
        let mut by_id: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut by_abn: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut by_acn: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for rec in &src.entities {
            by_id
                .entry(rec.entity_id.clone())
                .or_default()
                .push(rec.entity_id.clone());
            record_key_occ(
                rec.abn.as_deref(),
                &rec.entity_id,
                &src.source_id,
                &mut by_abn,
                &mut cross_abn,
            );
            record_key_occ(
                rec.acn.as_deref(),
                &rec.entity_id,
                &src.source_id,
                &mut by_acn,
                &mut cross_acn,
            );
        }
        push_within_source_dups(&src.source_id, "entity_id", by_id, &mut index);
        push_within_source_dups(&src.source_id, "abn", by_abn, &mut index);
        push_within_source_dups(&src.source_id, "acn", by_acn, &mut index);
    }
    push_cross_source_dups("abn", cross_abn, &mut index);
    push_cross_source_dups("acn", cross_acn, &mut index);
    index
}

fn check_checksums(
    entity_id: &str,
    records: &[SourceRecordRef<'_>],
    classes: &mut BTreeSet<Classification>,
    exceptions: &mut Vec<ExceptionItem>,
) {
    for r in records {
        if let Some(abn) = &r.record.abn
            && !health_check::is_valid_abn(abn)
        {
            classes.insert(Classification::InvalidAbnAcnChecksum);
            exceptions.push(ExceptionItem {
                classification: Classification::InvalidAbnAcnChecksum,
                entity_id: entity_id.to_string(),
                source_ids: vec![r.source_id.to_string()],
                detail: format!(
                    "ABN '{abn}' in source '{}' fails ATO 11-digit modulus-89 check digits.",
                    r.source_id
                ),
            });
        }
        if let Some(acn) = &r.record.acn
            && !is_valid_acn(acn)
        {
            classes.insert(Classification::InvalidAbnAcnChecksum);
            exceptions.push(ExceptionItem {
                classification: Classification::InvalidAbnAcnChecksum,
                entity_id: entity_id.to_string(),
                source_ids: vec![r.source_id.to_string()],
                detail: format!(
                    "ACN '{acn}' in source '{}' fails ASIC 9-digit modulus-10 check digit.",
                    r.source_id
                ),
            });
        }
    }
}

fn check_field_drift<'a>(
    entity_id: &str,
    records: &[SourceRecordRef<'a>],
    class: Classification,
    label: &str,
    pick: impl Fn(&'a EntityRecord) -> &'a str,
    classes: &mut BTreeSet<Classification>,
    exceptions: &mut Vec<ExceptionItem>,
) {
    let distinct: BTreeSet<&str> = records.iter().map(|r| pick(r.record)).collect();
    if distinct.len() <= 1 {
        return;
    }
    classes.insert(class);
    let pairs = records
        .iter()
        .map(|r| format!("{}={}", r.source_id, pick(r.record)))
        .collect::<Vec<_>>()
        .join(", ");
    exceptions.push(ExceptionItem {
        classification: class,
        entity_id: entity_id.to_string(),
        source_ids: records.iter().map(|r| r.source_id.to_string()).collect(),
        detail: format!("{label} disagrees across registers: {pairs}."),
    });
}

fn check_abn_acn_and_type_drift(
    entity_id: &str,
    records: &[SourceRecordRef<'_>],
    classes: &mut BTreeSet<Classification>,
    exceptions: &mut Vec<ExceptionItem>,
) {
    check_field_drift(
        entity_id,
        records,
        Classification::AbnAcnMismatch,
        "ABN",
        |rec| rec.abn.as_deref().unwrap_or("none"),
        classes,
        exceptions,
    );
    check_field_drift(
        entity_id,
        records,
        Classification::AbnAcnMismatch,
        "ACN",
        |rec| rec.acn.as_deref().unwrap_or("none"),
        classes,
        exceptions,
    );
    check_field_drift(
        entity_id,
        records,
        Classification::EntityTypeOrGroupDrift,
        "Entity type",
        |rec| rec.entity_type.as_str(),
        classes,
        exceptions,
    );
    check_field_drift(
        entity_id,
        records,
        Classification::EntityTypeOrGroupDrift,
        "Group membership",
        |rec| rec.group_id.as_deref().unwrap_or("none"),
        classes,
        exceptions,
    );
}

fn check_gst_bas_drift(
    entity_id: &str,
    records: &[SourceRecordRef<'_>],
    classes: &mut BTreeSet<Classification>,
    exceptions: &mut Vec<ExceptionItem>,
) {
    let tax_recs: Vec<&SourceRecordRef<'_>> = records
        .iter()
        .filter(|r| r.record.gst_basis.is_some())
        .collect();
    if tax_recs.len() < 2 {
        return;
    }
    let bases: BTreeSet<Option<GstBasis>> = tax_recs.iter().map(|r| r.record.gst_basis).collect();
    let freqs: BTreeSet<Option<BasFrequency>> =
        tax_recs.iter().map(|r| r.record.bas_frequency).collect();
    if bases.len() > 1 || freqs.len() > 1 {
        classes.insert(Classification::GstBasConfigDrift);
        let desc = tax_recs
            .iter()
            .map(|r| {
                let b = r.record.gst_basis.map_or("none", GstBasis::as_str);
                let f = r.record.bas_frequency.map_or("none", BasFrequency::as_str);
                format!("{}=({b}, {f})", r.source_id)
            })
            .collect::<Vec<_>>()
            .join(", ");
        exceptions.push(ExceptionItem {
            classification: Classification::GstBasConfigDrift,
            entity_id: entity_id.to_string(),
            source_ids: tax_recs.iter().map(|r| r.source_id.to_string()).collect(),
            detail: format!("GST/BAS configuration disagrees across registers: {desc}."),
        });
    }
}

fn reconcile_entity(
    entity_id: &str,
    all_source_ids: &[String],
    records: &[SourceRecordRef<'_>],
    dups: &DuplicateIndex,
) -> (EntityResult, Vec<ExceptionItem>) {
    let mut classes = BTreeSet::new();
    let mut exceptions = Vec::new();
    if dups.affected_entities.contains(entity_id) {
        classes.insert(Classification::DuplicateEntityKey);
    }
    check_checksums(entity_id, records, &mut classes, &mut exceptions);
    check_abn_acn_and_type_drift(entity_id, records, &mut classes, &mut exceptions);
    let present: BTreeSet<&str> = records.iter().map(|r| r.source_id).collect();
    let present_in_sources: Vec<String> = present.iter().map(|s| (*s).to_string()).collect();
    let missing_from_sources: Vec<String> = all_source_ids
        .iter()
        .filter(|id| !present.contains(id.as_str()))
        .cloned()
        .collect();
    if !missing_from_sources.is_empty() {
        classes.insert(Classification::MissingInSource);
        exceptions.push(ExceptionItem {
            classification: Classification::MissingInSource,
            entity_id: entity_id.to_string(),
            source_ids: missing_from_sources.clone(),
            detail: format!(
                "Entity '{entity_id}' present in [{}] is missing from [{}].",
                present_in_sources.join(", "),
                missing_from_sources.join(", ")
            ),
        });
    }
    check_gst_bas_drift(entity_id, records, &mut classes, &mut exceptions);
    if classes.is_empty() {
        classes.insert(Classification::Matched);
    }
    let result = EntityResult {
        entity_id: entity_id.to_string(),
        classifications: classes.into_iter().collect(),
        present_in_sources,
        missing_from_sources,
        records: records
            .iter()
            .map(|r| (r.source_id.to_string(), r.record.clone()))
            .collect(),
    };
    (result, exceptions)
}

fn record_to_json(source_id: &str, rec: &EntityRecord) -> Json {
    Json::object([
        ("source_id", Json::str(source_id)),
        ("entity_type", Json::str(rec.entity_type.as_str())),
        ("abn", rec.abn.as_deref().map_or(Json::Null, Json::str)),
        ("acn", rec.acn.as_deref().map_or(Json::Null, Json::str)),
        (
            "gst_basis",
            rec.gst_basis.map_or(Json::Null, |b| Json::str(b.as_str())),
        ),
        (
            "bas_frequency",
            rec.bas_frequency
                .map_or(Json::Null, |f| Json::str(f.as_str())),
        ),
        (
            "group_id",
            rec.group_id.as_deref().map_or(Json::Null, Json::str),
        ),
    ])
}

fn entity_to_json(e: &EntityResult) -> Json {
    let classes: Vec<Json> = e
        .classifications
        .iter()
        .map(|c| Json::str(c.as_str()))
        .collect();
    let recs: Vec<Json> = e
        .records
        .iter()
        .map(|(src, rec)| record_to_json(src, rec))
        .collect();
    Json::object([
        ("entity_id", Json::str(&e.entity_id)),
        ("classification", Json::str(e.classifications[0].as_str())),
        ("classifications", Json::Array(classes)),
        (
            "present_in_sources",
            Json::Array(e.present_in_sources.iter().map(|s| Json::str(s)).collect()),
        ),
        (
            "missing_from_sources",
            Json::Array(
                e.missing_from_sources
                    .iter()
                    .map(|s| Json::str(s))
                    .collect(),
            ),
        ),
        ("records", Json::Array(recs)),
    ])
}

fn exception_to_json(ex: &ExceptionItem) -> Json {
    Json::object([
        ("classification", Json::str(ex.classification.as_str())),
        ("entity_id", Json::str(&ex.entity_id)),
        (
            "source_ids",
            Json::Array(ex.source_ids.iter().map(|s| Json::str(s)).collect()),
        ),
        ("detail", Json::str(&ex.detail)),
    ])
}

fn source_to_json(s: &SourceRegister) -> Json {
    Json::object([
        ("source_id", Json::str(&s.source_id)),
        (
            "source_kind",
            s.source_kind.map_or(Json::Null, |k| Json::str(k.as_str())),
        ),
        (
            "source_fingerprint",
            s.source_fingerprint
                .as_deref()
                .map_or(Json::Null, Json::str),
        ),
        ("tracks_tax_config", Json::Bool(s.tracks_tax_config)),
        ("entity_count", Json::int(s.entities.len() as i64)),
    ])
}

fn count_class(entities: &[EntityResult], target: Classification) -> i64 {
    entities
        .iter()
        .filter(|e| e.classifications.contains(&target))
        .count() as i64
}

fn build_summary(
    sources: &[SourceRegister],
    entities: &[EntityResult],
    exceptions: &[ExceptionItem],
) -> Json {
    let matched = count_class(entities, Classification::Matched);
    Json::object([
        ("source_count", Json::int(sources.len() as i64)),
        ("entity_count", Json::int(entities.len() as i64)),
        ("matched_count", Json::int(matched)),
        (
            "exception_entity_count",
            Json::int(entities.len() as i64 - matched),
        ),
        ("exception_count", Json::int(exceptions.len() as i64)),
        (
            "missing_in_source_count",
            Json::int(count_class(entities, Classification::MissingInSource)),
        ),
        (
            "abn_acn_mismatch_count",
            Json::int(count_class(entities, Classification::AbnAcnMismatch)),
        ),
        (
            "invalid_abn_acn_checksum_count",
            Json::int(count_class(entities, Classification::InvalidAbnAcnChecksum)),
        ),
        (
            "gst_bas_config_drift_count",
            Json::int(count_class(entities, Classification::GstBasConfigDrift)),
        ),
        (
            "entity_type_or_group_drift_count",
            Json::int(count_class(
                entities,
                Classification::EntityTypeOrGroupDrift,
            )),
        ),
        (
            "duplicate_entity_key_count",
            Json::int(count_class(entities, Classification::DuplicateEntityKey)),
        ),
    ])
}

fn build_evidence_payload(
    as_of: &str,
    input_sha256: &str,
    sources: &[SourceRegister],
    summary: Json,
    entities: &[EntityResult],
    exceptions: &[ExceptionItem],
) -> Json {
    Json::object([
        ("schema_version", Json::int(1)),
        ("engine_version", Json::str(env!("CARGO_PKG_VERSION"))),
        ("policy_version", Json::str(POLICY_VERSION)),
        ("as_of", Json::str(as_of)),
        ("input_sha256", Json::str(input_sha256)),
        (
            "sources",
            Json::Array(sources.iter().map(source_to_json).collect()),
        ),
        ("summary", summary),
        (
            "entities",
            Json::Array(entities.iter().map(entity_to_json).collect()),
        ),
        (
            "exceptions",
            Json::Array(exceptions.iter().map(exception_to_json).collect()),
        ),
        (
            "scope_limitations",
            Json::Array(SCOPE_LIMITATIONS.iter().map(|s| Json::str(s)).collect()),
        ),
    ])
}

fn render_sources_and_matrix(
    md: &mut String,
    sources: &[SourceRegister],
    entities: &[EntityResult],
) {
    let _ = writeln!(md, "## Source Registers\n");
    let _ = writeln!(
        md,
        "| Source ID | Kind | Tracks Tax Config | Entities | Fingerprint |"
    );
    let _ = writeln!(md, "| --- | --- | --- | ---: | --- |");
    for s in sources {
        let kind = s.source_kind.map_or("unspecified", SourceKind::as_str);
        let fp = s.source_fingerprint.as_deref().unwrap_or("none");
        let _ = writeln!(
            md,
            "| `{}` | `{kind}` | `{}` | {} | `{fp}` |",
            s.source_id,
            s.tracks_tax_config,
            s.entities.len()
        );
    }
    let _ = writeln!(md, "\n## Entity Comparison Matrix\n");
    let _ = writeln!(
        md,
        "| Entity ID | Classification | All Findings | Sources Present | Sources Missing |"
    );
    let _ = writeln!(md, "| --- | --- | --- | --- | --- |");
    for e in entities {
        let all: Vec<&str> = e.classifications.iter().map(|c| c.as_str()).collect();
        let missing = if e.missing_from_sources.is_empty() {
            "none".to_string()
        } else {
            e.missing_from_sources.join(", ")
        };
        let _ = writeln!(
            md,
            "| `{}` | `{}` | `{}` | `{}` | `{missing}` |",
            e.entity_id,
            e.classifications[0].as_str(),
            all.join(", "),
            e.present_in_sources.join(", "),
        );
    }
}

struct WorkpaperMeta<'a> {
    as_of: &'a str,
    status: &'a str,
    signoff: bool,
    input_sha256: &'a str,
    evidence_sha256: &'a str,
}

fn render_markdown(
    meta: &WorkpaperMeta<'_>,
    sources: &[SourceRegister],
    entities: &[EntityResult],
    exceptions: &[ExceptionItem],
) -> String {
    let mut md = String::new();
    let _ = writeln!(md, "# Entity Register Reconciliation Workpaper\n");
    let _ = writeln!(
        md,
        "**Overall status: {} | Manager sign-off required: {}**\n",
        meta.status, meta.signoff
    );
    let _ = writeln!(md, "{REVIEW_NOTICE}\n");
    let _ = writeln!(md, "## Scope and Evidence Digests\n");
    let _ = writeln!(
        md,
        "- As-of date: `{}` | Policy: `{POLICY_VERSION}`",
        meta.as_of
    );
    let _ = writeln!(md, "- Input SHA-256: `{}`", meta.input_sha256);
    let _ = writeln!(md, "- Evidence SHA-256: `{}`", meta.evidence_sha256);
    let _ = writeln!(md, "- Digest scope: {DIGEST_SCOPE_NOTICE}\n");
    render_sources_and_matrix(&mut md, sources, entities);
    let _ = writeln!(md, "\n## Exceptions Requiring Review\n");
    if exceptions.is_empty() {
        let _ = writeln!(
            md,
            "None. All entities reconciled across all supplied registers with valid ABN/ACN check digits and consistent GST/BAS, entity type and group attributes."
        );
    } else {
        for ex in exceptions {
            let _ = writeln!(
                md,
                "- `{}` (`{}`): {}",
                ex.classification.as_str(),
                ex.entity_id,
                ex.detail
            );
        }
    }
    let _ = writeln!(md, "\n## Scope Limitations\n");
    for lim in SCOPE_LIMITATIONS {
        let _ = writeln!(md, "- {lim}");
    }
    md
}

fn group_by_entity(sources: &[SourceRegister]) -> BTreeMap<String, Vec<SourceRecordRef<'_>>> {
    let mut by_entity: BTreeMap<String, Vec<SourceRecordRef<'_>>> = BTreeMap::new();
    for src in sources {
        for rec in &src.entities {
            by_entity
                .entry(rec.entity_id.clone())
                .or_default()
                .push(SourceRecordRef {
                    source_id: &src.source_id,
                    record: rec,
                });
        }
    }
    by_entity
}

pub fn run_from_str(raw: &str) -> Result<EntityRegisterOutput> {
    let (as_of, sources) = parse_input(raw)?;
    let input_sha256 = crate::sha256(raw.as_bytes());
    let mut dups = collect_duplicates(&sources);
    let source_ids: Vec<String> = sources.iter().map(|s| s.source_id.clone()).collect();
    let by_entity = group_by_entity(&sources);
    let mut entities = Vec::with_capacity(by_entity.len());
    let mut exceptions = std::mem::take(&mut dups.exceptions);
    for (entity_id, recs) in &by_entity {
        let (res, excs) = reconcile_entity(entity_id, &source_ids, recs, &dups);
        entities.push(res);
        exceptions.extend(excs);
    }
    exceptions.sort();
    let signoff = !exceptions.is_empty();
    let status = if signoff { "REVIEW" } else { "PASS" };
    let summary = build_summary(&sources, &entities, &exceptions);
    let payload = build_evidence_payload(
        &as_of,
        &input_sha256,
        &sources,
        summary,
        &entities,
        &exceptions,
    );
    let evidence_sha256 = crate::sha256(pyjson::dumps(&payload, true).as_bytes());
    let meta = WorkpaperMeta {
        as_of: &as_of,
        status,
        signoff,
        input_sha256: &input_sha256,
        evidence_sha256: &evidence_sha256,
    };
    let markdown = render_markdown(&meta, &sources, &entities, &exceptions);
    let json = Json::object([
        ("schema_version", Json::int(1)),
        ("status", Json::str(status)),
        ("requires_manager_signoff", Json::Bool(signoff)),
        ("review_notice", Json::str(REVIEW_NOTICE)),
        ("evidence_sha256", Json::str(&evidence_sha256)),
        ("digest_scope_notice", Json::str(DIGEST_SCOPE_NOTICE)),
        ("evidence_payload", payload),
    ]);
    Ok(EntityRegisterOutput { json, markdown })
}

pub fn run_file(
    input_path: &Path,
    out_json: Option<&Path>,
    out_md: Option<&Path>,
) -> Result<EntityRegisterOutput> {
    let raw = read_input_no_follow(input_path)?;
    let (json_dest, md_dest) = resolve_output_paths(input_path, out_json, out_md)?;
    let output = run_from_str(&raw)?;
    if let Some(dest) = &json_dest {
        write_atomic(
            dest,
            &(pyjson::pretty(&output.json) + "\n"),
            "entity-register JSON workpaper",
        )?;
    }
    if let Some(dest) = &md_dest {
        write_atomic(dest, &output.markdown, "entity-register Markdown workpaper")?;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::fs;

    fn fp(ch: char) -> String {
        std::iter::repeat_n(ch, 64).collect()
    }

    fn j3(a: &str, b: &str, c: &str) -> String {
        format!("{a}{b}{c}")
    }

    fn src(id: &str, kind: &str, entities: &str, extra: &str) -> String {
        format!(
            r#"{{"source_id":"{id}","source_kind":"{kind}","source_fingerprint":"{}","entities":[{entities}]{extra}}}"#,
            fp('a')
        )
    }

    fn doc(sources: &str, extra: &str) -> String {
        format!(r#"{{"schema_version":1,"as_of":"2026-06-30","sources":[{sources}]{extra}}}"#)
    }

    #[test]
    fn validates_enum_labels_and_acn_checksum() {
        for raw in [
            "private_company",
            "trust",
            "individual_associate",
            "partnership",
            "smsf",
        ] {
            assert_eq!(EntityType::parse(raw).unwrap().as_str(), raw);
        }
        for raw in ["cash", "accrual", "not_registered"] {
            assert_eq!(GstBasis::parse(raw).unwrap().as_str(), raw);
        }
        for raw in ["monthly", "quarterly", "annual"] {
            assert_eq!(BasFrequency::parse(raw).unwrap().as_str(), raw);
        }
        for raw in [
            "practice_management",
            "ledger",
            "corporate_register",
            "tax_register",
            "other",
        ] {
            assert_eq!(SourceKind::parse(raw).unwrap().as_str(), raw);
        }
        assert!(is_valid_acn("004 085 616"));
        assert!(is_valid_acn("123456780"));
        assert!(!is_valid_acn("004 085 617"));
        assert!(!is_valid_acn("000000000"));
        assert!(!is_valid_acn("12345678"));
        assert!(!is_valid_acn("12345678a"));
    }

    fn sample_three_registers() -> (String, String) {
        let abn_tr_dash = format!("53-004-{}-616", "085");
        let abn_tr = j3("53", "004085", "616");
        let abn_part = j3("61", "000000", "002");
        let co = r#"{"entity_id":"ent_000000000000000a","entity_type":"private_company","abn":"51 824 753 556","acn":"004 085 616","gst_basis":"accrual","bas_frequency":"quarterly","group_id":"grp_0000000000000001"}"#;
        let co_compact = r#"{"entity_id":"ent_000000000000000a","entity_type":"private_company","abn":"51824753556","acn":"004085616","gst_basis":"accrual","bas_frequency":"quarterly","group_id":"grp_0000000000000001"}"#;
        let tr = format!(
            r#"{{"entity_id":"ENT-002","entity_type":"trust","abn":"{abn_tr_dash}","acn":null,"gst_basis":"cash","bas_frequency":"monthly","group_id":"GRP-01"}}"#
        );
        let ind = r#"{"entity_id":"ENT-003","entity_type":"individual_associate","abn":null,"acn":null,"gst_basis":"not_registered","bas_frequency":null,"group_id":"org_0000000000000001"}"#;
        let smsf = r#"{"entity_id":"ENT-004","entity_type":"smsf","abn":"80000000001","gst_basis":"not_registered","bas_frequency":"annual","group_id":"GRP-Q1-01"}"#;
        let part = format!(
            r#"{{"entity_id":"ENT-2026-M06","entity_type":"partnership","abn":"{abn_part}","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-FY26-01"}}"#
        );
        let s1 = src(
            "SRC-PMS",
            "practice_management",
            &format!("{co},{tr},{ind},{smsf},{part}"),
            "",
        );
        let s2 = src(
            "SRC-XERO",
            "ledger",
            &format!("{part},{smsf},{ind},{tr},{co_compact}"),
            "",
        );
        let asic = format!(
            concat!(
                r#"{{"entity_id":"ent_000000000000000a","entity_type":"private_company","abn":"51824753556","acn":"004085616","group_id":"grp_0000000000000001"}},"#,
                r#"{{"entity_id":"ENT-002","entity_type":"trust","abn":"{abn_tr}","group_id":"GRP-01"}},"#,
                r#"{{"entity_id":"ENT-003","entity_type":"individual_associate","group_id":"org_0000000000000001"}},"#,
                r#"{{"entity_id":"ENT-004","entity_type":"smsf","abn":"80000000001","group_id":"GRP-Q1-01"}},"#,
                r#"{{"entity_id":"ENT-2026-M06","entity_type":"partnership","abn":"{abn_part}","group_id":"GRP-FY26-01"}}"#
            ),
            abn_tr = abn_tr,
            abn_part = abn_part
        );
        let s3 = src(
            "SRC-ASIC",
            "corporate_register",
            &asic,
            r#","tracks_tax_config":false"#,
        );
        (
            doc(&format!("{s1},{s2},{s3}"), ""),
            doc(&format!("{s3},{s2},{s1}"), ""),
        )
    }

    #[test]
    fn matches_across_three_registers_with_order_independence() {
        let (doc_a, doc_b) = sample_three_registers();
        let out1 = run_from_str(&doc_a).unwrap();
        let out2 = run_from_str(&doc_b).unwrap();
        assert!(out1.json.at("status").is_str("PASS"));
        assert_eq!(
            out1.json.at("requires_manager_signoff").as_bool(),
            Some(false)
        );
        assert_eq!(
            pyjson::dumps(out1.json.at("evidence_payload").at("entities"), true),
            pyjson::dumps(out2.json.at("evidence_payload").at("entities"), true)
        );
        assert_eq!(
            pyjson::dumps(out1.json.at("evidence_payload").at("summary"), true),
            pyjson::dumps(out2.json.at("evidence_payload").at("summary"), true)
        );
        assert_eq!(
            out1.json.at("evidence_sha256").as_pystr(),
            run_from_str(&doc_a)
                .unwrap()
                .json
                .at("evidence_sha256")
                .as_pystr()
        );
        assert!(out1.markdown.contains("None. All entities reconciled"));
        assert!(out1.markdown.contains(DIGEST_SCOPE_NOTICE));
        assert!(out1.markdown.contains(REVIEW_NOTICE));
    }

    #[test]
    fn classifies_missing_mismatch_checksum_and_drifts() {
        let abn_bad = "80000000002";
        let abn_tr = j3("53", "004085", "616");
        let abn_part = j3("61", "000000", "002");
        let s1_ents = format!(
            concat!(
                r#"{{"entity_id":"ENT-001","entity_type":"private_company","abn":"{abn_bad}","acn":"004085617","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-01"}},"#,
                r#"{{"entity_id":"ENT-002","entity_type":"trust","abn":"{abn_tr}","gst_basis":"accrual","bas_frequency":"monthly","group_id":"GRP-01"}},"#,
                r#"{{"entity_id":"ENT-003","entity_type":"smsf","abn":"80000000001","gst_basis":"not_registered","group_id":"GRP-01"}}"#
            ),
            abn_bad = abn_bad,
            abn_tr = abn_tr
        );
        let s2_ents = format!(
            concat!(
                r#"{{"entity_id":"ENT-001","entity_type":"trust","abn":"51824753556","acn":"004085616","gst_basis":"accrual","bas_frequency":"annual","group_id":"GRP-02"}},"#,
                r#"{{"entity_id":"ENT-002","entity_type":"trust","abn":"{abn_part}","gst_basis":"accrual","bas_frequency":"monthly","group_id":"GRP-01"}}"#
            ),
            abn_part = abn_part
        );
        let s1 = src("SRC-PMS", "tax_register", &s1_ents, "");
        let s2 = src("SRC-XERO", "other", &s2_ents, "");
        let out = run_from_str(&doc(&format!("{s1},{s2}"), "")).unwrap();
        assert!(out.json.at("status").is_str("REVIEW"));
        assert_eq!(
            out.json.at("requires_manager_signoff").as_bool(),
            Some(true)
        );
        let sum = out.json.at("evidence_payload").at("summary");
        assert_eq!(
            sum.at("invalid_abn_acn_checksum_count").as_plain_int(),
            Some(&1.into())
        );
        assert_eq!(
            sum.at("abn_acn_mismatch_count").as_plain_int(),
            Some(&2.into())
        );
        assert_eq!(
            sum.at("entity_type_or_group_drift_count").as_plain_int(),
            Some(&1.into())
        );
        assert_eq!(
            sum.at("gst_bas_config_drift_count").as_plain_int(),
            Some(&1.into())
        );
        assert_eq!(
            sum.at("missing_in_source_count").as_plain_int(),
            Some(&1.into())
        );
        assert!(out.markdown.contains("invalid_abn_acn_checksum"));
        assert!(out.markdown.contains("missing_in_source"));
    }

    #[test]
    fn classifies_within_source_and_cross_source_duplicates() {
        let abn_tr = j3("53", "004085", "616");
        let s1 = format!(
            concat!(
                r#"{{"source_id":"src_000000000000000a","entities":["#,
                r#"{{"entity_id":"ENT-001","entity_type":"private_company","abn":"51824753556","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly"}},"#,
                r#"{{"entity_id":"ENT-001","entity_type":"private_company","abn":"51824753556","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly"}},"#,
                r#"{{"entity_id":"ENT-002","entity_type":"trust","abn":"{abn_tr}","gst_basis":"cash","bas_frequency":"quarterly"}},"#,
                r#"{{"entity_id":"ENT-003","entity_type":"trust","abn":"{abn_tr}","gst_basis":"cash","bas_frequency":"quarterly"}}]}}"#
            ),
            abn_tr = abn_tr
        );
        let s2 = concat!(
            r#"{"source_id":"SRC-XERO","entities":["#,
            r#"{"entity_id":"ENT-001","entity_type":"private_company","abn":"51824753556","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly"},"#,
            r#"{"entity_id":"ENT-004","entity_type":"private_company","abn":"80000000001","acn":"123456780","gst_basis":"cash","bas_frequency":"quarterly"}]}"#
        );
        let s3 = concat!(
            r#"{"source_id":"SRC-ASIC","entities":["#,
            r#"{"entity_id":"ENT-005","entity_type":"private_company","abn":"80000000001","acn":"123456780","gst_basis":"cash","bas_frequency":"quarterly"}]}"#
        );
        let out = run_from_str(&doc(&format!("{s1},{s2},{s3}"), "")).unwrap();
        assert!(out.json.at("status").is_str("REVIEW"));
        let sum = out.json.at("evidence_payload").at("summary");
        assert_eq!(
            sum.at("duplicate_entity_key_count").as_plain_int(),
            Some(&5.into())
        );
        assert!(out.markdown.contains("Duplicate entity_id 'ENT-001'"));
        assert!(out.markdown.contains("Ambiguous abn '80000000001'"));
        assert!(out.markdown.contains("Ambiguous acn '123456780'"));
    }

    #[test]
    fn rejects_tfn_bsb_bank_account_and_pii_fields_fail_closed() {
        let tfn_v = j3("123", "456", "782");
        let bsb_v = j3("062", "-", "000");
        let abn_tr = j3("53", "004085", "616");
        let base_other = format!(
            r#"{{"source_id":"SRC-XERO","entities":[{{"entity_id":"ENT-002","entity_type":"trust","abn":"{abn_tr}","gst_basis":"cash","bas_frequency":"quarterly"}}]}}"#
        );
        let bad_payloads = [
            format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"SRC-PMS","entities":[{{"entity_id":"ENT-001","entity_type":"trust","tfn":"{tfn_v}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"SRC-XERO","entities":[]}}]}}"#),
            format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"SRC-PMS","entities":[{{"entity_id":"ENT-001","entity_type":"trust","tax_file_number":"{tfn_v}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"SRC-XERO","entities":[]}}]}}"#),
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-PMS","entities":[{"entity_id":"ENT-001","entity_type":"individual_associate","date_of_birth":"1980-01-01","gst_basis":"not_registered"}]},{"source_id":"SRC-XERO","entities":[]}]}"#.to_string(),
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-PMS","entities":[{"entity_id":"ENT-001","entity_type":"individual_associate","dob":"1980-01-01","gst_basis":"not_registered"}]},{"source_id":"SRC-XERO","entities":[]}]}"#.to_string(),
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-PMS","entities":[{"entity_id":"ENT-001","entity_type":"trust","bank_account":"12345678","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"SRC-XERO","entities":[]}]}"#.to_string(),
            format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"SRC-PMS","entities":[{{"entity_id":"ENT-{tfn_v}","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"SRC-XERO","entities":[]}}]}}"#),
            format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"SRC-PMS","entities":[{{"entity_id":"ENT-{bsb_v}","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"SRC-XERO","entities":[]}}]}}"#),
            format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"SRC-PMS","entities":[{{"entity_id":"ENT-001","entity_type":"trust","abn":"{tfn_v}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"SRC-XERO","entities":[]}}]}}"#),
            format!(r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"SRC-PMS","entities":[{{"entity_id":"ENT-001","entity_type":"trust","abn":"{bsb_v}","gst_basis":"cash","bas_frequency":"quarterly"}}]}},{{"source_id":"SRC-XERO","entities":[]}}]}}"#),
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-PMS","entities":[{"entity_id":"ENT-001","entity_type":"individual_associate","acn":"123456780","gst_basis":"not_registered"}]},{"source_id":"SRC-XERO","entities":[]}]}"#.to_string(),
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-Alice","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"SRC-XERO","entities":[]}]}"#.to_string(),
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"src-alice","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"SRC-XERO","entities":[]}]}"#.to_string(),
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC123456","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"SRC-XERO","entities":[]}]}"#.to_string(),
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-062_000","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"SRC-XERO","entities":[]}]}"#.to_string(),
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-PMS","entities":[{"entity_id":"ENT-001","entity_type":"trust","group_id":"GRP-12345678","gst_basis":"cash","bas_frequency":"quarterly"}]},{"source_id":"SRC-XERO","entities":[]}]}"#.to_string(),
        ];
        for case in &bad_payloads {
            assert!(run_from_str(case).is_err(), "should fail closed: {case}");
        }
        assert!(run_from_str(&doc(&base_other, "")).is_err());
    }

    #[test]
    fn rejects_malformed_schema_options_surrogates_and_bad_identifiers() {
        let valid_ent =
            r#"{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"not_registered"}"#;
        let bad_cases = [
            "not json",
            "[]",
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":["\uD800"]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[{"\uD800":"x"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","extra_root":1,"sources":[{"source_id":"SRC-A","entities":[]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"schema_version":2,"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-99-99","sources":[{"source_id":"SRC-A","entities":[]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30"}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[]},{"source_id":"SRC-A","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[]},{"source_id":"SRC-B","entities":[]}]}"#,
            &format!(
                r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"SRC-A","source_kind":"unknown","entities":[{valid_ent}]}},{{"source_id":"SRC-B","entities":[]}}]}}"#
            ),
            &format!(
                r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"SRC-A","source_fingerprint":"bad","entities":[{valid_ent}]}},{{"source_id":"SRC-B","entities":[]}}]}}"#
            ),
            &format!(
                r#"{{"as_of":"2026-06-30","sources":[{{"source_id":"SRC-A","tracks_tax_config":"yes","entities":[{valid_ent}]}},{{"source_id":"SRC-B","entities":[]}}]}}"#
            ),
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":"bad"},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"cash"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","tracks_tax_config":false,"entities":[{"entity_id":"ENT-001","entity_type":"trust","bas_frequency":"monthly"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","tracks_tax_config":true,"entities":[{"entity_id":"ENT-001","entity_type":"trust"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[{"entity_id":"ENT-001","entity_type":"unknown","gst_basis":"not_registered"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"invalid"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"not_registered","bas_frequency":"weekly"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[{"entity_id":"ENT-001","entity_type":"trust","abn":"","gst_basis":"not_registered"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[{"entity_id":"ENT-001","entity_type":"trust","abn":"51  824753556","gst_basis":"not_registered"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[{"entity_id":"ENT-001","entity_type":"trust","abn":"5182475355","gst_basis":"not_registered"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"sources":[{"source_id":"SRC-A","entities":[]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[{"entity_id":"ENT-001","entity_type":"trust","abn":123,"gst_basis":"not_registered"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[{"entity_id":"ENT-001","entity_type":"private_company","acn":"12345678","gst_basis":"not_registered"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[{"entity_id":"ENT-001","entity_type":"private_company","acn":"062-000","gst_basis":"not_registered"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-A","entities":[{"entity_id":"ENT-001","entity_type":"trust","tracks_field":1,"gst_basis":"not_registered"}]},{"source_id":"SRC-B","entities":[]}]}"#,
            r#"{"as_of":"2026-06-30","sources":[{"source_id":"SRC-01","entities":[{"entity_id":"ENT-001","entity_type":"trust","gst_basis":"not_registered"}]},{"source_id":"SRC-02","entities":[]}]}"#,
        ];
        for (i, case) in bad_cases.iter().enumerate() {
            if i + 1 < bad_cases.len() {
                assert!(run_from_str(case).is_err(), "case {i} should fail: {case}");
            } else {
                assert!(run_from_str(case).is_ok());
            }
        }
    }

    #[test]
    fn writes_json_and_markdown_workpapers_atomically() {
        let dir = TempDir::new();
        let inp = dir.join("register.json");
        let s1 = src(
            "SRC-PMS",
            "practice_management",
            r#"{"entity_id":"ENT-001","entity_type":"private_company","abn":"51824753556","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-H1-01"}"#,
            "",
        );
        let s2 = src(
            "SRC-XERO",
            "ledger",
            r#"{"entity_id":"ENT-001","entity_type":"private_company","abn":"51824753556","acn":"004085616","gst_basis":"cash","bas_frequency":"quarterly","group_id":"GRP-H1-01"}"#,
            "",
        );
        fs::write(&inp, doc(&format!("{s1},{s2}"), "")).unwrap();
        let out_j = dir.join("out.json");
        let out_m = dir.join("out.md");
        let res = run_file(&inp, Some(&out_j), Some(&out_m)).unwrap();
        assert!(res.json.at("status").is_str("PASS"));
        assert!(
            fs::read_to_string(&out_j)
                .unwrap()
                .contains("\"status\": \"PASS\"")
        );
        assert!(
            fs::read_to_string(&out_m)
                .unwrap()
                .contains("Entity Register Reconciliation Workpaper")
        );
        assert!(run_file(&inp, None, None).is_ok());
        assert!(run_file(&dir.join("missing.json"), None, None).is_err());
        assert!(run_file(&inp, Some(&inp), None).is_err());
    }
}
