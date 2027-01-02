// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Deterministic client-group entity-register reconciliation across two or more
//! source exports (practice management, ledger and corporate registers).
//! Validates ATO modulus-89 ABN and ASIC modulus-10 ACN check digits, blocks
//! uncorroborated 9-digit TFN patterns in ACN fields and uses sanitised
//! diagnostics, redacted invalid identifiers and fail-closed defence-in-depth
//! TFN/PII screening (not an unconditional proof of zero PII in
//! caller-supplied coded tokens).

use crate::{
    Result,
    clearing_tieout::{read_input_no_follow, resolve_output_paths, write_atomic},
    pyjson::{self, Json},
};
use std::path::Path;

mod compare;
mod input;
mod report;
#[cfg(test)]
mod tests;

pub const POLICY_VERSION: &str = "entity-register-v1";
pub const REDACTED_INVALID_ID: &str = "<redacted-invalid-identifier>";
pub const DIGEST_SCOPE_NOTICE: &str = "evidence_sha256 proves content integrity of evidence_payload only; it does not prove authorship, authorisation, ABR/ASIC registration accuracy or practitioner sign-off.";
const REVIEW_NOTICE: &str = "This workpaper is a review aid only. Automated TFN/PII checks are a fail-closed defence-in-depth screen rather than an unconditional proof of zero PII in caller-supplied coded tokens. It does not approve a close, update ASIC, ATO or Xero records, or confirm legal entity status.";

const SCOPE_LIMITATIONS: &[&str] = &[
    "Offline register reconciliation only: validates ABN (ATO modulus-89) and ACN (ASIC modulus-10) check digits without querying ABR ABN Lookup, ASIC, ATO or Xero.",
    "Read-only review aid: never updates ASIC, ATO, Xero or practice-management records.",
    "Automated TFN/PII screening is a fail-closed defence-in-depth screen, not an unconditional proof of zero PII in caller-supplied coded tokens; callers must sanitise source exports upstream.",
];

pub(crate) const DISALLOWED_PII_FIELDS: &[&str] = &[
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

macro_rules! labels {
    ($name:ident { $($variant:ident => $label:literal,)+ }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub enum $name { $($variant,)+ }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $label,)+ }
            }
        }
    };
    ($name:ident, $field:literal { $($variant:ident => $label:literal,)+ }) => {
        labels!($name { $($variant => $label,)+ });

        impl $name {
            fn parse(s: &str) -> Result<Self> {
                match s {
                    $($label => Ok(Self::$variant),)+
                    _ => Err(concat!("invalid ", $field, " value").into()),
                }
            }
        }
    };
}

labels!(EntityType, "entity_type" {
    PrivateCompany => "private_company",
    Trust => "trust",
    IndividualAssociate => "individual_associate",
    Partnership => "partnership",
    Smsf => "smsf",
});

labels!(GstBasis, "gst_basis" {
    Cash => "cash",
    Accrual => "accrual",
    NotRegistered => "not_registered",
});

labels!(BasFrequency, "bas_frequency" {
    Monthly => "monthly",
    Quarterly => "quarterly",
    Annual => "annual",
});

labels!(SourceKind, "source_kind" {
    PracticeManagement => "practice_management",
    Ledger => "ledger",
    CorporateRegister => "corporate_register",
    TaxRegister => "tax_register",
    Other => "other",
});

labels!(Classification {
    DuplicateEntityKey => "duplicate_entity_key",
    InvalidAbnAcnChecksum => "invalid_abn_acn_checksum",
    AbnAcnMismatch => "abn_acn_mismatch",
    MissingInSource => "missing_in_source",
    EntityTypeOrGroupDrift => "entity_type_or_group_drift",
    GstBasConfigDrift => "gst_bas_config_drift",
    Matched => "matched",
});

labels!(GstBasStatus {
    Drift => "drift",
    PartiallyAssessed => "partially_assessed",
    NotAssessed => "not_assessed",
    Reconciled => "reconciled",
});

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Identifier {
    Missing,
    Valid(String),
    Invalid(String),
}

impl Identifier {
    fn raw(&self) -> Option<&str> {
        match self {
            Self::Missing => None,
            Self::Valid(s) | Self::Invalid(s) => Some(s),
        }
    }

    fn output(&self) -> Option<&str> {
        match self {
            Self::Missing => None,
            Self::Valid(s) => Some(s),
            Self::Invalid(_) => Some(REDACTED_INVALID_ID),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TaxConfig {
    Unreported,
    NotRegistered,
    WithFrequency(GstBasis, BasFrequency),
}

impl TaxConfig {
    fn labels(self) -> (Option<&'static str>, Option<&'static str>) {
        match self {
            Self::Unreported => (None, None),
            Self::NotRegistered => (Some(GstBasis::NotRegistered.as_str()), None),
            Self::WithFrequency(basis, frequency) => {
                (Some(basis.as_str()), Some(frequency.as_str()))
            }
        }
    }
}

struct EntityRecord {
    entity_id: String,
    entity_type: EntityType,
    abn: Identifier,
    acn: Identifier,
    tax: TaxConfig,
    group_id: Option<String>,
}

struct SourceRegister {
    source_id: String,
    source_kind: Option<SourceKind>,
    source_fingerprint_digest: Option<String>,
    tracks_tax_config: bool,
    entities: Vec<EntityRecord>,
}

#[derive(Clone, Copy)]
struct SourceRecordRef<'a> {
    source_id: &'a str,
    record: &'a EntityRecord,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct ExceptionItem<'a> {
    classification: Classification,
    entity_id: &'a str,
    source_ids: Vec<&'a str>,
    detail: String,
}

struct EntityResult<'a> {
    entity_id: &'a str,
    classifications: Vec<Classification>,
    gst_bas_status: GstBasStatus,
    present_in_sources: Vec<&'a str>,
    missing_from_sources: Vec<&'a str>,
    records: Vec<SourceRecordRef<'a>>,
}

#[derive(Debug)]
pub struct EntityRegisterOutput {
    pub json: Json,
    pub markdown: String,
}

pub(crate) fn has_bsb_pattern(value: &str) -> bool {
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

pub(crate) fn screen_ascii_safe(text: &str, field: &str, max_len: usize) -> Result<()> {
    let ok = !text.is_empty()
        && text.len() <= max_len
        && text.is_ascii()
        && !text.bytes().any(|b| b < 0x20 || b == 0x7f)
        && !text.contains('@')
        && !text.contains('$');
    if !ok {
        return Err(format!("field '{field}' failed ASCII/PII boundary check"));
    }
    Ok(())
}

pub(crate) fn check_allowed_keys(obj: &Json, allowed: &[&str], context: &str) -> Result<()> {
    let pairs = obj
        .as_object()
        .ok_or_else(|| format!("{context} must be a JSON object"))?;
    for (k, _) in pairs {
        if !allowed.iter().any(|name| k.is(name)) {
            return Err(format!("unexpected field in {context}"));
        }
    }
    Ok(())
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

/// Validates a 9-digit ATO Tax File Number (TFN) check digit (modulus-11 weighting).
pub fn is_valid_tfn9(raw: &str) -> bool {
    const WEIGHTS: [u32; 9] = [1, 4, 3, 7, 5, 8, 6, 9, 10];
    let digits: Vec<u32> = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_digit(10))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    if digits.len() != 9 || digits.iter().all(|&d| d == 0) {
        return false;
    }
    let sum: u32 = digits.iter().zip(WEIGHTS).map(|(d, w)| d * w).sum();
    sum.is_multiple_of(11)
}

pub fn run_from_str(raw: &str) -> Result<EntityRegisterOutput> {
    let (as_of, sources) = input::parse_input(raw)?;
    let (entities, exceptions) = compare::reconcile(&sources);
    Ok(report::build(&as_of, raw, &sources, &entities, &exceptions))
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
